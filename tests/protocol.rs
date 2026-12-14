//! Protocol framing tests: write → read roundtrips and odd-but-legal frames.

use bytes::BytesMut;
use serde_json::json;
use tokio::io::{duplex, AsyncWriteExt};
use wyoming_voca::protocol::{audio_chunk, read_event, write_event, Event, ProtocolError};

/// Feed raw bytes, then read the first event back.
async fn read_raw(raw: &[u8]) -> Result<Event, ProtocolError> {
    let (mut tx, mut rx) = duplex(8192);
    tx.write_all(raw).await.unwrap();
    tx.shutdown().await.unwrap();
    let mut buf = BytesMut::new();
    read_event(&mut rx, &mut buf).await
}

#[tokio::test]
async fn header_only_event() {
    let event = read_raw(b"{\"type\":\"describe\"}\n").await.unwrap();
    assert_eq!(event.type_, "describe");
    assert_eq!(event.data, json!({}));
    assert!(event.payload.is_empty());
}

#[tokio::test]
async fn header_with_data() {
    let event = read_raw(b"{\"type\":\"synthesize\",\"data\":{\"text\":\"hi\"}}\n")
        .await
        .unwrap();
    assert_eq!(event.type_, "synthesize");
    assert_eq!(event.data["text"], "hi");
}

#[tokio::test]
async fn empty_lines_are_skipped() {
    let event = read_raw(b"\n\n{\"type\":\"ping\"}\n").await.unwrap();
    assert_eq!(event.type_, "ping");
}

#[tokio::test]
async fn data_length_fragment_is_merged() {
    let extra = serde_json::to_vec(&json!({"b": 2})).unwrap();
    let header = format!(
        "{{\"type\":\"x\",\"data\":{{\"a\":1}},\"data_length\":{}}}\n",
        extra.len()
    );
    let mut raw = header.into_bytes();
    raw.extend_from_slice(&extra);

    let event = read_raw(&raw).await.unwrap();
    assert_eq!(event.data, json!({"a": 1, "b": 2}));
}

#[tokio::test]
async fn payload_length_binary_is_read() {
    let mut raw = b"{\"type\":\"audio-chunk\",\"payload_length\":4}\n".to_vec();
    raw.extend_from_slice(&[1, 2, 3, 4]);
    let event = read_raw(&raw).await.unwrap();
    assert_eq!(event.type_, "audio-chunk");
    assert_eq!(event.payload, vec![1, 2, 3, 4]);
}

#[tokio::test]
async fn truncated_payload_is_closed_error() {
    let raw = b"{\"type\":\"audio-chunk\",\"payload_length\":4}\n\x01\x02";
    let err = read_raw(raw).await.unwrap_err();
    assert!(matches!(err, ProtocolError::Closed), "got {err:?}");
}

#[tokio::test]
async fn invalid_header_is_reported() {
    let err = read_raw(b"not json\n").await.unwrap_err();
    assert!(
        matches!(err, ProtocolError::InvalidHeader(_)),
        "got {err:?}"
    );
}

#[tokio::test]
async fn write_read_roundtrip_audio_chunk() {
    let (mut tx, mut rx) = duplex(8192);
    let event = audio_chunk(24_000, 2, 1, vec![9, 8, 7, 6]);
    write_event(&mut tx, &event).await.unwrap();

    let mut buf = BytesMut::new();
    let back = read_event(&mut rx, &mut buf).await.unwrap();
    assert_eq!(back.type_, "audio-chunk");
    assert_eq!(back.payload, vec![9, 8, 7, 6]);
    assert_eq!(back.data["rate"], 24_000);
    assert_eq!(back.data["width"], 2);
    assert_eq!(back.data["channels"], 1);
}

#[tokio::test]
async fn write_read_roundtrip_header_only() {
    let (mut tx, mut rx) = duplex(8192);
    write_event(&mut tx, &Event::new("audio-stop"))
        .await
        .unwrap();

    let mut buf = BytesMut::new();
    let back = read_event(&mut rx, &mut buf).await.unwrap();
    assert_eq!(back.type_, "audio-stop");
    assert_eq!(back.data, json!({}));
    assert!(back.payload.is_empty());
}

#[tokio::test]
async fn two_events_back_to_back() {
    let (mut tx, mut rx) = duplex(8192);
    write_event(&mut tx, &Event::new("a")).await.unwrap();
    write_event(&mut tx, &Event::new("b")).await.unwrap();

    let mut buf = BytesMut::new();
    assert_eq!(read_event(&mut rx, &mut buf).await.unwrap().type_, "a");
    assert_eq!(read_event(&mut rx, &mut buf).await.unwrap().type_, "b");
}
