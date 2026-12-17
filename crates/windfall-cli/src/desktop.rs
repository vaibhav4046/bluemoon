//! `LocalDesktop`: what the MCP tools actually do on this machine.
//!
//! One shared object owns the mode, the executor (so held keys survive across
//! tool calls), the UIA engine and the background task list. Every acting
//! tool goes through the same safety gate as the brain.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use windfall_core::config::WindfallConfig;
use windfall_core::dsl::parse_command;
use windfall_core::Mode;
use windfall_mcp::{DecisionAnswer, DecisionQuestion, DesktopControl, Observation, TaskState};
use windfall_safety::gate::{Gate, GateContext, Verdict};
use windfall_safety::scorer::{HeuristicScorer, RiskScorer};

use crate::executor::Executor;

/// The in-process desktop behind the MCP server.
pub struct LocalDesktop {
    cfg: WindfallConfig,
    mode: Mutex<Mode>,
    executor: Mutex<Executor>,
    uia: Mutex<Option<Arc<windfall_uia::UiaEngine>>>,
    tasks: Arc<Mutex<HashMap<u64, TaskState>>>,
    stops: Mutex<HashMap<u64, Arc<std::sync::atomic::AtomicBool>>>,
    next_id: AtomicU64,
}

impl LocalDesktop {
    pub fn new(cfg: WindfallConfig) -> Self {
        let mode = Mode::DryRun;
        Self {
            cfg,
            mode: Mutex::new(mode),
            executor: Mutex::new(Executor::new(mode)),
            uia: Mutex::new(None),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            stops: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        }
    }

    fn uia(&self) -> Option<Arc<windfall_uia::UiaEngine>> {
        let mut slot = self.uia.lock();
        if slot.is_none() {
            if let Ok(engine) = windfall_uia::UiaEngine::spawn() {
                *slot = Some(Arc::new(engine));
            }
        }
        slot.clone()
    }

    fn gate(&self) -> Gate {
        Gate::new(self.cfg.safety.clone())
    }

    /// Current execution mode shared with the MCP/dashboard server.
    pub fn current_mode(&self) -> Mode {
        *self.mode.lock()
    }
}

impl DesktopControl for LocalDesktop {
    fn observe(&self) -> Result<Observation, String> {
        // One frame from the real screen, then stop.
        let mut jpeg_b64 = None;
        let mut width = None;
        let mut height = None;
        #[cfg(windows)]
        {
            let session = windfall_capture::CaptureSession::start(
                windfall_capture::CaptureOptions::default(),
            )
            .map_err(|e| e.to_string())?;
            if let Some(f) = session.next_frame(std::time::Duration::from_secs(5)) {
                use base64::Engine as _;
                jpeg_b64 = Some(base64::engine::general_purpose::STANDARD.encode(&f.jpeg));
                width = Some(f.raw.width);
                height = Some(f.raw.height);
            }
        }
        let mut elements = Vec::new();
        if let (Some(fg), Some(uia)) = (windfall_core::winlist::foreground(), self.uia()) {
            if let Ok(table) = uia.tree(fg.hwnd, 150) {
                elements = table.iter().map(windfall_uia::tree::describe).collect();
            }
        }
        Ok(Observation {
            jpeg_b64,
            width,
            height,
            label: "Idle".into(),
            mode: self.mode.lock().as_str().to_string(),
            elements,
        })
    }

    fn run_task(
        &self,
        text: &str,
        mode: Option<String>,
        provider: Option<String>,
    ) -> Result<u64, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mode: Mode = match mode.as_deref() {
            Some(m) => m.parse::<Mode>()?,
            None => *self.mode.lock(),
        };
        let spec = provider.unwrap_or_else(|| self.cfg.model.planner.clone());
        let provider =
            windfall_llm::resolve_with_fallbacks(&spec, &self.cfg).map_err(|e| e.to_string())?;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.stops.lock().insert(id, stop.clone());
        self.tasks.lock().insert(
            id,
            TaskState {
                id,
                status: "running".into(),
                summary: String::new(),
            },
        );

