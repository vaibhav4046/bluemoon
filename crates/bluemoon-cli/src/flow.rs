//! Voice flow: dictation into any app, hands-free or hold-to-talk.
//!
//! Plain speech goes into the focused field. Speech that starts with the wake
//! words goes to the agent, through the same safety gate as typed tasks.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_core::dsl::Command;
use bluemoon_mcp::DesktopControl;
use bluemoon_overlay::{CompanionState, Overlay};
use bluemoon_voice::{EnergyVad, LocalOnnxStt, MicCapture, SttProvider, VadEvent};

/// Words that send an utterance to the agent.
const WAKE: &[&str] = &["hey blue moon", "blue moon", "bluemoon"];
/// Silence that ends an utterance. A short value makes text appear sooner.
const HANGOVER_MS: f64 = 400.0;
/// New audio needed before the next look at an unfinished sentence.
const PARTIAL_EVERY_S: f64 = 0.6;
/// Command mode needs less silence, because commands are short.
const COMMAND_HANGOVER_MS: f64 = 250.0;
/// Audio shorter than this is a click or a cough.
const MIN_UTTERANCE_S: f64 = 0.35;

/// What to do with one transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Type(String),
    Press(&'static str),
    Command(String),
    Undo,
    Stop,
    Sleep,
    Wake,
    /// Command mode on or off: every sentence is a command, or it is text.
    Control(bool),
    Ignore,
}

/// Lowercase words only, so punctuation from the recognizer does not matter.
fn key(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text after the wake words, with its original spelling.
fn after_wake(text: &str) -> Option<String> {
    let k = key(text);
    let wake = WAKE
        .iter()
        .find(|w| k == **w || k.starts_with(&format!("{w} ")))?;
    // Skip the same number of words in the original text.
    let skip = wake.split(' ').count();
    let rest: Vec<&str> = text
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .skip(skip)
        .collect();
    Some(rest.join(" ").trim_end_matches(['.', '!', '?']).to_string())
}

/// Remove hesitation sounds.
pub fn polish(text: &str) -> String {
    const FILLERS: &[&str] = &["um", "uh", "uhm", "umm", "erm", "hmm"];
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|w| !FILLERS.contains(&key(w).as_str()))
        .collect();
    let mut out = words.join(" ");
    if let Some(first) = out.chars().next() {
        if text.starts_with(char::is_uppercase) {
            out.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
        }
    }
    out
}

/// Words that start a command which needs no model.
const INSTANT: &[&str] = &[
    "scroll",
    "open",
    "switch to",
    "close",
    "next tab",
    "previous tab",
    "zoom",
    "press",
    "type",
    "go back",
    "pause",
    "play",
    "next track",
    "previous track",
    "maximize",
    "minimize",
    "set a timer",
];

/// True when command mode can run this without a model. Other speech is
/// ignored there, so a video in the room cannot start a task.
fn is_instant(words: &str) -> bool {
    crate::voice_ui::parse(words).is_some()
        || crate::compose::parse(words).is_some()
        || words == "click"
        || INSTANT
            .iter()
            .any(|p| words == *p || words.starts_with(&format!("{p} ")))
}

/// Decide what one transcript means. `awake` is false after "stop listening".
pub fn route(text: &str, awake: bool) -> Action {
    route_in(text, awake, false)
}

/// The same, with command mode when `control` is true.
pub fn route_in(text: &str, awake: bool, control: bool) -> Action {
    let command = after_wake(text);
    let k = command.as_deref().map(key).unwrap_or_else(|| key(text));
    if !awake {
        let wakes = k == "start listening" || (command.is_some() && k == "wake up");
        return if wakes { Action::Wake } else { Action::Ignore };
    }
    match k.as_str() {
        "stop listening" => return Action::Sleep,
        "new line" => return Action::Press("shift+enter"),
        "press enter" => return Action::Press("enter"),
        "scratch that" => return Action::Undo,
        "control mode" | "command mode" => return Action::Control(true),
        "dictation mode" => return Action::Control(false),
        _ => {}
    }
    if let Some(rest) = command {
        return match k.as_str() {
            "" => Action::Ignore,
            "sleep" | "go to sleep" => Action::Sleep,
            "stop" | "cancel" => Action::Stop,
            _ => Action::Command(rest),
        };
    }
    let clean = polish(text);
    if control {
        return if is_instant(&k) {
            Action::Command(clean.trim_end_matches(['.', '!', '?']).to_string())
        } else {
            Action::Ignore
        };
    }
    if key(&clean).is_empty() {
        return Action::Ignore;
    }
    Action::Type(clean)
}

