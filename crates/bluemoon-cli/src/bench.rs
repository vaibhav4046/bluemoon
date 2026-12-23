//! `bluemoon bench`: real measured timings on this machine, printed as a
//! markdown table and optionally saved as raw JSON (`benchmarks/raw/`).
//! No invented numbers: every row is measured here.

use bluemoon_core::config::SafetyConfig;
use bluemoon_core::dsl::{parse_command, LineAssembler};
use bluemoon_core::frame::{ChangeGate, DirtyGridGate, RawFrame};
use bluemoon_core::Mode;
use bluemoon_safety::gate::{Gate, GateContext};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

/// One measured row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Row {
    pub what: String,
    pub metric: String,
}

/// One Suite A profile timing result (real Rust overhead + modeled network/TTFT).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuiteASample {
    pub profile: String,
    pub scenario: String,
    pub runs: u32,
    pub rust_overhead_p50_ms: f64,
    pub rust_overhead_p95_ms: f64,
    pub modeled_total_p50_ms: f64,
}

/// Suite B busy-screen dirty-grid deduplication result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuiteBReport {
    pub ticks: u32,
    pub baseline_frames_sent: u32,
    pub dirty_grid_frames_sent: u32,
    pub reduction_pct: f64,
    pub popup_detected: bool,
}

/// Full structured benchmark bundle written to `benchmarks/raw/*.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchReport {
    pub os: String,
    pub arch: String,
    pub runs_per_scenario: u32,
    pub rows: Vec<Row>,
    pub suite_a: Vec<SuiteASample>,
    pub suite_b: SuiteBReport,
}

fn measure<F: FnMut()>(n: u32, mut f: F) -> f64 {
    let start = Instant::now();
    for _ in 0..n {
        f();
    }
    start.elapsed().as_secs_f64() * 1000.0 / f64::from(n)
}

fn percentile(mut samples: Vec<f64>, pct: usize) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((samples.len() - 1) * pct) / 100;
    samples[idx]
}

