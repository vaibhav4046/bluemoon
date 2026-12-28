//! `LocalDesktop`: what the MCP tools actually do on this machine.
//!
//! One shared object owns the mode, the executor (so held keys survive across
//! tool calls), the UIA engine and the background task list. Every acting
//! tool goes through the same safety gate as the brain.

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_core::dsl::parse_command;
use bluemoon_core::Mode;
use bluemoon_mcp::{DecisionAnswer, DecisionQuestion, DesktopControl, Observation, TaskState};
use bluemoon_safety::gate::{Gate, GateContext, Verdict};
use bluemoon_safety::scorer::{HeuristicScorer, RiskScorer};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::executor::Executor;

/// The in-process desktop behind the MCP server.
pub struct LocalDesktop {
    cfg: BlueMoonConfig,
    planner: Mutex<String>,
    mode: Mutex<Mode>,
    executor: Mutex<Executor>,
    /// Where the last picture of `observe` is on the screen, and its scale.
    seen: Mutex<(f64, f64, f64)>,
    uia: Mutex<Option<Arc<bluemoon_uia::UiaEngine>>>,
    tasks: Arc<Mutex<HashMap<u64, TaskState>>>,
    stops: Mutex<HashMap<u64, Arc<std::sync::atomic::AtomicBool>>>,
    /// Counts the stops that a person asked for. A take-over is not one.
    halts: Arc<std::sync::atomic::AtomicU64>,
    private_app: Mutex<Option<String>>,
    steer_tx: Arc<Mutex<Option<std::sync::mpsc::Sender<String>>>>,
    live_stop: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>,
    live_running: Arc<std::sync::atomic::AtomicBool>,
    events: tokio::sync::broadcast::Sender<serde_json::Value>,
    chat: Arc<Mutex<Vec<serde_json::Value>>>,
    #[cfg(windows)]
    overlay: Mutex<Option<Arc<bluemoon_overlay::Overlay>>>,
    next_id: AtomicU64,
    /// The dictation mode and the flag that stops its thread.
    dictation: Mutex<(String, Arc<std::sync::atomic::AtomicBool>)>,
}

impl LocalDesktop {
    pub fn new(cfg: BlueMoonConfig) -> Self {
        let mode = Mode::DryRun;
        bluemoon_mcp::accounts::prepare(&cfg);
        let planner = cfg.model.planner.clone();
        let (events, _) = tokio::sync::broadcast::channel(128);
        let max_aps = cfg.safety.max_actions_per_second;
        Self {
            cfg,
            planner: Mutex::new(planner),
            mode: Mutex::new(mode),
            executor: Mutex::new(Executor::new(mode).with_max_actions_per_second(max_aps)),
            seen: Mutex::new((0.0, 0.0, 1.0)),
            uia: Mutex::new(None),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            stops: Mutex::new(HashMap::new()),
            halts: Arc::default(),
            private_app: Mutex::new(None),
            steer_tx: Arc::new(Mutex::new(None)),
            live_stop: Mutex::new(None),
            live_running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            events,
            chat: Arc::new(Mutex::new(Vec::new())),
            #[cfg(windows)]
            overlay: Mutex::new(None),
            next_id: AtomicU64::new(1),
            dictation: Default::default(),
        }
    }

    /// Attach or detach the tray's Direct2D companion overlay so tasks animate
    /// the orb/pill and confirm risky actions natively on-screen.
    #[cfg(windows)]
    pub fn set_overlay(&self, overlay: Option<Arc<bluemoon_overlay::Overlay>>) {
        *self.overlay.lock() = overlay;
    }

