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
    /// When and where "type ..." wrote. The next words can belong to it.
    wrote: Option<(Instant, isize)>,
    /// The window of the text that "scratch that" erases.
    typed_in: Option<isize>,
    /// The drive or folder that the person went to, for the next sentence.
    place: Option<(String, Instant)>,
    /// The last calculation, for "type the answer".
    pub answer: Option<String>,
    #[cfg(windows)]
    ui: crate::voice_ui::VoiceUi,
    pub overlay: Option<Arc<Overlay>>,
}

fn here_and_now() -> Option<(Instant, isize)> {
    Some((Instant::now(), front_window()?))
}

/// The recognizer starts each sentence with a capital letter. "I" keeps it.
fn without_capital(words: &str) -> String {
    let first = words.split(' ').next().unwrap_or_default();
    let is_name =
        first == "I" || first.starts_with("I'") || first.chars().skip(1).any(char::is_uppercase);
    match words.chars().next() {
        Some(c) if !is_name => c.to_lowercase().chain(words.chars().skip(1)).collect(),
        _ => words.to_string(),
    }
}

/// "No, just hello" and "All right, and go to ..." talk to Blue Moon.
fn talks_back(words: &str) -> bool {
    const OPENERS: &[&str] = &[
        "no", "not", "nope", "wait", "sorry", "actually", "alright", "all", "okay", "ok", "i",
        "that", "delete", "remove", "blue", "now", "can", "could",
    ];
    let k = key(words);
    let mut w = k.split_whitespace();
    let first = w.next().unwrap_or_default();
    match first {
        // "All the files are ready" and "I will be late" are text.
        "all" => w.next() == Some("right"),
        "i" => matches!(w.next(), Some("said" | "meant")),
        "can" | "could" => w.next() == Some("you"),
        "that" => matches!(w.next(), Some("is" | "was")) && w.next() == Some("wrong"),
        _ => OPENERS.contains(&first),
    }
}

/// "7:05 AM".
fn clock_words(hour: u32, minute: u32) -> String {
    let half = if hour < 12 { "AM" } else { "PM" };
    let hour = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour}:{minute:02} {half}")
}

/// The time from now to the next hour and minute.
fn until(hour: u32, minute: u32, now: (u32, u32, u32)) -> Duration {
    const DAY: u32 = 86_400;
    let at = hour * 3600 + minute * 60;
    let now = now.0 * 3600 + now.1 * 60 + now.2;
    let left = (at + DAY - now) % DAY;
    Duration::from_secs(u64::from(if left == 0 { DAY } else { left }))
}

/// "Go to D drive" counts for the next orders for this long.
const PLACE_LASTS: Duration = Duration::from_secs(90);
/// How long a new window gets to show its name.
const OPEN_WAIT: Duration = Duration::from_secs(8);
/// A page with no text field that says so gets this time, then the words.
const SETTLE: Duration = Duration::from_millis(2500);
/// Time between two looks at a window that opens.
const LOOK: Duration = Duration::from_millis(30);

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
        std::thread::sleep(LOOK);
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
/// `level` is how loud the voice was, in dBFS.
pub fn record(heard: &str, action: &Action, level: f64) {
    record_line(&match action {
        Action::Type(text) | Action::Bullet(text) => {
            format!("{level:.0} dB  typed {} characters", text.chars().count())
        }
        other => format!("{level:.0} dB  {other:?} from {:?}", heard.trim()),
    });
}

