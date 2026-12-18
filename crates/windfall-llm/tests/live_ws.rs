//! Loopback WebSocket integration tests for Gemini Live and OpenAI Realtime backends.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;
use windfall_llm::live::{default_live_tools, LiveBackend, LiveEvent};
use windfall_llm::live_gemini::GeminiLiveBackend;
use windfall_llm::live_openai::OpenAiRealtimeBackend;
use windfall_llm::live_qwen::QwenOmniBackend;

#[test]
fn gemini_live_websocket_roundtrip() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut seen_key = None;
            let mut ws = tokio_tungstenite::accept_hdr_async(stream, |req: &Request, resp: Response| {
                seen_key = req
                    .headers()
                    .get("x-goog-api-key")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                Ok(resp)
            })
            .await
            .unwrap();
            assert_eq!(seen_key.as_deref(), Some("test-gemini-key"));

            // 1. Setup message
            let setup: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(setup["setup"]["model"], "models/gemini-2.5-flash");

            // 2. Client text + frame + audio
            let text_msg: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(text_msg["clientContent"]["turns"][0]["parts"][0]["text"], "click start");
            let frame_msg: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(frame_msg["realtimeInput"]["mediaChunks"][0]["mimeType"], "image/jpeg");
            let audio_msg: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(audio_msg["realtimeInput"]["mediaChunks"][0]["mimeType"], "audio/pcm;rate=16000");

            // 3. Server streams transcript_in + tool_call
            ws.send(Message::text(
                json!({
                    "serverContent": { "inputTranscription": { "text": "click start", "finished": true } },
                    "toolCall": { "functionCalls": [{ "id": "gc-1", "name": "act", "args": { "lines": ["click 50 60"] } }] }
                })
                .to_string(),
            ))
            .await
            .unwrap();

            // 4. Client sends toolResponse
            let resp_msg: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(resp_msg["toolResponse"]["functionResponses"][0]["id"], "gc-1");

            // 5. Server sends final text + turnComplete
            ws.send(Message::text(
                json!({
                    "serverContent": {
                        "modelTurn": { "parts": [{ "text": "clicked start" }] },
                        "turnComplete": true
                    }
                })
                .to_string(),
            ))
            .await
            .unwrap();
            let _ = ws.close(None).await;
        });
        addr
    });

    let base_url = format!("http://{addr}/v1beta");
    let mut client = GeminiLiveBackend::connect(
        "gemini-2.5-flash",
        &base_url,
        Some("test-gemini-key".into()),
        "be concise",
        &default_live_tools(),
    )
    .expect("connect gemini live");
    assert_eq!(client.name(), "gemini-live:gemini-2.5-flash");

    client.send_text("click start").unwrap();
    client.send_frame(&[0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    client.send_audio(&[0u8; 32], 16000).unwrap();

    let ev1 = client.next_event().unwrap();
    assert!(
        matches!(ev1, LiveEvent::ToolCall { ref call_id, ref name, .. } if call_id == "gc-1" && name == "act")
    );
    let ev2 = client.next_event().unwrap();
    assert_eq!(
        ev2,
        LiveEvent::TranscriptIn {
            text: "click start".into(),
            final_chunk: true
        }
    );
    client
        .send_tool_result("gc-1", "act", &json!({"ok": true}))
        .unwrap();

    assert_eq!(
        client.next_event(),
        Some(LiveEvent::TranscriptOut {
            text: "clicked start".into()
        })
    );
    assert_eq!(client.next_event(), Some(LiveEvent::TurnComplete));
    assert_eq!(client.next_event(), None);
}

#[test]
fn openai_realtime_websocket_roundtrip_and_image_budget() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut auth = None;
            let mut ws =
                tokio_tungstenite::accept_hdr_async(stream, |req: &Request, resp: Response| {
                    auth = req
                        .headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    Ok(resp)
                })
                .await
                .unwrap();
            assert_eq!(auth.as_deref(), Some("Bearer test-openai-key"));

            // session.update
            let upd: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(upd["type"], "session.update");

            // 3 frames -> triggers delete of img_000001
            let mut deleted_ids = Vec::new();
            let mut seen_images = 0usize;
            while seen_images < 3 || deleted_ids.is_empty() {
                let msg: Value =
                    serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap())
                        .unwrap();
                match msg["type"].as_str().unwrap() {
                    "conversation.item.create" => seen_images += 1,
                    "conversation.item.delete" => {
                        deleted_ids.push(msg["item_id"].as_str().unwrap().to_string());
                    }
                    other => panic!("unexpected type {other}"),
                }
            }
            assert_eq!(deleted_ids, vec!["img_000001"]);

            // Send error with key -> must scrub
            ws.send(Message::text(
                json!({
                    "type": "error",
                    "error": { "message": "failed auth sk-proj-supersecret123456" }
                })
                .to_string(),
            ))
            .await
            .unwrap();
            ws.send(Message::text(
                json!({
                    "type": "response.function_call_arguments.done",
                    "call_id": "oa-1",
                    "name": "say",
                    "arguments": "{\"text\":\"hello\"}"
                })
                .to_string(),
            ))
            .await
            .unwrap();

            let out_item: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(out_item["type"], "conversation.item.create");
            assert_eq!(out_item["item"]["call_id"], "oa-1");
            let resp_create: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(resp_create["type"], "response.create");

            ws.send(Message::text(json!({"type":"response.done"}).to_string()))
                .await
                .unwrap();
            let _ = ws.close(None).await;
        });
        addr
    });

    let base_url = format!("http://{addr}/v1");
    let mut client = OpenAiRealtimeBackend::connect(
        "gpt-4o-realtime-preview",
        &base_url,
        Some("test-openai-key".into()),
        "act safely",
        &default_live_tools(),
    )
    .expect("connect openai realtime");
    assert_eq!(client.name(), "openai-realtime:gpt-4o-realtime-preview");

    for _ in 0..3 {
        client.send_frame(&[1, 2, 3]).unwrap();
    }

    match client.next_event() {
        Some(LiveEvent::Error(e)) => {
            assert!(!e.contains("sk-proj-supersecret"));
            assert!(e.contains("[redacted]"));
        }
        other => panic!("expected scrubbed error, got {other:?}"),
    }

    assert!(matches!(
        client.next_event(),
        Some(LiveEvent::ToolCall { ref call_id, ref name, .. }) if call_id == "oa-1" && name == "say"
    ));
    client
        .send_tool_result("oa-1", "say", &json!({"ok": true}))
        .unwrap();
    assert_eq!(client.next_event(), Some(LiveEvent::TurnComplete));
    assert_eq!(client.next_event(), None);
}

