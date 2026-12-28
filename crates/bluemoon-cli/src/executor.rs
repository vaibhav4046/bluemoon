//! The executor: one command line in, one real-world effect out.
//!
//! It is the only place that touches the input backend or the UIA engine, and
//! it is deliberately dumb about policy: the brain has already put the line
//! through the safety gate by the time it gets here. What the executor adds
//! is *mode discipline* - dry-run never injects, guide never acts, background
//! prefers UIA, drive uses SendInput - and honest outcomes.

use bluemoon_core::dsl::Command;
use bluemoon_core::types::{MouseButton, Rect};
use bluemoon_core::Mode;
use bluemoon_input::plan::{Held, InputOp};
use bluemoon_uia::tree::{snap_to_element, UiaAction, UiaElement};
use serde::Serialize;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Sliding 1-second action rate limiter to stop runaway bursts in Drive/Background.
pub struct ActionRateLimiter {
    limit_per_sec: u32,
    timestamps: VecDeque<Instant>,
}

impl ActionRateLimiter {
    pub fn new(limit_per_sec: u32) -> Self {
        Self {
            limit_per_sec: limit_per_sec.max(1),
            timestamps: VecDeque::new(),
        }
    }

    pub fn set_limit(&mut self, limit_per_sec: u32) {
        self.limit_per_sec = limit_per_sec.max(1);
    }

    /// Record an action attempt if within the 1-second budget.
    pub fn allow(&mut self, now: Instant) -> bool {
        let window = Duration::from_secs(1);
        while let Some(&front) = self.timestamps.front() {
            if now.duration_since(front) >= window {
                self.timestamps.pop_front();
            } else {
                break;
            }
        }
        if self.timestamps.len() as u32 >= self.limit_per_sec {
            return false;
        }
        self.timestamps.push_back(now);
        true
    }
}

/// The result of one command.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ExecOutcome {
    /// It really happened.
    Ran { detail: String },
    /// Dry-run: this is what would have happened.
    Planned { ops: Vec<String> },
    /// The mode does not allow it.
    Refused { reason: String },
    /// It failed (app changed, no element, SendInput failed).
    Failed { reason: String },
}

impl ExecOutcome {
    pub fn ok(&self) -> bool {
        matches!(self, ExecOutcome::Ran { .. } | ExecOutcome::Planned { .. })
    }

    pub fn summary(&self) -> String {
        match self {
            ExecOutcome::Ran { detail } => format!("ok: {detail}"),
            ExecOutcome::Planned { ops } => format!("dry-run: {}", ops.join("; ")),
            ExecOutcome::Refused { reason } => format!("refused: {reason}"),
            ExecOutcome::Failed { reason } => format!("error: {reason}"),
        }
    }
}

/// Everything the executor may use to act.
pub struct Executor {
    pub mode: Mode,
    /// Top-level window the session is bound to (UIA + background).
    pub hwnd: Option<isize>,
    /// The element table of the last frame, for `#N` and snapping.
    pub elements: Vec<UiaElement>,
    /// The caller waits for the page itself, so `open` returns at once.
    pub is_watched: bool,
    #[cfg(windows)]
    pub backend: Option<bluemoon_input::backend::DriveBackend>,
    #[cfg(windows)]
    pub uia: Option<bluemoon_uia::engine::UiaEngine>,
    rate_limiter: ActionRateLimiter,
}

impl Executor {
    pub fn new(mode: Mode) -> Self {
        let default_cap = if mode == Mode::Background { 10 } else { 5 };
        Self {
            mode,
            hwnd: None,
            elements: Vec::new(),
            is_watched: false,
            #[cfg(windows)]
            backend: if mode == Mode::Drive {
                Some(bluemoon_input::backend::DriveBackend::new(
                    Default::default(),
                ))
            } else {
                None
            },
            #[cfg(windows)]
            uia: None,
            rate_limiter: ActionRateLimiter::new(default_cap),
        }
    }

    /// Configure the per-second cap for Drive/Background actions.
    pub fn with_max_actions_per_second(mut self, max_per_sec: u32) -> Self {
        if max_per_sec > 0 {
            self.rate_limiter.set_limit(max_per_sec);
        }
        self
    }

