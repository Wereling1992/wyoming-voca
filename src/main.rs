//! Wyoming protocol TTS server for sultson/voca (tiny-voca).
//!
//! Listens on TCP, speaks the Wyoming protocol so Home Assistant can use it
//! as a local text-to-speech provider. Supports both classic `synthesize` and
//! streaming `synthesize-start` / `synthesize-chunk` / `synthesize-stop`.

use clap::Parser;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tiny_voca::tts::Tts;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{error, info, warn};
use wyoming_voca::handler::{self, ConnectionLimits, Engine, Synth};
use wyoming_voca::protocol::ProtocolError;

/// Reject new connections above this many concurrent clients.
const MAX_CONNECTIONS: usize = 8;
/// How long active connections may take to finish after SIGTERM/SIGINT.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Parser, Debug)]
#[command(
    name = "wyoming-voca",
    about = "Wyoming TTS server powered by tiny-voca"
)]
struct Args {
    /// Listen address. Accepts `tcp://0.0.0.0:10200`, `0.0.0.0:10200`, or just `10200`.
    #[arg(long, env = "WYOMING_URI", default_value = "tcp://0.0.0.0:10200")]
    uri: String,

    /// Default voice: F2 (female) or M2 (male)
    #[arg(long, env = "DEFAULT_VOICE", default_value = "F2")]
    voice: String,

    /// Directory containing `tiny-voca.safetensors` and `phonemizer/`
    /// (env: VOCA_HOME or MODELS_DIR). Default: /models then ~/.local/share/voca
    #[arg(long, env = "VOCA_HOME")]
    data_dir: Option<PathBuf>,

    /// Seconds a new connection gets to send its first event
    #[arg(long, env = "FIRST_EVENT_TIMEOUT_SECS", default_value_t = 10)]
    first_event_timeout_secs: u64,

    /// Log level (trace, debug, info, warn, error)
    #[arg(long, env = "RUST_LOG", default_value = "info")]
    log_level: String,
}

fn resolve_data_dir(cli: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(p) = cli {
        return Ok(p);
    }
    if let Ok(dir) = std::env::var("MODELS_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let docker = Path::new("/models");
    if docker.join("tiny-voca.safetensors").exists() {
        return Ok(docker.to_path_buf());
    }
    let home =
        std::env::var_os("HOME").ok_or("HOME not set and VOCA_HOME / MODELS_DIR not provided")?;
    Ok(PathBuf::from(home).join(".local/share/voca"))
}

/// Resolves on SIGTERM (Docker stop) or SIGINT (Ctrl-C).
///
/// If the handlers cannot be registered the server keeps running (waits
/// forever) instead of interpreting the failure as an immediate shutdown.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let term = signal(SignalKind::terminate());
        let int = signal(SignalKind::interrupt());
        match (term, int) {
            (Ok(mut term), Ok(mut int)) => {
                tokio::select! {
                    _ = term.recv() => info!("SIGTERM received"),
                    _ = int.recv() => info!("SIGINT received"),
                }
            }
            (term, int) => {
                warn!(
                    sigterm = term.is_ok(),
                    sigint = int.is_ok(),
                    "cannot register shutdown signals; running without graceful shutdown"
                );
                std::future::pending::<()>().await;
            }
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        info!("shutdown requested");
    }
}

#[tokio::main]
async fn main() {
    let args = Args::parse();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(&args.log_level)),
        )
        .init();

    let addr = match wyoming_voca::parse_uri(&args.uri) {
        Ok(a) => a,
        Err(e) => {
            error!("{e}");
            std::process::exit(1);
        }
    };

    let data_dir = resolve_data_dir(args.data_dir).unwrap_or_else(|e| {
        error!("cannot locate model data: {e}");
        std::process::exit(1);
    });

    let weights = data_dir.join("tiny-voca.safetensors");
    let phonemizer = data_dir.join("phonemizer");

    if !weights.exists() {
        error!(
            "model not found at {}\n\
             Download with:\n  mkdir -p {dir} && curl -fsSL https://github.com/sultson/voca/releases/download/v0.1.0/voca-data.tar.gz | tar -xz -C {dir}",
            weights.display(),
            dir = data_dir.display()
        );
        std::process::exit(1);
    }

    std::env::set_var("VECLIB_MAXIMUM_THREADS", "1");
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .min(4);
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global();

    info!(path = %data_dir.display(), "loading model");
    let tts = Tts::load(&weights, &phonemizer).unwrap_or_else(|e| {
        error!("failed to load model: {e}");
        std::process::exit(1);
    });

    info!(
        sample_rate = tts.model.config.sample_rate,
        voices = ?tts.model.config.speakers,
        "model ready"
    );

    let engine: Arc<dyn Synth> = Arc::new(Engine::new(tts, args.voice.clone()));

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            error!("bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    info!(
        %addr,
        default_voice = %args.voice,
        max_connections = MAX_CONNECTIONS,
        first_event_timeout_secs = args.first_event_timeout_secs,
        "wyoming-voca listening"
    );

    let limits = ConnectionLimits {
        first_event: Duration::from_secs(args.first_event_timeout_secs),
        idle: handler::IDLE_TIMEOUT,
    };

    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut tasks: JoinSet<()> = JoinSet::new();
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => {
                info!("shutdown requested, draining connections");
                break;
            }

            Some(finished) = tasks.join_next(), if !tasks.is_empty() => {
                if let Err(e) = finished {
                    warn!(error = %e, "connection task panicked");
                }
            }

            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let permit = match Arc::clone(&slots).try_acquire_owned() {
                        Ok(p) => p,
                        Err(_) => {
                            warn!(%peer, max = MAX_CONNECTIONS, "too many connections, closing");
                            drop(stream);
                            continue;
                        }
                    };

                    info!(%peer, "client connected");
                    let engine = Arc::clone(&engine);
                    tasks.spawn(async move {
                        let _permit = permit;
                        let (reader, writer) = stream.into_split();
                        if let Err(e) =
                            handler::handle_connection_with_limits(reader, writer, engine, limits)
                                .await
                        {
                            if !matches!(e, ProtocolError::Closed) {
                                error!(%peer, error = %e, "connection error");
                            }
                        }
                        info!(%peer, "client disconnected");
                    });
                }
                Err(e) => error!("accept: {e}"),
            }
        }
    }

    // Stop accepting, then let in-flight connections finish (bounded).
    drop(listener);
    if !tasks.is_empty() {
        info!(active = tasks.len(), "waiting for active connections");
        if tokio::time::timeout(DRAIN_TIMEOUT, async {
            while tasks.join_next().await.is_some() {}
        })
        .await
        .is_err()
        {
            warn!(
                secs = DRAIN_TIMEOUT.as_secs(),
                "drain timeout, aborting remaining connections"
            );
            tasks.abort_all();
        }
    }

    info!("shutdown complete");
}
