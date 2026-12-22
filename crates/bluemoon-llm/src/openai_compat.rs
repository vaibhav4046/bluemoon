//! OpenAI-compatible Chat Completions adapter.
//!
//! One adapter covers OpenAI itself and every server that speaks the same
//! dialect: OpenRouter, Groq, DeepSeek, xAI, Azure OpenAI, Ollama, LM Studio,
//! vLLM, llama.cpp. The only differences are the base URL, the key and a few
//! headers, all from [`bluemoon_core::config::ProviderConfig`].

use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError, Role};
use futures_util::stream;
use serde_json::{json, Value};
use tokio::sync::mpsc;

/// Build the JSON body for a Chat Completions request.
pub fn chat_body(model: &str, req: &ChatRequest, stream: bool) -> Value {
    chat_body_with_think(model, req, stream, None)
}

/// Build the JSON body for a Chat Completions request, optionally setting
/// Ollama's `think` knob so reasoning models emit DSL commands immediately.
pub fn chat_body_with_think(
    model: &str,
    req: &ChatRequest,
    stream: bool,
    think: Option<bool>,
) -> Value {
    let messages: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            json!({
                "role": match m.role { Role::System => "system", Role::User => "user", Role::Assistant => "assistant" },
                "content": m.content,
            })
        })
        .collect();
    // Images travel with the last user message, as content parts.
    let mut messages = messages;
    if !req.images.is_empty() {
        if let Some(last_user) = messages.iter_mut().rev().find(|m| m["role"] == "user") {
            let text = last_user["content"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let mut parts = vec![json!({"type": "text", "text": text})];
            for img in &req.images {
                parts.push(json!({
                    "type": "image_url",
                    "image_url": {"url": format!("data:image/jpeg;base64,{}", img.base64())},
                }));
            }
            last_user["content"] = Value::Array(parts);
        }
    }
    let mut body = json!({
        "model": model,
        "messages": messages,
        "stream": stream,
        "temperature": 0.2,
    });
    if stream {
        body["stream_options"] = json!({"include_usage": true});
    }
    if req.max_tokens > 0 {
        body["max_tokens"] = json!(req.max_tokens);
    }
    if let Some(t) = think {
        body["think"] = json!(t);
    }
    body
}

/// Extract the text delta from one SSE data payload.
pub fn delta(data: &str) -> Option<String> {
    if data.trim() == "[DONE]" {
        return None;
    }
    let v: Value = serde_json::from_str(data).ok()?;
    v["choices"][0]["delta"]["content"]
        .as_str()
        .map(|s| s.to_string())
}

/// A provider speaking the OpenAI Chat Completions dialect.
pub struct OpenAiCompat {
    name: String,
    base_url: String,
    key: Option<String>,
    headers: Vec<(String, String)>,
    client: reqwest::Client,
    timeout_s: u64,
    think: Option<bool>,
}

impl OpenAiCompat {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        key: Option<String>,
        headers: Vec<(String, String)>,
        timeout_s: u64,
    ) -> Self {
        Self {
            name: name.into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            key,
            headers,
            client: reqwest::Client::new(),
            timeout_s,
            think: None,
        }
    }

    /// Explicitly control the Ollama `think` parameter on requests.
    pub fn with_think(mut self, think: bool) -> Self {
        self.think = Some(think);
        self
    }
}

impl ModelProvider for OpenAiCompat {
    fn name(&self) -> &str {
        &self.name
    }

    fn stream<'a>(&'a self, request: ChatRequest) -> ItemStream<'a, Result<String, ProviderError>> {
        let (tx, rx) = mpsc::channel::<Result<String, ProviderError>>(64);
        let model = self
            .name
            .split_once(':')
            .map(|(_, m)| m.to_string())
            .unwrap_or_default();
        let url = format!("{}/chat/completions", self.base_url);
        let mut req = self
            .client
            .post(&url)
            .json(&chat_body_with_think(&model, &request, true, self.think));
        if let Some(key) = &self.key {
            req = req.bearer_auth(key);
        }
        for (k, v) in &self.headers {
            req = req.header(k, v);
        }
        if self.base_url.contains("opencode.ai")
            && !self
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("x-opencode-session"))
        {
            req = req.header("x-opencode-session", uuid::Uuid::new_v4().to_string());
        }
        req = req.timeout(std::time::Duration::from_secs(self.timeout_s.max(1)));
        tokio::spawn(async move {
            crate::http::http_stream(req, tx, delta).await;
        });
        Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ImageAttachment, Message};

    #[test]
    fn body_has_messages_and_stream_flag() {
        let req = ChatRequest {
            messages: vec![
                Message {
                    role: Role::System,
                    content: "you are bluemoon".into(),
                },
                Message {
                    role: Role::User,
                    content: "open notepad".into(),
                },
            ],
            images: vec![],
            max_tokens: 300,
        };
        let body = chat_body("qwen2.5-vl", &req, true);
        assert_eq!(body["model"], "qwen2.5-vl");
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["max_tokens"], 300);
        assert_eq!(body["stream_options"]["include_usage"], true);
    }

    #[test]
    fn images_attach_to_last_user_message() {
        let req = ChatRequest {
            messages: vec![
                Message {
                    role: Role::User,
                    content: "first".into(),
                },
                Message {
                    role: Role::Assistant,
                    content: "ok".into(),
                },
                Message {
                    role: Role::User,
                    content: "look".into(),
                },
            ],
            images: vec![ImageAttachment::new(vec![0xFF, 0xD8])],
            max_tokens: 0,
        };
        let body = chat_body("m", &req, true);
        let last = &body["messages"][2]["content"];
        assert!(last.is_array());
        assert_eq!(last[0]["text"], "look");
        assert!(last[1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));
        // The first user message is untouched.
        assert_eq!(body["messages"][0]["content"], "first");
    }

    #[test]
    fn delta_extracts_streamed_text() {
        assert_eq!(
            delta(r#"{"choices":[{"delta":{"content":"click 10"}}]}"#),
            Some("click 10".to_string())
        );
        assert_eq!(delta("[DONE]"), None);
        assert_eq!(delta(r#"{"choices":[{"delta":{}}]}"#), None);
        assert_eq!(delta("not json"), None);
    }
}
