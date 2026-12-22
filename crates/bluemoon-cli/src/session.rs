//! Does what the user said: types, edits, opens, closes and shows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_core::dsl::Command;
use bluemoon_mcp::DesktopControl;
use bluemoon_overlay::{CompanionState, Overlay};

use crate::phrases::*;
use crate::words::key;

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

/// True when the summary of a quick command reports that it did not work.
fn is_problem(summary: &str) -> bool {
    ["error:", "refused:", "blocked", "needs confirmation"]
        .iter()
        .any(|p| summary.starts_with(p))
}

/// Run command lines. An error when one of them did not work.
fn do_lines(desktop: &dyn DesktopControl, lines: &[String]) -> Result<(), String> {
    let results = desktop.act(lines)?;
    let problem = results
        .iter()
        .filter_map(|r| r.split_once(" -> "))
        .find(|(_, result)| is_problem(result) || result.starts_with("needs the user"));
    problem.map_or(Ok(()), |(_, result)| Err(result.to_string()))
}

/// State that the worker keeps between utterances.
#[derive(Default)]
pub struct Session {
    pub awake: bool,
    /// Shared with the microphone loop, which ends sentences sooner.
    pub control: Arc<AtomicBool>,
    pub last_typed: usize,
    /// The text that appears while the user still speaks, and its window.
    pub live: crate::edit::Live,
    live_window: Option<isize>,
    /// The last scroll, for "again" and "a little more".
    instant: bluemoon_core::instant::InstantState,
    began: Option<Instant>,
    captions: Option<crate::captions::Captions>,
    /// A task for the agent that waits for "yes".
    offered_task: Option<(String, Instant)>,
    /// A window that waits for "confirm" before it closes.
    closing: Option<(String, Instant)>,
    #[cfg(windows)]
    ui: crate::voice_ui::VoiceUi,
    pub overlay: Option<Arc<Overlay>>,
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

#[cfg(windows)]
fn front_window() -> Option<isize> {
    bluemoon_core::winlist::foreground().map(|w| w.hwnd)
}

#[cfg(not(windows))]
fn front_window() -> Option<isize> {
    None
}

/// Windows can keep a new window behind the one in use.
#[cfg(windows)]
fn bring_to_front(app: &str) {
    if let Some(window) = bluemoon_core::winlist::find_window(app) {
        let _ = bluemoon_core::winlist::activate(window.hwnd);
    }
}

#[cfg(not(windows))]
fn bring_to_front(_: &str) {}

/// Ask the window to close, so the application can still offer to save.
#[cfg(windows)]
fn close_window(app: &str) -> Result<String, String> {
    let window =
        bluemoon_core::winlist::find_window(app).ok_or_else(|| format!("No window named {app}"))?;
    bluemoon_core::winlist::close_window(window.hwnd)?;
    Ok(window.title)
}

#[cfg(not(windows))]
fn close_window(_: &str) -> Result<String, String> {
    Err("closing needs Windows".into())
}

/// What was heard and what it meant, so a wrong command can be found later.
/// Dictated text is not stored, only its length.
pub fn record(heard: &str, action: &Action) {
    use std::io::Write;
    let Some(path) = crate::memory::folder().map(|d| d.join("heard.log")) else {
        return;
    };
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::remove_file(&path);
    }
    let line = match action {
        Action::Type(text) => format!("typed {} characters", text.chars().count()),
        other => format!("{other:?} from {:?}", heard.trim()),
    };
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{at} {line}");
    }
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
    /// Awake, with nothing typed yet. `control` is shared with the microphone.
    pub fn new(control: Arc<AtomicBool>, overlay: Option<Arc<Overlay>>) -> Self {
        Self {
            awake: true,
            control,
            overlay,
            ..Default::default()
        }
    }

    /// Change the screen text of the sentence in progress.
    fn retype(&mut self, (erase, add): (usize, String)) -> Result<(), String> {
        for _ in 0..erase {
            send(&press("backspace"))?;
        }
        if add.is_empty() {
            return Ok(());
        }
        send(&Command::Type { text: add })
    }

    /// Show the words that two looks at the audio agree on.
    pub fn hear_live(&mut self, text: &str) {
        // Words for Blue Moon are not text.
        let said = key(text);
        if said.starts_with("blue") || said.starts_with("hey") || crate::edit::keys(text).is_some()
        {
            return;
        }
        let window = front_window();
        if self.live.typed.is_empty() {
            self.live_window = window;
        } else if self.live_window != window {
            return;
        }
        let change = self.live.hear(&polish(text));
        if let Err(e) = self.retype(change) {
            eprintln!("{e}");
        }
    }

    /// End the sentence in progress. True when its text is now complete, so
    /// the action is done. Else the live text is erased and the action runs.
    pub fn end_live(&mut self, action: &Action) -> bool {
        let mut live = std::mem::take(&mut self.live);
        // Never press keys in a window that did not get the words.
        if live.typed.is_empty() || self.live_window != front_window() {
            return false;
        }
        let target = match action {
            Action::Type(text) => format!("{text} "),
            _ => String::new(),
        };
        let change = live.finish(&target);
        if let Err(e) = self.retype(change) {
            eprintln!("{e}");
        }
        self.last_typed = target.chars().count();
        matches!(action, Action::Type(_))
    }

    /// Captions, folders and "show me how to ...".
    #[cfg(windows)]
    fn assist(&mut self, task: &str, desktop: &dyn DesktopControl) -> Option<Result<(), String>> {
        let words = key(task);
        match crate::captions::parse(&words) {
            Some(crate::captions::Ask::Stop) => {
                self.captions = None;
                return Some(Ok(()));
            }
            Some(crate::captions::Ask::Start(language)) => {
                self.captions = None;
                let Some(overlay) = self.overlay.clone() else {
                    return Some(Err("Captions need the island.".into()));
                };
                let cfg = BlueMoonConfig::load().0;
                let started = crate::captions::Captions::start(overlay, &cfg, language);
                return Some(started.map(|c| self.captions = Some(c)));
            }
            None => {}
        }
        if is_guide(&words) {
            let started = desktop.run_task(task, Some("guide".into()), None);
            return Some(started.map(|_| ()));
        }
        let ask = file_ask(task)?;
        let in_explorer =
            bluemoon_core::winlist::foreground().is_some_and(|w| w.exe == "explorer.exe");
        if !in_explorer {
            return Some(Err("Open a folder first.".into()));
        }
        let (chord, name) = match ask {
            FileAsk::NewFolder(name) => ("control+shift+n", name),
            FileAsk::Rename(name) => ("f2", Some(name)),
        };
        let done = send(&press(chord)).and_then(|()| {
            let Some(name) = name else { return Ok(()) };
            // Explorer opens the name field first.
            std::thread::sleep(Duration::from_millis(700));
            send(&Command::Type { text: name })?;
            send(&press("enter"))
        });
        Some(done)
    }

    /// Scroll in the window in front, or click at the pointer. No model.
    #[cfg(windows)]
    fn point(&mut self, task: &str, desktop: &dyn DesktopControl) -> Option<Result<(), String>> {
        let words = key(task);
        if !at_pointer(&words) {
            return None;
        }
        let window = bluemoon_core::winlist::foreground()?;
        let pointer = if words.contains("click") {
            bluemoon_capture::display::cursor_position().map(|p| (p.x, p.y))
        } else {
            let middle = window.rect.center();
            Some((middle.x, middle.y))
        };
        let ctx = bluemoon_core::instant::InstantCtx {
            frame: Some((
                window.rect.width.max(1) as u32,
                window.rect.height.max(1) as u32,
            )),
            pointer,
            platform: "windows",
        };
        let now = self.began.get_or_insert_with(Instant::now).elapsed();
        let lines = bluemoon_core::instant::match_instant(
            &words,
            &ctx,
            &mut self.instant,
            now.as_millis() as u64,
        )?;
        Some(do_lines(desktop, &lines))
    }

    /// "close Notepad" waits for "confirm", because work can be lost.
    fn close(&mut self, task: &str) -> Option<Result<(), String>> {
        if key(task) == "confirm" {
            let (app, asked) = self.closing.take()?;
            if asked.elapsed() > Duration::from_secs(10) {
                return Some(Err("Too late. Say the command again.".into()));
            }
            return Some(close_window(&app).map(|name| self.say(&format!("Closed {name}"))));
        }
        self.closing = None;
        let app = close_target(task)?;
        let name = if app.is_empty() {
            "this window"
        } else {
            app.as_str()
        };
        self.say(&format!("Say confirm to close {name}"));
        self.closing = Some((app, Instant::now()));
        Some(Ok(()))
    }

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
            do_lines(desktop, &[format!("open {app:?}")])?;
            if ask.text.is_some() || ask.dictate {
                let started = Instant::now();
                while !in_front(app) {
                    if started.elapsed() > OPEN_WAIT {
                        return Err(format!("{app} did not open. Nothing typed."));
                    }
                    std::thread::sleep(Duration::from_millis(250));
                    bring_to_front(app);
                }
                std::thread::sleep(SETTLE);
                if let Some((_, start)) = DOCUMENT_APPS.iter().find(|(a, _)| *a == app) {
                    new_document(start)?;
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

    /// The agent can change much, so a task that a model guessed needs a "yes".
    pub fn offer_task(&mut self, task: &str) {
        self.say(&format!("Say yes to start: {task}"));
        self.offered_task = Some((task.to_string(), Instant::now()));
    }

    /// The offered task, when these words accept it. Other words cancel it.
    pub fn accepted_task(&mut self, words: &str) -> Option<String> {
        let (task, asked) = self.offered_task.take()?;
        (is_yes(words) && asked.elapsed() < Duration::from_secs(15)).then_some(task)
    }

    /// Do the steps of a routine in a row. A step that fails ends the row.
    pub fn routine(
        &mut self,
        steps: &[String],
        desktop: &dyn DesktopControl,
    ) -> Result<(), String> {
        /// A long agent step gets this time.
        const LONGEST: Duration = Duration::from_secs(120);
        for (n, step) in steps.iter().enumerate() {
            self.say(&format!("{} of {}: {step}", n + 1, steps.len()));
            // The user saved this step, so it needs no "confirm". The
            // application itself can still offer to save.
            match close_target(step) {
                Some(app) => {
                    close_window(&app)?;
                }
                None => self.apply(route_in(step, true, true), desktop, false)?,
            }
            // The next step waits for an agent task. Its words must not change it.
            let began = Instant::now();
            while began.elapsed() < LONGEST
                && desktop.tasks()?.iter().any(|t| t.status == "running")
            {
                std::thread::sleep(Duration::from_millis(200));
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        Ok(())
    }

    /// Show a short text in the island.
    pub fn say(&self, text: &str) {
        println!("        {text}");
        if let Some(ov) = &self.overlay {
            ov.set_pill(CompanionState::Done, text);
        }
    }

    pub fn apply(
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
                if let Some(result) = self.close(&task) {
                    return result;
                }
                if let Some(chords) = crate::edit::keys(&task) {
                    return chords.iter().try_for_each(|c| send(&press(c)));
                }
                #[cfg(windows)]
                if let Some(result) = self.assist(&task, desktop) {
                    return result;
                }
                #[cfg(windows)]
                if let Some(result) = self.point(&task, desktop) {
                    return result;
                }
                if let Some(names) = open_many(&task) {
                    let lines: Vec<String> = names.iter().map(|n| format!("open {n:?}")).collect();
                    return do_lines(desktop, &lines);
                }
                if let Some(ask) = crate::compose::parse(&task) {
                    return self.compose(ask, desktop);
                }
                #[cfg(windows)]
                if let Some(command) = crate::voice_ui::parse(&task) {
                    let result = self.ui.run(command, self.overlay.as_deref());
                    return result.map(|text| self.say(&text));
                }
                // While a task runs, the words change that task.
                if desktop.steer(&task).is_ok() {
                    return Ok(());
                }
                // "switch to" an application that is not open yet opens it.
                #[cfg(windows)]
                if let Some(app) = key(&task).strip_prefix("switch to ") {
                    if bluemoon_core::winlist::find_window(app).is_none() {
                        return do_lines(desktop, &[format!("open {app:?}")]);
                    }
                }
                let id = desktop.run_task(&task, None, None)?;
                // A quick command that failed must not look like a success.
                let done = desktop.task_status(id).ok().filter(|t| t.status == "done");
                if let Some(problem) = done.map(|t| t.summary).filter(|s| is_problem(s)) {
                    return Err(problem);
                }
                Ok(())
            }
            Action::Stop => desktop.stop(),
            Action::Sleep | Action::Wake | Action::Control(_) | Action::Ignore => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{speech, PARTIAL_EVERY_S};

    #[test]
    fn an_old_document_is_not_a_new_one() {
        assert!(is_new_document("Untitled - Notepad", "untitled"));
        assert!(is_new_document("*Untitled - Notepad", "untitled"));
        assert!(!is_new_document("*api keys.txt - Notepad", "untitled"));
    }

    /// Do one spoken command on the real screen. Set `BLUEMOON_SAY`:
    /// `cargo test -p bluemoon-cli --lib compose_live -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn compose_live() {
        let spoken = std::env::var("BLUEMOON_SAY").unwrap();
        let desktop = crate::desktop::LocalDesktop::new(BlueMoonConfig::load().0);
        desktop.set_mode("drive").unwrap();
        let mut session = Session {
            awake: true,
            ..Default::default()
        };
        session.control.store(true, Ordering::SeqCst);
        // Several sentences: put ";" between them.
        for said in spoken.split(';') {
            let action = route_in(said, true, true);
            let started = Instant::now();
            let result = session.apply(action.clone(), &desktop, false);
            println!(
                "{action:?} -> {result:?} in {} ms",
                started.elapsed().as_millis()
            );
            result.unwrap();
            std::thread::sleep(Duration::from_millis(600));
        }
        // An agent task goes on after the command returns.
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(40)
            && desktop
                .tasks()
                .unwrap()
                .iter()
                .any(|t| t.status == "running")
        {
            std::thread::sleep(Duration::from_millis(200));
        }
        for task in desktop.tasks().unwrap() {
            let ms = began.elapsed().as_millis();
            println!("task {}: {} after {ms} ms", task.status, task.summary);
        }
        let front = bluemoon_core::winlist::foreground().map(|w| w.title);
        println!("front {front:?}");
    }

    /// Type a recording at the cursor as it is spoken, in real time. Open the
    /// target first, then set `BLUEMOON_TEST_WAV`:
    /// `cargo test -p bluemoon-cli --lib live_typing_live -- --ignored --nocapture`.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore]
    async fn live_typing_live() {
        let path = std::env::var("BLUEMOON_TEST_WAV").unwrap();
        let (samples, rate) = bluemoon_voice::read_wav(std::path::Path::new(&path)).unwrap();
        let mut cfg = BlueMoonConfig::default();
        cfg.model.stt = std::env::var("BLUEMOON_TEST_STT").unwrap_or_default();
        let stt = speech(&cfg).unwrap();
        let desktop = crate::desktop::LocalDesktop::new(cfg);
        desktop.set_mode("drive").unwrap();
        let mut session = Session {
            awake: true,
            ..Default::default()
        };
        let open = Action::Command("Open Notepad and type".into());
        session.apply(open, &desktop, false).unwrap();
        let began = Instant::now();
        let total = samples.len() as f64 / f64::from(rate);
        loop {
            std::thread::sleep(Duration::from_secs_f64(PARTIAL_EVERY_S).saturating_sub(
                Duration::from_millis(began.elapsed().as_millis() as u64 % 450),
            ));
            let at = began.elapsed().as_secs_f64();
            if at >= total {
                break;
            }
            let end = (at * f64::from(rate)) as usize;
            let text = stt.transcribe(&samples[..end], rate).await.unwrap();
            session.hear_live(&text);
            println!(
                "{:>5.2} s spoken, on screen at {:>5.2} s: {:?}",
                at,
                began.elapsed().as_secs_f64(),
                session.live.typed
            );
        }
        let text = stt.transcribe(&samples, rate).await.unwrap();
        let action = route_in(&text, true, false);
        assert!(session.end_live(&action), "{action:?}");
        println!(
            "speech {total:.2} s, done at {:.2} s: {text:?}",
            began.elapsed().as_secs_f64()
        );
    }
}
