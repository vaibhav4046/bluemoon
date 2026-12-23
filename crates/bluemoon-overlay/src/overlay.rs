//! The overlay window: a click-through, topmost, capture-excluded Win32
//! window painted with Direct2D.
//!
//! - Ex style `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
//!   WS_EX_NOACTIVATE` plus a black color key: transparent pixels and every
//!   non-widget pixel pass clicks through (`WM_NCHITTEST` returns
//!   `HTTRANSPARENT`), so only the status pill and the safety modal are
//!   interactive.
//! - `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`: Blue Moon's own
//!   drawings can never appear in its own screenshots (no feedback loop).
//! - The companion orb animates with `OrbAnimator` driven by a 16 ms timer
//!   that is killed as soon as the state settles (idle = no ticking).
//! - The window, the D2D target and the message pump live on one dedicated
//!   thread; callers send ink/state through a shared model and wake it with a
//!   message.

use crate::flight::{ClickRipple, Flight, FlightPose, SpeechBubble};
use crate::ink::{CompanionState, InkItem};
use crate::widgets::{ModalRequest, StatusPill};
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

/// The message for a step that shows no change for a long time.
fn stall_text(state: CompanionState, silent_ms: u64) -> Option<String> {
    let busy = matches!(state, CompanionState::Thinking | CompanionState::Working);
    (busy && silent_ms >= 8_000)
        .then(|| format!("Still working, {} s. Esc twice stops.", silent_ms / 1000))
}

/// How long new text stays open.
const PEEK_MS: u64 = 2400;

struct Model {
    ink: Vec<InkItem>,
    orb: Option<CompanionState>,
    pill: Option<StatusPill>,
    modal: Option<PendingModal>,
    flight: Option<Flight>,
    ripple: Option<ClickRipple>,
    bubble: Option<SpeechBubble>,
    stop_flag: Option<Arc<AtomicBool>>,
    /// One or two lines at the bottom of the primary monitor.
    caption: String,
    last_pos: Option<(f32, f32)>,
    /// The island stays open until this time after its text changes.
    peek_until: u64,
    /// When the state or the text last changed.
    changed_at: u64,
}

struct PendingModal {
    id: u64,
    request: ModalRequest,
    reply: Sender<bool>,
    started: Instant,
    timeout: Duration,
}

struct OverlayShared {
    hwnd: AtomicIsize,
    model: Mutex<Model>,
    next_modal_id: AtomicU64,
    epoch: Instant,
}

impl OverlayShared {
    fn new() -> Self {
        Self {
            hwnd: AtomicIsize::new(0),
            model: Mutex::new(Model {
                ink: Vec::new(),
                orb: None,
                pill: None,
                modal: None,
                flight: None,
                ripple: None,
                bubble: None,
                stop_flag: None,
                caption: String::new(),
                last_pos: None,
                peek_until: 0,
                changed_at: 0,
            }),
            next_modal_id: AtomicU64::new(0),
            epoch: Instant::now(),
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
            m.orb = Some(state);
            let changed = m.pill.as_ref().map_or("", |p| p.detail.as_str()) != detail;
            if changed || m.pill.as_ref().is_none_or(|p| p.state != state) {
                m.changed_at = self.shared.elapsed_ms();
            }
            if changed && !detail.trim().is_empty() {
                m.peek_until = self.shared.elapsed_ms() + PEEK_MS;
            }
            match &mut m.pill {
                Some(p) => {
                    p.state = state;
                    p.detail = detail;
                }
                None => m.pill = Some(StatusPill::new(state, detail)),
            }
        }
        self.shared.wake();
    }

