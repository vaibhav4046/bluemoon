//! Google Gemini Live API WebSocket backend (`BidiGenerateContent`).

use crate::live::{
    spawn_ws_session, LiveBackend, LiveEvent, LiveToolSpec, OutboundMsg, WsLiveHandle,
};
use crate::ProviderError;
use base64::Engine as _;
use serde_json::{json, Value};

/// Build the Gemini `BidiGenerateContent` WebSocket URL from a REST/WS base URL.
pub fn build_ws_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent".to_string();
    }
    if (trimmed.starts_with("ws://") || trimmed.starts_with("wss://"))
        && trimmed.contains("BidiGenerateContent")
    {
        return trimmed.to_string();
    }
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("wss", r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("ws", r)
    } else if let Some(r) = trimmed.strip_prefix("wss://") {
        ("wss", r)
    } else if let Some(r) = trimmed.strip_prefix("ws://") {
        ("ws", r)
    } else {
        ("wss", trimmed)
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let version = path
        .split('/')
        .find(|s| s.starts_with('v'))
        .unwrap_or("v1beta");
    format!(
        "{scheme}://{host}/ws/google.ai.generativelanguage.{version}.GenerativeService.BidiGenerateContent"
    )
}

/// Construct the initial `BidiGenerateContentSetup` JSON payload.
pub fn build_setup_message(model: &str, system_instruction: &str, tools: &[LiveToolSpec]) -> Value {
    let clean_model = model.trim().trim_start_matches("models/");
    let mut setup = json!({
        "model": format!("models/{clean_model}"),
        "generationConfig": {
            "responseModalities": ["TEXT"]
        },
        "inputAudioTranscription": {},
        "outputAudioTranscription": {},
        "contextWindowCompression": { "slidingWindow": {} },
        "sessionResumption": {},
    });
    if !system_instruction.is_empty() {
        setup["systemInstruction"] = json!({ "parts": [{ "text": system_instruction }] });
    }
    if !tools.is_empty() {
        let decls: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                })
            })
            .collect();
        setup["tools"] = json!([{ "functionDeclarations": decls }]);
    }
    json!({ "setup": setup })
}

pub fn client_text_message(text: &str) -> Value {
    json!({
        "clientContent": {
            "turns": [{ "role": "user", "parts": [{ "text": text }] }],
            "turnComplete": true
        }
    })
}

pub fn realtime_frame_message(jpeg: &[u8]) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
    json!({
        "realtimeInput": {
            "mediaChunks": [{ "mimeType": "image/jpeg", "data": b64 }]
        }
    })
}

pub fn realtime_audio_message(pcm16le: &[u8], rate: u32) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD.encode(pcm16le);
    json!({
        "realtimeInput": {
            "mediaChunks": [{ "mimeType": format!("audio/pcm;rate={rate}"), "data": b64 }]
        }
    })
}

pub fn tool_response_message(call_id: &str, name: &str, result: &Value) -> Value {
    json!({
        "toolResponse": {
            "functionResponses": [{
                "id": call_id,
                "name": name,
                "response": result,
            }]
        }
    })
}

