//! Handler-level tests with a fake TTS backend (no model weights needed).
//!
//! The real inference path is NOT covered here: `Engine` needs safetensors
//! weights that CI does not download. These tests pin the protocol timeline,
//! chunk buffering and stop/error behaviour.

use bytes::BytesMut;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{duplex, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout, Duration};
use wyoming_voca::handler::{
    handle_connection, handle_connection_with_limits, BoxFuture, ConnectionLimits, Synth,
    SynthParams,
};
use wyoming_voca::protocol::{read_event, write_event, Event, ProtocolError};

const RATE: u32 = 24_000;
/// Fake PCM: 8 bytes, i.e. one audio-chunk event.
const FAKE_PCM: usize = 8;

struct FakeEngine {
    fail: bool,
    default_voice: String,
    default_params: SynthParams,
    /// Voices requested by the handler, in order.
    seen: std::sync::Mutex<Vec<String>>,
    /// Speed / pitch requested by the handler, in order.
    seen_params: std::sync::Mutex<Vec<SynthParams>>,
}

impl Synth for FakeEngine {
    fn sample_rate(&self) -> u32 {
        RATE
    }

    fn voices(&self) -> Vec<String> {
        vec!["F2".into(), "M2".into()]
    }

    fn default_voice(&self) -> &str {
        &self.default_voice
    }

    fn default_params(&self) -> SynthParams {
        self.default_params
    }

    fn synthesize<'a>(
        &'a self,
        _text: String,
        voice: String,
        params: SynthParams,
    ) -> BoxFuture<'a, Result<Vec<u8>, String>> {
        self.seen.lock().unwrap().push(voice);
        self.seen_params.lock().unwrap().push(params);
        let fail = self.fail;
        Box::pin(async move {
            if fail {
                Err("boom".into())
            } else {
                Ok(vec![0u8; FAKE_PCM])
            }
        })
    }
}

struct Client {
    reader: ReadHalf<DuplexStream>,
    writer: WriteHalf<DuplexStream>,
    buf: BytesMut,
    engine: Arc<FakeEngine>,
    _handle: JoinHandle<Result<(), ProtocolError>>,
}

impl Client {
    fn new(fail: bool) -> Self {
        Self::with_default_voice(fail, "F2")
    }

    fn with_default_voice(fail: bool, default_voice: &str) -> Self {
        Self::with_settings(fail, default_voice, SynthParams::default())
    }

    fn with_settings(fail: bool, default_voice: &str, default_params: SynthParams) -> Self {
        let (client, server) = duplex(64 * 1024);
        let (server_reader, server_writer) = tokio::io::split(server);
        let (reader, writer) = tokio::io::split(client);
        let engine = Arc::new(FakeEngine {
            fail,
            default_voice: default_voice.to_string(),
            default_params,
            seen: std::sync::Mutex::new(Vec::new()),
            seen_params: std::sync::Mutex::new(Vec::new()),
        });
        let handler_engine: Arc<dyn Synth> = Arc::clone(&engine) as Arc<dyn Synth>;
        let handle = tokio::spawn(async move {
            handle_connection(server_reader, server_writer, handler_engine).await
        });
        Self {
            reader,
            writer,
            buf: BytesMut::new(),
            engine,
            _handle: handle,
        }
    }

    fn seen_voices(&self) -> Vec<String> {
        self.engine.seen.lock().unwrap().clone()
    }

    fn seen_params(&self) -> Vec<SynthParams> {
        self.engine.seen_params.lock().unwrap().clone()
    }

    async fn send(&mut self, type_: &str, data: Value) {
        let event = Event::new(type_).with_data(data);
        write_event(&mut self.writer, &event).await.unwrap();
    }

    async fn next(&mut self) -> Event {
        timeout(
            Duration::from_secs(2),
            read_event(&mut self.reader, &mut self.buf),
        )
        .await
        .expect("timed out waiting for event")
        .expect("read_event failed")
    }

    /// Read until `synthesize-stopped`, returning the event types seen.
    async fn drain_until_stopped(&mut self) -> Vec<String> {
        let mut types = Vec::new();
        loop {
            let event = self.next().await;
            let is_stopped = event.type_ == "synthesize-stopped";
            types.push(event.type_);
            if is_stopped {
                return types;
            }
        }
    }
}

fn count(types: &[String], name: &str) -> usize {
    types.iter().filter(|t| t.as_str() == name).count()
}

