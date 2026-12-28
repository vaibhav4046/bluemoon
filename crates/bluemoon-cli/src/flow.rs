//! Voice flow: dictation into any app, hands-free or hold-to-talk.
//!
//! Plain speech goes into the focused field. Speech that starts with the wake
//! words goes to the agent, through the same safety gate as typed tasks.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::phrases::*;
use crate::repair::{known_address, repair};
use crate::session::{record, record_line, Session};
use crate::stream::{in_context, is_command, opens, Progress};
use crate::words::{key, message};
use bluemoon_core::config::BlueMoonConfig;
use bluemoon_mcp::DesktopControl;
use bluemoon_overlay::{CompanionState, Overlay};
use bluemoon_voice::{EnergyVad, LocalOnnxStt, MicCapture, SttProvider, VadEvent};

/// Silence that ends an utterance. A short value makes text appear sooner.
const HANGOVER_MS: f64 = 650.0;
/// New audio needed before the next look at an unfinished sentence.
pub(crate) const PARTIAL_EVERY_S: f64 = 0.3;
/// Command mode needs enough silence for natural phrasing without abrupt cutoffs.
const COMMAND_HANGOVER_MS: f64 = 550.0;
/// No rule knows the words yet, so the user can still be speaking.
const BREATH_HANGOVER_MS: f64 = 1100.0;
/// The user thinks about the next words of an unfinished sentence.
const OPEN_ENDED_HANGOVER_MS: f64 = 1600.0;
/// Silence that starts the look ahead. Shorter gaps are inside words.
const AHEAD_MS: f64 = 90.0;
/// After a command or the words "Blue Moon", other words can still be for Blue
/// Moon during this time. Later, talk in the room stays on this PC and gets no
/// answer: only known commands and "Blue Moon, ..." work.
const ATTENTION: Duration = Duration::from_secs(45);
/// Below this level there is no voice, only the room. The speech model writes
/// "Thank you" for silence, and such words must not go to a model.
const SILENCE_DBFS: f64 = -58.0;
/// A voice below this level is hard to understand.
const QUIET_MIC_DBFS: f64 = -48.0;
/// Audio shorter than this is a click or a cough.
const MIN_UTTERANCE_S: f64 = 0.35;

/// Audio for the worker: a sentence in progress, or a finished one. The flag
/// says that the PC played sound at the same time. `id` names the sentence.
enum Heard {
    Partial(Vec<i16>, bool, u64),
    /// The number is where the voice stopped, in samples.
    /// The time is when the voice stopped.
    Final(Vec<i16>, bool, usize, u64, Instant),
}

/// Actions that do something on the PC. Played audio must not give them.
/// Plain text and "stop" stay allowed.
fn needs_a_person(action: &Action) -> bool {
    matches!(
        action,
        Action::Command(_) | Action::Press(_) | Action::Bullet(_) | Action::Undo
    )
}

/// Sound louder than this on the output is something that plays.
const PLAYING_DBFS: f64 = -45.0;

#[derive(Debug, Clone, Default)]
pub struct FlowOptions {
    /// Record only while Right Ctrl is down.
    pub hold: bool,
    /// Print the text. Do not type it or run commands.
    pub dry_run: bool,
    pub overlay: bool,
    /// A WAV file in place of the microphone. The loop ends after it.
    pub recording: Option<std::path::PathBuf>,
    /// One typed sentence in place of the microphone and the speech engine. It
    /// then goes the way of a heard sentence, for tests with the same input.
    pub say: Option<String>,
}

/// How long `say` listens to silence, so that the task has time to run.
const SAY_SECONDS: usize = 120;

/// The speech engine of `say`: every utterance is the typed sentence.
struct Typed(String);

impl SttProvider for Typed {
    fn name(&self) -> &str {
        "typed"
    }
    fn transcribe<'a>(&'a self, _: &'a [i16], _: u32) -> bluemoon_voice::stt::SttFuture<'a> {
        let said = self.0.clone();
        Box::pin(async move { Ok(said) })
    }
}

/// A short sound that is loud enough to count as speech.
fn typed_utterance(rate: u32) -> Vec<i16> {
    (0..rate / 2)
        .map(|n| if n & 64 == 0 { 3000 } else { -3000 })
        .collect()
}

/// The speech engine. Dictation uses the on-device model first: it is fast and
/// no audio leaves the PC. Else the configured engine, else Windows speech.
pub(crate) fn speech(cfg: &BlueMoonConfig) -> Result<Box<dyn SttProvider>, String> {
    // "online:provider:model" sends the voice to that service. Without this
    // word the voice stays on the PC, whatever model the settings name.
    if let Some(spec) = cfg.model.stt.trim().strip_prefix("online:") {
        return bluemoon_voice::resolve_stt(spec, cfg).map_err(|e| e.to_string());
    }
    let chosen = Some(cfg.model.stt.trim()).filter(|s| s.starts_with("sherpa:"));
    if chosen.is_some() || LocalOnnxStt::available() {
        let lang = Some(cfg.voice.language.as_str()).filter(|s| !s.is_empty());
        return Ok(Box::new(LocalOnnxStt::from_spec(chosen, lang)?));
    }
    let spec = match cfg.model.stt.trim() {
        "" | "local" => "native",
        other => other,
    };
    bluemoon_voice::resolve_stt(spec, cfg).map_err(|e| e.to_string())
}

/// The keys to hold, from `voice.push_to_talk`. Right Ctrl if it names none.
fn hold_keys(setting: &str) -> Vec<u16> {
    const RIGHT_CTRL: u16 = 0xA3;
    let setting = setting.trim().to_ascii_lowercase();
    // "ctrl+space" was the old default and nothing read it.
    if setting.is_empty() || setting == "ctrl+space" {
        return vec![RIGHT_CTRL];
    }
    let keys: Option<Vec<u16>> = setting
        .split('+')
        .map(|name| match name.trim() {
            "rightctrl" | "rctrl" => Some(RIGHT_CTRL),
            "rightalt" | "ralt" => Some(0xA5),
            "rightshift" | "rshift" => Some(0xA1),
            other => bluemoon_input::keys::vk(other).map(|k| k.code),
        })
        .collect();
    keys.unwrap_or_else(|| vec![RIGHT_CTRL])
}

#[cfg(windows)]
fn hold_key_down(keys: &[u16]) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: reads the key state, no preconditions.
    keys.iter()
        .all(|k| unsafe { GetAsyncKeyState(i32::from(*k)) } < 0)
}

#[cfg(not(windows))]
fn hold_key_down(_: &[u16]) -> bool {
    false
}

/// FR-VOICE-01: When a task is actively running, ignore off-topic room
/// chatter unless the user uses the wake word, holds the push-to-talk key,
/// says "stop", or the decider reports confidence >= 0.75.
pub fn addressed_to_agent(text: &str, hold_key: bool, decider_confidence: Option<f64>) -> bool {
    if hold_key {
        return true;
    }
    let low = text.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    if low.contains("blue moon")
        || low.contains("bluemoon")
        || low == "stop"
        || low == "cancel"
        || low == "pause"
    {
        return true;
    }
    decider_confidence.is_some_and(|c| c >= 0.75)
}

/// Warm UIA and HTTP client metadata in the background on speech onset or
/// hold-key press so turn 1 avoids cold initialization.
pub fn prewarm(cfg: &BlueMoonConfig) {
    if !cfg.voice.prewarm_on_vad {
        return;
    }
    std::thread::spawn(|| {
        #[cfg(windows)]
        {
            let _ = bluemoon_core::winlist::foreground();
        }
        let _ = bluemoon_llm::http::shared_client();
    });
}

/// Watches what the PC plays. It follows a change of the output device.
pub(crate) struct OutputWatch {
    capture: Option<MicCapture>,
    /// A new capture, when Windows plays through another device now.
    changed: std::sync::mpsc::Receiver<Option<MicCapture>>,
    /// The helper thread ends when this is gone.
    _alive: Arc<()>,
}

fn watch_output() -> Option<MicCapture> {
    match MicCapture::start_loopback() {
        Ok(c) => Some(c),
        Err(e) => {
            // Unknown is treated as playing: the right Ctrl key still works.
            eprintln!("cannot watch the PC's sound ({e}). Hold right Ctrl for commands.");
            None
        }
    }
}

