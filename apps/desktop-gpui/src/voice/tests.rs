//! What happens to audio after the microphone, fed injected samples: chunking, the batch upload
//! through the client, the live stream over a real socket, and where the transcript lands.

use super::capture::{Capture, CaptureEvent};
use super::speech::{CloudProvider, TranscriptionOptions};
use super::state::{Commit, Draft, resolve_commit};
use super::stream::{Input, Output, Preview};
use super::wire;
use crate::client::{Command, RawBody};
use crate::environment::EnvId;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio_tungstenite::tungstenite::Message;

/// A second of a 440 Hz tone at 48 kHz, as a microphone callback would deliver it.
fn tone() -> Vec<f32> {
    (0..48_000)
        .map(|i| (2. * std::f32::consts::PI * 440. * i as f32 / 48_000.).sin() * 0.3)
        .collect()
}

/// The 16 kHz chunks a fake capture produces for `samples`, fed in 10 ms callbacks.
fn captured(samples: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let (capture, mut input) = Capture::fake(48_000);
    capture.start();
    for block in samples.chunks(480) {
        input.feed(block);
    }
    capture.stop();
    input.feed(&[]);
    let (mut pcm, mut levels) = (Vec::new(), Vec::new());
    while let Ok(event) = capture.events.try_recv() {
        match event {
            CaptureEvent::Pcm(chunk) => {
                assert!(chunk.len() <= 8_000);
                pcm.extend(chunk);
            }
            CaptureEvent::Level(level) => levels.push(level),
            CaptureEvent::Stopped => break,
            other => panic!("{other:?}"),
        }
    }
    (pcm, levels)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn injected_audio_is_metered_and_resampled_to_16_khz() {
    let (pcm, levels) = captured(&tone());
    assert_eq!(pcm.len(), 16_000 + 20);
    assert_eq!(levels.len(), 20);
    assert!(levels.iter().all(|l| *l > 0.));
    let peak = pcm[100..16_000].iter().fold(0f32, |p, s| p.max(s.abs()));
    assert!((0.27..0.33).contains(&peak), "{peak}");
}

#[test]
fn a_batch_recording_uploads_framed_pcm_and_its_transcript_lands_at_the_caret() {
    let (pcm, _) = captured(&tone());
    let (commands, received) = async_channel::unbounded();
    let (_events_tx, events) = async_channel::unbounded();
    let client = crate::client::fake(commands, events).on(&EnvId::primary());
    let server = std::thread::spawn(move || {
        let Ok(Command::Raw { method, path, body: RawBody::Bytes(body), reply, .. }) = received.recv_blocking() else {
            panic!("expected the audio upload");
        };
        assert_eq!((method, path.as_str()), ("POST", "/api/voice/transcribe"));
        let length = u32::from_le_bytes(body[..4].try_into().unwrap()) as usize;
        let options: Value = serde_json::from_slice(&body[4..4 + length]).unwrap();
        let samples = (body.len() - 4 - length) / 4;
        let _ = reply.send_blocking(Ok(json!({"text": "  hello world "})));
        (options, samples)
    });
    let options = TranscriptionOptions {
        speech_language: "en".into(),
        speech_hints: vec!["T3 Code".into()],
        ..Default::default()
    };
    let text = runtime().block_on(wire::transcribe(&client, &pcm, &options)).unwrap();
    let (sent, samples) = server.join().unwrap();
    assert_eq!(samples, pcm.len());
    assert_eq!(sent["speechLanguage"], "en");
    assert_eq!(sent["speechHints"], json!(["T3 Code"]));
    let draft = Draft {
        owner_key: "thread:t1".into(),
        text: "Say".into(),
        selection: (3, 3),
    };
    assert_eq!(
        resolve_commit(&draft, Some(&draft), &text, "en"),
        Commit::Insert {
            text: "Say hello world".into(),
            cursor: 15,
        }
    );
}

#[test]
fn cloud_failures_carry_the_providers_message() {
    let (commands, received) = async_channel::unbounded();
    let (_events_tx, events) = async_channel::unbounded();
    let client = crate::client::fake(commands, events).on(&EnvId::primary());
    std::thread::spawn(move || {
        if let Ok(Command::Raw { path, reply, .. }) = received.recv_blocking() {
            assert_eq!(path, "/api/voice/cloud/openrouter/transcribe?model=openai%2Fwhisper-1");
            let _ = reply.send_blocking(Err((422, json!({"_tag": "CloudSpeechError", "provider": "openrouter", "reason": "rate-limit"}))));
        }
    });
    let error = runtime().block_on(wire::transcribe_cloud(
        &client,
        CloudProvider::OpenRouter,
        Some("openai/whisper-1"),
        &[0.; 160],
        &TranscriptionOptions::default(),
    ))
    .unwrap_err();
    assert_eq!(
        error.cloud_message().as_deref(),
        Some("OpenRouter reached a usage limit. Check the account's quota or try again later.")
    );
}

#[test]
fn a_live_recording_streams_injected_audio_and_finishes_with_the_transcript() {
    let (pcm, _) = captured(&tone());
    let expected = pcm.len() * 4;
    let runtime = runtime();
    let (received, finished) = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws/voice?wsTicket=t", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let start: Value = match socket.next().await {
                Some(Ok(Message::Text(text))) => serde_json::from_str(text.as_str()).unwrap(),
                other => panic!("{other:?}"),
            };
            assert_eq!(start["type"], "start");
            assert_eq!(start["options"]["speechLanguage"], "auto");
            socket.send(Message::text(r#"{"type":"ready"}"#)).await.unwrap();
            let mut bytes = 0;
            let mut revision = 0;
            while let Some(Ok(message)) = socket.next().await {
                match message {
                    Message::Binary(chunk) => {
                        assert!(chunk.len() <= 64_000);
                        bytes += chunk.len();
                        revision += 1;
                        let update = json!({"type": "update", "revision": revision, "text": {"committed": "hello ", "tentative": "wor"}});
                        socket.send(Message::text(update.to_string())).await.unwrap();
                    }
                    Message::Text(text) => {
                        assert_eq!(text.as_str(), r#"{"type":"finish"}"#);
                        socket.send(Message::text(r#"{"type":"finished","text":"hello world"}"#)).await.unwrap();
                        break;
                    }
                    _ => {}
                }
            }
            bytes
        });
        let (input_tx, input) = async_channel::unbounded();
        let (output, results) = async_channel::unbounded();
        tokio::spawn(super::stream::drive(
            url,
            TranscriptionOptions::default(),
            Arc::new(AtomicBool::new(true)),
            input,
            output,
        ));
        for chunk in pcm.chunks(8_000) {
            input_tx.send(Input::Feed(chunk.to_vec())).await.unwrap();
        }
        input_tx.send(Input::Finish).await.unwrap();
        let mut previews = Vec::new();
        let finished = loop {
            match results.recv().await.unwrap() {
                Output::Preview(preview) => previews.push(preview),
                Output::Final(result) => break result,
                Output::Error(error) => panic!("{error}"),
            }
        };
        assert_eq!(previews.last(), Some(&Preview { committed: "hello ".into(), tentative: "wor".into() }));
        (server.await.unwrap(), finished)
    });
    assert_eq!(received, expected);
    assert_eq!(finished.as_deref(), Ok("hello world"));
}

#[test]
fn a_dropped_live_socket_fails_the_recording() {
    let runtime = runtime();
    let errors = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws/voice?wsTicket=t", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = socket.next().await;
            let _ = socket.close(None).await;
        });
        let (_input_tx, input) = async_channel::unbounded();
        let (output, results) = async_channel::unbounded();
        tokio::spawn(super::stream::drive(url, TranscriptionOptions::default(), Arc::new(AtomicBool::new(true)), input, output));
        let mut seen = Vec::new();
        while let Ok(item) = results.recv().await {
            match item {
                Output::Error(error) => seen.push(error),
                Output::Final(result) => {
                    seen.push(result.unwrap_err());
                    break;
                }
                Output::Preview(_) => {}
            }
        }
        seen
    });
    assert_eq!(
        errors,
        [
            "The voice connection closed. Please record again.",
            "The voice connection closed. Please record again."
        ]
    );
}