/// Add one line with the time to the record on this PC.
pub fn record_line(line: &str) {
    use std::io::Write;
    let Some(path) = crate::memory::folder().map(|d| d.join("heard.log")) else {
        return;
    };
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::remove_file(&path);
    }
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
    let (app, _) = crate::apps::want(app);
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
        self.typed_in = front_window();
        matches!(action, Action::Type(_))
    }

    /// Captions, folders and "show me how to ...".
    #[cfg(windows)]
    fn assist(&mut self, task: &str, desktop: &dyn DesktopControl) -> Option<Result<(), String>> {
        let words = key(task);
        if let Some(is_on) = crate::autostart::parse(&words) {
            return Some(crate::autostart::set(is_on).map(|()| {
                self.say(if is_on {
                    "Blue Moon starts with Windows"
                } else {
                    "Blue Moon does not start with Windows"
                });
            }));
        }
        if crate::update::is_install_asked(&words) {
            let text = match crate::update::check() {
                Ok(text) => text,
                Err(e) => return Some(Err(e)),
            };
            if !text.contains("is out") {
                self.say(&text);
                return Some(Ok(()));
            }
            let question = "Update Blue Moon now? It starts again after that. Say yes or no.";
            return Some(self.after_yes(question, || {
                crate::update::install().map(|()| "Updating. I will be back soon".into())
            }));
        }
        if crate::update::is_asked(&words) {
            return Some(crate::update::check().map(|text| {
                self.say(&text);
            }));
        }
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

    /// Do one everyday order.
    #[cfg(windows)]
    fn everyday(
        &mut self,
        job: crate::everyday::Job,
        desktop: &dyn DesktopControl,
    ) -> Result<(), String> {
        use crate::everyday::Job;
        use crate::system::{self, Radio};
        use bluemoon_core::hardware;
        let on = |is_on| if is_on { "on" } else { "off" };
        let said = match job {
            Job::Keys(chords) => {
                for chord in &chords {
                    send(&press(chord))?;
                    std::thread::sleep(Duration::from_millis(80));
                }
                return Ok(());
            }
            Job::Open(page) => return crate::executor::show(page),
            Job::Volume(n) => {
                if !bluemoon_voice::mic_volume::set_speaker(n as f32 / 100.0) {
                    return Err("Windows did not change the volume.".into());
                }
                format!("Volume {n} percent")
            }
            Job::Louder(steps) => {
                let chord = if steps > 0 { "volumeup" } else { "volumedown" };
                for _ in 0..steps.unsigned_abs() {
                    send(&press(chord))?;
                }
                return Ok(());
            }
            Job::Brightness(n) => {
                format!("Brightness {} percent", system::brightness(Some(n), 0)?)
            }
            Job::Brighter(by) => format!("Brightness {} percent", system::brightness(None, by)?),
            Job::Bluetooth(is_on) => {
                system::radio(Radio::Bluetooth, is_on)?;
                format!("Bluetooth is {}", on(is_on))
            }
            Job::Wifi(is_on) => {
                system::radio(Radio::Wifi, is_on)?;
                format!("Wi-Fi is {}", on(is_on))
            }
            Job::DarkMode(is_on) => {
                system::dark_mode(is_on)?;
                format!("Dark mode is {}", on(is_on))
            }
            Job::FullScreen => {
                let front = bluemoon_core::winlist::foreground();
                let title = front.as_ref().map_or("", |w| &w.title).to_lowercase();
                let is_browser = front
                    .as_ref()
                    .is_some_and(|w| crate::executor::is_browser(&w.exe));
                // In a video of YouTube the letter F fills the screen with the video.
                let chord = match is_browser {
                    true if title.contains("youtube") => "f",
                    true => "f11",
                    false => return do_lines(desktop, &["window maximize".to_string()]),
                };
                return send(&press(chord));
            }
            Job::Seek(seconds) => {
                let title = bluemoon_core::winlist::foreground()
                    .map(|w| w.title.to_lowercase())
                    .unwrap_or_default();
                // YouTube: J and L are ten seconds. Other players: an arrow is
                // five or ten.
                let is_youtube = title.contains("youtube");
                let step = if is_youtube { 10 } else { 5 };
                let chord = match (is_youtube, seconds > 0) {
                    (true, true) => "l",
                    (true, false) => "j",
                    (false, true) => "right",
                    (false, false) => "left",
                };
                for _ in 0..(seconds.unsigned_abs().div_ceil(step)).clamp(1, 60) {
                    send(&press(chord))?;
                    std::thread::sleep(Duration::from_millis(30));
                }
                return Ok(());
            }
            Job::FindText(words) => {
                // In a terminal the words and Enter would be a command, and in a
                // mail program Ctrl+F is "forward".
                const DOCUMENTS: &[&str] = &[
                    "notepad.exe",
                    "winword.exe",
                    "excel.exe",
                    "acrobat.exe",
                    "acrord32.exe",
                    "code.exe",
                    "notepad++.exe",
                    "soffice.bin",
                ];
                let can_find = bluemoon_core::winlist::foreground().is_some_and(|w| {
                    crate::executor::is_browser(&w.exe) || DOCUMENTS.contains(&w.exe.as_str())
                });
                if !can_find {
                    return Err("I can look for words only in a browser or a document.".into());
                }
                send(&press("control+f"))?;
                std::thread::sleep(Duration::from_millis(250));
                send(&Command::Type { text: words })?;
                return send(&press("enter"));
            }
            Job::Lock => return system::lock(),
            Job::Sleep => {
                return self.after_yes("Put the PC to sleep? Say yes or no.", || {
                    system::sleep().map(|()| "Sleeping".into())
                });
            }
            Job::ShutDown => {
                return self.after_yes("Shut down the PC? Say yes or no.", || {
                    system::power_off(false).map(|()| "Shutting down".into())
                });
            }
            Job::Restart => {
                return self.after_yes("Restart the PC? Say yes or no.", || {
                    system::power_off(true).map(|()| "Restarting".into())
                });
            }
            Job::EmptyBin => {
                let question = "Delete all in the Recycle Bin? It cannot come back. Say yes or no.";
                return self.after_yes(question, || {
                    system::empty_bin().map(|()| "The Recycle Bin is empty".into())
                });
            }
            Job::CloseAllTabs => {
                let window = front_window();
                return self.after_yes(
                    "Close all tabs of this window? Say yes or no.",
                    move || {
                        // The person can have another window in front now.
                        if window.is_none() || window != front_window() {
                            return Err("Another window came to the front, so I stopped.".into());
                        }
                        send(&press("control+shift+w")).map(|()| "All tabs are closed".into())
                    },
                );
            }
            Job::Time => {
                let (hour, minute, _) = hardware::local_time();
                format!("It is {}", clock_words(hour, minute))
            }
            Job::Date => {
                const DAYS: [&str; 7] = [
                    "Sunday",
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday",
                ];
                const MONTHS: [&str; 12] = [
                    "January",
                    "February",
                    "March",
                    "April",
                    "May",
                    "June",
                    "July",
                    "August",
                    "September",
                    "October",
                    "November",
                    "December",
                ];
                let day = hardware::local_day();
                let month = MONTHS.get((day / 100 % 100) as usize - 1).unwrap_or(&"");
                let name = DAYS.get(hardware::local_weekday()).unwrap_or(&"");
                format!("{name}, {} {month} {}", day % 100, day / 10_000)
            }
            Job::Battery => {
                let now = hardware::HardwareProfile::detect();
                match (now.battery_percent, now.on_battery) {
                    (Some(p), true) => format!("Battery {p} percent"),
                    (Some(p), false) => format!("Battery {p} percent, and it charges"),
                    (None, _) => "This PC has no battery".into(),
                }
            }
            Job::Space(letter) => {
                let letters = letter.map_or_else(|| crate::local::drives().to_vec(), |l| vec![l]);
                let gb = |bytes: u64| bytes / 1_000_000_000;
                let rows: Vec<String> = letters
                    .iter()
                    .filter_map(|l| {
                        let (free, all) = system::space(*l)?;
                        Some(format!("Drive {l}: {} GB free of {}", gb(free), gb(all)))
                    })
                    .collect();
                if rows.is_empty() {
                    return Err("I cannot read this drive.".into());
                }
                rows.join(". ")
            }
            Job::Timer(time, note) => {
                self.remind(time, note);
                let all = time.as_secs();
                match (all / 60, all % 60) {
                    (0, s) => format!("Timer: {s} seconds"),
                    (m, 0) => format!("Timer: {m} minutes"),
                    (m, s) => format!("Timer: {m} minutes {s} seconds"),
                }
            }
            Job::Alarm(hour, minute, note) => {
                self.remind(until(hour, minute, hardware::local_time()), note);
                format!(
                    "Alarm at {}. Keep Blue Moon open",
                    clock_words(hour, minute)
                )
            }
        };
        self.say(&said);
        Ok(())
    }

    /// Ring and show the words after a time. It lives as long as this program.
    #[cfg(windows)]
    fn remind(&self, time: Duration, note: String) {
        let overlay = self.overlay.clone();
        std::thread::spawn(move || {
            std::thread::sleep(time);
            let text = if note.is_empty() {
                "Time is up".to_string()
            } else {
                format!("Reminder: {note}")
            };
            // The island gets small again, so it shows the words some times.
            for _ in 0..3 {
                if let Some(ov) = &overlay {
                    ov.set_pill(CompanionState::Done, text.as_str());
                }
                crate::system::ring();
                std::thread::sleep(Duration::from_secs(8));
            }
        });
    }

    /// Open a place, or find, open or play a file of this PC. `None` when it is
    /// not here and can be elsewhere, such as a song on a website.
    fn local(&mut self, wish: crate::local::Local) -> Option<Result<(), String>> {
        use crate::files::find::{self, Wanted};
        use crate::local::{folder_of, Local, Verb};
        let (verb, what, place, is_folder, is_sure) = match wish {
            Local::Place(place) => {
                self.place = Some((place.clone(), Instant::now()));
                return Some(crate::executor::show(&place).map(|()| {
                    self.say(&format!("{} is open", crate::local::name_of(&place)));
                }));
            }
            Local::File {
                verb,
                what,
                place,
                is_folder,
                is_sure,
            } => (verb, what, place, is_folder, is_sure),
        };
        // "Go to D drive" and then "play Inception": the same place.
        let recent = self
            .place
            .take()
            .filter(|(_, at)| at.elapsed() < PLACE_LASTS)
            .map(|(place, _)| place);
        let is_sure = is_sure || recent.is_some();
        let place = place.or(recent);
        let mut wanted = Wanted::new(&what);
        if verb == Verb::Play {
            wanted = wanted.playable();
        }
        if is_folder {
            wanted = wanted.folder();
        }
        if is_sure {
            self.say(&format!("Looking for {what}"));
        }
        let inside = place.as_deref().and_then(folder_of);
        let (found, is_cut) = match (&inside, is_sure) {
            (Some(folder), _) => {
                find::look(&wanted, std::slice::from_ref(folder), find::DRIVE_TIME)
            }
            (None, true) => find::look(&wanted, &find::everywhere(), find::DRIVE_TIME),
            // A song: only a short look, because it is often on a website.
            (None, false) => find::look(&wanted, &find::places(), Duration::from_millis(600)),
        };
        let Some(best) = found.first() else {
            let where_ = place.map_or("this PC".to_string(), |p| crate::local::name_of(&p));
            // Never say that a file is not there when a part was not read.
            let said = if is_cut {
                format!("I did not find \"{what}\" in time. {where_} is very busy. Say its folder.")
            } else {
                format!("I found no \"{what}\" on {where_}.")
            };
            return is_sure.then_some(Err(said));
        };
        self.place = inside.and(place).map(|p| (p, Instant::now()));
        let name = best
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let others = found.iter().filter(|f| f.score == best.score).count() - 1;
        let more = match others {
            0 => String::new(),
            n => format!(". {n} more fit"),
        };
        let done = match verb {
            Verb::Find if !is_folder => {
                find::reveal(&best.path).map(|()| format!("Here is {name}{more}"))
            }
            _ => {
                let verb = if verb == Verb::Play {
                    "Playing"
                } else {
                    "Opened"
                };
                let said = format!("{verb} {name}{more}");
                let mut path = best.path.display().to_string();
                if is_folder {
                    // Without this, "taxes" can also mean "taxes.exe" beside it.
                    path.push('\\');
                }
                if !is_folder && !crate::files::is_document(&name) {
                    let question = format!("Open {name}? It can run a program. Say yes or no.");
                    return Some(self.after_yes(&question, move || {
                        crate::executor::show(&path).map(|()| said)
                    }));
                }
                crate::executor::show(&path).map(|()| said)
            }
        };
        Some(done.map(|said| self.say(&said)))
    }

    /// Ask one question in the island, and do the work after a "yes". It has its
    /// own thread: the voice loop must stay free, because it hears the answer.
    fn after_yes(
        &self,
        question: &str,
        work: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) -> Result<(), String> {
        const TIME: Duration = Duration::from_secs(30);
        let island = self
            .overlay
            .clone()
            .ok_or("Nobody can answer the question for this, so I did not do it.")?;
        let question = question.to_string();
        std::thread::spawn(move || {
            let is_agreed =
                crate::guard::while_asking(|| island.ask(&question, TIME)) == Some(true);
            let (state, said) = match is_agreed.then(work) {
                Some(Ok(said)) => (CompanionState::Done, said),
                Some(Err(e)) => (CompanionState::Error, e),
                None => (CompanionState::Paused, "I did not do it".to_string()),
            };
            island.set_pill(state, said.as_str());
        });
        Ok(())
    }

    /// Scroll in the window in front, or click at the pointer. No model.
    #[cfg(windows)]
    fn point(&mut self, task: &str, desktop: &dyn DesktopControl) -> Option<Result<(), String>> {
        let words = key(task);
        if !at_pointer(&words) {
            return None;
        }
        // "press it" means a click where the pointer is.
        let is_press =
            words.starts_with("press") || ["click it", "click that"].contains(&words.as_str());
        let is_press = is_press || crate::phrases::is_click_here(&words);
        let words = if is_press { "click".to_string() } else { words };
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

    /// "close Notepad" closes it. No question: the window gets a normal close
    /// request, so the application can still offer to save.
    fn close(&mut self, task: &str) -> Option<Result<(), String>> {
        let app = close_target(task)?;
        Some(close_window(&app).map(|name| self.say(&format!("Closed {name}"))))
    }

    /// Open the application, then type. Nothing is typed when the application
    /// does not come to the front, so text never goes to a wrong window.
    fn compose(
        &mut self,
        ask: crate::compose::Compose,
        is_open: bool,
        desktop: &dyn DesktopControl,
    ) -> Result<(), String> {
        let app = ask.app.as_deref();
        if let Some(app) = app {
            if !is_open {
                self.say(&format!("Opening {app}"));
                do_lines(desktop, &[format!("open {app:?}")])?;
            }
            if ask.text.is_some() || ask.dictate {
                let started = Instant::now();
                while !in_front(app) {
                    if started.elapsed() > OPEN_WAIT {
                        return Err(format!("{app} did not open. Nothing typed."));
                    }
                    // A new window gets some time to come to the front itself.
                    if started.elapsed() > Duration::from_millis(400) {
                        bring_to_front(app);
                    }
                    std::thread::sleep(LOOK);
                }
                let editor = DOCUMENT_APPS.iter().find(|(a, _)| *a == app);
                self.wait_for_text_field(editor.is_some());
                if let Some((_, start)) = editor {
                    new_document(start)?;
                    self.wait_for_text_field(true);
                }
            }
        }
        if let Some(mut text) = ask.text {
            if let Some(answer) = self.answer.as_ref() {
                if crate::math::means_answer(&crate::words::key(&text)) {
                    text.clone_from(answer);
                }
            }
            self.last_typed = if ask.send { 0 } else { text.chars().count() };
            self.typed_in = front_window();
            send(&Command::Type { text })?;
            self.wrote = (!ask.send).then(here_and_now).flatten();
            if ask.send {
                std::thread::sleep(Duration::from_millis(300));
                if app.is_some_and(|a| !in_front(a)) {
                    return Err("The window changed. Say press enter.".into());
                }
                send(&press("enter"))?;
            }
            if ask.save {
                std::thread::sleep(Duration::from_millis(300));
                if app.is_some_and(|a| !in_front(a)) {
                    return Err("The window changed. Say press control s.".into());
                }
                send(&press("control+s"))?;
            }
            #[cfg(windows)]
            let has_field = self.ui.can_type(true);
            #[cfg(not(windows))]
            let has_field = true;
            self.say(if has_field {
                "Done"
            } else {
                "I typed it, but I see no text field here."
            });
        }
        if ask.dictate {
            self.control.store(false, Ordering::SeqCst);
            self.say("Dictation mode. Say control mode to stop.");
        }
        Ok(())
    }

    /// "yes" or "no" to "Say confirm to ...". The answer is the command to run,
    /// or an empty text when the user said no.
    pub fn answered(&mut self, is_yes: bool) -> Option<&'static str> {
        #[cfg(windows)]
        let presses = self.ui.is_waiting();
        #[cfg(not(windows))]
        let presses = false;
        if !presses {
            return None;
        }
        if is_yes {
            return Some("confirm");
        }
        #[cfg(windows)]
        self.ui.forget();
        Some("")
    }

    /// "Type meeting notes" ... "call the bank on Monday": a person takes a
    /// breath, and the words go on in the same window. `began` is the time of
    /// the first new word.
    pub fn goes_on(&mut self, words: &str, began: Instant) -> Option<Result<(), String>> {
        const BREATH: Duration = Duration::from_millis(2500);
        let (at, window) = self.wrote?;
        let is_same = front_window() == Some(window);
        if began > at + BREATH || !is_same || talks_back(words) {
            return None;
        }
        let text = format!(", {}", without_capital(words.trim().trim_end_matches('.')));
        self.last_typed += text.chars().count();
        let sent = send(&Command::Type { text });
        self.wrote = here_and_now();
        Some(sent)
    }

    /// Wait until typed words have a place to go.
    fn wait_for_text_field(&mut self, is_editor: bool) {
        #[cfg(windows)]
        {
            let started = Instant::now();
            while started.elapsed() < SETTLE && !self.ui.can_type(is_editor) {
                std::thread::sleep(LOOK);
            }
        }
        #[cfg(not(windows))]
        let _ = is_editor;
    }

    /// Do one part of a longer sentence. `opened` is the application that an
    /// earlier part opened, so "type ..." goes there.
    pub fn step(
        &mut self,
        part: &str,
        opened: Option<&str>,
        desktop: &dyn DesktopControl,
    ) -> Result<(), String> {
        let ask = crate::compose::parse(part)
            .filter(|c| c.app.is_none() && c.text.is_some() && opened.is_some());
        if let Some(mut ask) = ask {
            ask.app = opened.map(str::to_string);
            return self.compose(ask, true, desktop);
        }
        self.apply(route_in(part, true, true), desktop, false)
    }

    /// The agent can change much, so a task that a model guessed needs a "yes".
    pub fn offer_task(&mut self, task: &str) {
        // "yes" answers the newest question only.
        #[cfg(windows)]
        self.ui.forget();
        self.say(&format!("{task}? Say yes to start."));
        self.offered_task = Some((task.to_string(), Instant::now()));
    }

    /// The offered task, when these words accept it. Other words cancel it.
    /// A "yes" that began before the offer is about something else.
    pub fn accepted_task(&mut self, words: &str, began: Instant) -> Option<String> {
        let (task, asked) = self.offered_task.take()?;
        let is_about_it = began >= asked && asked.elapsed() < Duration::from_secs(15);
        (is_yes(words) && is_about_it).then_some(task)
    }

    /// Do the steps of a routine in a row. A step that fails ends the row, and
    /// so does a stop: `is_stopped` is true when one was said meanwhile.
    pub fn routine(
        &mut self,
        steps: &[String],
        desktop: &dyn DesktopControl,
        is_stopped: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        /// A long agent step gets this time.
        const LONGEST: Duration = Duration::from_secs(120);
        for (n, step) in steps.iter().enumerate() {
            if is_stopped() {
                break;
            }
            self.say(&format!("{} of {}: {step}", n + 1, steps.len()));
            let newest = desktop.tasks()?.iter().map(|t| t.id).max();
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
            while !is_stopped()
                && began.elapsed() < LONGEST
                && desktop.tasks()?.iter().any(|t| t.status == "running")
            {
                std::thread::sleep(Duration::from_millis(200));
            }
            // The user stopped this step, so the next steps do not start.
            if desktop
                .tasks()?
                .iter()
                .any(|t| t.status == "stopped" && Some(t.id) > newest)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        Ok(())
    }

    /// Show a short text in the island.
    pub fn say(&self, text: &str) {
        // A question for a yes or a "confirm" waits for the person.
        let asks = text.starts_with("Say confirm") || text.ends_with("Say yes to start.");
        let state = if asks {
            CompanionState::Waiting
        } else {
            CompanionState::Done
        };
        self.tell(state, text);
    }

    /// Say that something did not work, and why.
    pub fn fail(&self, text: &str) {
        self.tell(CompanionState::Error, text);
    }

    fn tell(&self, state: CompanionState, text: &str) {
        println!("        {text}");
        if let Some(ov) = &self.overlay {
            ov.set_pill(state, text);
        }
    }

    pub fn apply(
        &mut self,
        action: Action,
        desktop: &dyn DesktopControl,
        dry_run: bool,
    ) -> Result<(), String> {
        // "Search for rain sounds" on YouTube searches YouTube.
        let action = match action {
            Action::Command(task) => {
                // Only the title of a browser names a site: "maps.rs" does not.
                let site = bluemoon_core::winlist::foreground()
                    .filter(|w| crate::executor::is_browser(&w.exe))
                    .and_then(|w| crate::stream::site_in_title(&w.title));
                Action::Command(crate::stream::in_context(&task, site))
            }
            other => other,
        };
        // The words after a breath go on only when nothing else happened.
        self.wrote = None;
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
                self.typed_in = front_window();
                send(&Command::Type { text })
            }
            Action::Bullet(item) => {
                // Shift+Enter, because a plain Enter sends a chat message.
                send(&press("shift+enter"))?;
                let text = format!("- {item} ");
                self.last_typed = text.chars().count();
                self.typed_in = front_window();
                send(&Command::Type { text })
            }
            Action::Press(chord) => {
                // "Scratch that" erases only the sentence just typed.
                self.last_typed = 0;
                send(&press(chord))
            }
            Action::Undo => {
                if self.last_typed > 0 && self.typed_in != front_window() {
                    self.last_typed = 0;
                    return Err("The window changed, so I erased nothing.".into());
                }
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
                if let Some(chords) = crate::edit::tabs(&task) {
                    // A browser needs time to close one tab before the next key.
                    return chords.iter().try_for_each(|c| {
                        send(&press(c))?;
                        std::thread::sleep(Duration::from_millis(120));
                        Ok(())
                    });
                }
                #[cfg(windows)]
                if let Some(result) = self.assist(&task, desktop) {
                    return result;
                }
                #[cfg(windows)]
                if let Some(result) = self.point(&task, desktop) {
                    return result;
                }
                if let Some(job) = crate::everyday::parse(&task) {
                    return self.everyday(job, desktop);
                }
                if let Some(local) = crate::local::parse(&task) {
                    if let Some(result) = self.local(local) {
                        return result;
                    }
                }
                if let Some(names) = open_many(&task) {
                    let lines: Vec<String> = names.iter().map(|n| format!("open {n:?}")).collect();
                    return do_lines(desktop, &lines);
                }
                // "go to the chat" or "open automations": when no app or window
                // has that name, try clicking a matching on-screen control before
                // falling back to the visual agent.
                #[cfg(windows)]
                {
                    let task_key = key(&task);
                    if let Some(place) = task_key
                        .strip_prefix("go to ")
                        .or_else(|| task_key.strip_prefix("open "))
                    {
                        let place = place.strip_prefix("the ").unwrap_or(place).to_string();
                        let (name, _) = crate::apps::want(&place);
                        let apps = crate::apps::installed();
                        // More words are a task. "House" must not press "Home".
                        if place.split_whitespace().count() <= 3
                            && (!place.contains(' ') || !crate::voice_ui::is_picture_word(&place))
                            && crate::edit::keys(&task).is_none()
                            && !crate::apps::is_known(name, apps)
                            && crate::apps::best(name, apps).is_none()
                            && bluemoon_core::winlist::find_window(name).is_none()
                            && crate::compose::parse(&task).is_none_or(|c| c.text.is_none())
                        {
                            let click = crate::voice_ui::UiCommand::Click {
                                target: place,
                                kind: crate::voice_ui::Kind::Single,
                            };
                            if let Ok(text) = self.ui.run(click, self.overlay.as_deref()) {
                                self.say(&text);
                                return Ok(());
                            }
                        }
                    }
                }
                if let Some(ask) = crate::compose::parse(&task) {
                    return self.compose(ask, false, desktop);
                }
                #[cfg(windows)]
                if let Some(command) = crate::voice_ui::parse(&task) {
                    let target = match &command {
                        crate::voice_ui::UiCommand::Point { target } => Some(target.clone()),
                        _ => None,
                    };
                    // A number belongs to the list on the screen. The agent counts
                    // its own way, so it never gets one.
                    let is_named_click = matches!(
                        &command,
                        crate::voice_ui::UiCommand::Click { target, .. }
                            if !crate::voice_ui::is_number(target)
                    );
                    let result = self.ui.run(command, self.overlay.as_deref());
                    // No control has that name: "the cheapest flight" is no name of a
                    // button, and a page can still load. The agent reads the window.
                    if is_named_click && matches!(&result, Err(e) if e.contains("do not see")) {
                        // A task that runs gets the words. A second agent never starts.
                        if desktop.steer(&task).is_ok() {
                            return Ok(());
                        }
                        return desktop.run_task(&task, None, None).map(|_| ());
                    }
                    // No control has that name, so a model looks at the screen.
                    if let (Err(_), Some(target)) = (&result, target) {
                        self.say(&format!("Looking for {target}"));
                        let task = format!(
                            "Move the mouse pointer to the centre of: {target}. Do not click."
                        );
                        return desktop.run_task(&task, None, None).map(|_| ());
                    }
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
            Action::Stop => {
                #[cfg(windows)]
                {
                    self.captions = None;
                }
                desktop.stop()
            }
            Action::Sleep | Action::Wake | Action::Control(_) | Action::Ignore => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_correction_is_not_added_to_typed_text() {
        for words in [
            "No, just hello.",
            "All right, and go to new conversation",
            "I said hello",
            "now summarize this page",
        ] {
            assert!(super::talks_back(words), "{words}");
        }
        for words in [
            "call the bank on Monday",
            "all the files are ready",
            "I will be late",
        ] {
            assert!(!super::talks_back(words), "{words}");
        }
    }

    use super::*;
    use crate::flow::{speech, PARTIAL_EVERY_S};

    #[test]
    fn a_stopped_step_ends_the_routine() {
        let desktop = crate::guard::FakeDesktop::new("stopped");
        let steps = ["tidy these messy things", "polish those rough drafts"]
            .map(|task| format!("Blue Moon, {task}"));
        let mut session = Session::new(Arc::default(), None);
        session.routine(&steps, &desktop, &|| false).unwrap();
        assert_eq!(desktop.asked.lock().len(), 1);
    }

    #[test]
    fn a_heard_stop_ends_the_routine_in_the_middle_of_a_step() {
        // The step runs for ever, as a long agent task does.
        let desktop = crate::guard::FakeDesktop::new("running");
        let steps = ["tidy these messy things", "polish those rough drafts"]
            .map(|task| format!("Blue Moon, {task}"));
        let mut session = Session::new(Arc::default(), None);
        let began = Instant::now();
        let is_stopped = || began.elapsed() > Duration::from_millis(300);
        session.routine(&steps, &desktop, &is_stopped).unwrap();
        assert!(began.elapsed() < Duration::from_secs(2));
        assert_eq!(desktop.asked.lock().len(), 1);
    }

    #[test]
    fn a_yes_from_before_the_offer_does_not_start_the_task() {
        let mut session = Session::new(Arc::default(), None);
        let early = Instant::now();
        session.offer_task("tidy the desk");
        assert_eq!(
            session.accepted_task("yes", early - Duration::from_millis(1)),
            None
        );
        session.offer_task("tidy the desk");
        let task = session.accepted_task("yes", Instant::now());
        assert_eq!(task.as_deref(), Some("tidy the desk"));
    }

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

    /// One long task for the screen agent in the window in front. Set
    /// `BLUEMOON_WINDOW` and `BLUEMOON_TASK`. It prints the time and the title.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn agent_live() {
        let window = std::env::var("BLUEMOON_WINDOW").unwrap();
        let task = std::env::var("BLUEMOON_TASK").unwrap();
        let mut cfg = BlueMoonConfig::load().0;
        if let Ok(model) = std::env::var("BLUEMOON_PLANNER") {
            // One model alone, so its own result is measured.
            cfg.model.planner = model;
            cfg.model.fallback_models.clear();
        }
        let desktop = crate::desktop::LocalDesktop::new(cfg);
        desktop.set_mode("drive").unwrap();
        for _ in 0..20 {
            bring_to_front(&window);
            std::thread::sleep(Duration::from_millis(200));
            if in_front(&window) {
                break;
            }
        }
        let front = bluemoon_core::winlist::foreground().map(|w| w.title);
        assert!(in_front(&window), "{window} is not in front, but {front:?}");
        let began = Instant::now();
        let id = desktop.run_task(&task, None, None).unwrap();
        while began.elapsed() < Duration::from_secs(60)
            && desktop.task_status(id).unwrap().status == "running"
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        let took = began.elapsed().as_secs_f64();
        let end = desktop.task_status(id).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        let title = bluemoon_core::winlist::foreground().map(|w| w.title);
        println!(
            "RESULT {took:.1} s {} [{}] title {title:?}",
            end.status, end.summary
        );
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
