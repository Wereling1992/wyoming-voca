//! Connection handler: describe / synthesize / streaming synthesize.

use crate::protocol::{
    self, audio_chunk, audio_start, audio_stop, error_event, info_tts, synthesize_stopped,
    ProtocolError,
};
use bytes::BytesMut;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tiny_voca::{tts::Tts, Options};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::task;
use tracing::{debug, error, info, warn};

pub const SAMPLE_WIDTH: u32 = 2; // s16le
pub const CHANNELS: u32 = 1;
/// Drop a connection that sends no event for this long.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Drop a fresh connection that never sends its first event (port scans,
/// dead clients) after this long, so it cannot hold a concurrency slot.
pub const FIRST_EVENT_TIMEOUT: Duration = Duration::from_secs(10);
const VERSION: &str = env!("CARGO_PKG_VERSION");
const PROGRAM_NAME: &str = "voca";
/// Speech speed accepted by the engine (1.0 = normal).
pub const SPEED_MIN: f32 = 0.25;
pub const SPEED_MAX: f32 = 4.0;
/// User-facing pitch limit: ±12 semitones (one octave either way). The engine
/// itself only requires a finite shift, so this bound is ours.
pub const PITCH_SHIFT_LIMIT: f32 = 12.0;
/// Pitch-movement scaling accepted by the engine: 1.0 keeps the model's own
/// intonation, 0.0 flattens it, 3.0 exaggerates it.
pub const PITCH_RANGE_MIN: f32 = 0.0;
pub const PITCH_RANGE_MAX: f32 = 3.0;
/// The engine wants `pitch_shift` in log-frequency units, users think in
/// semitones (`f0 * 2^(n/12)` ⇔ `exp(n * ln 2 / 12)`).
const SEMITONE: f32 = std::f32::consts::LN_2 / 12.0;
/// ~100 ms of audio at 24 kHz mono s16le
const CHUNK_BYTES: usize = 4800;
/// Flush a streaming buffer without a sentence boundary after this many chars.
const MAX_BUFFER_CHARS: usize = 200;
const SENTENCE_ENDS: [char; 4] = ['.', '!', '?', '\n'];

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Speech parameters for one utterance. Speed is a multiplier (1.0 = normal),
/// pitch is in semitones (0.0 = unchanged, ±12 = one octave), and pitch range
/// scales intonation movement (1.0 = as the model intended, 0.0 = flat).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthParams {
    pub speed: f32,
    pub pitch_shift: f32,
    pub pitch_range: f32,
}

impl Default for SynthParams {
    fn default() -> Self {
        Self {
            speed: 1.0,
            pitch_shift: 0.0,
            pitch_range: 1.0,
        }
    }
}

/// Clamp a speed request into the range the engine accepts.
pub fn clamp_speed(requested: f32) -> f32 {
    requested.clamp(SPEED_MIN, SPEED_MAX)
}

/// Clamp a pitch request (semitones) into the supported range.
pub fn clamp_pitch_shift(requested: f32) -> f32 {
    requested.clamp(-PITCH_SHIFT_LIMIT, PITCH_SHIFT_LIMIT)
}

/// Clamp a pitch-range request into the range the engine accepts.
pub fn clamp_pitch_range(requested: f32) -> f32 {
    requested.clamp(PITCH_RANGE_MIN, PITCH_RANGE_MAX)
}

/// Translate `SynthParams` into the engine's own option shape (clamping the
/// values and converting pitch semitones into log-frequency units).
fn engine_options(params: SynthParams) -> Options {
    Options {
        speed: clamp_speed(params.speed),
        pitch_shift: clamp_pitch_shift(params.pitch_shift) * SEMITONE,
        pitch_range: clamp_pitch_range(params.pitch_range),
        seed: 0,
    }
}

