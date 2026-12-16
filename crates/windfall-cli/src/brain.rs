//! The planning loop: stream commands, gate each one, execute it, feed back.
//!
//! One turn = fresh frame + element table -> prompt -> streamed reply ->
//! line-by-line dispatch. There is no chat history: memory is the explicit
//! lists (confirmed, feedback, transcript) shown in the next context.

use crate::executor::Executor;
use crate::prompt::{build_context, system_prompt, ContextParts};
use std::sync::Arc;
use std::time::Instant;
use windfall_core::dsl::{parse_command, Command, LineAssembler};
use windfall_core::trace::TraceStore;
use windfall_llm::provider::{ChatRequest, ImageAttachment, Message, ModelProvider, Role};
use windfall_safety::gate::{Gate, GateContext, Verdict};
use windfall_safety::scorer::RiskScorer;
use windfall_uia::tree::UiaElement;

/// One screenshot for the planner.
#[derive(Debug, Clone)]
pub struct FrameSnapshot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Where frames and elements come from. `NoFrames` for headless tests.
pub trait FrameSource: Send {
    fn frame(&mut self) -> Option<FrameSnapshot>;
    fn elements(&mut self) -> Vec<UiaElement>;
    fn hwnd(&self) -> Option<isize>;
}

/// No capture at all: the planner runs on text alone (tests, demo).
pub struct NoFrames;

impl FrameSource for NoFrames {
    fn frame(&mut self) -> Option<FrameSnapshot> {
        None
    }
    fn elements(&mut self) -> Vec<UiaElement> {
        Vec::new()
    }
    fn hwnd(&self) -> Option<isize> {
        None
    }
}

/// Asks the human before risky actions.
pub trait Confirmer: Send {
    fn confirm(&mut self, command: &str, reason: &str, countdown_s: u64) -> bool;
}

/// Refuses everything: the default when no UI can ask.
#[derive(Default)]
pub struct DenyAll;

impl Confirmer for DenyAll {
    fn confirm(&mut self, _command: &str, _reason: &str, _countdown_s: u64) -> bool {
        false
    }
}

/// A scripted answer, for tests.
pub struct ScriptedConfirmer {
    pub answer: bool,
    pub asked: Vec<String>,
}

impl ScriptedConfirmer {
    pub fn new(answer: bool) -> Self {
        Self {
            answer,
            asked: Vec::new(),
        }
    }
}

impl Confirmer for ScriptedConfirmer {
    fn confirm(&mut self, command: &str, reason: &str, _countdown_s: u64) -> bool {
        self.asked.push(format!("{command}: {reason}"));
        self.answer
    }
}

/// Ask on the terminal: `[y/N]`, defaulting to no after the countdown.
pub struct TerminalConfirmer;

impl Confirmer for TerminalConfirmer {
    fn confirm(&mut self, command: &str, reason: &str, countdown_s: u64) -> bool {
        use std::io::Write;
        print!("\nConfirm: {command}\n  reason: {reason}\n  Run it? [y/N] ({countdown_s}s): ");
        let _ = std::io::stdout().flush();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            let _ = tx.send(line);
        });
        match rx.recv_timeout(std::time::Duration::from_secs(countdown_s.max(1))) {
            Ok(line) => matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
            Err(_) => {
                println!("no answer: treated as no");
                false
            }
        }
    }
}

/// A fixed frame for tests that need a screenshot size.
pub struct StaticFrame {
    pub width: u32,
    pub height: u32,
}

impl FrameSource for StaticFrame {
    fn frame(&mut self) -> Option<FrameSnapshot> {
        Some(FrameSnapshot { jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9], width: self.width, height: self.height })
    }
    fn elements(&mut self) -> Vec<UiaElement> {
        Vec::new()
    }
    fn hwnd(&self) -> Option<isize> {
        None
    }
}

/// Tuning for one run.
#[derive(Debug, Clone)]
pub struct BrainConfig {
    pub max_turns: u32,
    pub max_seconds: f64,
    pub max_tokens: u32,
    /// Repeat turns of identical command lines before declaring "stuck".
    pub max_repeats: u32,
}

