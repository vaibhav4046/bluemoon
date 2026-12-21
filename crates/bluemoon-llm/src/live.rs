//! Live mode: a realtime multimodal backend that hears, sees and calls tools.
//!
//! The backend is deliberately dumb about policy: it emits events, and the
//! brain runs every tool call through the same safety gate and executor as
//! the planner. Cloud backends ([`crate::live_gemini::GeminiLiveBackend`],
//! [`crate::live_openai::OpenAiRealtimeBackend`]) implement [`LiveBackend`];
//! [`FakeLive`] scripts it for offline tests.

use crate::ProviderError;
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio_tungstenite::tungstenite::{ClientRequestBuilder, Message};

/// Function declaration exposed to a realtime live model.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// All 6 Freefall Live tools exposed to realtime multimodal agents.
pub fn default_live_tools() -> Vec<LiveToolSpec> {
    vec![
        LiveToolSpec {
            name: "act".into(),
            description: "Run Blue Moon DSL command lines in order (click @\"target\", type \"text\", press KEY, scroll, wait). Use @\"description\" or @tN ref instead of coordinates.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "One command per item."
                    }
                },
                "required": ["lines"]
            }),
        },
        LiveToolSpec {
            name: "find".into(),
            description: "Locate a visible UI element by description. Returns a ref (t1, t2...) for act, or found=false.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string" }
                },
                "required": ["target"]
            }),
        },
        LiveToolSpec {
            name: "check".into(),
            description: "Ask a fast verifier a yes/no question about the current screen.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string" }
                },
                "required": ["question"]
            }),
        },
        LiveToolSpec {
            name: "say".into(),
            description: "Show a short spoken/text message to the user on screen.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }),
        },
        LiveToolSpec {
            name: "draw".into(),
            description: "Draw on the user's screen to show where (circle, arrow, highlight, clear). Never acts. Use @\"description\" for a place.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "One draw line per item."
                    }
                },
                "required": ["lines"]
            }),
        },
        LiveToolSpec {
            name: "task".into(),
            description: "Task list and delegation. op: delegate (run a multi-step job with planner), add, status, stop.".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["delegate", "add", "status", "stop"] },
                    "text": { "type": "string" }
                },
                "required": ["op"]
            }),
        },
    ]
}

/// Resample mono PCM16LE bytes from `from_rate` to `to_rate` (linear interpolation).
pub fn resample_pcm16(pcm16le: &[u8], from_rate: u32, to_rate: u32) -> Vec<u8> {
    if from_rate == to_rate || from_rate == 0 || to_rate == 0 || pcm16le.len() < 2 {
        return pcm16le.to_vec();
    }
    let samples: Vec<i16> = pcm16le
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect();
    if samples.is_empty() {
        return Vec::new();
    }
    let out_len =
        ((samples.len() as u64 * u64::from(to_rate)) / u64::from(from_rate)).max(1) as usize;
    let ratio = (samples.len() - 1) as f64 / (out_len.saturating_sub(1).max(1)) as f64;
    let mut out = Vec::with_capacity(out_len * 2);
    for i in 0..out_len {
        let pos = (i as f64) * ratio;
        let idx = (pos.floor() as usize).min(samples.len() - 1);
        let next = (idx + 1).min(samples.len() - 1);
        let frac = pos - idx as f64;
        let val = (samples[idx] as f64 * (1.0 - frac) + samples[next] as f64 * frac)
            .round()
            .clamp(i16::MIN as f64, i16::MAX as f64) as i16;
        out.extend_from_slice(&val.to_le_bytes());
    }
    out
}

/// One thing a live session produced.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveEvent {
    /// The user's speech, as transcribed (partials have `final_chunk=false`).
    TranscriptIn { text: String, final_chunk: bool },
    /// The agent's spoken or written reply.
    TranscriptOut { text: String },
    /// PCM16LE voice audio output from the realtime model.
    AudioOut { pcm16le: Vec<u8>, sample_rate: u32 },
    /// The model wants a tool run: `act`, `find`, `check`, `say`, `draw`, or `task`.
    ToolCall {
        call_id: String,
        name: String,
        args: serde_json::Value,
    },
    /// The model finished its turn.
    TurnComplete,
    /// The session broke.
    Error(String),
}

/// Outbound messages pushed from the brain/caller into an active WebSocket session.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) enum OutboundMsg {
    Text(String),
    Frame(Vec<u8>),
    Audio {
        pcm16le: Vec<u8>,
        sample_rate: u32,
    },
    ToolResult {
        call_id: String,
        name: String,
        result: serde_json::Value,
    },
    Close,
}

/// A source of live events.
pub trait LiveBackend: Send {
    /// `gemini-live:...`, `openai-realtime:...`, `fake:live`.
    fn name(&self) -> &str;
    /// Block for the next event; `None` when the session is over.
    fn next_event(&mut self) -> Option<LiveEvent>;

