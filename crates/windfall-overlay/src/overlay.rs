//! The overlay window: a click-through, topmost, capture-excluded Win32
//! window painted with Direct2D.
//!
//! - Ex style `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST |
//!   WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`: never takes focus, never blocks a
//!   click, always on top.
//! - Transparency: a layered window with a black color key; D2D clears to
//!   black and draws only the ink.
//! - `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`: Windfall's own
//!   drawings can never appear in its own screenshots (no feedback loop).
//!
//! The window, the D2D target and the message pump live on one dedicated
//! thread; callers only send ink through a mutex and wake it with a message.

use crate::ink::InkItem;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;

/// The overlay handle.
pub struct Overlay {
    hwnd: Arc<AtomicIsize>,
    ink: Arc<Mutex<Vec<InkItem>>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Overlay {
    /// Create and show the overlay (or fail with a plain message).
    pub fn start() -> Result<Self, String> {
        let ink = Arc::new(Mutex::new(Vec::new()));
        let hwnd = Arc::new(AtomicIsize::new(0));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let ink_thread = ink.clone();
        let hwnd_thread = hwnd.clone();
        let join = std::thread::Builder::new()
            .name("windfall-overlay".into())
            .spawn(move || window_thread(ink_thread, hwnd_thread, ready_tx))
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(Self {
                hwnd,
                ink,
                join: Some(join),
            }),
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => Err("overlay did not start within 10 s".into()),
        }
    }

    /// Replace the companion orb with `state` (top-right corner of the desktop).
    /// The overlay shows the state color and its one-word label.
    pub fn set_orb(&self, state: crate::ink::CompanionState) {
        let vd = windfall_core::coord::VirtualDesktop::current();
        let mut ink = self.ink.lock();
        ink.retain(|i| !matches!(i, InkItem::Orb { .. }));
        ink.push(InkItem::Orb {
            x: f64::from(vd.origin.x + vd.width - 80),
            y: f64::from(vd.origin.y + 80),
            r: 10.0,
            state,
        });
        drop(ink);
        self.wake();
    }

    /// Replace what is drawn.
    pub fn set_ink(&self, items: Vec<InkItem>) {
        *self.ink.lock() = items;
        self.wake();
    }

    /// Add one item.
    pub fn add_ink(&self, item: InkItem) {
        self.ink.lock().push(item);
        self.wake();
    }

    /// Erase everything.
    pub fn clear(&self) {
        self.ink.lock().clear();
        self.wake();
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

    /// Close the window and join its thread.
    pub fn stop(&mut self) {
        let hwnd = self.hwnd.swap(0, Ordering::SeqCst);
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

/// Private message: ink changed.
const WM_WINDFALL_INK: u32 = 0x8001;

#[cfg(windows)]
mod win {
    use super::*;
    use parking_lot::Mutex as PlMutex;
    use std::cell::RefCell;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F as D2D1_POINT_2F,
        D2D_RECT_F as D2D1_RECT_F,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ELLIPSE,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
        D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
        DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    };
    use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow, HBRUSH};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, LoadCursorW,
        PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetWindowDisplayAffinity,
        ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, LWA_COLORKEY, MSG,
        SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_PAINT, WNDCLASSW,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        WS_POPUP,
    };

    struct RenderState {
        target: ID2D1HwndRenderTarget,
        format: Option<IDWriteTextFormat>,
    }

    thread_local! {
        static STATE: RefCell<Option<RenderState>> = const { RefCell::new(None) };
    }

