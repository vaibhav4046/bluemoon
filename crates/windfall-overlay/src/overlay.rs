//! The overlay window: a click-through, topmost, capture-excluded Win32
//! window painted with Direct2D.
//!
//! - Ex style `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
//!   WS_EX_NOACTIVATE` plus a black color key: transparent pixels and every
//!   non-widget pixel pass clicks through (`WM_NCHITTEST` returns
//!   `HTTRANSPARENT`), so only the status pill and the safety modal are
//!   interactive.
//! - `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`: Windfall's own
//!   drawings can never appear in its own screenshots (no feedback loop).
//! - The companion orb animates with `OrbAnimator` driven by a 16 ms timer
//!   that is killed as soon as the state settles (idle = no ticking).
//! - The window, the D2D target and the message pump live on one dedicated
//!   thread; callers send ink/state through a shared model and wake it with a
//!   message.

use crate::ink::{CompanionState, InkItem};
use crate::widgets::{ModalRequest, StatusPill};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

/// The overlay handle.
pub struct Overlay {
    shared: Arc<OverlayShared>,
    join: Option<std::thread::JoinHandle<()>>,
}

struct Model {
    ink: Vec<InkItem>,
    orb: Option<CompanionState>,
    pill: Option<StatusPill>,
    modal: Option<PendingModal>,
}

struct PendingModal {
    id: u64,
    request: ModalRequest,
    reply: Sender<bool>,
}

