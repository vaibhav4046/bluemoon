//! The two windows of the overlay, painted with Direct2D on one thread.
//!
//! - The ink window covers all monitors: drawings, the flying moon and
//!   captions. Black is transparent (a color key).
//! - The island window is only as large as the island, with real
//!   transparency (`island_window.rs`), so its edges are smooth at any scale.
//! - Neither takes the mouse or the keyboard. The island has no button: the
//!   person stops and answers by voice, and Esc two times stays as the safety.
//! - `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`: Blue Moon's own
//!   drawings can never appear in its own screenshots (no feedback loop).
//! - A timer runs only while something moves (idle = no ticking).
//! - Callers send ink and state through a shared model and wake the thread
//!   with a message.

use crate::flight::{ClickRipple, Flight, FlightPose};
use crate::ink::{CompanionState, InkItem};
use crate::widgets::{Placement, StatusPill};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The overlay handle.
pub struct Overlay {
    shared: Arc<OverlayShared>,
    join: Option<std::thread::JoinHandle<()>>,
}

/// What a long silent step says below itself.
fn stall_hint(state: CompanionState, silent_ms: u64) -> Option<String> {
    let busy = matches!(state, CompanionState::Thinking | CompanionState::Working);
    (busy && silent_ms >= 8_000).then(|| {
        let seconds = silent_ms / 1000;
        format!("Still working, {seconds} s. Say \u{201c}stop\u{201d} to end.")
    })
}

/// How to end a wait that is no yes or no question.
const STOP_HINT: &str = "Say \u{201c}stop\u{201d} to end.";

/// Heard words go after this time, unless the task for them still runs.
const HEARD_MS: u64 = 30_000;

/// The island as it is on the screen now: it can peek, and a long silent step
/// says so and says how to stop. While the person must act, only that shows,
/// whatever else the island was told.
fn on_screen(model: &Model, pill: &StatusPill, now: u64) -> StatusPill {
    let mut shown = pill.clone();
    if let Some(question) = &model.question {
        // The line itself says how to answer.
        shown.state = CompanionState::Waiting;
        shown.detail = question.line.clone();
        shown.heard.clear();
        shown.peek = true;
        return shown;
    }
    if let Some(text) = &model.waiting {
        shown.state = CompanionState::Waiting;
        shown.detail = text.clone();
        shown.heard.clear();
        shown.hint = STOP_HINT.into();
        shown.peek = true;
        return shown;
    }
    let is_busy = matches!(
        shown.state,
        CompanionState::Thinking | CompanionState::Working | CompanionState::Waiting
    );
    if !is_busy && now.saturating_sub(model.heard_at) >= HEARD_MS {
        shown.heard.clear();
    }
    shown.peek = now < model.peek_until;
    if let Some(hint) = stall_hint(shown.state, now.saturating_sub(model.changed_at)) {
        if shown.detail.is_empty() && shown.heard.is_empty() {
            shown.detail = shown.state.label().into();
        }
        shown.hint = hint;
        shown.peek = true;
    }
    shown
}

/// Time to read a text of this length, at least `least`.
fn reading_ms(text: &str, least: u64) -> u64 {
    (1200 + 55 * text.chars().count() as u64).clamp(least, least.max(14_000))
}

/// A "yes" counts only when it begins this long after the whole question
/// shows: before that nobody has read it.
const READ_TIME: Duration = Duration::from_millis(700);

/// How long new text stays open.
const PEEK_MS: u64 = 2400;
/// The reason of a failure takes longer to read.
const ERROR_PEEK_MS: u64 = 6000;
/// A spoken question stays open as long as its answer counts.
const ANSWER_PEEK_MS: u64 = 15_000;

/// The question and how to answer it. The island wraps it, so it stays whole:
/// a person must see where an address goes before a yes. Only a text of many
/// hundred letters, which no screen should hold, loses its middle.
pub fn question_line(what: &str) -> String {
    const MOST: usize = 600;
    const END: usize = 180;
    let words = what.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut line: Vec<char> = words.chars().collect();
    if line.len() > MOST {
        let end = line.split_off(line.len() - END);
        line.truncate(MOST - END - 1);
        line.push('\u{2026}');
        line.extend(end);
    }
    let mut line: String = line.into_iter().collect();
    if !line.ends_with(['?', '.', '!']) {
        line.push('?');
    }
    format!("{line} Say yes or no.")
}

struct Model {
    ink: Vec<InkItem>,
    orb: Option<CompanionState>,
    pill: Option<StatusPill>,
    question: Option<PendingQuestion>,
    flight: Option<Flight>,
    ripple: Option<ClickRipple>,
    stop_flag: Option<Arc<AtomicBool>>,
    /// One or two lines at the bottom of the primary monitor.
    caption: String,
    last_pos: Option<(f32, f32)>,
    /// The island stays open until this time after its text changes.
    peek_until: u64,
    /// When the state or the text last changed.
    changed_at: u64,
    /// The person must act. The island says this until it is taken back.
    waiting: Option<String>,
    /// When the words of the person were heard.
    heard_at: u64,
}

impl Model {
    /// The person must act.
    fn asks(&self) -> bool {
        self.question.is_some() || self.waiting.is_some()
    }

    /// The island as it is on the screen now.
    fn island(&self, now: u64) -> Option<StatusPill> {
        let pill = self.pill.as_ref()?;
        Some(on_screen(self, pill, now))
    }

    /// The state of the moon.
    fn moon(&self) -> Option<CompanionState> {
        let waits = self.asks().then_some(CompanionState::Waiting);
        waits.or(self.orb)
    }
}

struct PendingQuestion {
    id: u64,
    /// The one line that the island shows.
    line: String,
    reply: Sender<bool>,
    /// When the island showed all of it. No earlier word can answer it.
    shown: Option<Instant>,
}

struct OverlayShared {
    hwnd: AtomicIsize,
    model: Mutex<Model>,
    next_question_id: AtomicU64,
    /// One question at a time: a second one waits for the first to end.
    asking: Mutex<()>,
    /// Counts the stops. A question that waits for its turn ends at one.
    refusals: AtomicU64,
    epoch: Instant,
    /// A test makes the island fail to reach the screen.
    #[cfg(test)]
    fail_present: AtomicBool,
}