    /// Change the mode. Drive mode needs the input backend.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        #[cfg(windows)]
        if mode == Mode::Drive && self.backend.is_none() {
            self.backend = Some(bluemoon_input::backend::DriveBackend::new(
                Default::default(),
            ));
        }
    }

    /// Start the UIA engine if the platform allows it.
    /// Background mode acts through UI Automation.
    pub fn add_uia(&mut self) {
        #[cfg(windows)]
        if self.uia.is_none() {
            self.uia = bluemoon_uia::engine::UiaEngine::spawn().ok();
        }
    }

    pub fn with_uia(mut self) -> Self {
        #[cfg(windows)]
        {
            if let Ok(engine) = bluemoon_uia::engine::UiaEngine::spawn() {
                self.uia = Some(engine);
            }
        }
        self
    }

    /// Look up `#N` in the current table.
    fn element(&self, n: u32) -> Option<&UiaElement> {
        self.elements.iter().find(|e| e.id == n)
    }

    /// Execute (or simulate) one command.
    pub fn execute(&mut self, cmd: &Command) -> ExecOutcome {
        match self.mode {
            Mode::DryRun => self.plan_only(cmd),
            Mode::Guide => self.guide(cmd),
            Mode::Background => {
                if self.over_limit(cmd) {
                    return ExecOutcome::Refused {
                        reason: "Action rate limit reached. Wait one second.".into(),
                    };
                }
                self.background(cmd)
            }
            Mode::Drive => {
                if self.over_limit(cmd) {
                    return ExecOutcome::Refused {
                        reason: "Action rate limit reached. Wait one second.".into(),
                    };
                }
                self.drive(cmd)
            }
        }
    }

    /// A release is never limited, or a key stays down on the PC.
    fn over_limit(&mut self, cmd: &Command) -> bool {
        !matches!(cmd, Command::Release { .. } | Command::ReleaseMouse)
            && !self.rate_limiter.allow(Instant::now())
    }

    /// Dry-run: show the exact input ops, inject nothing.
    fn plan_only(&mut self, cmd: &Command) -> ExecOutcome {
        if let Command::Window { action, app } = cmd {
            let who = if app.is_empty() {
                "the foreground window".to_string()
            } else {
                format!("{app:?}")
            };
            return ExecOutcome::Planned {
                ops: vec![format!("window {action} {who}")],
            };
        }
        match plan_ops(cmd) {
            Ok(ops) => ExecOutcome::Planned {
                ops: ops.iter().map(describe_op).collect(),
            },
            Err(_) => ExecOutcome::Planned {
                ops: vec![format!("{cmd:?}")],
            },
        }
    }

    /// Guide: only showing commands run; anything that acts is refused.
    fn guide(&mut self, cmd: &Command) -> ExecOutcome {
        match cmd {
            Command::Point { .. }
            | Command::Circle { .. }
            | Command::Arrow { .. }
            | Command::Highlight { .. }
            | Command::Clear => ExecOutcome::Planned {
                ops: vec![format!("overlay: {cmd:?}")],
            },
            other => ExecOutcome::Refused {
                reason: format!("guide mode never acts ({})", kind_name(other)),
            },
        }
    }

    /// Background: UI Automation first, pointer untouched.
    #[cfg(windows)]
    fn background(&mut self, cmd: &Command) -> ExecOutcome {
        let Some(hwnd) = self.hwnd else {
            return ExecOutcome::Refused {
                reason: "no target window for background mode".into(),
            };
        };
        // Mode refusals first: they never depend on COM being available.
        match cmd {
            Command::Press { keys } => {
                return ExecOutcome::Refused {
                    reason: format!(
                        "shortcut {} needs drive mode (background mode never sends global keys)",
                        keys.join("+")
                    ),
                };
            }
            Command::Type { .. } => {
                return ExecOutcome::Refused {
                    reason: "typing needs a focused element: use type #N \"text\"".into(),
                };
            }
            Command::Wait { ms } => {
                std::thread::sleep(std::time::Duration::from_millis((*ms).min(10_000)));
                return ExecOutcome::Ran {
                    detail: format!("waited {ms} ms"),
                };
            }
            Command::Open { target } => return open_target(target, self.is_watched),
            Command::Point { .. }
            | Command::Circle { .. }
            | Command::Arrow { .. }
            | Command::Highlight { .. }
            | Command::Clear => {
                return ExecOutcome::Ran {
                    detail: format!("overlay: {cmd:?}"),
                };
            }
            Command::Window { .. } => {
                return ExecOutcome::Refused {
                    reason: "window commands change the desktop; use drive mode".into(),
                };
            }
            _ => {}
        }
        let Some(uia) = &self.uia else {
            return ExecOutcome::Refused {
                reason: "UI Automation unavailable".into(),
            };
        };
        match cmd {
            Command::PressElement { element } => {
                self.act_element(uia, hwnd, *element, UiaAction::Press, None)
            }
            Command::TypeInto { element, text } => {
                self.act_element(uia, hwnd, *element, UiaAction::SetValue, Some(text))
            }
            Command::Focus { element } => {
                self.act_element(uia, hwnd, *element, UiaAction::Focus, None)
            }
            Command::Click { x, y, .. } => {
                match snap_to_element(bluemoon_core::types::Point::new(*x, *y), &self.elements, 24.0) {
                    Some(el) => {
                        let n = el.id;
                        self.act_element(uia, hwnd, n, UiaAction::Press, None)
                    }
                    None => ExecOutcome::Refused {
                        reason: "no accessibility element at that point; background mode never moves the pointer".into(),
                    },
                }
            }
            other => ExecOutcome::Refused {
                reason: format!("{} is not available in background mode", kind_name(other)),
            },
        }
    }

    #[cfg(not(windows))]
    fn background(&mut self, _cmd: &Command) -> ExecOutcome {
        ExecOutcome::Refused {
            reason: "background mode is Windows-only".into(),
        }
    }

    #[cfg(windows)]
    fn act_element(
        &self,
        uia: &bluemoon_uia::engine::UiaEngine,
        hwnd: isize,
        n: u32,
        action: UiaAction,
        value: Option<&str>,
    ) -> ExecOutcome {
        let Some(el) = self.element(n) else {
            return ExecOutcome::Failed {
                reason: format!("element #{n} is not in this frame's table"),
            };
        };
        if el.is_password {
            return ExecOutcome::Refused {
                reason: "password fields are never acted on by element".into(),
            };
        }
        match uia.act(hwnd, el, action, value) {
            Ok(()) => ExecOutcome::Ran {
                detail: format!("#{n} {action:?}"),
            },
            Err(e) => ExecOutcome::Failed {
                reason: e.to_string(),
            },
        }
    }

    /// Drive: real input through SendInput, with holds tracked.
    #[cfg(windows)]
    fn drive(&mut self, cmd: &Command) -> ExecOutcome {
        match cmd {
            // Element commands act on the element: click its centre, then do
            // the rest (typing) as an ordinary command.
            Command::PressElement { element } | Command::Focus { element } => {
                self.drive_click_element(*element)
            }
            Command::TypeInto { element, text } => match self.drive_click_element(*element) {
                ExecOutcome::Ran { .. } => self.drive_ops(&Command::Type { text: text.clone() }),
                other => other,
            },
            Command::Open { target } => open_target(target, self.is_watched),
            Command::Window { action, app } => window_action(action, app),
            Command::Point { .. }
            | Command::Circle { .. }
            | Command::Arrow { .. }
            | Command::Highlight { .. }
            | Command::Clear => ExecOutcome::Ran {
                detail: format!("overlay: {cmd:?}"),
            },
            other => self.drive_ops(other),
        }
    }

    #[cfg(windows)]
    fn drive_click_element(&mut self, n: u32) -> ExecOutcome {
        match self.element(n) {
            Some(el) => {
                let c = el.rect.center();
                self.drive_ops(&Command::Click {
                    x: c.x,
                    y: c.y,
                    button: "left".into(),
                    count: 1,
                })
            }
            None => ExecOutcome::Failed {
                reason: format!("element #{n} is not in this frame's table"),
            },
        }
    }

    #[cfg(windows)]
    fn drive_ops(&mut self, cmd: &Command) -> ExecOutcome {
        let Some(backend) = &self.backend else {
            return ExecOutcome::Failed {
                reason: "input backend unavailable".into(),
            };
        };
        match backend.plan_command(cmd) {
            Ok(ops) => match backend.execute(&ops) {
                Ok(()) => ExecOutcome::Ran {
                    detail: format!("{} ops for {cmd:?}", ops.len()),
                },
                Err(e) => {
                    // Never leave a key or button held after a failure.
                    let _ = backend.release_all();
                    ExecOutcome::Failed { reason: e }
                }
            },
            Err(e) => ExecOutcome::Failed {
                reason: e.to_string(),
            },
        }
    }

    #[cfg(not(windows))]
    fn drive(&mut self, _cmd: &Command) -> ExecOutcome {
        ExecOutcome::Refused {
            reason: "drive mode is Windows-only".into(),
        }
    }
}

