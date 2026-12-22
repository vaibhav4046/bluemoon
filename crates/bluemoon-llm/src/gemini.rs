//! Google Gemini adapter (native `streamGenerateContent` SSE).

use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError, Role};
use futures_util::stream;
use serde_json::{json, Value};
use tokio::sync::mpsc;

/// Build a Gemini generateContent body.
pub fn generate_body(req: &ChatRequest) -> Value {
    let system: Vec<&str> = req
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.content.as_str())
        .collect();
    let mut contents: Vec<Value> = req
        .messages
        .iter()
        .filter(|m| m.role != Role::System)
        .map(|m| {
            json!({
                "role": if m.role == Role::Assistant { "model" } else { "user" },
                "parts": [{"text": m.content}],
            })
        })
        .collect();
    if !req.images.is_empty() {
        if let Some(last_user) = contents.iter_mut().rev().find(|c| c["role"] == "user") {
            let text = last_user["parts"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let mut parts: Vec<Value> = req
                .images
                .iter()
                .map(
                    |img| json!({"inline_data": {"mime_type": "image/jpeg", "data": img.base64()}}),
                )
                .collect();
            parts.push(json!({"text": text}));
            last_user["parts"] = Value::Array(parts);
        }
    }
    let mut body = json!({
        "contents": contents,
        "generationConfig": {
            "temperature": 0.2,
        },
    });
    if req.max_tokens > 0 {
        body["generationConfig"]["maxOutputTokens"] = json!(req.max_tokens);
    }
    if !system.is_empty() {
        body["systemInstruction"] = json!({"parts": [{"text": system.join("\n\n")}]});
    }
    body
}

/// The setting that makes a quick model answer at once. Gemini 2.5 takes a
/// budget, newer models take a level. "minimal" is not in all new models, but
/// "low" is.
fn least_thinking(model: &str) -> Option<Value> {
    let name = model.to_ascii_lowercase();
    if !name.contains("flash") {
        return None;
    }
    if name.contains("-2.5-") {
        return Some(json!({"thinkingBudget": 0}));
    }
    let level = if name.contains("flash-lite") {
        "minimal"
    } else {
        "low"
    };
    Some(json!({ "thinkingLevel": level }))
}

/// Extract text from one SSE payload, skipping "thought" parts.
pub fn delta(data: &str) -> Option<String> {
    let v: Value = serde_json::from_str(data).ok()?;
    let parts = v["candidates"][0]["content"]["parts"].as_array()?;
    let text: String = parts
        .iter()
        .filter(|p| p["thought"] != true)
        .filter_map(|p| p["text"].as_str())
        .collect();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Gemini API provider.
pub struct Gemini {
    name: String,
    base_url: String,
    key: Option<String>,
    client: reqwest::Client,
    timeout_s: u64,
}

impl Gemini {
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

impl ModelProvider for Gemini {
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
        let url = format!(
            "{}/models/{}:streamGenerateContent?alt=sse",
            self.base_url, model
        );
        let key = self.key.clone();
        let client = self.client.clone();
        let timeout_s = self.timeout_s;
        let mut body = generate_body(&request);
        if let Some(least) = least_thinking(&model) {
            body["generationConfig"]["thinkingConfig"] = least;
        }
        tokio::spawn(async move {
            let mut req = client
                .post(&url)
                .json(&body)
                .timeout(std::time::Duration::from_secs(timeout_s.max(1)));
            if let Some(k) = key {
                req = req.header("x-goog-api-key", k);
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
    use crate::provider::{ImageAttachment, Message};

    #[test]
    fn each_generation_gets_its_own_thinking_setting() {
        assert_eq!(
            least_thinking("gemini-2.5-flash").unwrap()["thinkingBudget"],
            0
        );
        assert_eq!(
            least_thinking("gemini-3.5-flash-lite").unwrap()["thinkingLevel"],
            "minimal"
        );
        assert_eq!(
            least_thinking("gemini-3.8-flash").unwrap()["thinkingLevel"],
            "low"
        );
        assert!(least_thinking("gemini-3.1-pro-preview").is_none());
    }

    #[test]
    fn body_maps_roles_and_system() {
        let req = ChatRequest {
            messages: vec![
                Message {
                    role: Role::System,
                    content: "sys".into(),
                },
                Message {
                    role: Role::User,
                    content: "hi".into(),
                },
                Message {
                    role: Role::Assistant,
                    content: "hello".into(),
                },
            ],
            images: vec![],
            max_tokens: 50,
        };
        let body = generate_body(&req);
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "sys");
        assert_eq!(body["contents"][0]["role"], "user");
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(body["generationConfig"]["maxOutputTokens"], 50);
    }

    #[test]
    fn images_are_inline_data() {
        let req = ChatRequest {
            messages: vec![Message {
                role: Role::User,
                content: "see".into(),
            }],
            images: vec![ImageAttachment::new(vec![1, 2, 3])],
            max_tokens: 0,
        };
        let body = generate_body(&req);
        assert_eq!(
            body["contents"][0]["parts"][0]["inline_data"]["mime_type"],
            "image/jpeg"
        );
        assert!(body["generationConfig"].get("maxOutputTokens").is_none());
    }

    #[test]
    fn delta_skips_thought_parts() {
        let data = r#"{"candidates":[{"content":{"parts":[{"text":"thinking","thought":true},{"text":"click 1 2"}]}}]}"#;
        assert_eq!(delta(data), Some("click 1 2".to_string()));
        assert_eq!(delta(r#"{"candidates":[{"content":{"parts":[]}}]}"#), None);
    }
}