    /// Non-blocking poll for the next event; `None` when none is ready yet (or
    /// when the backend only implements blocking [`next_event`](Self::next_event)).
    /// Duplex voice sessions poll this so microphone audio keeps streaming while
    /// the model is silent.
    fn try_next_event(&mut self) -> Option<LiveEvent> {
        None
    }

    /// Whether the backend can never produce another event (its session closed).
    /// Polled by duplex voice sessions alongside [`try_next_event`](Self::try_next_event).
    fn is_closed(&self) -> bool {
        false
    }

    /// Sample rate, in Hz, the backend expects for [`send_audio`](Self::send_audio)
    /// input. Duplex voice sessions resample microphone audio to this rate.
    fn input_sample_rate(&self) -> u32 {
        16_000
    }

    fn send_text(&mut self, _text: &str) -> Result<(), ProviderError> {
        Ok(())
    }
    fn send_frame(&mut self, _jpeg: &[u8]) -> Result<(), ProviderError> {
        Ok(())
    }
    fn send_audio(&mut self, _pcm16le: &[u8], _sample_rate: u32) -> Result<(), ProviderError> {
        Ok(())
    }
    fn send_tool_result(
        &mut self,
        _call_id: &str,
        _name: &str,
        _result: &serde_json::Value,
    ) -> Result<(), ProviderError> {
        Ok(())
    }
    fn close(&mut self) {}
}

/// Handle shared by both [`GeminiLiveBackend`] and [`OpenAiRealtimeBackend`]
/// to talk to their dedicated WebSocket thread.
pub(crate) struct WsLiveHandle {
    pub name: String,
    pub events_rx: Receiver<LiveEvent>,
    pub cmd_tx: Sender<OutboundMsg>,
    pub join: Option<std::thread::JoinHandle<()>>,
}

impl WsLiveHandle {
    pub fn send(&self, msg: OutboundMsg) -> Result<(), ProviderError> {
        self.cmd_tx
            .send(msg)
            .map_err(|_| ProviderError::Transport("live session closed".into()))
    }

    /// Non-blocking poll for a decoded server event.
    pub fn try_event(&self) -> Option<LiveEvent> {
        self.events_rx.try_recv().ok()
    }

    /// True once the WebSocket thread has finished and every queued event was drained.
    pub fn is_closed(&self) -> bool {
        self.events_rx.is_empty() && self.join.as_ref().is_none_or(|j| j.is_finished())
    }