#[test]
fn qwen_omni_websocket_roundtrip_and_audio_out() {
    use base64::Engine as _;
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let upd: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(upd["type"], "session.update");
            let img: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(img["type"], "input_image_buffer.append");
            let aud: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(aud["type"], "input_audio_buffer.append");
            let b64 = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3, 4]);
            ws.send(Message::text(
                json!({ "type": "response.output_audio.delta", "delta": b64 }).to_string(),
            ))
            .await
            .unwrap();
            ws.send(Message::text(
                json!({ "type": "response.done" }).to_string(),
            ))
            .await
            .unwrap();
            let _ = ws.close(None).await;
        });
        addr
    });

    let base_url = format!("http://{addr}/api-ws/v1");
    let mut client = QwenOmniBackend::connect(
        "qwen3.8-omni-flash-realtime",
        &base_url,
        Some("test-dashscope-key".into()),
        "sys",
        &default_live_tools(),
    )
    .expect("connect qwen");
    assert_eq!(client.name(), "qwen-live:qwen3.8-omni-flash-realtime");
    client.send_frame(&[0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    client.send_audio(&[0u8; 48], 24_000).unwrap();
    assert_eq!(
        client.next_event(),
        Some(LiveEvent::AudioOut {
            pcm16le: vec![1, 2, 3, 4],
            sample_rate: 24_000,
        })
    );
    assert_eq!(client.next_event(), Some(LiveEvent::TurnComplete));
    assert_eq!(client.next_event(), None);
}