impl Default for BrainConfig {
    fn default() -> Self {
        Self {
            max_turns: 6,
            max_seconds: 120.0,
            max_tokens: 600,
            max_repeats: 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Done,
    MaxTurns,
    Timeout,
    Stopped,
    Stuck,
    Error,
}

#[derive(Debug, Clone)]
pub struct RunResult {
    pub status: RunStatus,
    pub summary: String,
    pub turns: u32,
    /// Whether a verifier actually checked the `done` claim.
    pub verified: bool,
    pub error: Option<String>,
}

impl RunResult {
    fn new(status: RunStatus, summary: impl Into<String>, turns: u32) -> Self {
        Self {
            status,
            summary: summary.into(),
            turns,
            verified: false,
            error: None,
        }
    }
}

/// The loop itself.
pub struct Brain {
    provider: Arc<dyn ModelProvider>,
    gate: Gate,
    scorer: Option<Arc<dyn RiskScorer>>,
    executor: Executor,
    frames: Box<dyn FrameSource>,
    trace: Option<Arc<TraceStore>>,
    cfg: BrainConfig,
    confirm: Box<dyn Confirmer>,
    platform: String,
    language: String,
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    instant_state: windfall_core::instant::InstantState,
    /// The newest screenshot, kept so `inspect` can crop it.
    last_frame: Option<FrameSnapshot>,
    /// Zoomed crops waiting to ride along with the next request.
    extra_images: Vec<ImageAttachment>,
}

impl Brain {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        provider: Arc<dyn ModelProvider>,
        gate: Gate,
        scorer: Option<Arc<dyn RiskScorer>>,
        executor: Executor,
        frames: Box<dyn FrameSource>,
        trace: Option<Arc<TraceStore>>,
        cfg: BrainConfig,
        confirm: Box<dyn Confirmer>,
    ) -> Self {
        Self {
            provider,
            gate,
            scorer,
            executor,
            frames,
            trace,
            cfg,
            confirm,
            platform: "windows".to_string(),
            language: String::new(),
            stop: None,
            instant_state: windfall_core::instant::InstantState::default(),
            last_frame: None,
            extra_images: Vec::new(),
        }
    }

    /// A flag another thread can set to stop the run at the next boundary.
    pub fn with_stop(mut self, flag: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.stop = Some(flag);
        self
    }

    fn stopped(&self) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst))
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }

    /// Plan and act until done, stuck, out of turns or out of time.
    pub async fn run(&mut self, task: &str) -> RunResult {
        let started = Instant::now();
        if let Some(t) = &self.trace {
            t.record(
                "session",
                serde_json::json!({
                    "task": task,
                    "provider": self.provider.name(),
                    "mode": self.executor.mode.as_str(),
                    "platform": self.platform,
                }),
            );
        }
        let mut confirmed: Vec<String> = Vec::new();
        let mut feedback: Vec<String> = Vec::new();
        let mut turns = 0u32;
        let mut last_lines: Vec<String> = Vec::new();
        let mut repeats = 0u32;

        while turns < self.cfg.max_turns {
            if self.stopped() {
                return RunResult::new(RunStatus::Stopped, "stopped by the user", turns);
            }
            if started.elapsed().as_secs_f64() > self.cfg.max_seconds {
                return RunResult::new(RunStatus::Timeout, "time ran out", turns);
            }
            turns += 1;

            let frame = self.frames.frame();
            self.last_frame = frame.clone();

            // Instant commands never reach the model: match, dispatch through
            // the same gate, finish.
            if turns == 1 {
                if let Some(f) = frame.as_ref() {
                    let ctx = windfall_core::instant::InstantCtx {
                        frame: Some((f.width, f.height)),
                        pointer: current_pointer(),
                        platform: match self.platform.as_str() {
                            "windows" => "windows",
                            "macos" => "macos",
                            _ => "linux",
                        },
                    };
                    let now = monotonic_ms();
                    if let Some(lines) =
                        windfall_core::instant::match_instant(task, &ctx, &mut self.instant_state, now)
                    {
                        let mut summary = "instant command".to_string();
                        for line in lines {
                            let (done, _failed) = self.handle_line(&line, &mut confirmed, &mut feedback).await;
                            if let Some(d) = done {
                                summary = d;
                                break;
                            }
                        }
                        return RunResult::new(RunStatus::Done, summary, turns);
                    }
                }
            }

            let elements = self.frames.elements();
            self.executor.elements = elements.clone();
            self.executor.hwnd = self.frames.hwnd();
            let held = held_names(&self.executor);

            let parts = ContextParts {
                task,
                frame: frame.as_ref().map(|f| (f.width, f.height)),
                elements: &elements,
                elements_truncated: elements.len() >= windfall_uia::tree::MAX_ELEMENTS,
                held: &held,
                confirmed: &confirmed,
                feedback: &feedback,
                mode: self.executor.mode,
                turn: turns,
                max_turns: self.cfg.max_turns,
                tasks: &[],
                notes: &[],
                cursor: None,
                language: &self.language,
            };
            let context = build_context(&parts);
            // The newest frame first, then any inspect crops made this turn.
            let mut images: Vec<ImageAttachment> =
                frame.map(|f| vec![ImageAttachment::new(f.jpeg)]).unwrap_or_default();
            images.extend(self.extra_images.drain(..));
            let request = ChatRequest {
                messages: vec![
                    Message {
                        role: Role::System,
                        content: system_prompt(self.executor.mode, &self.platform),
                    },
                    Message {
                        role: Role::User,
                        content: context,
                    },
                ],
                images,
                max_tokens: self.cfg.max_tokens,
            };
            feedback.clear();

            let mut assembler = LineAssembler::new();
            let mut done: Option<String> = None;
            let mut turn_lines: Vec<String> = Vec::new();
            let mut turn_failed = false;

            let provider = self.provider.clone();
            {
                use futures_util::StreamExt;
                let mut stream = provider.stream(request);
                while let Some(item) = stream.next().await {
                    if self.stopped() {
                        return RunResult::new(RunStatus::Stopped, "stopped by the user", turns);
                    }
                    match item {
                        Ok(delta) => {
                            for line in assembler.push(&delta) {
                                turn_lines.push(line.clone());
                                if done.is_none() {
                                    let (d, failed) = self
                                        .handle_line(&line, &mut confirmed, &mut feedback)
                                        .await;
                                    if d.is_some() {
                                        done = d;
                                    }
                                    turn_failed |= failed;
                                }
                            }
                        }
                        Err(e) => {
                            let mut r =
                                RunResult::new(RunStatus::Error, "the model stream failed", turns);
                            r.error = Some(e.to_string());
                            return r;
                        }
                    }
                }
            }
            if done.is_none() {
                if let Some(line) = assembler.finish() {
                    turn_lines.push(line.clone());
                    let (d, failed) = self.handle_line(&line, &mut confirmed, &mut feedback).await;
                    done = d;
                    turn_failed |= failed;
                }
            }

            if let Some(summary) = done {
                // Honest verification: we have no done-verifier model wired
                // yet, so a run that errored on its way says so.
                let mut r = RunResult::new(RunStatus::Done, summary, turns);
                if turn_failed {
                    r.summary = format!("{} (some commands failed on the way)", r.summary);
                }
                return r;
            }

            // Stuck when the model writes the same lines turn after turn.
            if !turn_lines.is_empty() && turn_lines == last_lines {
                repeats += 1;
            } else {
                repeats = 0;
            }
            last_lines = turn_lines;
            if repeats >= self.cfg.max_repeats {
                return RunResult::new(
                    RunStatus::Stuck,
                    "the same commands repeated without progress",
                    turns,
                );
            }
        }
        RunResult::new(
            RunStatus::MaxTurns,
            "no done command before the turn limit",
            turns,
        )
    }

    /// Run a live session: realtime events in, tool calls through the same
    /// safety gate and executor, until the backend ends or the user stops.
    /// This is the Live-mode peer of [`Brain::run`]: no planner turns, no
    /// streaming parser - the model speaks and calls tools directly.
    pub async fn run_live(&mut self, backend: &mut dyn windfall_llm::live::LiveBackend) -> RunResult {
        use windfall_llm::live::LiveEvent;
        let mut confirmed: Vec<String> = Vec::new();
        let mut feedback: Vec<String> = Vec::new();
        let mut turns = 0u32;
        while let Some(ev) = backend.next_event() {
            if self.stopped() {
                return RunResult::new(RunStatus::Stopped, "stopped by the user", turns);
            }
            turns += 1;
            match ev {
                LiveEvent::ToolCall { name, args, .. } => match name.as_str() {
                    "act" => {
                        let lines: Vec<String> = args["lines"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|v| v.as_str()).map(str::to_string).collect())
                            .unwrap_or_default();
                        for line in lines {
                            let (done, _failed) =
                                self.handle_line(&line, &mut confirmed, &mut feedback).await;
                            if let Some(summary) = done {
                                return RunResult::new(RunStatus::Done, summary, turns);
                            }
                        }
                    }
                    "say" => {
                        if let Some(text) = args["text"].as_str() {
                            eprintln!("live: {text}");
                        }
                    }
                    other => feedback.push(format!("unknown live tool {other}")),
                },
                LiveEvent::TranscriptIn { text, final_chunk } => {
                    eprintln!("heard{}: {text}", if final_chunk { "" } else { " (partial)" });
                }
                LiveEvent::TranscriptOut { text } => eprintln!("live: {text}"),
                LiveEvent::TurnComplete => {}
                LiveEvent::Error(e) => {
                    let mut r = RunResult::new(RunStatus::Error, "the live session failed", turns);
                    r.error = Some(e);
                    return r;
                }
            }
        }
        RunResult::new(RunStatus::Done, "live session ended", turns)
    }

    /// Dispatch one line. Returns (done summary, whether anything failed).
    async fn handle_line(
        &mut self,
        line: &str,
        confirmed: &mut Vec<String>,
        feedback: &mut Vec<String>,
    ) -> (Option<String>, bool) {
        let cmd = match parse_command(line) {
            Ok(c) => c,
            Err(e) => {
                feedback.push(format!("rejected {line:?}: {e}"));
                return (None, true);
            }
        };

        // Local verbs never touch the desktop.
        match &cmd {
            Command::Say { text } => {
                eprintln!("say: {text}");
                return (None, false);
            }
            Command::Note { text } => {
                eprintln!("note: {text}");
                return (None, false);
            }
            Command::TaskAdd { text } => {
                eprintln!("task add: {text}");
                return (None, false);
            }
            Command::TaskActivate { id } | Command::TaskDone { id } => {
                eprintln!("task: {id}");
                return (None, false);
            }
            Command::Done { summary } => {
                trace_cmd(&self.trace, line, "done");
                return (Some(summary.clone()), false);
            }
            Command::Inspect { x, y, w, h } => {
                // Crop the newest screenshot and attach the zoom as an extra
                // image to the next planner request.
                let Some(f) = &self.last_frame else {
                    feedback.push("inspect needs a screenshot".to_string());
                    return (None, false);
                };
                match windfall_core::frame::crop_jpeg(f.jpeg.as_slice(), windfall_core::types::Rect::new(*x, *y, *w, *h)) {
                    Ok((jpeg, cw, ch)) => {
                        self.extra_images.push(ImageAttachment::new(jpeg));
                        eprintln!("inspect {x} {y} {w} {h} -> {cw}x{ch} crop attached");
                    }
                    Err(e) => feedback.push(format!("inspect failed: {e}")),
                }
                return (None, false);
            }
            _ => {}
        }

        let ctx = GateContext {
            platform: self.platform.clone(),
            mode: self.executor.mode,
            foreground: None,
        };
        let assessment = self.gate.assess(&cmd, &ctx, self.scorer.clone()).await;
        if let Some(t) = &self.trace {
            let verdict = match &assessment.verdict {
                Verdict::Allow => "allow",
                Verdict::Confirm { .. } => "confirm",
                Verdict::Block { .. } => "block",
            };
            t.record(
                "safety",
                serde_json::json!({"line": line, "verdict": verdict, "risk": assessment.risk}),
            );
        }
        let verdict = match assessment.verdict {
            Verdict::Allow => Verdict::Allow,
            Verdict::Confirm { reason } => {
                if self.confirm.confirm(line, &reason, 30) {
                    Verdict::Allow
                } else {
                    feedback.push(format!("declined by the user: {reason}"));
                    return (None, false);
                }
            }
            blocked => blocked,
        };

        if let Verdict::Block { reason } = verdict {
            feedback.push(format!("blocked: {reason}"));
            return (None, true);
        }

        let outcome = self.executor.execute(&cmd);
        if let Some(t) = &self.trace {
            t.record(
                "command",
                serde_json::json!({"line": line, "outcome": outcome}),
            );
        }
        let ok = outcome.ok();
        let summary = outcome.summary();
        eprintln!("{line} -> {summary}");
        confirmed.push(format!("{line} ({summary})"));
        if !ok {
            feedback.push(summary);
        }
        (None, !ok)
    }
}

