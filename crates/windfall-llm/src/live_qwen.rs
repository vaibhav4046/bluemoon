//! Qwen Omni realtime WebSocket backend (`qwen3.8-omni-flash-realtime` / DashScope).
//!
//! Mirrors Freefall's `live/qwen.py`: follows OpenAI Realtime event framing
//! with DashScope-specific URL (`/api-ws/v1/realtime?model=...`),
//! `gummy-realtime-v1` transcription, and `input_image_buffer.append` for JPEG frames.

use crate::live::{
    resample_pcm16, spawn_ws_session, LiveBackend, LiveEvent, LiveToolSpec, OutboundMsg,
    WsLiveHandle,
};
use crate::live_openai;
use crate::ProviderError;
use base64::Engine as _;
use serde_json::{json, Value};

pub const DEFAULT_BASE_URL: &str = "https://dashscope-intl.aliyuncs.com/api-ws/v1";

pub fn build_ws_url(base_url: &str, model: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        "wss://dashscope-intl.aliyuncs.com/api-ws/v1".to_string()
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        format!("wss://{r}")
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        format!("ws://{r}")
    } else {
        trimmed.to_string()
    };
    let clean_model = if model.trim().is_empty() {
        "qwen3.8-omni-flash-realtime"
    } else {
        model.trim()
    };
    if base.contains("/realtime") {
        let sep = if base.contains('?') { '&' } else { '?' };
        format!("{base}{sep}model={clean_model}")
    } else {
        format!("{base}/realtime?model={clean_model}")
    }
}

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
    let mut session = json!({
        "modalities": ["text", "audio"],
        "instructions": system_instruction,
        "input_audio_format": "pcm16",
        "turn_detection": {
            "type": "server_vad",
            "silence_duration_ms": 300,
        },
        "input_audio_transcription": { "model": "gummy-realtime-v1" },
    });
    if !tool_defs.is_empty() {
        session["tools"] = Value::Array(tool_defs);
    }
    json!({
        "type": "session.update",
        "session": session,
    })
}

pub fn frame_append_message(jpeg: &[u8]) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
    json!({
        "type": "input_image_buffer.append",
        "image": b64,
    })
}

/// Live Qwen Omni WebSocket client implementing [`LiveBackend`].
pub struct QwenOmniBackend {
    handle: WsLiveHandle,
}

impl QwenOmniBackend {
    pub fn connect(
        model: &str,
        base_url: &str,
        api_key: Option<String>,
        system_instruction: &str,
        tools: &[LiveToolSpec],
    ) -> Result<Self, ProviderError> {
        let effective_model = if model.trim().is_empty() {
            "qwen3.8-omni-flash-realtime"
        } else {
            model.trim()
        };
        let url = build_ws_url(base_url, effective_model);
        let mut headers = Vec::new();
        if let Some(k) = api_key {
            if !k.trim().is_empty() {
                headers.push(("Authorization".to_string(), format!("Bearer {k}")));
            }
        }
        let session_update = build_session_update(system_instruction, tools);
        let handle = spawn_ws_session(
            "windfall-qwen-live",
            format!("qwen-live:{effective_model}"),
            url,
            headers,
            vec![session_update],
            move |msg| match msg {
                OutboundMsg::Text(t) => live_openai::text_item_messages(&t),
                OutboundMsg::Frame(jpeg) => vec![frame_append_message(&jpeg)],
                OutboundMsg::Audio {
                    pcm16le,
                    sample_rate,
                } => {
                    let resampled = resample_pcm16(&pcm16le, sample_rate, 16_000);
                    vec![live_openai::audio_append_message(&resampled)]
                }
                OutboundMsg::ToolResult {
                    call_id, result, ..
                } => live_openai::tool_result_messages(&call_id, &result),
                OutboundMsg::Close => Vec::new(),
            },
            live_openai::parse_server_event,
        )?;
        Ok(Self { handle })
    }
}

impl LiveBackend for QwenOmniBackend {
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

    #[test]
    fn url_and_setup_match_dashscope_spec() {
        assert_eq!(
            build_ws_url("", "qwen3.8-omni-flash-realtime"),
            "wss://dashscope-intl.aliyuncs.com/api-ws/v1/realtime?model=qwen3.8-omni-flash-realtime"
        );
        let setup = build_session_update("sys", &[]);
        assert_eq!(setup["type"], "session.update");
        assert_eq!(
            setup["session"]["input_audio_transcription"]["model"],
            "gummy-realtime-v1"
        );
        let img = frame_append_message(&[1, 2, 3]);
        assert_eq!(img["type"], "input_image_buffer.append");
    }
}
