//! Wyoming protocol TTS server for sultson/voca (tiny-voca).
//!
//! Listens on TCP, speaks the Wyoming protocol so Home Assistant can use it
//! as a local text-to-speech provider. Supports both classic `synthesize` and
//! streaming `synthesize-start` / `synthesize-chunk` / `synthesize-stop`.

mod handler;
mod protocol;

use clap::Parser;
use handler::Engine;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tiny_voca::tts::Tts;
use tokio::net::TcpListener;
use tracing::{error, info};

#[derive(Parser, Debug)]
#[command(name = "wyoming-voca", about = "Wyoming TTS server powered by tiny-voca")]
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

    /// Log level (trace, debug, info, warn, error)
    #[arg(long, env = "RUST_LOG", default_value = "info")]
    log_level: String,
}

fn parse_uri(uri: &str) -> Result<SocketAddr, String> {
    let s = uri.trim();
    let s = s.strip_prefix("tcp://").unwrap_or(s);
    if let Ok(addr) = s.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(port) = s.parse::<u16>() {
        return Ok(SocketAddr::from(([0, 0, 0, 0], port)));
    }
    Err(format!("cannot parse uri: {uri}"))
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
    let home = std::env::var_os("HOME")
        .ok_or("HOME not set and VOCA_HOME / MODELS_DIR not provided")?;
    Ok(PathBuf::from(home).join(".local/share/voca"))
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

    let addr = match parse_uri(&args.uri) {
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

    let engine = Arc::new(Engine::new(tts, args.voice.clone()));

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            error!("bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    info!(%addr, default_voice = %args.voice, "wyoming-voca listening");

    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                info!(%peer, "client connected");
                let engine = Arc::clone(&engine);
                tokio::spawn(async move {
                    let (reader, writer) = stream.into_split();
                    if let Err(e) = handler::handle_connection(reader, writer, engine).await {
                        if !matches!(e, protocol::ProtocolError::Closed) {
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
