//! Connection handler: describe / synthesize / streaming synthesize.

use crate::protocol::{
    self, audio_chunk, audio_start, audio_stop, error_event, info_tts, synthesize_stopped,
    ProtocolError,
};
use bytes::BytesMut;
use serde_json::Value;
use std::sync::Arc;
use tiny_voca::{tts::Tts, Options};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::task;
use tracing::{debug, error, info, warn};

const SAMPLE_WIDTH: u32 = 2; // s16le
const CHANNELS: u32 = 1;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const PROGRAM_NAME: &str = "voca";
/// ~100 ms of audio at 24 kHz mono s16le
const CHUNK_BYTES: usize = 4800;

/// Shared TTS engine. Same pattern as voca-server: Arc + spawn_blocking.
pub struct Engine {
    tts: Arc<Tts>,
    default_voice: String,
    sample_rate: u32,
}

impl Engine {
    pub fn new(tts: Tts, default_voice: String) -> Self {
        let sample_rate = tts.model.config.sample_rate as u32;
        Self {
            tts: Arc::new(tts),
            default_voice,
            sample_rate,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Synthesize text → raw s16le PCM.
    pub async fn synthesize(&self, text: &str, voice: &str, speed: f32) -> Result<Vec<u8>, String> {
        let voice = normalize_voice(voice);
        let options = Options {
            speed: speed.clamp(0.25, 4.0),
            pitch_shift: 0.0,
            pitch_range: 1.0,
            seed: 0,
        };

        let text = text.trim().to_string();
        if text.is_empty() {
            return Ok(Vec::new());
        }

        let tts = Arc::clone(&self.tts);
        let result = task::spawn_blocking(move || tts.speak(&text, &voice, &options))
            .await
            .map_err(|e| format!("join error: {e}"))??;

        Ok(f32_to_s16le(&result.audio))
    }
}

fn normalize_voice(v: &str) -> String {
    let u = v.trim().to_uppercase();
    match u.as_str() {
        "F2" | "FEMALE" | "F" | "ALLOY" | "NOVA" | "SHIMMER" => "F2".into(),
        "M2" | "MALE" | "M" | "ECHO" | "ONYX" | "FABLE" => "M2".into(),
        "" => "F2".into(),
        other => other.to_string(),
    }
}

fn f32_to_s16le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

struct StreamState {
    active: bool,
    voice: String,
    speed: f32,
}

impl Default for StreamState {
    fn default() -> Self {
        Self {
            active: false,
            voice: "F2".into(),
            speed: 1.0,
        }
    }
}

pub async fn handle_connection<R, W>(
    mut reader: R,
    mut writer: W,
    engine: Arc<Engine>,
) -> Result<(), ProtocolError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = BytesMut::with_capacity(4096);
    let mut stream = StreamState {
        voice: engine.default_voice.clone(),
        ..Default::default()
    };
    let rate = engine.sample_rate();

    loop {
        let event = match protocol::read_event(&mut reader, &mut buf).await {
            Ok(e) => e,
            Err(ProtocolError::Closed) => {
                debug!("client closed connection");
                break;
            }
            Err(e) => return Err(e),
        };

        debug!(type_ = %event.type_, "received event");

        match event.type_.as_str() {
            "describe" => {
                let info = info_tts(
                    PROGRAM_NAME,
                    VERSION,
                    &[("F2", "en_US"), ("M2", "en_US")],
                );
                protocol::write_event(&mut writer, &info).await?;
            }

            "synthesize" => {
                // Inside streaming, HA still sends full synthesize for compat — ignore.
                if stream.active {
                    debug!("ignoring synthesize inside streaming session");
                    continue;
                }

                let text = event
                    .data
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let voice = extract_voice(&event.data, &engine.default_voice);
                let speed = extract_speed(&event.data);

                if text.trim().is_empty() {
                    protocol::write_event(&mut writer, &audio_start(rate, SAMPLE_WIDTH, CHANNELS))
                        .await?;
                    protocol::write_event(&mut writer, &audio_stop()).await?;
                    continue;
                }

                info!(%voice, len = text.len(), "synthesize");
                match engine.synthesize(&text, &voice, speed).await {
                    Ok(pcm) => send_audio(&mut writer, rate, &pcm).await?,
                    Err(e) => {
                        error!(%e, "synthesis error");
                        protocol::write_event(&mut writer, &error_event(&e)).await?;
                    }
                }
            }

            "synthesize-start" => {
                stream.active = true;
                stream.voice = extract_voice(&event.data, &engine.default_voice);
                stream.speed = extract_speed(&event.data);
                info!(voice = %stream.voice, "streaming synthesize started");
            }

            "synthesize-chunk" => {
                if !stream.active {
                    warn!("synthesize-chunk without synthesize-start");
                    continue;
                }
                let chunk = event
                    .data
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if chunk.trim().is_empty() {
                    continue;
                }

                match engine.synthesize(chunk, &stream.voice, stream.speed).await {
                    Ok(pcm) if !pcm.is_empty() => {
                        send_audio(&mut writer, rate, &pcm).await?;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        error!(%e, "chunk synthesis error");
                        protocol::write_event(&mut writer, &error_event(&e)).await?;
                    }
                }
            }

            "synthesize-stop" => {
                if !stream.active {
                    continue;
                }
                stream.active = false;
                info!("streaming synthesize stopped");
                protocol::write_event(&mut writer, &synthesize_stopped()).await?;
            }

            other => {
                debug!(%other, "ignored event");
            }
        }
    }

    Ok(())
}

async fn send_audio<W: AsyncWrite + Unpin>(
    writer: &mut W,
    rate: u32,
    pcm: &[u8],
) -> Result<(), ProtocolError> {
    protocol::write_event(writer, &audio_start(rate, SAMPLE_WIDTH, CHANNELS)).await?;

    for piece in pcm.chunks(CHUNK_BYTES) {
        protocol::write_event(
            writer,
            &audio_chunk(rate, SAMPLE_WIDTH, CHANNELS, piece.to_vec()),
        )
        .await?;
    }

    protocol::write_event(writer, &audio_stop()).await?;
    Ok(())
}

fn extract_voice(data: &Value, default: &str) -> String {
    if let Some(v) = data.get("voice") {
        if let Some(s) = v.as_str() {
            return s.to_string();
        }
        if let Some(name) = v.get("name").and_then(|n| n.as_str()) {
            return name.to_string();
        }
    }
    default.to_string()
}

fn extract_speed(data: &Value) -> f32 {
    data.get("speed")
        .and_then(|s| s.as_f64())
        .map(|f| f as f32)
        .unwrap_or(1.0)
}