/// Plan ops for a command in isolation (dry-run display).
pub fn plan_ops(cmd: &Command) -> Result<Vec<InputOp>, bluemoon_input::plan::PlanError> {
    let mut held = Held::new();
    let mut pointer = None;
    bluemoon_input::plan::plan(cmd, &mut held, &mut pointer)
}

fn describe_op(op: &InputOp) -> String {
    match op {
        InputOp::Move { x, y } => format!("mouse_move {x:.0} {y:.0}"),
        InputOp::MouseDown { button } => format!("mouse_down {}", button.as_str()),
        InputOp::MouseUp { button } => format!("mouse_up {}", button.as_str()),
        InputOp::Wheel { dx, dy } => format!("wheel {dx} {dy}"),
        InputOp::KeyDown { key } => format!("key_down {key}"),
        InputOp::KeyUp { key } => format!("key_up {key}"),
        // Never print what the user types - only how much.
        InputOp::Unicode(ch) => format!("unicode U+{:04X}", *ch as u32),
        InputOp::Sleep { ms } => format!("sleep {ms}"),
    }
}

fn kind_name(cmd: &Command) -> &'static str {
    match cmd {
        Command::Move { .. } => "move",
        Command::Click { .. } => "click",
        Command::Double { .. } => "double",
        Command::Drag { .. } => "drag",
        Command::Scroll { .. } => "scroll",
        Command::HoldMouse { .. } => "hold mouse",
        Command::ReleaseMouse => "release mouse",
        Command::Type { .. } => "type",
        Command::Press { .. } => "press",
        Command::Hold { .. } => "hold",
        Command::Release { .. } => "release",
        Command::Wait { .. } => "wait",
        Command::Inspect { .. } => "inspect",
        Command::Say { .. } => "say",
        Command::Done { .. } => "done",
        Command::TaskAdd { .. } => "task add",
        Command::TaskActivate { .. } => "task activate",
        Command::TaskDone { .. } => "task done",
        Command::Note { .. } => "note",
        Command::Timer { .. } => "timer",
        Command::ClipboardCopy { .. } => "clipboard copy",
        Command::ClipboardPaste => "clipboard paste",
        Command::ClipboardRead => "clipboard read",
        Command::Search { .. } => "search",
        Command::Record { .. } => "record",
        Command::PressElement { .. } => "press element",
        Command::TypeInto { .. } => "type into element",
        Command::Focus { .. } => "focus",
        Command::Open { .. } => "open",
        Command::Window { .. } => "window",
        Command::Point { .. } => "point",
        Command::Circle { .. } => "circle",
        Command::Arrow { .. } => "arrow",
        Command::Highlight { .. } => "highlight",
        Command::Clear => "clear",
    }
}