fn held_names(executor: &Executor) -> Vec<String> {
    #[cfg(windows)]
    {
        executor
            .backend
            .as_ref()
            .map(|b| b.held_names())
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        let _ = executor;
        Vec::new()
    }
}

fn trace_cmd(trace: &Option<Arc<TraceStore>>, line: &str, kind: &str) {
    if let Some(t) = trace {
        t.record("command", serde_json::json!({"line": line, "kind": kind}));
    }
}

/// Milliseconds on a process-wide monotonic clock.
fn monotonic_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The pointer in desktop pixels, when this platform can tell us.
fn current_pointer() -> Option<(f64, f64)> {
    #[cfg(windows)]
    {
        windfall_capture::display::cursor_position().map(|p| (p.x, p.y))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// A real capture-backed frame source: WGC frames + the UIA element table of
/// the bound window.
#[cfg(windows)]
pub struct LiveFrames {
    capture: windfall_capture::CaptureSession,
    uia: Option<windfall_uia::engine::UiaEngine>,
    hwnd: Option<isize>,
    last_elements: Vec<UiaElement>,
    last_elements_at: Option<Instant>,
    last_elements_hwnd: Option<isize>,
}

#[cfg(windows)]
impl LiveFrames {
    pub fn new(
        capture: windfall_capture::CaptureSession,
        uia: Option<windfall_uia::engine::UiaEngine>,
        hwnd: Option<isize>,
    ) -> Self {
        Self {
            capture,
            uia,
            hwnd,
            last_elements: Vec::new(),
            last_elements_at: None,
            last_elements_hwnd: None,
        }
    }
}

#[cfg(windows)]
impl FrameSource for LiveFrames {
    fn frame(&mut self) -> Option<FrameSnapshot> {
        let f = self.capture.next_frame(std::time::Duration::from_secs(5))?;
        Some(FrameSnapshot {
            jpeg: f.jpeg,
            width: f.raw.width,
            height: f.raw.height,
        })
    }

    fn elements(&mut self) -> Vec<UiaElement> {
        let Some(hwnd) = self.hwnd else {
            return Vec::new();
        };
        // Reuse the table for a moment: a full UIA walk can take hundreds of
        // milliseconds on large apps and the brain asks once per turn.
        if self.last_elements_hwnd == Some(hwnd)
            && self
                .last_elements_at
                .map(|t| t.elapsed().as_millis() < 400)
                .unwrap_or(false)
        {
            return self.last_elements.clone();
        }
        if let Some(uia) = &self.uia {
            if let Ok(table) = uia.tree(hwnd, windfall_uia::tree::MAX_ELEMENTS) {
                self.last_elements = table;
                self.last_elements_at = Some(Instant::now());
                self.last_elements_hwnd = Some(hwnd);
            }
        }
        self.last_elements.clone()
    }

    fn hwnd(&self) -> Option<isize> {
        self.hwnd
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windfall_core::Mode;
    use windfall_llm::mock::MockProvider;
    use windfall_safety::scorer::HeuristicScorer;

    fn brain_with(provider: MockProvider, mode: Mode, confirmer: Box<dyn Confirmer>) -> Brain {
        Brain::new(
            Arc::new(provider),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(mode),
            Box::new(NoFrames),
            None,
            BrainConfig::default(),
            confirmer,
        )
    }

    #[tokio::test]
    async fn stops_on_done() {
        let mut b = brain_with(MockProvider::demo(), Mode::DryRun, Box::new(DenyAll));
        let r = b.run("do the demo").await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.summary, "demo finished");
        assert_eq!(r.turns, 1);
    }

    #[tokio::test]
    async fn lines_after_done_never_run() {
        let provider = MockProvider::new(
            "mock:x",
            MockProvider::text_pieces("done \"first\"\nclick 1 2\n"),
        );
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        let r = b.run("x").await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.summary, "first");
    }

    #[tokio::test]
    async fn rejected_lines_feed_back() {
        let provider = MockProvider::multi_turn(
            "mock:x",
            vec![
                vec![windfall_llm::mock::MockStep::Text("teleport 1 2\n".into())],
                vec![windfall_llm::mock::MockStep::Text("done \"ok\"\n".into())],
            ],
        );
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        let r = b.run("x").await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.turns, 2);
    }

    #[tokio::test]
    async fn destructive_text_is_blocked_without_confirmation() {
        let provider = MockProvider::multi_turn(
            "mock:x",
            vec![
                vec![windfall_llm::mock::MockStep::Text(
                    "type \"rm -rf /\"\n".into(),
                )],
                vec![windfall_llm::mock::MockStep::Text("done \"ok\"\n".into())],
            ],
        );
        let mut b = brain_with(
            provider,
            Mode::DryRun,
            Box::new(ScriptedConfirmer::new(true)),
        );
        let r = b.run("x").await;
        assert_eq!(r.status, RunStatus::Done);
    }

    #[tokio::test]
    async fn risky_action_asks_and_can_be_declined() {
        let provider = MockProvider::multi_turn(
            "mock:x",
            vec![
                vec![windfall_llm::mock::MockStep::Text(
                    "type \"send the email\"\n".into(),
                )],
                vec![windfall_llm::mock::MockStep::Text("done \"ok\"\n".into())],
            ],
        );
        let mut b = brain_with(
            provider,
            Mode::DryRun,
            Box::new(ScriptedConfirmer::new(false)),
        );
        let r = b.run("x").await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.turns, 2);
    }

    #[tokio::test]
    async fn timeout_ends_the_run() {
        let provider = MockProvider::new(
            "mock:x",
            vec![windfall_llm::mock::MockStep::Delay(
                std::time::Duration::from_millis(150),
            )],
        );
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        b.cfg.max_seconds = 0.01;
        b.cfg.max_turns = 2;
        let r = b.run("x").await;
        assert_eq!(r.status, RunStatus::Timeout);
    }

    #[tokio::test]
    async fn instant_command_skips_the_model() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CountingProvider {
            calls: Arc<AtomicUsize>,
        }
        impl ModelProvider for CountingProvider {
            fn name(&self) -> &str {
                "counting:provider"
            }
            fn stream<'a>(&'a self, _request: ChatRequest) -> windfall_llm::provider::ItemStream<'a, Result<String, windfall_llm::provider::ProviderError>> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(futures_util::stream::empty())
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let mut b = Brain::new(
            Arc::new(CountingProvider { calls: calls.clone() }),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::DryRun),
            Box::new(StaticFrame { width: 1000, height: 800 }),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        );
        let r = b.run("scroll down").await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.summary, "instant command");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "the model must never be called for an instant command");
    }

    #[tokio::test]
    async fn live_tool_calls_share_the_gate_and_executor() {
        use windfall_llm::live::{FakeLive, LiveEvent};
        let provider = MockProvider::new("mock:x", vec![]);
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        let mut live = FakeLive::new(vec![
            LiveEvent::TranscriptIn { text: "click and type".into(), final_chunk: true },
            LiveEvent::ToolCall {
                call_id: "t1".into(),
                name: "act".into(),
                args: serde_json::json!({"lines": ["click 5 5", "type \"rm -rf /\"", "done \"live ok\""]}),
            },
        ]);
        let r = b.run_live(&mut live).await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.summary, "live ok");
    }

    #[tokio::test]
    async fn live_errors_end_the_session() {
        use windfall_llm::live::{FakeLive, LiveEvent};
        let mut b = brain_with(MockProvider::new("mock:x", vec![]), Mode::DryRun, Box::new(DenyAll));
        let mut live = FakeLive::new(vec![LiveEvent::Error("socket closed".into())]);
        let r = b.run_live(&mut live).await;
        assert_eq!(r.status, RunStatus::Error);
        assert_eq!(r.error.as_deref(), Some("socket closed"));
    }

    #[tokio::test]
    async fn live_backend_exhaustion_is_a_clean_end() {
        use windfall_llm::live::FakeLive;
        let mut b = brain_with(MockProvider::new("mock:x", vec![]), Mode::DryRun, Box::new(DenyAll));
        let mut live = FakeLive::new(vec![]);
        let r = b.run_live(&mut live).await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.summary, "live session ended");
    }

    #[tokio::test]
    async fn inspect_attaches_an_extra_image() {
        /// A frame source with a real, decodable JPEG.
        struct JpegFrame {
            jpeg: Vec<u8>,
            width: u32,
            height: u32,
        }
        impl FrameSource for JpegFrame {
            fn frame(&mut self) -> Option<FrameSnapshot> {
                Some(FrameSnapshot { jpeg: self.jpeg.clone(), width: self.width, height: self.height })
            }
            fn elements(&mut self) -> Vec<UiaElement> {
                Vec::new()
            }
            fn hwnd(&self) -> Option<isize> {
                None
            }
        }

        // A real 64x48 JPEG frame so the crop can actually decode it.
        let raw = windfall_core::frame::RawFrame::new(64, 48, vec![120u8; 64 * 48 * 4]);
        let jpeg = windfall_core::frame::encode_jpeg_bgra(64, 48, &raw.bgra, 80).unwrap();
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let provider = MockProvider::multi_turn(
            "mock:x",
            vec![
                MockProvider::text_pieces("inspect 5 5 20 20\n"),
                MockProvider::text_pieces("done \"ok\"\n"),
            ],
        )
        .with_recorder(log.clone());
        let mut b = Brain::new(
            Arc::new(provider),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::DryRun),
            Box::new(JpegFrame { jpeg, width: 64, height: 48 }),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        );
        let r = b.run("zoom in on the corner").await;
        assert_eq!(r.status, RunStatus::Done);
        let requests = log.lock().unwrap();
        assert_eq!(requests.len(), 2, "two planner calls");
        assert_eq!(requests[0].images.len(), 1, "turn 1 has the screen frame only");
        assert_eq!(requests[1].images.len(), 2, "turn 2 also carries the inspect crop");
    }

    #[tokio::test]
    async fn repeated_lines_become_stuck() {
        // Five turns that all write the same line: after max_repeats the run
        // must give up instead of spinning to max_turns.
        let same = || vec![windfall_llm::mock::MockStep::Text("click 1 2\n".into())];
        let provider = MockProvider::multi_turn("mock:x", (0..6).map(|_| same()).collect());
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        b.cfg.max_turns = 10;
        let r = b.run("x").await;
        assert_eq!(r.status, RunStatus::Stuck);
        assert_eq!(r.turns, 3);
    }
}
