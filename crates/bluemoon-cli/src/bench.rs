//! `bluemoon bench`: real measured timings on this machine, printed as a
//! markdown table. No invented numbers: every row is measured here.

use bluemoon_core::config::SafetyConfig;
use bluemoon_core::dsl::{parse_command, LineAssembler};
use bluemoon_core::Mode;
use bluemoon_safety::gate::{Gate, GateContext};
use std::fmt::Write as _;
use std::time::Instant;

/// One measured row.
pub struct Row {
    pub what: &'static str,
    pub metric: String,
}

fn measure<F: FnMut()>(n: u32, mut f: F) -> f64 {
    let start = Instant::now();
    for _ in 0..n {
        f();
    }
    start.elapsed().as_secs_f64() * 1000.0 / f64::from(n)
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
        what: "DSL assemble + parse (5 lines)",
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
        what: "Safety Tier-1 (3 commands)",
        metric: format!("{ms:.3} ms"),
    });

    // Risk heuristic.
    use bluemoon_safety::scorer::{HeuristicScorer, RiskScorer};
    let ms = measure(n, || {
        let _ = HeuristicScorer.score(&commands[1], &ctx);
    });
    rows.push(Row {
        what: "Risk heuristic (1 command)",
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
        what: "JPEG encode 1280x720",
        metric: format!("{ms:.2} ms"),
    });

    // Change gate: thumbnail + ratio on a solid frame.
    let frame = bluemoon_core::frame::RawFrame::new(w, h, pixels.clone());
    let ms = measure(n, || {
        let t = frame.thumbnail_luma(64, 36);
        let _ = bluemoon_core::frame::change_ratio(&t, &t, 4);
    });
    rows.push(Row {
        what: "Change gate (thumb + diff)",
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
        what: "Input plan (click)",
        metric: format!("{ms:.4} ms"),
    });

    // Local command pipeline: instant match -> parse -> Tier-1 gate -> input
    // plan. This is the part Blue Moon owns; model time and OS dispatch are not
    // in it. Reported as p50/p95 because single-run averages hide tail cost.
    {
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
        let mut state = bluemoon_core::instant::InstantState::default();
        let mut samples: Vec<f64> = Vec::with_capacity(n.max(20) as usize);
        for i in 0..n.max(20) {
            let start = Instant::now();
            if let Some(lines) = bluemoon_core::instant::match_instant(
                "scroll down",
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
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let p50 = samples[samples.len() / 2];
        let p95 = samples[(samples.len() * 95) / 100];
        rows.push(Row {
            what: "Local command pipeline (p50 / p95)",
            metric: format!("{p50:.4} / {p95:.4} ms"),
        });
    }

    // Real capture, if this machine allows it. Force every frame through the
    // change gate (threshold 0, no heartbeat wait) so this measures capture
    // speed, not how often the screen happens to change.
    #[cfg(windows)]
    {
        let opts = bluemoon_capture::CaptureOptions {
            fps: 60.0,
            change_threshold: 0.0,
            heartbeat_ms: 0,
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
                    what: "Live capture (full screen)",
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
                        what: "UIA tree (foreground window)",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_produces_real_rows() {
        let rows = run(3);
        assert!(rows.len() >= 5);
        let table = render(&rows);
        assert!(table.contains("| What | Measured |"));
        assert!(table.contains("Safety Tier-1"));
        for r in &rows {
            assert!(!r.metric.is_empty());
        }
    }
}