/// Normalize spoken friendly app, site, domain, and folder names to Windows launch targets.
pub fn resolve_open_target(target: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let trimmed = target.trim();
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "browser" | "web browser" | "internet" | "google" => {
            Cow::Borrowed("https://www.google.com")
        }
        "youtube" => Cow::Borrowed("https://www.youtube.com"),
        "instagram" | "insta" => Cow::Borrowed("https://www.instagram.com"),
        "whatsapp" => Cow::Borrowed("https://web.whatsapp.com"),
        "twitter" | "x" => Cow::Borrowed("https://x.com"),
        "linkedin" => Cow::Borrowed("https://www.linkedin.com"),
        "reddit" => Cow::Borrowed("https://www.reddit.com"),
        "spotify" => Cow::Borrowed("https://open.spotify.com"),
        "netflix" => Cow::Borrowed("https://www.netflix.com"),
        "wikipedia" => Cow::Borrowed("https://en.wikipedia.org"),
        "amazon" => Cow::Borrowed("https://www.amazon.com"),
        "stack overflow" | "stackoverflow" => Cow::Borrowed("https://stackoverflow.com"),
        "twitch" => Cow::Borrowed("https://www.twitch.tv"),
        "kick" => Cow::Borrowed("https://kick.com"),
        "discord" => Cow::Borrowed("https://discord.com/app"),
        "notion" => Cow::Borrowed("https://www.notion.so"),
        "canva" => Cow::Borrowed("https://www.canva.com"),
        "claude" => Cow::Borrowed("https://claude.ai"),
        "gmail" | "email" | "mail" => Cow::Borrowed("https://mail.google.com"),
        "sheets" | "google sheets" => Cow::Borrowed("https://sheets.new"),
        "docs" | "google docs" => Cow::Borrowed("https://docs.new"),
        "slides" | "google slides" => Cow::Borrowed("https://slides.new"),
        "calendar" | "google calendar" => Cow::Borrowed("https://calendar.google.com"),
        "github" => Cow::Borrowed("https://github.com"),
        "chatgpt" => Cow::Borrowed("https://chatgpt.com"),
        "gemini" => Cow::Borrowed("https://gemini.google.com"),
        "frame.io" | "frameio" => Cow::Borrowed("https://app.frame.io"),
        "figma" => Cow::Borrowed("https://www.figma.com"),
        "maps" | "google maps" => Cow::Borrowed("https://maps.google.com"),
        "drive" | "google drive" => Cow::Borrowed("https://drive.google.com"),
        "downloads" => user_folder("Downloads")
            .map(Cow::Owned)
            .unwrap_or(Cow::Borrowed("explorer")),
        "desktop" => user_folder("Desktop")
            .map(Cow::Owned)
            .unwrap_or(Cow::Borrowed("explorer")),
        "documents" => user_folder("Documents")
            .map(Cow::Owned)
            .unwrap_or(Cow::Borrowed("explorer")),
        "notes" | "notepad" => Cow::Borrowed("notepad"),
        "calculator" | "calc" => Cow::Borrowed("calc"),
        "files" | "file explorer" | "explorer" => Cow::Borrowed("explorer"),
        "settings" => Cow::Borrowed("ms-settings:"),
        "terminal" | "wt" => Cow::Borrowed("wt"),
        "powershell" => Cow::Borrowed("powershell"),
        "task manager" | "taskmgr" => Cow::Borrowed("taskmgr"),
        "vs code" | "vscode" | "visual studio code" | "code" => Cow::Borrowed("code"),
        "word" => Cow::Borrowed("winword"),
        "excel" => Cow::Borrowed("excel"),
        "powerpoint" => Cow::Borrowed("powerpnt"),
        "outlook" => Cow::Borrowed("outlook"),
        "edge" | "microsoft edge" => Cow::Borrowed("msedge"),
        "chrome" | "google chrome" => Cow::Borrowed("chrome"),
        "paint" => Cow::Borrowed("mspaint"),
        "snipping tool" => Cow::Borrowed("ms-screenclip:"),
        "clock" => Cow::Borrowed("ms-clock:"),
        _ => {
            if lower.starts_with("http://")
                || lower.starts_with("https://")
                || lower.starts_with("mailto:")
            {
                Cow::Borrowed(trimmed)
            } else if looks_like_domain(trimmed) {
                Cow::Owned(format!("https://{trimmed}"))
            } else {
                Cow::Borrowed(trimmed)
            }
        }
    }
}

