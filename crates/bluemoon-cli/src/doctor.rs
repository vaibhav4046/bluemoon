//! `bluemoon doctor`: check the machine, say what is missing and how to fix it.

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
pub fn run_checks(cfg: &bluemoon_core::config::BlueMoonConfig) -> Vec<Check> {
    let mut out = Vec::new();

    out.push(Check {
        name: "OS",
        ok: cfg!(windows),
        detail: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        fix: if cfg!(windows) {
            None
        } else {
            Some("Blue Moon's desktop backends are Windows-only.".into())
        },
    });

    // Displays & adaptive hardware profile.
    let hw = bluemoon_core::hardware::HardwareProfile::detect();
    out.push(Check {
        name: "Hardware",
        ok: true,
        detail: hw.summary(),
        fix: None,
    });
    let displays = bluemoon_capture::display::displays();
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
        let region = bluemoon_capture::display::pick_display(0)
            .map(|d| d.rect)
            .unwrap_or_default();
        match bluemoon_capture::wgc::WgcCapture::for_monitor(region) {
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
                    "Blue Moon falls back to GDI, which still works; WGC needs Windows 10 1903+."
                        .into(),
                ),
            }),
        }
    }

    // UI Automation, for real: spawn the COM thread.
    #[cfg(windows)]
    {
        match bluemoon_uia::engine::UiaEngine::spawn() {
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
        let state = std::sync::Arc::new(bluemoon_input::monitor::HookState::new(12));
        match bluemoon_input::hooks::HookThread::install(state) {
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
    match bluemoon_voice::devices() {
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

    // Native Windows Speech (offline SAPI TTS voices + SAPI STT recognizer).
    let voices = bluemoon_voice::list_voices();
    let reco = bluemoon_voice::recognizer_available();
    out.push(Check {
        name: "Windows Speech",
        ok: !voices.is_empty() || reco.is_ok(),
        detail: format!(
            "{} SAPI voice(s); offline recognizer: {}",
            voices.len(),
            reco.as_deref().unwrap_or("not installed")
        ),
        fix: if voices.is_empty() && reco.is_err() {
            Some(
                "Install a Windows Speech language pack in Settings > Time & language > Speech."
                    .into(),
            )
        } else {
            None
        },
    });

    // Models: check Planner, Decider, Grounder, STT, Live, and Dexter Pointer.
    for (name, spec) in [
        ("Planner", cfg.model.planner.as_str()),
        ("Decider", cfg.model.decider.as_str()),
        ("Grounder", cfg.model.grounder.as_str()),
    ] {
        if spec.is_empty() {
            out.push(Check {
                name,
                ok: true,
                detail: "not configured".into(),
                fix: None,
            });
            continue;
        }
        if name == "Decider" {
            match bluemoon_llm::resolve_decider(spec, cfg) {
                Ok(d) => out.push(Check {
                    name,
                    ok: true,
                    detail: format!("{} ({})", d.name(), spec),
                    fix: None,
                }),
                Err(e) => out.push(Check {
                    name,
                    ok: false,
                    detail: format!("{spec}: {e}"),
                    fix: Some(
                        "Set decider = \"local\" or provide the decider's API key via vault/env."
                            .into(),
                    ),
                }),
            }
            continue;
        }
        // A local server needs no key, so only a request shows that it works.
        if let Some(model) = spec.strip_prefix("ollama:") {
            let models = crate::start::ollama_models(&cfg.provider("ollama").base_url);
            if !models.iter().any(|m| m == model || m.starts_with(model)) {
                out.push(Check {
                    name,
                    ok: false,
                    detail: format!("{spec}: this model is not ready in Ollama"),
                    fix: Some(format!(
                        "Run `ollama pull {model}`, or set `planner` in %APPDATA%\\bluemoon\\bluemoon.toml."
                    )),
                });
                continue;
            }
        }
        match bluemoon_llm::resolve(spec, cfg) {
            Ok(p) => out.push(Check {
                name,
                ok: true,
                detail: format!("{} ({})", p.name(), spec),
                fix: None,
            }),
            Err(e) => out.push(Check {
                name,
                ok: false,
                detail: format!("{spec}: {e}"),
                fix: Some("Store the key with `bluemoon vault set <provider>` or point planner at Ollama.".into()),
            }),
        }
    }

    // STT role check (supports `native`, `whisper-local`, cloud adapters, or empty -> native fallback).
    if cfg.model.stt.is_empty() {
        out.push(Check {
            name: "STT",
            ok: true,
            detail: "default (native Windows SAPI on `bluemoon voice`)".into(),
            fix: None,
        });
    } else if cfg.model.stt == "whisper-local" || cfg.model.stt.starts_with("whisper-local:") {
        let base = std::env::var("BLUEMOON_WHISPER_URL")
            .unwrap_or_else(|_| cfg.provider("whisper-local").base_url);
        let probe_msg = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map(|rt| rt.block_on(bluemoon_voice::probe_local(&base)))
            .unwrap_or_else(|_| "probe unavailable".into());
        out.push(Check {
            name: "STT",
            ok: probe_msg.starts_with("answers"),
            detail: format!("whisper-local ({probe_msg})"),
            fix: if probe_msg.starts_with("answers") {
                None
            } else {
                Some("Start a local whisper.cpp / faster-whisper server on 127.0.0.1:8178 or use `stt = \"native\"`.".into())
            },
        });
    } else if cfg.model.stt.eq_ignore_ascii_case("local")
        || cfg.model.stt.eq_ignore_ascii_case("sherpa")
        || cfg.model.stt.eq_ignore_ascii_case("onnx")
        || bluemoon_voice::local_onnx::LOADABLE
            .iter()
            .any(|s| cfg.model.stt.eq_ignore_ascii_case(s))
    {
        let dir = bluemoon_voice::LocalOnnxStt::installed_dir();
        out.push(Check {
            name: "STT",
            ok: dir.is_some(),
            detail: match &dir {
                Some(d) => format!("local ONNX (sherpa-onnx, {})", d.display()),
                None => "local ONNX: no model installed".into(),
            },
            fix: if dir.is_some() {
                None
            } else {
                Some(
                    "Run `bluemoon speech-model install sherpa:whisper-base.en` or set stt = \"native\"."
                        .into(),
                )
            },
        });
    } else {
        match bluemoon_voice::resolve_stt(&cfg.model.stt, cfg) {
            Ok(s) => out.push(Check {
                name: "STT",
                ok: true,
                detail: format!("{} ({})", s.name(), cfg.model.stt),
                fix: None,
            }),
            Err(e) => out.push(Check {
                name: "STT",
                ok: false,
                detail: format!("{}: {e}", cfg.model.stt),
                fix: Some(
                    "Install a local model with `bluemoon speech-model install sherpa:whisper-base.en`, set stt = \"native\", or configure the STT key via `bluemoon vault set`."
                        .into(),
                ),
            }),
        }
    }

    // Live role check.
    if cfg.model.live.is_empty() {
        out.push(Check {
            name: "Live",
            ok: true,
            detail: "not configured".into(),
            fix: None,
        });
    } else {
        let m_live: Result<bluemoon_core::config::ModelRef, _> = cfg.model.live.parse();
        match m_live {
            Ok(m) if matches!(m.provider.as_str(), "mock" | "fake") => out.push(Check {
                name: "Live",
                ok: true,
                detail: format!("mock ({})", cfg.model.live),
                fix: None,
            }),
            Ok(m) => match bluemoon_llm::key_for(cfg, &m.provider) {
                Ok(_) => out.push(Check {
                    name: "Live",
                    ok: true,
                    detail: format!("ready ({})", cfg.model.live),
                    fix: None,
                }),
                Err(e) => out.push(Check {
                    name: "Live",
                    ok: false,
                    detail: format!("{}: {e}", cfg.model.live),
                    fix: Some("Set the Live backend key (GEMINI_API_KEY, OPENAI_API_KEY, or DASHSCOPE_API_KEY).".into()),
                }),
            },
            Err(e) => out.push(Check {
                name: "Live",
                ok: false,
                detail: format!("{}: {e}", cfg.model.live),
                fix: Some("Expected provider:model for model.live.".into()),
            }),
        }
    }

    // Dexter pointer lane check.
    match bluemoon_llm::dexter::configured_url(
        &cfg.model.pointer,
        &cfg.model.dexter_url,
        cfg.model.dexter_allow_cleartext,
    ) {
        Ok(None) => out.push(Check {
            name: "Pointer",
            ok: true,
            detail: "not configured".into(),
            fix: None,
        }),
        Ok(Some(url)) => out.push(Check {
            name: "Pointer",
            ok: true,
            detail: format!("dexter configured ({url})"),
            fix: None,
        }),
        Err(e) => out.push(Check {
            name: "Pointer",
            ok: false,
            detail: e.to_string(),
            fix: Some("Check model.pointer / model.dexter_url URL format (/ws over ws://127.0.0.1 or wss://).".into()),
        }),
    }

    out
}

/// Build a sanitized diagnostic JSON bundle (no keys, passwords, or dictated text).
pub fn diagnostic_report(
    cfg: &bluemoon_core::config::BlueMoonConfig,
    checks: &[Check],
) -> serde_json::Value {
    let problems: Vec<String> = checks
        .iter()
        .filter(|c| !c.ok)
        .map(|c| format!("{}: {}", c.name, bluemoon_core::trace::redact(&c.detail)))
        .collect();
    let rows: Vec<serde_json::Value> = checks
        .iter()
        .map(|c| {
            serde_json::json!({
                "name": c.name,
                "ok": c.ok,
                "detail": bluemoon_core::trace::redact(&c.detail),
                "fix": c.fix,
            })
        })
        .collect();
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "planner": cfg.model.planner,
        "decider": cfg.model.decider,
        "stt": cfg.model.stt,
        "voice_language": cfg.voice.language,
        "ready": problems.is_empty(),
        "problems": problems,
        "checks": rows,
    })
}

/// Write `%APPDATA%\bluemoon\readiness.json` atomically for installer agents.
pub fn write_readiness(
    cfg: &bluemoon_core::config::BlueMoonConfig,
    checks: &[Check],
) -> Result<std::path::PathBuf, String> {
    let dir = dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("bluemoon");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("readiness.json");
    let tmp = dir.join(format!("readiness.tmp.{}", std::process::id()));
    let body =
        serde_json::to_string_pretty(&diagnostic_report(cfg, checks)).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(path)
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
