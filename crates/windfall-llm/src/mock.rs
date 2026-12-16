//! Offline scripted provider for tests, demos and the e2e harness.
//!
//! The script is a list of steps; text steps are emitted in small pieces so
//! the streaming line parser is exercised exactly like with a real model.

use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError};
use futures_util::stream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// One step of a mock reply.
#[derive(Debug, Clone, PartialEq)]
pub enum MockStep {
    Text(String),
    Error(String),
    Delay(Duration),
}

/// A provider that replays a scripted reply per turn, ignoring the request
/// content. The first stream() gets the first turn's script, and so on; after
/// the script ends, every call gets an empty reply.
pub struct MockProvider {
    name: String,
    turns: Arc<Vec<Vec<MockStep>>>,
    cursor: AtomicUsize,
    recorded: Option<Arc<std::sync::Mutex<Vec<ChatRequest>>>>,
}

impl MockProvider {
    /// One turn from a flat script (the common case).
    pub fn new(name: impl Into<String>, steps: Vec<MockStep>) -> Self {
        Self::multi_turn(name, vec![steps])
    }

    /// A scripted reply per turn.
    pub fn multi_turn(name: impl Into<String>, turns: Vec<Vec<MockStep>>) -> Self {
        Self {
            name: name.into(),
            turns: Arc::new(turns),
            cursor: AtomicUsize::new(0),
            recorded: None,
        }
    }

    /// Keep every request this provider receives (for tests that assert on
    /// what the brain sent, e.g. inspect images).
    pub fn with_recorder(mut self, log: Arc<std::sync::Mutex<Vec<ChatRequest>>>) -> Self {
        self.recorded = Some(log);
        self
    }

    /// Split `text` into small pieces (4 chars) like a streamed completion.
    pub fn text_pieces(text: &str) -> Vec<MockStep> {
        text.chars()
            .collect::<Vec<_>>()
            .chunks(4)
            .map(|c| MockStep::Text(c.iter().collect()))
            .collect()
    }

    /// The scripted demo model: a tiny plan that clicks, types and finishes.
    pub fn demo() -> Self {
        let mut steps = Vec::new();
        steps.push(MockStep::Delay(Duration::from_millis(20)));
        steps.extend(Self::text_pieces("click 400 300\n"));
        steps.extend(Self::text_pieces("type \"hello from windfall\"\n"));
        steps.extend(Self::text_pieces("done \"demo finished\"\n"));
        Self::new("mock:demo", steps)
    }
}

impl ModelProvider for MockProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn stream<'a>(
        &'a self,
        request: ChatRequest,
    ) -> ItemStream<'a, Result<String, ProviderError>> {
        if let Some(log) = &self.recorded {
            log.lock().expect("recorder").push(request);
        }
        let turn = self.cursor.fetch_add(1, Ordering::SeqCst);
        let steps: Vec<MockStep> = self.turns.get(turn).cloned().unwrap_or_default();
        Box::pin(stream::unfold(steps.into_iter(), |mut it| async move {
            loop {
                match it.next()? {
                    MockStep::Text(t) => return Some((Ok(t), it)),
                    MockStep::Error(e) => return Some((Err(ProviderError::Protocol(e)), it)),
                    MockStep::Delay(d) => tokio::time::sleep(d).await,
                }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Message, Role};
    use futures_util::StreamExt;

    #[tokio::test]
    async fn demo_streams_command_lines() {
        let p = MockProvider::demo();
        let stream = p.stream(ChatRequest {
            messages: vec![Message {
                role: Role::User,
                content: "do it".into(),
            }],
            images: vec![],
            max_tokens: 10,
        });
        let text: String = stream
            .filter_map(|r| async move { r.ok() })
            .collect::<String>()
            .await;
        assert!(text.contains("click 400 300"));
        assert!(text.contains("done"));
    }

    #[tokio::test]
    async fn errors_are_yielded_in_order() {
        let p = MockProvider::new(
            "mock:err",
            vec![MockStep::Text("a".into()), MockStep::Error("boom".into())],
        );
        let mut s = p.stream(ChatRequest::default());
        assert_eq!(s.next().await.unwrap().unwrap(), "a");
        assert!(s.next().await.unwrap().is_err());
    }
}