impl OverlayShared {
    fn new() -> Self {
        Self {
            hwnd: AtomicIsize::new(0),
            model: Mutex::new(Model {
                ink: Vec::new(),
                orb: None,
                pill: None,
                question: None,
                flight: None,
                ripple: None,
                stop_flag: None,
                caption: String::new(),
                last_pos: None,
                peek_until: 0,
                changed_at: 0,
                waiting: None,
                heard_at: 0,
            }),
            next_question_id: AtomicU64::new(0),
            asking: Mutex::new(()),
            refusals: AtomicU64::new(0),
            epoch: Instant::now(),
            #[cfg(test)]
            fail_present: AtomicBool::new(false),
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    fn wake(&self) {
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        if hwnd == 0 {
            return;
        }
        #[cfg(windows)]
        // SAFETY: posting a private message to our own window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void),
                WM_BLUEMOON_INK,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    }
}

impl Overlay {
    /// Create and show the overlay (or fail with a plain message).
    pub fn start() -> Result<Self, String> {
        let shared = Arc::new(OverlayShared::new());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let shared_thread = shared.clone();
        let join = std::thread::Builder::new()
            .name("bluemoon-overlay".into())
            .spawn(move || window_thread(shared_thread, ready_tx))
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(Self {
                shared,
                join: Some(join),
            }),
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => Err("overlay did not start within 10 s".into()),
        }
    }

    /// Replace the companion orb with `state` (top-right corner of the
    /// desktop) and keep the status pill in sync. Transitions animate when
    /// Windows allows animations, otherwise the state switches instantly.
    pub fn set_orb(&self, state: CompanionState) {
        {
            let mut m = self.shared.model.lock();
            m.orb = Some(state);
            match &mut m.pill {
                Some(p) => p.state = state,
                None => m.pill = Some(StatusPill::new(state, "")),
            }
        }
        self.shared.wake();
    }

    /// Set the orb state and the status pill's detail text in one step.
    pub fn set_pill(&self, state: CompanionState, detail: impl Into<String>) {
        {
            let mut m = self.shared.model.lock();
            let detail = detail.into();
            let now = self.shared.elapsed_ms();
            m.orb = Some(state);
            let changed = m.pill.as_ref().map_or("", |p| p.detail.as_str()) != detail;
            if changed || m.pill.as_ref().is_none_or(|p| p.state != state) {
                m.changed_at = now;
            }
            if changed && !detail.trim().is_empty() {
                let least = match state {
                    CompanionState::Error => ERROR_PEEK_MS,
                    CompanionState::Waiting => ANSWER_PEEK_MS,
                    _ => PEEK_MS,
                };
                m.peek_until = now + reading_ms(&detail, least);
            }
            let pill = m.pill.get_or_insert_with(|| StatusPill::new(state, ""));
            pill.state = state;
            pill.detail = detail;
            // "Stopped" and rest end what was said.
            if matches!(state, CompanionState::Idle | CompanionState::Paused) {
                pill.heard.clear();
            }
        }
        self.shared.wake();
    }

    /// Show the words of the person, the whole sentence at once. It takes the
    /// place of the last answer.
    pub fn set_heard(&self, sentence: &str) {
        let mut letters = sentence.trim().chars();
        let Some(first) = letters.next() else {
            return;
        };
        let sentence: String = first.to_uppercase().chain(letters).collect();
        {
            let mut m = self.shared.model.lock();
            let now = self.shared.elapsed_ms();
            (m.heard_at, m.changed_at) = (now, now);
            m.peek_until = now + reading_ms(&sentence, PEEK_MS);
            let pill = m
                .pill
                .get_or_insert_with(|| StatusPill::new(CompanionState::Listening, ""));
            pill.detail.clear();
            pill.heard = sentence;
        }
        self.shared.wake();
    }

    /// Ask the person to act, or take that back with `None`. Until then the
    /// island stays open with this text, whatever else it is told.
    pub fn set_waiting(&self, text: Option<&str>) {
        {
            let mut m = self.shared.model.lock();
            m.waiting = text.map(str::to_string);
            if text.is_some() && m.pill.is_none() {
                m.pill = Some(StatusPill::new(CompanionState::Idle, ""));
            }
        }
        self.shared.wake();
    }

    /// What the island shows now.
    pub fn shown(&self) -> Option<StatusPill> {
        let now = self.shared.elapsed_ms();
        self.shared.model.lock().island(now)
    }

    /// Replace what is drawn.
    pub fn set_ink(&self, items: Vec<InkItem>) {
        self.shared.model.lock().ink = items;
        self.shared.wake();
    }

    /// Add one item.
    pub fn add_ink(&self, item: InkItem) {
        self.shared.model.lock().ink.push(item);
        self.shared.wake();
    }

    /// Erase everything drawn as teach-mode ink (the orb and widgets stay).
    pub fn clear(&self) {
        self.shared.model.lock().ink.clear();
        self.shared.wake();
    }

    /// Show a caption at the bottom of the primary monitor. Empty hides it.
    pub fn set_caption(&self, text: &str) {
        self.shared.model.lock().caption = text.to_string();
        self.shared.wake();
    }

    /// The caption on the screen now.
    pub fn caption(&self) -> String {
        self.shared.model.lock().caption.clone()
    }

    /// Fly the Drop companion along a quadratic Bézier arc to desktop pixels
    /// `(x, y)` (converted to overlay window coordinates).
    pub fn fly_to(&self, x: f32, y: f32) {
        let vd = bluemoon_core::coord::VirtualDesktop::current();
        let lx = x - vd.origin.x as f32;
        let ly = y - vd.origin.y as f32;
        let now = self.shared.elapsed_ms();
        {
            let mut m = self.shared.model.lock();
            let start = m
                .flight
                .map(|f| {
                    let p = f.pose(now);
                    (p.x, p.y)
                })
                .or(m.last_pos)
                .unwrap_or_else(|| {
                    let place = win::placement();
                    let (x, y) = crate::widgets::orb_center(place.island_width());
                    place.island_window(x, y)
                });
            m.flight = Some(Flight::plan(start, (lx, ly), now));
            m.last_pos = Some((lx, ly));
            let state = *m.orb.get_or_insert(CompanionState::Working);
            m.pill.get_or_insert_with(|| StatusPill::new(state, ""));
        }
        self.shared.wake();
    }

    /// Show a text of Blue Moon in the island, the whole of it at once.
    pub fn say(&self, text: impl Into<String>) {
        let state = self.shared.model.lock().orb;
        self.set_pill(state.unwrap_or(CompanionState::Working), text);
    }

    /// The flag of the task that runs: a stop also ends an open question.
    pub fn set_stop_flag(&self, stop: Arc<AtomicBool>) {
        self.shared.model.lock().stop_flag = Some(stop);
        self.shared.wake();
    }

    /// Ask one yes or no question, as a line in the island. There is no window,
    /// card or button. The answer comes from [`Self::answer`], a spoken word.
    /// `Some(false)` is a "no" or Esc. `None` is silence or a stop, which also
    /// mean no. A question waits until the one before it has ended.
    pub fn ask(&self, what: &str, timeout: Duration) -> Option<bool> {
        let (tx, rx): (Sender<bool>, Receiver<bool>) = mpsc::channel();
        let id = self.shared.next_question_id.fetch_add(1, Ordering::SeqCst) + 1;
        let stop = self.shared.model.lock().stop_flag.clone();
        let is_set = || stop.as_ref().is_some_and(|f| f.load(Ordering::SeqCst));
        // The flag of an earlier task can still be set.
        let was_stopped = is_set();
        let refused = self.shared.refusals.load(Ordering::SeqCst);
        let is_refused = || self.shared.refusals.load(Ordering::SeqCst) != refused;
        let is_stopped = || !was_stopped && is_set() || is_refused();
        let _turn = loop {
            if let Some(turn) = self.shared.asking.try_lock_for(Duration::from_millis(20)) {
                break turn;
            }
            if win::is_esc_down() || is_stopped() {
                return None;
            }
        };
        {
            let mut m = self.shared.model.lock();
            // Under the lock of the model, so a stop cannot fall between.
            if is_refused() {
                return None;
            }
            m.question = Some(PendingQuestion {
                id,
                line: question_line(what),
                reply: tx,
                shown: None,
            });
            m.pill
                .get_or_insert_with(|| StatusPill::new(CompanionState::Idle, ""));
            m.changed_at = self.shared.elapsed_ms();
        }
        self.shared.wake();
        let began = Instant::now();
        let answer = loop {
            // The "no" of a stop arrives here before the stop flag is read.
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(answer) => break Some(answer),
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if win::is_esc_down() {
                break Some(false);
            }
            if !was_stopped && is_set() || began.elapsed() >= timeout {
                break None;
            }
        };
        {
            let mut m = self.shared.model.lock();
            if m.question.as_ref().is_some_and(|q| q.id == id) {
                m.question = None;
            }
        }
        self.shared.wake();
        answer
    }

    /// Answer the open question with words that began at `spoke_at`. False when
    /// no question is open, or when the words began before the person could
    /// read it: they are about something else.
    pub fn answer(&self, yes: bool, spoke_at: Instant) -> bool {
        let pending = {
            let mut model = self.shared.model.lock();
            let is_about_it =
                |q: &PendingQuestion| q.shown.is_some_and(|at| spoke_at >= at + READ_TIME);
            if !model.question.as_ref().is_some_and(is_about_it) {
                return false;
            }
            model.question.take()
        };
        self.shared.wake();
        pending.is_some_and(|q| q.reply.send(yes).is_ok())
    }

    /// A stop: the open question and the waiting ones are answered with no.
    pub fn refuse(&self) {
        {
            let mut m = self.shared.model.lock();
            self.shared.refusals.fetch_add(1, Ordering::SeqCst);
            if let Some(q) = m.question.take() {
                let _ = q.reply.send(false);
            }
        }
        self.shared.wake();
    }

    /// Whether a question waits for its answer.
    pub fn is_asking(&self) -> bool {
        self.shared.model.lock().question.is_some()
    }

    /// Close the window and join its thread.
    pub fn stop(&mut self) {
        let hwnd = self.shared.hwnd.swap(0, Ordering::SeqCst);
        #[cfg(windows)]
        if hwnd != 0 {
            // SAFETY: our own window.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void),
                    windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Private message: ink, orb or widgets changed.
const WM_BLUEMOON_INK: u32 = 0x8001;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::island_window::IslandWindow;
    use crate::motion::{OrbAnimator, OrbFrame};
    use crate::paint::{
        brush, color, disc, draw_island, draw_orb, dwrite, lay_out, text_layout, Look, ORB_RADIUS,
    };
    use crate::tokens::{ACCENT_PRIMARY, BG_SURFACE, TEXT_PRIMARY};
    use crate::widgets::{Spring, StatusPill, PILL_TOP, SHADOW};
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use windows::core::{w, HSTRING};
    use windows::Foundation::Numerics::Matrix3x2;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F as D2D1_POINT_2F,
        D2D_RECT_F as D2D1_RECT_F,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
        ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE,
        D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
        D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
    };
    use windows::Win32::Graphics::DirectWrite::{
        IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    };
    use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, LoadCursorW,
        PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetTimer,
        SetWindowDisplayAffinity, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
        LWA_COLORKEY, MSG, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY,
        WM_DISPLAYCHANGE, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const TIMER_ANIM: usize = 1;
    /// New text comes into view in this time.
    const FADE_MS: u64 = 140;

    /// Esc, read without the focus: the island never takes it.
    pub(super) fn is_esc_down() -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
        // SAFETY: reads the state of one key.
        unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) < 0 }
    }

    /// The monitor of the pointer, else the primary monitor. The window covers
    /// all monitors, so its own center can be between two screens.
    pub(super) fn placement() -> Placement {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        };
        // SAFETY: reads system metrics, no preconditions.
        let (origin, primary) = unsafe {
            (
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                ),
                bluemoon_core::types::Rect::new(
                    0,
                    0,
                    GetSystemMetrics(SM_CXSCREEN),
                    GetSystemMetrics(SM_CYSCREEN),
                ),
            )
        };
        match crate::monitors::active_cursor_monitor() {
            Some(m) => Placement::for_monitor(m.rect, m.dpi, origin),
            None => Placement::for_monitor(primary, 96, origin),
        }
    }

    /// What the island thread keeps between two frames.
    #[derive(Default)]
    struct Island {
        /// Its size, and the time of its last step.
        spring: (Spring, u64),
        /// Its monitor. While the island is open it does not jump to another.
        place: Option<Placement>,
        /// When it opened. Only then the text fades in: words that arrive
        /// while the person speaks must not flicker.
        opened: Option<u64>,
    }

    thread_local! {
        static ISLAND: RefCell<Island> = RefCell::new(Island::default());
        static ISLAND_WINDOW: RefCell<Option<IslandWindow>> = const { RefCell::new(None) };
        /// The ink window had something on it in the last frame.
        static INKED: Cell<bool> = const { Cell::new(false) };
    }
    /// While something moves. Windows rounds up to its clock tick: 16 ms gave
    /// about 40 frames each second on the test PC, 10 ms gave 60.
    const MOVE_INTERVAL_MS: u32 = 10;
    /// While only the state breathes or turns: less work for the same look.
    const LOOP_INTERVAL_MS: u32 = 33;

    /// `WM_NCHITTEST`: the mouse goes to the window below.
    const HT_TRANSPARENT: isize = -1;

    struct RenderState {
        hwnd: HWND,
        target: ID2D1HwndRenderTarget,
        /// Labels of the ink.
        format: Option<IDWriteTextFormat>,
        dwrite: IDWriteFactory,
        center: Option<IDWriteTextFormat>,
    }

    thread_local! {
        static STATE: RefCell<Option<RenderState>> = const { RefCell::new(None) };
        static SHARED: RefCell<Option<Arc<OverlayShared>>> = const { RefCell::new(None) };
        static ANIM: RefCell<OrbAnimator> =
            RefCell::new(OrbAnimator::new(CompanionState::Idle, 0));
        static TIMER_ON: Cell<u32> = const { Cell::new(0) };
    }

    fn now_ms() -> u64 {
        SHARED.with(|s| s.borrow().as_ref().map(|sh| sh.elapsed_ms()).unwrap_or(0))
    }

    pub(super) fn window_thread(
        shared: Arc<OverlayShared>,
        ready: std::sync::mpsc::Sender<Result<(), String>>,
    ) {
        // SAFETY: standard Win32 window setup on this thread.
        unsafe {
            // Real pixels on every monitor, also when the program forgot to ask.
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let hinstance = match GetModuleHandleW(None) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready.send(Err(format!("GetModuleHandle: {e}")));
                    return;
                }
            };
            let class_name = w!("BlueMoonOverlay");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                hInstance: windows::Win32::Foundation::HINSTANCE(hinstance.0),
                hCursor: LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_ARROW)
                    .unwrap_or_default(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc); // already registered is fine

            let vd = bluemoon_core::coord::VirtualDesktop::current();
            let hwnd = match CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                class_name,
                w!("Blue Moon overlay"),
                WS_POPUP,
                vd.origin.x,
                vd.origin.y,
                vd.width.max(1),
                vd.height.max(1),
                None,
                None,
                windows::Win32::Foundation::HINSTANCE(hinstance.0),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready.send(Err(format!("CreateWindowEx: {e}")));
                    return;
                }
            };

            // Black is transparent (and passes hit tests through).
            if let Err(e) = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_COLORKEY) {
                let _ = ready.send(Err(format!("SetLayeredWindowAttributes: {e}")));
                return;
            }
            // Never in our own screenshots.
            // Screenshots and demo videos of the notch set BLUEMOON_SHOW_IN_CAPTURE=1.
            if std::env::var_os("BLUEMOON_SHOW_IN_CAPTURE").is_none() {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }

            // Direct2D target.
            let factory: ID2D1Factory =
                match D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = ready.send(Err(format!("D2D1CreateFactory: {e}")));
                        return;
                    }
                };
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: Default::default(),
                minLevel: Default::default(),
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
                    width: vd.width.max(1) as u32,
                    height: vd.height.max(1) as u32,
                },
                presentOptions: Default::default(),
            };
            let target: ID2D1HwndRenderTarget =
                match factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) {
                    Ok(t) => t,
                    Err(e) => {
                        let _ = ready.send(Err(format!("CreateHwndRenderTarget: {e}")));
                        return;
                    }
                };
            let dwrite = match dwrite() {
                Ok(d) => d,
                Err(e) => {
                    let _ = ready.send(Err(format!("DWriteCreateFactory: {e}")));
                    return;
                }
            };
            let make_format = |size: f32, weight| -> Option<IDWriteTextFormat> {
                dwrite
                    .CreateTextFormat(
                        &HSTRING::from("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        &HSTRING::from("en-us"),
                    )
                    .ok()
            };
            let format = make_format(15.0, DWRITE_FONT_WEIGHT_NORMAL);
            let center = make_format(14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            if let Some(c) = &center {
                let _ = c.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = c.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
            STATE.with(|s| {
                *s.borrow_mut() = Some(RenderState {
                    hwnd,
                    target,
                    format,
                    dwrite,
                    center,
                });
            });
            // After the ink window, so it is above it.
            let instance = windows::Win32::Foundation::HINSTANCE(hinstance.0);
            match IslandWindow::new(&factory, instance) {
                Ok(island) => ISLAND_WINDOW.with(|w| *w.borrow_mut() = Some(island)),
                Err(e) => {
                    let _ = ready.send(Err(format!("island window: {e}")));
                    return;
                }
            }
            SHARED.with(|s| *s.borrow_mut() = Some(shared.clone()));
            ANIM.with(|a| *a.borrow_mut() = OrbAnimator::new(CompanionState::Idle, 0));

            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(hwnd);
            shared.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
            let _ = ready.send(Ok(()));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            // Unblock any thread waiting on a modal answer (fail closed).
            if let Some(shared) = SHARED.with(|s| s.borrow().clone()) {
                shared.model.lock().question = None;
            }
            STATE.with(|s| *s.borrow_mut() = None);
            ISLAND_WINDOW.with(|w| *w.borrow_mut() = None);
        }
    }

    /// Whether Windows allows animations (Settings > Accessibility > Visual
    /// effects > Animation effects). When off, states change instantly.
    pub(super) fn animations_enabled() -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        };
        let mut enabled = windows::Win32::Foundation::BOOL(1);
        // SAFETY: the BOOL outlives the call.
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(&mut enabled as *mut _ as *mut core::ffi::c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        enabled.as_bool()
    }

    /// Point the animator at the model's requested orb state. Called on every
    /// wake; re-setting the same state is a no-op inside the animator.
    fn sync_animator() {
        let state = SHARED.with(|s| {
            s.borrow()
                .as_ref()
                .and_then(|shared| shared.model.lock().moon())
        });
        if let Some(state) = state {
            let now = now_ms();
            ANIM.with(|a| a.borrow_mut().set_state(state, now));
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps = windows::Win32::Graphics::Gdi::PAINTSTRUCT::default();
                let _ = windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
                render();
                let _ = windows::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            m if m == WM_BLUEMOON_INK => {
                sync_animator();
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_ANIM => {
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_NCHITTEST => LRESULT(HT_TRANSPARENT),
            // A monitor came, went or changed its scale.
            WM_DISPLAYCHANGE => {
                ISLAND.with(|i| i.borrow_mut().place = None);
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if TIMER_ON.with(|t| t.replace(0)) != 0 {
                    let _ = KillTimer(hwnd, TIMER_ANIM);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    /// A dark box with the caption, above the taskbar of the primary monitor.
    /// A long caption takes more lines.
    unsafe fn draw_caption(rt: &ID2D1RenderTarget, state: &RenderState, text: &str) {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        };
        let scale = crate::monitors::list_monitors()
            .iter()
            .find(|m| m.is_primary)
            .map_or(1.0, |m| m.dpi.max(96) as f32 / 96.0);
        let screen_w = GetSystemMetrics(SM_CXSCREEN) as f32 / scale;
        let screen_h = GetSystemMetrics(SM_CYSCREEN) as f32 / scale;
        let widest = 994.0f32.min(screen_w - 40.0) - 56.0;
        let weight = DWRITE_FONT_WEIGHT_SEMI_BOLD;
        let Some((layout, text_w, text_h)) = text_layout(&state.dwrite, text, 26.0, weight, widest)
        else {
            return;
        };
        set_transform(
            rt,
            scale,
            -GetSystemMetrics(SM_XVIRTUALSCREEN) as f32,
            -GetSystemMetrics(SM_YVIRTUALSCREEN) as f32,
        );
        let (w, h) = (widest + 56.0, text_h + 24.0);
        let x = (screen_w - w) * 0.5;
        let y = screen_h - h - 90.0;
        let round = D2D1_ROUNDED_RECT {
            rect: D2D1_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: 16.0,
            radiusY: 16.0,
        };
        if let Some(b) = brush(rt, color(BG_SURFACE, 1.0)) {
            rt.FillRoundedRectangle(&round, &b);
        }
        if let Some(b) = brush(rt, color(TEXT_PRIMARY, 1.0)) {
            let at = D2D1_POINT_2F {
                x: x + (w - text_w) * 0.5,
                y: y + 12.0,
            };
            rt.DrawTextLayout(at, &layout, &b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        set_transform(rt, 1.0, 0.0, 0.0);
    }

    /// Scale what follows, then move it.
    unsafe fn set_transform(rt: &ID2D1RenderTarget, scale: f32, dx: f32, dy: f32) {
        rt.SetTransform(&Matrix3x2 {
            M11: scale,
            M12: 0.0,
            M21: 0.0,
            M22: scale,
            M31: dx,
            M32: dy,
        });
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_text(
        rt: &ID2D1RenderTarget,
        format: Option<&IDWriteTextFormat>,
        text: &str,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        b: &ID2D1SolidColorBrush,
    ) {
        let Some(format) = format else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        rt.DrawText(
            &wide,
            format,
            &D2D1_RECT_F {
                left,
                top,
                right,
                bottom,
            },
            b,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    /// What one frame needs from the model.
    struct Frame {
        ink: Vec<InkItem>,
        moon: Option<CompanionState>,
        pill: Option<StatusPill>,
        flight: Option<Flight>,
        ripple: Option<ClickRipple>,
        caption: String,
        /// A question that no frame has drawn yet.
        unseen: Option<u64>,
    }

    fn next_frame(shared: &OverlayShared, now: u64, animate: bool) -> Frame {
        let mut m = shared.model.lock();
        // Retire finished flight into a landing click ripple.
        if let Some(f) = m.flight {
            if !animate || f.finished(now) {
                m.flight = None;
                m.last_pos = Some(f.end);
                if animate {
                    m.ripple = Some(ClickRipple::new(f.end.0, f.end.1, now));
                }
            }
        }
        if m.ripple.is_some_and(|r| r.finished(now)) {
            m.ripple = None;
        }
        Frame {
            ink: m.ink.clone(),
            moon: m.moon(),
            pill: m.island(now),
            flight: m.flight,
            ripple: m.ripple,
            caption: m.caption.clone(),
            unseen: m
                .question
                .as_ref()
                .filter(|q| q.shown.is_none())
                .map(|q| q.id),
        }
    }

    fn render() {
        STATE.with(|s| {
            let Ok(state_ref) = s.try_borrow() else {
                return;
            };
            let Some(state) = state_ref.as_ref() else {
                return;
            };
            let Some(shared) = SHARED.with(|sh| sh.borrow().clone()) else {
                return;
            };
            let now = now_ms();
            let animate = animations_enabled();
            let frame = next_frame(&shared, now, animate);
            let orb: Option<OrbFrame> = frame
                .moon
                .map(|_| ANIM.with(|a| a.borrow().frame(now, animate)));
            // SAFETY: Direct2D and window calls on the thread that made them.
            let (island_moves, is_open, is_readable) = unsafe {
                draw_ink_window(state, &frame, orb, now, animate);
                present_island(state, &frame, orb, now, animate)
            };
            if let Some(id) = frame.unseen.filter(|_| is_readable) {
                let mut m = shared.model.lock();
                if let Some(q) = m.question.as_mut().filter(|q| q.id == id) {
                    q.shown = Some(Instant::now());
                }
            }
            let moving =
                island_moves || (animate && (frame.flight.is_some() || frame.ripple.is_some()));
            // An open island is also watched: its time to close comes.
            let breathing = (frame.moon.is_some()
                && ANIM.with(|a| a.borrow().needs_animation(now, animate)))
                || frame.moon == Some(CompanionState::Waiting)
                // A question that did not reach the screen is tried again.
                || frame.unseen.is_some()
                || is_open;
            let interval = match (moving, breathing) {
                (true, _) => Some(MOVE_INTERVAL_MS),
                (false, true) => Some(LOOP_INTERVAL_MS),
                (false, false) => None,
            };
            update_timer(state.hwnd, interval);
        });
    }

    /// Draw the island in its own window. The answer is: it still moves, it is
    /// open, and the screen now shows all of its text.
    unsafe fn present_island(
        state: &RenderState,
        frame: &Frame,
        orb: Option<OrbFrame>,
        now: u64,
        animate: bool,
    ) -> (bool, bool, bool) {
        let Some(pill) = &frame.pill else {
            return (false, false, false);
        };
        let (place, size, scene, age) = ISLAND.with(|i| {
            let mut island = i.borrow_mut();
            let place = match island.place {
                Some(place) if island.opened.is_some() => place,
                _ => placement(),
            };
            island.place = Some(place);
            island.opened = pill.is_open().then(|| island.opened.unwrap_or(now));
            let age = island.opened.map_or(FADE_MS, |at| now.saturating_sub(at));
            let screen = (place.width / place.scale, place.height / place.scale);
            let scene = lay_out(&state.dwrite, pill, screen);
            let (mut spring, last) = island.spring;
            if animate {
                spring.step(scene.size, now.saturating_sub(last).clamp(1, 32));
            } else {
                spring = Spring::at(scene.size.0, scene.size.1);
            }
            island.spring = (spring, now);
            (place, spring, scene, age)
        });
        let text_alpha = if animate {
            (age as f32 / FADE_MS as f32).clamp(0.0, 1.0)
        } else {
            1.0
        };
        // The window holds the island on its way, which can overshoot.
        let wide = size.w.max(scene.size.0) + 2.0 * SHADOW;
        let high = PILL_TOP + size.h.max(scene.size.1) + SHADOW;
        let pixels = (
            (wide * place.scale).ceil() as i32,
            (high * place.scale).ceil() as i32,
        );
        let origin = bluemoon_core::coord::VirtualDesktop::current().origin;
        let (middle, top) = place.island_window(place.island_width() * 0.5, 0.0);
        let left = (middle - pixels.0 as f32 * 0.5).round() as i32;
        let look = Look {
            size: (size.w, size.h),
            at: (pixels.0 as f32 * 0.5 / place.scale, PILL_TOP),
            scale: place.scale,
            text_alpha,
            // The moon is away while it flies.
            moon: orb.filter(|_| frame.flight.is_none()),
        };
        #[cfg(test)]
        if SHARED.with(|s| {
            let shared = s.borrow();
            shared
                .as_ref()
                .is_some_and(|s| s.fail_present.load(Ordering::SeqCst))
        }) {
            return (false, pill.is_open(), false);
        }
        let presented = ISLAND_WINDOW.with(|w| {
            let Some(window) = &mut *w.borrow_mut() else {
                return false;
            };
            // Another window may have come on top since the start.
            if frame.unseen.is_some() {
                window.raise();
            }
            let shown = window.present(
                (left + origin.x, top.round() as i32 + origin.y),
                pixels,
                96.0 * place.scale,
                |rt| {
                    draw_island(rt, &scene, pill, &look);
                },
            );
            if let Err(e) = &shown {
                tracing::debug!("island: {e}");
            }
            shown.is_ok()
        });
        let moves = !size.settled(scene.size) || (animate && age < FADE_MS);
        let is_readable = presented && size.settled(scene.size) && text_alpha >= 1.0;
        (moves, pill.is_open(), is_readable)
    }

    /// Draw the drawings, the flying moon and the caption. Nothing to draw and
    /// nothing drawn before: the large window stays as it is.
    unsafe fn draw_ink_window(
        state: &RenderState,
        frame: &Frame,
        orb: Option<OrbFrame>,
        now: u64,
        animate: bool,
    ) {
        let has_content = !frame.ink.is_empty()
            || !frame.caption.is_empty()
            || frame.flight.is_some()
            || frame.ripple.is_some();
        if !INKED.with(|i| i.replace(has_content)) && !has_content {
            return;
        }
        use windows::core::Interface;
        let Ok(rt) = state.target.cast::<ID2D1RenderTarget>() else {
            return;
        };
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        }));
        set_transform(&rt, 1.0, 0.0, 0.0);
        for item in &frame.ink {
            draw_item(&rt, state, item);
        }
        if !frame.caption.is_empty() {
            draw_caption(&rt, state, &frame.caption);
        }
        if let (Some(f), true) = (frame.flight, animate) {
            for dot in f.trail(now) {
                if let Some(b) = brush(&rt, color(ACCENT_PRIMARY, dot.alpha)) {
                    rt.FillEllipse(&disc(dot.x, dot.y, dot.diameter * 0.5), &b);
                }
            }
        }
        if let (Some(rip), true) = (frame.ripple, animate) {
            if let Some((rad, alpha)) = rip.state(now) {
                if let Some(b) = brush(&rt, color(ACCENT_PRIMARY, alpha)) {
                    rt.DrawEllipse(&disc(rip.x, rip.y, rad), &b, 2.0, None);
                }
            }
        }
        if let (Some(f), Some(moon), Some(orb)) = (frame.flight, frame.moon, orb) {
            let pose: FlightPose = f.pose(now);
            let radius = ORB_RADIUS * placement().scale * pose.scale;
            draw_orb(&rt, moon, orb, (pose.x, pose.y), radius, f32::MAX);
        }
        let _ = rt.EndDraw(None, None);
    }

    /// Start, change or stop the animation timer. `TIMER_ON` holds its interval.
    fn update_timer(hwnd: HWND, interval: Option<u32>) {
        let wanted = interval.unwrap_or(0);
        TIMER_ON.with(|t| {
            if t.get() == wanted {
                return;
            }
            if wanted == 0 {
                // SAFETY: hwnd is our window on this thread.
                unsafe {
                    let _ = KillTimer(hwnd, TIMER_ANIM);
                }
                t.set(0);
            // SAFETY: hwnd is our window; the same id replaces the old timer.
            } else if unsafe { SetTimer(hwnd, TIMER_ANIM, wanted, None) } != 0 {
                t.set(wanted);
            }
        });
    }

    unsafe fn draw_item(rt: &ID2D1RenderTarget, state: &RenderState, item: &InkItem) {
        let stroke = 3.0f32;
        match item {
            InkItem::Circle { x, y, r, color: c } => {
                if let Some(brush) = brush(rt, color(c, 1.0)) {
                    rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D1_POINT_2F {
                                x: *x as f32,
                                y: *y as f32,
                            },
                            radiusX: *r as f32,
                            radiusY: *r as f32,
                        },
                        &brush,
                        stroke,
                        None,
                    );
                }
            }
            InkItem::Arrow {
                x1,
                y1,
                x2,
                y2,
                color: c,
            } => {
                if let Some(brush) = brush(rt, color(c, 1.0)) {
                    let p1 = D2D1_POINT_2F {
                        x: *x1 as f32,
                        y: *y1 as f32,
                    };
                    let p2 = D2D1_POINT_2F {
                        x: *x2 as f32,
                        y: *y2 as f32,
                    };
                    rt.DrawLine(p1, p2, &brush, stroke, None);
                    // Arrowhead: two short lines back from the tip.
                    let dx = p2.x - p1.x;
                    let dy = p2.y - p1.y;
                    let len = (dx * dx + dy * dy).sqrt().max(1.0);
                    let (ux, uy) = (dx / len, dy / len);
                    let head = 14.0;
                    for angle in [2.6f32, -2.6f32] {
                        let (s, c2) = angle.sin_cos();
                        let hx = ux * c2 - uy * s;
                        let hy = ux * s + uy * c2;
                        rt.DrawLine(
                            p2,
                            D2D1_POINT_2F {
                                x: p2.x + hx * head,
                                y: p2.y + hy * head,
                            },
                            &brush,
                            stroke,
                            None,
                        );
                    }
                }
            }
            InkItem::Highlight { rect, color: c } | InkItem::Box { rect, color: c } => {
                if let Some(brush) = brush(rt, color(c, 1.0)) {
                    rt.DrawRectangle(
                        &D2D1_RECT_F {
                            left: rect.x as f32,
                            top: rect.y as f32,
                            right: (rect.x + rect.width) as f32,
                            bottom: (rect.y + rect.height) as f32,
                        },
                        &brush,
                        stroke,
                        None,
                    );
                }
            }
            InkItem::Ellipse { rect, color: c } => {
                if let Some(brush) = brush(rt, color(c, 1.0)) {
                    rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D1_POINT_2F {
                                x: rect.x as f32 + rect.width as f32 / 2.0,
                                y: rect.y as f32 + rect.height as f32 / 2.0,
                            },
                            radiusX: rect.width as f32 / 2.0,
                            radiusY: rect.height as f32 / 2.0,
                        },
                        &brush,
                        stroke,
                        None,
                    );
                }
            }
            InkItem::Stroke {
                points,
                color: c,
                width,
                alpha,
            } => {
                if let Some(brush) = brush(rt, color(c, *alpha as f32)) {
                    for seg in points.windows(2) {
                        rt.DrawLine(
                            D2D1_POINT_2F {
                                x: seg[0].0 as f32,
                                y: seg[0].1 as f32,
                            },
                            D2D1_POINT_2F {
                                x: seg[1].0 as f32,
                                y: seg[1].1 as f32,
                            },
                            &brush,
                            *width as f32,
                            None,
                        );
                    }
                }
            }
            InkItem::Label {
                x,
                y,
                text,
                color: c,
            } => {
                if let Some(brush) = brush(rt, color(c, 1.0)) {
                    draw_text(
                        rt,
                        state.format.as_ref(),
                        text,
                        *x as f32,
                        *y as f32,
                        *x as f32 + 400.0,
                        *y as f32 + 40.0,
                        &brush,
                    );
                }
            }
            InkItem::Orb {
                x,
                y,
                r,
                state: orb,
            } => {
                let disc = D2D1_ELLIPSE {
                    point: D2D1_POINT_2F {
                        x: *x as f32,
                        y: *y as f32,
                    },
                    radiusX: *r as f32,
                    radiusY: *r as f32,
                };
                if let Some(brush) = brush(rt, color(orb.color(), 1.0)) {
                    rt.FillEllipse(&disc, &brush);
                }
                // A soft ring only when Windows allows animations.
                if animations_enabled() {
                    if let Some(brush) = brush(rt, color(orb.color(), 0.4)) {
                        let ring = D2D1_ELLIPSE {
                            point: disc.point,
                            radiusX: (*r + 5.0) as f32,
                            radiusY: (*r + 5.0) as f32,
                        };
                        rt.DrawEllipse(&ring, &brush, 2.0, None);
                    }
                }
                // The one-word state label under the orb.
                if let Some(brush) = brush(rt, color(orb.color(), 1.0)) {
                    draw_text(
                        rt,
                        state.center.as_ref(),
                        orb.label(),
                        (*x - 60.0) as f32,
                        (*y + *r + 6.0) as f32,
                        (*x + 60.0) as f32,
                        (*y + *r + 26.0) as f32,
                        &brush,
                    );
                }
            }
        }
    }
}

#[cfg(windows)]
use win::window_thread;

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};

    fn lparam(x: f32, y: f32) -> LPARAM {
        LPARAM((((y as i32) << 16) | ((x as i32) & 0xffff)) as isize)
    }

    /// Overlay tests share one desktop and one registered window class, so
    /// they take turns.
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn the_island_waits_for_the_person_until_it_is_told_that_it_is_done() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        overlay.set_waiting(Some("Do the robot check. I will wait."));
        // Heard words and steps must not hide what the person has to do.
        overlay.set_pill(CompanionState::Listening, "what is that");
        overlay.set_orb(CompanionState::Working);
        let shown = overlay.shown().expect("island");
        assert_eq!(shown.state, CompanionState::Waiting);
        assert_eq!(shown.detail, "Do the robot check. I will wait.");
        assert!(shown.is_open());
        assert!(shown.hint.contains("stop"), "{}", shown.hint);
        overlay.set_waiting(None);
        assert_eq!(overlay.shown().unwrap().state, CompanionState::Working);
    }

    /// The top-level windows of this process that can be seen.
    fn windows_on_screen() -> usize {
        use windows::Win32::Foundation::BOOL;
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
        };
        unsafe extern "system" fn count(hwnd: HWND, found: LPARAM) -> BOOL {
            let mut process = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut process));
            if process == std::process::id() && IsWindowVisible(hwnd).as_bool() {
                *(found.0 as *mut usize) += 1;
            }
            BOOL(1)
        }
        let mut found = 0usize;
        // SAFETY: the counter outlives the call.
        unsafe {
            let _ = EnumWindows(Some(count), LPARAM(std::ptr::addr_of_mut!(found) as isize));
        }
        found
    }

    /// What the overlay answers to "is the mouse on you?" at a screen point.
    fn hit_test(overlay: &super::Overlay, x: f32, y: f32) -> isize {
        let raw = overlay.shared.hwnd.load(Ordering::SeqCst);
        // SAFETY: a question to our own window.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                HWND(raw as *mut core::ffi::c_void),
                windows::Win32::UI::WindowsAndMessaging::WM_NCHITTEST,
                WPARAM(0),
                lparam(x, y),
            )
            .0
        }
    }

    /// Wait until the island has drawn the open question, and say when.
    fn wait_until_shown(overlay: &super::Overlay) -> Instant {
        let began = Instant::now();
        loop {
            let model = overlay.shared.model.lock();
            let shown = model.question.as_ref().and_then(|q| q.shown);
            drop(model);
            if let Some(at) = shown {
                return at;
            }
            assert!(
                began.elapsed() < Duration::from_secs(5),
                "no question shown"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A person reads before they answer.
    fn read_it() {
        std::thread::sleep(Duration::from_millis(750));
    }

    #[test]
    fn a_yes_counts_only_after_the_question_could_be_read() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        std::thread::scope(|scope| {
            let asked_at = Instant::now();
            let first = scope.spawn(|| overlay.ask("First?", Duration::from_secs(10)));
            let shown = wait_until_shown(&overlay);
            // The island grew and the text faded in before the question counts.
            if win::animations_enabled() {
                let grew = shown - asked_at;
                assert!(grew >= Duration::from_millis(120), "stamped after {grew:?}");
            }
            assert!(!overlay.answer(true, Instant::now()), "no time to read");
            read_it();
            let second = scope.spawn(|| overlay.ask("Second?", Duration::from_secs(10)));
            assert!(overlay.answer(true, Instant::now()));
            assert_eq!(first.join().unwrap(), Some(true));
            wait_until_shown(&overlay);
            // The same "yes", said again for the first question.
            assert!(!overlay.answer(true, Instant::now()), "Q2 was not read");
            read_it();
            assert!(overlay.answer(false, Instant::now()));
            assert_eq!(second.join().unwrap(), Some(false));
        });
    }

    #[test]
    fn a_question_that_did_not_reach_the_screen_takes_no_answer() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        overlay.shared.fail_present.store(true, Ordering::SeqCst);
        std::thread::scope(|scope| {
            let asked = scope.spawn(|| overlay.ask("Send?", Duration::from_secs(3)));
            std::thread::sleep(Duration::from_millis(1500));
            assert!(!overlay.answer(true, Instant::now()), "nothing was shown");
            assert_eq!(asked.join().unwrap(), None);
        });
    }

    #[test]
    fn a_question_is_raised_above_a_newer_window() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, FindWindowW, GetWindow, GW_HWNDPREV, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
        };
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        // SAFETY: windows of this test and the island of this process.
        unsafe {
            let island = FindWindowW(w!("BlueMoonIsland"), None).expect("island");
            let other = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("newer"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .expect("a window");
            let is_above = || {
                std::iter::successors(GetWindow(island, GW_HWNDPREV).ok(), |w| {
                    GetWindow(*w, GW_HWNDPREV).ok()
                })
                .any(|w| w == other)
            };
            assert!(is_above(), "the newer window starts above");
            std::thread::scope(|scope| {
                let asked = scope.spawn(|| overlay.ask("Send?", Duration::from_secs(2)));
                wait_until_shown(&overlay);
                assert!(!is_above(), "the question is hidden under another window");
                asked.join().unwrap();
            });
            let _ = DestroyWindow(other);
        }
    }

    #[test]
    fn a_stop_answers_the_open_question_with_no() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        std::thread::scope(|scope| {
            let first = scope.spawn(|| overlay.ask("First?", Duration::from_secs(3)));
            wait_until_shown(&overlay);
            let second = scope.spawn(|| overlay.ask("Second?", Duration::from_secs(3)));
            std::thread::sleep(Duration::from_millis(100));
            overlay.refuse();
            read_it();
            assert!(!overlay.answer(true, Instant::now()), "a later yes counted");
            assert_eq!(first.join().unwrap(), Some(false));
            assert_eq!(second.join().unwrap(), None);
        });
    }

    #[test]
    fn a_question_is_in_the_island_with_no_window_and_no_mouse() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        overlay.set_stop_flag(Default::default());
        overlay.set_pill(CompanionState::Working, "Pressing Send");
        let before = windows_on_screen();
        let early = Instant::now();
        let answer = std::thread::scope(|scope| {
            let asked = scope.spawn(|| overlay.ask("Press \"Send\"?", Duration::from_secs(5)));
            wait_until_shown(&overlay);
            assert_eq!(windows_on_screen(), before, "a window was made");
            let shown = overlay.shown().unwrap();
            assert_eq!(shown.state, CompanionState::Waiting);
            assert_eq!(shown.detail, "Press \"Send\"? Say yes or no.");
            // No click stops at Blue Moon: not on the island, not elsewhere.
            let place = win::placement();
            let origin = bluemoon_core::coord::VirtualDesktop::current().origin;
            let (x, y) = place.island_window(place.island_width() * 0.5, 24.0);
            for (x, y) in [(x + origin.x as f32, y + origin.y as f32), (400.0, 400.0)] {
                assert_eq!(hit_test(&overlay, x, y), -1, "takes the mouse at {x} {y}");
            }
            // A "yes" that began before the question is about something else.
            read_it();
            assert!(!overlay.answer(true, early));
            assert!(overlay.answer(true, Instant::now()));
            asked.join().unwrap()
        });
        assert_eq!(answer, Some(true));
        assert!(!overlay.is_asking());
        assert_eq!(overlay.shown().unwrap().state, CompanionState::Working);
    }

    #[test]
    fn two_questions_take_turns() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        std::thread::scope(|scope| {
            let first = scope.spawn(|| overlay.ask("First?", Duration::from_secs(10)));
            wait_until_shown(&overlay);
            let second = scope.spawn(|| overlay.ask("Second?", Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(200));
            assert!(overlay.shown().unwrap().detail.starts_with("First?"));
            // One "yes", said once, answers only the question on the screen.
            read_it();
            let said = Instant::now();
            assert!(overlay.answer(true, said));
            assert_eq!(first.join().unwrap(), Some(true));
            wait_until_shown(&overlay);
            assert!(overlay.shown().unwrap().detail.starts_with("Second?"));
            assert!(!overlay.answer(true, said), "the old yes counted again");
            read_it();
            assert!(overlay.answer(false, Instant::now()));
            assert_eq!(second.join().unwrap(), Some(false));
        });
    }

    #[test]
    fn silence_and_a_stop_mean_no() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        assert_eq!(overlay.ask("Delete it?", Duration::from_millis(60)), None);
        assert!(!overlay.is_asking() && !overlay.answer(true, Instant::now()));

        let stop = std::sync::Arc::new(AtomicBool::new(false));
        overlay.set_stop_flag(stop.clone());
        let began = Instant::now();
        let answer = std::thread::scope(|scope| {
            let asked = scope.spawn(|| overlay.ask("Delete it?", Duration::from_secs(20)));
            while !overlay.is_asking() {
                std::thread::sleep(Duration::from_millis(15));
            }
            stop.store(true, Ordering::SeqCst);
            asked.join().unwrap()
        });
        assert_eq!(answer, None);
        assert!(began.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_question_is_shown_whole() {
        use super::question_line;
        assert_eq!(question_line("Send this?"), "Send this? Say yes or no.");
        let address = "Open accounts.google.com.verify.evil.ru/signin? This address hides \
            where it goes.";
        let line = question_line(address);
        assert!(line.starts_with(address), "{line}");
        let long = format!("Press \"{}\"? this sends a message", "word ".repeat(400));
        let line = question_line(&long);
        assert!(line.chars().count() <= 620, "{line}");
        assert!(line.starts_with("Press \"word"), "{line}");
        assert!(
            line.ends_with("this sends a message? Say yes or no."),
            "{line}"
        );
        assert!(!question_line("Delete\nit").contains('\n'));
    }

    #[test]
    fn the_heard_sentence_shows_at_once_and_a_stop_ends_it() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        overlay.set_pill(CompanionState::Done, "Old answer");
        overlay.set_heard(" open notepad and type hello");
        let shown = overlay.shown().unwrap();
        assert_eq!(shown.heard, "Open notepad and type hello");
        assert!(shown.detail.is_empty() && shown.is_open());
        overlay.set_pill(CompanionState::Working, "Opening Notepad");
        assert_eq!(overlay.shown().unwrap().lines().len(), 2);
        overlay.set_pill(CompanionState::Paused, "Stopped");
        assert!(overlay.shown().unwrap().heard.is_empty());
    }

    /// No source file of the program may open a dialog.
    #[test]
    fn no_source_file_can_open_a_message_box() {
        fn walk(folder: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    found.push(path);
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        walk(&crates, &mut files);
        assert!(files.len() > 50);
        // Split, so that this file does not match itself.
        let calls = [
            concat!("MessageBox", "W"),
            concat!("TaskDialog", "Indirect"),
        ];
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            for call in calls {
                assert!(!text.contains(call), "{} has {call}", file.display());
            }
        }
    }

    #[test]
    fn overlay_shows_ink_and_clears() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        overlay.set_ink(vec![crate::ink::InkItem::Circle {
            x: 300.0,
            y: 300.0,
            r: 40.0,
            color: "#4285ff".into(),
        }]);
        overlay.set_orb(CompanionState::Working);
        std::thread::sleep(Duration::from_millis(250));
        overlay.set_pill(CompanionState::Done, "Finished the task");
        std::thread::sleep(Duration::from_millis(150));
        overlay.clear();
        drop(overlay);
    }
}