fn user_folder(sub: &str) -> Option<String> {
    std::env::var("USERPROFILE").ok().map(|home| {
        std::path::PathBuf::from(home)
            .join(sub)
            .to_string_lossy()
            .into_owned()
    })
}

fn looks_like_domain(s: &str) -> bool {
    if s.is_empty() || s.contains(char::is_whitespace) || s.contains('\\') || s.starts_with('.') {
        return false;
    }
    let host = s.split('/').next().unwrap_or(s);
    let Some((_, tld)) = host.rsplit_once('.') else {
        return false;
    };
    if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let ext = tld.to_ascii_lowercase();
    !matches!(
        ext.as_str(),
        "exe"
            | "lnk"
            | "bat"
            | "cmd"
            | "ps"
            | "msi"
            | "txt"
            | "md"
            | "pdf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "png"
            | "jpg"
            | "jpeg"
            | "zip"
    )
}

/// Act on a top-level window: switch to it, arrange it, or ask it to close.
#[cfg(windows)]
fn window_action(action: &str, app: &str) -> ExecOutcome {
    if action == "corners" {
        return match bluemoon_core::winlist::arrange_corners() {
            Ok(count) => ExecOutcome::Ran {
                detail: format!("window corners: {count} windows"),
            },
            Err(reason) => ExecOutcome::Failed { reason },
        };
    }
    // "Minimize the tab" names no window: the person means the one in front.
    // To minimize loses nothing, so a near guess is safe.
    let found = bluemoon_core::winlist::find_window(app).or_else(|| {
        (action == "minimize")
            .then(|| bluemoon_core::winlist::find_window(""))
            .flatten()
    });
    let Some(w) = found else {
        return ExecOutcome::Failed {
            reason: if app.is_empty() {
                "there is no foreground window".to_string()
            } else {
                format!("no window matching {app:?}")
            },
        };
    };
    let result = match action {
        "switch" => bluemoon_core::winlist::activate(w.hwnd),
        "close" => bluemoon_core::winlist::close_window(w.hwnd),
        other => bluemoon_core::winlist::arrange(w.hwnd, other),
    };
    match result {
        Ok(()) => ExecOutcome::Ran {
            detail: format!("window {action} {} ({})", w.exe, w.title),
        },
        Err(e) => ExecOutcome::Failed { reason: e },
    }
}

/// Start one target through the Windows shell. No command line is made, so no
/// character in the name has a special meaning, and Windows shows no error window.
#[cfg(windows)]
fn shell_open(target: &str) -> Result<(), String> {
    shell_open_with(target, None)
}

