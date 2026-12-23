//! Append-only JSONL trace store: one record per event, local only, with
//! secret redaction on the way in so a key can never land in a log.
//!
//! Records are `{"ts_ms": ..., "session": ..., "kind": ..., ...fields}` and are
//! written under `<dir>/<session>/trace.jsonl`. Frames are never stored, only
//! their metadata.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Patterns that look like credentials. Anything matching is replaced by
/// `[redacted]` before it can be written.
static SECRET_PREFIXES: &[&str] = &[
    "sk-",
    "sk_",
    "sk-ant-",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "AIza",
    "gsk_",
    "hf_",
];

/// Redact obvious credentials from free text.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(' ') {
        let trimmed = word.trim_end();
        // See through JSON/PowerShell-style quoting around the token.
        let core =
            trimmed.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
        let looks_secret = SECRET_PREFIXES.iter().any(|p| core.starts_with(p))
            || (core.len() >= 32 && core.chars().all(|c| c.is_ascii_alphanumeric()));
        if looks_secret {
            out.push_str("[redacted]");
            if word.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push_str(word);
        }
    }
    out
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The six clocks of one action, in milliseconds. `None` means "not measured
/// this time" - never invented.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SixClocks {
    /// Frame acquisition / screenshot latency.
    pub observe: Option<f64>,
    /// Network time to the model.
    pub transport: Option<f64>,
    /// Model inference to first action line.
    pub infer: Option<f64>,
    /// Posting the input.
    pub dispatch: Option<f64>,
    /// The app answering.
    pub app_response: Option<f64>,
    /// Fresh frame after the action.
    pub feedback: Option<f64>,
}

impl SixClocks {
    /// Sum of whatever was measured.
    pub fn total_ms(&self) -> f64 {
        [
            self.observe,
            self.transport,
            self.infer,
            self.dispatch,
            self.app_response,
            self.feedback,
        ]
        .into_iter()
        .flatten()
        .sum()
    }

    /// The time to first action: observation + inference + dispatch.
    pub fn ttfa_ms(&self) -> Option<f64> {
        match (self.observe, self.infer, self.dispatch) {
            (Some(o), Some(i), Some(d)) => Some(o + i + d),
            _ => None,
        }
    }

    pub fn as_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// Full unified 6-clock action telemetry row written to JSONL (`03_TECH_SPECS` §4).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActionTelemetry {
    pub ts_ms: u64,
    pub session_id: String,
    pub turn: u32,
    pub lane: String,
    pub scenario: String,
    pub model: String,
    pub decider: String,
    pub endpoint_ms: f64,
    pub observe_ms: f64,
    pub transport_ms: f64,
    pub infer_ms: f64,
    pub dispatch_ms: f64,
    pub feedback_ms: f64,
    pub planner_calls: u32,
    pub frames_sent: u32,
    pub tokens_in: u32,
    pub tokens_out: u32,
    pub usd_est: f64,
    pub command: String,
    pub safety_verdict: String,
    pub success: bool,
    pub error: Option<String>,
}

impl ActionTelemetry {
    pub fn total_ms(&self) -> f64 {
        self.endpoint_ms
            + self.observe_ms
            + self.transport_ms
            + self.infer_ms
            + self.dispatch_ms
            + self.feedback_ms
    }

    pub fn ttfa_ms(&self) -> f64 {
        self.observe_ms + self.infer_ms + self.dispatch_ms
    }
}

/// One JSONL file per session.
#[derive(Debug)]
pub struct TraceStore {
    path: PathBuf,
    file: Mutex<File>,
    session: String,
}

impl TraceStore {
    /// Open (or create) `dir/<session>/trace.jsonl`.
    pub fn open(dir: &Path, session: &str) -> std::io::Result<Self> {
        let path = dir.join(session).join("trace.jsonl");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            path,
            file: Mutex::new(file),
            session: session.to_string(),
        })
    }

    /// Default trace directory: `BLUEMOON_TRACE_DIR`, else the user data dir.
    pub fn default_dir() -> PathBuf {
        if let Some(d) = std::env::var_os("BLUEMOON_TRACE_DIR") {
            return PathBuf::from(d);
        }
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("bluemoon")
            .join("runs")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one event. `fields` must be a JSON object; it is merged into the
    /// record. String values are redacted recursively.
    pub fn record(&self, kind: &str, fields: Value) {
        let mut rec = json!({
            "ts_ms": now_ms(),
            "session": self.session,
            "kind": kind,
        });
        if let (Some(obj), Some(map)) = (rec.as_object_mut(), fields.as_object()) {
            for (k, v) in map {
                obj.insert(k.clone(), redact_value(v));
            }
        }
        let line = rec.to_string();
        // Never block the caller on the log file; a dropped record is fine.
        if let Some(mut f) = self.file.try_lock() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.write_all(b"\n");
        }
    }

    /// Convenience for latency breakdowns: all six clocks, each optional.
    pub fn timing(&self, cmd: &str, clocks: SixClocks) {
        self.record(
            "timing",
            json!({"cmd": cmd, "clocks": clocks.as_json(), "total_ms": clocks.total_ms(), "ttfa_ms": clocks.ttfa_ms()}),
        );
    }

    /// Record a unified 6-clock [`ActionTelemetry`] event with redacted command
    /// and error strings.
    pub fn record_action(&self, row: &ActionTelemetry) {
        let mut clean = row.clone();
        if clean.ts_ms == 0 {
            clean.ts_ms = now_ms();
        }
        if clean.session_id.is_empty() {
            clean.session_id.clone_from(&self.session);
        }
        clean.command = redact(&clean.command);
        clean.error = clean.error.map(|e| redact(&e));
        if let Ok(val) = serde_json::to_value(clean) {
            self.record("action", val);
        }
    }
}

fn redact_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(redact(s)),
        Value::Array(a) => Value::Array(a.iter().map(redact_value).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), redact_value(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_key_like_tokens() {
        let s = redact("using key sk-abcd1234 and ghp_ZZZZ for auth");
        assert!(!s.contains("sk-abcd1234"));
        assert!(!s.contains("ghp_ZZZZ"));
        assert!(s.contains("[redacted]"));
    }

    #[test]
    fn keeps_ordinary_words() {
        assert_eq!(redact("click the Save button"), "click the Save button");
    }

    #[test]
    fn writes_jsonl_records_with_redaction() {
        let dir = tempfile::tempdir().unwrap();
        let store = TraceStore::open(dir.path(), "s_test").unwrap();
        store.record(
            "command",
            serde_json::json!({"line": "type \"sk-secret123\"", "ok": true}),
        );
        store.timing(
            "click",
            SixClocks {
                observe: Some(1.0),
                infer: Some(2.0),
                dispatch: Some(0.5),
                ..Default::default()
            },
        );
        let text = std::fs::read_to_string(dir.path().join("s_test").join("trace.jsonl")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(!text.contains("sk-secret123"));
        let rec: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(rec["kind"], "command");
        assert_eq!(rec["ok"], true);
    }
}
