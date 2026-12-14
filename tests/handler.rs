//! Handler-level tests with a fake TTS backend (no model weights needed).
//!
//! The real inference path is NOT covered here: `Engine` needs safetensors
//! weights that CI does not download. These tests pin the protocol timeline,
//! chunk buffering and stop/error behaviour.

use bytes::BytesMut;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::{duplex, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};
use tokio::task::JoinHandle;
use tokio::time::{timeout, Duration};
use wyoming_voca::handler::{handle_connection, BoxFuture, Synth};
use wyoming_voca::protocol::{read_event, write_event, Event, ProtocolError};

const RATE: u32 = 24_000;
/// Fake PCM: 8 bytes, i.e. one audio-chunk event.
const FAKE_PCM: usize = 8;

struct FakeEngine {
    fail: bool,
}

impl Synth for FakeEngine {
    fn sample_rate(&self) -> u32 {
        RATE
    }

    fn voices(&self) -> Vec<String> {
        vec!["F2".into(), "M2".into()]
    }

    fn synthesize<'a>(
        &'a self,
        _text: String,
        _voice: String,
        _speed: f32,
    ) -> BoxFuture<'a, Result<Vec<u8>, String>> {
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
    _handle: JoinHandle<Result<(), ProtocolError>>,
}

impl Client {
    fn new(fail: bool) -> Self {
        let (client, server) = duplex(64 * 1024);
        let (server_reader, server_writer) = tokio::io::split(server);
        let (reader, writer) = tokio::io::split(client);
        let engine: Arc<dyn Synth> = Arc::new(FakeEngine { fail });
        let handle =
            tokio::spawn(
                async move { handle_connection(server_reader, server_writer, engine).await },
            );
        Self {
            reader,
            writer,
            buf: BytesMut::new(),
            _handle: handle,
        }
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
