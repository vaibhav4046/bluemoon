//! `bluemoon replay`: read a run's `trace.jsonl`, render the 6-clock timing
//! table, and optionally replay recorded command lines in Dry-run mode with
//! zero OS input injection.

use bluemoon_core::config::SafetyConfig;
use bluemoon_core::dsl::parse_command;
use bluemoon_core::Mode;
use bluemoon_safety::gate::{Gate, GateContext, Verdict};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// A run folder name, never a path. A path could read any file or reach a share.
pub fn is_run_name(id: &str) -> bool {
    !id.is_empty()
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// Times for an MCP client. The first word of a command only, so typed text stays here.
pub fn timing_json(run_name: Option<String>, records: &[Value]) -> Value {
    let rows: Vec<Value> = extract_timings(records)
        .iter()
        .map(|r| json!({"cmd": r.cmd.split_whitespace().next(), "total_ms": r.total}))
        .collect();
    json!({"run": run_name, "count": records.len(), "timings": rows})
}

/// Locate a `trace.jsonl` file from either a file path, run dir, or runs root.
pub fn resolve_trace_path(root: &Path) -> Result<PathBuf, String> {
    if root.is_file() {
        return Ok(root.to_path_buf());
    }
    if root.join("trace.jsonl").is_file() {
        return Ok(root.join("trace.jsonl"));
    }
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .map_err(|e| format!("cannot read {}: {e}", root.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("trace.jsonl").is_file())
        .collect();
    dirs.sort();
    dirs.pop()
        .map(|d| d.join("trace.jsonl"))
        .ok_or_else(|| format!("no runs under {}", root.display()))
}

pub fn load_records(path: &Path) -> Result<Vec<Value>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect())
}

/// One row for the 6-clock summary table.
#[derive(Debug, Clone)]
pub struct TimingRow {
    pub cmd: String,
    pub observe: Option<f64>,
    pub transport: Option<f64>,
    pub infer: Option<f64>,
    pub dispatch: Option<f64>,
    pub app_response: Option<f64>,
    pub feedback: Option<f64>,
    pub total: Option<f64>,
}

pub fn extract_timings(records: &[Value]) -> Vec<TimingRow> {
    let mut rows = Vec::new();
    for rec in records {
        if rec["kind"] == "timing" {
            let clocks = &rec["clocks"];
            rows.push(TimingRow {
                cmd: rec["cmd"].as_str().unwrap_or("?").to_string(),
                observe: clocks["observe"].as_f64(),
                transport: clocks["transport"].as_f64(),
                infer: clocks["infer"].as_f64(),
                dispatch: clocks["dispatch"].as_f64(),
                app_response: clocks["app_response"].as_f64(),
                feedback: clocks["feedback"].as_f64(),
                total: rec["total_ms"].as_f64(),
            });
        } else if rec["kind"] == "action" {
            let obs = rec["observe_ms"].as_f64();
            let tr = rec["transport_ms"].as_f64();
            let inf = rec["infer_ms"].as_f64();
            let disp = rec["dispatch_ms"].as_f64();
            let fb = rec["feedback_ms"].as_f64();
            let total = [obs, tr, inf, disp, fb].into_iter().flatten().sum::<f64>();
            rows.push(TimingRow {
                cmd: rec["command"].as_str().unwrap_or("?").to_string(),
                observe: obs,
                transport: tr,
                infer: inf,
                dispatch: disp,
                app_response: None,
                feedback: fb,
                total: Some(total),
            });
        }
    }
    rows
}

fn fmt_opt(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.1}"))
        .unwrap_or_else(|| "-".to_string())
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    }
}