/// Parse one incoming `BidiGenerateContent` JSON message into [`LiveEvent`]s.
pub fn parse_server_message(raw: &str) -> Vec<LiveEvent> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(err) = v.get("error").and_then(Value::as_object) {
        let msg = err
            .get("message")
            .or_else(|| err.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("gemini live error");
        out.push(LiveEvent::Error(crate::redact::scrub(msg)));
    }
    if let Some(calls) = v
        .get("toolCall")
        .and_then(|c| c.get("functionCalls"))
        .and_then(Value::as_array)
    {
        for fc in calls {
            let call_id = fc
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = fc
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
            out.push(LiveEvent::ToolCall {
                call_id,
                name,
                args,
            });
        }
    }
    if let Some(sc) = v.get("serverContent").and_then(Value::as_object) {
        if let Some(tx) = sc.get("inputTranscription").and_then(Value::as_object) {
            if let Some(text) = tx.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    out.push(LiveEvent::TranscriptIn {
                        text: text.to_string(),
                        final_chunk: tx.get("finished").and_then(Value::as_bool).unwrap_or(false),
                    });
                }
            }
        }
        if let Some(parts) = sc
            .get("modelTurn")
            .and_then(|t| t.get("parts"))
            .and_then(Value::as_array)
        {
            for p in parts {
                if p.get("thought").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                if let Some(text) = p.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        out.push(LiveEvent::TranscriptOut {
                            text: text.to_string(),
                        });
                    }
                }
                if let Some(inline) = p.get("inlineData").and_then(Value::as_object) {
                    let mime = inline.get("mimeType").and_then(Value::as_str).unwrap_or("");
                    if mime.starts_with("audio/pcm") {
                        if let Some(b64) = inline.get("data").and_then(Value::as_str) {
                            if let Ok(pcm16le) =
                                base64::engine::general_purpose::STANDARD.decode(b64)
                            {
                                if !pcm16le.is_empty() {
                                    out.push(LiveEvent::AudioOut {
                                        pcm16le,
                                        sample_rate: 24_000,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(text) = sc
            .get("outputTranscription")
            .and_then(|o| o.get("text"))
            .and_then(Value::as_str)
        {
            if !text.is_empty() {
                out.push(LiveEvent::TranscriptOut {
                    text: text.to_string(),
                });
            }
        }
        let turn_done = sc.get("turnComplete").and_then(Value::as_bool) == Some(true);
        let in_progress =
            sc.get("interactionStatus").and_then(Value::as_str) == Some("IN_PROGRESS");
        if turn_done && !in_progress {
            out.push(LiveEvent::TurnComplete);
        }
    }
    out
}

/// Live Gemini WebSocket client implementing [`LiveBackend`].
pub struct GeminiLiveBackend {
    handle: WsLiveHandle,
}

impl GeminiLiveBackend {
    pub fn connect(
        model: &str,
        base_url: &str,
        api_key: Option<String>,
        system_instruction: &str,
        tools: &[LiveToolSpec],
    ) -> Result<Self, ProviderError> {
        let url = build_ws_url(base_url);
        let mut headers = Vec::new();
        if let Some(k) = api_key {
            if !k.trim().is_empty() {
                headers.push(("x-goog-api-key".to_string(), k));
            }
        }
        let setup = build_setup_message(model, system_instruction, tools);
        let handle = spawn_ws_session(
            "bluemoon-gemini-live",
            format!("gemini-live:{}", model.trim().trim_start_matches("models/")),
            url,
            headers,
            vec![setup],
            |msg| match msg {
                OutboundMsg::Text(t) => vec![client_text_message(&t)],
                OutboundMsg::Frame(jpeg) => vec![realtime_frame_message(&jpeg)],
                OutboundMsg::Audio {
                    pcm16le,
                    sample_rate,
                } => {
                    let resampled = crate::live::resample_pcm16(&pcm16le, sample_rate, 16_000);
                    vec![realtime_audio_message(&resampled, 16_000)]
                }
                OutboundMsg::ToolResult {
                    call_id,
                    name,
                    result,
                } => vec![tool_response_message(&call_id, &name, &result)],
                OutboundMsg::Close => Vec::new(),
            },
            parse_server_message,
        )?;
        Ok(Self { handle })
    }
}

impl LiveBackend for GeminiLiveBackend {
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
    fn builds_gemini_live_ws_url() {
        assert_eq!(
            build_ws_url("https://generativelanguage.googleapis.com/v1beta"),
            "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
        );
        assert_eq!(
            build_ws_url("http://127.0.0.1:9000/v1alpha"),
            "ws://127.0.0.1:9000/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContent"
        );
    }

    #[test]
    fn builds_setup_with_compression_resumption_and_tools() {
        let msg = build_setup_message("gemini-2.5-flash", "be brief", &default_live_tools());
        assert_eq!(msg["setup"]["model"], "models/gemini-2.5-flash");
        assert!(msg["setup"]["contextWindowCompression"]["slidingWindow"].is_object());
        assert!(msg["setup"]["sessionResumption"].is_object());
        assert_eq!(
            msg["setup"]["tools"][0]["functionDeclarations"][0]["name"],
            "act"
        );
    }

    #[test]
    fn parses_tool_calls_transcriptions_and_skips_thoughts() {
        let payload = json!({
            "toolCall": {
                "functionCalls": [{
                    "id": "c1",
                    "name": "act",
                    "args": { "lines": ["click 10 20"] }
                }]
            },
            "serverContent": {
                "inputTranscription": { "text": "press it", "finished": true },
                "modelTurn": {
                    "parts": [
                        { "text": "hidden", "thought": true },
                        { "text": "clicking now" }
                    ]
                },
                "turnComplete": true
            }
        });
        let events = parse_server_message(&payload.to_string());
        assert_eq!(events.len(), 4);
        assert!(
            matches!(&events[0], LiveEvent::ToolCall { call_id, name, .. } if call_id == "c1" && name == "act")
        );
        assert_eq!(
            events[1],
            LiveEvent::TranscriptIn {
                text: "press it".into(),
                final_chunk: true
            }
        );
        assert_eq!(
            events[2],
            LiveEvent::TranscriptOut {
                text: "clicking now".into()
            }
        );
        assert_eq!(events[3], LiveEvent::TurnComplete);
    }

    #[test]
    fn error_message_scrubs_secrets() {
        let raw = json!({ "error": { "message": "bad key AIzaSyD1234567890123456789012345" } });
        let events = parse_server_message(&raw.to_string());
        assert_eq!(events.len(), 1);
        match &events[0] {
            LiveEvent::Error(e) => {
                assert!(!e.contains("AIzaSyD"));
                assert!(e.contains("[redacted]"));
            }
            other => panic!("unexpected event {other:?}"),
        }
    }
}
