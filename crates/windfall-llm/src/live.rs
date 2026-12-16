//! Live mode: a realtime multimodal backend that hears, sees and calls tools.
//!
//! The backend is deliberately dumb about policy: it emits events, and the
//! brain runs every tool call through the same safety gate and executor as
//! the planner. Cloud backends (Gemini Live, OpenAI Realtime) implement
//! [`LiveBackend`]; [`FakeLive`] scripts it for offline tests.

/// One thing a live session produced.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveEvent {
    /// The user's speech, as transcribed (partials have `final_chunk=false`).
    TranscriptIn { text: String, final_chunk: bool },
    /// The agent's spoken or written reply.
    TranscriptOut { text: String },
    /// The model wants a tool run: `act`, `say` or `find`.
    ToolCall { call_id: String, name: String, args: serde_json::Value },
    /// The model finished its turn.
    TurnComplete,
    /// The session broke.
    Error(String),
}

/// A source of live events.
pub trait LiveBackend: Send {
    /// `gemini-live:...`, `openai-realtime:...`, `fake:live`.
    fn name(&self) -> &str;
    /// Block for the next event; `None` when the session is over.
    fn next_event(&mut self) -> Option<LiveEvent>;
}

/// A scripted live backend for tests and offline demos.
pub struct FakeLive {
    events: std::vec::IntoIter<LiveEvent>,
}

impl FakeLive {
    pub fn new(events: Vec<LiveEvent>) -> Self {
        Self { events: events.into_iter() }
    }
}

impl LiveBackend for FakeLive {
    fn name(&self) -> &str {
        "fake:live"
    }

    fn next_event(&mut self) -> Option<LiveEvent> {
        self.events.next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_live_yields_events_in_order() {
        let mut live = FakeLive::new(vec![
            LiveEvent::TranscriptIn { text: "open notepad".into(), final_chunk: true },
            LiveEvent::ToolCall { call_id: "t1".into(), name: "act".into(), args: serde_json::json!({"lines": ["click 1 2"]}) },
            LiveEvent::TurnComplete,
        ]);
        assert_eq!(live.name(), "fake:live");
        assert!(matches!(live.next_event(), Some(LiveEvent::TranscriptIn { .. })));
        assert!(matches!(live.next_event(), Some(LiveEvent::ToolCall { .. })));
        assert!(matches!(live.next_event(), Some(LiveEvent::TurnComplete)));
        assert_eq!(live.next_event(), None);
    }
}