/// Text-to-speech backend. Implemented by [`Engine`] with the real model and by
/// fakes in tests, so the protocol/streaming logic is testable without weights.
pub trait Synth: Send + Sync {
    fn sample_rate(&self) -> u32;
    fn voices(&self) -> Vec<String>;
    /// Voice used when the client does not ask for one (DEFAULT_VOICE).
    fn default_voice(&self) -> &str;
    /// Speed / pitch used when the client does not send them
    /// (SPEED, PITCH_SHIFT, PITCH_RANGE).
    fn default_params(&self) -> SynthParams {
        SynthParams::default()
    }
    fn synthesize<'a>(
        &'a self,
        text: String,
        voice: String,
        params: SynthParams,
    ) -> BoxFuture<'a, Result<Vec<u8>, String>>;
}

/// Shared TTS engine. Same pattern as voca-server: Arc + spawn_blocking.
pub struct Engine {
    tts: Arc<Tts>,
    default_voice: String,
    default_params: SynthParams,
    sample_rate: u32,
    voices: Vec<String>,
}

impl Engine {
    /// `defaults` are the clamped SPEED / PITCH_SHIFT / PITCH_RANGE settings.
    pub fn new(tts: Tts, default_voice: String, defaults: SynthParams) -> Self {
        let sample_rate = tts.model.config.sample_rate as u32;
        let voices = tts.model.config.speakers.clone();
        Self {
            tts: Arc::new(tts),
            default_voice,
            default_params: defaults,
            sample_rate,
            voices,
        }
    }
}

impl Synth for Engine {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn default_voice(&self) -> &str {
        &self.default_voice
    }

    /// Voices advertised in `describe`, taken from the model config.
    fn voices(&self) -> Vec<String> {
        self.voices.clone()
    }

    fn default_params(&self) -> SynthParams {
        self.default_params
    }

    /// Synthesize text → raw s16le PCM.
    fn synthesize<'a>(
        &'a self,
        text: String,
        voice: String,
        params: SynthParams,
    ) -> BoxFuture<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            let voice = normalize_voice(&voice);
            let options = engine_options(params);

            let text = text.trim().to_string();
            if text.is_empty() {
                return Ok(Vec::new());
            }

            let tts = Arc::clone(&self.tts);
            let result = task::spawn_blocking(move || tts.speak(&text, &voice, &options))
                .await
                .map_err(|e| format!("join error: {e}"))??;

            Ok(f32_to_s16le(&result.audio))
        })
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
    let mut out = vec![0u8; samples.len() * 2];
    for (slot, &s) in out.as_chunks_mut::<2>().0.iter_mut().zip(samples.iter()) {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        *slot = v.to_le_bytes();
    }
    out
}

/// State of one streaming `synthesize-start` … `synthesize-stop` session.
#[derive(Debug, Clone)]
pub struct StreamState {
    pub active: bool,
    pub voice: String,
    pub speed: f32,
    /// Pitch shift in semitones for this session.
    pub pitch_shift: f32,
    /// Intonation scaling for this session.
    pub pitch_range: f32,
    /// `audio-start` is sent once, lazily, before the first audio chunk.
    pub audio_started: bool,
    pub buffer: String,
}

impl Default for StreamState {
    fn default() -> Self {
        Self {
            active: false,
            voice: "F2".into(),
            speed: 1.0,
            pitch_shift: 0.0,
            pitch_range: 1.0,
            audio_started: false,
            buffer: String::new(),
        }
    }
}

impl StreamState {
    fn start(&mut self, voice: String, params: SynthParams) {
        self.active = true;
        self.voice = voice;
        self.speed = params.speed;
        self.pitch_shift = params.pitch_shift;
        self.pitch_range = params.pitch_range;
        self.audio_started = false;
        self.buffer.clear();
    }

    fn stop(&mut self) {
        self.active = false;
        self.audio_started = false;
        self.buffer.clear();
    }
}

/// Pull complete sentences (or an over-long chunk) out of `buffer`.
///
/// Splits after `.`, `!`, `?` or newline, or after `max_chars` chars when no
/// boundary showed up. Returns trimmed, non-empty segments in order.
pub fn drain_ready(buffer: &mut String, max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let boundary = buffer
            .char_indices()
            .find(|(_, c)| SENTENCE_ENDS.contains(c))
            .map(|(i, c)| i + c.len_utf8());

        let end = match boundary {
            Some(end) => end,
            None => {
                let chars = buffer.chars().count();
                if chars < max_chars {
                    break;
                }
                buffer
                    .char_indices()
                    .nth(max_chars)
                    .map(|(i, _)| i)
                    .unwrap_or_else(|| buffer.len())
            }
        };

        let segment: String = buffer.drain(..end).collect();
        let segment = segment.trim();
        if !segment.is_empty() {
            out.push(segment.to_string());
        }
    }
    out
}

