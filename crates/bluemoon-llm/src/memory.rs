//! Long-term memory through a Hindsight server (github.com/vectorize-io/hindsight).
//!
//! Off until `[memory] url` is set. Storing is asynchronous on the server, and
//! both calls have a short time limit, so a slow or absent server never blocks
//! a task. Dictated text is never stored: only tasks and their results.

use std::time::Duration;

use serde_json::{json, Value};

/// The longest wait for old memories before a task starts.
const RECALL_LIMIT: Duration = Duration::from_millis(800);
const RETAIN_LIMIT: Duration = Duration::from_secs(3);
const MAX_MEMORIES: usize = 6;

#[derive(Debug, Clone)]
pub struct Memory {
    base: String,
    client: reqwest::Client,
}

impl Memory {
    /// `None` when memory is not configured. The URL must be HTTPS or loopback.
    pub fn new(url: &str, bank: &str) -> Result<Option<Self>, String> {
        let url = url.trim().trim_end_matches('/');
        if url.is_empty() {
            return Ok(None);
        }
        bluemoon_core::config::check_base_url("memory", url)?;
        let bank = bank.trim();
        let bank = if bank.is_empty() { "bluemoon" } else { bank };
        if !bank
            .chars()
            .all(|c| c.is_alphanumeric() || "-_".contains(c))
        {
            return Err("memory bank: use letters, digits, - and _ only".into());
        }
        Ok(Some(Self {
            base: format!("{url}/v1/default/banks/{bank}/memories"),
            client: reqwest::Client::new(),
        }))
    }

    /// Facts from earlier sessions that fit the task. Empty on any failure.
    pub async fn recall(&self, task: &str) -> Vec<String> {
        let request = self
            .client
            .post(format!("{}/recall", self.base))
            .timeout(RECALL_LIMIT)
            .json(&json!({"query": task, "budget": "low", "max_tokens": 600}));
        let reply: Value = match request.send().await.and_then(|r| r.error_for_status()) {
            Ok(response) => response.json().await.unwrap_or_default(),
            Err(e) => {
                tracing::warn!("memory recall failed: {e}");
                return Vec::new();
            }
        };
        reply["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["text"].as_str())
            .take(MAX_MEMORIES)
            // One line each, so a memory cannot add lines to the prompt.
            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }

    /// Store what happened. The server processes it later.
    pub async fn retain(&self, content: &str) {
        let body = json!({
            "items": [{"content": content, "context": "Blue Moon task on Windows"}],
            "async": true
        });
        let request = self
            .client
            .post(&self.base)
            .timeout(RETAIN_LIMIT)
            .json(&body);
        if let Err(e) = request.send().await.and_then(|r| r.error_for_status()) {
            tracing::warn!("memory retain failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Answer one request with `reply`, and give back what arrived.
    async fn server(reply: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0u8; 4096];
            while !seen.ends_with(b"}") {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0, "request ended early");
                seen.extend_from_slice(&chunk[..n]);
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                reply.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn off_without_a_url_and_strict_with_one() {
        assert!(Memory::new("", "x").unwrap().is_none());
        assert!(Memory::new("http://example.com", "x").is_err());
        assert!(Memory::new("http://127.0.0.1:8888", "../x").is_err());
    }

    #[tokio::test]
    async fn recall_reads_one_line_per_memory() {
        let (url, seen) = server(r#"{"results":[{"id":"1","text":"Uses\n  Notepad"}]}"#).await;
        let memory = Memory::new(&url, "").unwrap().unwrap();
        assert_eq!(memory.recall("open my notes").await, vec!["Uses Notepad"]);
        let request = seen.await.unwrap();
        assert!(request.starts_with("POST /v1/default/banks/bluemoon/memories/recall"));
    }

    #[tokio::test]
    async fn retain_is_asynchronous_and_a_dead_server_is_silent() {
        let (url, seen) = server("{}").await;
        Memory::new(&url, "me")
            .unwrap()
            .unwrap()
            .retain("opened Notepad")
            .await;
        let request = seen.await.unwrap();
        assert!(request.starts_with("POST /v1/default/banks/me/memories "));
        assert!(request.contains(r#""async":true"#));
        // Nothing listens on port 9: recall returns nothing and does not fail.
        let gone = Memory::new("http://127.0.0.1:9", "me").unwrap().unwrap();
        assert!(gone.recall("x").await.is_empty());
    }
}