        let cfg = self.cfg.clone();
        let tasks = self.tasks.clone();
        let text = text.to_string();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("task runtime");
            let mut executor = Executor::new(mode);
            #[cfg(windows)]
            {
                if mode == Mode::Background {
                    executor = executor.with_uia();
                }
                if let Some(fg) = windfall_core::winlist::foreground() {
                    executor.hwnd = Some(fg.hwnd);
                }
            }
            // Capture lives inside the task thread.
            #[cfg(windows)]
            let frames: Box<dyn crate::brain::FrameSource> = {
                match windfall_capture::CaptureSession::start(
                    windfall_capture::CaptureOptions::default(),
                ) {
                    Ok(session) => {
                        let uia = windfall_uia::UiaEngine::spawn().ok();
                        let hwnd = windfall_core::winlist::foreground().map(|w| w.hwnd);
                        Box::new(crate::brain::LiveFrames::new(session, uia, hwnd))
                    }
                    Err(_) => Box::new(crate::brain::NoFrames),
                }
            };
            #[cfg(not(windows))]
            let frames: Box<dyn crate::brain::FrameSource> = Box::new(crate::brain::NoFrames);

            let mut brain = crate::brain::Brain::new(
                Arc::from(provider),
                Gate::new(cfg.safety.clone()),
                Some(Arc::new(HeuristicScorer)),
                executor,
                frames,
                None,
                crate::brain::BrainConfig::default(),
                Box::new(crate::brain::DenyAll),
            )
            .with_stop(stop);
            let result = rt.block_on(brain.run(&text));
            let mut tasks = tasks.lock();
            if let Some(t) = tasks.get_mut(&id) {
                t.status = format!("{:?}", result.status).to_ascii_lowercase();
                t.summary = if !result.summary.is_empty() {
                    result.summary
                } else {
                    result.error.unwrap_or_default()
                };
            }
        });
        Ok(id)
    }

    fn task_status(&self, id: u64) -> Result<TaskState, String> {
        self.tasks
            .lock()
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("no task {id}"))
    }

    fn tasks(&self) -> Result<Vec<TaskState>, String> {
        Ok(self.tasks.lock().values().cloned().collect())
    }

    fn act(&self, lines: &[String]) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let mode = *self.mode.lock();
        let ctx = GateContext {
            platform: "windows".into(),
            mode,
            foreground: None,
        };
        let gate = self.gate();
        let scorer: Arc<dyn RiskScorer> = Arc::new(HeuristicScorer);
        for line in lines {
            let cmd = parse_command(line).map_err(|e| format!("{line:?}: {e}"))?;
            // Synchronous by design: Tier-1 rules plus the offline heuristic
            // risk judge. The MCP bridge never blocks on a network model.
            let verdict = gate
                .combine(gate.tier1(&cmd, &ctx), scorer.score(&cmd, &ctx))
                .verdict;
            match verdict {
                Verdict::Allow => {
                    let outcome = self.executor.lock().execute(&cmd);
                    out.push(format!("{line} -> {}", outcome.summary()));
                }
                Verdict::Confirm { reason } => {
                    out.push(format!(
                        "{line} -> needs the user's confirmation ({reason}); denied (no UI here)"
                    ));
                }
                Verdict::Block { reason } => {
                    out.push(format!("{line} -> blocked ({reason})"));
                }
            }
        }
        Ok(out)
    }

    fn stop(&self) -> Result<(), String> {
        for flag in self.stops.lock().values() {
            flag.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    fn set_mode(&self, mode: &str) -> Result<String, String> {
        let m: Mode = mode.parse::<Mode>()?;
        *self.mode.lock() = m;
        self.executor.lock().mode = m;
        Ok(format!("mode is now {}", m.as_str()))
    }

    fn current_mode_str(&self) -> String {
        self.mode.lock().as_str().to_string()
    }

    fn decide(&self, questions: &[DecisionQuestion]) -> Result<Vec<DecisionAnswer>, String> {
        Ok(questions
            .iter()
            .map(|q| {
                let kind = q.kind.as_deref().unwrap_or("predicate");
                match kind {
                    "choice" if q.options.len() >= 2 => {
                        // Token overlap: the option most words of the question share.
                        let words: std::collections::HashSet<String> = q
                            .instructions
                            .to_ascii_lowercase()
                            .split(|c: char| !c.is_alphanumeric())
                            .filter(|w| w.len() > 2)
                            .map(str::to_string)
                            .collect();
                        let best = q
                            .options
                            .iter()
                            .max_by_key(|opt| {
                                opt.to_ascii_lowercase()
                                    .split(|c: char| !c.is_alphanumeric())
                                    .filter(|w| words.contains(*w))
                                    .count()
                            })
                            .cloned();
                        DecisionAnswer {
                            name: q.name.clone(),
                            probability: None,
                            choice: best,
                            score: None,
                        }
                    }
                    "score" => {
                        let (risk, _) = HeuristicScorer::risk_of(&q.instructions);
                        let levels = f64::from(q.levels.unwrap_or(5).clamp(2, 10));
                        DecisionAnswer {
                            name: q.name.clone(),
                            probability: None,
                            choice: None,
                            score: Some((risk * (levels - 1.0)).round()),
                        }
                    }
                    _ => DecisionAnswer {
                        name: q.name.clone(),
                        probability: Some(0.5),
                        choice: None,
                        score: None,
                    },
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_mode_roundtrips() {
        let d = LocalDesktop::new(WindfallConfig::default());
        assert_eq!(d.set_mode("guide").unwrap(), "mode is now guide");
        assert!(d.set_mode("nope").is_err());
    }

    #[test]
    fn act_is_dry_run_by_default() {
        let d = LocalDesktop::new(WindfallConfig::default());
        let out = d.act(&["click 5 6".to_string()]).unwrap();
        assert!(out[0].contains("dry-run"));
    }

    #[test]
    fn act_blocks_destructive_typing() {
        let d = LocalDesktop::new(WindfallConfig::default());
        let out = d.act(&["type \"rm -rf /\"".to_string()]).unwrap();
        assert!(out[0].contains("blocked"), "{out:?}");
    }

    #[test]
    fn act_denies_confirm_level_actions_without_ui() {
        let d = LocalDesktop::new(WindfallConfig::default());
        let out = d.act(&["type \"send the email\"".to_string()]).unwrap();
        assert!(out[0].contains("confirmation"), "{out:?}");
    }

    #[test]
    fn decide_chooses_the_overlapping_option() {
        let d = LocalDesktop::new(WindfallConfig::default());
        let answers = d
            .decide(&[DecisionQuestion {
                name: "target".into(),
                kind: Some("choice".into()),
                instructions: "Which one is the Save button?".into(),
                options: vec!["Cancel".into(), "Save".into()],
                levels: None,
            }])
            .unwrap();
        assert_eq!(answers[0].choice.as_deref(), Some("Save"));
    }

    #[test]
    fn tasks_start_empty() {
        let d = LocalDesktop::new(WindfallConfig::default());
        assert!(d.tasks().unwrap().is_empty());
        assert!(d.task_status(42).is_err());
    }

    #[test]
    fn run_task_with_mock_provider_finishes() {
        let d = LocalDesktop::new(WindfallConfig::default());
        let id = d
            .run_task("do it", Some("dry-run".into()), Some("mock:demo".into()))
            .unwrap();
        // The task runs on a thread; give it a generous window on a loaded machine.
        for _ in 0..150 {
            if d.task_status(id)
                .map(|t| t.status != "running")
                .unwrap_or(false)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let st = d.task_status(id).unwrap();
        assert_ne!(st.status, "running");
        assert_eq!(st.status, "done");
    }
}