/// Per-connection read timeouts.
#[derive(Debug, Clone, Copy)]
pub struct ConnectionLimits {
    /// Timeout for the first event on a new connection.
    pub first_event: Duration,
    /// Timeout between events once the client has spoken.
    pub idle: Duration,
}

impl Default for ConnectionLimits {
    fn default() -> Self {
        Self {
            first_event: FIRST_EVENT_TIMEOUT,
            idle: IDLE_TIMEOUT,
        }
    }
}

pub async fn handle_connection<R, W>(
    reader: R,
    writer: W,
    engine: Arc<dyn Synth>,
) -> Result<(), ProtocolError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    handle_connection_with_limits(reader, writer, engine, ConnectionLimits::default()).await
}

pub async fn handle_connection_with_limits<R, W>(
    mut reader: R,
    mut writer: W,
    engine: Arc<dyn Synth>,
    limits: ConnectionLimits,
) -> Result<(), ProtocolError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = BytesMut::with_capacity(4096);
    let mut stream = StreamState {
        voice: engine.default_voice().to_string(),
        ..Default::default()
    };
    let rate = engine.sample_rate();
    // The short timeout only guards the very first event; afterwards an
    // established client gets the full idle window.
    let mut awaiting_first_event = true;

    loop {
        let timeout = if awaiting_first_event {
            limits.first_event
        } else {
            limits.idle
        };

        let event = match tokio::time::timeout(timeout, protocol::read_event(&mut reader, &mut buf))
            .await
        {
            Ok(Ok(e)) => e,
            Ok(Err(ProtocolError::Closed)) => {
                debug!("client closed connection");
                break;
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                if awaiting_first_event {
                    debug!(
                        secs = timeout.as_secs_f32(),
                        "no first event, closing connection"
                    );
                } else {
                    debug!(
                        secs = timeout.as_secs_f32(),
                        "idle timeout, closing connection"
                    );
                }
                break;
            }
        };

        awaiting_first_event = false;

        debug!(type_ = %event.type_, "received event");

        match event.type_.as_str() {
            "describe" => {
                let info = info_tts(PROGRAM_NAME, VERSION, &engine.voices());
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
                let voice = extract_voice(&event.data, engine.default_voice());
                let params = extract_params(&event.data, engine.default_params());

                if text.trim().is_empty() {
                    protocol::write_event(&mut writer, &audio_start(rate, SAMPLE_WIDTH, CHANNELS))
                        .await?;
                    protocol::write_event(&mut writer, &audio_stop()).await?;
                    continue;
                }

                info!(
                    %voice,
                    speed = params.speed,
                    pitch_shift = params.pitch_shift,
                    pitch_range = params.pitch_range,
                    len = text.len(),
                    "synthesize"
                );
                match engine.synthesize(text, voice.clone(), params).await {
                    Ok(pcm) => send_audio(&mut writer, rate, &pcm).await?,
                    Err(e) => {
                        error!(%e, "synthesis error");
                        protocol::write_event(&mut writer, &error_event(&e)).await?;
                    }
                }
            }

            "synthesize-start" => {
                let voice = extract_voice(&event.data, engine.default_voice());
                let params = extract_params(&event.data, engine.default_params());
                stream.start(voice.clone(), params);
                info!(
                    %voice,
                    speed = params.speed,
                    pitch_shift = params.pitch_shift,
                    pitch_range = params.pitch_range,
                    "streaming synthesize started"
                );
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
                if chunk.is_empty() {
                    continue;
                }

                stream.buffer.push_str(chunk);
                for segment in drain_ready(&mut stream.buffer, MAX_BUFFER_CHARS) {
                    stream_segment(&mut writer, &engine, &mut stream, rate, segment).await?;
                }
            }

            "synthesize-stop" => {
                if !stream.active {
                    continue;
                }

                let tail = std::mem::take(&mut stream.buffer);
                let tail = tail.trim().to_string();
                if !tail.is_empty() {
                    stream_segment(&mut writer, &engine, &mut stream, rate, tail).await?;
                }

                // Always close the utterance with a start/stop pair, even when
                // nothing was synthesized, so the client never waits forever.
                if !stream.audio_started {
                    protocol::write_event(&mut writer, &audio_start(rate, SAMPLE_WIDTH, CHANNELS))
                        .await?;
                }
                protocol::write_event(&mut writer, &audio_stop()).await?;
                protocol::write_event(&mut writer, &synthesize_stopped()).await?;

                stream.stop();
                info!("streaming synthesize stopped");
            }

            other => {
                debug!(%other, "ignored event");
            }
        }
    }

    Ok(())
}

