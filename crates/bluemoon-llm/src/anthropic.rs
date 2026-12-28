//! Anthropic Messages API adapter.

use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError};
use futures_util::stream;
use serde_json::{json, Value};
use tokio::sync::mpsc;

/// Build the Messages API body. System messages are hoisted into `system`.
pub fn messages_body(model: &str, req: &ChatRequest, stream: bool) -> Value {
    let system: Vec<&str> = req
        .messages
        .iter()
        .filter(|m| m.role == crate::provider::Role::System)
        .map(|m| m.content.as_str())
        .collect();
    let messages: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| m.role != crate::provider::Role::System)
        .map(|m| {
            json!({
                "role": match m.role { crate::provider::Role::Assistant => "assistant", _ => "user" },
                "content": m.content,
            })
        })
        .collect();
    let mut messages = messages;
    if !req.images.is_empty() {
        if let Some(last_user) = messages.iter_mut().rev().find(|m| m["role"] == "user") {
            let text = last_user["content"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let mut parts: Vec<Value> = req
                .images
                .iter()
                .map(|img| {
                    json!({
                        "type": "image",
                        "source": {"type": "base64", "media_type": "image/jpeg", "data": img.base64()},
                    })
                })
                .collect();
            parts.push(json!({"type": "text", "text": text}));
            last_user["content"] = Value::Array(parts);
        }
    }
    let mut body = json!({
        "model": model,
        "messages": messages,
        "stream": stream,
        "max_tokens": if req.max_tokens > 0 { req.max_tokens } else { 1024 },
        "temperature": 0.2,
    });
    if !system.is_empty() {
        // The instructions are the same in each step of a task. The mark lets
        // Anthropic keep them, so they cost and take less the next time.
        body["system"] = json!([{
            "type": "text",
            "text": system.join("\n\n"),
            "cache_control": {"type": "ephemeral"}
        }]);
    }
    body
}

/// Extract a text delta from one SSE data payload.
pub fn delta(data: &str) -> Option<String> {
    let v: Value = serde_json::from_str(data).ok()?;
    if v["type"] == "content_block_delta" {
        return v["delta"]["text"].as_str().map(|s| s.to_string());
    }
    None
}

/// Anthropic Messages API provider.
pub struct Anthropic {
    name: String,
    base_url: String,
    key: Option<String>,
    client: reqwest::Client,
    timeout_s: u64,
}

impl Anthropic {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        key: Option<String>,
        timeout_s: u64,
    ) -> Self {
        Self {
            name: name.into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            key,
            client: reqwest::Client::new(),
            timeout_s,
        }
    }
}

impl ModelProvider for Anthropic {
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
        let url = format!("{}/messages", self.base_url);
        let key = self.key.clone();
        let client = self.client.clone();
        let timeout_s = self.timeout_s;
        let body = messages_body(&model, &request, true);
        tokio::spawn(async move {
            let mut req = client
                .post(&url)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
                .timeout(std::time::Duration::from_secs(timeout_s.max(1)));
            if let Some(k) = key {
                req = req.header("x-api-key", k);
            }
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
    use crate::provider::{ImageAttachment, Message, Role};

    #[test]
    fn system_is_hoisted() {
        let req = ChatRequest {
            messages: vec![
                Message {
                    role: Role::System,
                    content: "sys one".into(),
                },
                Message {
                    role: Role::User,
                    content: "hi".into(),
                },
            ],
            images: vec![],
            max_tokens: 100,
        };
        let body = messages_body("claude", &req, true);
        assert_eq!(body["system"][0]["text"], "sys one");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn images_precede_text_in_last_user_turn() {
        let req = ChatRequest {
            messages: vec![Message {
                role: Role::User,
                content: "what is this".into(),
            }],
            images: vec![ImageAttachment::new(vec![1])],
            max_tokens: 10,
        };
        let body = messages_body("claude", &req, true);
        let parts = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(parts[0]["type"], "image");
        assert_eq!(parts[0]["source"]["media_type"], "image/jpeg");
        assert_eq!(parts[1]["type"], "text");
    }

    #[test]
    fn delta_extracts_content_block_text() {
        assert_eq!(
            delta(r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"press"}}"#),
            Some("press".to_string())
        );
        assert_eq!(delta(r#"{"type":"message_start"}"#), None);
    }
}