pub fn render_table(rows: &[TimingRow], command_count: usize) -> String {
    if rows.is_empty() {
        return format!("no timing records in this run (commands: {command_count})\n");
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<28} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8}",
        "command", "obs", "net", "infer", "disp", "app", "fb", "total"
    );
    let mut totals = Vec::new();
    for r in rows {
        let _ = writeln!(
            out,
            "{:<28} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8}",
            truncate(&r.cmd, 28),
            fmt_opt(r.observe),
            fmt_opt(r.transport),
            fmt_opt(r.infer),
            fmt_opt(r.dispatch),
            fmt_opt(r.app_response),
            fmt_opt(r.feedback),
            fmt_opt(r.total),
        );
        if let Some(t) = r.total {
            totals.push(t);
        }
    }
    if !totals.is_empty() {
        totals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med = totals[totals.len() / 2];
        let p95 = totals[((totals.len() as f64 - 1.0) * 0.95).round() as usize % totals.len()];
        let _ = writeln!(
            out,
            "\n{} commands - median {med:.1} ms, p95 {p95:.1} ms",
            totals.len()
        );
    }
    out
}

/// One simulated command result produced by [`dry_run_replay`].
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ReplayStep {
    pub line: String,
    pub verdict: String,
    pub outcome: String,
}

/// Replay recorded command lines through the Tier-1 safety gate and a Dry-run
/// executor. Never injects OS input.
pub fn dry_run_replay(records: &[Value], safety: &SafetyConfig) -> Vec<ReplayStep> {
    let gate = Gate::new(safety.clone());
    let ctx = GateContext {
        platform: "windows".into(),
        mode: Mode::DryRun,
        foreground: None,
    };
    let mut exec = crate::executor::Executor::new(Mode::DryRun);
    let mut steps = Vec::new();
    for rec in records {
        let line = match rec["kind"].as_str() {
            Some("command") => rec["line"].as_str(),
            Some("action") => rec["command"].as_str(),
            _ => None,
        };
        let Some(line) = line.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        match parse_command(line) {
            Ok(cmd) => {
                let verdict = match gate.tier1(&cmd, &ctx) {
                    Verdict::Allow => "allow",
                    Verdict::Confirm { .. } => "confirm",
                    Verdict::Block { .. } => "block",
                };
                let outcome = exec.execute(&cmd).summary();
                steps.push(ReplayStep {
                    line: line.to_string(),
                    verdict: verdict.to_string(),
                    outcome,
                });
            }
            Err(e) => {
                steps.push(ReplayStep {
                    line: line.to_string(),
                    verdict: "parse-error".to_string(),
                    outcome: e.to_string(),
                });
            }
        }
    }
    steps
}

pub fn summary_json(run_name: Option<String>, records: &[Value]) -> Value {
    let rows = extract_timings(records);
    json!({
        "run": run_name,
        "count": records.len(),
        "timings": rows.len(),
        "records": records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_id_is_never_a_path() {
        assert!(is_run_name("s_20261223-1012.a"));
        for bad in ["", "..", "../x", "a/b", "a\\b", "C:x", "\\\\host\\share"] {
            assert!(!is_run_name(bad), "{bad}");
        }
    }

    #[test]
    fn mcp_timings_leave_typed_text_out() {
        let records = vec![json!({"kind": "action", "command": "type \"secret words\""})];
        assert!(!timing_json(None, &records).to_string().contains("secret"));
    }

    #[test]
    fn extracts_both_legacy_and_unified_action_timings() {
        let records = vec![
            json!({
                "kind": "timing",
                "cmd": "click 10 20",
                "clocks": { "observe": 10.0, "infer": 20.0, "dispatch": 5.0 },
                "total_ms": 35.0
            }),
            json!({
                "kind": "action",
                "command": "type \"hi\"",
                "observe_ms": 1.0,
                "transport_ms": 2.0,
                "infer_ms": 3.0,
                "dispatch_ms": 4.0,
                "feedback_ms": 5.0
            }),
        ];
        let rows = extract_timings(&records);
        assert_eq!(rows.len(), 2);
        let table = render_table(&rows, 0);
        assert!(table.contains("click 10 20"));
        assert!(table.contains("median"));
    }

    #[test]
    fn dry_run_replay_blocks_destructive_without_os_injection() {
        let records = vec![
            json!({ "kind": "command", "line": "click 10 20" }),
            json!({ "kind": "action", "command": "type \"rm -rf /\"" }),
        ];
        let steps = dry_run_replay(&records, &SafetyConfig::default());
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].verdict, "allow");
        assert!(steps[0].outcome.contains("dry-run"));
        assert_eq!(steps[1].verdict, "block");
    }
}
