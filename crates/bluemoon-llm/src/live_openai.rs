//! OpenAI Realtime API WebSocket backend (`/realtime`).

use crate::live::{
    spawn_ws_session, LiveBackend, LiveEvent, LiveToolSpec, OutboundMsg, WsLiveHandle,
};
use crate::ProviderError;
use base64::Engine as _;
use serde_json::{json, Value};

const MAX_CONTEXT_IMAGES: usize = 2;

/// Build the OpenAI Realtime WebSocket URL (`wss://.../realtime?model=...`).
pub fn build_ws_url(base_url: &str, model: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        "wss://api.openai.com/v1".to_string()
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        format!("wss://{r}")
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        format!("ws://{r}")
    } else {
        trimmed.to_string()
    };
    let clean_model = model.trim();
    if base.contains("/realtime") {
        let sep = if base.contains('?') { '&' } else { '?' };
        format!("{base}{sep}model={clean_model}")
    } else {
        format!("{base}/realtime?model={clean_model}")
    }
}

/// Construct the initial `session.update` event payload.
pub fn build_session_update(system_instruction: &str, tools: &[LiveToolSpec]) -> Value {
    let tool_defs: Vec<Value> = tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters,
            })
        })
        .collect();
    json!({
        "type": "session.update",
        "session": {
            "instructions": system_instruction,
            "modalities": ["text"],
            "input_audio_format": "pcm16",
            "input_audio_transcription": { "model": "gpt-4o-mini-transcribe" },
            "turn_detection": {
                "type": "server_vad",
                "silence_duration_ms": 300,
                "create_response": true,
                "interrupt_response": true
            },
            "tools": tool_defs,
            "tool_choice": "auto"
        }
    })
}

pub fn text_item_messages(text: &str) -> Vec<Value> {
    vec![
        json!({
            "type": "conversation.item.create",
            "item": {
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": text }]
            }
        }),
        json!({ "type": "response.create" }),
    ]
}

pub fn frame_item_message(item_id: &str, jpeg: &[u8]) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
    json!({
        "type": "conversation.item.create",
        "item": {
            "id": item_id,
            "type": "message",
            "role": "user",
            "content": [{
                "type": "input_image",
                "image_url": format!("data:image/jpeg;base64,{b64}")
            }]
        }
    })
}

pub fn audio_append_message(pcm16le: &[u8]) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD.encode(pcm16le);
    json!({
        "type": "input_audio_buffer.append",
        "audio": b64
    })
}

pub fn tool_result_messages(call_id: &str, result: &Value) -> Vec<Value> {
    vec![
        json!({
            "type": "conversation.item.create",
            "item": {
                "type": "function_call_output",
                "call_id": call_id,
                "output": result.to_string()
            }
        }),
        json!({ "type": "response.create" }),
    ]
}

/// Parse one incoming OpenAI Realtime JSON event into [`LiveEvent`]s.
pub fn parse_server_event(raw: &str) -> Vec<LiveEvent> {
    let Ok(ev) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "response.audio.delta" | "response.output_audio.delta" => {
            if let Some(b64) = ev.get("delta").and_then(Value::as_str) {
                if let Ok(pcm16le) = base64::engine::general_purpose::STANDARD.decode(b64) {
                    if !pcm16le.is_empty() {
                        return vec![LiveEvent::AudioOut {
                            pcm16le,
                            sample_rate: 24_000,
                        }];
                    }
                }
            }
            Vec::new()
        }
        "response.text.delta"
        | "response.output_text.delta"
        | "response.audio_transcript.delta"
        | "response.output_audio_transcript.delta" => {
            let text = ev.get("delta").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                Vec::new()
            } else {
                vec![LiveEvent::TranscriptOut {
                    text: text.to_string(),
                }]
            }
        }
        "conversation.item.input_audio_transcription.delta" => {
            let text = ev.get("delta").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                Vec::new()
            } else {
                vec![LiveEvent::TranscriptIn {
                    text: text.to_string(),
                    final_chunk: false,
                }]
            }
        }
        "conversation.item.input_audio_transcription.completed" => {
            let text = ev.get("transcript").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                Vec::new()
            } else {
                vec![LiveEvent::TranscriptIn {
                    text: text.to_string(),
                    final_chunk: true,
                }]
            }
        }
        "response.function_call_arguments.done" => {
            let call_id = ev
                .get("call_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = ev
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let raw_args = ev.get("arguments").and_then(Value::as_str).unwrap_or("{}");
            let args =
                serde_json::from_str(raw_args).unwrap_or_else(|_| json!({ "_raw": raw_args }));
            vec![LiveEvent::ToolCall {
                call_id,
                name,
                args,
            }]
        }
        "response.done" => vec![LiveEvent::TurnComplete],
        "error" => {
            let err = ev.get("error").unwrap_or(&Value::Null);
            let msg = err
                .get("message")
                .or_else(|| err.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("openai realtime error");
            vec![LiveEvent::Error(crate::redact::scrub(msg))]
        }
        _ => Vec::new(),
    }
}

/// Live OpenAI Realtime WebSocket client implementing [`LiveBackend`].
pub struct OpenAiRealtimeBackend {
    handle: WsLiveHandle,
}