    /// Whether the status pill is currently expanded.
    pub fn pill_expanded(&self) -> bool {
        self.shared
            .model
            .lock()
            .pill
            .as_ref()
            .is_some_and(|p| p.expanded)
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
                .unwrap_or_else(|| crate::widgets::orb_center(vd.width.max(1) as f32));
            m.flight = Some(Flight::plan(start, (lx, ly), now));
            m.last_pos = Some((lx, ly));
            if m.orb.is_none() {
                m.orb = Some(CompanionState::Working);
            }
        }
        self.shared.wake();
    }

    /// Show a type-on speech bubble beside the Drop companion.
    pub fn say(&self, text: impl Into<String>) {
        let now = self.shared.elapsed_ms();
        {
            let mut m = self.shared.model.lock();
            m.bubble = Some(SpeechBubble::new(text, now));
            if m.orb.is_none() {
                m.orb = Some(CompanionState::Working);
            }
        }
        self.shared.wake();
    }

    /// Wire a stop flag so clicking the status pill's Stop square halts the
    /// active run immediately.
    pub fn set_stop_flag(&self, stop: Arc<AtomicBool>) {
        self.shared.model.lock().stop_flag = Some(stop);
        self.shared.wake();
    }

    /// Show the safety confirmation modal and wait for a click, up to
    /// `timeout`. Returns `true` only for an explicit Confirm click; Cancel,
    /// timeout and overlay shutdown all answer `false` (fail closed).
    pub fn ask_modal(&self, request: ModalRequest, timeout: Duration) -> bool {
        let (tx, rx): (Sender<bool>, Receiver<bool>) = mpsc::channel();
        let id = self.shared.next_modal_id.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut m = self.shared.model.lock();
            m.modal = Some(PendingModal {
                id,
                request,
                reply: tx,
                started: Instant::now(),
                timeout,
            });
        }
        self.shared.wake();
        let answer = match rx.recv_timeout(timeout) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => false,
        };
        {
            let mut m = self.shared.model.lock();
            if m.modal.as_ref().is_some_and(|p| p.id == id) {
                m.modal = None;
            }
        }
        self.shared.wake();
        answer
    }

    /// Answer the open question without the mouse. False when no question is
    /// open, or when it is so new that the words cannot be about it.
    pub fn answer_modal(&self, answer: bool) -> bool {
        const READING_TIME: Duration = Duration::from_millis(600);
        let pending = {
            let mut model = self.shared.model.lock();
            let is_read = |p: &PendingModal| p.started.elapsed() >= READING_TIME;
            if !model.modal.as_ref().is_some_and(is_read) {
                return false;
            }
            model.modal.take()
        };
        self.shared.wake();
        pending.is_some_and(|p| p.reply.send(answer).is_ok())
    }

    /// Whether a safety confirmation modal is on screen right now.
    pub fn modal_visible(&self) -> bool {
        self.shared.model.lock().modal.is_some()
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
    use crate::motion::{OrbAnimator, OrbFrame, Rgb};
    use crate::widgets::{
        hit_modal, modal_layout, orb_center, ModalHit, ModalLayout, Spring, StatusPill, PILL_H,
        PILL_OPEN_H, PILL_OPEN_W, PILL_TOP, PILL_W, REST_H, REST_W,
    };
    use parking_lot::Mutex as PlMutex;
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use std::time::Instant;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F as D2D1_POINT_2F,
        D2D_RECT_F as D2D1_RECT_F,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
        ID2D1SolidColorBrush, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
        D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
        D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        DWRITE_TEXT_ALIGNMENT_CENTER,
    };
    use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient, UpdateWindow, HBRUSH};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, KillTimer,
        LoadCursorW, PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetTimer,
        SetWindowDisplayAffinity, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
        CW_USEDEFAULT, LWA_COLORKEY, MSG, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE,
        WM_DESTROY, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    /// Token colors shared with `ui/tokens.css` (Canopy / Skydive dark tokens).
    const BG_ELEVATED: &str = "#03060F";
    const BG_SURFACE: &str = "#02040A";
    const BORDER_SUBTLE: &str = "#132347";
    const BORDER_STRONG: &str = "#2F5BB7";
    const TEXT_PRIMARY: &str = "#EEF4FF";
    const TEXT_SECONDARY: &str = "#9DB4E0";
    const HOLD_AMBER: &str = "#FFBB2E";
    /// Canopy Deep for Confirm CTA so white text clears WCAG AA.
    const CONFIRM_FILL: &str = "#2563EB";

    const ORB_RADIUS: f32 = 9.0;
    const TIMER_ANIM: usize = 1;

    /// Twice the center of the primary monitor, in window pixels. The window
    /// covers all monitors, so its own center can be between two screens.
    fn island_span(window_w: f32) -> f32 {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_XVIRTUALSCREEN,
        };
        // SAFETY: reads system metrics, no preconditions.
        let origin = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        if let Some(active) = crate::monitors::active_cursor_monitor() {
            let span = crate::monitors::span_for_monitor(active.rect, origin);
            if span > 0.0 {
                return span;
            }
        }
        let primary = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let span = (primary - 2 * origin) as f32;
        if span > 0.0 {
            span
        } else {
            window_w
        }
    }

    thread_local! {
        /// Island size and the time of its last step.
        static ISLAND: std::cell::Cell<(Spring, u64)> = std::cell::Cell::new(Default::default());
    }
    const ANIM_INTERVAL_MS: u32 = 16;

    /// `WM_NCHITTEST` results (winuser.h values; spelled out to avoid type
    /// churn across windows-rs releases).
    const HT_CLIENT: isize = 1;
    const HT_TRANSPARENT: isize = -1;
    /// `WM_MOUSEACTIVATE` result: deliver the click without activating.
    const MA_NOACTIVATE: isize = 3;

    struct RenderState {
        hwnd: HWND,
        target: ID2D1HwndRenderTarget,
        format: Option<IDWriteTextFormat>,
        title: Option<IDWriteTextFormat>,
        center: Option<IDWriteTextFormat>,
        caption: Option<IDWriteTextFormat>,
    }

    thread_local! {
        static STATE: RefCell<Option<RenderState>> = const { RefCell::new(None) };
        static SHARED: RefCell<Option<Arc<OverlayShared>>> = const { RefCell::new(None) };
        static ANIM: RefCell<OrbAnimator> =
            RefCell::new(OrbAnimator::new(CompanionState::Idle, 0));
        static TIMER_ON: Cell<bool> = const { Cell::new(false) };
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
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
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
            let dwrite: Option<IDWriteFactory> =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok();
            let make_format = |size: f32, weight| -> Option<IDWriteTextFormat> {
                let f = dwrite.as_ref()?;
                f.CreateTextFormat(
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
            let title = make_format(16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let center = make_format(14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let caption = make_format(26.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            // Left, so the first words stay in place while new words arrive.
            if let Some(c) = &caption {
                let _ = c.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
            if let Some(c) = &center {
                let _ = c.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = c.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
            STATE.with(|s| {
                *s.borrow_mut() = Some(RenderState {
                    hwnd,
                    target,
                    format,
                    title,
                    center,
                    caption,
                });
            });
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
                shared.model.lock().modal = None;
            }
            STATE.with(|s| *s.borrow_mut() = None);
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
                .and_then(|shared| shared.model.lock().orb)
        });
        if let Some(state) = state {
            let now = now_ms();
            ANIM.with(|a| a.borrow_mut().set_state(state, now));
        }
    }

    fn client_size(hwnd: HWND) -> (f32, f32) {
        let mut rc = RECT::default();
        // SAFETY: rc is a valid out pointer for our window.
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        (
            (rc.right - rc.left).max(0) as f32,
            (rc.bottom - rc.top).max(0) as f32,
        )
    }

    /// Decode the signed 16-bit x/y packed into a mouse message's lParam.
    fn lparam_xy(lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xffff) as u16 as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as f32;
        (x, y)
    }

    unsafe fn client_point_from_screen(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
        let (x, y) = lparam_xy(lparam);
        let mut p = POINT {
            x: x as i32,
            y: y as i32,
        };
        let _ = ScreenToClient(hwnd, &mut p);
        (p.x as f32, p.y as f32)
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
            WM_NCHITTEST => {
                let (x, y) = client_point_from_screen(hwnd, lparam);
                let (w, _h) = client_size(hwnd);
                let hit = SHARED.with(|s| {
                    let shared = s.borrow();
                    let Some(shared) = shared.as_ref() else {
                        return HT_TRANSPARENT;
                    };
                    let mut m = shared.model.lock();
                    // While a safety modal is up the overlay swallows every
                    // click so the desktop behind it cannot be triggered.
                    if m.modal.is_some() {
                        return HT_CLIENT;
                    }
                    // Hit-test the size that is on screen, also while it peeks.
                    let peek = shared.elapsed_ms() < m.peek_until;
                    if let Some(p) = m.pill.as_mut() {
                        p.peek = peek;
                    }
                    if m.pill.as_ref().is_some_and(|p| p.hit(x, y, island_span(w))) {
                        return HT_CLIENT;
                    }
                    HT_TRANSPARENT
                });
                LRESULT(hit)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE),
            WM_LBUTTONUP => {
                let (x, y) = lparam_xy(lparam);
                let (w, h) = client_size(hwnd);
                let mut reply: Option<(Sender<bool>, bool)> = None;
                let mut changed = false;
                SHARED.with(|s| {
                    let shared = s.borrow();
                    let Some(shared) = shared.as_ref() else {
                        return;
                    };
                    let mut m = shared.model.lock();
                    if m.modal.is_some() {
                        let layout = modal_layout(w, h);
                        match hit_modal(&layout, x, y) {
                            ModalHit::Confirm => {
                                if let Some(p) = m.modal.take() {
                                    reply = Some((p.reply, true));
                                }
                                changed = true;
                            }
                            ModalHit::Cancel => {
                                if let Some(p) = m.modal.take() {
                                    reply = Some((p.reply, false));
                                }
                                changed = true;
                            }
                            ModalHit::Inside | ModalHit::Outside => {}
                        }
                    } else if m.pill.is_some() {
                        let stop_flag = m.stop_flag.clone();
                        let mut stopped = false;
                        let peek = shared.elapsed_ms() < m.peek_until;
                        if let Some(pill) = m.pill.as_mut() {
                            pill.peek = peek;
                            if pill.hit(x, y, island_span(w)) {
                                let r = pill.rect(island_span(w));
                                if let Some(flag) =
                                    stop_flag.filter(|_| x >= (r.x + r.width - 26) as f32)
                                {
                                    flag.store(true, Ordering::SeqCst);
                                    pill.state = CompanionState::Paused;
                                    pill.detail = "Stopped".into();
                                    stopped = true;
                                    changed = true;
                                } else if pill.toggle() {
                                    changed = true;
                                }
                            }
                        }
                        if stopped {
                            m.orb = Some(CompanionState::Paused);
                        }
                    }
                });
                if let Some((tx, answer)) = reply {
                    let _ = tx.send(answer);
                }
                if changed {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if TIMER_ON.with(|t| t.replace(false)) {
                    let _ = KillTimer(hwnd, TIMER_ANIM);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn d2d_color(hex: &str, alpha: f32) -> D2D1_COLOR_F {
        let h = hex.trim_start_matches('#');
        let parse = |s: &str| u8::from_str_radix(s, 16).unwrap_or(255) as f32 / 255.0;
        D2D1_COLOR_F {
            r: parse(h.get(0..2).unwrap_or("ff")),
            g: parse(h.get(2..4).unwrap_or("ff")),
            b: parse(h.get(4..6).unwrap_or("ff")),
            a: alpha,
        }
    }

    fn rgb_color(c: Rgb, alpha: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: c.r,
            g: c.g,
            b: c.b,
            a: alpha,
        }
    }

    fn color(hex: &str, alpha: f32) -> D2D1_COLOR_F {
        d2d_color(hex, alpha)
    }

    unsafe fn brush(rt: &ID2D1RenderTarget, c: D2D1_COLOR_F) -> Option<ID2D1SolidColorBrush> {
        rt.CreateSolidColorBrush(&c, None).ok()
    }

    /// A dark box with the caption, above the taskbar of the primary monitor.
    unsafe fn draw_caption(rt: &ID2D1RenderTarget, state: &RenderState, text: &str) {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        };
        const LINE_CHARS: f32 = 62.0;
        const LINE_H: f32 = 36.0;
        const MAX_LINES: usize = 3;
        let left = -GetSystemMetrics(SM_XVIRTUALSCREEN) as f32;
        let top = -GetSystemMetrics(SM_YVIRTUALSCREEN) as f32;
        let screen_w = GetSystemMetrics(SM_CXSCREEN) as f32;
        let screen_h = GetSystemMetrics(SM_CYSCREEN) as f32;
        // The end of a long text is what the user hears now.
        let chars: Vec<char> = text.chars().collect();
        let most = LINE_CHARS as usize * MAX_LINES;
        let shown: String = chars[chars.len().saturating_sub(most)..].iter().collect();
        let count = shown.chars().count() as f32;
        let lines = (count / LINE_CHARS).ceil().max(1.0);
        let w = (LINE_CHARS * 15.0 + 64.0).min(screen_w - 40.0);
        let h = lines * LINE_H + 24.0;
        let x = left + (screen_w - w) * 0.5;
        let y = top + screen_h - h - 90.0;
        let rect = D2D1_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        let round = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 16.0,
            radiusY: 16.0,
        };
        if let Some(b) = brush(rt, color(BG_ELEVATED, 1.0)) {
            rt.FillRoundedRectangle(&round, &b);
        }
        if let Some(b) = brush(rt, color("#F2F6FF", 1.0)) {
            draw_text(
                rt,
                state.caption.as_ref(),
                &shown,
                x + 28.0,
                y + 8.0,
                x + w - 28.0,
                y + h - 8.0,
                &b,
            );
        }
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
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    fn render() {
        STATE.with(|s| {
            let Ok(state_ref) = s.try_borrow() else {
                return;
            };
            let Some(state) = state_ref.as_ref() else {
                return;
            };
            let now = now_ms();
            let animate = animations_enabled();
            let (ink, orb, pill, modal, flight, ripple, bubble, has_stop, caption) =
                SHARED.with(|sh| {
                    let shared = sh.borrow();
                    let Some(shared) = shared.as_ref() else {
                        return (
                            Vec::new(),
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            false,
                            String::new(),
                        );
                    };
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
                    if m.bubble.as_ref().is_some_and(|b| b.expired(now)) {
                        m.bubble = None;
                    }
                    (
                        m.ink.clone(),
                        m.orb,
                        m.pill.clone().map(|mut p| {
                            p.peek = now < m.peek_until;
                            // A long silent step says so, and says how to stop.
                            if let Some(text) =
                                stall_text(p.state, now.saturating_sub(m.changed_at))
                            {
                                p.detail = text;
                                p.peek = true;
                            }
                            p
                        }),
                        m.modal
                            .as_ref()
                            .map(|p| (p.request.clone(), p.started, p.timeout)),
                        m.flight,
                        m.ripple,
                        m.bubble.clone(),
                        m.stop_flag.is_some(),
                        m.caption.clone(),
                    )
                });
            // SAFETY: D2D calls on this thread with the target alive.
            use windows::core::Interface;
            let Ok(rt) = state.target.cast::<ID2D1RenderTarget>() else {
                return;
            };
            let size = unsafe { rt.GetSize() };
            let (win_w, win_h) = (size.width, size.height);
            let orb_frame: Option<(CompanionState, OrbFrame)> = orb.map(|st| {
                let frame = ANIM.with(|a| a.borrow().frame(now, animate));
                (st, frame)
            });
            let drop_pose: Option<FlightPose> = flight.map(|f| f.pose(now));
            let top_w = island_span(win_w);
            let target = pill
                .as_ref()
                .map_or((REST_W, REST_H), |p| p.target_size(top_w));
            let island = ISLAND.with(|i| {
                let (mut spring, last) = i.get();
                if animate {
                    spring.step(target, now.saturating_sub(last).clamp(1, 32));
                } else {
                    spring = Spring::at(target.0, target.1);
                }
                i.set((spring, now));
                spring
            });
            unsafe {
                rt.BeginDraw();
                rt.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                }));
                for item in &ink {
                    draw_item(&rt, state, item);
                }
                if !caption.is_empty() {
                    draw_caption(&rt, state, &caption);
                }
                if let (Some(f), true) = (flight, animate) {
                    for dot in f.trail(now) {
                        if let Some(b) = brush(&rt, color("#8AB4FF", dot.alpha)) {
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D1_POINT_2F { x: dot.x, y: dot.y },
                                    radiusX: dot.diameter * 0.5,
                                    radiusY: dot.diameter * 0.5,
                                },
                                &b,
                            );
                        }
                    }
                }
                if let (Some(rip), true) = (ripple, animate) {
                    if let Some((rad, alpha)) = rip.state(now) {
                        if let Some(b) = brush(&rt, color("#8AB4FF", alpha)) {
                            rt.DrawEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D1_POINT_2F { x: rip.x, y: rip.y },
                                    radiusX: rad,
                                    radiusY: rad,
                                },
                                &b,
                                2.0,
                                None,
                            );
                        }
                    }
                }
                let mut resting_pose = None;
                if let Some(p) = &pill {
                    draw_pill(&rt, state, p, island, top_w, has_stop);
                    // Open: the moon moves left. Closed: it stays centered.
                    let open = ((island.w - PILL_W) / (PILL_OPEN_W - PILL_W)).clamp(0.0, 1.0);
                    let left = (top_w - island.w) * 0.5 + 26.0;
                    resting_pose = Some(FlightPose {
                        x: top_w * 0.5 + (left - top_w * 0.5) * open,
                        y: PILL_TOP + island.h * 0.5,
                        scale: (island.h / PILL_H).clamp(0.6, 1.1),
                        tilt_deg: 0.0,
                    });
                }
                if let Some((st, frame)) = orb_frame {
                    draw_orb(&rt, state, st, frame, drop_pose.or(resting_pose), win_w);
                    if let Some(bub) = &bubble {
                        let (ox, oy) = drop_pose
                            .map(|p| (p.x, p.y))
                            .unwrap_or_else(|| orb_center(island_span(win_w)));
                        draw_speech_bubble(&rt, state, bub, now, ox, oy, win_w);
                    }
                }
                if let Some((req, started, timeout)) = &modal {
                    draw_modal(&rt, state, req, *started, *timeout, win_w, win_h);
                }
                let _ = rt.EndDraw(None, None);
            }
            let tick = (orb.is_some() && ANIM.with(|a| a.borrow().needs_animation(now, animate)))
                || (animate && (flight.is_some() || ripple.is_some()))
                || bubble.is_some()
                || modal.is_some()
                || !island.settled(target)
                || pill.as_ref().is_some_and(|p| p.peek);
            update_timer(state.hwnd, tick);
        });
    }

    fn update_timer(hwnd: HWND, tick: bool) {
        TIMER_ON.with(|t| {
            let mut on = t.get();
            if tick && !on {
                // SAFETY: hwnd is our window on this thread.
                let id = unsafe { SetTimer(hwnd, TIMER_ANIM, ANIM_INTERVAL_MS, None) };
                if id != 0 {
                    on = true;
                }
            } else if !tick && on {
                // SAFETY: hwnd is our window on this thread.
                unsafe {
                    let _ = KillTimer(hwnd, TIMER_ANIM);
                }
                on = false;
            }
            t.set(on);
        });
    }

    unsafe fn draw_orb(
        rt: &ID2D1RenderTarget,
        _state: &RenderState,
        orb: CompanionState,
        frame: OrbFrame,
        flight_pose: Option<FlightPose>,
        win_w: f32,
    ) {
        let (cx0, cy0) = flight_pose
            .map(|p| (p.x, p.y))
            .unwrap_or_else(|| orb_center(win_w));
        let cx = cx0 + frame.offset_x;
        let cy = cy0 + frame.offset_y;
        let fscale = flight_pose.map(|p| p.scale).unwrap_or(1.0);
        let r = ORB_RADIUS * frame.radius_scale * fscale;

        // Trailing / transition shockwave ring.
        if frame.trail_alpha > 0.0 {
            if let Some(b) = brush(rt, rgb_color(frame.color, frame.trail_alpha)) {
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D1_POINT_2F { x: cx, y: cy },
                        radiusX: r + frame.trail_radius,
                        radiusY: r + frame.trail_radius,
                    },
                    &b,
                    1.5,
                    None,
                );
            }
        }
        // Soft state ring (breathing for Listening, expanding for Done/Error).
        if frame.ring_alpha > 0.0 {
            if let Some(b) = brush(rt, rgb_color(frame.color, frame.ring_alpha)) {
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D1_POINT_2F { x: cx, y: cy },
                        radiusX: r + frame.ring_radius,
                        radiusY: r + frame.ring_radius,
                    },
                    &b,
                    2.0,
                    None,
                );
            }
        }
        // Spinner arc for Thinking / Working.
        if frame.arc_alpha > 0.0 && frame.arc_sweep > 0.0 {
            if let Some(b) = brush(rt, rgb_color(frame.color, frame.arc_alpha)) {
                let ar = r + 5.0;
                let segments = 18;
                let mut prev: Option<D2D1_POINT_2F> = None;
                for i in 0..=segments {
                    let a = frame.arc_angle + frame.arc_sweep * i as f32 / segments as f32;
                    let p = D2D1_POINT_2F {
                        x: cx + ar * a.cos(),
                        y: cy + ar * a.sin(),
                    };
                    if let Some(prev) = prev {
                        rt.DrawLine(prev, p, &b, 2.5, None);
                    }
                    prev = Some(p);
                }
            }
        }
        // Blue glow, strongest while Blue Moon listens.
        let glow = if matches!(orb, CompanionState::Listening) {
            0.20
        } else {
            0.10
        };
        for (grow, alpha) in [(7.0, glow * 0.4), (4.5, glow * 0.7), (2.0, glow)] {
            if let Some(b) = brush(rt, rgb_color(frame.color, alpha)) {
                rt.FillEllipse(&disc(cx, cy, r + grow), &b);
            }
        }
        // The Moon, drawn in dots. The phase dims the dots in shadow.
        if let Some(b) = brush(rt, color(BG_ELEVATED, 1.0)) {
            rt.FillEllipse(&disc(cx, cy, r), &b);
            let shadow = moon_shadow(orb);
            for &(x, y, v, d) in crate::moon_dots::DOTS {
                b.SetColor(&dot_color(orb, v, in_shadow(x, y, shadow)));
                rt.FillEllipse(&disc(cx + r * x, cy + r * y, r * d), &b);
            }
        }
        // A thin outline in the state color.
        if let Some(b) = brush(rt, rgb_color(frame.color, 0.75)) {
            rt.DrawEllipse(&disc(cx, cy, r + 0.8), &b, 1.0, None);
        }
    }

    /// Is this dot behind the shadow disc? Coordinates are in moon radii.
    fn in_shadow(x: f32, y: f32, shift: Option<f32>) -> bool {
        shift.is_some_and(|s| (x - s).hypot(y + 0.18) < 1.0)
    }

    /// Sea dots are deep blue, highland dots near white. Error turns them rose.
    fn dot_color(state: CompanionState, v: f32, shadowed: bool) -> D2D1_COLOR_F {
        let (dark, mid, light) = match state {
            CompanionState::Error => (0xA8_3A_58, 0xFF_7A_95, 0xFF_E4_EA),
            _ => (0x2F_62_BE, 0x6F_A8_FF, 0xF6_F9_FF),
        };
        let (from, to, t) = if v < 0.55 {
            (dark, mid, v / 0.55)
        } else {
            (mid, light, (v - 0.55) / 0.45)
        };
        let mix = |shift: u32| {
            let (a, b) = ((from >> shift) & 0xFF, (to >> shift) & 0xFF);
            (a as f32 + (b as f32 - a as f32) * t) / 255.0
        };
        D2D1_COLOR_F {
            r: mix(16),
            g: mix(8),
            b: mix(0),
            a: if shadowed { 0.16 } else { 1.0 },
        }
    }

    fn disc(x: f32, y: f32, r: f32) -> D2D1_ELLIPSE {
        D2D1_ELLIPSE {
            point: D2D1_POINT_2F { x, y },
            radiusX: r,
            radiusY: r,
        }
    }

    /// How far the shadow sits from the moon center, in radii. `None` is full.
    fn moon_shadow(state: CompanionState) -> Option<f32> {
        match state {
            CompanionState::Idle => Some(0.55),
            CompanionState::Paused => Some(0.35),
            CompanionState::Thinking => Some(1.0),
            CompanionState::Working => Some(1.45),
            CompanionState::Listening | CompanionState::Done | CompanionState::Error => None,
        }
    }

    unsafe fn draw_speech_bubble(
        rt: &ID2D1RenderTarget,
        state: &RenderState,
        bubble: &SpeechBubble,
        now_ms: u64,
        ox: f32,
        oy: f32,
        win_w: f32,
    ) {
        let alpha = bubble.opacity(now_ms);
        if alpha <= 0.01 {
            return;
        }
        let shown = bubble.visible_text(now_ms);
        if shown.is_empty() {
            return;
        }
        let bw = 236.0f32;
        let bh = 68.0f32;
        let bx = if ox + 28.0 + bw > win_w - 12.0 {
            (ox - 28.0 - bw).max(12.0)
        } else {
            ox + 28.0
        };
        let by = (oy - bh * 0.5).max(12.0);
        let round = D2D1_ROUNDED_RECT {
            rect: D2D1_RECT_F {
                left: bx,
                top: by,
                right: bx + bw,
                bottom: by + bh,
            },
            radiusX: 14.0,
            radiusY: 14.0,
        };
        if let Some(b) = brush(rt, color(BG_ELEVATED, 0.96 * alpha)) {
            rt.FillRoundedRectangle(&round, &b);
        }
        if let Some(b) = brush(rt, color(BORDER_STRONG, 0.9 * alpha)) {
            rt.DrawRoundedRectangle(&round, &b, 1.0, None);
        }
        if let Some(b) = brush(rt, color(TEXT_PRIMARY, alpha)) {
            draw_text(
                rt,
                state.format.as_ref(),
                &shown,
                bx + 12.0,
                by + 8.0,
                bx + bw - 12.0,
                by + bh - 8.0,
                &b,
            );
        }
    }

    unsafe fn draw_pill(
        rt: &ID2D1RenderTarget,
        state: &RenderState,
        pill: &StatusPill,
        size: Spring,
        win_w: f32,
        has_stop: bool,
    ) {
        let (w, h) = (size.w, size.h);
        let (x, y) = ((win_w - w) * 0.5, PILL_TOP);
        let radius = (h * 0.5).min(24.0);
        let round = D2D1_ROUNDED_RECT {
            rect: D2D1_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: radius,
            radiusY: radius,
        };
        if let Some(b) = brush(rt, color(BG_ELEVATED, 1.0)) {
            rt.FillRoundedRectangle(&round, &b);
        }
        if let Some(b) = brush(rt, color(BORDER_SUBTLE, 1.0)) {
            rt.DrawRoundedRectangle(&round, &b, 1.0, None);
        }
        // Text appears when the island is wide enough to hold it.
        let roomy = w > PILL_OPEN_W * 0.8 && h > PILL_OPEN_H * 0.8;
        if pill.is_open() && roomy {
            if let Some(b) = brush(rt, color(TEXT_PRIMARY, 1.0)) {
                draw_text(
                    rt,
                    state.format.as_ref(),
                    &pill.detail,
                    x + 58.0,
                    y + 16.0,
                    x + w - 30.0,
                    y + h - 4.0,
                    &b,
                );
            }
        }
        // A small stop square while a task can be stopped.
        if has_stop && w >= PILL_W * 0.9 {
            let (sx, sy) = (x + w - 16.0, y + h * 0.5);
            if let Some(sq) = brush(rt, color(TEXT_SECONDARY, 1.0)) {
                let square = D2D1_ROUNDED_RECT {
                    rect: D2D1_RECT_F {
                        left: sx - 3.5,
                        top: sy - 3.5,
                        right: sx + 3.5,
                        bottom: sy + 3.5,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                rt.FillRoundedRectangle(&square, &sq);
            }
        }
    }

    unsafe fn draw_modal(
        rt: &ID2D1RenderTarget,
        state: &RenderState,
        req: &ModalRequest,
        started: Instant,
        timeout: Duration,
        win_w: f32,
        win_h: f32,
    ) {
        let layout: ModalLayout = modal_layout(win_w, win_h);
        let card = layout.card;
        let (x, y, w, h) = (
            card.x as f32,
            card.y as f32,
            card.width as f32,
            card.height as f32,
        );
        let round = D2D1_ROUNDED_RECT {
            rect: D2D1_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: 14.0,
            radiusY: 14.0,
        };
        if let Some(b) = brush(rt, color(BG_SURFACE, 1.0)) {
            rt.FillRoundedRectangle(&round, &b);
        }
        if let Some(b) = brush(rt, color(HOLD_AMBER, 1.0)) {
            rt.DrawRoundedRectangle(&round, &b, 1.5, None);
        }
        let pad = 20.0f32;
        // Circular Hold-Amber countdown ring on top-right of the modal header.
        let total_s = timeout.as_secs_f32().max(0.1);
        let rem_s = timeout
            .saturating_sub(started.elapsed())
            .as_secs_f32()
            .max(0.0);
        let frac = (rem_s / total_s).clamp(0.0, 1.0);
        let secs_ceil = rem_s.ceil() as u64;
        let ring_cx = x + w - pad - 14.0;
        let ring_cy = y + 28.0;
        let ring_r = 12.0;
        if let Some(track) = brush(rt, color(BORDER_SUBTLE, 1.0)) {
            rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D1_POINT_2F {
                        x: ring_cx,
                        y: ring_cy,
                    },
                    radiusX: ring_r,
                    radiusY: ring_r,
                },
                &track,
                2.4,
                None,
            );
        }
        if frac > 0.01 {
            if let Some(arc_b) = brush(rt, color(HOLD_AMBER, 1.0)) {
                let segs = 24;
                let max_i = ((segs as f32) * frac).ceil() as usize;
                let start_a = -std::f32::consts::FRAC_PI_2;
                let mut prev: Option<D2D1_POINT_2F> = None;
                for i in 0..=max_i.min(segs) {
                    let a = start_a + std::f32::consts::TAU * (i as f32 / segs as f32);
                    let pt = D2D1_POINT_2F {
                        x: ring_cx + ring_r * a.cos(),
                        y: ring_cy + ring_r * a.sin(),
                    };
                    if let Some(p0) = prev {
                        rt.DrawLine(p0, pt, &arc_b, 2.4, None);
                    }
                    prev = Some(pt);
                }
            }
        }
        if let Some(b) = brush(rt, color(TEXT_PRIMARY, 1.0)) {
            draw_text(
                rt,
                state.center.as_ref(),
                &secs_ceil.to_string(),
                ring_cx - 12.0,
                ring_cy - 12.0,
                ring_cx + 12.0,
                ring_cy + 12.0,
                &b,
            );
            draw_text(
                rt,
                state.title.as_ref(),
                &req.title,
                x + pad,
                y + 16.0,
                x + w - pad - 36.0,
                y + 40.0,
                &b,
            );
        }
        if let Some(b) = brush(rt, color(TEXT_PRIMARY, 1.0)) {
            draw_text(
                rt,
                state.format.as_ref(),
                &req.command,
                x + pad,
                y + 46.0,
                x + w - pad,
                y + 100.0,
                &b,
            );
        }
        if let Some(b) = brush(rt, color(TEXT_SECONDARY, 1.0)) {
            draw_text(
                rt,
                state.format.as_ref(),
                &req.reason,
                x + pad,
                y + 102.0,
                x + w - pad,
                y + 172.0,
                &b,
            );
        }
        draw_button(
            rt,
            state,
            &layout.cancel,
            &req.cancel_label,
            BORDER_SUBTLE,
            BORDER_STRONG,
            TEXT_PRIMARY,
        );
        draw_button(
            rt,
            state,
            &layout.confirm,
            &req.confirm_label,
            CONFIRM_FILL,
            CONFIRM_FILL,
            "#ffffff",
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_button(
        rt: &ID2D1RenderTarget,
        state: &RenderState,
        rect: &bluemoon_core::types::Rect,
        label: &str,
        fill: &str,
        border: &str,
        text_color: &str,
    ) {
        let (x, y) = (rect.x as f32, rect.y as f32);
        let (w, h) = (rect.width as f32, rect.height as f32);
        let round = D2D1_ROUNDED_RECT {
            rect: D2D1_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: 8.0,
            radiusY: 8.0,
        };
        if let Some(b) = brush(rt, color(fill, 1.0)) {
            rt.FillRoundedRectangle(&round, &b);
        }
        if let Some(b) = brush(rt, color(border, 1.0)) {
            rt.DrawRoundedRectangle(&round, &b, 1.0, None);
        }
        if let Some(b) = brush(rt, color(text_color, 1.0)) {
            draw_text(
                rt,
                state.center.as_ref(),
                label,
                x + 4.0,
                y,
                x + w - 4.0,
                y + h,
                &b,
            );
        }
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

    // Keep imports used across cfg/feature permutations.
    const _: Option<PCWSTR> = None;
    const _: i32 = CW_USEDEFAULT;
    const _: Option<HBRUSH> = None;
    const _: Option<PlMutex<()>> = None;

    #[cfg(test)]
    mod moon_tests {
        use super::*;

        fn lit(state: CompanionState) -> usize {
            let shift = moon_shadow(state);
            crate::moon_dots::DOTS
                .iter()
                .filter(|(x, y, ..)| !in_shadow(*x, *y, shift))
                .count()
        }

        #[test]
        fn phases_light_a_different_part_of_the_dot_moon() {
            let full = crate::moon_dots::DOTS.len();
            assert_eq!(lit(CompanionState::Listening), full);
            let rest = lit(CompanionState::Idle);
            let thinking = lit(CompanionState::Thinking);
            let working = lit(CompanionState::Working);
            assert!(rest > 0 && rest < thinking && thinking < working && working < full);
        }
    }
}

#[cfg(windows)]
use win::window_thread;

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::widgets::{center_of, modal_layout, orb_center, ModalRequest};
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

    fn post_click(overlay: &super::Overlay, x: f32, y: f32) {
        let raw = overlay.shared.hwnd.load(Ordering::SeqCst);
        assert!(raw != 0, "overlay window must exist");
        // SAFETY: posting a mouse message to our own overlay window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                HWND(raw as *mut core::ffi::c_void),
                windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
                WPARAM(0),
                lparam(x, y),
            );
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

    #[test]
    fn pill_click_toggles_detail_in_the_real_window() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        overlay.set_pill(CompanionState::Working, "Reading the screen");
        std::thread::sleep(Duration::from_millis(200));
        let vd = bluemoon_core::coord::VirtualDesktop::current();
        let w = vd.width as f32;
        let p = {
            let mut m = overlay.shared.model.lock();
            let pill = m.pill.as_mut().unwrap();
            let r = pill.rect(w);
            let (cx, cy) = center_of(&r);
            (cx, cy)
        };
        assert!(!overlay.pill_expanded());
        post_click(&overlay, p.0, p.1);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !overlay.pill_expanded() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            overlay.pill_expanded(),
            "clicking the pill expands its detail"
        );
        post_click(&overlay, p.0, p.1);
        let deadline = Instant::now() + Duration::from_secs(2);
        while overlay.pill_expanded() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!overlay.pill_expanded(), "clicking again collapses it");
    }

    #[test]
    fn modal_confirm_and_cancel_clicks_are_honoured() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        let vd = bluemoon_core::coord::VirtualDesktop::current();
        let (w, h) = (vd.width as f32, vd.height as f32);

        // Confirm click.
        let answer = std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                overlay.ask_modal(
                    ModalRequest::new("format disk", "irreversible"),
                    Duration::from_secs(5),
                )
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            while !overlay.modal_visible() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(15));
            }
            assert!(overlay.modal_visible(), "modal becomes visible");
            std::thread::sleep(Duration::from_millis(60));
            let layout = modal_layout(w, h);
            let (cx, cy) = center_of(&layout.confirm);
            post_click(&overlay, cx, cy);
            handle.join().unwrap()
        });
        assert!(answer, "explicit Confirm click answers true");
        assert!(!overlay.modal_visible(), "modal closes after answering");

        // Cancel click.
        let answer = std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                overlay.ask_modal(
                    ModalRequest::new("delete folder", "cannot be undone"),
                    Duration::from_secs(5),
                )
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            while !overlay.modal_visible() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(15));
            }
            std::thread::sleep(Duration::from_millis(60));
            let layout = modal_layout(w, h);
            let (cx, cy) = center_of(&layout.cancel);
            post_click(&overlay, cx, cy);
            handle.join().unwrap()
        });
        assert!(!answer, "Cancel click answers false");
        assert!(!overlay.modal_visible());
    }

    #[test]
    fn modal_times_out_fail_closed_and_ignores_clicks_inside_the_card() {
        let _guard = lock();
        let overlay = super::Overlay::start().expect("overlay window");
        let vd = bluemoon_core::coord::VirtualDesktop::current();
        let (w, h) = (vd.width as f32, vd.height as f32);
        let layout = modal_layout(w, h);
        let inside = (layout.card.x as f32 + 30.0, layout.card.y as f32 + 30.0);
        let answer = std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                overlay.ask_modal(
                    ModalRequest::new("rm -rf build", "recursive delete"),
                    Duration::from_millis(350),
                )
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            while !overlay.modal_visible() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(15));
            }
            std::thread::sleep(Duration::from_millis(40));
            post_click(&overlay, inside.0, inside.1);
            handle.join().unwrap()
        });
        assert!(!answer, "timeout defaults to no");
        assert!(!overlay.modal_visible(), "timed-out modal is cleared");

        // Orb geometry and animation smoke check on the live window.
        overlay.set_orb(CompanionState::Thinking);
        let (ox, oy) = orb_center(w);
        assert!(ox > 0.0 && oy > 0.0);
        std::thread::sleep(Duration::from_millis(80));
        drop(overlay);
    }
}