impl OutputWatch {
    pub(crate) fn start() -> Self {
        let (tx, changed) = std::sync::mpsc::channel();
        let alive = Arc::new(());
        let is_used = Arc::downgrade(&alive);
        // On a busy PC, Windows needs seconds for the name of the device. The
        // thread that listens would lose words in that time, so another one asks.
        std::thread::spawn(move || {
            let mut device = bluemoon_voice::mic::output_name();
            while is_used.upgrade().is_some() {
                std::thread::sleep(Duration::from_secs(3));
                let now = bluemoon_voice::mic::output_name();
                if now != device {
                    device = now;
                    if tx.send(watch_output()).is_err() {
                        return;
                    }
                }
            }
        });
        Self {
            capture: watch_output(),
            changed,
            _alive: alive,
        }
    }

    /// True when sound plays now, or when that cannot be known.
    pub(crate) fn playing(&mut self) -> bool {
        if let Some(capture) = self.changed.try_iter().last() {
            self.capture = capture;
        }
        let Some(capture) = &self.capture else {
            return true;
        };
        // Loopback sends nothing while nothing plays.
        let mut heard = false;
        while let Some(chunk) = capture.next_chunk(Duration::ZERO) {
            heard |= bluemoon_voice::rms_dbfs(&chunk) > PLAYING_DBFS;
        }
        heard
    }
}

/// A microphone that Windows keeps quiet is the most usual reason for wrong
/// words. Ask, because the volume is a setting of the user.
fn offer_louder_mic(overlay: &Overlay) {
    use bluemoon_voice::mic_volume;
    const GOOD: f32 = 0.95;
    let Some(volume) = mic_volume::get().filter(|v| v.is_low()) else {
        return;
    };
    let now = if volume.muted {
        "Your microphone is muted.".to_string()
    } else {
        format!("Your microphone is at {:.0} %.", volume.level * 100.0)
    };
    record_line(&now);
    let question = format!("{now} Make it louder?");
    if overlay.ask(&question, Duration::from_secs(60)) == Some(true) && mic_volume::set(GOOD) {
        overlay.set_pill(CompanionState::Done, "The microphone is louder now.");
        record_line("microphone volume set to 95 %");
    }
}

/// Run from the terminal until the process stops.
pub fn run(opts: FlowOptions, cfg: BlueMoonConfig) -> i32 {
    let desktop = Arc::new(crate::desktop::LocalDesktop::new(cfg.clone()));
    if !opts.dry_run {
        let _ = desktop.set_mode("drive");
    }
    let overlay = if opts.overlay {
        Overlay::start().ok().map(Arc::new)
    } else {
        None
    };
    desktop.set_overlay(overlay.clone());
    let never = AtomicBool::new(false);
    let report = |ready: Result<(), String>| {
        if let Err(e) = ready {
            eprintln!("{e}");
        }
    };
    match listen(opts, &cfg, desktop, overlay, &never, report) {
        Ok(()) => 0,
        Err(_) => 2,
    }
}

/// Two or more steps in one sentence: work for the screen agent. The model that
/// reads the meaning cannot make one command of it, and it costs about 3 s.
pub(crate) fn is_many_steps(task: &str) -> bool {
    const VERBS: &[&str] = &[
        "add", "choose", "click", "close", "compress", "copy", "cut", "delete", "find", "fix",
        "go", "join", "look", "make", "move", "open", "play", "press", "rename", "replace", "save",
        "scroll", "search", "select", "show", "sort", "start", "submit", "turn", "type", "write",
    ];
    let said = key(task);
    let words: Vec<&str> = said.split(' ').collect();
    words.windows(2).enumerate().any(|(at, pair)| {
        // "and roll" is not a step, "and then open" and "and play" are.
        at > 0 && ["and", "then"].contains(&pair[0]) && VERBS.contains(&pair[1])
    })
}

/// A sentence this long is not one instant command. Polite words do not count,
/// and a sentence about the sound or a window can still be one command: there
/// the model decides.
pub(crate) fn is_long(task: &str) -> bool {
    const INSTANT: &[&str] = &[
        "volume",
        "sound",
        "loud",
        "louder",
        "quiet",
        "quieter",
        "mute",
        "unmute",
        "pause",
        "music",
        "song",
        "track",
        "window",
        "windows",
        "tab",
        "tabs",
        "scroll",
        "zoom",
        "screenshot",
        "fullscreen",
        "minimize",
        "maximize",
    ];
    let said = key(&crate::edit::plain(task));
    let words: Vec<&str> = said.split(' ').collect();
    words.len() >= 9 && !words.iter().any(|w| INSTANT.contains(w))
}

/// True when `task` is handled deterministically by local rules without calling
/// the context-aware intent model.
pub(crate) fn is_direct_rule(task: &str) -> bool {
    let k = key(task);
    if close_target(&k).is_some()
        || crate::edit::keys(task).is_some()
        || crate::edit::tabs(task).is_some()
        || crate::autostart::parse(&k).is_some()
        || crate::update::is_asked(&k)
        || crate::update::is_install_asked(&k)
        || crate::captions::parse(&k).is_some()
        || is_guide(&k)
        || file_ask(task).is_some()
        || at_pointer(&k)
        || crate::local::parse(task).is_some()
        || crate::everyday::parse(task).is_some()
        || open_many(&k).is_some()
        || crate::compose::parse(task).is_some()
        || crate::voice_ui::parse(task).is_some()
    {
        return true;
    }
    let ctx = bluemoon_core::instant::InstantCtx {
        frame: None,
        pointer: None,
        platform: "windows",
    };
    let mut state = bluemoon_core::instant::InstantState::default();
    if let Some(lines) = bluemoon_core::instant::match_instant(&k, &ctx, &mut state, 0) {
        let all_known = lines.iter().all(|line| match line.strip_prefix("open ") {
            Some(raw) => {
                let target = raw.trim().trim_matches('"');
                let low = target.to_ascii_lowercase();
                if low.starts_with("http://")
                    || low.starts_with("https://")
                    || low.starts_with("mailto:")
                    || low.starts_with("ms-")
                    || crate::executor::resolve_open_target(target) != target
                {
                    return true;
                }
                let (name, _) = crate::apps::want(target);
                let apps = crate::apps::installed();
                crate::apps::is_known(name, apps)
                    || crate::apps::best(name, apps).is_some()
                    || bluemoon_core::winlist::find_window(name).is_some()
            }
            None => true,
        });
        if all_known {
            return true;
        }
    }
    false
}

/// The window in front, when its text may be read: only after the user agreed,
/// and never of a private application. This question is not asked here: a task
/// asks it.
#[cfg(windows)]
fn front_to_read(
    cfg: &BlueMoonConfig,
    only_app: Option<&str>,
) -> Option<bluemoon_core::winlist::WindowInfo> {
    bluemoon_core::winlist::foreground()
        .filter(|w| !crate::consent::is_hidden(&w.exe, &cfg.capture.exclude_apps))
        .filter(|w| only_app.is_none_or(|only| w.exe.eq_ignore_ascii_case(only)))
        .filter(|_| crate::consent::is_given(cfg, |_| false))
}

/// True when the words so far can be a task in the window that is in front.
/// "Open ..." brings another window, and talk in the room is no task.
fn is_about_the_front(words: &str, is_named: bool, is_attentive: bool) -> bool {
    let words = key(words);
    let first = words.split(' ').next().unwrap_or_default();
    (is_named || is_attentive) && !["open", "go", "switch", "launch", "start"].contains(&first)
}

/// Collect foreground window title/exe, visible non-password UI control names,
/// and recent turn summaries for the intent model.
fn gather_intent_context(
    recent_turns: &std::collections::VecDeque<String>,
    cfg: &BlueMoonConfig,
    only_app: Option<&str>,
) -> crate::intent::IntentContext {
    let mut ctx = crate::intent::IntentContext {
        recent_turns: recent_turns.iter().cloned().collect(),
        ..Default::default()
    };
    #[cfg(windows)]
    if let Some(fg) = front_to_read(cfg, only_app) {
        let since = crate::ahead::since(&fg);
        ctx.window_title = (!fg.title.is_empty()).then_some(fg.title);
        ctx.window_exe = (!fg.exe.is_empty()).then_some(fg.exe);
        if let Ok(engine) = bluemoon_uia::engine::UiaEngine::shared() {
            // A window that hangs must not hold the next "stop".
            let limit = Duration::from_millis(500);
            let look = bluemoon_uia::engine::Look {
                max: 80,
                within: Some(limit),
                since,
                ..Default::default()
            };
            if let Ok(table) = engine.look_within(fg.hwnd, look, limit * 2) {
                let elements = table.elements;
                const ROLES: &[&str] = &[
                    "Button",
                    "Hyperlink",
                    "TabItem",
                    "MenuItem",
                    "ListItem",
                    "TreeItem",
                    "Edit",
                ];
                let mut seen = std::collections::HashSet::new();
                for el in elements {
                    if el.is_password || !el.enabled || !ROLES.contains(&el.role.as_str()) {
                        continue;
                    }
                    let name = el.name.trim();
                    if name.is_empty() || name.len() > 60 {
                        continue;
                    }
                    if seen.insert(name.to_ascii_lowercase()) {
                        ctx.visible_controls.push(name.to_string());
                        if ctx.visible_controls.len() >= 30 {
                            break;
                        }
                    }
                }
            }
        }
    }
    ctx
}

