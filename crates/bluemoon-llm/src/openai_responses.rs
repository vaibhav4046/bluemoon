//! OpenAI Responses API adapter (`POST /responses` SSE).
//!
//! Mirrors Freefall's `openai_responses.py`: uses `store: false`, `input_text`
//! and `input_image` parts, and streams `response.output_text.delta` events.

use crate::http::http_stream;
use crate::provider::{
    ChatRequest, ImageAttachment, ItemStream, ModelProvider, ProviderError, Role,
};
use futures_util::stream;
use serde_json::{json, Value};
use tokio::sync::mpsc;

fn image_part(frame: &ImageAttachment) -> Value {
    json!({
        "type": "input_image",
        "image_url": format!("data:image/jpeg;base64,{}", frame.base64()),
    })
}

/// Build the OpenAI Responses API JSON body (`input`, `stream: true`, `store: false`).
pub fn responses_body(model: &str, req: &ChatRequest) -> Value {
    let mut items: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            json!({
                "role": match m.role {
                    Role::System => "system",
                    Role::User => "user",
                    Role::Assistant => "assistant",
                },
                "content": m.content,
            })
        })
        .collect();
    if !req.images.is_empty() {
        let needs_user = items.last().and_then(|i| i["role"].as_str()) != Some("user");
        if needs_user {
            items.push(json!({ "role": "user", "content": "" }));
        }
        if let Some(last) = items.last_mut() {
            let text = last["content"].as_str().unwrap_or_default().to_string();
            let mut parts = Vec::with_capacity(1 + req.images.len());
            if !text.is_empty() {
                parts.push(json!({ "type": "input_text", "text": text }));
            }
            for img in &req.images {
                parts.push(image_part(img));
            }
            last["content"] = Value::Array(parts);
        }
    }
    let mut body = json!({
        "model": model,
        "input": items,
        "stream": true,
        "store": false,
    });
    if req.max_tokens > 0 {
        body["max_output_tokens"] = json!(req.max_tokens);
    }
    body
}

/// Extract text delta from one Responses SSE event.
pub fn delta(data: &str) -> Option<String> {
    if data.trim() == "[DONE]" {
        return None;
    }
    let v: Value = serde_json::from_str(data).ok()?;
    let kind = v["type"].as_str()?;
    match kind {
        "response.output_text.delta" => v["delta"].as_str().map(str::to_string),
        _ => None,
    }
}

/// Extract a Responses API error message if the SSE payload signals failure.
pub fn stream_error(data: &str) -> Option<String> {
    let v: Value = serde_json::from_str(data).ok()?;
    let kind = v["type"].as_str()?;
    match kind {
        "error" => Some(
            v["error"]["message"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .unwrap_or("OpenAI Responses stream error")
                .to_string(),
        ),
        "response.failed" | "response.incomplete" | "response.refusal.done" => {
            Some(format!("OpenAI Responses: {kind}"))
        }
        _ => None,
    }
}

/// Provider speaking OpenAI's `/responses` endpoint.
pub struct OpenAiResponses {
    name: String,
    base_url: String,
    key: Option<String>,
    headers: Vec<(String, String)>,
    client: reqwest::Client,
    timeout_s: u64,
}

impl OpenAiResponses {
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
        }
    }
}

impl ModelProvider for OpenAiResponses {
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
        let url = format!("{}/responses", self.base_url);
        let mut req = self
            .client
            .post(&url)
            .json(&responses_body(&model, &request));
        if let Some(key) = &self.key {
            req = req.bearer_auth(key);
        }
        for (k, v) in &self.headers {
            req = req.header(k, v);
        }
        req = req.timeout(std::time::Duration::from_secs(self.timeout_s.max(1)));
        tokio::spawn(async move {
            let (raw_tx, mut raw_rx) = mpsc::channel::<Result<String, ProviderError>>(64);
            let stream_task = tokio::spawn(http_stream(req, raw_tx, extract_or_error_marker));
            while let Some(item) = raw_rx.recv().await {
                match item {
                    Ok(chunk) => {
                        if let Some(err) = chunk.strip_prefix("\u{0}ERR:") {
                            let _ = tx.send(Err(ProviderError::Protocol(err.to_string()))).await;
                            return;
                        }
                        if tx.send(Ok(chunk)).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        return;
                    }
                }
            }
            let _ = stream_task.await;
        });
        Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        }))
    }
}

fn extract_or_error_marker(data: &str) -> Option<String> {
    if let Some(err) = stream_error(data) {
        return Some(format!("\u{0}ERR:{err}"));
    }
    delta(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Message;
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn body_uses_responses_input_shape() {
        let req = ChatRequest {
            messages: vec![
                Message {
                    role: Role::System,
                    content: "sys".into(),
                },
                Message {
                    role: Role::User,
                    content: "click search".into(),
                },
            ],
            images: vec![ImageAttachment::new(vec![0xFF, 0xD8, 0xFF])],
            max_tokens: 400,
        };
        let b = responses_body("gpt-4.1", &req);
        assert_eq!(b["model"], "gpt-4.1");
        assert_eq!(b["stream"], true);
        assert_eq!(b["store"], false);
        assert_eq!(b["max_output_tokens"], 400);
        assert_eq!(b["input"][1]["content"][0]["type"], "input_text");
        assert_eq!(b["input"][1]["content"][1]["type"], "input_image");
    }

    #[test]
    fn delta_and_error_extract_cleanly() {
        assert_eq!(
            delta(r#"{"type":"response.output_text.delta","delta":"click 1 2\n"}"#),
            Some("click 1 2\n".into())
        );
        assert_eq!(delta(r#"{"type":"response.completed"}"#), None);
        assert_eq!(delta("[DONE]"), None);
        assert_eq!(
            stream_error(r#"{"type":"response.failed"}"#),
            Some("OpenAI Responses: response.failed".into())
        );
    }

    #[tokio::test]
    async fn streams_from_loopback_sse_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let sse = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"say \\\"hi\\\"\"}\n\ndata: [DONE]\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse.len(),
                sse
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let provider = OpenAiResponses::new(
            "openai:gpt-4.1",
            format!("http://{addr}/v1"),
            Some("test-key".into()),
            Vec::new(),
            10,
        );
        let mut s = provider.stream(ChatRequest {
            messages: vec![Message {
                role: Role::User,
                content: "hi".into(),
            }],
            images: Vec::new(),
            max_tokens: 100,
        });
        let mut out = String::new();
        while let Some(item) = s.next().await {
            out.push_str(&item.unwrap());
        }
        assert_eq!(out, "say \"hi\"");
    }
}
