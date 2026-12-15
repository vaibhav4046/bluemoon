//! `windfall doctor`: check the machine, say what is missing and how to fix it.

use std::fmt::Write as _;

/// One check result.
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
    /// What to do about it, in plain words.
    pub fix: Option<String>,
}

/// Run every environment check.
pub fn run_checks(cfg: &windfall_core::config::WindfallConfig) -> Vec<Check> {
    let mut out = Vec::new();

    out.push(Check {
        name: "OS",
        ok: cfg!(windows),
        detail: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        fix: if cfg!(windows) {
            None
        } else {
            Some("Windfall's desktop backends are Windows-only.".into())
        },
    });

    // Displays.
    let displays = windfall_capture::display::displays();
    out.push(Check {
        name: "Displays",
        ok: !displays.is_empty(),
        detail: displays
            .iter()
            .map(|d| format!("{} {}x{}", d.name, d.rect.width, d.rect.height))
            .collect::<Vec<_>>()
            .join(", "),
        fix: None,
    });

    // Screen capture, for real: one WGC frame.
    #[cfg(windows)]
    {
        let region = windfall_capture::display::pick_display(0)
            .map(|d| d.rect)
            .unwrap_or_default();
        match windfall_capture::wgc::WgcCapture::for_monitor(region) {
            Ok(mut cap) => match cap.grab() {
                Ok(f) => out.push(Check {
                    name: "Screen capture",
                    ok: true,
                    detail: format!("WGC, first frame {}x{}", f.width, f.height),
                    fix: None,
                }),
                Err(e) => out.push(Check {
                    name: "Screen capture",
                    ok: false,
                    detail: format!("WGC started but no frame: {e}"),
                    fix: Some(
                        "Update your GPU driver, or check that the screen is not locked.".into(),
                    ),
                }),
            },
            Err(e) => out.push(Check {
                name: "Screen capture",
                ok: false,
                detail: format!("WGC unavailable: {e}"),
                fix: Some(
                    "Windfall falls back to GDI, which still works; WGC needs Windows 10 1903+."
                        .into(),
                ),
            }),
        }
    }

    // UI Automation, for real: spawn the COM thread.
    #[cfg(windows)]
    {
        match windfall_uia::engine::UiaEngine::spawn() {
            Ok(_) => out.push(Check {
                name: "UI Automation",
                ok: true,
                detail: "COM engine started".into(),
                fix: None,
            }),
            Err(e) => out.push(Check {
                name: "UI Automation",
                ok: false,
                detail: e.to_string(),
                fix: Some(
                    "This is a Windows core feature; a reboot usually fixes COM registration."
                        .into(),
                ),
            }),
        }
    }

    // Input hooks, for real: install and unhook.
    #[cfg(windows)]
    {
        let state = std::sync::Arc::new(windfall_input::monitor::HookState::new(12));
        match windfall_input::hooks::HookThread::install(state) {
            Ok(hooks) => {
                drop(hooks);
                out.push(Check {
                    name: "Input hooks",
                    ok: true,
                    detail: "keyboard + mouse hooks installed".into(),
                    fix: None,
                });
            }
            Err(e) => out.push(Check {
                name: "Input hooks",
                ok: false,
                detail: e,
                fix: Some(
                    "Esc-twice stop and takeover need these; try restarting the session.".into(),
                ),
            }),
        }
    }

    // Microphone (device list only; nothing is recorded).
    match windfall_voice::devices() {
        Ok(devs) if !devs.is_empty() => out.push(Check {
            name: "Microphone",
            ok: true,
            detail: format!("{} input device(s)", devs.len()),
            fix: None,
        }),
        _ => out.push(Check {
            name: "Microphone",
            ok: false,
            detail: "no input device".into(),
            fix: Some("Voice input needs a microphone; connect one or use --text.".into()),
        }),
    }

    // Models: which role resolves to what, and is its key present.
    let roles: [(&'static str, &str); 4] = [
        ("Planner", cfg.model.planner.as_str()),
        ("Decider", cfg.model.decider.as_str()),
        ("STT", cfg.model.stt.as_str()),
        ("Live", cfg.model.live.as_str()),
    ];
    for (name, spec) in roles {
        if spec.is_empty() {
            out.push(Check {
                name,
                ok: true,
                detail: "not configured".into(),
                fix: None,
            });
            continue;
        }
        match windfall_llm::resolve(spec, cfg) {
            Ok(p) => out.push(Check { name, ok: true, detail: format!("{} ({})", p.name(), spec), fix: None }),
            Err(e) => out.push(Check {
                name,
                ok: false,
                detail: format!("{spec}: {e}"),
                fix: Some("Set the provider's key in your environment, or point planner at a local server (ollama:...).".into()),
            }),
        }
    }

    out
}

/// Render the checks as text, ending with numbered fixes.
pub fn render(checks: &[Check]) -> String {
    let mut s = String::new();
    let mut fixes = Vec::new();
    for c in checks {
        let mark = if c.ok { "ok  " } else { "FAIL" };
        let _ = writeln!(s, "[{mark}] {:<16} {}", c.name, c.detail);
        if let Some(fix) = &c.fix {
            fixes.push(format!("{}. {}: {fix}", fixes.len() + 1, c.name));
        }
    }
    if fixes.is_empty() {
        s.push_str("\nEverything checks out.\n");
    } else {
        s.push_str("\nTo fix:\n");
        for f in fixes {
            let _ = writeln!(s, "  {f}");
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_lists_fixes() {
        let checks = vec![
            Check {
                name: "A",
                ok: true,
                detail: "fine".into(),
                fix: None,
            },
            Check {
                name: "B",
                ok: false,
                detail: "broken".into(),
                fix: Some("do x".into()),
            },
        ];
        let text = render(&checks);
        assert!(text.contains("[ok  ] A"));
        assert!(text.contains("[FAIL] B"));
        assert!(text.contains("1. B: do x"));
    }

    #[test]
    fn render_says_when_all_ok() {
        let checks = vec![Check {
            name: "A",
            ok: true,
            detail: "fine".into(),
            fix: None,
        }];
        assert!(render(&checks).contains("Everything checks out"));
    }
}
