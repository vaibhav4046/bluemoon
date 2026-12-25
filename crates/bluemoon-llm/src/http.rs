//! One streaming-HTTP driver shared by every HTTP-based provider.
//!
//! Responsibilities: send, surface HTTP errors (scrubbed of keys), reassemble
//! UTF-8 across chunk boundaries, parse SSE, extract text deltas and forward
//! them as they arrive.

use crate::provider::ProviderError;
use crate::redact::scrub;
use crate::sse::{SseBuffer, Utf8Lane};
use futures_util::StreamExt;
use std::sync::OnceLock;
use tokio::sync::mpsc;

/// Shared keep-alive HTTP client warmed on speech onset / hold-key down.
pub fn shared_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .unwrap_or_default()
    })
}

/// Most events are text only, so they are not read two times.
fn note(call: &mut crate::meter::Call, data: &str) {
    if data.contains("usage") {
        if let Ok(event) = serde_json::from_str(data) {
            call.read(&event);
        }
    }
}

/// Stream `req`'s response, calling `extract` on every SSE data payload.
pub async fn http_stream(
    req: reqwest::RequestBuilder,
    tx: mpsc::Sender<Result<String, ProviderError>>,
    extract: fn(&str) -> Option<String>,
) {
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            let _ = tx
                .send(Err(ProviderError::Transport(scrub(&e.to_string()))))
                .await;
            return;
        }
    };
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        let _ = tx
            .send(Err(ProviderError::Http {
                status,
                message: scrub(&body),
            }))
            .await;
        return;
    }
    let mut call = crate::meter::Call::default();
    let mut bytes = resp.bytes_stream();
    let mut lane = Utf8Lane::new();
    let mut sse = SseBuffer::new();
    while let Some(chunk) = bytes.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                let _ = tx
                    .send(Err(ProviderError::Transport(scrub(&e.to_string()))))
                    .await;
                return;
            }
        };
        let text = lane.push(&chunk);
        for ev in sse.push(&text) {
            note(&mut call, &ev.data);
            if let Some(delta) = extract(&ev.data) {
                if tx.send(Ok(delta)).await.is_err() {
                    return; // the consumer went away
                }
            }
        }
    }
    let tail = lane.flush();
    for ev in sse.push(&tail) {
        note(&mut call, &ev.data);
        if let Some(delta) = extract(&ev.data) {
            let _ = tx.send(Ok(delta)).await;
        }
    }
    if let Some(ev) = sse.flush() {
        note(&mut call, &ev.data);
        if let Some(delta) = extract(&ev.data) {
            let _ = tx.send(Ok(delta)).await;
        }
    }
}
