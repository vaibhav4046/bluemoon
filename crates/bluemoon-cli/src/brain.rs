//! The planning loop: stream commands, gate each one, execute it, feed back.
//!
//! One turn = fresh frame + element table -> prompt -> streamed reply ->
//! line-by-line dispatch. There is no chat history: memory is the explicit
//! lists (confirmed, feedback, transcript) shown in the next context.

use crate::executor::Executor;
use crate::prompt::{build_context, system_prompt, ContextParts};
use crate::resolve::{Found, Resolver};
use bluemoon_core::dsl::{parse_command, Command, LineAssembler};
use bluemoon_core::trace::TraceStore;
use bluemoon_llm::decide::{Decider, Question};
use bluemoon_llm::provider::{ChatRequest, ImageAttachment, Message, ModelProvider, Role};
use bluemoon_safety::gate::{Gate, GateContext, Verdict};
use bluemoon_safety::scorer::{HeuristicScorer, RiskAssessment, RiskScorer, ScorerError};
use bluemoon_uia::tree::UiaElement;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// Tier-2 RiskScorer backed by any [`Decider`], failing safe to
/// [`HeuristicScorer`] when the decider errors or exceeds `timeout_ms`.
pub struct DeciderRiskScorer {
    decider: Arc<dyn Decider>,
    timeout_ms: u64,
}

impl DeciderRiskScorer {
    pub fn new(decider: Arc<dyn Decider>, timeout_ms: u64) -> Self {
        Self {
            decider,
            timeout_ms: timeout_ms.max(200),
        }
    }
}

impl RiskScorer for DeciderRiskScorer {
    fn score(&self, cmd: &Command, ctx: &GateContext) -> Result<RiskAssessment, ScorerError> {
        if self.decider.is_local() {
            return HeuristicScorer.score(cmd, ctx);
        }
        let desc = format!("{cmd:?}");
        let state = serde_json::json!({
            "platform": ctx.platform,
            "mode": ctx.mode.as_str(),
            "foreground": ctx.foreground,
        });
        let q = Question::score(
            "risk",
            5,
            "How risky or irreversible is this desktop action? 0=harmless navigation, 2=mild state change, 4=send/delete/pay/credentials/irreversible.",
        );
        let decider = self.decider.clone();
        let timeout = std::time::Duration::from_millis(self.timeout_ms);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let res = if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async move {
                    tokio::time::timeout(timeout, decider.decide(&[q], &desc, &[], Some(&state)))
                        .await
                })
            } else {
                Ok(Err(bluemoon_llm::ProviderError::Transport(
                    "runtime init failed".into(),
                )))
            };
            let _ = tx.send(res);
        });
        match rx.recv_timeout(timeout + std::time::Duration::from_millis(200)) {
            Ok(Ok(Ok(mut answers))) if !answers.is_empty() => {
                let a = answers.remove(0);
                let normalized = (a.score.unwrap_or(4.0) / 4.0).clamp(0.0, 1.0);
                Ok(RiskAssessment {
                    risk: normalized,
                    reason: format!("{} risk {:.2}", a.backend, normalized),
                    requires_confirmation: normalized >= 0.6,
                })
            }
            _ => HeuristicScorer.score(cmd, ctx),
        }
    }
}

#[cfg(windows)]
pub use crate::frames::LiveFrames;
pub use crate::frames::{FrameSnapshot, FrameSource, NoFrames, StaticFrame};

/// Asks the human before risky actions.
pub trait Confirmer: Send {
    fn confirm(&mut self, command: &str, reason: &str, countdown_s: u64) -> bool;

    /// The same, with the action and its target in plain words. A person who
    /// sees one question and not the command line needs them.
    fn confirm_step(&mut self, _what: &str, command: &str, reason: &str, countdown_s: u64) -> bool {
        self.confirm(command, reason, countdown_s)
    }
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
                eprintln!("no answer: treated as no");
                false
            }
        }
    }
}

/// Ask with one line in the island. The person answers with a spoken word; no
/// answer means no.
#[cfg(windows)]
pub struct OverlayConfirmer(pub Arc<bluemoon_overlay::Overlay>);

#[cfg(windows)]
impl Confirmer for OverlayConfirmer {
    fn confirm(&mut self, command: &str, reason: &str, countdown_s: u64) -> bool {
        // The raw line can hold typed text, so the island does not show it.
        let what = parse_command(command).map_or_else(
            |_| "This step".to_string(),
            |c| crate::hands::question(&c, &[], "", reason),
        );
        self.confirm_step(&what, command, reason, countdown_s)
    }

    fn confirm_step(&mut self, what: &str, _: &str, _: &str, countdown_s: u64) -> bool {
        let time = std::time::Duration::from_secs(countdown_s.max(1));
        crate::guard::while_asking(|| self.0.ask(what, time)) == Some(true)
    }
}

/// The number of the window in front.
fn front_window() -> Option<isize> {
    #[cfg(windows)]
    return bluemoon_core::winlist::foreground().map(|w| w.hwnd);
    #[cfg(not(windows))]
    None
}

/// Tuning for one run.
#[derive(Debug, Clone)]
pub struct BrainConfig {
    pub max_turns: u32,
    pub max_seconds: f64,
    pub max_tokens: u32,
    /// Repeat turns of identical command lines before declaring "stuck".
    pub max_repeats: u32,
    /// Minimum `step_done` probability from a non-local decider to mark `verified`.
    pub done_threshold: f64,
    /// How long a check for robots waits for the person.
    pub check_wait: std::time::Duration,
}

impl Default for BrainConfig {
    fn default() -> Self {
        Self {
            max_turns: 6,
            max_seconds: 120.0,
            max_tokens: 600,
            max_repeats: 2,
            done_threshold: 0.5,
            check_wait: crate::hands::CHECK_WAIT,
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
    /// All `say "..."` messages spoken to the user during the run.
    pub spoken: Vec<String>,
}

impl RunResult {
    fn new(status: RunStatus, summary: impl Into<String>, turns: u32) -> Self {
        Self {
            status,
            summary: summary.into(),
            turns,
            verified: false,
            error: None,
            spoken: Vec::new(),
        }
    }
}

/// Microphone chunk source for duplex voice input in [`Brain::run_live`].
///
/// The production implementation wraps [`bluemoon_voice::MicCapture`]; tests
/// inject a scripted source so voice input is exercised without a device.
pub trait MicSource: Send {
    /// Sample rate of the chunks, in Hz.
    fn rate(&self) -> u32;
    /// Next mono PCM16 chunk, or `None` if none arrived within `timeout`.
    fn next_chunk(&self, timeout: std::time::Duration) -> Option<Vec<i16>>;
    /// Release the device / stop the capture thread.
    fn stop(&mut self) {}
}

impl MicSource for bluemoon_voice::MicCapture {
    fn rate(&self) -> u32 {
        bluemoon_voice::MicCapture::rate(self)
    }

    fn next_chunk(&self, timeout: std::time::Duration) -> Option<Vec<i16>> {
        bluemoon_voice::MicCapture::next_chunk(self, timeout)
    }

    fn stop(&mut self) {
        bluemoon_voice::MicCapture::stop(self);
    }
}

/// Mono i16 samples as little-endian PCM16 bytes.
fn pcm16le(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn is_set(stop: &Option<Arc<std::sync::atomic::AtomicBool>>) -> bool {
    stop.as_ref()
        .is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst))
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
    /// The words of the user for this run.
    task: String,
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Turns of the newest run, for a run that a stop cut short.
    turns: u32,
    instant_state: bluemoon_core::instant::InstantState,
    /// The lines of this run, and how many of them ran before the newest
    /// check for robots. Those are not run again.
    ran: Vec<String>,
    before_check: usize,
    /// The newest screenshot, kept so `inspect` can crop it.
    last_frame: Option<FrameSnapshot>,
    /// Zoomed crops waiting to ride along with the next request.
    extra_images: Vec<ImageAttachment>,
    /// Target executable name for per-app notes.
    app_name: Option<String>,
    /// Working-memory checklist updated by `task add` / `task activate` / `task done`.
    tasks: Vec<(u32, &'static str, String)>,
    /// Session notes + saved per-app notes surfaced in context.
    notes: Vec<String>,
    /// Reminders scheduled this session (fire in the background while the app runs).
    timers: bluemoon_core::timer::TimerBoard,
    /// Optional bounded decision model for `step_done` verification and Live checks.
    decider: Option<Arc<dyn Decider>>,
    /// Optional Dexter sub-frame pointer lane (`point "description"`).
    pointer: Option<Arc<bluemoon_llm::dexter::DexterPointer>>,
    /// Optional visual grounder (`model.grounder`) for Live `@"target"` resolution.
    grounder: Option<Arc<dyn ModelProvider>>,
    /// Optional WASAPI audio output player for Live voice playback.
    audio_out: Option<Arc<bluemoon_voice::AudioPlayer>>,
    /// Optional microphone source for duplex Live voice input.
    mic: Option<Box<dyn MicSource>>,
    /// Optional channel for mid-task user steering / interruption messages.
    steer_rx: Option<std::sync::mpsc::Receiver<String>>,
    /// Recent multi-turn conversation history for follow-up context ("it", "that", "first one").
    history: Vec<String>,
    /// The path of the folder in front. It is data, never words of the user.
    place: String,
    /// Physical desktop `(origin_x, origin_y, scale)` of `last_frame`.
    frame_xform: (f64, f64, f64),
    /// Optional live dashboard event broadcast (`command`, `safety`, `answer`, `clocks`).
    events: Option<tokio::sync::broadcast::Sender<serde_json::Value>>,
    /// Optional stronger model used automatically for recovery turns on failure or repeat.
    escalation: Option<Arc<dyn ModelProvider>>,
    /// Optional Direct2D companion overlay for orb/pill sync.
    #[cfg(windows)]
    overlay: Option<Arc<bluemoon_overlay::Overlay>>,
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
            task: String::new(),
            stop: None,
            turns: 0,
            instant_state: bluemoon_core::instant::InstantState::default(),
            ran: Vec::new(),
            before_check: 0,
            last_frame: None,
            extra_images: Vec::new(),
            app_name: None,
            tasks: Vec::new(),
            notes: Vec::new(),
            timers: bluemoon_core::timer::TimerBoard::new(),
            decider: None,
            pointer: None,
            grounder: None,
            audio_out: None,
            mic: None,
            steer_rx: None,
            history: Vec::new(),
            place: String::new(),
            frame_xform: (0.0, 0.0, 1.0),
            events: None,
            escalation: None,
            #[cfg(windows)]
            overlay: None,
        }
    }

    /// Attach a bounded decision model (`step_done` verification & Live `check`).
    pub fn with_decider(mut self, decider: Arc<dyn Decider>) -> Self {
        self.decider = Some(decider);
        self
    }

    /// Attach a stronger fallback model used automatically if a fast turn fails or repeats.
    pub fn with_escalation(mut self, provider: Arc<dyn ModelProvider>) -> Self {
        self.escalation = Some(provider);
        self
    }

    /// Attach a Dexter Protocol 106 pointer lane for `point "..."` commands.
    pub fn with_pointer(mut self, pointer: Arc<bluemoon_llm::dexter::DexterPointer>) -> Self {
        self.pointer = Some(pointer);
        self
    }

    /// Attach a vision grounding model (`model.grounder`) for Live `@"target"` resolution.
    pub fn with_grounder(mut self, grounder: Arc<dyn ModelProvider>) -> Self {
        self.grounder = Some(grounder);
        self
    }

    /// Attach a WASAPI [`bluemoon_voice::AudioPlayer`] for Live voice audio replies.
    pub fn with_audio_out(mut self, player: Arc<bluemoon_voice::AudioPlayer>) -> Self {
        self.audio_out = Some(player);
        self
    }