    pub fn close_session(&mut self) {
        let _ = self.cmd_tx.send(OutboundMsg::Close);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for WsLiveHandle {
    fn drop(&mut self) {
        self.close_session();
    }
}

/// Spawn a dedicated thread + current-thread Tokio runtime that connects over
/// WebSocket, sends the initial setup payload(s), and pumps bidirectional JSON
/// text messages between channels and the socket.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_ws_session<Enc, Dec>(
    thread_name: &str,
    backend_name: String,
    ws_url: String,
    headers: Vec<(String, String)>,
    initial_json: Vec<serde_json::Value>,
    mut encode_outbound: Enc,
    mut decode_inbound: Dec,
) -> Result<WsLiveHandle, ProviderError>
where
    Enc: FnMut(OutboundMsg) -> Vec<serde_json::Value> + Send + 'static,
    Dec: FnMut(&str) -> Vec<LiveEvent> + Send + 'static,
{
    let (events_tx, events_rx) = unbounded::<LiveEvent>();
    let (cmd_tx, cmd_rx) = unbounded::<OutboundMsg>();
    let (ready_tx, ready_rx) = bounded::<Result<(), ProviderError>>(1);
    let (async_cmd_tx, mut async_cmd_rx) = tokio::sync::mpsc::unbounded_channel::<OutboundMsg>();

    // Forward synchronous crossbeam commands to tokio mpsc without busy waiting.
    let fwd_tx = async_cmd_tx.clone();
    let _fwd = std::thread::Builder::new()
        .name(format!("{thread_name}-fwd"))
        .spawn(move || {
            while let Ok(msg) = cmd_rx.recv() {
                let is_close = matches!(msg, OutboundMsg::Close);
                if fwd_tx.send(msg).is_err() || is_close {
                    break;
                }
            }
        })
        .map_err(|e| ProviderError::Transport(e.to_string()))?;

    let join = std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(ProviderError::Transport(e.to_string())));
                    return;
                }
            };
            rt.block_on(async move {
                let uri: tokio_tungstenite::tungstenite::http::Uri = match ws_url.parse() {
                    Ok(u) => u,
                    Err(e) => {
                        let _ = ready_tx.send(Err(ProviderError::Protocol(format!(
                            "invalid WebSocket URL: {e}"
                        ))));
                        return;
                    }
                };
                let mut builder = ClientRequestBuilder::new(uri);
                for (k, v) in headers {
                    builder = builder.with_header(k, v);
                }
                let connect_res = tokio::time::timeout(
                    Duration::from_secs(15),
                    tokio_tungstenite::connect_async(builder),
                )
                .await;
                let (mut ws, _) = match connect_res {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(e)) => {
                        let _ = ready_tx.send(Err(ProviderError::Transport(crate::redact::scrub(
                            &e.to_string(),
                        ))));
                        return;
                    }
                    Err(_) => {
                        let _ = ready_tx.send(Err(ProviderError::Transport(
                            "WebSocket handshake timed out".into(),
                        )));
                        return;
                    }
                };

                for payload in initial_json {
                    if let Err(e) = ws.send(Message::text(payload.to_string())).await {
                        let _ = ready_tx.send(Err(ProviderError::Transport(crate::redact::scrub(
                            &e.to_string(),
                        ))));
                        return;
                    }
                }
                let _ = ready_tx.send(Ok(()));

                loop {
                    tokio::select! {
                        maybe_cmd = async_cmd_rx.recv() => {
                            let Some(cmd) = maybe_cmd else { break };
                            if matches!(cmd, OutboundMsg::Close) {
                                let _ = ws.close(None).await;
                                break;
                            }
                            for payload in encode_outbound(cmd) {
                                if let Err(e) = ws.send(Message::text(payload.to_string())).await {
                                    let _ = events_tx.send(LiveEvent::Error(crate::redact::scrub(&e.to_string())));
                                    return;
                                }
                            }
                        }
                        inbound = ws.next() => {
                            match inbound {
                                Some(Ok(Message::Text(text))) => {
                                    for ev in decode_inbound(text.as_str()) {
                                        let _ = events_tx.send(ev);
                                    }
                                }
                                Some(Ok(Message::Binary(bytes))) => {
                                    if let Ok(text) = std::str::from_utf8(bytes.as_ref()) {
                                        for ev in decode_inbound(text) {
                                            let _ = events_tx.send(ev);
                                        }
                                    }
                                }
                                Some(Ok(Message::Close(_))) | None => break,
                                Some(Ok(_)) => {}
                                Some(Err(e)) => {
                                    let _ = events_tx.send(LiveEvent::Error(crate::redact::scrub(&e.to_string())));
                                    break;
                                }
                            }
                        }
                    }
                }
            });
        })
        .map_err(|e| ProviderError::Transport(e.to_string()))?;

    match ready_rx.recv_timeout(Duration::from_secs(16)) {
        Ok(Ok(())) => Ok(WsLiveHandle {
            name: backend_name,
            events_rx,
            cmd_tx,
            join: Some(join),
        }),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(ProviderError::Transport(
            "timed out waiting for live WebSocket setup".into(),
        )),
    }
}

/// A scripted live backend for tests and offline demos.
pub struct FakeLive {
    events: std::vec::IntoIter<LiveEvent>,
}

impl FakeLive {
    pub fn new(events: Vec<LiveEvent>) -> Self {
        Self {
            events: events.into_iter(),
        }
    }
}

impl LiveBackend for FakeLive {
    fn name(&self) -> &str {
        "fake:live"
    }

    fn next_event(&mut self) -> Option<LiveEvent> {
        self.events.next()
    }

    fn try_next_event(&mut self) -> Option<LiveEvent> {
        self.events.next()
    }

    fn is_closed(&self) -> bool {
        self.events.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_live_yields_events_in_order() {
        let mut live = FakeLive::new(vec![
            LiveEvent::TranscriptIn {
                text: "open notepad".into(),
                final_chunk: true,
            },
            LiveEvent::ToolCall {
                call_id: "t1".into(),
                name: "act".into(),
                args: serde_json::json!({"lines": ["click 1 2"]}),
            },
            LiveEvent::TurnComplete,
        ]);
        assert_eq!(live.name(), "fake:live");
        assert!(matches!(
            live.next_event(),
            Some(LiveEvent::TranscriptIn { .. })
        ));
        assert!(matches!(
            live.next_event(),
            Some(LiveEvent::ToolCall { .. })
        ));
        assert!(matches!(live.next_event(), Some(LiveEvent::TurnComplete)));
        assert_eq!(live.next_event(), None);
    }

    #[test]
    fn default_tools_cover_all_six_freefall_tools() {
        let names: Vec<String> = default_live_tools().into_iter().map(|t| t.name).collect();
        assert_eq!(names, vec!["act", "find", "check", "say", "draw", "task"]);
    }

    #[test]
    fn resample_pcm16_scales_sample_count() {
        let in_pcm = vec![0u8; 480 * 2]; // 480 samples at 24 kHz
        let out_pcm = resample_pcm16(&in_pcm, 24_000, 16_000);
        assert_eq!(out_pcm.len(), 320 * 2);
    }
}