fn push_turn(recent_turns: &mut std::collections::VecDeque<String>, heard: &str, resolved: &str) {
    if recent_turns.len() >= 4 {
        recent_turns.pop_front();
    }
    recent_turns.push_back(format!("User: {} -> {}", heard.trim(), resolved.trim()));
}

/// A model call about one sentence must not hold a "stop" that comes after it.
/// Then the task stops at once, the sentences before the stop go, and the answer
/// is `None`. All other words wait in the queue for their turn.
fn unless_a_stop_comes<T>(
    runtime: &tokio::runtime::Runtime,
    queue: &mut (&mpsc::Receiver<Heard>, &mut VecDeque<Heard>),
    (stt, rate): (&dyn SttProvider, u32),
    is_stop: impl Fn(&str) -> bool,
    desktop: &dyn DesktopControl,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    let (rx, later) = queue;
    let stop_comes = async {
        loop {
            let Ok(heard) = rx.try_recv() else {
                tokio::time::sleep(Duration::from_millis(15)).await;
                continue;
            };
            // Into the queue first: the sentence stays when `work` ends now.
            later.push_back(heard);
            if let Some(Heard::Final(utterance, ..)) = later.back() {
                let said = stt.transcribe(utterance, rate).await;
                if said.is_ok_and(|words| is_stop(&words)) {
                    return;
                }
            }
        }
    };
    let done = runtime.block_on(async {
        tokio::select! {
            biased;
            done = work => Some(done),
            () = stop_comes => None,
        }
    });
    if done.is_none() {
        // Stopping is safe, so its result needs no message.
        let _ = desktop.stop();
        let stop = later.pop_back();
        later.retain(|heard| matches!(heard, Heard::Partial(..)));
        later.extend(stop);
    }
    done
}

/// Does the second ear get this sentence? A short one can be a "stop".
fn ear_takes(voiced: usize, rate: u32, awake: bool) -> bool {
    // After "stop listening" nothing is heard.
    awake && voiced as f64 <= crate::ear::AT_MOST_S * f64::from(rate)
}

/// What a "stop" of the second ear does.
fn stop_by_voice(desktop: &dyn DesktopControl, refuse: &dyn Fn()) {
    // Stopping is safe, so its result needs no message.
    let _ = desktop.stop();
    // An open question gets a "no": a later "yes" must not approve it.
    refuse();
}

/// A task or a live session runs.
fn is_working(desktop: &dyn DesktopControl) -> bool {
    desktop.live_active()
        || desktop
            .tasks()
            .is_ok_and(|tasks| tasks.iter().any(|t| t.status == "running"))
}

/// A sentence that ends the work of a model call.
fn is_stop_said(words: &str, awake: bool, control: bool) -> bool {
    awake
        && (route_in(words, awake, control) == Action::Stop || crate::phrases::is_stop_order(words))
}