/// Open a folder or a file of this PC with the program that Windows has for it.
pub(crate) fn show(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        shell_open(path).map_err(|e| format!("Windows cannot open it: {e}"))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("this works only on Windows".into())
    }
}

/// The browser in front, so a site opens where the user is, and not in the
/// standard browser.
#[cfg(windows)]
fn browser_in_front() -> Option<String> {
    let front = bluemoon_core::winlist::foreground()?;
    is_browser(&front.exe)
        .then(|| bluemoon_core::winlist::exe_path(front.pid))
        .flatten()
}

/// Only a plain web address goes to the browser as an argument. A space or a
/// tab would add a switch of its own to the command line.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_plain_address(launch: &str) -> bool {
    launch.starts_with("https://")
        && !launch.contains(|c: char| c == '"' || c.is_whitespace() || c.is_control())
}

/// True for the program of a web browser.
pub fn is_browser(exe: &str) -> bool {
    const BROWSERS: &[&str] = &[
        "chrome.exe",
        "msedge.exe",
        "firefox.exe",
        "brave.exe",
        "opera.exe",
        "vivaldi.exe",
        "comet.exe",
        "arc.exe",
        "chromium.exe",
    ];
    BROWSERS.contains(&exe)
}

#[cfg(windows)]
fn shell_open_with(target: &str, argument: Option<&str>) -> Result<(), String> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let argument: Option<Vec<u16>> =
        argument.map(|a| a.encode_utf16().chain(std::iter::once(0)).collect());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: argument
            .as_ref()
            .map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the struct is complete, and `file` and `argument` live until the call returns.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| e.to_string())
}

/// Open an app, URL, or folder by name through the shell without console flash,
/// waiting briefly for the launched window to take focus so immediate `type` works.
fn open_target(target: &str, is_watched: bool) -> ExecOutcome {
    let (target, want) = crate::apps::want(target);
    let resolved = resolve_open_target(target);
    #[cfg(windows)]
    {
        // The installed application comes before a website with the same name.
        let installed = (want != crate::apps::Want::Website)
            .then(|| crate::apps::exact(target, crate::apps::installed()))
            .flatten();
        let plain_name =
            resolved.as_ref() == target.trim() && !target.contains([':', '\\', '/', '.']);
        let app = plain_name
            .then(|| crate::apps::best(target, crate::apps::installed()))
            .flatten();
        let app = installed
            .or(app)
            // The safety gate saw the spoken name. A similar name must not turn
            // into a command shell after that.
            .filter(|a| {
                use bluemoon_safety::rules::names_a_shell;
                !names_a_shell(&a.name) || names_a_shell(target)
            });
        let launch = app.map_or_else(
            || resolved.to_string(),
            |a| format!("shell:AppsFolder\\{}", a.id),
        );
        let front = || bluemoon_core::winlist::foreground().map(|w| (w.hwnd, w.title));
        let before = front();
        let browser = is_plain_address(&launch).then(browser_in_front).flatten();
        let started = match &browser {
            Some(browser) => {
                // A browser that runs with its own profile folder gets the address
                // there only when the same arguments come with it.
                let argument = match std::env::var("BLUEMOON_BROWSER_ARGS") {
                    Ok(extra) if !extra.trim().is_empty() => format!("{extra} {launch}"),
                    _ => launch.clone(),
                };
                shell_open_with(browser, Some(&argument))
            }
            None => shell_open(&launch),
        };
        match started {
            Ok(_) => {
                // Wait up to 1.2 s for the new window or page: the next step can
                // be a key, and it must not go to the old page.
                let in_browser = browser.is_some();
                let wait = if in_browser && is_watched { 150 } else { 1200 };
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait);
                while std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    if has_opened(before.as_ref(), front().as_ref(), in_browser) {
                        std::thread::sleep(std::time::Duration::from_millis(40));
                        break;
                    }
                }
                // Windows can keep a new window behind the one in use.
                if front().map(|w| w.0) == before.map(|w| w.0) {
                    if let Some(w) = bluemoon_core::winlist::find_window(target.trim()) {
                        let _ = bluemoon_core::winlist::activate(w.hwnd);
                    }
                }
                ExecOutcome::Ran {
                    detail: format!("opened {:?}", resolved.as_ref()),
                }
            }
            Err(_) => ExecOutcome::Failed {
                reason: format!("no application named {:?}", target.trim()),
            },
        }
    }
    #[cfg(not(windows))]
    {
        let _ = want;
        ExecOutcome::Refused {
            reason: format!("open is Windows-only here ({:?})", resolved.as_ref()),
        }
    }
}

/// The window in front: its handle and its title.
type Front = (isize, String);