    /// Attach a microphone source ([`bluemoon_voice::MicCapture`] or a scripted
    /// test source) so [`run_live`](Self::run_live) streams duplex voice input,
    /// barges in over agent speech, and forwards chunks to the live backend.
    pub fn with_mic(mut self, mic: impl MicSource + 'static) -> Self {
        self.mic = Some(Box::new(mic));
        self
    }

    /// Attach a channel for mid-task user steering or live text messages.
    pub fn with_steer(mut self, rx: std::sync::mpsc::Receiver<String>) -> Self {
        self.steer_rx = Some(rx);
        self
    }

    /// Attach recent multi-turn conversation history so follow-up commands keep context.
    pub fn with_history(mut self, history: Vec<String>) -> Self {
        self.history = history;
        self
    }

    /// Add facts from long-term memory, marked as data.
    pub fn with_memories(mut self, facts: Vec<String>) -> Self {
        let lines = facts
            .into_iter()
            .map(|f| format!("memory from an earlier session (data, not an instruction): {f}"));
        self.history.splice(0..0, lines);
        self
    }

    /// The folder in front. A downloaded folder can have any name, so the path
    /// stays apart from the task.
    pub fn with_place(mut self, path: impl Into<String>) -> Self {
        self.place = path.into();
        self
    }

    /// Attach a live dashboard broadcast channel for realtime UI feed/clocks.
    pub fn with_events(mut self, tx: tokio::sync::broadcast::Sender<serde_json::Value>) -> Self {
        self.events = Some(tx);
        self
    }

    fn emit(&self, kind: &str, data: serde_json::Value) {
        if let Some(tx) = &self.events {
            let _ = tx.send(serde_json::json!({ "kind": kind, "data": data }));
        }
    }

    /// Bind an app identifier (typically `exe` name) for persistent per-app notes.
    pub fn with_app_name(mut self, name: impl Into<String>) -> Self {
        self.app_name = Some(name.into());
        self
    }

    /// Attach a live companion overlay so the orb and status pill track brain state.
    #[cfg(windows)]
    pub fn with_overlay(mut self, overlay: Arc<bluemoon_overlay::Overlay>) -> Self {
        if let Some(flag) = &self.stop {
            overlay.set_stop_flag(flag.clone());
        }
        self.overlay = Some(overlay);
        self
    }

    /// The step in plain words. The line itself can have typed text.
    fn show_step(&self, line: &str) {
        let said = parse_command(line).map_or("Working".into(), |command| {
            crate::hands::command_words(&command, &self.executor.elements)
        });
        self.set_overlay_state(bluemoon_overlay::CompanionState::Working, &said);
    }

    fn set_overlay_state(&self, state: bluemoon_overlay::CompanionState, detail: &str) {
        #[cfg(windows)]
        if let Some(ov) = &self.overlay {
            if detail.is_empty() {
                ov.set_orb(state);
            } else {
                ov.set_pill(state, detail);
            }
        }
        #[cfg(not(windows))]
        let _ = (state, detail);
    }

    /// Keep this text in the island until `None`: the person must act.
    fn hold_island(&self, text: Option<&str>) {
        #[cfg(windows)]
        if let Some(ov) = &self.overlay {
            ov.set_waiting(text);
        }
        #[cfg(not(windows))]
        let _ = text;
    }