/// Listen until `stop` is set. `ready` gets the result of the start one time.
pub fn listen(
    opts: FlowOptions,
    cfg: &BlueMoonConfig,
    desktop: Arc<dyn DesktopControl>,
    overlay: Option<Arc<Overlay>>,
    stop: &AtomicBool,
    ready: impl FnOnce(Result<(), String>),
) -> Result<(), String> {
    let mut length = None;
    let stt = match &opts.say {
        Some(said) => Ok(Box::new(Typed(said.clone())) as Box<dyn SttProvider>),
        None => speech(cfg),
    };
    let started = stt.and_then(|stt| {
        if opts.say.is_some() {
            length = Some(Duration::from_secs(SAY_SECONDS as u64));
            let silence = vec![0; SAY_SECONDS * 16_000];
            return Ok((stt, MicCapture::from_recording(silence, 16_000)));
        }
        let mic = match &opts.recording {
            Some(path) => {
                let (samples, rate) = bluemoon_voice::read_wav(path).map_err(|e| e.to_string())?;
                length = Some(Duration::from_secs_f64(
                    samples.len() as f64 / f64::from(rate) + 3.0,
                ));
                MicCapture::from_recording(samples, rate)
            }
            None => MicCapture::start_named(&cfg.voice.microphone)
                .map_err(|e| format!("microphone: {e}"))?,
        };
        Ok((stt, mic))
    });
    let (stt, mic) = match started {
        Ok(pair) => pair,
        Err(e) => {
            ready(Err(e.clone()));
            return Err(e);
        }
    };
    // The first "open ..." must not wait for the Start menu list.
    crate::apps::warm();
    ready(Ok(()));
    let is_test = opts.recording.is_some() || opts.say.is_some();
    if cfg.voice.tell_updates && !is_test && !opts.dry_run {
        let overlay = overlay.clone();
        std::thread::spawn(move || {
            if let (Some(news), Some(ov)) = (crate::update::news(), overlay) {
                ov.set_pill(CompanionState::Done, news.as_str());
            }
        });
    }
    let rate = mic.rate();
    let show = move |ov: &Option<Arc<Overlay>>, state, text: &str| {
        if let Some(ov) = ov {
            ov.set_pill(state, text);
        }
    };
    // The words of the person, the whole sentence at once.
    let hear = |ov: &Option<Arc<Overlay>>, text: &str| {
        if let Some(ov) = ov {
            ov.set_pill(CompanionState::Listening, "");
            ov.set_heard(text);
        }
    };
    let stt: Arc<dyn SttProvider> = Arc::from(stt);
    // The second ear: "stop" is heard also while the worker is held.
    let sign = Arc::new(crate::ear::Sign::default());
    let ear = {
        let (desktop, overlay) = (desktop.clone(), overlay.clone());
        crate::ear::start(
            stt.clone(),
            crate::ear::backup(stt.as_ref(), cfg),
            rate,
            sign.clone(),
            {
                let (desktop, overlay) = (desktop.clone(), overlay.clone());
                let sign = sign.clone();
                move || {
                    sign.is_busy()
                        || is_working(desktop.as_ref())
                        || overlay.as_ref().is_some_and(|o| o.is_asking())
                }
            },
            move || {
                println!("        stop (heard while busy)");
                stop_by_voice(desktop.as_ref(), &|| {
                    if let Some(ov) = &overlay {
                        ov.refuse();
                    }
                });
                if let Some(ov) = &overlay {
                    ov.set_pill(CompanionState::Paused, "Stopped");
                }
            },
        )
    };
    let worker_sign = sign.clone();
    let worker_stt = stt.clone();

    // Transcription runs on its own thread so the microphone never waits.
    let (tx, rx) = mpsc::channel::<Heard>();
    // True while the worker looks at partial audio, so partials never queue up.
    let busy = Arc::new(AtomicBool::new(false));
    let worker_busy = busy.clone();
    // Hands-free starts in command mode, so no key or click is necessary.
    let control = Arc::new(AtomicBool::new(!opts.hold));
    let worker_control = control.clone();
    // The sentence in progress needs more words, so a pause does not end it.
    let pause = Arc::new(AtomicU32::new(0));
    let worker_pause = pause.clone();
    let worker_overlay = overlay.clone();
    let engine = stt.name().to_string();
    let dry_run = opts.dry_run;
    // A held key would turn live text and backspace into shortcuts.
    let live_typing = !opts.hold && !opts.dry_run;
    // A fast model reads the sentences that no rule knows.
    // Until the local model has loaded, the rival answers.
    let _local_model = crate::local_model::start(cfg);
    let mut models = crate::intent::providers(cfg);
    let mut planner = desktop.current_planner();
    let settings = cfg.clone();
    // Set when dictation stops, so queued speech is not typed afterwards.
    let closed = Arc::new(AtomicBool::new(false));
    let worker_closed = closed.clone();
    let worker = std::thread::spawn(move || {
        let runtime = match tokio::runtime::Runtime::new() {
            Ok(r) => r,
            Err(e) => return eprintln!("runtime: {e}"),
        };
        if let (false, Some(first)) = (settings.model.intent.is_empty(), models.first()) {
            runtime.spawn(crate::intent::warm_up(first.clone()));
        }
        let stt = worker_stt;
        let sign = worker_sign;
        let mut session = Session::new(worker_control, worker_overlay.clone());
        let mut opened: Option<String> = None;
        let mut progress = Progress::default();
        let mut told_quiet = false;
        // The last time that the user surely spoke to Blue Moon.
        let mut spoken_to = Instant::now();
        let mut memory = crate::memory::Memory::load();
        // The text of the last look, and how much audio it had.
        let mut ahead: Option<(u64, usize, String)> = None;

        let mut recent_turns: std::collections::VecDeque<String> =
            std::collections::VecDeque::with_capacity(4);
        // The sentence in which the window was already read.
        let mut read_in: Option<u64> = None;
        // Sentences that came while a model call ran.
        let mut later = VecDeque::new();
        while let Some(heard) = {
            // The last sentence can have been "stop listening".
            sign.set_awake(session.awake);
            later.pop_front().or_else(|| rx.recv().ok())
        } {
            let (utterance, voiced_end, over_audio, id, spoke_at) = match heard {
                Heard::Partial(u, played, id) => {
                    prewarm(&settings);
                    // The person still speaks: count from these words.
                    (u, None, played, id, Instant::now())
                }
                Heard::Final(u, played, voiced, id, at) => (u, Some(voiced), played, id, at),
            };
            // A "stop" that the ear hears ends this sentence too.
            let stops = sign.now();
            let level = bluemoon_voice::rms_dbfs(&utterance);
            if level < SILENCE_DBFS || sign.is_dropped(id) {
                worker_busy.store(false, Ordering::SeqCst);
                continue;
            }
            // The last look already had every word: use its text at once.
            let ready = ahead.take().filter(|(same, samples, _)| {
                *same == id && voiced_end.is_some_and(|end| *samples >= end)
            });
            let asked = Instant::now();
            let read = match ready {
                Some((_, _, text)) => Some(Ok(text)),
                None => runtime.block_on(async {
                    tokio::select! {
                        read = stt.transcribe(&utterance, rate) => Some(read),
                        () = sign.stop_after(stops) => None,
                    }
                }),
            };
            let Some(read) = read else {
                worker_busy.store(false, Ordering::SeqCst);
                continue;
            };
            // Where the time goes before a command: waiting for this turn, then hearing.
            println!(
                "        heard: {} ms after the last word, {} ms to hear",
                spoke_at.elapsed().as_millis(),
                asked.elapsed().as_millis()
            );
            let mut text = match read {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("speech-to-text: {e}");
                    worker_busy.store(false, Ordering::SeqCst);
                    continue;
                }
            };
            if worker_closed.load(Ordering::SeqCst) {
                break;
            }
            if voiced_end.is_none() {
                let control_now = session.control.load(Ordering::SeqCst);
                let wait = if is_open_ended(&text) {
                    OPEN_ENDED_HANGOVER_MS
                } else if control_now && words_for_us(&text, true).is_some_and(|t| !is_complete(&t))
                {
                    BREATH_HANGOVER_MS
                } else {
                    0.0
                };
                worker_pause.store(wait as u32, Ordering::SeqCst);
                ahead = Some((id, utterance.len(), text.clone()));
                if session.awake {
                    hear(&worker_overlay, &text);
                    if live_typing && !session.control.load(Ordering::SeqCst) {
                        session.hear_live(&text);
                    }
                    // Parts of the sentence that are complete run now.
                    let ours = words_for_us(&text, session.control.load(Ordering::SeqCst));
                    if let Some(ours) = ours.filter(|_| !over_audio) {
                        for part in progress.ready(id, &ours) {
                            println!("      while you speak  {part:?}");
                            let part = repair(&part).unwrap_or(part);
                            let part = in_context(&part, opened.as_deref());
                            if !dry_run {
                                if let Err(e) =
                                    session.step(&part, opened.as_deref(), desktop.as_ref())
                                {
                                    session.say(&message(&e));
                                }
                            }
                            push_turn(&mut recent_turns, &part, &part);
                            opened = opens(&part).or(opened);
                        }
                        #[cfg(windows)]
                        if settings.voice.prewarm_on_vad
                            && !dry_run
                            && read_in != Some(id)
                            && progress.ran.is_empty()
                            && is_about_the_front(
                                &ours,
                                words_for_us(&text, false).is_some(),
                                spoken_to.elapsed() < ATTENTION,
                            )
                        {
                            read_in = Some(id);
                            let mut share = settings.with_saved_services();
                            share.model.planner = desktop.current_planner().unwrap_or_default();
                            let only_app = desktop.private_app();
                            std::thread::spawn(move || {
                                if let Some(front) = front_to_read(&share, only_app.as_deref()) {
                                    crate::ahead::start(&front);
                                }
                            });
                        }
                    }
                }
                worker_busy.store(false, Ordering::SeqCst);
                continue;
            }
            sign.mark_heard(id);
            let is_noise = key(&text).is_empty() || is_other_writing(&text);
            if is_noise && session.control.load(Ordering::SeqCst) {
                continue;
            }
            // When the sentence began: a "yes" from before a question is not for it.
            let length = Duration::from_secs_f64(
                voiced_end.unwrap_or(utterance.len()).min(utterance.len()) as f64 / f64::from(rate),
            );
            let began = spoke_at.checked_sub(length).unwrap_or(spoke_at);
            // While something runs or asks, a bare "stop" is no dictated word.
            let asking = worker_overlay.as_ref().filter(|o| o.is_asking());
            if session.awake
                && !over_audio
                && crate::phrases::is_stop_order(&text)
                && (is_working(desktop.as_ref()) || asking.is_some())
            {
                session.end_live(&Action::Stop);
                record(&text, &Action::Stop, level);
                if let Err(e) = session.apply(Action::Stop, desktop.as_ref(), dry_run) {
                    session.fail(&message(&e));
                    continue;
                }
                if let Some(overlay) = asking {
                    overlay.refuse();
                }
                show(&worker_overlay, CompanionState::Paused, "Stopped");
                spoken_to = Instant::now();
                continue;
            }
            // The finished sentence, without "um" and doubled words.
            if session.awake && !is_noise {
                hear(&worker_overlay, &crate::phrases::polish(&text));
            }
            // "yes" or "no" to a question on the screen. A video cannot answer.
            let answer = crate::phrases::yes_or_no(&key(
                &crate::phrases::after_wake(&text).unwrap_or(text.clone())
            ))
            .filter(|_| session.awake && !over_audio);
            let asks = worker_overlay.as_ref().filter(|o| o.is_asking());
            if let (Some(answer), Some(overlay)) = (answer, asks) {
                if overlay.answer(answer, began) {
                    println!("        answer: {}", if answer { "yes" } else { "no" });
                    if key(&text).ends_with("stop") {
                        // Stopping is safe, so its result needs no message.
                        let _ = desktop.stop();
                    }
                    spoken_to = Instant::now();
                    continue;
                }
            }
            // The same answer to "Say confirm to click ...".
            match answer.and_then(|yes| session.answered(yes)) {
                Some("") => {
                    session.say("Nothing changed.");
                    continue;
                }
                Some(command) => text = format!("Blue Moon, {command}"),
                None => {}
            }
            // A calculation needs no model, and a model can be wrong.
            let control_now = session.control.load(Ordering::SeqCst);
            let ours = words_for_us(&text, control_now).filter(|_| session.awake && !over_audio);
            // A new question makes the old answer wrong.
            if ours.as_deref().is_some_and(crate::math::is_question) {
                session.answer = None;
            }
            if let Some(answer) = ours.as_deref().and_then(crate::math::answer) {
                println!("        = {answer}");
                session.say(&format!("= {answer}"));
                session.answer = Some(answer);
                spoken_to = Instant::now();
                continue;
            }
            if let Some(answer) = ours.as_deref().and_then(crate::usage::answer) {
                println!("        {answer}");
                session.say(&answer);
                spoken_to = Instant::now();
                continue;
            }
            // The words after "type ..." and a breath belong to the same text.
            // The silence after the voice is not part of it.
            let is_plain = control_now
                && ours.is_some()
                && crate::phrases::yes_or_no(&key(&text)).is_none()
                && words_for_us(&text, false).is_none()
                && repair(&text).is_none()
                && !bluemoon_core::instant::looks_like_type_instruction(&text)
                && progress.ran.is_empty()
                && route_in(&text, true, true) == Action::Ignore;
            if is_plain && !dry_run {
                if let Some(result) = session.goes_on(&text, began) {
                    println!("        goes on: {}", text.trim());
                    if let Err(e) = result {
                        session.say(&message(&e));
                    }
                    continue;
                }
            }
            if let (true, Some(answer)) = (
                !dry_run && ours.is_some_and(|t| crate::math::wants_answer(&key(&t))),
                session.answer.clone(),
            ) {
                if let Err(e) =
                    crate::session::send(&bluemoon_core::dsl::Command::Type { text: answer })
                {
                    session.say(&message(&e));
                }
                continue;
            }
            if level < QUIET_MIC_DBFS && !told_quiet {
                told_quiet = true;
                session.say("Your microphone is quiet. Move closer, or turn it up in Windows.");
            }
            // "Go to gethup.com" must not open the site of a stranger.
            if let Some(better) = known_address(&text) {
                println!("        {:?} sounds like {better:?}", text.trim());
                text = better;
            }
            // What is left of a sentence with more than one command.
            let ours = words_for_us(&text, session.control.load(Ordering::SeqCst))
                .filter(|_| session.awake && !over_audio);
            if let Some(left) = ours.and_then(|t| progress.rest(id, &t)) {
                let mut unknown = Vec::new();
                for part in left {
                    let part = repair(&part).unwrap_or(part);
                    let part = in_context(&part, opened.as_deref());
                    if !unknown.is_empty() || !is_command(&part) {
                        unknown.push(part);
                        continue;
                    }
                    println!(
                        "{:>5} ms after the last word  {part:?}",
                        spoke_at.elapsed().as_millis()
                    );
                    record(&part, &Action::Command(part.clone()), level);
                    let part = memory.expand(&part);
                    let done = if dry_run {
                        Ok(())
                    } else {
                        session.step(&part, opened.as_deref(), desktop.as_ref())
                    };
                    match done {
                        Ok(()) if close_target(&key(&part)).is_some() => {}
                        Ok(()) => {
                            memory.worked(&key(&part), &part);
                            push_turn(&mut recent_turns, &part, &part);
                        }
                        Err(e) => {
                            session.say(&message(&e));
                            break;
                        }
                    }
                    opened = opens(&part).or(opened);
                }
                spoken_to = Instant::now();
                if unknown.is_empty() {
                    opened = None;
                    continue;
                }
                // The other words get the usual way: memory, then a model.
                let is_named = words_for_us(&text, false).is_some();
                text = unknown.join(" and ");
                // The name covers the whole sentence, so the rest keeps it in all modes.
                if is_named {
                    text = format!("Blue Moon, {text}");
                }
            }
            opened = None;
            let heard = text.clone();
            // A command that was misheard, unless the user taught this sentence.
            let ours = words_for_us(&text, session.control.load(Ordering::SeqCst))
                .filter(|_| session.awake && !over_audio)
                .filter(|t| !memory.knows(&key(&crate::edit::plain(t))));
            if let Some(better) = ours.and_then(|t| repair(&t)) {
                println!("        {:?} sounds like {better:?}", text.trim());
                text = if session.control.load(Ordering::SeqCst) {
                    better
                } else {
                    format!("Blue Moon, {better}")
                };
            }
            let mut action = route_in(&text, session.awake, session.control.load(Ordering::SeqCst));
            // Text for the screen gets the user's own shortcuts.
            action = match action {
                Action::Type(text) => Action::Type(memory.expand(&text)),
                Action::Bullet(text) => Action::Bullet(memory.expand(&text)),
                Action::Command(task)
                    if crate::compose::parse(&task).is_some_and(|c| c.text.is_some()) =>
                {
                    Action::Command(memory.expand(&task))
                }
                other => other,
            };
            // Talk in the room is no search, and no model needs to see it.
            let is_talk = session.control.load(Ordering::SeqCst)
                && crate::phrases::is_talk_about_search(&text);
            if is_talk {
                action = Action::Ignore;
            }
            // "at two, actually three": the words that were taken back go.
            // The model sees the text only, so it cannot remove the word "type".
            let dictated = match &action {
                Action::Type(words) | Action::Bullet(words) => Some(words.as_str()),
                Action::Command(task) if key(task).starts_with("type ") => {
                    task.split_once(' ').map(|(_, text)| text)
                }
                _ => None,
            };
            if let Some(words) = dictated.filter(|w| crate::tidy::has_correction(w)) {
                let mut share = settings.with_saved_services();
                share.model.planner = planner.clone().unwrap_or_default();
                // A model gets the words only after the user agreed to its company.
                // Words said over a private app stay on this PC.
                let agreed = if desktop.private_app().is_none()
                    && crate::consent::is_given(&share, |_| false)
                {
                    models.as_slice()
                } else {
                    &[]
                };
                let (awake, control) = (session.awake, session.control.load(Ordering::SeqCst));
                // A stop keeps the dictated words as they are.
                let _work = sign.work();
                if let Some(Some(Some(clean))) = unless_a_stop_comes(
                    &runtime,
                    &mut (&rx, &mut later),
                    (stt.as_ref(), rate),
                    |said| is_stop_said(said, awake, control),
                    desktop.as_ref(),
                    async {
                        tokio::select! {
                            clean = crate::tidy::correct(agreed, words) => Some(clean),
                            () = sign.stop_after(stops) => None,
                        }
                    },
                ) {
                    println!("        cleaned: {clean}");
                    action = match action {
                        Action::Type(_) => Action::Type(clean),
                        Action::Bullet(_) => Action::Bullet(clean),
                        _ => Action::Command(format!("type {clean}")),
                    };
                }
            }
            if session.end_live(&action) {
                record(&heard, &action, level);
                continue;
            }
            let has_name = words_for_us(&text, false).is_some();
            if has_name {
                spoken_to = Instant::now();
            }
            let attentive = spoken_to.elapsed() < ATTENTION;
            // The user can select another model while this runs.
            let now = desktop.current_planner();
            if now != planner {
                let mut cfg = settings.with_saved_services();
                cfg.model.planner = now.clone().unwrap_or_default();
                models = crate::intent::providers(&cfg);
                planner = now;
            }
            // Free wording or an unmatched command: the model resolves it with
            // active window, visible UI controls, and recent turn context.
            let needs_intent = !is_talk
                && attentive
                && session.awake
                && !over_audio
                && match &action {
                    Action::Ignore => {
                        session.control.load(Ordering::SeqCst) && key(&text).contains(' ')
                    }
                    // A clear writing job goes to the agent at once.
                    // With the name, a sentence of two or more steps is a task.
                    Action::Command(task) => {
                        !is_direct_rule(task)
                            && !crate::compose::is_job(task)
                            // A heard address can be wrong, and that call corrects it.
                            && !(has_name
                                && (is_many_steps(task) || is_long(task))
                                && !crate::stream::names_an_address(task))
                    }
                    _ => false,
                };
            // The words for Blue Moon: all in control mode, else after its name.
            let for_us = match &action {
                _ if !session.awake || over_audio => None,
                Action::Command(_) | Action::Ignore if session.control.load(Ordering::SeqCst) => {
                    Some(after_wake(&text).unwrap_or_else(|| text.trim().to_string()))
                }
                Action::Command(rest) => Some(rest.clone()),
                _ => None,
            };
            let sentence = key(&crate::edit::plain(for_us.as_deref().unwrap_or(&text)));
            // "yes" to a task that Blue Moon offered.
            let accepted = for_us
                .as_ref()
                .and_then(|_| session.accepted_task(&sentence, began));
            let mut decided = accepted.is_some();
            if let Some(task) = accepted {
                action = Action::Command(task);
            } else if let Some(lesson) = for_us
                .as_deref()
                .filter(|_| attentive)
                .and_then(crate::memory::teach)
                .filter(|l| match l {
                    // "No, I meant tomorrow" is talk. A correction is a command.
                    crate::memory::Teach::Meant(command) => is_command(command),
                    _ => true,
                })
            {
                match memory.apply(&lesson) {
                    Ok(said) if !said.is_empty() => session.say(&said),
                    Ok(_) => {}
                    Err(e) => session.say(&message(&e)),
                }
                let crate::memory::Teach::Meant(command) = lesson else {
                    continue;
                };
                action = route_in(&command, true, true);
                decided = true;
            } else if let Some(steps) = for_us.as_ref().and_then(|_| memory.routine(&sentence)) {
                let _work = sign.work();
                let is_stopped = || sign.stopped_since(stops);
                if let Err(e) = session.routine(&steps, desktop.as_ref(), &is_stopped) {
                    session.say(&message(&e));
                }
                continue;
            }
            // A learned sentence needs no model, and a correction beats a rule.
            let mut learning = None;
            let known_command = for_us
                .as_ref()
                .filter(|_| !decided)
                .and_then(|_| memory.command_for(&sentence));
            if let Some(command) = known_command {
                action = route_in(&command, true, true);
            } else if needs_intent && !decided && !models.is_empty() {
                use crate::intent::Meaning;
                let _work = sign.work();
                show(&worker_overlay, CompanionState::Thinking, "");
                let mut share = settings.with_saved_services();
                share.model.planner = planner.clone().unwrap_or_default();
                let intent_ctx =
                    gather_intent_context(&recent_turns, &share, desktop.private_app().as_deref());
                let query = for_us.as_deref().unwrap_or(&text);
                let known = |words: &str| {
                    matches!(
                        route_in(words, true, true),
                        Action::Command(_) | Action::Control(_)
                    )
                };
                let asked = Instant::now();
                let (awake, control) = (session.awake, session.control.load(Ordering::SeqCst));
                let answer = unless_a_stop_comes(
                    &runtime,
                    &mut (&rx, &mut later),
                    (stt.as_ref(), rate),
                    |said| is_stop_said(said, awake, control),
                    desktop.as_ref(),
                    async {
                        tokio::select! {
                            meant = crate::intent::meaning_of_with_context(
                                &models, query, &intent_ctx, &known,
                            ) => Some(meant),
                            () = sign.stop_after(stops) => None,
                        }
                    },
                );
                // "stop" came: these words must not run any more.
                let Some(Some(meant)) = answer else { continue };
                println!("        meaning: {} ms", asked.elapsed().as_millis());
                match meant {
                    Some(Meaning::Command(command)) => {
                        action = route_in(&command, true, true);
                        learning = Some(command);
                    }
                    Some(Meaning::Task) => {
                        // In command mode every sentence is a command, so no
                        // question comes. A risky step still asks.
                        if has_name || control {
                            // Wake word or command mode already allows the task.
                        } else {
                            record(
                                &heard,
                                &Action::Command(format!("yes? {}", text.trim())),
                                level,
                            );
                            session.offer_task(text.trim());
                            push_turn(
                                &mut recent_turns,
                                &heard,
                                &format!("offered task: {}", text.trim()),
                            );
                            continue;
                        }
                    }
                    // With the name, the words stay a task for the agent.
                    Some(Meaning::Nothing) if has_name => {}
                    Some(Meaning::Nothing) => action = Action::Ignore,
                    None => {}
                }
            }
            // Talk in the room is nobody's record: write only that it was ignored.
            if action == Action::Ignore && !attentive {
                record("", &action, level);
            } else {
                record(&heard, &action, level);
            }
            println!(
                "{:>5} ms after the last word  {action:?}",
                spoke_at.elapsed().as_millis()
            );
            if let Some(words) = last_words_for_us(&text).filter(|_| over_audio && session.awake) {
                action = Action::Command(words);
            }
            let harmless =
                matches!(&action, Action::Command(task) if is_safe_over_sound(&key(task)));
            if over_audio && needs_a_person(&action) && !harmless {
                println!("        ignored: the PC plays sound");
                session.say("Your PC plays sound. Hold right Ctrl for commands.");
                continue;
            }
            if action == Action::Ignore && session.control.load(Ordering::SeqCst) {
                if !attentive {
                    continue;
                }
                // Say why nothing occurred, or the user cannot know.
                session.say(&format!("Not a command: {}", text.trim()));
                memory.missed(&sentence);
                continue;
            }
            let session_action = action.clone();
            let turn_summary = match &session_action {
                Action::Command(cmd) => Some(cmd.clone()),
                Action::Control(on) => Some(if *on {
                    "command mode".into()
                } else {
                    "dictation mode".into()
                }),
                Action::Stop => Some("stop".into()),
                _ => None,
            };
            if let Some(summary) = turn_summary {
                push_turn(&mut recent_turns, &heard, &summary);
            }
            memory.heard(&sentence);
            match session.apply(action, desktop.as_ref(), dry_run) {
                // Only a command that worked is worth remembering.
                Ok(()) => {
                    spoken_to = Instant::now();
                    // A window that waits for "confirm" did not work yet.
                    let is_done = |c: &&String| close_target(&key(c)).is_none();
                    if let Some(command) = learning.as_ref().filter(is_done) {
                        memory.learn(&sentence, command);
                    }
                    let done_command = match &session_action {
                        Action::Command(c) if close_target(&key(c)).is_none() => Some(c.clone()),
                        _ => None,
                    };
                    if let Some(command) = &done_command {
                        if let Some(news) = memory.worked(&sentence, command) {
                            session.say(&news);
                        }
                    }
                }
                // The only place that shows an error of a command.
                Err(e) => {
                    eprintln!("{e}");
                    session.fail(&message(&e));
                    memory.missed(&sentence);
                }
            }
            // A click or a mode change keeps its own text in the island.
            if matches!(session_action, Action::Command(_) | Action::Control(_)) {
                continue;
            }
            let (state, label) = if session.awake {
                (CompanionState::Listening, "")
            } else {
                (CompanionState::Paused, "")
            };
            show(&worker_overlay, state, label);
        }
        // A speech engine that hangs must not hold the end of the program.
        runtime.shutdown_background();
    });

    println!(
        "{} ({engine}). Say \"Blue Moon, ...\" for a command. Press Ctrl+C to stop.",
        if opts.hold {
            "Hold Right Ctrl and speak"
        } else {
            "Hands-free: speak"
        }
    );
    show(&overlay, CompanionState::Listening, "");
    record_line(&format!(
        "start {}, microphone {:?}, speech {engine}",
        env!("CARGO_PKG_VERSION"),
        bluemoon_voice::mic::input_name().unwrap_or_default()
    ));

    if let (Some(overlay), false) = (overlay.clone(), is_test) {
        std::thread::spawn(move || offer_louder_mic(&overlay));
    }

    let detector = bluemoon_voice::silero(rate);
    if detector.is_some() {
        println!("Silero voice detector: on.");
    }
    let mut vad = EnergyVad::new(rate)
        .with_detector(detector)
        .with_hangover_ms(HANGOVER_MS);
    let mut held: Vec<i16> = Vec::new();
    let mut gain = bluemoon_voice::Gain::default();
    let keys = hold_keys(&cfg.voice.push_to_talk);
    let long_enough = |u: &[i16]| u.len() as f64 >= MIN_UTTERANCE_S * f64::from(rate);
    // A held key proves that a person speaks, so hold mode needs no guard.
    let guard = !opts.hold && cfg.voice.guard_played_audio;
    let mut speaker = guard.then(OutputWatch::start);
    // The key was down during this sentence: a person gives the command.
    let mut key_held = false;
    // Chunks of this sentence with sound on the output, and without.
    let (mut playing, mut quiet) = (0u32, 0u32);
    let partial_step = (PARTIAL_EVERY_S * f64::from(rate)) as usize;
    let mut seen = 0usize;
    let mut id = 0u64;
    let began = Instant::now();
    if opts.say.is_some() {
        let sound = typed_utterance(rate);
        let end = sound.len();
        if tx.send(Heard::Final(sound, false, end, id, began)).is_err() {
            return Err("the speech worker stopped".into());
        }
        id += 1;
    }
    while !stop.load(Ordering::SeqCst) && length.is_none_or(|l| began.elapsed() < l) {
        let usual = if control.load(Ordering::SeqCst) {
            COMMAND_HANGOVER_MS
        } else {
            HANGOVER_MS
        };
        vad.set_hangover_ms(usual.max(f64::from(pause.load(Ordering::SeqCst))));
        let mut so_far: Option<Vec<i16>> = None;
        let chunk = mic.next_chunk(Duration::from_millis(100)).map(|mut c| {
            gain.raise(&mut c);
            c
        });
        if let Some(watch) = &mut speaker {
            if watch.playing() {
                playing += 1;
            } else {
                quiet += 1;
            }
            key_held |= hold_key_down(&keys);
        }
        // Playing for a third of the time is enough to distrust a command.
        let over_audio = playing * 2 > quiet && !key_held;
        let utterance = if opts.hold {
            if hold_key_down(&keys) {
                held.extend(chunk.unwrap_or_default());
                if held.len() >= seen + partial_step {
                    so_far = Some(held.clone());
                }
                None
            } else {
                Some(std::mem::take(&mut held))
            }
        } else {
            match chunk.map(|c| vad.push(&c)) {
                Some(VadEvent::End(u)) => Some(u),
                Some(VadEvent::Speech(u)) => {
                    // At the first short silence, read the sentence ahead. When no
                    // more words come, the answer is ready before the wait ends.
                    let paused = vad.silence_ms() >= AHEAD_MS && seen < vad.voiced_end();
                    if u.len() >= seen + partial_step || paused {
                        so_far = Some(u);
                    }
                    None
                }
                _ => None,
            }
        };
        if let Some(u) = so_far {
            if !busy.swap(true, Ordering::SeqCst) {
                seen = u.len();
                if tx.send(Heard::Partial(u, over_audio, id)).is_err() {
                    return Err("the speech worker stopped".into());
                }
            }
        }
        let finished = utterance.as_ref().is_some_and(|u| !u.is_empty());
        let this = id;
        if finished {
            seen = 0;
            id += 1;
            pause.store(0, Ordering::SeqCst);
        }
        if finished || (!opts.hold && vad.is_idle()) {
            (playing, quiet, key_held) = (0, 0, false);
        }
        // A held key gives no voice end, so the whole recording counts.
        let voiced = if opts.hold {
            usize::MAX
        } else {
            vad.voiced_end()
        };
        if let Some(u) = utterance.filter(|u| long_enough(u)) {
            let silence = u.len().saturating_sub(voiced) as f64 / f64::from(rate);
            let spoke_at = Instant::now()
                .checked_sub(Duration::from_secs_f64(silence))
                .unwrap_or_else(Instant::now);
            // A short sentence can be a "stop": the ear takes it if the worker does not.
            if ear_takes(voiced.min(u.len()), rate, sign.is_awake()) {
                let _ = ear.send((this, u.clone(), Instant::now(), over_audio));
            }
            if tx
                .send(Heard::Final(u, over_audio, voiced, this, spoke_at))
                .is_err()
            {
                return Err("the speech worker stopped".into());
            }
        }
    }
    closed.store(true, Ordering::SeqCst);
    drop(tx);
    let _ = worker.join();
    show(&overlay, CompanionState::Idle, "");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command that the rules make of a sentence, with no model.
    fn decided(said: &str) -> Option<String> {
        let words = crate::phrases::after_wake(said).unwrap_or_else(|| said.to_string());
        let better = repair(&words).unwrap_or(words);
        match route_in(&better, true, true) {
            Action::Command(task) => Some(task),
            _ => None,
        }
    }

    /// The thread that listens asks this for each piece of sound (30 ms).
    #[test]
    #[ignore = "needs a sound device"]
    fn the_watcher_of_the_output_never_holds_the_ear() {
        let began = Instant::now();
        let _ = bluemoon_voice::mic::output_name();
        println!("the name of the device: {} ms", began.elapsed().as_millis());
        let mut watch = OutputWatch::start();
        let mut longest = Duration::ZERO;
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(12) {
            let asked = Instant::now();
            watch.playing();
            longest = longest.max(asked.elapsed());
            std::thread::sleep(Duration::from_millis(30));
        }
        println!("the longest wait: {} ms", longest.as_millis());
        assert!(longest < Duration::from_millis(250));
    }

    /// What the rules decide for each line of a file, for a look by a person:
    /// `BM_SAID=file cargo test -- --ignored --nocapture decision_table`.
    #[test]
    #[ignore]
    fn decision_table() {
        let Ok(file) = std::env::var("BM_SAID") else {
            return;
        };
        for said in std::fs::read_to_string(file).unwrap().lines() {
            let task = decided(said);
            let how = match &task {
                None => "MODEL".to_string(),
                Some(t) => match crate::local::parse(t) {
                    Some(l) => format!("{l:?}"),
                    None if !is_direct_rule(t) => "MODEL/AGENT".into(),
                    None => {
                        let ctx = bluemoon_core::instant::InstantCtx {
                            frame: Some((1920, 1080)),
                            pointer: Some((500.0, 500.0)),
                            platform: "windows",
                        };
                        let mut state = bluemoon_core::instant::InstantState::default();
                        let k = key(t);
                        let lines = bluemoon_core::instant::match_instant(&k, &ctx, &mut state, 0);
                        format!(
                            "RULE {:?} close={:?} keys={:?} ui={:?}",
                            lines,
                            close_target(&k),
                            crate::edit::keys(t),
                            crate::voice_ui::parse(t)
                        )
                    }
                },
            };
            println!("{said}\t{}\t{how}", task.unwrap_or_default());
        }
    }

    #[test]
    fn the_real_words_of_people_about_their_pc_never_open_a_website() {
        use crate::local::{parse, Local};
        if !crate::local::drives().contains(&'D') {
            return;
        }
        for said in [
            "Hey Blue Moon go to D Drive",
            "Blue Moon, locate D drive",
            "Blue Moon, open the D drive",
            "Hey Blue Moon, can you go to my D drive please",
        ] {
            let task = decided(said).unwrap_or_default();
            assert_eq!(
                parse(&task),
                Some(Local::Place("D:\\".into())),
                "{said}: {task}"
            );
            assert!(is_direct_rule(&task), "{said} needs no model");
        }
        for said in [
            "Blue Moon, locate D drive and navigate the file holiday and play it",
            "Blue Moon, go to D drive, find Inception and play it",
            "Blue Moon, play the movie Inception from D drive",
            "Blue Moon, open the folder called taxes on the D drive",
            "Blue Moon, find the file passport",
        ] {
            let task = decided(said).unwrap_or_default();
            let is_file = matches!(parse(&task), Some(Local::File { is_sure: true, .. }));
            assert!(is_file, "{said}: {task}");
            assert!(is_direct_rule(&task), "{said} needs no model");
            assert!(
                !crate::stream::may_run_early(&task),
                "{said} is not complete"
            );
            let parts = crate::stream::split(&task);
            assert!(parts.done.is_empty(), "{said}: {:?}", parts.done);
        }
    }

    #[test]
    fn click_where_the_cursor_is_means_a_click() {
        for said in [
            "Hey Blue Moon, uh where my cursor is just click on that.",
            "Where my cursor is, just click on that.",
            "Blue Moon, click where my mouse is",
            "Blue Moon, click at the pointer",
        ] {
            let task = decided(said).unwrap_or_default();
            assert!(crate::phrases::is_click_here(&key(&task)), "{said}: {task}");
        }
        for other in ["click the mouse settings button", "where is my cursor"] {
            assert!(!crate::phrases::is_click_here(other), "{other}");
        }
    }

    #[test]
    fn the_ear_gets_short_sentences_and_nothing_after_stop_listening() {
        assert!(ear_takes(8_000, 16_000, true));
        assert!(!ear_takes(8_000, 16_000, false), "asleep");
        assert!(!ear_takes(80_000, 16_000, true), "a long sentence");
    }

    #[test]
    fn a_heard_stop_also_answers_the_open_question() {
        let desktop = crate::guard::FakeDesktop::new("running");
        let refused = std::cell::Cell::new(false);
        stop_by_voice(&desktop, &|| refused.set(true));
        assert!(refused.get(), "a later yes could approve it");
        assert_eq!(desktop.stops.load(Ordering::SeqCst), 1);
    }

    /// The first sample of the audio says which words it holds.
    struct Words(&'static [&'static str]);

    impl SttProvider for Words {
        fn name(&self) -> &str {
            "words"
        }
        fn transcribe<'a>(
            &'a self,
            samples: &'a [i16],
            _: u32,
        ) -> bluemoon_voice::stt::SttFuture<'a> {
            let words = self.0[samples[0] as usize].to_string();
            Box::pin(async move { Ok(words) })
        }
    }

    #[test]
    fn a_typed_sentence_counts_as_speech() {
        let sound = typed_utterance(16_000);
        assert!(bluemoon_voice::rms_dbfs(&sound) >= SILENCE_DBFS);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let typed = Typed("Blue Moon, next tab".into());
        let heard = runtime.block_on(typed.transcribe(&sound, 16_000));
        assert_eq!(heard.ok().as_deref(), Some("Blue Moon, next tab"));
    }

    #[test]
    fn only_a_stop_ends_a_model_call() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let stt = Words(&["", "no, I meant Austin", "stop"]);
        let desktop = crate::guard::FakeDesktop::new("running");
        let (tx, rx) = mpsc::channel();
        let say = |n: i16| Heard::Final(vec![n], false, 1, 0, Instant::now());
        let is_stop = |words: &str| route_in(words, true, true) == Action::Stop;
        let slow = |ms| async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Some(1)
        };
        let mut later = std::collections::VecDeque::new();
        // Noise and a correction wait for their turn.
        tx.send(say(0)).unwrap();
        tx.send(say(1)).unwrap();
        let mut queue = (&rx, &mut later);
        let answer = unless_a_stop_comes(
            &runtime,
            &mut queue,
            (&stt, 16_000),
            is_stop,
            &desktop,
            slow(300),
        );
        assert_eq!(answer, Some(Some(1)));
        assert_eq!(later.len(), 2);
        assert_eq!(desktop.stops.load(Ordering::SeqCst), 0);
        // A stop ends the call and the task at once, and older sentences go.
        tx.send(say(2)).unwrap();
        let began = Instant::now();
        let mut queue = (&rx, &mut later);
        let answer = unless_a_stop_comes(
            &runtime,
            &mut queue,
            (&stt, 16_000),
            is_stop,
            &desktop,
            slow(60_000),
        );
        assert_eq!(answer, None);
        assert!(began.elapsed() < Duration::from_millis(500));
        assert_eq!(desktop.stops.load(Ordering::SeqCst), 1);
        assert_eq!(later.len(), 1);
    }

    #[test]
    fn distraction_gate_ignores_chatter_and_allows_steering() {
        assert!(!addressed_to_agent(
            "did you finish lunch?",
            false,
            Some(0.2)
        ));
        assert!(!addressed_to_agent("the coffee tastes great", false, None));
        assert!(addressed_to_agent(
            "Blue Moon, change to Austin",
            false,
            Some(0.1)
        ));
        assert!(addressed_to_agent("stop", false, None));
        assert!(addressed_to_agent("change city", true, None));
        assert!(addressed_to_agent("make it express", false, Some(0.82)));
    }

    /// How well the speech model hears short commands. Put `c0.wav`, `c1.wav`
    /// and so on in `BLUEMOON_TEST_DIR`: `cargo test -- --ignored heard_live`.
    #[tokio::test]
    #[ignore]
    async fn heard_live() {
        let dir = std::path::PathBuf::from(std::env::var("BLUEMOON_TEST_DIR").unwrap());
        let mut cfg = BlueMoonConfig::default();
        cfg.model.stt = std::env::var("BLUEMOON_TEST_STT").unwrap_or_default();
        let stt = speech(&cfg).unwrap();
        for n in 0.. {
            let Ok((samples, rate)) = bluemoon_voice::read_wav(&dir.join(format!("c{n}.wav")))
            else {
                break;
            };
            let started = Instant::now();
            let text = stt.transcribe(&samples, rate).await.unwrap();
            let text = repair(&text).unwrap_or(text);
            println!(
                "{:>4} ms  {text:?} -> {:?}",
                started.elapsed().as_millis(),
                route_in(&repair(&text).unwrap_or(text.clone()), true, true)
            );
        }
    }

    /// How often each detector starts a sentence on sound with no speech. Put
    /// wav files in `BLUEMOON_NOISE_DIR`: `cargo test -- --ignored detector_live`.
    #[test]
    #[ignore]
    fn detector_live() {
        let dir = std::env::var("BLUEMOON_NOISE_DIR").unwrap();
        for name in ["hiss", "music"] {
            let path = std::path::Path::new(&dir).join(format!("{name}.wav"));
            let (samples, rate) = bluemoon_voice::read_wav(&path).unwrap();
            for (label, detector) in [("loudness", None), ("silero", bluemoon_voice::silero(rate))]
            {
                let mut vad = EnergyVad::new(rate).with_detector(detector);
                let chunk = rate as usize * 30 / 1000;
                // One second of quiet first, as in a real room.
                let quiet = vec![0i16; rate as usize];
                let starts = quiet
                    .chunks(chunk)
                    .chain(samples.chunks(chunk))
                    .filter(|c| vad.push(c) == VadEvent::Start)
                    .count();
                println!("{name:>6} with {label:>8}: {starts} false start(s)");
            }
        }
        // Real sentences: each recording must give exactly one.
        let clips = std::path::PathBuf::from(std::env::var("BLUEMOON_TEST_DIR").unwrap());
        let (mut one, mut all) = (0, 0);
        for n in 0.. {
            let Ok((samples, rate)) = bluemoon_voice::read_wav(&clips.join(format!("c{n}.wav")))
            else {
                break;
            };
            let mut vad = EnergyVad::new(rate)
                .with_detector(bluemoon_voice::silero(rate))
                .with_hangover_ms(HANGOVER_MS);
            let quiet = vec![0i16; rate as usize];
            let ends = quiet
                .chunks(rate as usize * 30 / 1000)
                .chain(samples.chunks(rate as usize * 30 / 1000))
                .chain(quiet.chunks(rate as usize * 30 / 1000))
                .filter(|c| matches!(vad.push(c), VadEvent::End(_)))
                .count();
            one += usize::from(ends == 1);
            all += 1;
        }
        println!("silero cut {one} of {all} sentences as one");
    }

    #[test]
    fn played_audio_cannot_act_but_text_and_stop_can_pass() {
        assert!(needs_a_person(&Action::Command("click Send".into())));
        assert!(needs_a_person(&Action::Press("enter")));
        assert!(needs_a_person(&Action::Bullet("milk".into())));
        assert!(!needs_a_person(&Action::Type("hello".into())));
        assert!(!needs_a_person(&Action::Stop));
    }

    /// Does the microphone hear the speakers? Prints the levels of both while a
    /// sound plays: `cargo test -- --ignored levels_live --nocapture`.
    #[test]
    #[ignore]
    fn levels_live() {
        let mic = MicCapture::start().unwrap();
        let out = MicCapture::start_loopback().unwrap();
        std::thread::spawn(|| {
            use std::process::Command;
            let say = "Add-Type -AssemblyName System.Speech; \
                (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak('one two three four five')";
            let _ = Command::new("powershell")
                .args(["-NoProfile", "-Command", say])
                .status();
        });
        let (mut in_peak, mut out_peak) = (-100.0f64, -100.0f64);
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(6) {
            if let Some(c) = mic.next_chunk(Duration::from_millis(20)) {
                in_peak = in_peak.max(bluemoon_voice::rms_dbfs(&c));
            }
            while let Some(c) = out.next_chunk(Duration::ZERO) {
                out_peak = out_peak.max(bluemoon_voice::rms_dbfs(&c));
            }
        }
        println!(
            "microphone peak {in_peak:.0} dBFS, played peak {out_peak:.0} dBFS, device {:?}",
            bluemoon_voice::mic::output_name()
        );
    }

    #[test]
    fn hold_keys_come_from_the_setting() {
        assert_eq!(hold_keys(""), vec![0xA3]);
        assert_eq!(hold_keys("ctrl+space"), vec![0xA3]);
        assert_eq!(hold_keys("rightalt"), vec![0xA5]);
        assert_eq!(hold_keys("control+space").len(), 2);
        assert_eq!(hold_keys("nonsense"), vec![0xA3]);
    }
}