impl OpenAiRealtimeBackend {
    pub fn connect(
        model: &str,
        base_url: &str,
        api_key: Option<String>,
        system_instruction: &str,
        tools: &[LiveToolSpec],
    ) -> Result<Self, ProviderError> {
        let url = build_ws_url(base_url, model);
        let mut headers = vec![("OpenAI-Beta".to_string(), "realtime=v1".to_string())];
        if let Some(k) = api_key {
            if !k.trim().is_empty() {
                headers.push(("Authorization".to_string(), format!("Bearer {k}")));
            }
        }
        let session_update = build_session_update(system_instruction, tools);
        let mut seq = 0u64;
        let mut active_images: Vec<String> = Vec::new();
        let handle = spawn_ws_session(
            "bluemoon-openai-realtime",
            format!("openai-realtime:{}", model.trim()),
            url,
            headers,
            vec![session_update],
            move |msg| match msg {
                OutboundMsg::Text(t) => text_item_messages(&t),
                OutboundMsg::Frame(jpeg) => {
                    seq += 1;
                    let id = format!("img_{seq:06}");
                    let mut out = vec![frame_item_message(&id, &jpeg)];
                    active_images.push(id);
                    // Retire oldest image items so long visual sessions stay inside context.
                    while active_images.len() > MAX_CONTEXT_IMAGES {
                        let old = active_images.remove(0);
                        out.push(json!({
                            "type": "conversation.item.delete",
                            "item_id": old
                        }));
                    }
                    out
                }
                OutboundMsg::Audio {
                    pcm16le,
                    sample_rate,
                } => {
                    let resampled = crate::live::resample_pcm16(&pcm16le, sample_rate, 24_000);
                    vec![audio_append_message(&resampled)]
                }
                OutboundMsg::ToolResult {
                    call_id, result, ..
                } => tool_result_messages(&call_id, &result),
                OutboundMsg::Close => Vec::new(),
            },
            parse_server_event,
        )?;
        Ok(Self { handle })
    }
}

impl LiveBackend for OpenAiRealtimeBackend {
    fn name(&self) -> &str {
        &self.handle.name
    }

    fn next_event(&mut self) -> Option<LiveEvent> {
        self.handle.events_rx.recv().ok()
    }

    fn try_next_event(&mut self) -> Option<LiveEvent> {
        self.handle.try_event()
    }

    fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// OpenAI Realtime takes 24 kHz PCM16 input.
    fn input_sample_rate(&self) -> u32 {
        24_000
    }

    fn send_text(&mut self, text: &str) -> Result<(), ProviderError> {
        self.handle.send(OutboundMsg::Text(text.to_string()))
    }

    fn send_frame(&mut self, jpeg: &[u8]) -> Result<(), ProviderError> {
        self.handle.send(OutboundMsg::Frame(jpeg.to_vec()))
    }

    fn send_audio(&mut self, pcm16le: &[u8], sample_rate: u32) -> Result<(), ProviderError> {
        self.handle.send(OutboundMsg::Audio {
            pcm16le: pcm16le.to_vec(),
            sample_rate,
        })
    }

    fn send_tool_result(
        &mut self,
        call_id: &str,
        name: &str,
        result: &Value,
    ) -> Result<(), ProviderError> {
        self.handle.send(OutboundMsg::ToolResult {
            call_id: call_id.to_string(),
            name: name.to_string(),
            result: result.clone(),
        })
    }

    fn close(&mut self) {
        self.handle.close_session();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::default_live_tools;

    #[test]
    fn builds_openai_realtime_ws_url() {
        assert_eq!(
            build_ws_url("https://api.openai.com/v1", "gpt-4o-realtime-preview"),
            "wss://api.openai.com/v1/realtime?model=gpt-4o-realtime-preview"
        );
        assert_eq!(
            build_ws_url("http://127.0.0.1:9999/realtime", "test"),
            "ws://127.0.0.1:9999/realtime?model=test"
        );
    }

    #[test]
    fn builds_session_update_with_server_vad_and_tools() {
        let msg = build_session_update("act safely", &default_live_tools());
        assert_eq!(msg["type"], "session.update");
        assert_eq!(msg["session"]["turn_detection"]["type"], "server_vad");
        assert_eq!(msg["session"]["tools"][0]["name"], "act");
    }

    #[test]
    fn parses_realtime_events_and_scrubs_secrets() {
        let tx = json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"scroll"});
        assert_eq!(
            parse_server_event(&tx.to_string()),
            vec![LiveEvent::TranscriptIn {
                text: "scroll".into(),
                final_chunk: true
            }]
        );
        let call = json!({"type":"response.function_call_arguments.done","call_id":"call_1","name":"act","arguments":"{\"lines\":[\"scroll down\"]}"});
        assert!(matches!(
            parse_server_event(&call.to_string()).first(),
            Some(LiveEvent::ToolCall { call_id, name, .. }) if call_id == "call_1" && name == "act"
        ));
        let err = json!({"type":"error","error":{"message":"invalid key sk-proj-abcdef123456789"}});
        match parse_server_event(&err.to_string()).first() {
            Some(LiveEvent::Error(e)) => {
                assert!(!e.contains("sk-proj-abcdef"));
                assert!(e.contains("[redacted]"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