/// The application to open while the command is still being spoken. The word
/// after the name ("and", "then") shows that the name is complete. Only "open"
/// runs early, because it is easy to undo. All other words wait for the pause.
pub fn early_open(partial: &str) -> Option<String> {
    let command = key(&after_wake(partial)?);
    // The space lets a last word "and" or "then" count.
    let rest = format!("{} ", command.strip_prefix("open ")?);
    let name = [" and ", " then "]
        .iter()
        .filter_map(|word| rest.find(word))
        .min()
        .map(|end| &rest[..end])?;
    let words = name.split(' ').count();
    (words <= 3).then(|| name.to_string())
}

/// Audio for the worker: a sentence in progress, or a finished one. The flag
/// says that the PC played sound at the same time.
enum Heard {
    Partial(Vec<i16>, bool),
    Final(Vec<i16>, bool),
}

/// Actions that do something on the PC. Played audio must not give them.
/// Plain text and "stop" stay allowed.
fn needs_a_person(action: &Action) -> bool {
    matches!(action, Action::Command(_) | Action::Press(_) | Action::Undo)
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
}

/// The speech engine. Dictation uses the on-device model first: it is fast and
/// no audio leaves the PC. Else the configured engine, else Windows speech.
fn speech(cfg: &BlueMoonConfig) -> Result<Box<dyn SttProvider>, String> {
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

#[cfg(windows)]
pub(crate) fn send(command: &Command) -> Result<(), String> {
    use bluemoon_input::backend::DriveBackend;
    let backend = DriveBackend::new(bluemoon_input::bezier::CursorProfile::default());
    let ops = backend.plan_command(command).map_err(|e| format!("{e}"))?;
    backend.execute(&ops)
}

#[cfg(not(windows))]
pub(crate) fn send(_: &Command) -> Result<(), String> {
    Err("typing needs Windows".into())
}

fn press(chord: &str) -> Command {
    Command::Press {
        keys: chord.split('+').map(str::to_string).collect(),
    }
}

/// Watches what the PC plays. It follows a change of the output device.
struct OutputWatch {
    capture: Option<MicCapture>,
    device: Option<String>,
    checked: Instant,
}

impl OutputWatch {
    fn start() -> Self {
        let capture = match MicCapture::start_loopback() {
            Ok(c) => Some(c),
            Err(e) => {
                // Unknown is treated as playing: the right Ctrl key still works.
                eprintln!("cannot watch the PC's sound ({e}). Hold right Ctrl for commands.");
                None
            }
        };
        Self {
            capture,
            device: bluemoon_voice::mic::output_name(),
            checked: Instant::now(),
        }
    }

    /// True when sound plays now, or when that cannot be known.
    fn playing(&mut self) -> bool {
        if self.checked.elapsed() > Duration::from_secs(3) {
            self.checked = Instant::now();
            if bluemoon_voice::mic::output_name() != self.device {
                *self = Self::start();
            }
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

/// State that the worker keeps between utterances.
#[derive(Default)]
struct Session {
    awake: bool,
    /// Shared with the microphone loop, which ends sentences sooner.
    control: Arc<AtomicBool>,
    last_typed: usize,
    #[cfg(windows)]
    ui: crate::voice_ui::VoiceUi,
    overlay: Option<Arc<Overlay>>,
}

/// How long a new window gets to show its name.
const OPEN_WAIT: Duration = Duration::from_secs(8);
/// ponytail: a fixed time for the page to give the text box the focus. Read the
/// focused control from UI Automation if this is too short on a slow PC.
const SETTLE: Duration = Duration::from_millis(1500);

/// These applications open the last document again. Text must go to a new one.
/// The second value is how the title of a new document starts.
/// ponytail: English titles. Add the local words if Windows uses another language.
const DOCUMENT_APPS: &[(&str, &str)] = &[("notepad", "untitled"), ("word", "document")];

fn is_new_document(title: &str, start: &str) -> bool {
    title
        .trim_start_matches('*')
        .to_lowercase()
        .starts_with(start)
}

#[cfg(windows)]
fn new_document(start: &str) -> Result<(), String> {
    send(&press("control+n"))?;
    let started = Instant::now();
    while !bluemoon_core::winlist::foreground().is_some_and(|w| is_new_document(&w.title, start)) {
        if started.elapsed() > OPEN_WAIT {
            return Err("No new document opened. Nothing typed.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[cfg(not(windows))]
fn new_document(_: &str) -> Result<(), String> {
    Err("typing needs Windows".into())
}

/// True when the window in front has the application's name in its title.
#[cfg(windows)]
fn in_front(app: &str) -> bool {
    let plain = |s: &str| s.to_lowercase().replace(' ', "");
    bluemoon_core::winlist::foreground().is_some_and(|w| plain(&w.title).contains(&plain(app)))
}

#[cfg(not(windows))]
fn in_front(_: &str) -> bool {
    false
}

impl Session {
    /// Open the application, then type. Nothing is typed when the application
    /// does not come to the front, so text never goes to a wrong window.
    fn compose(
        &mut self,
        ask: crate::compose::Compose,
        desktop: &dyn DesktopControl,
    ) -> Result<(), String> {
        let app = ask.app.as_deref();
        if let Some(app) = app {
            self.say(&format!("Opening {app}"));
            desktop.act(&[format!("open {app:?}")])?;
            if ask.text.is_some() || ask.dictate {
                let started = Instant::now();
                while !in_front(app) {
                    if started.elapsed() > OPEN_WAIT {
                        let text = format!("{app} did not open. Nothing typed.");
                        self.say(&text);
                        return Err(text);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                std::thread::sleep(SETTLE);
                if let Some((_, start)) = DOCUMENT_APPS.iter().find(|(a, _)| *a == app) {
                    new_document(start).inspect_err(|e| self.say(e))?;
                }
            }
        }
        if let Some(text) = ask.text {
            self.last_typed = if ask.send { 0 } else { text.chars().count() };
            send(&Command::Type { text })?;
            if ask.send {
                std::thread::sleep(Duration::from_millis(300));
                if app.is_some_and(|a| !in_front(a)) {
                    return Err("The window changed. Say press enter.".into());
                }
                send(&press("enter"))?;
            }
            self.say("Done");
        }
        if ask.dictate {
            self.control.store(false, Ordering::SeqCst);
            self.say("Dictation mode. Say control mode to stop.");
        }
        Ok(())
    }

    /// Show a short text in the island.
    fn say(&self, text: &str) {
        println!("        {text}");
        if let Some(ov) = &self.overlay {
            ov.set_pill(CompanionState::Done, text);
        }
    }

    fn apply(
        &mut self,
        action: Action,
        desktop: &dyn DesktopControl,
        dry_run: bool,
    ) -> Result<(), String> {
        match &action {
            Action::Sleep => self.awake = false,
            Action::Wake => self.awake = true,
            Action::Control(on) => {
                self.control.store(*on, Ordering::SeqCst);
                self.say(if *on {
                    "Command mode"
                } else {
                    "Dictation mode"
                });
            }
            _ => {}
        }
        if dry_run {
            return Ok(());
        }
        match action {
            Action::Type(text) => {
                let text = format!("{text} ");
                self.last_typed = text.chars().count();
                send(&Command::Type { text })
            }
            Action::Press(chord) => {
                // "Scratch that" erases only the sentence just typed.
                self.last_typed = 0;
                send(&press(chord))
            }
            Action::Undo => {
                for _ in 0..std::mem::take(&mut self.last_typed) {
                    send(&press("backspace"))?;
                }
                Ok(())
            }
            Action::Command(task) => {
                self.last_typed = 0;
                if let Some(ask) = crate::compose::parse(&task) {
                    return self.compose(ask, desktop);
                }
                #[cfg(windows)]
                if let Some(command) = crate::voice_ui::parse(&task) {
                    let result = self.ui.run(command, self.overlay.as_deref());
                    let text = result.as_ref().map_or_else(Clone::clone, Clone::clone);
                    self.say(&text);
                    return result.map(|_| ());
                }
                // While a task runs, the words change that task.
                if desktop.steer(&task).is_ok() {
                    return Ok(());
                }
                desktop.run_task(&task, None, None).map(|_| ())
            }
            Action::Stop => desktop.stop(),
            Action::Sleep | Action::Wake | Action::Control(_) | Action::Ignore => Ok(()),
        }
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

/// Listen until `stop` is set. `ready` gets the result of the start one time.
pub fn listen(
    opts: FlowOptions,
    cfg: &BlueMoonConfig,
    desktop: Arc<dyn DesktopControl>,
    overlay: Option<Arc<Overlay>>,
    stop: &AtomicBool,
    ready: impl FnOnce(Result<(), String>),
) -> Result<(), String> {
    let started = speech(cfg).and_then(|stt| {
        let mic = MicCapture::start().map_err(|e| format!("microphone: {e}"))?;
        Ok((stt, mic))
    });
    let (stt, mic) = match started {
        Ok(pair) => pair,
        Err(e) => {
            ready(Err(e.clone()));
            return Err(e);
        }
    };
    ready(Ok(()));
    let rate = mic.rate();
    let show = move |ov: &Option<Arc<Overlay>>, state, text: &str| {
        if let Some(ov) = ov {
            ov.set_pill(state, text);
        }
    };

    // Transcription runs on its own thread so the microphone never waits.
    let (tx, rx) = mpsc::channel::<Heard>();
    // True while the worker looks at partial audio, so partials never queue up.
    let busy = Arc::new(AtomicBool::new(false));
    let worker_busy = busy.clone();
    // Hands-free starts in command mode, so no key or click is necessary.
    let control = Arc::new(AtomicBool::new(!opts.hold));
    let worker_control = control.clone();
    let worker_overlay = overlay.clone();
    let engine = stt.name().to_string();
    let dry_run = opts.dry_run;
    // Set when dictation stops, so queued speech is not typed afterwards.
    let closed = Arc::new(AtomicBool::new(false));
    let worker_closed = closed.clone();
    let worker = std::thread::spawn(move || {
        let runtime = match tokio::runtime::Runtime::new() {
            Ok(r) => r,
            Err(e) => return eprintln!("runtime: {e}"),
        };
        let mut session = Session {
            awake: true,
            control: worker_control,
            overlay: worker_overlay.clone(),
            ..Default::default()
        };
        let mut opened: Option<String> = None;
        for heard in rx {
            let (utterance, last, over_audio) = match heard {
                Heard::Partial(u, played) => (u, false, played),
                Heard::Final(u, played) => (u, true, played),
            };
            let started = Instant::now();
            let text = match runtime.block_on(stt.transcribe(&utterance, rate)) {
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
            if !last {
                if session.awake {
                    show(&worker_overlay, CompanionState::Listening, text.trim());
                    let early =
                        early_open(&text).filter(|a| !over_audio && opened.as_ref() != Some(a));
                    if let Some(app) = early {
                        println!(
                            "{:>5} ms  early: open {app:?}",
                            started.elapsed().as_millis()
                        );
                        if !dry_run {
                            let line = format!("open {app:?}");
                            if let Err(e) = desktop.act(&[line]) {
                                eprintln!("{e}");
                            }
                        }
                        opened = Some(app);
                    }
                }
                worker_busy.store(false, Ordering::SeqCst);
                continue;
            }
            opened = None;
            let action = route_in(&text, session.awake, session.control.load(Ordering::SeqCst));
            println!("{:>5} ms  {action:?}", started.elapsed().as_millis());
            if over_audio && needs_a_person(&action) {
                println!("        ignored: the PC plays sound");
                session.say("Your PC plays sound. Hold right Ctrl for commands.");
                continue;
            }
            if action == Action::Ignore && session.control.load(Ordering::SeqCst) {
                // Say why nothing occurred, or the user cannot know.
                session.say(&format!("Not a command: {}", text.trim()));
                continue;
            }
            let session_action = action.clone();
            if let Err(e) = session.apply(action, desktop.as_ref(), dry_run) {
                eprintln!("{e}");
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

    let detector = bluemoon_voice::silero(rate);
    if detector.is_some() {
        println!("Silero voice detector: on.");
    }
    let mut vad = EnergyVad::new(rate)
        .with_detector(detector)
        .with_hangover_ms(HANGOVER_MS);
    let mut held: Vec<i16> = Vec::new();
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
    while !stop.load(Ordering::SeqCst) {
        vad.set_hangover_ms(if control.load(Ordering::SeqCst) {
            COMMAND_HANGOVER_MS
        } else {
            HANGOVER_MS
        });
        let mut so_far: Option<Vec<i16>> = None;
        let chunk = mic.next_chunk(Duration::from_millis(100));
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
                    if u.len() >= seen + partial_step {
                        so_far = Some(u);
                    }
                    None
                }
                _ => None,
            }
        };
        if let Some(u) = so_far {
            seen = u.len();
            if !busy.swap(true, Ordering::SeqCst) && tx.send(Heard::Partial(u, over_audio)).is_err()
            {
                return Err("the speech worker stopped".into());
            }
        }
        let finished = utterance.as_ref().is_some_and(|u| !u.is_empty());
        if finished {
            seen = 0;
        }
        if finished || (!opts.hold && vad.is_idle()) {
            (playing, quiet, key_held) = (0, 0, false);
        }
        if let Some(u) = utterance.filter(|u| long_enough(u)) {
            if tx.send(Heard::Final(u, over_audio)).is_err() {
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

    #[test]
    fn plain_speech_is_typed_without_fillers() {
        assert_eq!(
            route("Um, send the uh report today.", true),
            Action::Type("Send the report today.".into())
        );
        assert_eq!(route("um", true), Action::Ignore);
        assert_eq!(route("...", true), Action::Ignore);
    }

    #[test]
    fn command_mode_performs_a_compound_sentence() {
        assert_eq!(
            route_in("Go type in ChatGPT.", true, true),
            Action::Command("Go type in ChatGPT".into())
        );
        assert_eq!(
            route_in("Ask ChatGPT what is Rust?", true, true),
            Action::Command("Ask ChatGPT what is Rust".into())
        );
        assert_eq!(route_in("I like ChatGPT.", true, true), Action::Ignore);
    }

    #[test]
    fn an_old_document_is_not_a_new_one() {
        assert!(is_new_document("Untitled - Notepad", "untitled"));
        assert!(is_new_document("*Untitled - Notepad", "untitled"));
        assert!(!is_new_document("*api keys.txt - Notepad", "untitled"));
    }

    #[test]
    fn wake_words_make_a_command() {
        assert_eq!(
            route("Hey, Blue Moon, open Notepad.", true),
            Action::Command("open Notepad".into())
        );
        assert_eq!(route("Bluemoon stop", true), Action::Stop);
        assert_eq!(route("Blue moon.", true), Action::Ignore);
        // The words in the middle of a sentence stay dictation.
        assert!(matches!(route("We saw a blue moon", true), Action::Type(_)));
    }

    #[test]
    fn editing_phrases_must_be_the_whole_utterance() {
        assert_eq!(route("New line.", true), Action::Press("shift+enter"));
        assert_eq!(route("Press enter", true), Action::Press("enter"));
        assert_eq!(route("Scratch that.", true), Action::Undo);
        assert!(matches!(
            route("a new line of shoes", true),
            Action::Type(_)
        ));
    }

    #[test]
    fn only_a_complete_app_name_opens_early() {
        assert_eq!(
            early_open("Blue moon, open Notepad and write"),
            Some("notepad".into())
        );
        assert_eq!(
            early_open("Blue Moon open Visual Studio Code then"),
            Some("visual studio code".into())
        );
        // The name is possibly not complete yet.
        assert_eq!(early_open("Blue moon, open Note"), None);
        // Dictation never opens anything.
        assert_eq!(early_open("open Notepad and write"), None);
        assert_eq!(early_open("Blue moon, delete it and close"), None);
    }

    /// A recording in growing pieces, as the listen loop sends it. Needs the
    /// speech model and `BLUEMOON_TEST_WAV`: `cargo test -- --ignored early_live`.
    #[tokio::test]
    #[ignore]
    async fn early_live() {
        let path = std::env::var("BLUEMOON_TEST_WAV").unwrap();
        let (samples, rate) = bluemoon_voice::read_wav(std::path::Path::new(&path)).unwrap();
        let stt = speech(&BlueMoonConfig::default()).unwrap();
        let step = (PARTIAL_EVERY_S * f64::from(rate)) as usize;
        let total = samples.len() as f64 / f64::from(rate);
        let mut end = step;
        while end < samples.len() {
            let text = stt.transcribe(&samples[..end], rate).await.unwrap();
            if let Some(app) = early_open(&text) {
                let at = end as f64 / f64::from(rate);
                println!("open {app:?} after {at:.1} s of {total:.1} s: {text:?}");
                return;
            }
            end += step;
        }
        panic!("no early open in {total:.1} s");
    }

    /// How well the speech model hears short commands. Put `c0.wav`, `c1.wav`
    /// and so on in `BLUEMOON_TEST_DIR`: `cargo test -- --ignored heard_live`.
    #[tokio::test]
    #[ignore]
    async fn heard_live() {
        let dir = std::path::PathBuf::from(std::env::var("BLUEMOON_TEST_DIR").unwrap());
        let stt = speech(&BlueMoonConfig::default()).unwrap();
        for n in 0.. {
            let Ok((samples, rate)) = bluemoon_voice::read_wav(&dir.join(format!("c{n}.wav")))
            else {
                break;
            };
            let started = Instant::now();
            let text = stt.transcribe(&samples, rate).await.unwrap();
            println!(
                "{:>4} ms  {text:?} -> {:?}",
                started.elapsed().as_millis(),
                route_in(&text, true, true)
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

    #[test]
    fn command_mode_needs_no_wake_words_and_ignores_talk() {
        assert_eq!(route("Control mode.", true), Action::Control(true));
        assert_eq!(
            route_in("Click Save.", true, true),
            Action::Command("Click Save".into())
        );
        assert_eq!(
            route_in("scroll down", true, true),
            Action::Command("scroll down".into())
        );
        assert_eq!(route_in("and then he said no", true, true), Action::Ignore);
        assert_eq!(
            route_in("dictation mode", true, true),
            Action::Control(false)
        );
        // In dictation mode the same words are text.
        assert!(matches!(route("Click Save.", true), Action::Type(_)));
    }

    #[test]
    fn asleep_ignores_all_but_the_wake_phrase() {
        assert_eq!(route("Stop listening.", true), Action::Sleep);
        assert_eq!(route("delete everything", false), Action::Ignore);
        assert_eq!(route("Blue Moon, open cmd", false), Action::Ignore);
        assert_eq!(route("Start listening", false), Action::Wake);
        assert_eq!(route("Blue Moon, wake up", false), Action::Wake);
    }

    /// Do one spoken command on the real screen. Set `BLUEMOON_SAY`:
    /// `cargo test -p bluemoon-cli --lib compose_live -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn compose_live() {
        let spoken = std::env::var("BLUEMOON_SAY").unwrap();
        let desktop = crate::desktop::LocalDesktop::new(BlueMoonConfig::default());
        desktop.set_mode("drive").unwrap();
        let mut session = Session {
            awake: true,
            ..Default::default()
        };
        session.control.store(true, Ordering::SeqCst);
        let action = route_in(&spoken, true, true);
        let started = Instant::now();
        let result = session.apply(action.clone(), &desktop, false);
        let front = bluemoon_core::winlist::foreground().map(|w| w.title);
        println!(
            "{action:?} -> {result:?} in {} ms, front {front:?}",
            started.elapsed().as_millis()
        );
        result.unwrap();
    }
}