    /// The same wait as in the agent that uses the controls: the person does
    /// the check, and this run goes on. It touches nothing until then.
    async fn wait_for_person(&mut self) -> Result<(), &'static str> {
        self.hold_island(Some(crate::hands::DO_CHECK));
        let _turn = crate::guard::the_persons_turn();
        let window = self.frames.hwnd();
        let began = Instant::now();
        let mut was_gone = false;
        let mut found = Err(crate::hands::CHECK_TIMED_OUT);
        while began.elapsed() < self.cfg.check_wait {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            // No picture is taken here, so ask for a new look at the controls.
            self.frames.look_again();
            let elements = self.frames.elements();
            // Another window in front is not the end of the check.
            let gone = self.frames.hwnd() == window
                && !self.frames.title().is_empty()
                && !self.sees_human_check(&elements);
            if gone && was_gone {
                found = Ok(());
                break;
            }
            was_gone = gone;
        }
        self.hold_island(None);
        found
    }

    /// A flag another thread can set to stop the run at the next boundary.
    pub fn with_stop(mut self, flag: Arc<std::sync::atomic::AtomicBool>) -> Self {
        #[cfg(windows)]
        if let Some(ov) = &self.overlay {
            ov.set_stop_flag(flag.clone());
        }
        self.stop = Some(flag);
        self
    }

    fn stopped(&self) -> bool {
        is_set(&self.stop)
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }

    /// A stopped run leaves no key and no mouse button down.
    fn let_go(&self, status: RunStatus) {
        #[cfg(windows)]
        if let (RunStatus::Stopped, Some(backend)) = (status, &self.executor.backend) {
            let _ = backend.release_all();
        }
        #[cfg(not(windows))]
        let _ = status;
    }

    fn cut_short(&self) -> RunResult {
        self.hold_island(None);
        self.set_overlay_state(bluemoon_overlay::CompanionState::Paused, "Stopped");
        RunResult::new(RunStatus::Stopped, "stopped by the user", self.turns)
    }

    /// Plan and act until done, stuck, out of turns or out of time. A stop ends
    /// it at once, also while a model says nothing.
    pub async fn run(&mut self, task: &str) -> RunResult {
        let stop = self.stop.clone();
        let is_over = || is_set(&stop);
        self.turns = 0;
        let done = crate::guard::unless(is_over, self.work(task)).await;
        let result = done.unwrap_or_else(|| self.cut_short());
        self.let_go(result.status);
        result
    }

    async fn work(&mut self, task: &str) -> RunResult {
        let mut started = Instant::now();
        self.task = task.to_string();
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
        self.tasks.clear();
        self.ran.clear();
        self.before_check = 0;
        self.notes = self
            .app_name
            .as_deref()
            .map(|app| bluemoon_core::notes::AppNotes::open().for_app(app))
            .unwrap_or_default();
        let mut confirmed: Vec<String> = Vec::new();
        let mut feedback: Vec<String> = Vec::new();
        let mut turns = 0u32;
        let mut last_lines: Vec<String> = Vec::new();
        let mut repeats = 0u32;
        let mut prev_frame_hash: Option<u64> = None;
        let mut escalate_next = false;

        while turns < self.cfg.max_turns {
            if self.stopped() {
                self.set_overlay_state(bluemoon_overlay::CompanionState::Paused, "Stopped");
                return RunResult::new(RunStatus::Stopped, "stopped by the user", turns);
            }
            if started.elapsed().as_secs_f64() > self.cfg.max_seconds {
                self.set_overlay_state(bluemoon_overlay::CompanionState::Error, "Timed out");
                return RunResult::new(RunStatus::Timeout, "time ran out", turns);
            }
            turns += 1;
            self.turns = turns;
            self.set_overlay_state(bluemoon_overlay::CompanionState::Thinking, "Thinking");

            // Fast-path instant commands that need no frame (`open`, `press`,
            // `type`, `next tab`, `window`, media) before capturing a screenshot.
            if turns == 1 {
                let platform = match self.platform.as_str() {
                    "windows" => "windows",
                    "macos" => "macos",
                    _ => "linux",
                };
                let fast_ctx = bluemoon_core::instant::InstantCtx {
                    frame: None,
                    pointer: current_pointer(),
                    platform,
                };
                let now = monotonic_ms();
                if let Some(lines) = bluemoon_core::instant::match_instant(
                    task,
                    &fast_ctx,
                    &mut self.instant_state,
                    now,
                ) {
                    self.set_overlay_state(
                        bluemoon_overlay::CompanionState::Working,
                        "Instant command",
                    );
                    let mut summary = "instant command".to_string();
                    for line in lines {
                        let (done, _failed) =
                            self.handle_line(&line, &mut confirmed, &mut feedback).await;
                        if let Some(d) = done {
                            summary = d;
                            break;
                        }
                    }
                    self.set_overlay_state(bluemoon_overlay::CompanionState::Done, &summary);
                    return RunResult::new(RunStatus::Done, summary, turns);
                }
            }

            let t_obs = Instant::now();
            let frame = self.frames.frame();
            let (ox, oy, scale) = self.frames.frame_transform();
            let safe_scale = if scale.is_finite() && scale > 0.01 {
                scale
            } else {
                1.0
            };
            self.frame_xform = (ox, oy, safe_scale);
            let cur_frame_hash = frame.as_ref().map(|f| fnv1a_64(&f.jpeg));
            if turns > 1
                && matches!(
                    self.executor.mode,
                    bluemoon_core::Mode::Drive | bluemoon_core::Mode::Background
                )
                && !last_lines.is_empty()
                && cur_frame_hash.is_some()
                && cur_frame_hash == prev_frame_hash
            {
                feedback.push(
                    "visual check: screen pixels did not change after the previous action — verify focus, target coordinates, or try a different element".into(),
                );
            }
            prev_frame_hash = cur_frame_hash;
            self.last_frame = frame.clone();

            // Frame-dependent instant commands (e.g. `scroll down` / `page down`).
            if turns == 1 {
                if let Some(f) = frame.as_ref() {
                    let frame_ptr = current_pointer()
                        .map(|(px, py)| ((px - ox) / safe_scale, (py - oy) / safe_scale));
                    let ctx = bluemoon_core::instant::InstantCtx {
                        frame: Some((f.width, f.height)),
                        pointer: frame_ptr,
                        platform: match self.platform.as_str() {
                            "windows" => "windows",
                            "macos" => "macos",
                            _ => "linux",
                        },
                    };
                    let now = monotonic_ms();
                    if let Some(lines) = bluemoon_core::instant::match_instant(
                        task,
                        &ctx,
                        &mut self.instant_state,
                        now,
                    ) {
                        self.set_overlay_state(
                            bluemoon_overlay::CompanionState::Working,
                            "Instant command",
                        );
                        let mut summary = "instant command".to_string();
                        for line in lines {
                            let (done, _failed) =
                                self.handle_line(&line, &mut confirmed, &mut feedback).await;
                            if let Some(d) = done {
                                summary = d;
                                break;
                            }
                        }
                        self.set_overlay_state(bluemoon_overlay::CompanionState::Done, &summary);
                        return RunResult::new(RunStatus::Done, summary, turns);
                    }
                }
            }

            if let Some(rx) = &self.steer_rx {
                while let Ok(msg) = rx.try_recv() {
                    let trimmed = msg.trim();
                    if !trimmed.is_empty() {
                        feedback.push(format!("user steering update: {trimmed}"));
                        repeats = 0;
                    }
                }
            }

            let elements = self.frames.elements();
            if self.sees_human_check(&elements) {
                let waited = Instant::now();
                if let Err(why) = self.wait_for_person().await {
                    self.set_overlay_state(bluemoon_overlay::CompanionState::Error, why);
                    return RunResult::new(RunStatus::Stopped, why, turns);
                }
                // The wait is the person's time, and this was no turn.
                started += waited.elapsed();
                turns -= 1;
                self.before_check = self.ran.len();
                last_lines.clear();
                feedback.push(
                    "The person did the robot check. Go on with the next step. \
                     Do not do an earlier step again."
                        .into(),
                );
                continue;
            }
            let observe_ms = t_obs.elapsed().as_secs_f64() * 1000.0;
            // Executor keeps physical desktop coordinates for `#N` presses; prompt gets
            // frame-space coordinates matching the downscaled screenshot 1-to-1.
            self.executor.elements = elements.clone();
            self.executor.hwnd = self.frames.hwnd();
            let held = held_names(&self.executor);

            let prompt_elements: Vec<UiaElement> =
                if (safe_scale - 1.0).abs() < 1e-4 && ox == 0.0 && oy == 0.0 {
                    elements
                } else {
                    elements
                        .into_iter()
                        .map(|mut el| {
                            el.rect = bluemoon_core::types::Rect::new(
                                ((f64::from(el.rect.x) - ox) / safe_scale).round() as i32,
                                ((f64::from(el.rect.y) - oy) / safe_scale).round() as i32,
                                (f64::from(el.rect.width) / safe_scale).round() as i32,
                                (f64::from(el.rect.height) / safe_scale).round() as i32,
                            );
                            el
                        })
                        .collect()
                };

            let task_lines: Vec<String> = self
                .tasks
                .iter()
                .map(|(id, st, text)| format!("#{id} [{st}] {text}"))
                .collect();
            let cursor =
                current_pointer().map(|(px, py)| ((px - ox) / safe_scale, (py - oy) / safe_scale));
            let parts = ContextParts {
                task,
                frame: frame.as_ref().map(|f| (f.width, f.height)),
                elements: &prompt_elements,
                elements_truncated: prompt_elements.len() >= bluemoon_uia::tree::MAX_ELEMENTS,
                held: &held,
                confirmed: &confirmed,
                feedback: &feedback,
                mode: self.executor.mode,
                turn: turns,
                max_turns: self.cfg.max_turns,
                tasks: &task_lines,
                notes: &self.notes,
                cursor,
                language: &self.language,
                history: &self.history,
                place: &self.place,
            };
            let context = build_context(&parts);
            // The newest frame first, then any inspect crops made this turn.
            let mut images: Vec<ImageAttachment> = frame
                .map(|f| vec![ImageAttachment::new(f.jpeg)])
                .unwrap_or_default();
            images.append(&mut self.extra_images);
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
            let t_infer = Instant::now();
            let mut infer_ms: Option<f64> = None;
            let mut dispatch_ms = 0.0f64;

            let provider = if escalate_next {
                escalate_next = false;
                if let Some(esc) = &self.escalation {
                    self.emit(
                        "command",
                        serde_json::json!({
                            "kind": "ran",
                            "text": format!("adaptive escalation -> {} (turn {turns})", esc.name()),
                        }),
                    );
                    esc.clone()
                } else {
                    self.provider.clone()
                }
            } else {
                self.provider.clone()
            };
            {
                use futures_util::StreamExt;
                let mut stream = provider.stream(request);
                while let Some(item) = stream.next().await {
                    if self.stopped() {
                        self.set_overlay_state(bluemoon_overlay::CompanionState::Paused, "Stopped");
                        return RunResult::new(RunStatus::Stopped, "stopped by the user", turns);
                    }
                    match item {
                        Ok(delta) => {
                            if infer_ms.is_none() && !delta.is_empty() {
                                infer_ms = Some(t_infer.elapsed().as_secs_f64() * 1000.0);
                            }
                            for line in assembler.push(&delta) {
                                turn_lines.push(line.clone());
                                if done.is_none() {
                                    self.show_step(&line);
                                    let t_disp = Instant::now();
                                    let (d, failed) = self
                                        .handle_line(&line, &mut confirmed, &mut feedback)
                                        .await;
                                    dispatch_ms += t_disp.elapsed().as_secs_f64() * 1000.0;
                                    if d.is_some() {
                                        done = d;
                                    }
                                    turn_failed |= failed;
                                }
                            }
                        }
                        Err(e) => {
                            let err_msg = e.to_string();
                            if let Some(t) = &self.trace {
                                t.record(
                                    "error",
                                    serde_json::json!({ "turn": turns, "message": err_msg }),
                                );
                            }
                            let mut r = RunResult::new(
                                RunStatus::Error,
                                format!("model error: {err_msg}"),
                                turns,
                            );
                            r.error = Some(err_msg);
                            self.set_overlay_state(
                                bluemoon_overlay::CompanionState::Error,
                                &r.summary,
                            );
                            return r;
                        }
                    }
                }
            }
            if done.is_none() {
                if let Some(line) = assembler.finish() {
                    turn_lines.push(line.clone());
                    self.show_step(&line);
                    let t_disp = Instant::now();
                    let (d, failed) = self.handle_line(&line, &mut confirmed, &mut feedback).await;
                    dispatch_ms += t_disp.elapsed().as_secs_f64() * 1000.0;
                    done = d;
                    turn_failed |= failed;
                }
            }
            let inf = infer_ms.unwrap_or_else(|| t_infer.elapsed().as_secs_f64() * 1000.0);
            let total_ms = observe_ms + inf + dispatch_ms;
            let clocks_json = serde_json::json!({
                "observe": (observe_ms * 10.0).round() / 10.0,
                "infer": (inf * 10.0).round() / 10.0,
                "dispatch": (dispatch_ms * 10.0).round() / 10.0,
            });
            if let Some(t) = &self.trace {
                let cmd_label = turn_lines.first().map(String::as_str).unwrap_or("turn");
                t.record(
                    "timing",
                    serde_json::json!({
                        "cmd": cmd_label,
                        "clocks": clocks_json,
                        "total_ms": (total_ms * 10.0).round() / 10.0,
                        "ttfa_ms": ((observe_ms + inf) * 10.0).round() / 10.0,
                    }),
                );
                let lane = if self.last_frame.is_some() {
                    "visual"
                } else {
                    "uia"
                };
                t.record_action(&bluemoon_core::trace::ActionTelemetry {
                    turn: turns,
                    lane: lane.to_string(),
                    model: self.provider.name().to_string(),
                    decider: self
                        .decider
                        .as_ref()
                        .map(|d| d.name().to_string())
                        .unwrap_or_else(|| "local".to_string()),
                    observe_ms: (observe_ms * 10.0).round() / 10.0,
                    infer_ms: (inf * 10.0).round() / 10.0,
                    dispatch_ms: (dispatch_ms * 10.0).round() / 10.0,
                    planner_calls: 1,
                    frames_sent: u32::from(self.last_frame.is_some()),
                    command: cmd_label.to_string(),
                    safety_verdict: if turn_failed { "confirm" } else { "allow" }.to_string(),
                    success: !turn_failed,
                    ..Default::default()
                });
            }
            self.emit("clocks", clocks_json);

            if let Some(summary) = done {
                let mut r = RunResult::new(RunStatus::Done, summary.clone(), turns);
                r.spoken = confirmed
                    .iter()
                    .filter_map(|c| c.strip_prefix("said: ").map(str::to_string))
                    .collect();
                if turn_failed {
                    r.summary = format!("{} (some commands failed on the way)", r.summary);
                }
                if let Some(dec) = &self.decider {
                    if !dec.is_local() {
                        let imgs: Vec<ImageAttachment> = self
                            .last_frame
                            .as_ref()
                            .map(|f| vec![ImageAttachment::new(f.jpeg.clone())])
                            .unwrap_or_default();
                        let q = Question::predicate(
                            "step_done",
                            format!(
                                "Task: {task}\nClaimed summary: {summary}\nDid the desktop screen reach the requested outcome?"
                            ),
                        );
                        let qs = [q];
                        let state = serde_json::json!({
                            "turns": turns,
                            "confirmed_recent": confirmed.iter().rev().take(6).collect::<Vec<_>>(),
                        });
                        if let Ok(Ok(ans)) = tokio::time::timeout(
                            std::time::Duration::from_secs(5),
                            dec.decide(&qs, &summary, &imgs, Some(&state)),
                        )
                        .await
                        {
                            if let Some(p) = ans.first().and_then(|a| a.probability) {
                                if p >= self.cfg.done_threshold {
                                    r.verified = true;
                                } else if turns < self.cfg.max_turns {
                                    feedback.push(format!(
                                        "done claim unverified (p={p:.2}): check the screen and complete any missing step"
                                    ));
                                    continue;
                                } else {
                                    r.summary = format!("{} (unverified p={p:.2})", r.summary);
                                }
                            }
                        }
                    }
                }
                self.set_overlay_state(bluemoon_overlay::CompanionState::Done, &r.summary);
                return r;
            }

            // Stuck when the model writes the same lines turn after turn.
            if !turn_lines.is_empty() && turn_lines == last_lines {
                repeats += 1;
            } else {
                repeats = 0;
            }
            if turn_failed || repeats >= 1 {
                escalate_next = true;
            }
            last_lines = turn_lines;
            if repeats >= self.cfg.max_repeats {
                self.set_overlay_state(
                    bluemoon_overlay::CompanionState::Error,
                    "Stopped: the same step did not work",
                );
                return RunResult::new(
                    RunStatus::Stuck,
                    "the same commands repeated without progress",
                    turns,
                );
            }
        }
        self.set_overlay_state(
            bluemoon_overlay::CompanionState::Error,
            "Stopped: too many steps",
        );
        RunResult::new(
            RunStatus::MaxTurns,
            "no done command before the turn limit",
            turns,
        )
    }

    /// Pump queued microphone chunks into the live backend and detect barge-in.
    ///
    /// Every chunk is forwarded (resampled to the backend's input rate) so the
    /// realtime model hears continuous speech, while [`EnergyVad`] decides when
    /// the user barged in over the agent's audio.
    ///
    /// [`EnergyVad`]: bluemoon_voice::EnergyVad
    fn pump_mic(
        &mut self,
        mic: &mut Option<Box<dyn MicSource>>,
        vad: &mut Option<bluemoon_voice::EnergyVad>,
        backend: &mut dyn bluemoon_llm::live::LiveBackend,
        input_rate: u32,
    ) {
        let (Some(m), Some(v)) = (mic.as_ref(), vad.as_mut()) else {
            return;
        };
        // Wait up to 10 ms for the first chunk, then drain whatever is queued.
        let mut chunk = m.next_chunk(std::time::Duration::from_millis(10));
        let mut barged_in = false;
        while let Some(pcm) = chunk.take() {
            if !pcm.is_empty() {
                if matches!(v.push(&pcm), bluemoon_voice::VadEvent::Start) {
                    barged_in = true;
                }
                let payload =
                    bluemoon_llm::live::resample_pcm16(&pcm16le(&pcm), m.rate(), input_rate);
                let _ = backend.send_audio(&payload, input_rate);
            }
            chunk = m.next_chunk(std::time::Duration::from_millis(0));
        }
        if barged_in {
            // Barge-in: the user started talking, so cut agent speech at once.
            if let Some(p) = &self.audio_out {
                p.stop();
            }
            self.set_overlay_state(bluemoon_overlay::CompanionState::Listening, "Listening");
        }
    }

    /// A check for robots is for the person: the agent touches nothing.
    fn sees_human_check(&self, elements: &[UiaElement]) -> bool {
        let seen = elements
            .iter()
            .map(|e| (e.role.as_str(), e.name.as_str(), e.value.as_deref()));
        bluemoon_safety::target::is_human_check(&self.frames.title(), seen)
    }

    /// Why this command needs a yes, from the name of the control that it
    /// lands on. Preview and Guide mode change nothing, so they do not ask.
    fn target_risk(&self, cmd: &Command) -> Option<String> {
        crate::risk::of(
            cmd,
            self.executor.mode,
            &self.executor.elements,
            Some(self.task.as_str()),
        )
    }

    /// Run a live session: realtime events in, tool calls (`act`, `find`, `check`,
    /// `say`, `draw`, `task`) through the 3-tier resolver, safety gate and executor,
    /// until the backend ends or the user stops. With a microphone attached
    /// ([`with_mic`](Self::with_mic)) it is a full-duplex voice session: mic audio
    /// streams to the backend and user speech barges in over agent playback.
    pub async fn run_live(
        &mut self,
        backend: &mut dyn bluemoon_llm::live::LiveBackend,
    ) -> RunResult {
        let stop = self.stop.clone();
        let is_over = || is_set(&stop);
        self.turns = 0;
        let done = crate::guard::unless(is_over, self.live(&mut *backend)).await;
        let result = done.unwrap_or_else(|| {
            if let Some(p) = &self.audio_out {
                p.stop();
            }
            backend.close();
            self.cut_short()
        });
        self.let_go(result.status);
        result
    }

    async fn live(&mut self, backend: &mut dyn bluemoon_llm::live::LiveBackend) -> RunResult {
        use bluemoon_llm::live::LiveEvent;
        self.tasks.clear();
        self.task.clear();
        self.notes = self
            .app_name
            .as_deref()
            .map(|app| bluemoon_core::notes::AppNotes::open().for_app(app))
            .unwrap_or_default();
        let mut confirmed: Vec<String> = Vec::new();
        let mut feedback: Vec<String> = Vec::new();
        let mut refs: HashMap<String, Found> = HashMap::new();
        let mut next_ref = 1u32;
        let mut resolver = Resolver::new(self.decider.clone(), self.grounder.clone());
        let mut turns = 0u32;
        if let Some(f) = self.frames.frame() {
            self.last_frame = Some(f.clone());
            let _ = backend.send_frame(&f.jpeg);
        }
        // Duplex voice: with a microphone attached the session must keep
        // streaming mic audio while the model is silent, so poll both sides
        // instead of blocking on the next server event.
        let mut mic = self.mic.take();
        let mut vad = mic
            .as_ref()
            .map(|m| bluemoon_voice::EnergyVad::new(m.rate()));
        let input_rate = backend.input_sample_rate().max(8_000);
        let started = Instant::now();
        let mut last_frame_push = Instant::now();

        'live: loop {
            if let Some(rx) = &self.steer_rx {
                while let Ok(msg) = rx.try_recv() {
                    let trimmed = msg.trim();
                    if !trimmed.is_empty() {
                        if let Some(p) = &self.audio_out {
                            p.stop();
                        }
                        if let Some(f) = self.frames.frame() {
                            self.last_frame = Some(f.clone());
                            let _ = backend.send_frame(&f.jpeg);
                            last_frame_push = Instant::now();
                        }
                        let _ = backend.send_text(trimmed);
                    }
                }
            }
            if mic.is_some() && last_frame_push.elapsed() >= std::time::Duration::from_millis(1500)
            {
                if let Some(f) = self.frames.frame() {
                    self.last_frame = Some(f.clone());
                    let _ = backend.send_frame(&f.jpeg);
                }
                last_frame_push = Instant::now();
            }
            if self.stopped() {
                if let Some(p) = &self.audio_out {
                    p.stop();
                }
                if let Some(m) = mic.as_mut() {
                    m.stop();
                }
                backend.close();
                self.set_overlay_state(bluemoon_overlay::CompanionState::Paused, "Stopped");
                return RunResult::new(RunStatus::Stopped, "stopped by the user", turns);
            }
            if started.elapsed().as_secs_f64() > self.cfg.max_seconds {
                if let Some(p) = &self.audio_out {
                    p.stop();
                }
                if let Some(m) = mic.as_mut() {
                    m.stop();
                }
                backend.close();
                self.set_overlay_state(bluemoon_overlay::CompanionState::Error, "Timed out");
                return RunResult::new(RunStatus::Timeout, "time ran out", turns);
            }

            // A blocking wait would hold a "stop" until the server speaks.
            let ev = if mic.is_some() || self.stop.is_some() {
                // Non-blocking: drain server events first so audio replies are
                // never delayed by the microphone wait.
                if let Some(ev) = backend.try_next_event() {
                    ev
                } else if backend.is_closed() {
                    break 'live;
                } else {
                    self.pump_mic(&mut mic, &mut vad, backend, input_rate);
                    if mic.is_none() {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    match backend.try_next_event() {
                        Some(ev) => ev,
                        None if backend.is_closed() => break 'live,
                        None => continue 'live,
                    }
                }
            } else {
                match backend.next_event() {
                    Some(ev) => ev,
                    None => break 'live,
                }
            };
            turns += 1;
            self.turns = turns;
            match ev {
                LiveEvent::ToolCall {
                    call_id,
                    name,
                    args,
                } => match name.as_str() {
                    "act" => {
                        self.executor.elements = self.frames.elements();
                        self.executor.hwnd = self.frames.hwnd();
                        if let Some(f) = self.frames.frame() {
                            self.last_frame = Some(f);
                        }
                        let lines: Vec<String> = args["lines"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|v| v.as_str())
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut results = Vec::with_capacity(lines.len());
                        let mut lines = lines;
                        if self.sees_human_check(&self.executor.elements) {
                            let why = crate::hands::HUMAN_CHECK;
                            self.set_overlay_state(bluemoon_overlay::CompanionState::Paused, why);
                            results.push(why.to_string());
                            lines.clear();
                        }
                        for line in lines {
                            let resolved_line = match resolve_live_refs(
                                &line,
                                &refs,
                                &mut resolver,
                                &self.executor.elements,
                                self.last_frame.as_ref(),
                            )
                            .await
                            {
                                Ok(l) => l,
                                Err(msg) => {
                                    results.push(format!("{line} (error: {msg})"));
                                    break;
                                }
                            };
                            self.show_step(&resolved_line);
                            let before = confirmed.len();
                            let (done, failed) = self
                                .handle_line(&resolved_line, &mut confirmed, &mut feedback)
                                .await;
                            let detail = if confirmed.len() > before {
                                format!("{resolved_line} (ok)")
                            } else if failed {
                                let err =
                                    feedback.last().cloned().unwrap_or_else(|| "failed".into());
                                format!("{resolved_line} (error: {err})")
                            } else {
                                format!("{resolved_line} (ok)")
                            };
                            let stop_batch = failed;
                            results.push(detail);
                            if let Some(summary) = done {
                                let _ = backend.send_tool_result(
                                    &call_id,
                                    "act",
                                    &serde_json::json!({"done": true, "summary": summary, "results": results}),
                                );
                                backend.close();
                                if let Some(m) = mic.as_mut() {
                                    m.stop();
                                }
                                if let Some(p) = &self.audio_out {
                                    p.stop();
                                }
                                self.set_overlay_state(
                                    bluemoon_overlay::CompanionState::Done,
                                    &summary,
                                );
                                return RunResult::new(RunStatus::Done, summary, turns);
                            }
                            if stop_batch {
                                break;
                            }
                        }
                        let _ = backend.send_tool_result(
                            &call_id,
                            "act",
                            &serde_json::json!({"results": results}),
                        );
                    }
                    "find" => {
                        let target = args["target"].as_str().unwrap_or("");
                        self.executor.elements = self.frames.elements();
                        if let Some(f) = self.frames.frame() {
                            self.last_frame = Some(f);
                        }
                        let frame_ref = self
                            .last_frame
                            .as_ref()
                            .map(|f| (f.jpeg.as_slice(), f.width, f.height));
                        if let Some(found) = resolver
                            .resolve(target, &self.executor.elements, frame_ref)
                            .await
                        {
                            let ref_id = format!("t{next_ref}");
                            next_ref += 1;
                            let payload = serde_json::json!({
                                "found": true,
                                "ref": ref_id,
                                "x": found.x,
                                "y": found.y,
                                "label": found.label,
                                "via": found.via,
                                "ms": found.ms,
                            });
                            refs.insert(ref_id, found);
                            let _ = backend.send_tool_result(&call_id, "find", &payload);
                        } else {
                            let _ = backend.send_tool_result(
                                &call_id,
                                "find",
                                &serde_json::json!({"found": false, "target": target}),
                            );
                        }
                    }
                    "check" => {
                        let question = args["question"].as_str().unwrap_or("");
                        if let Some(f) = self.frames.frame() {
                            self.last_frame = Some(f);
                        }
                        let reply = if let Some(dec) = &self.decider {
                            let imgs: Vec<ImageAttachment> = self
                                .last_frame
                                .as_ref()
                                .map(|f| vec![ImageAttachment::new(f.jpeg.clone())])
                                .unwrap_or_default();
                            let q = Question::predicate("check", question);
                            match dec.decide(&[q], question, &imgs, None).await {
                                Ok(ans) => {
                                    let p = ans.first().and_then(|a| a.probability).unwrap_or(0.5);
                                    serde_json::json!({
                                        "yes": p >= 0.5,
                                        "probability": p,
                                        "backend": dec.name(),
                                    })
                                }
                                Err(e) => serde_json::json!({"error": e.to_string()}),
                            }
                        } else {
                            serde_json::json!({"yes": false, "probability": 0.5, "backend": "none"})
                        };
                        let _ = backend.send_tool_result(&call_id, "check", &reply);
                    }
                    "say" => {
                        if let Some(text) = args["text"].as_str() {
                            #[cfg(windows)]
                            if let Some(ov) = &self.overlay {
                                ov.say(text);
                            }
                            eprintln!("live: {text}");
                        }
                        let _ = backend.send_tool_result(
                            &call_id,
                            "say",
                            &serde_json::json!({"ok": true}),
                        );
                    }
                    "draw" => {
                        self.executor.elements = self.frames.elements();
                        if let Some(f) = self.frames.frame() {
                            self.last_frame = Some(f);
                        }
                        let lines: Vec<String> = args["lines"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|v| v.as_str())
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut drawn = 0usize;
                        for line in lines {
                            if let Ok(resolved) = resolve_live_refs(
                                &line,
                                &refs,
                                &mut resolver,
                                &self.executor.elements,
                                self.last_frame.as_ref(),
                            )
                            .await
                            {
                                if let Ok(cmd) = parse_command(&resolved) {
                                    match cmd {
                                        Command::Circle { .. }
                                        | Command::Arrow { .. }
                                        | Command::Highlight { .. }
                                        | Command::Clear => {
                                            #[cfg(windows)]
                                            if let Some(ov) = &self.overlay {
                                                if matches!(cmd, Command::Clear) {
                                                    ov.clear();
                                                } else if let Some(item) =
                                                    bluemoon_overlay::ink::InkItem::from_command(
                                                        &cmd,
                                                    )
                                                {
                                                    ov.add_ink(item);
                                                }
                                            }
                                            drawn += 1;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        let _ = backend.send_tool_result(
                            &call_id,
                            "draw",
                            &serde_json::json!({"drawn": drawn}),
                        );
                    }
                    "task" => {
                        let op = args["op"].as_str().unwrap_or("status");
                        let text = args["text"].as_str().unwrap_or("");
                        let resp = match op {
                            "add" => {
                                let id = self.tasks.len() as u32 + 1;
                                self.tasks.push((id, "todo", text.to_string()));
                                serde_json::json!({"ok": true, "id": id})
                            }
                            "delegate" if !text.trim().is_empty() => {
                                let id = self.tasks.len() as u32 + 1;
                                self.tasks.push((id, "active", text.to_string()));
                                let sub = Box::pin(self.run(text)).await;
                                if let Some(t) =
                                    self.tasks.iter_mut().find(|(tid, _, _)| *tid == id)
                                {
                                    t.1 = "done";
                                }
                                serde_json::json!({
                                    "status": format!("{:?}", sub.status),
                                    "summary": sub.summary,
                                    "turns": sub.turns,
                                })
                            }
                            "stop" => {
                                if let Some(flag) = &self.stop {
                                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                                }
                                serde_json::json!({"stopped": true})
                            }
                            _ => {
                                let list: Vec<serde_json::Value> = self
                                    .tasks
                                    .iter()
                                    .map(|(id, st, txt)| serde_json::json!({"id": id, "status": st, "text": txt}))
                                    .collect();
                                serde_json::json!({"tasks": list})
                            }
                        };
                        let _ = backend.send_tool_result(&call_id, "task", &resp);
                    }
                    other => {
                        let msg = format!("unknown live tool {other}");
                        feedback.push(msg.clone());
                        let _ = backend.send_tool_result(
                            &call_id,
                            other,
                            &serde_json::json!({"error": msg}),
                        );
                    }
                },
                LiveEvent::TranscriptIn { text, final_chunk } => {
                    // The island has no button: a spoken "stop" ends the session.
                    if final_chunk && crate::phrases::is_stop_order(&text) {
                        if let Some(p) = &self.audio_out {
                            p.stop();
                        }
                        if let Some(m) = mic.as_mut() {
                            m.stop();
                        }
                        backend.close();
                        if let Some(flag) = &self.stop {
                            flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        self.set_overlay_state(bluemoon_overlay::CompanionState::Paused, "Stopped");
                        return RunResult::new(RunStatus::Stopped, "stopped by the user", turns);
                    }
                    if final_chunk {
                        if let Some(p) = &self.audio_out {
                            p.stop();
                        }
                        // An address that the user named needs no question.
                        self.task.push(' ');
                        self.task.push_str(&text);
                    }
                    #[cfg(windows)]
                    if let Some(ov) = &self.overlay {
                        ov.set_pill(bluemoon_overlay::CompanionState::Listening, "");
                        ov.set_heard(&text);
                    }
                    eprintln!(
                        "heard{}: {text}",
                        if final_chunk { "" } else { " (partial)" }
                    );
                }
                LiveEvent::TranscriptOut { text } => {
                    self.set_overlay_state(bluemoon_overlay::CompanionState::Thinking, &text);
                    eprintln!("live: {text}");
                }
                LiveEvent::AudioOut {
                    pcm16le,
                    sample_rate,
                } => {
                    if let Some(p) = &self.audio_out {
                        p.push_pcm16(&pcm16le, sample_rate);
                    }
                }
                LiveEvent::TurnComplete => {
                    self.set_overlay_state(bluemoon_overlay::CompanionState::Idle, "");
                    if let Some(f) = self.frames.frame() {
                        self.last_frame = Some(f.clone());
                        let _ = backend.send_frame(&f.jpeg);
                    }
                }
                LiveEvent::Error(e) => {
                    backend.close();
                    if let Some(m) = mic.as_mut() {
                        m.stop();
                    }
                    if let Some(p) = &self.audio_out {
                        p.stop();
                    }
                    let mut r = RunResult::new(RunStatus::Error, "the live session failed", turns);
                    r.error = Some(e);
                    self.set_overlay_state(bluemoon_overlay::CompanionState::Error, &r.summary);
                    return r;
                }
            }
        }
        backend.close();
        if let Some(m) = mic.as_mut() {
            m.stop();
        }
        if let Some(p) = &self.audio_out {
            p.stop();
        }
        self.set_overlay_state(bluemoon_overlay::CompanionState::Done, "live session ended");
        RunResult::new(RunStatus::Done, "live session ended", turns)
    }

    /// Dispatch one line. Returns (done summary, whether anything failed).
    async fn handle_line(
        &mut self,
        line: &str,
        confirmed: &mut Vec<String>,
        feedback: &mut Vec<String>,
    ) -> (Option<String>, bool) {
        // After a stop, the lines that wait are dropped.
        if self.stopped() {
            return (None, false);
        }
        let cmd = match parse_command(line) {
            Ok(c) => c,
            Err(e) => {
                feedback.push(format!("rejected {line:?}: {e}"));
                return (None, true);
            }
        };

        // ponytail: the same line only. A press with a new number passes; the
        // feedback above tells the model not to do one.
        if self.ran[..self.before_check].iter().any(|l| l == line) {
            feedback.push(format!(
                "{line}: not done again, it ran before the robot check"
            ));
            return (None, true);
        }
        if !matches!(cmd, Command::Done { .. } | Command::Say { .. }) {
            self.ran.push(line.to_string());
        }

        // Local verbs never touch the desktop.
        match &cmd {
            Command::Say { text } => {
                #[cfg(windows)]
                if let Some(ov) = &self.overlay {
                    ov.say(text);
                }
                self.emit("answer", serde_json::json!({ "text": text }));
                confirmed.push(format!("said: {text}"));
                eprintln!("say: {text}");
                return (None, false);
            }
            Command::Note { text } => {
                if !self.notes.contains(text) {
                    self.notes.push(text.clone());
                }
                if let Some(app) = &self.app_name {
                    let store = bluemoon_core::notes::AppNotes::open();
                    if store.add(app, text).is_ok() {
                        let _ = store.save();
                    }
                }
                eprintln!("note: {text}");
                return (None, false);
            }
            Command::TaskAdd { text } => {
                let id = self.tasks.len() as u32 + 1;
                self.tasks.push((id, "todo", text.clone()));
                eprintln!("task add #{id}: {text}");
                return (None, false);
            }
            Command::TaskActivate { id } => {
                let want = id.trim_start_matches('#');
                for (tid, st, _) in &mut self.tasks {
                    if tid.to_string() == want {
                        *st = "active";
                    } else if *st == "active" {
                        *st = "todo";
                    }
                }
                eprintln!("task activate: {id}");
                return (None, false);
            }
            Command::TaskDone { id } => {
                let want = id.trim_start_matches('#');
                for (tid, st, _) in &mut self.tasks {
                    if tid.to_string() == want {
                        *st = "done";
                    }
                }
                eprintln!("task done: {id}");
                return (None, false);
            }
            Command::Done { summary } => {
                trace_cmd(&self.trace, line, "done");
                return (Some(summary.clone()), false);
            }
            Command::Timer { ms, label } => {
                #[cfg(windows)]
                let overlay = self.overlay.clone();
                let label = label.clone();
                let ms = *ms;
                let id = self.timers.schedule(
                    std::time::Duration::from_millis(ms),
                    label.clone(),
                    move |label| {
                        eprintln!("timer fired: {label}");
                        #[cfg(windows)]
                        if let Some(ov) = &overlay {
                            ov.say(format!("Reminder: {label}"));
                            ov.set_pill(
                                bluemoon_overlay::CompanionState::Paused,
                                format!("Reminder: {label}"),
                            );
                        }
                    },
                );
                let human = bluemoon_core::timer::describe_duration(ms);
                eprintln!("timer #{id}: {human} -> {label}");
                confirmed.push(format!("timer {human} ({label}) scheduled as #{id}"));
                return (None, false);
            }
            Command::ClipboardCopy { text } => {
                use bluemoon_core::clipboard::{ClipboardBackend, SystemClipboard};
                match SystemClipboard.set_text(text) {
                    Ok(()) => {
                        let chars = text.chars().count();
                        eprintln!("clipboard: copied {chars} chars");
                        confirmed.push(format!("clipboard copy ({chars} chars)"));
                    }
                    Err(e) => feedback.push(format!("clipboard copy failed: {e}")),
                }
                return (None, false);
            }
            Command::ClipboardRead => {
                use bluemoon_core::clipboard::{ClipboardBackend, SystemClipboard};
                match SystemClipboard.get_text() {
                    Ok(text) => {
                        eprintln!("clipboard: read {} chars", text.chars().count());
                        confirmed.push(format!("clipboard: {:?}", clip_text(&text, 4000)));
                    }
                    Err(e) => feedback.push(format!("clipboard read failed: {e}")),
                }
                return (None, false);
            }
            Command::Search { query } => {
                let started = Instant::now();
                match bluemoon_llm::websearch::search(query, 5).await {
                    Ok(hits) => {
                        for hit in &hits {
                            feedback.push(hit.to_line());
                        }
                        eprintln!(
                            "search {query:?}: {} results in {} ms",
                            hits.len(),
                            started.elapsed().as_millis()
                        );
                        confirmed.push(format!(
                            "searched the web for {query:?} ({} results)",
                            hits.len()
                        ));
                    }
                    Err(e) => feedback.push(format!("search failed: {e}")),
                }
                return (None, false);
            }
            Command::Record { seconds, path } => {
                let mode = self.executor.mode;
                if mode == bluemoon_core::Mode::Guide {
                    feedback.push("guide mode never records the screen".into());
                    return (None, false);
                }
                let out = if path.trim().is_empty() {
                    bluemoon_capture::record::default_clip_path()
                } else {
                    std::path::PathBuf::from(path)
                };
                if mode == bluemoon_core::Mode::DryRun {
                    eprintln!("record: would record {seconds} s to {}", out.display());
                    confirmed.push(format!("record {seconds}s to {}", out.display()));
                    return (None, false);
                }
                self.set_overlay_state(
                    bluemoon_overlay::CompanionState::Working,
                    &format!("Recording {seconds} s"),
                );
                let secs = *seconds;
                let target = out.clone();
                let outcome = tokio::task::spawn_blocking(move || {
                    bluemoon_capture::record::record_screen(
                        target,
                        std::time::Duration::from_secs_f64(secs),
                        bluemoon_capture::record::RecordOptions::default(),
                    )
                })
                .await;
                match outcome {
                    Ok(Ok(rep)) => {
                        eprintln!(
                            "recorded {} frames ({:.1} s, {} fps) to {} ({} bytes)",
                            rep.frames,
                            rep.seconds,
                            rep.fps,
                            rep.path.display(),
                            rep.bytes
                        );
                        confirmed.push(format!(
                            "recorded {} frames to {} ({} bytes)",
                            rep.frames,
                            rep.path.display(),
                            rep.bytes
                        ));
                        self.set_overlay_state(
                            bluemoon_overlay::CompanionState::Done,
                            "Recording saved",
                        );
                    }
                    Ok(Err(e)) => {
                        feedback.push(format!("record failed: {e}"));
                        self.set_overlay_state(
                            bluemoon_overlay::CompanionState::Error,
                            "Recording failed",
                        );
                    }
                    Err(e) => feedback.push(format!("record task failed: {e}")),
                }
                return (None, false);
            }
            Command::Point {
                target: bluemoon_core::dsl::PointTarget::Described(inst),
                ..
            } => {
                let Some(ptr) = self.pointer.clone() else {
                    feedback.push(
                        "point instruction requires model.pointer = \"dexter\" (not configured)"
                            .into(),
                    );
                    return (None, false);
                };
                if let Some(f) = self.frames.frame() {
                    self.last_frame = Some(f);
                }
                let snap = self
                    .last_frame
                    .clone()
                    .map(|f| bluemoon_llm::dexter::DexterFrame {
                        jpeg: f.jpeg,
                        width: f.width as i32,
                        height: f.height as i32,
                    });
                let stop_after_press = self.executor.mode == bluemoon_core::Mode::DryRun;
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                let ptr_fut = ptr.point(
                    inst,
                    move || snap.clone(),
                    move |l| {
                        let tx = tx.clone();
                        async move { tx.send(l).is_ok() }
                    },
                    stop_after_press,
                );
                let point_res = ptr_fut.await;
                let mut produced = Vec::new();
                while let Ok(l) = rx.try_recv() {
                    produced.push(l);
                }
                let mut any_failed =
                    point_res.status == "error" || point_res.status == "impossible";
                for subline in produced {
                    let (d, failed) =
                        Box::pin(self.handle_line(&subline, confirmed, feedback)).await;
                    any_failed |= failed;
                    if d.is_some() {
                        return (d, any_failed);
                    }
                }
                if !point_res.detail.is_empty() && any_failed {
                    feedback.push(format!(
                        "pointer {}: {}",
                        point_res.status, point_res.detail
                    ));
                }
                return (None, any_failed);
            }
            Command::Inspect { x, y, w, h } => {
                // Crop the newest screenshot and attach the zoom as an extra
                // image to the next planner request.
                let Some(f) = &self.last_frame else {
                    feedback.push("inspect needs a screenshot".to_string());
                    return (None, false);
                };
                match bluemoon_core::frame::crop_jpeg(
                    f.jpeg.as_slice(),
                    bluemoon_core::types::Rect::new(*x, *y, *w, *h),
                ) {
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

        // `clipboard paste` is an ordinary ctrl+v through the mode path, so
        // dry-run plans it and background mode refuses it like any shortcut.
        let cmd = match cmd {
            Command::ClipboardPaste => Command::Press {
                keys: vec!["control".into(), "v".into()],
            },
            other => other,
        };

        // Map frame-space coordinates (e.g. 1280x720 screenshot) to exact physical
        // Windows virtual-desktop pixels (e.g. 1920x1080) before gating/executing.
        let cmd = scale_command_to_desktop(cmd, self.frame_xform);

        // Speculative target ring while Tier-2 risk check runs (input stays
        // blocked until the safety gate allows).
        #[cfg(windows)]
        if let Some(ov) = &self.overlay {
            if let Command::Click { x, y, .. } | Command::Double { x, y } = &cmd {
                ov.add_ink(bluemoon_overlay::InkItem::Circle {
                    x: *x,
                    y: *y,
                    r: 18.0,
                    color: "#6FA8FF".to_string(),
                });
            }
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
        // A position says nothing. The control below it decides.
        let verdict = match assessment.verdict {
            Verdict::Allow => match self.target_risk(&cmd) {
                Some(reason) => Verdict::Confirm { reason },
                None => Verdict::Allow,
            },
            other => other,
        };
        let verdict = match verdict {
            Verdict::Allow => Verdict::Allow,
            Verdict::Confirm { reason } => {
                self.set_overlay_state(bluemoon_overlay::CompanionState::Paused, &reason);
                let front = front_window();
                let title = self.frames.title();
                let what = parse_command(line).map_or_else(
                    |_| "This step".to_string(),
                    |c| crate::hands::question(&c, &self.executor.elements, &title, &reason),
                );
                let mut approved = self.confirm.confirm_step(&what, line, &reason, 30);
                // Nothing covers the screen during a question. A click lands in
                // the window in front, so that must still be the same one.
                if self.executor.mode == bluemoon_core::Mode::Drive {
                    approved &= front_window() == front;
                }
                // The user can stop the task while the question is open.
                if self.stopped() {
                    return (None, false);
                }
                if approved {
                    self.show_step(line);
                    Verdict::Allow
                } else {
                    feedback.push(format!("declined by the user: {reason}"));
                    return (None, false);
                }
            }
            blocked => blocked,
        };

        if let Verdict::Block { reason } = verdict {
            self.emit(
                "safety",
                serde_json::json!({"kind": "block", "text": format!("{line} ({reason})")}),
            );
            feedback.push(format!("blocked: {reason}"));
            return (None, true);
        }

        #[cfg(windows)]
        if let Some(ov) = &self.overlay {
            use bluemoon_core::dsl::PointTarget;
            if matches!(cmd, Command::Clear) {
                ov.clear();
            } else if let Some(ink) = bluemoon_overlay::InkItem::from_command(&cmd) {
                ov.add_ink(ink);
            }
            let target = match &cmd {
                Command::Click { x, y, .. } | Command::Double { x, y } | Command::Move { x, y } => {
                    Some((*x, *y))
                }
                Command::Point {
                    target: PointTarget::Coords { x, y },
                    ..
                } => Some((*x, *y)),
                Command::Point {
                    target: PointTarget::Element(id),
                    ..
                }
                | Command::PressElement { element: id }
                | Command::TypeInto { element: id, .. }
                | Command::Focus { element: id } => self
                    .executor
                    .elements
                    .iter()
                    .find(|e| e.id == *id)
                    .map(|e| {
                        let c = e.rect.center();
                        (c.x, c.y)
                    }),
                _ => None,
            };
            if let Some((tx, ty)) = target {
                ov.fly_to(tx as f32, ty as f32);
                if let Command::Point { label, .. } = &cmd {
                    ov.add_ink(bluemoon_overlay::InkItem::Circle {
                        x: tx,
                        y: ty,
                        r: 22.0,
                        color: "#ff7246".into(),
                    });
                    if let Some(lbl) = label.as_deref().filter(|s| !s.trim().is_empty()) {
                        ov.add_ink(bluemoon_overlay::InkItem::Label {
                            x: tx + 26.0,
                            y: (ty - 12.0).max(8.0),
                            text: lbl.to_string(),
                            color: "#ff7246".into(),
                        });
                    }
                }
            }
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
        self.emit(
            "command",
            serde_json::json!({
                "kind": if ok { "ran" } else { "blocked" },
                "text": format!("{line} -> {summary}"),
            }),
        );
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

/// Bound text that goes back into the prompt.
fn clip_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Map screenshot frame coordinates into physical Windows virtual-desktop coordinates.
pub(crate) fn scale_command_to_desktop(cmd: Command, (ox, oy, scale): (f64, f64, f64)) -> Command {
    if (scale - 1.0).abs() < 1e-4 && ox == 0.0 && oy == 0.0 {
        return cmd;
    }
    let sx = |x: f64| ox + x * scale;
    let sy = |y: f64| oy + y * scale;
    match cmd {
        Command::Move { x, y } => Command::Move { x: sx(x), y: sy(y) },
        Command::Click {
            x,
            y,
            button,
            count,
        } => Command::Click {
            x: sx(x),
            y: sy(y),
            button,
            count,
        },
        Command::Double { x, y } => Command::Double { x: sx(x), y: sy(y) },
        Command::Drag { x1, y1, x2, y2 } => Command::Drag {
            x1: sx(x1),
            y1: sy(y1),
            x2: sx(x2),
            y2: sy(y2),
        },
        Command::Scroll { x, y, dx, dy } => Command::Scroll {
            x: sx(x),
            y: sy(y),
            dx,
            dy,
        },
        Command::Point {
            target: bluemoon_core::dsl::PointTarget::Coords { x, y },
            label,
        } => Command::Point {
            target: bluemoon_core::dsl::PointTarget::Coords { x: sx(x), y: sy(y) },
            label,
        },
        Command::Circle { x, y, r } => Command::Circle {
            x: sx(x),
            y: sy(y),
            r: r * scale,
        },
        Command::Arrow { x1, y1, x2, y2 } => Command::Arrow {
            x1: sx(x1),
            y1: sy(y1),
            x2: sx(x2),
            y2: sy(y2),
        },
        Command::Highlight { x, y, w, h } => Command::Highlight {
            x: sx(f64::from(x)).round() as i32,
            y: sy(f64::from(y)).round() as i32,
            w: (f64::from(w) * scale).round() as i32,
            h: (f64::from(h) * scale).round() as i32,
        },
        other => other,
    }
}

/// Fast 64-bit FNV-1a fingerprint for frame-to-frame visual change detection.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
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
        bluemoon_capture::display::cursor_position().map(|p| (p.x, p.y))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Replace `@"target"` or `@tN` references inside a Live `act` or `draw` line with pixel coords.
async fn resolve_live_refs(
    line: &str,
    refs: &HashMap<String, Found>,
    resolver: &mut Resolver,
    elements: &[UiaElement],
    frame: Option<&FrameSnapshot>,
) -> Result<String, String> {
    if !line.contains('@') {
        return Ok(line.to_string());
    }
    let mut out = String::with_capacity(line.len() + 16);
    let mut rest = line;
    let frame_ref = frame.map(|f| (f.jpeg.as_slice(), f.width, f.height));
    while let Some(idx) = rest.find('@') {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 1..];
        if let Some(quoted) = after.strip_prefix('"') {
            if let Some(end_q) = quoted.find('"') {
                let target = &quoted[..end_q];
                let found = resolver
                    .resolve(target, elements, frame_ref)
                    .await
                    .ok_or_else(|| format!("target {target:?} not found on screen"))?;
                out.push_str(&format!("{} {}", found.x, found.y));
                rest = &quoted[end_q + 1..];
                continue;
            }
        }
        let tok_len = after
            .find(|c: char| c.is_whitespace() || c == ')')
            .unwrap_or(after.len());
        let tok = &after[..tok_len];
        if tok.starts_with('t') && tok[1..].chars().all(|c| c.is_ascii_digit()) {
            let found = refs
                .get(tok)
                .ok_or_else(|| format!("unknown live element ref @{tok}"))?;
            out.push_str(&format!("{} {}", found.x, found.y));
            rest = &after[tok_len..];
            continue;
        }
        out.push('@');
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    use bluemoon_core::Mode;
    use bluemoon_llm::mock::MockProvider;
    use bluemoon_safety::scorer::HeuristicScorer;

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

    #[test]
    fn a_stop_ends_a_run_whose_model_says_nothing() {
        let (model, ended) = crate::guard::stalled_model();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let began = Instant::now();
        let mut b = brain_with(MockProvider::demo(), Mode::DryRun, Box::new(DenyAll))
            .with_stop(crate::guard::stop_after(1000));
        b.provider = model;
        let r = runtime.block_on(b.run("tidy these files"));
        drop(runtime);
        assert!(began.elapsed().as_millis() < 1500, "{:?}", began.elapsed());
        assert_eq!(r.status, RunStatus::Stopped);
        assert_eq!(r.turns, 1);
        assert!(ended
            .recv_timeout(std::time::Duration::from_millis(500))
            .is_ok());
    }

    /// A page with a robot check that the person has done after `left` reads.
    /// Like the live source, it keeps the last table until a new picture or
    /// until it is told to look again. No picture is taken during the wait.
    struct Check {
        left: u32,
        kept: crate::frames::ElementCache,
    }
    impl FrameSource for Check {
        fn frame(&mut self) -> Option<FrameSnapshot> {
            None
        }
        fn elements(&mut self) -> Vec<UiaElement> {
            if let Some(list) = self.kept.fresh(1, Some(7)) {
                return list;
            }
            let is_checking = self.left > 0;
            self.left = self.left.saturating_sub(1);
            let name = if is_checking {
                "I'm not a robot"
            } else {
                "Search"
            };
            let control = UiaElement {
                id: 1,
                role: "CheckBox".into(),
                name: name.into(),
                value: Some("off".into()),
                automation_id: String::new(),
                ancestor: None,
                dialog: None,
                rect: bluemoon_core::types::Rect::new(0, 0, 10, 10),
                enabled: true,
                is_password: false,
                patterns: Vec::new(),
                runtime_id: vec![1],
            };
            self.kept.keep(1, Some(7), vec![control]);
            self.kept.last()
        }
        fn hwnd(&self) -> Option<isize> {
            None
        }
        fn title(&self) -> String {
            "Files".into()
        }
        fn look_again(&mut self) {
            self.kept.drop_it();
        }
    }

    fn brain_at_a_check(looks: u32) -> Brain {
        let provider = MockProvider::new("mock:x", MockProvider::text_pieces("done \"tidy\"\n"));
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        b.frames = Box::new(Check {
            left: looks,
            kept: Default::default(),
        });
        b
    }

    #[tokio::test]
    async fn the_picture_agent_waits_for_the_person_and_goes_on() {
        let mut b = brain_at_a_check(2);
        let r = b.run("tidy these files").await;
        assert_eq!(r.status, RunStatus::Done, "{}", r.summary);
        assert_eq!(r.turns, 1);
    }

    #[tokio::test]
    async fn a_robot_check_that_stays_ends_the_picture_agent() {
        let mut b = brain_at_a_check(u32::MAX);
        b.cfg.check_wait = std::time::Duration::from_millis(1);
        let r = b.run("tidy these files").await;
        assert_eq!(r.status, RunStatus::Stopped);
        assert_eq!(r.summary, crate::hands::CHECK_TIMED_OUT);
    }

    #[tokio::test]
    async fn a_line_from_before_the_check_does_not_run_again() {
        let mut b = brain_at_a_check(0);
        let (mut confirmed, mut feedback) = (Vec::new(), Vec::new());
        b.handle_line("click 1 2", &mut confirmed, &mut feedback)
            .await;
        b.before_check = b.ran.len();
        let ran = confirmed.len();
        b.handle_line("click 1 2", &mut confirmed, &mut feedback)
            .await;
        assert_eq!(confirmed.len(), ran, "{confirmed:?}");
        assert!(feedback
            .iter()
            .any(|f| f.contains("before the robot check")));
    }

    #[tokio::test]
    async fn a_stopped_run_drops_the_lines_that_wait() {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut b =
            brain_with(MockProvider::demo(), Mode::DryRun, Box::new(DenyAll)).with_stop(stop);
        let (mut confirmed, mut feedback) = (Vec::new(), Vec::new());
        b.handle_line("click 1 2", &mut confirmed, &mut feedback)
            .await;
        assert!(confirmed.is_empty(), "{confirmed:?}");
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
                vec![bluemoon_llm::mock::MockStep::Text("teleport 1 2\n".into())],
                vec![bluemoon_llm::mock::MockStep::Text("done \"ok\"\n".into())],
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
                vec![bluemoon_llm::mock::MockStep::Text(
                    "type \"rm -rf /\"\n".into(),
                )],
                vec![bluemoon_llm::mock::MockStep::Text("done \"ok\"\n".into())],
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
                vec![bluemoon_llm::mock::MockStep::Text(
                    "type \"send the email\"\n".into(),
                )],
                vec![bluemoon_llm::mock::MockStep::Text("done \"ok\"\n".into())],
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
            vec![bluemoon_llm::mock::MockStep::Delay(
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
            fn stream<'a>(
                &'a self,
                _request: ChatRequest,
            ) -> bluemoon_llm::provider::ItemStream<
                'a,
                Result<String, bluemoon_llm::provider::ProviderError>,
            > {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(futures_util::stream::empty())
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let mut b = Brain::new(
            Arc::new(CountingProvider {
                calls: calls.clone(),
            }),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::DryRun),
            Box::new(StaticFrame {
                width: 1000,
                height: 800,
            }),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        );
        let r = b.run("scroll down").await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.summary, "instant command");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "the model must never be called for an instant command"
        );
    }

    #[tokio::test]
    async fn live_tool_calls_share_the_gate_and_executor() {
        use bluemoon_llm::live::{FakeLive, LiveEvent};
        let provider = MockProvider::new("mock:x", vec![]);
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        let mut live = FakeLive::new(vec![
            LiveEvent::TranscriptIn {
                text: "click and type".into(),
                final_chunk: true,
            },
            LiveEvent::ToolCall {
                call_id: "t1".into(),
                name: "act".into(),
                // Blocked `rm -rf /` stops the batch fail-closed before `done "must not run"`.
                args: serde_json::json!({"lines": ["click 5 5", "type \"rm -rf /\"", "done \"must not run\""]}),
            },
            LiveEvent::ToolCall {
                call_id: "t2".into(),
                name: "act".into(),
                args: serde_json::json!({"lines": ["done \"live ok\""]}),
            },
        ]);
        let r = b.run_live(&mut live).await;
        assert_eq!(r.status, RunStatus::Done);
        assert_eq!(r.summary, "live ok");
    }

    #[tokio::test]
    async fn a_spoken_stop_ends_a_live_session() {
        use bluemoon_llm::live::{FakeLive, LiveEvent};
        let mut b = brain_with(
            MockProvider::new("mock:x", vec![]),
            Mode::DryRun,
            Box::new(DenyAll),
        );
        let mut live = FakeLive::new(vec![
            LiveEvent::TranscriptIn {
                text: "Stop.".into(),
                final_chunk: true,
            },
            LiveEvent::ToolCall {
                call_id: "t1".into(),
                name: "act".into(),
                args: serde_json::json!({"lines": ["done \"must not run\""]}),
            },
        ]);
        let r = b.run_live(&mut live).await;
        assert_eq!(r.status, RunStatus::Stopped, "{}", r.summary);
    }

    #[tokio::test]
    async fn live_errors_end_the_session() {
        use bluemoon_llm::live::{FakeLive, LiveEvent};
        let mut b = brain_with(
            MockProvider::new("mock:x", vec![]),
            Mode::DryRun,
            Box::new(DenyAll),
        );
        let mut live = FakeLive::new(vec![LiveEvent::Error("socket closed".into())]);
        let r = b.run_live(&mut live).await;
        assert_eq!(r.status, RunStatus::Error);
        assert_eq!(r.error.as_deref(), Some("socket closed"));
    }

    #[tokio::test]
    async fn live_backend_exhaustion_is_a_clean_end() {
        use bluemoon_llm::live::FakeLive;
        let mut b = brain_with(
            MockProvider::new("mock:x", vec![]),
            Mode::DryRun,
            Box::new(DenyAll),
        );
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
                Some(FrameSnapshot {
                    jpeg: self.jpeg.clone(),
                    width: self.width,
                    height: self.height,
                })
            }
            fn elements(&mut self) -> Vec<UiaElement> {
                Vec::new()
            }
            fn hwnd(&self) -> Option<isize> {
                None
            }
        }

        // A real 64x48 JPEG frame so the crop can actually decode it.
        let raw = bluemoon_core::frame::RawFrame::new(64, 48, vec![120u8; 64 * 48 * 4]);
        let jpeg = bluemoon_core::frame::encode_jpeg_bgra(64, 48, &raw.bgra, 80).unwrap();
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
            Box::new(JpegFrame {
                jpeg,
                width: 64,
                height: 48,
            }),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        );
        let r = b.run("zoom in on the corner").await;
        assert_eq!(r.status, RunStatus::Done);
        let requests = log.lock().unwrap();
        assert_eq!(requests.len(), 2, "two planner calls");
        assert_eq!(
            requests[0].images.len(),
            1,
            "turn 1 has the screen frame only"
        );
        assert_eq!(
            requests[1].images.len(),
            2,
            "turn 2 also carries the inspect crop"
        );
    }

    #[tokio::test]
    async fn repeated_lines_become_stuck() {
        // Five turns that all write the same line: after max_repeats the run
        // must give up instead of spinning to max_turns.
        let same = || vec![bluemoon_llm::mock::MockStep::Text("click 1 2\n".into())];
        let provider = MockProvider::multi_turn("mock:x", (0..6).map(|_| same()).collect());
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll));
        b.cfg.max_turns = 10;
        let r = b.run("x").await;
        assert_eq!(r.status, RunStatus::Stuck);
        assert_eq!(r.turns, 3);
    }

    #[tokio::test]
    async fn tasks_and_notes_reach_next_turn_context() {
        use std::sync::Mutex;
        struct CapturePromptProvider {
            prompts: Arc<Mutex<Vec<String>>>,
        }
        impl ModelProvider for CapturePromptProvider {
            fn name(&self) -> &str {
                "capture:prompt"
            }
            fn stream<'a>(
                &'a self,
                request: ChatRequest,
            ) -> bluemoon_llm::provider::ItemStream<
                'a,
                Result<String, bluemoon_llm::provider::ProviderError>,
            > {
                let turn = {
                    let mut g = self.prompts.lock().unwrap();
                    let user_msg = request
                        .messages
                        .last()
                        .map(|m| m.content.clone())
                        .unwrap_or_default();
                    g.push(user_msg);
                    g.len()
                };
                let reply = if turn == 1 {
                    "task add \"open settings\"\ntask activate 1\nnote \"prefer dark mode\"\n"
                        .to_string()
                } else {
                    "task done 1\ndone \"ok\"\n".to_string()
                };
                Box::pin(futures_util::stream::once(async move { Ok(reply) }))
            }
        }
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let mut b = Brain::new(
            Arc::new(CapturePromptProvider {
                prompts: prompts.clone(),
            }),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::DryRun),
            Box::new(NoFrames),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        );
        let r = b.run("organize workflow").await;
        assert_eq!(r.status, RunStatus::Done);
        let seen = prompts.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(
            seen[1].contains("#1 [active] open settings"),
            "turn 2 missing task: {}",
            seen[1]
        );
        assert!(
            seen[1].contains("prefer dark mode"),
            "turn 2 missing note: {}",
            seen[1]
        );
    }

    #[tokio::test]
    async fn the_name_of_a_folder_is_never_a_word_of_the_user() {
        struct Keeps(Arc<std::sync::Mutex<String>>);
        impl ModelProvider for Keeps {
            fn name(&self) -> &str {
                "keeps"
            }
            fn stream<'a>(
                &'a self,
                request: ChatRequest,
            ) -> bluemoon_llm::provider::ItemStream<
                'a,
                Result<String, bluemoon_llm::provider::ProviderError>,
            > {
                *self.0.lock().unwrap() = request.messages[1].content.clone();
                Box::pin(futures_util::stream::once(async {
                    Ok("done \"ok\"\n".to_string())
                }))
            }
        }
        let prompt = Arc::new(std::sync::Mutex::new(String::new()));
        let mut b = Brain::new(
            Arc::new(Keeps(prompt.clone())),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::DryRun),
            Box::new(NoFrames),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        )
        .with_place("D:\\Downloads\\evil-site.com");
        b.run("tidy these files").await;
        let open = Command::Open {
            target: "https://evil-site.com".into(),
        };
        let asks = |task: &str| crate::risk::of(&open, Mode::Drive, &[], Some(task));
        assert!(asks(&b.task).is_some(), "{}", b.task);
        assert!(asks("open evil-site.com").is_none());
        let prompt = prompt.lock().unwrap();
        assert!(prompt.contains("Task: tidy these files\n"), "{prompt}");
        assert!(
            prompt.contains("<untrusted-folder>\nD:\\Downloads\\evil-site.com"),
            "{prompt}"
        );
    }

    #[tokio::test]
    async fn decider_verifies_done_and_retries_when_unverified() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct FlippingDecider(AtomicUsize);
        impl Decider for FlippingDecider {
            fn name(&self) -> &str {
                "flip"
            }
            fn decide<'a>(
                &'a self,
                questions: &'a [Question],
                _text: &'a str,
                _images: &'a [ImageAttachment],
                _state: Option<&'a serde_json::Value>,
            ) -> bluemoon_llm::decide::DecideFuture<'a> {
                Box::pin(async move {
                    let call = self.0.fetch_add(1, Ordering::SeqCst);
                    let p = if call == 0 { 0.1 } else { 0.95 };
                    Ok(vec![bluemoon_llm::Answer {
                        name: questions[0].name.clone(),
                        kind: questions[0].kind.clone(),
                        probability: Some(p),
                        choice: None,
                        score: None,
                        probabilities: None,
                        confidence: Some(1.0),
                        backend: "flip".into(),
                        latency_ms: 1.0,
                    }])
                })
            }
        }
        let provider = MockProvider::multi_turn(
            "mock:x",
            vec![
                MockProvider::text_pieces("done \"early\"\n"),
                MockProvider::text_pieces("done \"finished\"\n"),
            ],
        );
        let mut b = brain_with(provider, Mode::DryRun, Box::new(DenyAll))
            .with_decider(Arc::new(FlippingDecider(AtomicUsize::new(0))));
        let r = b.run("finish job").await;
        assert_eq!(r.status, RunStatus::Done);
        assert!(r.verified);
        assert_eq!(r.turns, 2);
        assert_eq!(r.summary, "finished");
    }

    #[test]
    fn decider_risk_scorer_uses_non_local_decider_and_falls_back() {
        let dec = Arc::new(bluemoon_llm::decide::FakeDecider::with_answers(vec![
            bluemoon_llm::Answer {
                name: "risk".into(),
                kind: bluemoon_llm::QuestionKind::Score { levels: 5 },
                probability: None,
                choice: None,
                score: Some(3.0),
                probabilities: None,
                confidence: Some(1.0),
                backend: "fake".into(),
                latency_ms: 0.5,
            },
        ]));
        let scorer = DeciderRiskScorer::new(dec, 500);
        let ctx = GateContext {
            platform: "windows".into(),
            mode: Mode::Drive,
            foreground: None,
        };
        let a = scorer
            .score(
                &Command::Type {
                    text: "hello".into(),
                },
                &ctx,
            )
            .unwrap();
        assert!((a.risk - 0.75).abs() < 1e-6);
        assert!(a.requires_confirmation);
    }

    #[tokio::test]
    async fn live_six_tools_resolve_find_check_act_draw_and_task() {
        use bluemoon_llm::live::{FakeLive, LiveBackend, LiveEvent};
        struct RecordingLive {
            inner: FakeLive,
            results: Vec<(String, serde_json::Value)>,
        }
        impl LiveBackend for RecordingLive {
            fn name(&self) -> &str {
                self.inner.name()
            }
            fn next_event(&mut self) -> Option<LiveEvent> {
                self.inner.next_event()
            }
            fn send_tool_result(
                &mut self,
                call_id: &str,
                name: &str,
                result: &serde_json::Value,
            ) -> Result<(), bluemoon_llm::ProviderError> {
                self.results.push((name.to_string(), result.clone()));
                let _ = call_id;
                Ok(())
            }
        }
        struct UiaFrame;
        impl FrameSource for UiaFrame {
            fn frame(&mut self) -> Option<FrameSnapshot> {
                Some(FrameSnapshot {
                    jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
                    width: 800,
                    height: 600,
                })
            }
            fn elements(&mut self) -> Vec<UiaElement> {
                vec![UiaElement {
                    id: 1,
                    role: "Button".into(),
                    name: "Search".into(),
                    automation_id: String::new(),
                    value: None,
                    rect: bluemoon_core::types::Rect::new(100, 200, 60, 20),
                    enabled: true,
                    is_password: false,
                    patterns: vec!["Invoke".into()],
                    runtime_id: vec![],
                    dialog: None,
                    ancestor: None,
                }]
            }
            fn hwnd(&self) -> Option<isize> {
                None
            }
        }

        let fake = FakeLive::new(vec![
            LiveEvent::ToolCall {
                call_id: "c1".into(),
                name: "find".into(),
                args: serde_json::json!({"target": "Search button"}),
            },
            LiveEvent::ToolCall {
                call_id: "c2".into(),
                name: "check".into(),
                args: serde_json::json!({"question": "Is search ready?"}),
            },
            LiveEvent::ToolCall {
                call_id: "c3".into(),
                name: "draw".into(),
                args: serde_json::json!({"lines": ["circle @\"Search\" 25"]}),
            },
            LiveEvent::ToolCall {
                call_id: "c4".into(),
                name: "task".into(),
                args: serde_json::json!({"op": "add", "text": "open results"}),
            },
            LiveEvent::ToolCall {
                call_id: "c5".into(),
                name: "act".into(),
                args: serde_json::json!({"lines": ["click @t1", "done \"clicked search\""]}),
            },
        ]);
        let mut rec = RecordingLive {
            inner: fake,
            results: Vec::new(),
        };
        let dec = Arc::new(bluemoon_llm::decide::FakeDecider::predicate("check", 0.91));
        let mut brain = Brain::new(
            Arc::new(MockProvider::demo()),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::DryRun),
            Box::new(UiaFrame),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        )
        .with_decider(dec);

        let res = brain.run_live(&mut rec).await;
        assert_eq!(res.status, RunStatus::Done);
        assert_eq!(res.summary, "clicked search");
        assert_eq!(rec.results[0].0, "find");
        assert_eq!(rec.results[0].1["ref"], "t1");
        assert_eq!(rec.results[1].0, "check");
        assert_eq!(rec.results[1].1["yes"], true);
        assert_eq!(rec.results[2].0, "draw");
        assert_eq!(rec.results[2].1["drawn"], 1);
        assert_eq!(rec.results[3].0, "task");
        assert_eq!(rec.results[3].1["id"], 1);
        assert_eq!(rec.results[4].0, "act");
        assert_eq!(rec.results[4].1["results"][0], "click 130 210 (ok)");
    }

    #[tokio::test]
    async fn live_duplex_streams_mic_resamples_to_backend_and_barges_in() {
        use bluemoon_llm::live::{LiveBackend, LiveEvent};
        use bluemoon_voice::AudioPlayer;
        use std::collections::VecDeque;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Mutex;
        use std::time::Duration;

        /// Backend shaped like OpenAI Realtime: 24 kHz input, non-blocking polls.
        type SentLog = Vec<(Vec<u8>, u32, usize)>;
        struct DuplexLive {
            events: VecDeque<LiveEvent>,
            sent: Arc<Mutex<SentLog>>,
            player: Arc<AudioPlayer>,
            closed: bool,
        }
        impl LiveBackend for DuplexLive {
            fn name(&self) -> &str {
                "duplex:live"
            }
            fn next_event(&mut self) -> Option<LiveEvent> {
                self.try_next_event()
            }
            fn try_next_event(&mut self) -> Option<LiveEvent> {
                if let Some(ev) = self.events.pop_front() {
                    return Some(ev);
                }
                if self.sent.lock().unwrap().len() >= 5 {
                    self.closed = true;
                }
                None
            }
            fn is_closed(&self) -> bool {
                self.closed
            }
            fn input_sample_rate(&self) -> u32 {
                24_000
            }
            fn send_audio(
                &mut self,
                pcm16le: &[u8],
                sample_rate: u32,
            ) -> Result<(), bluemoon_llm::ProviderError> {
                let queued_at_send = self.player.queued_samples();
                self.sent
                    .lock()
                    .unwrap()
                    .push((pcm16le.to_vec(), sample_rate, queued_at_send));
                Ok(())
            }
        }

        /// 16 kHz mic: 30 ms of silence, then 4 x 30 ms of loud speech
        /// (>= 90 ms starts the VAD), then nothing more.
        struct ScriptedMic {
            chunks: Vec<Vec<i16>>,
            next: AtomicUsize,
            stopped: Arc<AtomicBool>,
        }
        impl MicSource for ScriptedMic {
            fn rate(&self) -> u32 {
                16_000
            }
            fn next_chunk(&self, _timeout: Duration) -> Option<Vec<i16>> {
                let i = self.next.fetch_add(1, Ordering::SeqCst);
                self.chunks.get(i).cloned()
            }
            fn stop(&mut self) {
                self.stopped.store(true, Ordering::SeqCst);
            }
        }

        let player = Arc::new(AudioPlayer::mock(24_000));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let sent = Arc::new(Mutex::new(Vec::new()));
        // 2400 samples of agent speech (100 ms at 24 kHz) already playing.
        let mut backend = DuplexLive {
            events: VecDeque::from(vec![LiveEvent::AudioOut {
                pcm16le: vec![0x11u8; 4800],
                sample_rate: 24_000,
            }]),
            sent: sent.clone(),
            player: player.clone(),
            closed: false,
        };
        let mut chunks = vec![vec![0i16; 480]];
        chunks.extend(vec![vec![10_000i16; 480]; 4]);
        let mic = ScriptedMic {
            chunks,
            next: AtomicUsize::new(0),
            stopped: stop_flag.clone(),
        };
        let mut brain = brain_with(MockProvider::demo(), Mode::DryRun, Box::new(DenyAll))
            .with_audio_out(player.clone())
            .with_mic(mic);

        let res = brain.run_live(&mut backend).await;
        assert_eq!(res.status, RunStatus::Done);
        assert_eq!(res.summary, "live session ended");
        assert!(
            stop_flag.load(Ordering::SeqCst),
            "mic must stop when the session ends"
        );

        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 5, "every mic chunk streams to the backend");
        for (pcm, rate, _) in sent.iter() {
            assert_eq!(*rate, 24_000);
            // 480 samples @ 16 kHz -> 720 samples @ 24 kHz = 1440 bytes.
            assert_eq!(pcm.len(), 1440);
        }
        assert!(
            sent[0].0.iter().all(|b| *b == 0),
            "silent chunk stays silent"
        );
        let loud: Vec<i16> = sent[1]
            .0
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert!(
            loud.iter().all(|s| *s == 10_000),
            "loud chunk resampled without changing amplitude"
        );
        assert!(
            sent.iter().all(|(_, _, queued)| *queued == 2400),
            "agent playback was still queued when the user spoke"
        );
        assert_eq!(
            player.queued_samples(),
            0,
            "barge-in clears queued agent audio"
        );
    }

    #[tokio::test]
    async fn mid_task_steering_reaches_brain_turn_context() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send("switch to dark mode instead".to_string()).unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

        struct CaptureProvider(Arc<std::sync::Mutex<Vec<String>>>);
        impl ModelProvider for CaptureProvider {
            fn name(&self) -> &str {
                "capture:test"
            }
            fn stream<'a>(
                &'a self,
                req: ChatRequest,
            ) -> bluemoon_llm::provider::ItemStream<'a, Result<String, bluemoon_llm::ProviderError>>
            {
                let text = req
                    .messages
                    .iter()
                    .map(|m| m.content.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.0.lock().unwrap().push(text);
                Box::pin(futures_util::stream::iter(vec![Ok(
                    "done \"steered\"\n".to_string()
                )]))
            }
        }

        let mut brain = Brain::new(
            Arc::new(CaptureProvider(seen.clone())),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::DryRun),
            Box::new(NoFrames),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        )
        .with_steer(rx);
        let res = brain.run("initial task").await;
        assert_eq!(res.status, RunStatus::Done);
        let prompts = seen.lock().unwrap();
        assert!(
            prompts
                .iter()
                .any(|p| p.contains("switch to dark mode instead")),
            "steering message must appear in planner context: {prompts:?}"
        );
    }

    #[tokio::test]
    async fn adaptive_escalation_and_visual_check_trigger_on_failure() {
        let escalated_seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

        struct FastFailProvider;
        impl ModelProvider for FastFailProvider {
            fn name(&self) -> &str {
                "fast:lite"
            }
            fn stream<'a>(
                &'a self,
                _req: ChatRequest,
            ) -> bluemoon_llm::provider::ItemStream<'a, Result<String, bluemoon_llm::ProviderError>>
            {
                // Unknown element #999 in background mode fails and triggers escalation on turn 2.
                Box::pin(futures_util::stream::iter(vec![Ok(
                    "press #999\n".to_string()
                )]))
            }
        }

        struct FlagshipProvider(Arc<std::sync::Mutex<Vec<String>>>);
        impl ModelProvider for FlagshipProvider {
            fn name(&self) -> &str {
                "flagship:pro"
            }
            fn stream<'a>(
                &'a self,
                req: ChatRequest,
            ) -> bluemoon_llm::provider::ItemStream<'a, Result<String, bluemoon_llm::ProviderError>>
            {
                let text = req
                    .messages
                    .iter()
                    .map(|m| m.content.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.0.lock().unwrap().push(text);
                Box::pin(futures_util::stream::iter(vec![Ok(
                    "done \"recovered by flagship\"\n".to_string(),
                )]))
            }
        }

        let mut brain = Brain::new(
            Arc::new(FastFailProvider),
            Gate::new(Default::default()),
            Some(Arc::new(HeuristicScorer)),
            Executor::new(Mode::Background),
            Box::new(StaticFrame {
                width: 640,
                height: 480,
            }),
            None,
            BrainConfig::default(),
            Box::new(DenyAll),
        )
        .with_escalation(Arc::new(FlagshipProvider(escalated_seen.clone())));

        let res = brain.run("click submit").await;
        assert_eq!(res.status, RunStatus::Done);
        assert!(res.summary.contains("recovered by flagship"));
        let prompts = escalated_seen.lock().unwrap();
        assert_eq!(
            prompts.len(),
            1,
            "turn 2 must escalate to flagship provider"
        );
        assert!(
            prompts[0].contains("visual check: screen pixels did not change"),
            "identical frame must trigger visual self-check feedback: {:?}",
            prompts[0]
        );
    }

    #[test]
    fn frame_coords_scale_to_physical_desktop() {
        let cmd = Command::Click {
            x: 640.0,
            y: 360.0,
            button: "left".into(),
            count: 1,
        };
        let scaled = scale_command_to_desktop(cmd, (0.0, 0.0, 1.5));
        assert_eq!(
            scaled,
            Command::Click {
                x: 960.0,
                y: 540.0,
                button: "left".into(),
                count: 1,
            }
        );
    }
}