/// Run Suite A across `zero-model`, `measured-model`, and `fast-model` profiles.
/// Measures real Rust command matching, parsing, safety gating, and planning.
/// Model latency budgets are explicitly added only in `modeled_total_p50_ms`.
pub fn run_suite_a(runs: u32) -> Vec<SuiteASample> {
    let n = runs.max(5);
    let gate = Gate::new(SafetyConfig::default());
    let ctx_gate = GateContext {
        platform: "windows".into(),
        mode: Mode::Drive,
        foreground: Some("notepad".into()),
    };
    let ictx = bluemoon_core::instant::InstantCtx {
        frame: Some((1280, 720)),
        pointer: Some((640.0, 360.0)),
        platform: "windows",
    };
    let scenarios: &[(&str, &str, bool)] = &[
        ("scroll", "scroll down", true),
        ("search", "type \"rust\"", false),
        ("answer", "done \"ok\"", false),
        ("find", "click 320 240", false),
        ("click", "click 640 360", false),
        ("cdp_form", "type #3 \"hello\"", false),
    ];
    let profiles: &[(&str, f64, f64, f64)] = &[
        ("zero-model", 0.0, 0.0, 0.0),
        ("measured-model", 90.0, 1200.0, 400.0),
        ("fast-model", 90.0, 450.0, 150.0),
    ];

    let mut out = Vec::new();
    for &(scenario, line_or_phrase, is_instant) in scenarios {
        let mut samples = Vec::with_capacity(n as usize);
        let mut state = bluemoon_core::instant::InstantState::default();
        for i in 0..n {
            let start = Instant::now();
            if is_instant {
                if let Some(lines) = bluemoon_core::instant::match_instant(
                    line_or_phrase,
                    &ictx,
                    &mut state,
                    u64::from(i),
                ) {
                    for line in &lines {
                        if let Ok(cmd) = parse_command(line) {
                            let _ = gate.tier1(&cmd, &ctx_gate);
                            let mut held = bluemoon_input::plan::Held::new();
                            let mut ptr = None;
                            let _ = bluemoon_input::plan::plan(&cmd, &mut held, &mut ptr);
                        }
                    }
                }
            } else if let Ok(cmd) = parse_command(line_or_phrase) {
                let _ = gate.tier1(&cmd, &ctx_gate);
                let mut held = bluemoon_input::plan::Held::new();
                let mut ptr = None;
                let _ = bluemoon_input::plan::plan(&cmd, &mut held, &mut ptr);
            }
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        let p50 = percentile(samples.clone(), 50);
        let p95 = percentile(samples, 95);
        for &(profile, stt_ms, ttft_ms, decide_ms) in profiles {
            let extra = if is_instant {
                stt_ms
            } else {
                stt_ms + ttft_ms + decide_ms
            };
            out.push(SuiteASample {
                profile: profile.to_string(),
                scenario: scenario.to_string(),
                runs: n,
                rust_overhead_p50_ms: (p50 * 10_000.0).round() / 10_000.0,
                rust_overhead_p95_ms: (p95 * 10_000.0).round() / 10_000.0,
                modeled_total_p50_ms: ((p50 + extra) * 100.0).round() / 100.0,
            });
        }
    }
    out
}

/// Run Suite B: compare baseline `ChangeGate` vs 8x8 `DirtyGridGate` on a
/// synthetic frame with a flashing top-left banner (250 ms cadence).
pub fn run_suite_b() -> SuiteBReport {
    let w = 256u32;
    let h = 144u32;
    let ticks = 24u32;
    let mut base_gate = ChangeGate::new(0.02, 60_000);
    let mut dirty_gate = DirtyGridGate::new(8, 3, 4, 60_000);
    let mut base_sent = 0u32;
    let mut dirty_sent = 0u32;
    let make_frame = |banner: u8, popup: u8| {
        let mut bgra = vec![200u8; (w * h * 4) as usize];
        // Banner occupies top 32px (~22% of frame height -> trips global 2% gate every tick).
        for y in 0..32 {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                bgra[idx..idx + 3].copy_from_slice(&[banner, banner, banner]);
            }
        }
        // Bottom-right popup region.
        for y in 120..h {
            for x in 200..w {
                let idx = ((y * w + x) * 4) as usize;
                bgra[idx..idx + 3].copy_from_slice(&[popup, popup, popup]);
            }
        }
        RawFrame::new(w, h, bgra)
    };
    for t in 0..ticks {
        let banner = if t % 2 == 0 { 20 } else { 235 };
        let frame = make_frame(banner, 200);
        let thumb = frame.thumbnail_luma(64, 36);
        let now_ms = u64::from(t) * 250;
        if base_gate.should_send(&thumb, now_ms) {
            base_sent += 1;
        }
        if dirty_gate.should_send(&frame, Some(1), now_ms) {
            dirty_sent += 1;
        }
    }
    let popup_detected =
        dirty_gate.should_send(&make_frame(235, 10), Some(1), u64::from(ticks) * 250);
    let reduction_pct = if base_sent > 0 {
        ((f64::from(base_sent.saturating_sub(dirty_sent)) / f64::from(base_sent)) * 1000.0).round()
            / 10.0
    } else {
        0.0
    };
    SuiteBReport {
        ticks,
        baseline_frames_sent: base_sent,
        dirty_grid_frames_sent: dirty_sent,
        reduction_pct,
        popup_detected,
    }
}