/// Synthesize one streaming segment and append its audio to the open utterance.
async fn stream_segment<W: AsyncWrite + Unpin>(
    writer: &mut W,
    engine: &Arc<dyn Synth>,
    stream: &mut StreamState,
    rate: u32,
    text: String,
) -> Result<(), ProtocolError> {
    if text.trim().is_empty() {
        return Ok(());
    }

    debug!(len = text.len(), "streaming segment");
    match engine
        .synthesize(
            text,
            stream.voice.clone(),
            SynthParams {
                speed: stream.speed,
                pitch_shift: stream.pitch_shift,
                pitch_range: stream.pitch_range,
            },
        )
        .await
    {
        Ok(pcm) if !pcm.is_empty() => {
            if !stream.audio_started {
                protocol::write_event(writer, &audio_start(rate, SAMPLE_WIDTH, CHANNELS)).await?;
                stream.audio_started = true;
            }
            write_audio_chunks(writer, rate, &pcm).await?;
        }
        Ok(_) => {}
        Err(e) => {
            error!(%e, "chunk synthesis error");
            protocol::write_event(writer, &error_event(&e)).await?;
        }
    }
    Ok(())
}

/// Classic (non-streaming) utterance: one audio-start, chunks, one audio-stop.
async fn send_audio<W: AsyncWrite + Unpin>(
    writer: &mut W,
    rate: u32,
    pcm: &[u8],
) -> Result<(), ProtocolError> {
    protocol::write_event(writer, &audio_start(rate, SAMPLE_WIDTH, CHANNELS)).await?;
    write_audio_chunks(writer, rate, pcm).await?;
    protocol::write_event(writer, &audio_stop()).await?;
    Ok(())
}