/// True when the window in front shows what was opened. An address for the
/// browser in front opens in the same window, so only its title tells it.
fn has_opened(before: Option<&Front>, now: Option<&Front>, in_browser: bool) -> bool {
    use crate::hands::{is_blank_page, is_loading};
    let Some((hwnd, title)) = now else {
        return false;
    };
    before.is_none_or(|(old, old_title)| {
        old != hwnd
            || in_browser
                && old_title != title
                && !title.starts_with("Untitled")
                && !is_blank_page(title)
                && !is_loading(title)
    })
}

/// Convenience for tests and benches: an executor bound to a fake element table.
pub fn fake_executor(mode: Mode, elements: Vec<UiaElement>) -> Executor {
    let mut ex = Executor::new(mode);
    ex.elements = elements;
    ex
}

/// Rect helper for tests.
pub fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

/// Button helper for tests.
pub fn button(s: &str) -> MouseButton {
    s.parse().unwrap_or(MouseButton::Left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_in_the_same_window_is_open_when_its_title_is_there() {
        let front = |hwnd: isize, title: &str| (hwnd, title.to_string());
        let before = front(1, "News - Google Chrome");
        let opened = |title: &str| has_opened(Some(&before), Some(&front(1, title)), true);
        assert!(opened("Moon - Wikipedia - Google Chrome"));
        for not_yet in [
            "News - Google Chrome",
            "New Tab - Google Chrome",
            "Untitled - Google Chrome",
            "en.wikipedia.org/wiki/Moon - Google Chrome",
        ] {
            assert!(!opened(not_yet), "{not_yet}");
        }
        // Another program shows a new window. A new title says nothing there.
        assert!(has_opened(Some(&before), Some(&front(2, "Notepad")), false));
        assert!(!has_opened(Some(&before), Some(&front(1, "Mail")), false));
        assert!(!has_opened(Some(&before), None, true));
    }

    #[test]
    fn rate_limiter_caps_bursts_and_recovers_after_one_second() {
        let mut lim = ActionRateLimiter::new(2);
        let t0 = Instant::now();
        assert!(lim.allow(t0));
        assert!(lim.allow(t0 + Duration::from_millis(100)));
        assert!(!lim.allow(t0 + Duration::from_millis(200)));
        assert!(lim.allow(t0 + Duration::from_millis(1050)));
    }

    #[test]
    fn a_release_passes_a_full_rate_limit() {
        let mut ex = Executor::new(Mode::Background);
        ex.rate_limiter = ActionRateLimiter::new(1);
        assert!(!ex.over_limit(&Command::Clear));
        assert!(ex.over_limit(&Command::Clear));
        assert!(!ex.over_limit(&Command::ReleaseMouse));
    }

    #[cfg(windows)]
    #[test]
    fn a_change_to_drive_mode_brings_the_input_backend() {
        let mut ex = Executor::new(Mode::Background);
        assert!(ex.backend.is_none());
        ex.set_mode(Mode::Drive);
        assert!(ex.backend.is_some());
    }

    fn element(id: u32, rect: Rect) -> UiaElement {
        UiaElement {
            id,
            role: "Button".into(),
            name: format!("Button {id}"),
            automation_id: String::new(),
            value: None,
            rect,
            enabled: true,
            is_password: false,
            patterns: vec!["invoke".into()],
            runtime_id: vec![id as i32],
            dialog: None,
            ancestor: None,
        }
    }

    #[test]
    fn dry_run_plans_and_never_injects() {
        let mut ex = fake_executor(Mode::DryRun, vec![]);
        let out = ex.execute(&Command::Click {
            x: 10.0,
            y: 20.0,
            button: "left".into(),
            count: 1,
        });
        match out {
            ExecOutcome::Planned { ops } => {
                assert!(ops.iter().any(|o| o.contains("mouse_move 10 20")));
                assert!(ops.iter().any(|o| o.contains("mouse_down left")));
            }
            other => panic!("expected Planned, got {other:?}"),
        }
    }

    #[test]
    fn dry_run_never_prints_typed_text() {
        let mut ex = fake_executor(Mode::DryRun, vec![]);
        let out = ex.execute(&Command::Type {
            text: "secret words".into(),
        });
        if let ExecOutcome::Planned { ops } = out {
            let joined = ops.join(" ");
            assert!(!joined.contains("secret"));
            assert!(joined.contains("unicode"));
        } else {
            panic!("expected Planned");
        }
    }

    #[test]
    fn guide_refuses_acting_commands() {
        let mut ex = fake_executor(Mode::Guide, vec![]);
        assert!(matches!(
            ex.execute(&Command::Click {
                x: 1.0,
                y: 2.0,
                button: "left".into(),
                count: 1
            }),
            ExecOutcome::Refused { .. }
        ));
        assert!(ex
            .execute(&Command::Circle {
                x: 1.0,
                y: 2.0,
                r: 30.0
            })
            .ok());
    }

    #[cfg(windows)]
    #[test]
    fn background_refuses_global_shortcuts() {
        let mut ex = fake_executor(Mode::Background, vec![element(1, rect(10, 10, 100, 30))]);
        ex.hwnd = Some(0);
        ex.uia = None; // the refusal never needs COM
        match ex.execute(&Command::Press {
            keys: vec!["ctrl".into(), "s".into()],
        }) {
            ExecOutcome::Refused { reason } => assert!(reason.contains("drive mode")),
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn background_click_without_element_is_refused() {
        let mut ex = fake_executor(Mode::Background, vec![]);
        ex.hwnd = Some(0);
        ex.uia = bluemoon_uia::engine::UiaEngine::spawn().ok();
        match ex.execute(&Command::Click {
            x: 5000.0,
            y: 5000.0,
            button: "left".into(),
            count: 1,
        }) {
            ExecOutcome::Refused { reason } => assert!(
                reason.contains("never moves the pointer")
                    || reason.contains("UI Automation unavailable"),
                "unexpected reason: {reason}"
            ),
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[test]
    fn window_commands_plan_in_dry_run_and_never_act() {
        for (action, app) in [("left", "notepad"), ("switch", ""), ("close", "notepad")] {
            let mut ex = fake_executor(Mode::DryRun, vec![]);
            let out = ex.execute(&Command::Window {
                action: action.into(),
                app: app.into(),
            });
            match out {
                ExecOutcome::Planned { ops } => {
                    let joined = ops.join(" ");
                    assert!(joined.contains(&format!("window {action}")), "{joined}");
                }
                other => panic!("expected Planned, got {other:?}"),
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn background_refuses_window_commands() {
        let mut ex = fake_executor(Mode::Background, vec![]);
        ex.hwnd = Some(0);
        ex.uia = None;
        match ex.execute(&Command::Window {
            action: "switch".into(),
            app: "notepad".into(),
        }) {
            ExecOutcome::Refused { reason } => assert!(reason.contains("drive mode")),
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn drive_window_on_unknown_app_fails_without_acting() {
        let mut ex = Executor::new(Mode::Drive);
        let out = ex.execute(&Command::Window {
            action: "left".into(),
            app: "bluemoon-no-such-app-xyz".into(),
        });
        match out {
            ExecOutcome::Failed { reason } => assert!(reason.contains("no window matching")),
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn fake_executor_is_bindable() {
        let ex = fake_executor(Mode::DryRun, vec![element(1, rect(0, 0, 10, 10))]);
        assert_eq!(ex.elements.len(), 1);
        assert_eq!(button("right"), MouseButton::Right);
    }

    #[test]
    fn resolves_friendly_open_aliases() {
        assert_eq!(
            resolve_open_target("browser").as_ref(),
            "https://www.google.com"
        );
        assert_eq!(
            resolve_open_target("google").as_ref(),
            "https://www.google.com"
        );
        assert_eq!(
            resolve_open_target("Web Browser").as_ref(),
            "https://www.google.com"
        );
        assert_eq!(
            resolve_open_target("youtube").as_ref(),
            "https://www.youtube.com"
        );
        assert_eq!(resolve_open_target("sheets").as_ref(), "https://sheets.new");
        assert_eq!(
            resolve_open_target("example.com").as_ref(),
            "https://example.com"
        );
        assert_eq!(
            resolve_open_target("mailto:test@example.com").as_ref(),
            "mailto:test@example.com"
        );
        assert_eq!(resolve_open_target("notes").as_ref(), "notepad");
        assert_eq!(resolve_open_target("calculator").as_ref(), "calc");
        assert_eq!(resolve_open_target("settings").as_ref(), "ms-settings:");
        assert_eq!(resolve_open_target("custom.exe").as_ref(), "custom.exe");
    }
}

#[cfg(test)]
mod address_tests {
    use super::is_plain_address;

    #[test]
    fn a_switch_cannot_ride_on_an_address() {
        assert!(is_plain_address("https://example.com/a?b=c"));
        for bad in [
            "https://example.com/\t--new-window",
            "https://example.com/ --x",
            "https://example.com/\n--x",
            "https://example.com/\"--x",
            "file:///c:/x",
        ] {
            assert!(!is_plain_address(bad), "{bad:?}");
        }
    }
}