struct OverlayShared {
    hwnd: AtomicIsize,
    model: Mutex<Model>,
    next_modal_id: AtomicU64,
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
            }),
            next_modal_id: AtomicU64::new(0),
        }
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
                WM_WINDFALL_INK,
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
            .name("windfall-overlay".into())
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
const WM_WINDFALL_INK: u32 = 0x8001;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::motion::{OrbAnimator, OrbFrame, Rgb};
    use crate::widgets::{
        hit_modal, modal_layout, orb_center, ModalHit, ModalLayout, StatusPill,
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
        D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
        D2D1_RENDER_TARGET_TYPE_DEFAULT,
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
        LoadCursorW, PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, ShowWindow,
        TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, LWA_COLORKEY, MSG,
        SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP,
        WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    /// Token colors shared with `ui/tokens.css`.
    const BG_ELEVATED: &str = "#1a1f2b";
    const BG_SURFACE: &str = "#12161f";
    const BORDER_SUBTLE: &str = "#262c3a";
    const BORDER_STRONG: &str = "#5d6880";
    const TEXT_PRIMARY: &str = "#e8ecf4";
    const TEXT_SECONDARY: &str = "#a9b3c6";
    const DANGER: &str = "#ef4444";
    /// Darker red for the confirm button so white text clears WCAG AA.
    const CONFIRM_FILL: &str = "#b42318";

    const ORB_RADIUS: f32 = 10.0;
    const TIMER_ANIM: usize = 1;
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
    }

    thread_local! {
        static STATE: RefCell<Option<RenderState>> = const { RefCell::new(None) };
        static SHARED: RefCell<Option<Arc<OverlayShared>>> = const { RefCell::new(None) };
        static ANIM: RefCell<OrbAnimator> =
            RefCell::new(OrbAnimator::new(CompanionState::Idle, 0));
        static START: RefCell<Option<Instant>> = const { RefCell::new(None) };
        static TIMER_ON: Cell<bool> = const { Cell::new(false) };
    }

    fn now_ms() -> u64 {
        START.with(|s| {
            s.borrow()
                .map(|t: Instant| t.elapsed().as_millis() as u64)
                .unwrap_or(0)
        })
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
            let class_name = w!("WindfallOverlay");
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

            let vd = windfall_core::coord::VirtualDesktop::current();
            let hwnd = match CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("Windfall overlay"),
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
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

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
                });
            });
            SHARED.with(|s| *s.borrow_mut() = Some(shared.clone()));
            START.with(|s| *s.borrow_mut() = Some(Instant::now()));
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
            m if m == WM_WINDFALL_INK => {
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
                    let m = shared.model.lock();
                    // While a safety modal is up the overlay swallows every
                    // click so the desktop behind it cannot be triggered.
                    if m.modal.is_some() {
                        return HT_CLIENT;
                    }
                    if m.pill.as_ref().is_some_and(|p| p.hit(x, y, w)) {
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
                    } else if let Some(pill) = m.pill.as_mut() {
                        if pill.hit(x, y, w) && pill.toggle() {
                            changed = true;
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

    unsafe fn brush(
        rt: &ID2D1RenderTarget,
        c: D2D1_COLOR_F,
    ) -> Option<ID2D1SolidColorBrush> {
        rt.CreateSolidColorBrush(&c, None).ok()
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
            let (ink, orb, pill, modal) = SHARED.with(|sh| {
                let shared = sh.borrow();
                let Some(shared) = shared.as_ref() else {
                    return (Vec::new(), None, None, None);
                };
                let m = shared.model.lock();
                (
                    m.ink.clone(),
                    m.orb,
                    m.pill.clone(),
                    m.modal.as_ref().map(|p| p.request.clone()),
                )
            });
            // SAFETY: D2D calls on this thread with the target alive.
            use windows::core::Interface;
            let Ok(rt) = state.target.cast::<ID2D1RenderTarget>() else {
                return;
            };
            let size = unsafe { rt.GetSize() };
            let (win_w, win_h) = (size.width, size.height);
            let animate = animations_enabled();
            let now = now_ms();
            let orb_frame: Option<(CompanionState, OrbFrame)> = orb.map(|st| {
                let frame = ANIM.with(|a| a.borrow().frame(now, animate));
                (st, frame)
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
                if let Some((st, frame)) = orb_frame {
                    draw_orb(&rt, state, st, frame, win_w);
                }
                if let Some(p) = &pill {
                    draw_pill(&rt, state, p, win_w);
                }
                if let Some(req) = &modal {
                    draw_modal(&rt, state, req, win_w, win_h);
                }
                let _ = rt.EndDraw(None, None);
            }
            let tick = orb.is_some() && ANIM.with(|a| a.borrow().needs_animation(now, animate));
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
        state: &RenderState,
        orb: CompanionState,
        frame: OrbFrame,
        win_w: f32,
    ) {
        let (cx0, cy0) = orb_center(win_w);
        let cx = cx0 + frame.offset_x;
        let cy = cy0 + frame.offset_y;
        let r = ORB_RADIUS * frame.radius_scale;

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
                let ar = r + 10.0;
                let segments = 18;
                let mut prev: Option<D2D1_POINT_2F> = None;
                for i in 0..=segments {
                    let a = frame.arc_angle
                        + frame.arc_sweep * i as f32 / segments as f32;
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
        // Disc.
        if let Some(b) = brush(rt, rgb_color(frame.color, 1.0)) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D1_POINT_2F { x: cx, y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &b,
            );
        }
        // The one-word state label under the orb.
        if let Some(b) = brush(rt, color(orb.color(), 1.0)) {
            draw_text(
                rt,
                state.center.as_ref(),
                orb.label(),
                cx - 60.0,
                cy + ORB_RADIUS + 8.0,
                cx + 60.0,
                cy + ORB_RADIUS + 30.0,
                &b,
            );
        }
    }

    unsafe fn draw_pill(
        rt: &ID2D1RenderTarget,
        state: &RenderState,
        pill: &StatusPill,
        win_w: f32,
    ) {
        let r = pill.rect(win_w);
        let (x, y) = (r.x as f32, r.y as f32);
        let (w, h) = (r.width as f32, r.height as f32);
        let round = D2D1_ROUNDED_RECT {
            rect: D2D1_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            radiusX: 12.0,
            radiusY: 12.0,
        };
        if let Some(b) = brush(rt, color(BG_ELEVATED, 1.0)) {
            rt.FillRoundedRectangle(&round, &b);
        }
        if let Some(b) = brush(rt, color(BORDER_SUBTLE, 1.0)) {
            rt.DrawRoundedRectangle(&round, &b, 1.0, None);
        }
        // State dot.
        if let Some(b) = brush(rt, color(pill.state.color(), 1.0)) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D1_POINT_2F { x: x + 18.0, y: y + 22.0 },
                    radiusX: 5.0,
                    radiusY: 5.0,
                },
                &b,
            );
        }
        // Headline (the state's one-word label).
        if let Some(b) = brush(rt, color(TEXT_PRIMARY, 1.0)) {
            draw_text(
                rt,
                state.title.as_ref(),
                pill.title(),
                x + 32.0,
                y + 11.0,
                x + w - 30.0,
                y + 35.0,
                &b,
            );
        }
        // Expanded detail line(s).
        if pill.expanded && pill.has_detail() {
            if let Some(b) = brush(rt, color(TEXT_SECONDARY, 1.0)) {
                draw_text(
                    rt,
                    state.format.as_ref(),
                    &pill.detail,
                    x + 16.0,
                    y + 42.0,
                    x + w - 14.0,
                    y + h - 6.0,
                    &b,
                );
            }
        }
        // Chevron hint when there is a detail to reveal.
        if pill.has_detail() {
            if let Some(b) = brush(rt, color(TEXT_SECONDARY, 1.0)) {
                let cx = x + w - 20.0;
                let cy = y + 22.0;
                let dir = if pill.expanded { 3.0 } else { -3.0 };
                let p1 = D2D1_POINT_2F { x: cx - 4.5, y: cy - dir };
                let p2 = D2D1_POINT_2F { x: cx, y: cy + dir };
                let p3 = D2D1_POINT_2F { x: cx + 4.5, y: cy - dir };
                rt.DrawLine(p1, p2, &b, 1.6, None);
                rt.DrawLine(p2, p3, &b, 1.6, None);
            }
        }
    }

    unsafe fn draw_modal(
        rt: &ID2D1RenderTarget,
        state: &RenderState,
        req: &ModalRequest,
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
        if let Some(b) = brush(rt, color(DANGER, 1.0)) {
            rt.DrawRoundedRectangle(&round, &b, 1.5, None);
        }
        let pad = 20.0f32;
        if let Some(b) = brush(rt, color(TEXT_PRIMARY, 1.0)) {
            draw_text(
                rt,
                state.title.as_ref(),
                &req.title,
                x + pad,
                y + 16.0,
                x + w - pad,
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
            DANGER,
            "#ffffff",
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_button(
        rt: &ID2D1RenderTarget,
        state: &RenderState,
        rect: &windfall_core::types::Rect,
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
            InkItem::Highlight { rect, color: c } => {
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
        let vd = windfall_core::coord::VirtualDesktop::current();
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
        assert!(overlay.pill_expanded(), "clicking the pill expands its detail");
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
        let vd = windfall_core::coord::VirtualDesktop::current();
        let (w, h) = (vd.width as f32, vd.height as f32);

        // Confirm click.
        let answer = std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                overlay.ask_modal(ModalRequest::new("format disk", "irreversible"), Duration::from_secs(5))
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
                overlay.ask_modal(ModalRequest::new("delete folder", "cannot be undone"), Duration::from_secs(5))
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
        let vd = windfall_core::coord::VirtualDesktop::current();
        let (w, h) = (vd.width as f32, vd.height as f32);
        let layout = modal_layout(w, h);
        let inside = (layout.card.x as f32 + 30.0, layout.card.y as f32 + 30.0);
        let answer = std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                overlay.ask_modal(ModalRequest::new("rm -rf build", "recursive delete"), Duration::from_millis(350))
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