/// Run every benchmark. Each row is real work done now.
pub fn run(n: u32) -> Vec<Row> {
    let mut rows = Vec::new();

    // DSL: assemble + parse a typical stream.
    let script =
        "click 400 300\ntype \"hello world\"\npress ctrl+s\nscroll 10 20 0 -3\ndone \"ok\"\n";
    let mut assembler = LineAssembler::new();
    let mut lines = 0usize;
    let ms = measure(n, || {
        for line in assembler.push(script) {
            if parse_command(&line).is_ok() {
                lines += 1;
            }
        }
    });
    rows.push(Row {
        what: "DSL assemble + parse (5 lines)".into(),
        metric: format!("{ms:.3} ms"),
    });

    // Safety Tier 1.
    let gate = Gate::new(SafetyConfig::default());
    let ctx = GateContext {
        platform: "windows".into(),
        mode: Mode::Drive,
        foreground: Some("notepad".into()),
    };
    let commands = [
        bluemoon_core::dsl::Command::Click {
            x: 10.0,
            y: 10.0,
            button: "left".into(),
            count: 1,
        },
        bluemoon_core::dsl::Command::Type {
            text: "hello".into(),
        },
        bluemoon_core::dsl::Command::Press {
            keys: vec!["ctrl".into(), "s".into()],
        },
    ];
    let ms = measure(n, || {
        for c in &commands {
            let _ = gate.tier1(c, &ctx);
        }
    });
    rows.push(Row {
        what: "Safety Tier-1 (3 commands)".into(),
        metric: format!("{ms:.3} ms"),
    });

    // Risk heuristic.
    use bluemoon_safety::scorer::{HeuristicScorer, RiskScorer};
    let ms = measure(n, || {
        let _ = HeuristicScorer.score(&commands[1], &ctx);
    });
    rows.push(Row {
        what: "Risk heuristic (1 command)".into(),
        metric: format!("{ms:.3} ms"),
    });

    // JPEG encode of a 1280x720-ish frame.
    let w = 1280u32;
    let h = 720u32;
    let pixels = vec![128u8; (w * h * 4) as usize];
    let ms = measure(n, || {
        let _ = bluemoon_core::frame::encode_jpeg_bgra(w, h, &pixels, 75).unwrap();
    });
    rows.push(Row {
        what: "JPEG encode 1280x720".into(),
        metric: format!("{ms:.2} ms"),
    });

    // Change gate: thumbnail + ratio on a solid frame.
    let frame = RawFrame::new(w, h, pixels.clone());
    let ms = measure(n, || {
        let t = frame.thumbnail_luma(64, 36);
        let _ = bluemoon_core::frame::change_ratio(&t, &t, 4);
    });
    rows.push(Row {
        what: "Change gate (thumb + diff)".into(),
        metric: format!("{ms:.3} ms"),
    });

    // Input planning.
    let mut held = bluemoon_input::plan::Held::new();
    let mut pointer = None;
    let click = bluemoon_core::dsl::Command::Click {
        x: 100.0,
        y: 200.0,
        button: "left".into(),
        count: 1,
    };
    let ms = measure(n, || {
        let _ = bluemoon_input::plan::plan(&click, &mut held, &mut pointer);
    });
    rows.push(Row {
        what: "Input plan (click)".into(),
        metric: format!("{ms:.4} ms"),
    });

    // Suite B summary row.
    let sb = run_suite_b();
    rows.push(Row {
        what: "Suite B dirty-grid reduction".into(),
        metric: format!(
            "{:.1}% ({} -> {} frames, popup={})",
            sb.reduction_pct, sb.baseline_frames_sent, sb.dirty_grid_frames_sent, sb.popup_detected
        ),
    });

    // Real capture, if this machine allows it.
    #[cfg(windows)]
    {
        let opts = bluemoon_capture::CaptureOptions {
            fps: 60.0,
            change_threshold: 0.0,
            heartbeat_ms: 0,
            dirty_grid_size: 0,
            ..Default::default()
        };
        if let Ok(session) = bluemoon_capture::CaptureSession::start(opts) {
            let mut got = 0u32;
            let start = Instant::now();
            while got < n.min(20) && start.elapsed().as_secs_f64() < 5.0 {
                if session
                    .next_frame(std::time::Duration::from_secs(2))
                    .is_some()
                {
                    got += 1;
                } else {
                    break;
                }
            }
            let elapsed = start.elapsed().as_secs_f64();
            if got > 0 {
                rows.push(Row {
                    what: "Live capture (full screen)".into(),
                    metric: format!(
                        "{:.1} fps, {:.1} ms/frame",
                        f64::from(got) / elapsed,
                        elapsed * 1000.0 / f64::from(got)
                    ),
                });
            }
        }
    }

    // Real UIA walk of the foreground window.
    #[cfg(windows)]
    {
        if let Some(fg) = bluemoon_core::winlist::foreground() {
            if let Ok(engine) = bluemoon_uia::engine::UiaEngine::spawn() {
                let start = Instant::now();
                if let Ok(table) = engine.tree(fg.hwnd, 150) {
                    rows.push(Row {
                        what: "UIA tree (foreground window)".into(),
                        metric: format!(
                            "{:.1} ms, {} elements",
                            start.elapsed().as_secs_f64() * 1000.0,
                            table.len()
                        ),
                    });
                }
            }
        }
    }

    rows
}

