//! Server-sent events, parsed incrementally.
//!
//! HTTP chunks can split anywhere - mid line, mid UTF-8 character. [`Utf8Lane`]
//! repairs the characters, [`SseBuffer`] repairs the lines and emits one
//! [`SseEvent`] per blank-line-terminated block.

/// Reassembles UTF-8 characters split across byte chunks.
#[derive(Debug, Default)]
pub struct Utf8Lane {
    carry: Vec<u8>,
}

impl Utf8Lane {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw bytes, get the longest valid prefix as text. An incomplete
    /// trailing character is kept for the next call.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        let mut buf = std::mem::take(&mut self.carry);
        buf.extend_from_slice(bytes);
        match std::str::from_utf8(&buf) {
            Ok(s) => {
                let out = s.to_string();
                self.carry.clear();
                out
            }
            Err(e) => {
                let valid = e.valid_up_to();
                let out = String::from_utf8_lossy(&buf[..valid]).into_owned();
                self.carry = buf[valid..].to_vec();
                out
            }
        }
    }

    /// Anything still held at end of stream (a truncated character).
    pub fn flush(&mut self) -> String {
        let rest = std::mem::take(&mut self.carry);
        String::from_utf8_lossy(&rest).into_owned()
    }
}

/// One dispatched SSE event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Incremental SSE parser.
#[derive(Debug, Default)]
pub struct SseBuffer {
    line_buf: String,
    data: Vec<String>,
    event: Option<String>,
}

impl SseBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed text; returns every event completed so far.
    pub fn push(&mut self, chunk: &str) -> Vec<SseEvent> {
        let mut out = Vec::new();
        for ch in chunk.chars() {
            if ch == '\n' {
                let line = std::mem::take(&mut self.line_buf);
                let line = line.strip_suffix('\r').unwrap_or(&line).to_string();
                if line.is_empty() {
                    if let Some(ev) = self.dispatch() {
                        out.push(ev);
                    }
                } else if let Some(rest) = line.strip_prefix("data:") {
                    self.data
                        .push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
                } else if let Some(rest) = line.strip_prefix("event:") {
                    self.event = Some(rest.strip_prefix(' ').unwrap_or(rest).to_string());
                }
                // `id:`, `retry:` and `: comment` lines are ignored.
            } else {
                self.line_buf.push(ch);
            }
        }
        out
    }

    /// Flush a final event that was not terminated by a blank line.
    pub fn flush(&mut self) -> Option<SseEvent> {
        if !self.line_buf.is_empty() {
            let line = std::mem::take(&mut self.line_buf);
            if let Some(rest) = line.strip_prefix("data:") {
                self.data
                    .push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            }
        }
        self.dispatch()
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        if self.data.is_empty() && self.event.is_none() {
            return None;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        let event = self.event.take();
        Some(SseEvent { event, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_lane_repairs_split_characters() {
        // "é" is C3 A9; split it.
        let mut lane = Utf8Lane::new();
        assert_eq!(lane.push(b"caf\xC3"), "caf");
        assert_eq!(lane.push(b"\xA9 ok"), "é ok");
        assert_eq!(lane.flush(), "");
    }

    #[test]
    fn sse_parses_simple_events() {
        let mut sse = SseBuffer::new();
        let evs = sse.push("data: hello\n\ndata: world\n\n");
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].data, "hello");
        assert_eq!(evs[1].data, "world");
    }

    #[test]
    fn sse_handles_split_chunks_and_crlf() {
        let mut sse = SseBuffer::new();
        assert!(sse.push("data: par").is_empty());
        let evs = sse.push("t one\r\n\r\ndata: two\n\n");
        assert_eq!(
            evs,
            vec![
                SseEvent {
                    event: None,
                    data: "part one".into()
                },
                SseEvent {
                    event: None,
                    data: "two".into()
                },
            ]
        );
    }

    #[test]
    fn sse_multiline_data_joins_with_newline() {
        let mut sse = SseBuffer::new();
        let evs = sse.push("data: line1\ndata: line2\n\n");
        assert_eq!(evs[0].data, "line1\nline2");
    }

    #[test]
    fn sse_named_events_and_comments() {
        let mut sse = SseBuffer::new();
        let evs = sse.push(": keepalive\nevent: delta\ndata: x\n\n");
        assert_eq!(evs[0].event.as_deref(), Some("delta"));
        assert_eq!(evs[0].data, "x");
    }

    #[test]
    fn sse_flushes_unterminated_tail() {
        let mut sse = SseBuffer::new();
        assert!(sse.push("data: tail").is_empty());
        assert_eq!(sse.flush().unwrap().data, "tail");
    }
}