/// Write audio-chunk events only (no start/stop framing).
async fn write_audio_chunks<W: AsyncWrite + Unpin>(
    writer: &mut W,
    rate: u32,
    pcm: &[u8],
) -> Result<(), ProtocolError> {
    for piece in pcm.chunks(CHUNK_BYTES) {
        protocol::write_event(
            writer,
            &audio_chunk(rate, SAMPLE_WIDTH, CHANNELS, piece.to_vec()),
        )
        .await?;
    }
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

/// Speed / pitch for an event: a valid `speed` / `pitch_shift` field wins,
/// otherwise the configured defaults apply. The engine clamps both. Pitch range
/// has no protocol field, so it always comes from the settings.
fn extract_params(data: &Value, defaults: SynthParams) -> SynthParams {
    SynthParams {
        speed: extract_number(data, "speed").unwrap_or(defaults.speed),
        pitch_shift: extract_number(data, "pitch_shift").unwrap_or(defaults.pitch_shift),
        pitch_range: defaults.pitch_range,
    }
}

/// Read a finite numeric field, ignoring strings and other junk.
fn extract_number(data: &Value, key: &str) -> Option<f32> {
    let v = data.get(key)?.as_f64()? as f32;
    v.is_finite().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn f32_to_s16le_handles_bounds() {
        assert_eq!(f32_to_s16le(&[-1.0]), vec![0x01, 0x80]); // -32767
        assert_eq!(f32_to_s16le(&[1.0]), vec![0xff, 0x7f]); // 32767
        assert_eq!(f32_to_s16le(&[0.0]), vec![0x00, 0x00]);
        assert_eq!(f32_to_s16le(&[]), Vec::<u8>::new());
    }

    #[test]
    fn f32_to_s16le_clamps_out_of_range() {
        assert_eq!(f32_to_s16le(&[9.0]), f32_to_s16le(&[1.0]));
        assert_eq!(f32_to_s16le(&[-9.0]), f32_to_s16le(&[-1.0]));
    }

    #[test]
    fn normalize_voice_maps_openai_names() {
        for female in ["F2", "f2", "female", "F", "alloy", "Nova", "shimmer"] {
            assert_eq!(normalize_voice(female), "F2");
        }
        for male in ["M2", "m2", "male", "M", "echo", "Onyx", "fable"] {
            assert_eq!(normalize_voice(male), "M2");
        }
        assert_eq!(normalize_voice(""), "F2");
        assert_eq!(normalize_voice(" custom "), "CUSTOM");
    }

    #[test]
    fn extract_voice_prefers_string_then_name() {
        assert_eq!(extract_voice(&json!({"voice": "M2"}), "F2"), "M2");
        assert_eq!(extract_voice(&json!({"voice": {"name": "M2"}}), "F2"), "M2");
        assert_eq!(extract_voice(&json!({}), "F2"), "F2");
        assert_eq!(extract_voice(&json!({"voice": 3}), "F2"), "F2");
    }

    #[test]
    fn extract_params_falls_back_to_configured_defaults() {
        let defaults = SynthParams {
            speed: 0.8,
            pitch_shift: 2.0,
            pitch_range: 1.5,
        };
        // A valid field wins over the default.
        assert_eq!(
            extract_params(&json!({"speed": 1.5, "pitch_shift": -3.0}), defaults),
            SynthParams {
                speed: 1.5,
                pitch_shift: -3.0,
                pitch_range: 1.5
            }
        );
        // Missing or non-numeric fields fall back individually.
        assert_eq!(extract_params(&json!({}), defaults), defaults);
        assert_eq!(
            extract_params(&json!({"speed": "fast", "pitch_shift": null}), defaults),
            defaults
        );
        assert_eq!(
            extract_params(&json!({"pitch_shift": 1.25}), defaults),
            SynthParams {
                speed: 0.8,
                pitch_shift: 1.25,
                pitch_range: 1.5
            }
        );
    }

    #[test]
    fn clamp_speed_keeps_the_engine_range() {
        assert_eq!(clamp_speed(1.0), 1.0);
        assert_eq!(clamp_speed(0.25), 0.25);
        assert_eq!(clamp_speed(4.0), 4.0);
        assert_eq!(clamp_speed(0.1), 0.25);
        assert_eq!(clamp_speed(9.0), 4.0);
    }

    #[test]
    fn clamp_pitch_shift_allows_one_octave_each_way() {
        assert_eq!(clamp_pitch_shift(0.0), 0.0);
        assert_eq!(clamp_pitch_shift(-12.0), -12.0);
        assert_eq!(clamp_pitch_shift(12.0), 12.0);
        assert_eq!(clamp_pitch_shift(-99.0), -12.0);
        assert_eq!(clamp_pitch_shift(99.0), 12.0);
    }

    #[test]
    fn clamp_pitch_range_keeps_zero_to_three() {
        assert_eq!(clamp_pitch_range(1.0), 1.0);
        assert_eq!(clamp_pitch_range(0.0), 0.0);
        assert_eq!(clamp_pitch_range(3.0), 3.0);
        assert_eq!(clamp_pitch_range(-1.5), 0.0);
        assert_eq!(clamp_pitch_range(5.0), 3.0);
    }

    #[test]
    fn engine_options_carry_the_configured_pitch_range() {
        // The engine must see the configured pitch range, clamped (1.0 stays).
        let options = engine_options(SynthParams {
            speed: 1.0,
            pitch_shift: 0.0,
            pitch_range: 2.0,
        });
        assert_eq!(options.pitch_range, 2.0);

        // Out-of-range values are clamped exactly like the startup warning says.
        assert_eq!(
            engine_options(SynthParams {
                speed: 1.0,
                pitch_shift: 0.0,
                pitch_range: 5.0
            })
            .pitch_range,
            PITCH_RANGE_MAX
        );
        assert_eq!(
            engine_options(SynthParams {
                speed: 1.0,
                pitch_shift: 0.0,
                pitch_range: -1.0
            })
            .pitch_range,
            PITCH_RANGE_MIN
        );

        // Neutral params still reproduce the v0.2.7 engine call.
        let neutral = engine_options(SynthParams::default());
        assert_eq!(neutral.speed, 1.0);
        assert_eq!(neutral.pitch_shift, 0.0);
        assert_eq!(neutral.pitch_range, 1.0);
        assert_eq!(neutral.seed, 0);
    }

    #[test]
    fn synth_params_default_keeps_the_model_intonation() {
        assert_eq!(
            SynthParams::default(),
            SynthParams {
                speed: 1.0,
                pitch_shift: 0.0,
                pitch_range: 1.0,
            }
        );
    }

    #[test]
    fn extract_params_keeps_pitch_range_from_settings_only() {
        // The protocol has no pitch_range field; even a stray one is ignored.
        let defaults = SynthParams {
            speed: 1.0,
            pitch_shift: 0.0,
            pitch_range: 2.0,
        };
        assert_eq!(
            extract_params(&json!({"pitch_range": 0.0}), defaults).pitch_range,
            2.0
        );
    }

    #[test]
    fn drain_ready_splits_on_sentence_boundaries() {
        let mut buf = String::from("Hello there. How are you?");
        assert_eq!(
            drain_ready(&mut buf, 200),
            vec!["Hello there.", "How are you?"]
        );
        assert!(buf.is_empty());

        let mut buf = String::from("Hi!Really?\n");
        assert_eq!(drain_ready(&mut buf, 200), vec!["Hi!", "Really?"]);
    }

    #[test]
    fn drain_ready_keeps_incomplete_tail() {
        let mut buf = String::from("Hello. World");
        assert_eq!(drain_ready(&mut buf, 200), vec!["Hello."]);
        assert_eq!(buf, " World");
    }

    #[test]
    fn drain_ready_flushes_long_text_without_boundary() {
        let mut buf = "a".repeat(260);
        let segments = drain_ready(&mut buf, 200);
        // Only the over-long head is flushed; the 60-char tail waits for the
        // next boundary or synthesize-stop.
        assert_eq!(segments, vec!["a".repeat(200)]);
        assert_eq!(buf.chars().count(), 60);
    }

    #[test]
    fn drain_ready_ignores_whitespace_only_segments() {
        let mut buf = String::from("  .  ");
        // The boundary segment is trimmed; surrounding blanks are not audio.
        assert_eq!(drain_ready(&mut buf, 200), vec!["."]);
        // Trailing blanks stay buffered; they never become audio on their own.
        assert!(buf.trim().is_empty());
    }

    #[test]
    fn drain_ready_handles_multibyte_text() {
        let mut buf = String::from("你好世界。");
        // No ASCII boundary: stays buffered.
        assert!(drain_ready(&mut buf, 200).is_empty());
        // Long enough → split on char boundary, not byte boundary.
        let mut buf = "你".repeat(250);
        let segments = drain_ready(&mut buf, 200);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].chars().count(), 200);
        assert_eq!(buf.chars().count(), 50);
    }

    #[test]
    fn stream_state_start_resets_buffer_and_framing() {
        let mut s = StreamState {
            audio_started: true,
            buffer: String::from("stale"),
            ..Default::default()
        };
        s.start(
            "M2".into(),
            SynthParams {
                speed: 1.25,
                pitch_shift: -2.0,
                pitch_range: 0.5,
            },
        );
        assert!(s.active);
        assert!(!s.audio_started);
        assert!(s.buffer.is_empty());
        assert_eq!(s.voice, "M2");
        assert_eq!(s.speed, 1.25);
        assert_eq!(s.pitch_shift, -2.0);
        assert_eq!(s.pitch_range, 0.5);
    }
}