pub fn run_all(n: u32) -> BenchReport {
    BenchReport {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        runs_per_scenario: n.max(5),
        rows: run(n.max(1)),
        suite_a: run_suite_a(n.max(5)),
        suite_b: run_suite_b(),
    }
}

pub fn write_raw_json(report: &BenchReport, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_string_pretty(report).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| e.to_string())
}

/// Render rows as a markdown table.
pub fn render(rows: &[Row]) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "| What | Measured |");
    let _ = writeln!(s, "|---|---|");
    for r in rows {
        let _ = writeln!(s, "| {} | {} |", r.what, r.metric);
    }
    s
}

/// Render full `docs/BENCHMARKS.md` strictly from measured [`BenchReport`].
pub fn render_markdown(report: &BenchReport, source_json: &str) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Blue Moon Benchmarks\n");
    let _ = writeln!(
        s,
        "Measured on `{} / {}` (n = {} runs per Suite A scenario). Raw JSON: `{source_json}`.\n",
        report.os, report.arch, report.runs_per_scenario
    );
    let _ = writeln!(
        s,
        "> **Scope note:** Model latency columns in Suite A add the documented profile budget to Blue Moon's real measured Rust overhead. Live cloud model, human-voice (Suite D), and head-to-head Skydive/Freefall/NOCA runs are **not** claimed until measured raw JSON is committed.\n"
    );
    let _ = writeln!(s, "## Core Micro-Benchmarks\n");
    s.push_str(&render(&report.rows));
    let _ = writeln!(s, "\n## Suite A — 6-Clock Offline Overhead\n");
    let _ = writeln!(
        s,
        "| Profile | Scenario | Rust p50 (ms) | Rust p95 (ms) | Modeled total p50 (ms) |"
    );
    let _ = writeln!(s, "|---|---|---:|---:|---:|");
    for a in &report.suite_a {
        let _ = writeln!(
            s,
            "| {} | {} | {:.4} | {:.4} | {:.2} |",
            a.profile,
            a.scenario,
            a.rust_overhead_p50_ms,
            a.rust_overhead_p95_ms,
            a.modeled_total_p50_ms
        );
    }
    let _ = writeln!(s, "\n## Suite B — Busy-Screen 8x8 Dirty-Grid\n");
    let _ = writeln!(
        s,
        "- Ticks: {}\n- Baseline `ChangeGate` frames sent: {}\n- `DirtyGridGate` (8x8, stable=3) frames sent: {}\n- Frame reduction: **{:.1}%**\n- New popup cell detected immediately: **{}**",
        report.suite_b.ticks,
        report.suite_b.baseline_frames_sent,
        report.suite_b.dirty_grid_frames_sent,
        report.suite_b.reduction_pct,
        report.suite_b.popup_detected
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_produces_real_rows_and_suite_b_hits_30_pct() {
        let report = run_all(5);
        assert!(report.rows.len() >= 6);
        assert_eq!(report.suite_a.len(), 18);
        assert!(
            report.suite_b.reduction_pct >= 30.0,
            "expected >=30% reduction, got {:?}",
            report.suite_b
        );
        assert!(report.suite_b.popup_detected);
        let md = render_markdown(&report, "benchmarks/raw/test.json");
        assert!(md.contains("Suite A"));
        assert!(md.contains("Suite B"));
    }
}