#[tokio::test]
async fn describe_uses_engine_voices() {
    let mut client = Client::new(false);
    client.send("describe", json!({})).await;

    let info = client.next().await;
    assert_eq!(info.type_, "info");
    let voices = info.data["tts"][0]["voices"].as_array().unwrap();
    let names: Vec<&str> = voices.iter().map(|v| v["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["F2", "M2"]);
    assert_eq!(voices[0]["languages"][0], "en_US");
}

#[tokio::test]
async fn classic_synthesize_keeps_one_audio_pair() {
    let mut client = Client::new(false);
    client
        .send("synthesize", json!({"text": "Hello world", "voice": "M2"}))
        .await;

    let mut types = Vec::new();
    loop {
        let event = client.next().await;
        let stop = event.type_ == "audio-stop";
        types.push(event.type_);
        if stop {
            break;
        }
    }
    assert_eq!(types.first().unwrap(), "audio-start");
    assert_eq!(types.last().unwrap(), "audio-stop");
    assert_eq!(count(&types, "audio-start"), 1);
    assert_eq!(count(&types, "audio-stop"), 1);
    assert_eq!(count(&types, "audio-chunk"), 1);
}

#[tokio::test]
async fn streaming_buffers_until_sentence_boundary() {
    let mut client = Client::new(false);
    client
        .send("synthesize-start", json!({"voice": "M2"}))
        .await;
    client
        .send("synthesize-chunk", json!({"text": "Hello"}))
        .await;
    // No boundary yet → nothing is synthesized. A describe reply proves the
    // chunk was processed and produced no audio first.
    client.send("describe", json!({})).await;
    assert_eq!(client.next().await.type_, "info");

    client
        .send("synthesize-chunk", json!({"text": " world. More"}))
        .await;
    let start = client.next().await;
    assert_eq!(start.type_, "audio-start");
    assert_eq!(client.next().await.type_, "audio-chunk");
    assert_eq!(start.data["rate"], RATE);

    client.send("synthesize-stop", json!({})).await;
    let tail = client.drain_until_stopped().await;
    // "More" was flushed at stop; still one pair overall.
    assert_eq!(
        tail,
        vec!["audio-chunk", "audio-stop", "synthesize-stopped"]
    );
}

#[tokio::test]
async fn streaming_single_start_stop_pair_for_two_sentences() {
    let mut client = Client::new(false);
    client.send("synthesize-start", json!({})).await;
    client
        .send("synthesize-chunk", json!({"text": "One. Two. "}))
        .await;
    client.send("synthesize-stop", json!({})).await;

    let types = client.drain_until_stopped().await;
    assert_eq!(
        types,
        vec![
            "audio-start",
            "audio-chunk",
            "audio-chunk",
            "audio-stop",
            "synthesize-stopped"
        ]
    );
}

#[tokio::test]
async fn streaming_empty_session_still_closes_pair() {
    let mut client = Client::new(false);
    client.send("synthesize-start", json!({})).await;
    client.send("synthesize-stop", json!({})).await;

    let types = client.drain_until_stopped().await;
    assert_eq!(
        types,
        vec!["audio-start", "audio-stop", "synthesize-stopped"]
    );
}

#[tokio::test]
async fn chunk_without_start_is_ignored() {
    let mut client = Client::new(false);
    client
        .send("synthesize-chunk", json!({"text": "Orphan. "}))
        .await;
    client.send("describe", json!({})).await;

    assert_eq!(client.next().await.type_, "info");
}

#[tokio::test]
async fn synthesize_inside_streaming_is_ignored() {
    let mut client = Client::new(false);
    client.send("synthesize-start", json!({})).await;
    client
        .send("synthesize", json!({"text": "Should be ignored."}))
        .await;
    client.send("describe", json!({})).await;

    assert_eq!(client.next().await.type_, "info");
}

#[tokio::test]
async fn chunk_error_is_reported_and_session_still_closes() {
    let mut client = Client::new(true);
    client.send("synthesize-start", json!({})).await;
    client
        .send("synthesize-chunk", json!({"text": "Boom. "}))
        .await;

    let error = client.next().await;
    assert_eq!(error.type_, "error");
    assert_eq!(error.data["text"], "boom");

    client.send("synthesize-stop", json!({})).await;
    let types = client.drain_until_stopped().await;
    assert_eq!(
        types,
        vec!["audio-start", "audio-stop", "synthesize-stopped"]
    );
}

#[tokio::test]
async fn client_close_ends_connection() {
    let mut client = Client::new(false);
    client.send("describe", json!({})).await;
    assert_eq!(client.next().await.type_, "info");
    client.writer.shutdown().await.unwrap();
    // Handler task finishes; give it a moment to be observed.
    let handle = client._handle;
    let result = timeout(Duration::from_secs(2), handle)
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_ok(), "handler returned {result:?}");
}

#[tokio::test]
async fn classic_synthesize_uses_configured_default_voice() {
    for default in ["F2", "M2"] {
        let mut client = Client::with_default_voice(false, default);
        client
            .send("synthesize", json!({"text": "Hello world"}))
            .await;
        loop {
            if client.next().await.type_ == "audio-stop" {
                break;
            }
        }
        assert_eq!(client.seen_voices(), vec![default.to_string()]);
    }
}

#[tokio::test]
async fn streaming_uses_configured_default_voice() {
    for default in ["F2", "M2"] {
        let mut client = Client::with_default_voice(false, default);
        client.send("synthesize-start", json!({})).await;
        client
            .send("synthesize-chunk", json!({"text": "Hi."}))
            .await;
        client.send("synthesize-stop", json!({})).await;
        let _ = client.drain_until_stopped().await;
        assert_eq!(client.seen_voices(), vec![default.to_string()]);
    }
}

#[tokio::test]
async fn explicit_voice_overrides_configured_default() {
    let mut client = Client::with_default_voice(false, "F2");
    client
        .send("synthesize", json!({"text": "Hello", "voice": "M2"}))
        .await;
    loop {
        if client.next().await.type_ == "audio-stop" {
            break;
        }
    }
    assert_eq!(client.seen_voices(), vec!["M2".to_string()]);
}

#[tokio::test]
async fn classic_synthesize_uses_configured_speed_and_pitch() {
    let mut client = Client::with_settings(
        false,
        "F2",
        SynthParams {
            speed: 0.8,
            pitch_shift: -2.0,
            pitch_range: 1.5,
        },
    );
    client
        .send("synthesize", json!({"text": "Hello world"}))
        .await;
    loop {
        if client.next().await.type_ == "audio-stop" {
            break;
        }
    }
    assert_eq!(
        client.seen_params(),
        vec![SynthParams {
            speed: 0.8,
            pitch_shift: -2.0,
            pitch_range: 1.5
        }]
    );
}

#[tokio::test]
async fn event_speed_and_pitch_override_configured_defaults() {
    let mut client = Client::with_settings(
        false,
        "F2",
        SynthParams {
            speed: 0.8,
            pitch_shift: -2.0,
            pitch_range: 1.5,
        },
    );
    client
        .send(
            "synthesize",
            json!({"text": "Hello", "speed": 1.5, "pitch_shift": 3.0}),
        )
        .await;
    loop {
        if client.next().await.type_ == "audio-stop" {
            break;
        }
    }
    assert_eq!(
        client.seen_params(),
        vec![SynthParams {
            speed: 1.5,
            pitch_shift: 3.0,
            pitch_range: 1.5
        }]
    );
}

#[tokio::test]
async fn streaming_carries_settings_and_event_overrides() {
    // First segment uses the configured defaults; a fresh session carries its
    // own event values.
    let mut client = Client::with_settings(
        false,
        "F2",
        SynthParams {
            speed: 1.2,
            pitch_shift: 1.0,
            pitch_range: 0.5,
        },
    );
    client.send("synthesize-start", json!({})).await;
    client
        .send("synthesize-chunk", json!({"text": "One. "}))
        .await;
    client.send("synthesize-stop", json!({})).await;
    let _ = client.drain_until_stopped().await;

    client
        .send(
            "synthesize-start",
            json!({"speed": 2.0, "pitch_shift": -4.0}),
        )
        .await;
    client
        .send("synthesize-chunk", json!({"text": "Two. "}))
        .await;
    client.send("synthesize-stop", json!({})).await;
    let _ = client.drain_until_stopped().await;

    assert_eq!(
        client.seen_params(),
        vec![
            SynthParams {
                speed: 1.2,
                pitch_shift: 1.0,
                pitch_range: 0.5
            },
            SynthParams {
                speed: 2.0,
                pitch_shift: -4.0,
                pitch_range: 0.5
            }
        ]
    );
}

fn mock_engine(default_voice: &str) -> Arc<dyn Synth> {
    Arc::new(FakeEngine {
        fail: false,
        default_voice: default_voice.to_string(),
        default_params: SynthParams::default(),
        seen: std::sync::Mutex::new(Vec::new()),
        seen_params: std::sync::Mutex::new(Vec::new()),
    })
}

#[tokio::test]
async fn first_event_timeout_closes_silent_connection() {
    let (_client, server) = duplex(1024);
    let (server_reader, server_writer) = tokio::io::split(server);
    let limits = ConnectionLimits {
        first_event: Duration::from_millis(50),
        idle: Duration::from_secs(5),
    };

    let started = Instant::now();
    let result = timeout(
        Duration::from_secs(2),
        handle_connection_with_limits(server_reader, server_writer, mock_engine("F2"), limits),
    )
    .await
    .expect("handler should close a silent connection");

    assert!(result.is_ok());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn established_connection_uses_idle_timeout_not_first_event() {
    let (mut client, server) = duplex(64 * 1024);
    let (server_reader, server_writer) = tokio::io::split(server);
    let limits = ConnectionLimits {
        first_event: Duration::from_millis(50),
        idle: Duration::from_secs(5),
    };
    let handle = tokio::spawn(handle_connection_with_limits(
        server_reader,
        server_writer,
        mock_engine("F2"),
        limits,
    ));

    let mut buf = bytes::BytesMut::new();
    write_event(&mut client, &Event::new("describe"))
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), read_event(&mut client, &mut buf))
            .await
            .expect("first describe timed out")
            .unwrap()
            .type_,
        "info"
    );

    // Silence well past the first-event window: the connection must survive.
    sleep(Duration::from_millis(150)).await;

    write_event(&mut client, &Event::new("describe"))
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), read_event(&mut client, &mut buf))
            .await
            .expect("second describe timed out (connection was closed too early)")
            .unwrap()
            .type_,
        "info"
    );
    assert!(!handle.is_finished());
}