    pub(super) fn window_thread(
        ink: Arc<PlMutex<Vec<InkItem>>>,
        hwnd_slot: Arc<AtomicIsize>,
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
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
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

            // Black is transparent.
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
            let format = dwrite.as_ref().and_then(|f| {
                f.CreateTextFormat(
                    &HSTRING::from("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    15.0,
                    &HSTRING::from("en-us"),
                )
                .ok()
            });
            STATE.with(|s| {
                *s.borrow_mut() = Some(RenderState { target, format });
            });

            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(hwnd);
            hwnd_slot.store(hwnd.0 as isize, Ordering::SeqCst);
            let _ = ready.send(Ok(()));
            INK.with(|i| *i.borrow_mut() = Some(ink));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    thread_local! {
        static INK: RefCell<Option<Arc<PlMutex<Vec<InkItem>>>>> = const { RefCell::new(None) };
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
                let _ = InvalidateRect(hwnd, None, false);
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn color(hex: &str, alpha: f32) -> D2D1_COLOR_F {
        let h = hex.trim_start_matches('#');
        let parse = |s: &str| u8::from_str_radix(s, 16).unwrap_or(255) as f32 / 255.0;
        D2D1_COLOR_F {
            r: parse(h.get(0..2).unwrap_or("ff")),
            g: parse(h.get(2..4).unwrap_or("ff")),
            b: parse(h.get(4..6).unwrap_or("ff")),
            a: alpha,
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
            let items: Vec<InkItem> = INK.with(|i| {
                i.borrow()
                    .as_ref()
                    .map(|m| m.lock().clone())
                    .unwrap_or_default()
            });
            // SAFETY: D2D calls on this thread with the target alive.
            // Drawing methods live on the base render target; the
            // HWND target only adds resize/present.
            use windows::core::Interface;
            let Ok(rt) = state.target.cast::<ID2D1RenderTarget>() else {
                return;
            };
            unsafe {
                rt.BeginDraw();
                rt.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                }));
                for item in &items {
                    draw_item(&rt, state, item);
                }
                let _ = rt.EndDraw(None, None);
            }
        });
    }

    unsafe fn draw_item(rt: &ID2D1RenderTarget, state: &RenderState, item: &InkItem) {
        let stroke = 3.0f32;
        match item {
            InkItem::Circle { x, y, r, color: c } => {
                if let Ok(brush) = rt.CreateSolidColorBrush(&color(c, 1.0) as *const _, None) {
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
                if let Ok(brush) = rt.CreateSolidColorBrush(&color(c, 1.0) as *const _, None) {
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
                if let Ok(brush) = rt.CreateSolidColorBrush(&color(c, 1.0) as *const _, None) {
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
                if let (Some(format), Ok(brush)) = (
                    &state.format,
                    rt.CreateSolidColorBrush(&color(c, 1.0) as *const _, None),
                ) {
                    let rect = D2D1_RECT_F {
                        left: *x as f32,
                        top: *y as f32,
                        right: *x as f32 + 400.0,
                        bottom: *y as f32 + 40.0,
                    };
                    let wide: Vec<u16> = text.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        format,
                        &rect,
                        &brush,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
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
                if let Ok(brush) = rt.CreateSolidColorBrush(&color(orb.color(), 1.0) as *const _, None) {
                    rt.FillEllipse(&disc, &brush);
                }
                // A soft ring only when Windows allows animations.
                if animations_enabled() {
                    if let Ok(brush) = rt.CreateSolidColorBrush(&color(orb.color(), 0.4) as *const _, None) {
                        let ring = D2D1_ELLIPSE {
                            point: disc.point,
                            radiusX: (*r + 5.0) as f32,
                            radiusY: (*r + 5.0) as f32,
                        };
                        rt.DrawEllipse(&ring, &brush, 2.0, None);
                    }
                }
                // The one-word state label under the orb.
                if let Some(format) = &state.format {
                    if let Ok(brush) = rt.CreateSolidColorBrush(&color(orb.color(), 1.0) as *const _, None) {
                        let rect = D2D1_RECT_F {
                            left: (*x - 40.0) as f32,
                            top: (*y + *r + 6.0) as f32,
                            right: (*x + 40.0) as f32,
                            bottom: (*y + *r + 26.0) as f32,
                        };
                        let wide: Vec<u16> = orb.label().encode_utf16().collect();
                        rt.DrawText(
                            &wide,
                            format,
                            &rect,
                            &brush,
                            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
        }
    }

    // Keep PCWSTR imported for the class name type.
    const _: Option<PCWSTR> = None;
    const _: i32 = CW_USEDEFAULT;
    const _: Option<HBRUSH> = None;
}

#[cfg(windows)]
use win::window_thread;

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn overlay_shows_ink_and_clears() {
        let overlay = super::Overlay::start().expect("overlay window");
        overlay.set_ink(vec![crate::ink::InkItem::Circle {
            x: 300.0,
            y: 300.0,
            r: 40.0,
            color: "#4285ff".into(),
        }]);
        // The companion orb draws the same way (disc + label).
        overlay.set_orb(crate::ink::CompanionState::Working);
        std::thread::sleep(std::time::Duration::from_millis(250));
        overlay.set_orb(crate::ink::CompanionState::Done);
        std::thread::sleep(std::time::Duration::from_millis(150));
        overlay.clear();
        // Dropping the overlay must close the window and join the thread.
        drop(overlay);
    }
}
