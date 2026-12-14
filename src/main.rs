//! Wyoming protocol TTS server for sultson/voca (tiny-voca).
//!
//! Listens on TCP, speaks the Wyoming protocol so Home Assistant can use it
//! as a local text-to-speech provider. Supports both classic `synthesize` and
//! streaming `synthesize-start` / `synthesize-chunk` / `synthesize-stop`.

use clap::Parser;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tiny_voca::tts::Tts;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{error, info, warn};
use wyoming_voca::handler::{self, ConnectionLimits, Engine, Synth};
use wyoming_voca::protocol::ProtocolError;

/// Reject new connections above this many concurrent clients.
const MAX_CONNECTIONS: usize = 8;
/// Hard ceiling for --max-connections; anything above is clamped with a warning
/// so `Semaphore::new` can never panic on an absurd value.
const MAX_CONNECTIONS_CAP: u64 = 1024;
/// How long active connections may take to finish after SIGTERM/SIGINT.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(30);
/// TCP connect budget for `--healthcheck`.
const HEALTHCHECK_TIMEOUT: Duration = Duration::from_secs(3);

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

    /// Seconds a new connection gets to send its first event (min 1)
    #[arg(
        long,
        env = "FIRST_EVENT_TIMEOUT_SECS",
        default_value_t = 10,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    first_event_timeout_secs: u64,

    /// Seconds an established connection may stay silent (min 1)
    #[arg(
        long,
        env = "IDLE_TIMEOUT_SECS",
        default_value_t = handler::IDLE_TIMEOUT.as_secs(),
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    idle_timeout_secs: u64,

    /// Maximum concurrent connections (min 1)
    #[arg(
        long,
        env = "MAX_CONNECTIONS",
        default_value_t = MAX_CONNECTIONS as u64,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    max_connections: u64,

    /// Probe the listen port and exit (0 healthy, 1 unreachable); no model load
    #[arg(long)]
    healthcheck: bool,

    /// Log level (trace, debug, info, warn, error)
    #[arg(long, env = "RUST_LOG", default_value = "info")]
    log_level: String,
}

/// Turn an unspecified bind address (0.0.0.0 / ::) into loopback so the probe
/// hits the local server instead of relying on connect-to-wildcard semantics.
fn probe_target(addr: SocketAddr) -> SocketAddr {
    if !addr.ip().is_unspecified() {
        return addr;
    }
    let loopback = match addr.ip() {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
    };
    SocketAddr::new(loopback, addr.port())
}