#[cfg(test)]
mod front_tests {
    use super::is_about_the_front;

    #[test]
    fn the_window_is_read_early_only_for_words_about_it() {
        assert!(is_about_the_front("reply to this mail", true, false));
        assert!(is_about_the_front("fill in the form", false, true));
        assert!(!is_about_the_front("we had lunch", false, false));
        assert!(!is_about_the_front("Open the calculator", true, true));
    }
}

#[cfg(test)]
mod step_tests {
    use super::is_many_steps;

    #[test]
    fn a_sentence_of_many_steps_is_known_without_a_model() {
        for said in [
            "go to Wikipedia, search for Ada Lovelace and open the article",
            "open the rust lang repository and then open its issues",
            "search for wireless mouse and sort the results by price",
        ] {
            assert!(is_many_steps(said), "{said}");
        }
        for said in [
            "search for rock and roll",
            "open the documentation for the print function",
            "show me the drag and drop option",
            "and open",
        ] {
            assert!(!is_many_steps(said), "{said}");
        }
    }
}

#[cfg(test)]
mod long_tests {
    use super::is_long;

    #[test]
    fn a_long_sentence_is_work_and_a_short_one_can_be_a_command() {
        assert!(is_long(
            "show me car directions from London to Oxford on this map"
        ));
        assert!(is_long(
            "look up the word serendipity in the Cambridge dictionary"
        ));
        for command in [
            "turn the volume up a little",
            "could you please turn the volume up a little bit",
            "can you please open the calculator for me right now",
            "move this window over to the left side of my screen",
        ] {
            assert!(!is_long(command), "{command}");
        }
    }
}