    fn uia(&self) -> Option<Arc<bluemoon_uia::UiaEngine>> {
        let mut slot = self.uia.lock();
        if slot.is_none() {
            if let Ok(engine) = bluemoon_uia::UiaEngine::spawn() {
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

    fn push_chat(&self, role: &str, text: &str) {
        let entry = serde_json::json!({
            "role": role,
            "text": text,
            "ts_ms": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        });
        {
            let mut log = self.chat.lock();
            log.push(entry.clone());
            if log.len() > 24 {
                let excess = log.len() - 24;
                log.drain(0..excess);
            }
        }
        let _ = self.events.send(serde_json::json!({
            "kind": "chat",
            "data": entry,
        }));
    }

    fn history_lines(&self) -> Vec<String> {
        self.chat
            .lock()
            .iter()
            .rev()
            .take(10)
            .rev()
            .filter_map(|m| {
                let role = m.get("role")?.as_str()?;
                let text = m.get("text")?.as_str()?;
                Some(format!("{role}: {text}"))
            })
            .collect()
    }
}

/// Write the end of a task for the chat, the dashboard and the voice loop.
/// Can a model see the screen now? The user hides applications, and says yes to
/// each service one time.
#[cfg(windows)]
fn may_look(
    cfg: &BlueMoonConfig,
    overlay: Option<&bluemoon_overlay::Overlay>,
    only_app: Option<&str>,
) -> Result<(), String> {
    // The question can take a while, so look at the window after it.
    let window_is_open = || {
        let front = bluemoon_core::winlist::foreground().map(|w| w.exe);
        let exe = only_app.map(str::to_string).or(front);
        let is_hidden =
            exe.is_some_and(|e| crate::consent::is_hidden(&e, &cfg.capture.exclude_apps));
        (!is_hidden)
            .then_some(())
            .ok_or_else(|| format!("I did not start: {}.", crate::hands::HIDDEN))
    };
    // Without the island there is nobody to ask: the command line and MCP
    // clients start a task themselves and name the model.
    let over = crate::usage::over_limit(cfg.model.daily_token_limit);
    let Some(overlay) = overlay else {
        if over.is_some() {
            return Err("The limit of tokens for today is reached.".into());
        }
        return window_is_open();
    };
    if let Some(question) = over {
        let wait = std::time::Duration::from_secs(45);
        if crate::guard::while_asking(|| overlay.ask(&question, wait)) != Some(true) {
            return Err("The limit of tokens for today is reached, so I stopped.".into());
        }
    }
    let is_agreed = crate::consent::is_given(cfg, |who| {
        let question = format!("Share this screen with {who}? Text, sometimes a picture.");
        // The hand still moves after the answer. That is no takeover.
        let wait = std::time::Duration::from_secs(45);
        crate::guard::while_asking(|| overlay.ask(&question, wait)) == Some(true)
    });
    if !is_agreed {
        return Err("You did not agree, so I sent nothing.".into());
    }
    window_is_open()
}

/// How a task ended, for the island. A task that stopped on its own failed,
/// and the text says why.
fn end_state(status: &str, message: &str, by_user: bool) -> bluemoon_overlay::CompanionState {
    use bluemoon_overlay::CompanionState;
    match status {
        "done" => CompanionState::Done,
        _ if by_user || message == crate::guard::STOPPED => CompanionState::Paused,
        _ => CompanionState::Error,
    }
}

fn finish_task(
    tasks: &Mutex<HashMap<u64, TaskState>>,
    chat: &Mutex<Vec<serde_json::Value>>,
    events: &tokio::sync::broadcast::Sender<serde_json::Value>,
    id: u64,
    status: &str,
    message: String,
) {
    const KEEP: usize = 24;
    // Not on the standard output: that is the data channel of the MCP server.
    eprintln!("        {status}: {message}");
    let entry = serde_json::json!({
        "role": "assistant",
        "text": message,
        "ts_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64),
    });
    {
        let mut log = chat.lock();
        log.push(entry.clone());
        let extra = log.len().saturating_sub(KEEP);
        log.drain(..extra);
    }
    let _ = events.send(serde_json::json!({ "kind": "chat", "data": entry }));
    if let Some(task) = tasks.lock().get_mut(&id) {
        task.status = status.into();
        task.summary = message;
    }
}

/// Keep passwords and risky requests out of long-term memory. The reply is
/// never stored, because it can quote what was on the screen.
pub(crate) fn safe_to_remember(request: &str) -> bool {
    const SECRETS: &[&str] = &[
        "password", "passcode", "pin", "otp", "secret", "token", "key", "cvv", "card",
        // A learned sentence runs again later: it must not destroy.
        "delete", "remove", "erase",
    ];
    let risky = bluemoon_safety::scorer::HeuristicScorer::risk_of(request).0
        >= bluemoon_safety::gate::RISK_THRESHOLD;
    !risky
        && !request
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| SECRETS.contains(&w))
}

impl LocalDesktop {
    /// The settings with the saved services and the model in use, so a new account on the
    /// "Connect your AI" page counts at once.
    pub fn live_config(&self) -> BlueMoonConfig {
        let mut cfg = self.cfg.with_saved_services();
        cfg.model.planner = self.planner.lock().clone();
        cfg
    }
}

impl LocalDesktop {
    /// The controls of the window in front. Empty when Windows gives none.
    #[cfg(windows)]
    fn front_controls(&self) -> Vec<bluemoon_uia::UiaElement> {
        bluemoon_core::winlist::foreground()
            .and_then(|front| self.uia()?.tree(front.hwnd, 150).ok())
            .unwrap_or_default()
    }

    /// Each command goes through the safety gate, then runs.
    fn run_commands(
        &self,
        lines: &[String],
        commands: Vec<bluemoon_core::dsl::Command>,
    ) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        let mode = *self.mode.lock();
        let ctx = GateContext {
            platform: "windows".into(),
            mode,
            foreground: None,
        };
        let gate = self.gate();
        let scorer: Arc<dyn RiskScorer> = Arc::new(HeuristicScorer);
        if mode == Mode::Background {
            self.executor.lock().add_uia();
        }
        for (line, cmd) in lines.iter().zip(commands) {
            // Synchronous by design: Tier-1 rules plus the offline heuristic
            // risk judge. The MCP bridge never blocks on a network model.
            let verdict = gate
                .combine(gate.tier1(&cmd, &ctx), scorer.score(&cmd, &ctx))
                .verdict;
            let known = self.executor.lock().elements.clone();
            let verdict = match (verdict, crate::risk::of(&cmd, mode, &known, None)) {
                (Verdict::Allow, Some(reason)) => Verdict::Confirm { reason },
                (verdict, _) => verdict,
            };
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
}

/// True when the quick path would open a site that looks like a known one.
fn opens_a_look_alike(text: &str) -> bool {
    let ctx = bluemoon_core::instant::InstantCtx {
        frame: None,
        pointer: None,
        platform: "windows",
    };
    let mut state = bluemoon_core::instant::InstantState::default();
    let lines = bluemoon_core::instant::match_instant(text, &ctx, &mut state, 0);
    lines.into_iter().flatten().any(|line| {
        matches!(
            parse_command(&line),
            Ok(bluemoon_core::dsl::Command::Open { target })
                if bluemoon_safety::target::looks_like(&target).is_some()
        )
    })
}

impl DesktopControl for LocalDesktop {
    fn dictation(&self) -> String {
        match self.dictation.lock().0.as_str() {
            "" => "off".into(),
            mode => mode.into(),
        }
    }

    fn set_dictation(self: Arc<Self>, mode: &str) -> Result<String, String> {
        use std::sync::atomic::Ordering;
        if !matches!(mode, "off" | "handsfree" | "hold") {
            return Err(format!("unknown dictation mode {mode:?}"));
        }
        let mut current = self.dictation.lock();
        current.1.store(true, Ordering::SeqCst);
        current.0 = "off".into();
        if mode == "off" {
            return Ok("off".into());
        }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let opts = crate::flow::FlowOptions {
            hold: mode == "hold",
            overlay: true,
            ..Default::default()
        };
        let (desktop, flag) = (self.clone(), stop.clone());
        std::thread::spawn(move || {
            let cfg = desktop.cfg.clone();
            #[cfg(windows)]
            let overlay = desktop.overlay.lock().clone();
            #[cfg(not(windows))]
            let overlay = None;
            let _ = crate::flow::listen(opts, &cfg, desktop, overlay, &flag, |r| {
                let _ = tx.send(r);
            });
        });
        let started = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .map_err(|_| "the voice engine did not start".to_string())
            .and_then(|r| r);
        if let Err(e) = started {
            // A late start must not leave the microphone open.
            stop.store(true, Ordering::SeqCst);
            return Err(e);
        }
        *current = (mode.into(), stop);
        Ok(mode.into())
    }

    fn observe(&self) -> Result<Observation, String> {
        // One frame from the real screen with bracketed multi-HWND secret sweep.
        let mut jpeg_b64 = None;
        let mut width = None;
        let mut height = None;
        let mut place = ((0.0, 0.0), 1.0);
        #[cfg(windows)]
        let mut secret_rects: Option<Vec<bluemoon_core::types::Rect>> = None;
        #[cfg(not(windows))]
        let secret_rects: Option<Vec<bluemoon_core::types::Rect>> = None;
        #[cfg(windows)]
        {
            let opts = bluemoon_capture::CaptureOptions {
                exclude_apps: self.cfg.capture.exclude_apps.clone(),
                only_app: self.private_app.lock().clone(),
                ..Default::default()
            };
            let session =
                bluemoon_capture::CaptureSession::start(opts).map_err(|e| e.to_string())?;
            let mask_labeled = self.cfg.capture.mask_labeled_secrets;
            let excludes = &self.cfg.capture.exclude_apps;
            let sweep = |region: bluemoon_core::types::Rect| {
                let fg = bluemoon_core::winlist::foreground();
                if fg
                    .as_ref()
                    .is_some_and(|w| crate::consent::is_hidden(&w.exe, excludes))
                {
                    return None;
                }
                let uia = self.uia()?;
                let (inspect, excluded) = crate::frames::overlapping_hwnds(region, excludes);
                let rects = uia
                    .password_rects(
                        &inspect,
                        mask_labeled,
                        std::time::Duration::from_millis(1500),
                    )
                    .ok()?;
                Some((fg.map(|w| w.hwnd), excluded, rects))
            };
            let before = sweep(session.region);
            if let Some(f) = session.fresh_frame(std::time::Duration::from_secs(5)) {
                let after = sweep(f.region);
                if let (Some((bfg, bex, mut brects)), Some((afg, aex, arects))) = (before, after) {
                    if bfg == afg && bex == aex {
                        use base64::Engine as _;
                        brects.extend(arects);
                        jpeg_b64 = Some(base64::engine::general_purpose::STANDARD.encode(&f.jpeg));
                        width = Some(f.raw.width);
                        height = Some(f.raw.height);
                        place = ((f64::from(f.region.x), f64::from(f.region.y)), f.scale);
                        secret_rects = Some(brects);
                    }
                }
            }
        }
        let mut elements = Vec::new();
        // The picture hides these applications. Their text stays private too.
        let front = bluemoon_core::winlist::foreground()
            .filter(|w| !crate::consent::is_hidden(&w.exe, &self.cfg.capture.exclude_apps));
        if let (Some(fg), Some(uia)) = (front, self.uia()) {
            if let Ok(table) = uia.tree(fg.hwnd, 150) {
                if bluemoon_core::winlist::foreground().map(|w| w.hwnd) == Some(fg.hwnd) {
                    elements = table.iter().map(bluemoon_uia::tree::describe).collect();
                    let mut executor = self.executor.lock();
                    executor.elements.clone_from(&table);
                    executor.hwnd = Some(fg.hwnd);
                }
            }
        }
        if let Some(picture) = jpeg_b64.take() {
            use base64::Engine as _;
            let base64 = base64::engine::general_purpose::STANDARD;
            jpeg_b64 = base64.decode(picture).ok().and_then(|bytes| {
                let masked = crate::frames::mask_secret_rects(
                    &bytes,
                    secret_rects.as_deref(),
                    place.0,
                    place.1,
                    75,
                )?;
                Some(base64.encode(masked))
            });
        }
        if jpeg_b64.is_some() {
            *self.seen.lock() = (place.0 .0, place.0 .1, place.1);
        } else {
            width = None;
            height = None;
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

    /// No screenshot is taken: a client that reads names does not wait for one.
    #[cfg(windows)]
    fn controls(&self) -> Result<Vec<String>, String> {
        // With one private application chosen, the usual way keeps its limits.
        if self.private_app.lock().is_some() {
            return Ok(self.observe()?.elements);
        }
        // The text of a hidden application stays private here too.
        let front = bluemoon_core::winlist::foreground()
            .filter(|w| !crate::consent::is_hidden(&w.exe, &self.cfg.capture.exclude_apps));
        let (Some(front), Some(uia)) = (front, self.uia()) else {
            return Ok(Vec::new());
        };
        let table = uia.tree(front.hwnd, 150).map_err(|e| e.to_string())?;
        // Another window can come to the front while the list is made.
        if bluemoon_core::winlist::foreground().map(|w| w.hwnd) != Some(front.hwnd) {
            return Ok(Vec::new());
        }
        let elements = table.iter().map(bluemoon_uia::tree::describe).collect();
        // A command that follows is judged by this list.
        let mut executor = self.executor.lock();
        executor.elements = table;
        executor.hwnd = Some(front.hwnd);
        Ok(elements)
    }

    fn run_task(
        &self,
        text: &str,
        mode: Option<String>,
        provider: Option<String>,
    ) -> Result<u64, String> {
        #[cfg(windows)]
        let has_provider = provider.is_some();
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let prior_history = self.history_lines();
        self.push_chat("user", text);
        let mode: Mode = match mode.as_deref() {
            Some(m) => m.parse::<Mode>()?,
            None => *self.mode.lock(),
        };

        // Sub-5ms native fast-path for instant commands (`open google`, `open sheets`,
        // `next tab`, `press ...`, `type ...`, `window ...`, media keys) without
        // waiting on WGC capture, UIA, or an LLM roundtrip.
        // A heard name that looks like a known site goes the way that can ask.
        let is_doubtful = opens_a_look_alike(text);
        if provider.is_none() && !is_doubtful {
            let fast_ctx = bluemoon_core::instant::InstantCtx {
                frame: None,
                pointer: None,
                platform: "windows",
            };
            let mut fast_state = bluemoon_core::instant::InstantState::default();
            if let Some(lines) =
                bluemoon_core::instant::match_instant(text, &fast_ctx, &mut fast_state, 0)
            {
                let parsed: Vec<bluemoon_core::dsl::Command> = lines
                    .iter()
                    .filter_map(|line| parse_command(line).ok())
                    .collect();
                let open_ok = parsed.iter().all(|cmd| match cmd {
                    bluemoon_core::dsl::Command::Open { target } => {
                        let low = target.trim().to_ascii_lowercase();
                        if low.starts_with("http://")
                            || low.starts_with("https://")
                            || low.starts_with("mailto:")
                            || low.starts_with("ms-")
                            || crate::executor::resolve_open_target(target) != target.as_str()
                        {
                            return true;
                        }
                        let (name, _) = crate::apps::want(target);
                        let apps = crate::apps::installed();
                        crate::apps::is_known(name, apps)
                            || crate::apps::best(name, apps).is_some()
                            || bluemoon_core::winlist::find_window(name).is_some()
                    }
                    _ => true,
                });
                if open_ok {
                    let mut ex = Executor::new(mode)
                        .with_max_actions_per_second(self.cfg.safety.max_actions_per_second);
                    let gate = self.gate();
                    let scorer = HeuristicScorer;
                    let ctx = GateContext {
                        platform: "windows".into(),
                        mode,
                        foreground: None,
                    };
                    let t_fast = std::time::Instant::now();
                    let mut out = Vec::new();
                    // A client reads the status: a refused step is not "done".
                    let mut is_refused = false;
                    for (line, cmd) in lines.iter().zip(parsed) {
                        let mut verdict = gate
                            .combine(gate.tier1(&cmd, &ctx), scorer.score(&cmd, &ctx))
                            .verdict;
                        // With the island, these are the words of the user.
                        // Without it, an MCP client sent them.
                        #[cfg(windows)]
                        if verdict == Verdict::Allow
                            && self.cfg.safety.confirm_risky
                            && self.overlay.lock().is_none()
                        {
                            // Enter is judged by the buttons of the window, and
                            // this quick path has no list of them yet.
                            let can_enter = matches!(
                                cmd,
                                bluemoon_core::dsl::Command::Press { .. }
                                    | bluemoon_core::dsl::Command::Hold { .. }
                                    | bluemoon_core::dsl::Command::Type { .. }
                            );
                            if can_enter && ex.elements.is_empty() {
                                ex.elements = self.front_controls();
                            }
                            if let Some(reason) = crate::risk::of(&cmd, mode, &ex.elements, None) {
                                verdict = Verdict::Confirm { reason };
                            }
                        }
                        match verdict {
                            Verdict::Allow => {
                                #[cfg(windows)]
                                if matches!(cmd, bluemoon_core::dsl::Command::Clear) {
                                    if let Some(ov) = self.overlay.lock().as_ref() {
                                        ov.clear();
                                    }
                                }
                                let sum = ex.execute(&cmd).summary();
                                let _ = self.events.send(serde_json::json!({
                                    "kind": "command",
                                    "data": { "kind": "ran", "text": format!("{line} -> {sum}") }
                                }));
                                out.push(sum);
                            }
                            Verdict::Confirm { reason } => {
                                is_refused = true;
                                out.push(format!("needs confirmation ({reason})"))
                            }
                            Verdict::Block { reason } => {
                                is_refused = true;
                                let _ = self.events.send(serde_json::json!({
                                    "kind": "safety",
                                    "data": { "kind": "block", "text": format!("{line} ({reason})") }
                                }));
                                out.push(format!("blocked ({reason})"));
                            }
                        }
                    }
                    let disp_ms = (t_fast.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
                    let _ = self.events.send(serde_json::json!({
                            "kind": "clocks",
                        "data": { "observe": 0.0, "infer": 0.0, "dispatch": disp_ms }
                    }));
                    let summary_text = out.join("; ");
                    self.push_chat("assistant", &summary_text);
                    self.tasks.lock().insert(
                        id,
                        TaskState {
                            id,
                            status: if is_refused { "stopped" } else { "done" }.into(),
                            summary: summary_text,
                        },
                    );
                    return Ok(id);
                }
            }
        }

        let cfg = self.live_config();
        let spec = provider.unwrap_or_else(|| self.planner.lock().clone());
        let escalation: Option<Arc<dyn bluemoon_llm::ModelProvider>> = cfg
            .model
            .fallback_models
            .iter()
            .find(|m| m.trim() != spec.trim())
            .and_then(|m| bluemoon_llm::resolve(m, &cfg).ok())
            .map(Arc::from);
        let provider =
            bluemoon_llm::resolve_with_fallbacks(&spec, &cfg).map_err(|e| e.to_string())?;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.stops.lock().insert(id, stop.clone());
        #[cfg(windows)]
        let (halts, halts_before) = (self.halts.clone(), self.halts.load(Ordering::SeqCst));
        self.tasks.lock().insert(
            id,
            TaskState {
                id,
                status: "running".into(),
                summary: String::new(),
            },
        );

        let tasks = self.tasks.clone();
        let events = self.events.clone();
        let chat = self.chat.clone();
        let text = text.to_string();
        let only_app = self.private_app.lock().clone();
        #[cfg(windows)]
        let use_hands = mode == Mode::Drive && !has_provider && only_app.is_none() && !is_doubtful;
        #[cfg(windows)]
        let overlay = self.overlay.lock().clone();
        let (stx, srx) = std::sync::mpsc::channel::<String>();
        *self.steer_tx.lock() = Some(stx);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("task runtime");
            #[cfg(windows)]
            if let Err(why) = may_look(&cfg, overlay.as_deref(), only_app.as_deref()) {
                finish_task(&tasks, &chat, &events, id, "stopped", why);
                return;
            }
            // The stop button of the island stops this task.
            #[cfg(windows)]
            if let Some(ov) = &overlay {
                ov.set_stop_flag(stop.clone());
            }
            // Esc two times, or the user's own mouse and keyboard, stop the task.
            let acts = matches!(mode, Mode::Drive | Mode::Background);
            let tolerance = crate::guard::effective_tolerance_px(
                &cfg.safety.pointer_tolerance_mode,
                cfg.safety.pointer_tolerance_px,
            );
            let watch = || crate::guard::Guard::watch(stop.clone(), mode == Mode::Drive, tolerance);
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut guard = acts.then(watch);
            // The picture agent sees no path, and "save it" means this folder.
            // A download can choose its name, so it is never a part of the task.
            #[cfg(windows)]
            let place = bluemoon_core::winlist::foreground()
                .filter(|w| !crate::consent::is_hidden(&w.exe, &cfg.capture.exclude_apps))
                .and_then(|w| crate::files::folder_of(w.hwnd))
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            #[cfg(not(windows))]
            let place = "";
            // First through the real controls: quick, and each step is checked.
            #[cfg(windows)]
            if use_hands {
                let models = crate::intent::providers(&cfg);
                let ov = overlay.clone();
                let facts = crate::memory::Memory::load().notes().join("; ");
                let front = bluemoon_core::winlist::foreground().map(|w| w.exe);
                let notes = front
                    .map(|exe| bluemoon_core::notes::AppNotes::open().for_app(&exe))
                    .unwrap_or_default()
                    .join("; ");
                let mut ask = text.clone();
                if !facts.is_empty() {
                    ask.push_str(&format!(" (facts about the user: {facts})"));
                }
                if !notes.is_empty() {
                    ask.push_str(&format!(
                        " (notes of the user for this application: {notes})"
                    ));
                }
                let hidden = cfg.capture.exclude_apps.clone();
                let asks = cfg.safety.confirm_risky;
                let outcome = crate::hands::RealWindow::new(ov, hidden).map(|mut window| {
                    window.asks = asks;
                    crate::hands::Window::look_for(&mut window, &text);
                    let mut kept = crate::hands::Kept::default();
                    loop {
                        let end = rt.block_on(crate::hands::go_on(
                            &models,
                            &mut window,
                            &ask,
                            &mut kept,
                            &stop,
                            &srx,
                        ));
                        let why = guard.as_ref().and_then(crate::guard::Guard::why);
                        let island = overlay.as_deref();
                        let Some(ov) = island.filter(|_| why == Some(crate::guard::TOOK_OVER))
                        else {
                            break end;
                        };
                        // The take-over set the flag. A stop that the person asked
                        // for, before or during the question, counts apart.
                        stop.store(false, Ordering::SeqCst);
                        let is_halted = || halts.load(Ordering::SeqCst) != halts_before;
                        if is_halted() || !crate::guard::wants_to_go_on(ov) || is_halted() {
                            stop.store(true, Ordering::SeqCst);
                            break end;
                        }
                        guard = Some(watch());
                        kept.go_on();
                    }
                });
                let (status, message) = match outcome {
                    Ok(crate::hands::Outcome::Done(said)) => ("done", said),
                    Ok(crate::hands::Outcome::Stopped(said)) => ("stopped", said),
                    Ok(crate::hands::Outcome::NeedsEyes(why)) => ("", why),
                    Err(e) => ("", e),
                };
                let by_user = guard.as_ref().and_then(crate::guard::Guard::why);
                let (status, message) = match by_user {
                    Some(why) => ("stopped", why.to_string()),
                    None => (status, message),
                };
                if !status.is_empty() {
                    if let Some(ov) = &overlay {
                        ov.set_waiting(None);
                        let state = end_state(status, &message, by_user.is_some());
                        ov.set_pill(state, message.as_str());
                    }
                    finish_task(&tasks, &chat, &events, id, status, message);
                    return;
                }
                tracing::info!("the screen agent goes on with pictures: {message}");
            }
            let mut executor =
                Executor::new(mode).with_max_actions_per_second(cfg.safety.max_actions_per_second);
            #[cfg(windows)]
            let target_win = only_app
                .as_deref()
                .and_then(bluemoon_core::winlist::topmost_app)
                .or_else(bluemoon_core::winlist::foreground);
            #[cfg(windows)]
            {
                if mode == Mode::Background {
                    executor = executor.with_uia();
                }
                if let Some(w) = &target_win {
                    executor.hwnd = Some(w.hwnd);
                }
            }
            // Capture lives inside the task thread.
            #[cfg(windows)]
            let frames: Box<dyn crate::brain::FrameSource> = {
                let opts = bluemoon_capture::CaptureOptions {
                    exclude_apps: cfg.capture.exclude_apps.clone(),
                    only_app: only_app.clone(),
                    ..Default::default()
                };
                match bluemoon_capture::CaptureSession::start(opts) {
                    Ok(session) => {
                        let uia = bluemoon_uia::UiaEngine::spawn().ok();
                        let hwnd = target_win.as_ref().map(|w| w.hwnd);
                        let frames = crate::brain::LiveFrames::new(session, uia, hwnd)
                            .with_exclude_apps(cfg.capture.exclude_apps.clone())
                            .with_mask_labeled_secrets(cfg.capture.mask_labeled_secrets);
                        Box::new(if mode == Mode::Drive && only_app.is_none() {
                            frames.follow_front(cfg.capture.exclude_apps.clone())
                        } else {
                            frames
                        })
                    }
                    Err(_) => Box::new(crate::brain::NoFrames),
                }
            };
            #[cfg(not(windows))]
            let frames: Box<dyn crate::brain::FrameSource> = Box::new(crate::brain::NoFrames);

            let trace = bluemoon_core::trace::TraceStore::open(
                &bluemoon_core::trace::TraceStore::default_dir(),
                &format!("s_{}", uuid::Uuid::new_v4().simple()),
            )
            .ok()
            .map(Arc::new);
            #[cfg(windows)]
            let confirmer: Box<dyn crate::brain::Confirmer> = match &overlay {
                Some(ov) => Box::new(crate::brain::OverlayConfirmer(ov.clone())),
                None => Box::new(crate::brain::DenyAll),
            };
            #[cfg(not(windows))]
            let confirmer: Box<dyn crate::brain::Confirmer> = Box::new(crate::brain::DenyAll);

            // The configured decision model (for example Jev) judges risk and
            // "done". Local rules stay the fallback.
            let decider: Option<Arc<dyn bluemoon_llm::Decider>> =
                bluemoon_llm::resolve_decider(&cfg.model.decider, &cfg)
                    .ok()
                    .map(Arc::from);
            let scorer: Arc<dyn RiskScorer> = match &decider {
                Some(d) if !d.is_local() => Arc::new(crate::brain::DeciderRiskScorer::new(
                    d.clone(),
                    cfg.safety.risk_timeout_ms,
                )),
                _ => Arc::new(HeuristicScorer),
            };

            let told = stop.clone();
            let mut brain = crate::brain::Brain::new(
                Arc::from(provider),
                Gate::new(cfg.safety.clone()),
                Some(scorer),
                executor,
                frames,
                trace,
                crate::brain::BrainConfig::default(),
                confirmer,
            )
            .with_stop(stop)
            .with_steer(srx)
            .with_history(prior_history)
            .with_place(place)
            .with_events(events.clone());
            if let Some(esc) = escalation {
                brain = brain.with_escalation(esc);
            }
            #[cfg(windows)]
            if let Some(ov) = overlay {
                brain = brain.with_overlay(ov);
            }
            if let Some(d) = decider {
                brain = brain.with_decider(d);
            }
            // What earlier sessions learned, when memory is on.
            let memory = bluemoon_llm::memory::Memory::new(&cfg.memory.url, &cfg.memory.bank)
                .unwrap_or_else(|e| {
                    tracing::warn!("memory: {e}");
                    None
                });
            let mut facts = crate::memory::Memory::load().notes().to_vec();
            if let Some(m) = &memory {
                let is_over = || told.load(Ordering::SeqCst);
                let recalled = rt.block_on(crate::guard::unless(is_over, m.recall(&text)));
                facts.extend(recalled.unwrap_or_default());
            }
            if !facts.is_empty() {
                brain = brain.with_memories(facts);
            }
            let result = rt.block_on(brain.run(&text));
            let mut final_msg = if !result.spoken.is_empty() {
                result.spoken.join(" ")
            } else if !result.summary.is_empty() {
                result.summary
            } else {
                result.error.unwrap_or_default()
            };
            // The model speaks as if it acted. In Preview mode it did not.
            if mode == Mode::DryRun {
                final_msg = format!("Preview only. Nothing changed. Plan: {final_msg}");
            }
            // Store it in the background. A preview changed nothing.
            let remember = memory
                .filter(|_| mode != Mode::DryRun)
                .filter(|_| safe_to_remember(&text))
                .map(|m| {
                    (
                        m,
                        format!("The user asked: {text}. Status: {:?}", result.status),
                    )
                });
            let mut status = format!("{:?}", result.status).to_ascii_lowercase();
            if let Some(why) = guard.as_ref().and_then(crate::guard::Guard::why) {
                status = "stopped".into();
                final_msg = why.into();
            }
            finish_task(&tasks, &chat, &events, id, &status, final_msg);
            // The task is over, so the next voice command starts a new one.
            drop(brain);
            // Last, so a slow memory server delays nothing the user sees.
            if let Some((m, content)) = remember {
                rt.block_on(m.retain(&content));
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

    fn act_on_picture(&self, lines: &[String]) -> Result<Vec<String>, String> {
        let place = *self.seen.lock();
        let mut scaled = Vec::with_capacity(lines.len());
        for line in lines {
            let cmd = parse_command(line).map_err(|e| format!("{line:?}: {e}"))?;
            scaled.push(crate::brain::scale_command_to_desktop(cmd, place));
        }
        self.run_commands(lines, scaled)
    }

    fn act(&self, lines: &[String]) -> Result<Vec<String>, String> {
        // Read all lines first: a bad line 2 must not leave line 1 done.
        let commands = lines
            .iter()
            .map(|line| parse_command(line).map_err(|e| format!("{line:?}: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
        self.run_commands(lines, commands)
    }

    fn stop(&self) -> Result<(), String> {
        self.halts.fetch_add(1, Ordering::SeqCst);
        for flag in self.stops.lock().values() {
            flag.store(true, Ordering::SeqCst);
        }
        let _ = self.stop_live();
        // An open question gets a "no", so a later "yes" approves nothing.
        #[cfg(windows)]
        if let Some(ov) = self.overlay.lock().as_ref() {
            ov.refuse();
        }
        Ok(())
    }

    fn set_mode(&self, mode: &str) -> Result<String, String> {
        let m: Mode = mode.parse::<Mode>()?;
        *self.mode.lock() = m;
        self.executor.lock().set_mode(m);
        Ok(format!("mode is now {}", m.as_str()))
    }

    fn current_mode_str(&self) -> String {
        self.mode.lock().as_str().to_string()
    }

    fn start_live(&self, prompt: Option<&str>, mode: Option<String>) -> Result<String, String> {
        if self.live_running.load(Ordering::SeqCst) {
            return Ok("Live session is already active".into());
        }
        let mode = match mode.as_deref() {
            Some(m) => m.parse::<Mode>()?,
            None => *self.mode.lock(),
        };
        #[cfg(windows)]
        {
            let overlay = self.overlay.lock().clone();
            let only_app = self.private_app.lock().clone();
            may_look(&self.live_config(), overlay.as_deref(), only_app.as_deref())?;
        }
        let spec = self.cfg.model.live.trim();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *self.live_stop.lock() = Some(stop.clone());
        let (stx, srx) = std::sync::mpsc::channel::<String>();
        *self.steer_tx.lock() = Some(stx);
        #[cfg(windows)]
        let overlay = self.overlay.lock().clone();

        // If no dedicated realtime WebSocket model is configured, run native
        // continuous hands-free voice loop (WASAPI VAD -> STT -> Planner)
        // so Live Voice works with ANY BYOM model out of the box.
        if spec.is_empty() {
            let planner_spec = self.planner.lock().clone();
            let provider = bluemoon_llm::resolve_with_fallbacks(&planner_spec, &self.live_config())
                .map_err(|e| e.to_string())?;
            let stt_spec = if self.cfg.model.stt.trim().is_empty() {
                "native".to_string()
            } else {
                self.cfg.model.stt.trim().to_string()
            };
            let stt = bluemoon_voice::resolve_stt(&stt_spec, &self.cfg)
                .or_else(|_| bluemoon_voice::resolve_stt("native", &self.cfg))
                .map_err(|e| e.to_string())?;
            let spare = crate::ear::backup(stt.as_ref(), &self.cfg);
            self.live_running.store(true, Ordering::SeqCst);

            let cfg = self.cfg.clone();
            let only_app = self.private_app.lock().clone();
            let running = self.live_running.clone();
            let tasks = self.tasks.clone();
            let events = self.events.clone();
            let initial_prompt = prompt
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let next_tid = self.next_id.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let rt = tokio::runtime::Runtime::new().expect("handsfree runtime");
                let provider: Arc<dyn bluemoon_llm::ModelProvider> = Arc::from(provider);
                let mut mic = bluemoon_voice::MicCapture::start().ok();
                let mut vad = mic
                    .as_ref()
                    .map(|m| bluemoon_voice::EnergyVad::new(m.rate()));
                #[cfg(windows)]
                if let Some(ov) = &overlay {
                    ov.set_pill(
                        bluemoon_overlay::CompanionState::Listening,
                        "Hands-free listening",
                    );
                }
                let mut pending: Option<String> = initial_prompt;
                let mut sub_id = next_tid;
                while !stop.load(Ordering::SeqCst) {
                    if pending.is_none() {
                        if let Ok(msg) = srx.try_recv() {
                            if !msg.trim().is_empty() {
                                pending = Some(msg);
                            }
                        }
                    }
                    if pending.is_none() {
                        if let (Some(m), Some(v)) = (mic.as_ref(), vad.as_mut()) {
                            if let Some(chunk) = m.next_chunk(std::time::Duration::from_millis(200))
                            {
                                if let bluemoon_voice::VadEvent::End(utt) = v.push(&chunk) {
                                    if !utt.is_empty() {
                                        #[cfg(windows)]
                                        if let Some(ov) = &overlay {
                                            ov.set_pill(
                                                bluemoon_overlay::CompanionState::Thinking,
                                                "Listening...",
                                            );
                                        }
                                        let rate = m.rate();
                                        let transcribe = async {
                                            match stt.transcribe(&utt, rate).await {
                                                Ok(t) if !t.trim().is_empty() => {
                                                    t.trim().to_string()
                                                }
                                                _ => match bluemoon_voice::resolve_stt(
                                                    "native", &cfg,
                                                ) {
                                                    Ok(fb) => fb
                                                        .transcribe(&utt, rate)
                                                        .await
                                                        .unwrap_or_default()
                                                        .trim()
                                                        .to_string(),
                                                    Err(_) => String::new(),
                                                },
                                            }
                                        };
                                        // An engine that hangs must not hold a "stop".
                                        let heard = crate::ear::while_listening(
                                            mic.as_mut(),
                                            stt.as_ref(),
                                            spare.as_deref(),
                                            cfg.voice.guard_played_audio,
                                            &stop,
                                            || {
                                                let is_over = || stop.load(Ordering::SeqCst);
                                                rt.block_on(crate::guard::unless(
                                                    is_over, transcribe,
                                                ))
                                                .unwrap_or_default()
                                            },
                                        );
                                        if crate::phrases::is_stop_order(&heard) {
                                            break;
                                        }
                                        if !heard.is_empty() {
                                            #[cfg(windows)]
                                            if let Some(ov) = &overlay {
                                                ov.set_heard(&heard);
                                            }
                                            pending = Some(heard);
                                        } else {
                                            #[cfg(windows)]
                                            if let Some(ov) = &overlay {
                                                ov.set_pill(
                                                    bluemoon_overlay::CompanionState::Listening,
                                                    "Hands-free listening",
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            std::thread::sleep(std::time::Duration::from_millis(200));
                        }
                    }
                    if let Some(utterance_text) = pending.take() {
                        let id = sub_id;
                        sub_id += 1;
                        tasks.lock().insert(
                            id,
                            TaskState {
                                id,
                                status: "running".into(),
                                summary: format!("heard: {utterance_text}"),
                            },
                        );
                        let mut executor = Executor::new(mode)
                            .with_max_actions_per_second(cfg.safety.max_actions_per_second);
                        #[cfg(windows)]
                        let target_win = only_app
                            .as_deref()
                            .and_then(bluemoon_core::winlist::topmost_app)
                            .or_else(bluemoon_core::winlist::foreground);
                        #[cfg(windows)]
                        {
                            if mode == Mode::Background {
                                executor = executor.with_uia();
                            }
                            if let Some(w) = &target_win {
                                executor.hwnd = Some(w.hwnd);
                            }
                        }
                        #[cfg(windows)]
                        let frames: Box<dyn crate::brain::FrameSource> = {
                            let opts = bluemoon_capture::CaptureOptions {
                                exclude_apps: cfg.capture.exclude_apps.clone(),
                                only_app: only_app.clone(),
                                ..Default::default()
                            };
                            match bluemoon_capture::CaptureSession::start(opts) {
                                Ok(session) => {
                                    let uia = bluemoon_uia::UiaEngine::spawn().ok();
                                    let hwnd = target_win.as_ref().map(|w| w.hwnd);
                                    let frames = crate::brain::LiveFrames::new(session, uia, hwnd)
                                        .with_exclude_apps(cfg.capture.exclude_apps.clone())
                                        .with_mask_labeled_secrets(
                                            cfg.capture.mask_labeled_secrets,
                                        );
                                    Box::new(if mode == Mode::Drive && only_app.is_none() {
                                        frames.follow_front(cfg.capture.exclude_apps.clone())
                                    } else {
                                        frames
                                    })
                                }
                                Err(_) => Box::new(crate::brain::NoFrames),
                            }
                        };
                        #[cfg(not(windows))]
                        let frames: Box<dyn crate::brain::FrameSource> =
                            Box::new(crate::brain::NoFrames);
                        #[cfg(windows)]
                        let confirmer: Box<dyn crate::brain::Confirmer> = match &overlay {
                            Some(ov) => Box::new(crate::brain::OverlayConfirmer(ov.clone())),
                            None => Box::new(crate::brain::DenyAll),
                        };
                        #[cfg(not(windows))]
                        let confirmer: Box<dyn crate::brain::Confirmer> =
                            Box::new(crate::brain::DenyAll);
                        let trace = bluemoon_core::trace::TraceStore::open(
                            &bluemoon_core::trace::TraceStore::default_dir(),
                            &format!("s_{}", uuid::Uuid::new_v4().simple()),
                        )
                        .ok()
                        .map(Arc::new);
                        let mut brain = crate::brain::Brain::new(
                            provider.clone(),
                            Gate::new(cfg.safety.clone()),
                            Some(Arc::new(HeuristicScorer)),
                            executor,
                            frames,
                            trace,
                            crate::brain::BrainConfig::default(),
                            confirmer,
                        )
                        .with_stop(stop.clone())
                        .with_events(events.clone());
                        #[cfg(windows)]
                        if let Some(ov) = &overlay {
                            brain = brain.with_overlay(ov.clone());
                        }
                        // This loop does not listen while the task runs.
                        let res = crate::ear::while_listening(
                            mic.as_mut(),
                            stt.as_ref(),
                            spare.as_deref(),
                            cfg.voice.guard_played_audio,
                            &stop,
                            || rt.block_on(brain.run(&utterance_text)),
                        );
                        let summary = if !res.summary.is_empty() {
                            res.summary.clone()
                        } else {
                            res.error.unwrap_or_default()
                        };
                        if let Some(t) = tasks.lock().get_mut(&id) {
                            t.status = format!("{:?}", res.status).to_ascii_lowercase();
                            t.summary = summary.clone();
                        }
                        #[cfg(windows)]
                        if let Some(ov) = &overlay {
                            // The answer stays in view: nothing says it aloud.
                            if !stop.load(Ordering::SeqCst) && summary.is_empty() {
                                ov.set_pill(
                                    bluemoon_overlay::CompanionState::Listening,
                                    "Hands-free listening",
                                );
                            } else if !stop.load(Ordering::SeqCst) {
                                ov.set_pill(
                                    bluemoon_overlay::CompanionState::Done,
                                    summary.clone(),
                                );
                            }
                        }
                    }
                }
                #[cfg(windows)]
                if let Some(ov) = &overlay {
                    ov.set_orb(bluemoon_overlay::CompanionState::Idle);
                }
                running.store(false, Ordering::SeqCst);
            });
            return Ok(format!("Hands-free voice active ({planner_spec})"));
        }

        let sys = crate::prompt::system_prompt(mode, "windows");
        let tools = bluemoon_llm::live::default_live_tools();
        let mut backend =
            bluemoon_llm::resolve_live(spec, &self.cfg, &sys, &tools).map_err(|e| e.to_string())?;
        if let Some(p) = prompt.map(str::trim).filter(|s| !s.is_empty()) {
            let _ = backend.send_text(p);
        }
        self.live_running.store(true, Ordering::SeqCst);

        let cfg = self.cfg.clone();
        let only_app = self.private_app.lock().clone();
        let running = self.live_running.clone();
        let events = self.events.clone();
        let live_spec = spec.to_string();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("live runtime");
            let mut executor =
                Executor::new(mode).with_max_actions_per_second(cfg.safety.max_actions_per_second);
            #[cfg(windows)]
            let target_win = only_app
                .as_deref()
                .and_then(bluemoon_core::winlist::topmost_app)
                .or_else(bluemoon_core::winlist::foreground);
            #[cfg(windows)]
            {
                if mode == Mode::Background {
                    executor = executor.with_uia();
                }
                if let Some(w) = &target_win {
                    executor.hwnd = Some(w.hwnd);
                }
            }
            #[cfg(windows)]
            let frames: Box<dyn crate::brain::FrameSource> = {
                let opts = bluemoon_capture::CaptureOptions {
                    exclude_apps: cfg.capture.exclude_apps.clone(),
                    only_app: only_app.clone(),
                    ..Default::default()
                };
                match bluemoon_capture::CaptureSession::start(opts) {
                    Ok(session) => {
                        let uia = bluemoon_uia::UiaEngine::spawn().ok();
                        let hwnd = target_win.as_ref().map(|w| w.hwnd);
                        let frames = crate::brain::LiveFrames::new(session, uia, hwnd)
                            .with_exclude_apps(cfg.capture.exclude_apps.clone())
                            .with_mask_labeled_secrets(cfg.capture.mask_labeled_secrets);
                        Box::new(if mode == Mode::Drive && only_app.is_none() {
                            frames.follow_front(cfg.capture.exclude_apps.clone())
                        } else {
                            frames
                        })
                    }
                    Err(_) => Box::new(crate::brain::NoFrames),
                }
            };
            #[cfg(not(windows))]
            let frames: Box<dyn crate::brain::FrameSource> = Box::new(crate::brain::NoFrames);
            #[cfg(windows)]
            let confirmer: Box<dyn crate::brain::Confirmer> = match &overlay {
                Some(ov) => Box::new(crate::brain::OverlayConfirmer(ov.clone())),
                None => Box::new(crate::brain::DenyAll),
            };
            #[cfg(not(windows))]
            let confirmer: Box<dyn crate::brain::Confirmer> = Box::new(crate::brain::DenyAll);

            let mut brain = crate::brain::Brain::new(
                Arc::new(bluemoon_llm::mock::MockProvider::demo()),
                Gate::new(cfg.safety.clone()),
                Some(Arc::new(HeuristicScorer)),
                executor,
                frames,
                None,
                crate::brain::BrainConfig {
                    max_seconds: 3600.0,
                    ..Default::default()
                },
                confirmer,
            )
            .with_stop(stop.clone())
            .with_steer(srx)
            .with_events(events);
            #[cfg(windows)]
            if let Some(ov) = overlay {
                brain = brain.with_overlay(ov);
            }
            if let Ok(dec) = bluemoon_llm::resolve_decider(&cfg.model.decider, &cfg) {
                brain = brain.with_decider(Arc::from(dec));
            }
            if let Ok(mic) = bluemoon_voice::MicCapture::start() {
                brain = brain.with_mic(mic);
            }
            // A tool call can take long, and the model hears nothing then.
            let _ear = crate::ear::OwnEar::start(cfg.clone(), stop);
            let _ = rt.block_on(brain.run_live(backend.as_mut()));
            running.store(false, Ordering::SeqCst);
        });
        Ok(format!("Live voice+video started ({live_spec})"))
    }

    fn stop_live(&self) -> Result<(), String> {
        if let Some(flag) = self.live_stop.lock().take() {
            flag.store(true, Ordering::SeqCst);
        }
        self.live_running.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn live_active(&self) -> bool {
        self.live_running.load(Ordering::SeqCst)
    }

    fn steer(&self, message: &str) -> Result<String, String> {
        let trimmed = message.trim();
        if trimmed.is_empty() {
            return Err("empty message".into());
        }
        if let Some(tx) = self.steer_tx.lock().as_ref() {
            if tx.send(trimmed.to_string()).is_ok() {
                return Ok(format!("Sent to active session: {trimmed}"));
            }
        }
        Err("No active task or live session to steer".into())
    }

    fn private_app(&self) -> Option<String> {
        self.private_app.lock().clone()
    }

    fn chat_history(&self) -> Vec<serde_json::Value> {
        self.chat.lock().clone()
    }

    fn clear_chat(&self) {
        self.chat.lock().clear();
    }

    fn set_private_app(&self, app: Option<String>) -> Result<Option<String>, String> {
        let clean = app.and_then(|s| {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        });
        *self.private_app.lock() = clean.clone();
        Ok(clean)
    }

    fn running_apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = bluemoon_core::winlist::list_windows()
            .into_iter()
            .map(|w| w.exe)
            .filter(|e| !e.is_empty() && !e.eq_ignore_ascii_case("bluemoon.exe"))
            .collect();
        apps.sort_by_key(|a| a.to_ascii_lowercase());
        apps.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        apps
    }

    fn current_planner(&self) -> Option<String> {
        Some(self.planner.lock().clone())
    }

    fn set_planner(&self, spec: &str) -> Result<String, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err("empty model spec".into());
        }
        // Validate provider + credentials before switching.
        bluemoon_llm::resolve_with_fallbacks(trimmed, &self.live_config())
            .map_err(|e| e.to_string())?;
        *self.planner.lock() = trimmed.to_string();
        Ok(trimmed.to_string())
    }

    fn subscribe_events(&self) -> Option<tokio::sync::broadcast::Receiver<serde_json::Value>> {
        Some(self.events.subscribe())
    }

    fn decide(&self, questions: &[DecisionQuestion]) -> Result<Vec<DecisionAnswer>, String> {
        let is_guess =
            |q: &DecisionQuestion| !matches!(q.kind.as_deref(), Some("choice" | "score"));
        if questions.iter().any(is_guess) {
            return Err(
                "I cannot answer a yes or no question here. Use bluemoon_observe and judge it."
                    .into(),
            );
        }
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

    fn diagnose(&self) -> Result<serde_json::Value, String> {
        let cfg = self.live_config();
        let checks = crate::doctor::run_checks(&cfg);
        let _ = crate::doctor::write_readiness(&cfg, &checks);
        Ok(crate::doctor::diagnostic_report(&cfg, &checks))
    }

    fn replay(&self, run_id: Option<&str>) -> Result<serde_json::Value, String> {
        let root = bluemoon_core::trace::TraceStore::default_dir();
        let target = match run_id.filter(|s| !s.trim().is_empty()) {
            Some(id) if crate::replay::is_run_name(id) => root.join(id),
            Some(_) => return Err("run_id must be a run folder name".into()),
            None => root,
        };
        let path = crate::replay::resolve_trace_path(&target)?;
        let records = crate::replay::load_records(&path)?;
        let name = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        Ok(crate::replay::timing_json(name, &records))
    }

    fn point(&self, instruction: &str) -> Result<String, String> {
        let inst = instruction.trim();
        if inst.is_empty() {
            return Err("instruction is empty".into());
        }
        let matches: Vec<String> = self
            .executor
            .lock()
            .elements
            .iter()
            .filter(|e| {
                !e.is_password
                    && e.name
                        .to_ascii_lowercase()
                        .contains(&inst.to_ascii_lowercase())
            })
            .take(5)
            .map(bluemoon_uia::tree::describe)
            .collect();
        if matches.is_empty() {
            Err("No matching control found in the current window.".into())
        } else {
            Ok(matches.join("\n"))
        }
    }

    fn cdp(&self, action: &str, args: &serde_json::Value) -> Result<serde_json::Value, String> {
        if !self.cfg.browser.cdp_enabled {
            return Err("CDP is disabled; set [browser] cdp_enabled = true".into());
        }
        let cdp_url = self.cfg.browser.cdp_url.clone();
        bluemoon_cdp::check_loopback_url(&cdp_url).map_err(|e| e.to_string())?;
        // A selector does not say what a press does, so the risk check cannot work.
        if matches!(action, "click" | "fill") {
            return Err("Use bluemoon_act. It asks before a risky press.".into());
        }
        if matches!(action, "navigate" | "scroll") && self.executor.lock().mode != Mode::Drive {
            return Err("Set the mode to drive first.".into());
        }
        let action = action.to_string();
        let args = args.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(async move {
                let targets = bluemoon_cdp::list_targets(&cdp_url)
                    .await
                    .map_err(|e| e.to_string())?;
                if action == "targets" {
                    return serde_json::to_value(targets).map_err(|e| e.to_string());
                }
                let first = targets
                    .first()
                    .ok_or_else(|| "No browser page target found.".to_string())?;
                let mut client =
                    bluemoon_cdp::CdpClient::new(&first.ws_url).map_err(|e| e.to_string())?;
                match action.as_str() {
                    "snapshot" => Ok(serde_json::json!({
                        "snapshot": client.snapshot().await.map_err(|e| e.to_string())?
                    })),
                    "navigate" => {
                        let url = args
                            .get("url")
                            .and_then(serde_json::Value::as_str)
                            .ok_or("missing url")?;
                        client.navigate(url, "").await.map_err(|e| e.to_string())
                    }
                    "scroll" => {
                        let dy = args
                            .get("dy")
                            .and_then(serde_json::Value::as_i64)
                            .unwrap_or(360) as i32;
                        client.scroll(dy).await.map_err(|e| e.to_string())
                    }
                    "extract_text" => Ok(serde_json::json!({
                        "text": client
                            .eval_readonly("document.body.innerText")
                            .await
                            .map_err(|e| e.to_string())?
                    })),
                    other => Err(format!("unknown CDP action {other}")),
                }
            })
        })
        .join()
        .map_err(|_| "CDP worker thread panicked".to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_misheard_site_leaves_the_quick_path() {
        assert!(opens_a_look_alike("open arcsiv.org"));
        for fine in ["open arxiv.org", "open notepad", "scroll down"] {
            assert!(!opens_a_look_alike(fine), "{fine}");
        }
    }

    #[test]
    fn mask_secret_rects_fails_closed_without_list() {
        let white = vec![255u8; 32 * 32 * 4];
        let jpeg = bluemoon_core::frame::encode_jpeg_bgra(32, 32, &white, 90).unwrap();
        assert!(crate::frames::mask_secret_rects(&jpeg, None, (0.0, 0.0), 1.0, 90).is_none());
        let rect = bluemoon_core::types::Rect::new(0, 0, 16, 32);
        let masked =
            crate::frames::mask_secret_rects(&jpeg, Some(&[rect]), (0.0, 0.0), 1.0, 90).unwrap();
        let (_, _, pixels) = bluemoon_core::frame::decode_jpeg_rgb(&masked).unwrap();
        assert!(pixels[(16 * 32 + 4) * 3] < 30);
    }

    #[test]
    fn secrets_are_not_remembered() {
        assert!(safe_to_remember("open my notes"));
        assert!(!safe_to_remember("sign in with password hunter2"));
        assert!(!safe_to_remember("type the OTP 4411"));
        assert!(!safe_to_remember("delete the report"));
    }

    #[test]
    fn set_mode_roundtrips() {
        let d = LocalDesktop::new(BlueMoonConfig::default());
        assert_eq!(d.set_mode("guide").unwrap(), "mode is now guide");
        assert!(d.set_mode("nope").is_err());
    }

    #[test]
    fn act_is_dry_run_by_default() {
        let d = LocalDesktop::new(BlueMoonConfig::default());
        let out = d.act(&["click 5 6".to_string()]).unwrap();
        assert!(out[0].contains("dry-run"));
    }

    #[test]
    fn act_blocks_destructive_typing() {
        let d = LocalDesktop::new(BlueMoonConfig::default());
        let out = d.act(&["type \"rm -rf /\"".to_string()]).unwrap();
        assert!(out[0].contains("blocked"), "{out:?}");
    }

    #[test]
    fn act_denies_confirm_level_actions_without_ui() {
        let d = LocalDesktop::new(BlueMoonConfig::default());
        let out = d.act(&["type \"send the email\"".to_string()]).unwrap();
        assert!(out[0].contains("confirmation"), "{out:?}");
    }

    #[test]
    fn decide_chooses_the_overlapping_option() {
        let d = LocalDesktop::new(BlueMoonConfig::default());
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
        let d = LocalDesktop::new(BlueMoonConfig::default());
        assert!(d.tasks().unwrap().is_empty());
        assert!(d.task_status(42).is_err());
    }

    #[test]
    fn run_task_with_mock_provider_finishes() {
        let d = LocalDesktop::new(BlueMoonConfig::default());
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