/// True when something accepts a TCP connection at `addr` within the timeout.
async fn health_probe(addr: SocketAddr) -> bool {
    matches!(
        tokio::time::timeout(HEALTHCHECK_TIMEOUT, TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}

/// Clamp a requested connection cap to the hard ceiling.
fn clamp_connections(requested: u64) -> usize {
    requested.min(MAX_CONNECTIONS_CAP) as usize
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

/// Split the two signal registration results into the handlers that actually
/// work, logging every failure once. Working handlers stay owned by the caller,
/// so no `expect` is needed later.
fn take_handlers<A, B, E1, E2>(term: Result<A, E1>, int: Result<B, E2>) -> (Option<A>, Option<B>)
where
    E1: std::fmt::Display,
    E2: std::fmt::Display,
{
    let term = match term {
        Ok(handle) => Some(handle),
        Err(e) => {
            warn!(signal = "SIGTERM", error = %e, "cannot register shutdown signal");
            None
        }
    };
    let int = match int {
        Ok(handle) => Some(handle),
        Err(e) => {
            warn!(signal = "SIGINT", error = %e, "cannot register shutdown signal");
            None
        }
    };
    (term, int)
}

/// Resolves on SIGTERM (Docker stop) or SIGINT (Ctrl-C).
///
/// The two handlers are registered independently: whichever one works still
/// triggers a graceful shutdown, so one failure cannot disable both. Only when
/// neither registers does the server run without graceful shutdown (it keeps
/// serving instead of exiting immediately).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let (term, int) = take_handlers(
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        );

        match (term, int) {
            (Some(mut term), Some(mut int)) => {
                tokio::select! {
                    _ = term.recv() => info!("SIGTERM received"),
                    _ = int.recv() => info!("SIGINT received"),
                }
            }
            (Some(mut term), None) => {
                term.recv().await;
                info!("SIGTERM received");
            }
            (None, Some(mut int)) => {
                int.recv().await;
                info!("SIGINT received");
            }
            (None, None) => {
                error!("no shutdown signals registered; running without graceful shutdown");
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

    let max_connections = clamp_connections(args.max_connections);
    if args.max_connections > MAX_CONNECTIONS_CAP {
        warn!(
            requested = args.max_connections,
            effective = max_connections,
            cap = MAX_CONNECTIONS_CAP,
            "MAX_CONNECTIONS capped"
        );
    }

    let addr = match wyoming_voca::parse_uri(&args.uri) {
        Ok(a) => a,
        Err(e) => {
            error!("{e}");
            std::process::exit(1);
        }
    };

    if args.healthcheck {
        let target = probe_target(addr);
        let healthy = health_probe(target).await;
        if healthy {
            info!(%target, "healthcheck ok");
        } else {
            error!(%target, "healthcheck failed");
        }
        std::process::exit(if healthy { 0 } else { 1 });
    }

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
        max_connections,
        first_event_timeout_secs = args.first_event_timeout_secs,
        idle_timeout_secs = args.idle_timeout_secs,
        "wyoming-voca listening"
    );

    let limits = ConnectionLimits {
        first_event: Duration::from_secs(args.first_event_timeout_secs),
        idle: Duration::from_secs(args.idle_timeout_secs),
    };

    let slots = Arc::new(Semaphore::new(max_connections));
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
                            warn!(%peer, max = max_connections, "too many connections, closing");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, clap::Error> {
        let mut argv: Vec<&str> = vec!["wyoming-voca"];
        argv.extend_from_slice(args);
        Args::try_parse_from(argv.iter().copied())
    }

    #[test]
    fn rejects_zero_for_timeouts_and_connection_cap() {
        for flag in [
            "--first-event-timeout-secs",
            "--idle-timeout-secs",
            "--max-connections",
        ] {
            assert!(
                parse(&[flag, "0"]).is_err(),
                "{flag} 0 must be rejected at parse time"
            );
        }
    }

    #[tokio::test]
    async fn health_probe_succeeds_with_listener() {
        // Bind the wildcard address like the real server and probe via loopback.
        let listener = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let addr = probe_target(listener.local_addr().unwrap());
        assert!(health_probe(addr).await);
    }

    #[tokio::test]
    async fn health_probe_fails_without_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        assert!(!health_probe(addr).await);
    }

    #[test]
    fn take_handlers_keeps_whichever_registered() {
        let (term, int) = take_handlers(Ok::<_, String>("t"), Ok::<_, String>("i"));
        assert_eq!((term, int), (Some("t"), Some("i")));

        let (term, int) = take_handlers(Ok::<_, String>("t"), Err::<&str, _>("int failed"));
        assert_eq!((term, int), (Some("t"), None));

        let (term, int) = take_handlers(Err::<&str, _>("term failed"), Ok::<_, String>("i"));
        assert_eq!((term, int), (None, Some("i")));

        let (term, int) =
            take_handlers(Err::<&str, _>("term failed"), Err::<&str, _>("int failed"));
        assert_eq!((term, int), (None, None));
    }

    #[test]
    fn clamps_absurd_max_connections() {
        assert_eq!(clamp_connections(9_000_000_000_000_000_000), 1024);
        assert_eq!(clamp_connections(1025), 1024);
        assert_eq!(clamp_connections(u64::MAX), 1024);
    }

    #[test]
    fn keeps_normal_max_connections() {
        assert_eq!(clamp_connections(1), 1);
        assert_eq!(clamp_connections(8), 8);
        assert_eq!(clamp_connections(1024), 1024);
    }

    #[test]
    fn accepts_one_for_timeouts_and_connection_cap() {
        for flag in [
            "--first-event-timeout-secs",
            "--idle-timeout-secs",
            "--max-connections",
        ] {
            let args = parse(&[flag, "1"]).unwrap_or_else(|e| panic!("{flag} 1 rejected: {e}"));
            assert_eq!(
                match flag {
                    "--first-event-timeout-secs" => args.first_event_timeout_secs as usize,
                    "--idle-timeout-secs" => args.idle_timeout_secs as usize,
                    _ => args.max_connections as usize,
                },
                1,
                "{flag} should store 1"
            );
        }
    }
}
