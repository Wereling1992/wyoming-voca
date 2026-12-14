//! Minimal Wyoming protocol framing (JSONL header + optional binary payload).
//!
//! Wire format (what Home Assistant speaks):
//!   {"type":"...","data":{...},"payload_length":N}\n
//!   <N bytes of PCM if payload_length > 0>

use bytes::BytesMut;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid header: {0}")]
    InvalidHeader(String),
    #[error("connection closed")]
    Closed,
}

/// A single Wyoming event.
#[derive(Debug, Clone)]
pub struct Event {
    pub type_: String,
    pub data: Value,
    pub payload: Vec<u8>,
}

impl Event {
    pub fn new(type_: impl Into<String>) -> Self {
        Self {
            type_: type_.into(),
            data: Value::Object(Default::default()),
            payload: Vec::new(),
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = data;
        self
    }

    pub fn with_payload(mut self, payload: Vec<u8>) -> Self {
        self.payload = payload;
        self
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Header {
    #[serde(rename = "type")]
    type_: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload_length: Option<u64>,
}

/// Read one complete event from an async reader.
pub async fn read_event<R: AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut BytesMut,
) -> Result<Event, ProtocolError> {
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line = buf.split_to(pos + 1);
            let line = &line[..line.len() - 1];
            if line.is_empty() {
                continue;
            }
            let header: Header = serde_json::from_slice(line)
                .map_err(|e| ProtocolError::InvalidHeader(e.to_string()))?;

            let mut data = header.data.unwrap_or(Value::Object(Default::default()));

            if let Some(dl) = header.data_length {
                let need = dl as usize;
                while buf.len() < need {
                    let n = reader.read_buf(buf).await?;
                    if n == 0 {
                        return Err(ProtocolError::Closed);
                    }
                }
                let data_bytes = buf.split_to(need);
                let extra: Value = serde_json::from_slice(&data_bytes)?;
                match (&mut data, extra) {
                    (Value::Object(base), Value::Object(extra_map)) => {
                        for (k, v) in extra_map {
                            base.insert(k, v);
                        }
                    }
                    (_, other) => {
                        data = other;
                    }
                }
            }

            let mut payload = Vec::new();
            if let Some(pl) = header.payload_length {
                let need = pl as usize;
                while buf.len() < need {
                    let n = reader.read_buf(buf).await?;
                    if n == 0 {
                        return Err(ProtocolError::Closed);
                    }
                }
                payload = buf.split_to(need).to_vec();
            }

            return Ok(Event {
                type_: header.type_,
                data,
                payload,
            });
        }

        let n = reader.read_buf(buf).await?;
        if n == 0 {
            return Err(ProtocolError::Closed);
        }
    }
}

/// Write one event to an async writer.
pub async fn write_event<W: AsyncWrite + Unpin>(
    writer: &mut W,
    event: &Event,
) -> Result<(), ProtocolError> {
    let header = Header {
        type_: event.type_.clone(),
        data: if event.data.is_null()
            || event
                .data
                .as_object()
                .map(|o| o.is_empty())
                .unwrap_or(false)
        {
            None
        } else {
            Some(event.data.clone())
        },
        data_length: None,
        payload_length: if event.payload.is_empty() {
            None
        } else {
            Some(event.payload.len() as u64)
        },
    };

    let mut line = serde_json::to_vec(&header)?;
    line.push(b'\n');
    writer.write_all(&line).await?;

    if !event.payload.is_empty() {
        writer.write_all(&event.payload).await?;
    }
    writer.flush().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Convenience constructors
// ---------------------------------------------------------------------------

/// Build the `info` event advertised by `describe`.
///
/// `voices` comes from the model config (`tts.model.config.speakers`); every
/// voice is American English.
pub fn info_tts(name: &str, version: &str, voices: &[String]) -> Event {
    let voice_list: Vec<Value> = voices
        .iter()
        .map(|n| {
            json!({
                "name": n,
                "attribution": {
                    "name": "sultson/voca (tiny-voca)",
                    "url": "https://github.com/sultson/voca"
                },
                "installed": true,
                "description": format!("American English voice {}", n),
                "version": version,
                "languages": ["en_US"],
            })
        })
        .collect();

    Event::new("info").with_data(json!({
        "tts": [{
            "name": name,
            "attribution": {
                "name": "sultson/voca",
                "url": "https://github.com/sultson/voca"
            },
            "installed": true,
            "description": "Extremely fast English TTS (4.5M params, CPU-only)",
            "version": version,
            "voices": voice_list,
            "supports_synthesize_streaming": true,
        }]
    }))
}

pub fn audio_start(rate: u32, width: u32, channels: u32) -> Event {
    Event::new("audio-start").with_data(json!({
        "rate": rate,
        "width": width,
        "channels": channels,
    }))
}

pub fn audio_chunk(rate: u32, width: u32, channels: u32, pcm: Vec<u8>) -> Event {
    Event::new("audio-chunk")
        .with_data(json!({
            "rate": rate,
            "width": width,
            "channels": channels,
        }))
        .with_payload(pcm)
}

pub fn audio_stop() -> Event {
    Event::new("audio-stop")
}

pub fn synthesize_stopped() -> Event {
    Event::new("synthesize-stopped")
}

pub fn error_event(text: &str) -> Event {
    Event::new("error").with_data(json!({ "text": text }))
}
