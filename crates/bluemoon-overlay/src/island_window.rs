//! The window of the island: as small as the island, with real transparency,
//! so its round edges are smooth. It takes no mouse and no keyboard input.

use crate::paint::{alpha_target, start_frame};
use windows::core::{w, Interface, Result};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::{ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, UpdateLayeredWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_SHOWNOACTIVATE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WM_NCHITTEST, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

pub(crate) struct IslandWindow {
    pub hwnd: HWND,
    target: ID2D1DCRenderTarget,
    dc: HDC,
    bitmap: HBITMAP,
    size: (i32, i32),
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        // HTTRANSPARENT: the mouse goes to the window below.
        return LRESULT(-1);
    }
    DefWindowProcW(hwnd, msg, w, l)
}

impl IslandWindow {
    pub(crate) unsafe fn new(factory: &ID2D1Factory, instance: HINSTANCE) -> Result<Self> {
        let class = w!("BlueMoonIsland");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc); // already registered is fine
        let target = factory.CreateDCRenderTarget(&alpha_target(96.0))?;
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Blue Moon island"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            instance,
            None,
        )?;
        // Never in our own screenshots.
        // Screenshots and demo videos set BLUEMOON_SHOW_IN_CAPTURE=1.
        if std::env::var_os("BLUEMOON_SHOW_IN_CAPTURE").is_none() {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(Self {
            hwnd,
            target,
            dc: CreateCompatibleDC(None),
            bitmap: HBITMAP::default(),
            size: (0, 0),
        })
    }

    /// Put it above all other windows again, without the focus.
    pub(crate) unsafe fn raise(&self) {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
    }

    /// A bitmap of `size` pixels, kept until the size changes.
    unsafe fn resize(&mut self, size: (i32, i32)) -> Result<()> {
        if size == self.size {
            return Ok(());
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                // Negative: the first row is the top row.
                biHeight: -size.1,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(self.dc, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        SelectObject(self.dc, bitmap);
        if !self.bitmap.is_invalid() {
            let _ = DeleteObject(self.bitmap);
        }
        (self.bitmap, self.size) = (bitmap, size);
        Ok(())
    }

    /// Draw a new picture and put it at `at`, in screen pixels.
    pub(crate) unsafe fn present(
        &mut self,
        at: (i32, i32),
        size: (i32, i32),
        dpi: f32,
        draw: impl FnOnce(&ID2D1RenderTarget),
    ) -> Result<()> {
        let size = (size.0.max(1), size.1.max(1));
        self.resize(size)?;
        let all = RECT {
            left: 0,
            top: 0,
            right: size.0,
            bottom: size.1,
        };
        self.target.BindDC(self.dc, &all)?;
        let rt: ID2D1RenderTarget = self.target.cast()?;
        rt.SetDpi(dpi, dpi);
        start_frame(&rt, Default::default());
        draw(&rt);
        rt.EndDraw(None, None)?;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        UpdateLayeredWindow(
            self.hwnd,
            None,
            Some(&POINT { x: at.0, y: at.1 }),
            Some(&SIZE {
                cx: size.0,
                cy: size.1,
            }),
            self.dc,
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }
}

impl Drop for IslandWindow {
    fn drop(&mut self) {
        // SAFETY: our own window, device context and bitmap.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
            }
        }
    }
}
