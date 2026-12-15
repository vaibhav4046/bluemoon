//! Coordinate math: the virtual desktop, per-monitor DPI, and the three
//! spaces a computer-use agent juggles every step.
//!
//! 1. **Model space** - what the planner writes. Either screenshot pixels or a
//!    normalized 0..1000 grid (many VLMs are trained on the grid).
//! 2. **Frame space** - the downscaled JPEG actually sent, in pixels.
//! 3. **Virtual-desktop space** - physical pixels across every monitor, with
//!    negative origins when a monitor sits left of or above the primary one.
//!
//! Every conversion here is a pure function so it is tested without a desktop.

use crate::types::{Point, Rect};
use serde::{Deserialize, Serialize};

/// The bounding box of all monitors, in physical pixels (Windows virtual screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDesktop {
    pub origin: PointI,
    pub width: i32,
    pub height: i32,
}

/// Integer point used by the OS APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PointI {
    pub x: i32,
    pub y: i32,
}

impl PointI {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

impl VirtualDesktop {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            origin: PointI::new(x, y),
            width,
            height,
        }
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.origin.x, self.origin.y, self.width, self.height)
    }

    /// The real virtual desktop of this machine (Windows) or a 1920x1080
    /// single-monitor stand-in elsewhere.
    pub fn current() -> Self {
        #[cfg(windows)]
        {
            use windows::Win32::UI::WindowsAndMessaging::{
                GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                SM_YVIRTUALSCREEN,
            };
            // SAFETY: GetSystemMetrics is thread-safe and takes no pointers.
            unsafe {
                Self::new(
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                )
            }
        }
        #[cfg(not(windows))]
        {
            Self::new(0, 0, 1920, 1080)
        }
    }

    pub fn contains(&self, p: Point) -> bool {
        self.rect().contains(p)
    }
}

/// Opt this process into per-monitor DPI awareness v2. Must run before any
/// window exists; otherwise Windows silently lies about pixel sizes at
/// non-100% scaling. Safe to call more than once.
pub fn init_dpi_awareness() {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::E_ACCESSDENIED;
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        // SAFETY: no pointers involved; failure just means a previous call
        // (or a manifest) already set a mode, which is fine.
        let r =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if let Err(e) = r {
            if e.code() != E_ACCESSDENIED {
                tracing::warn!("per-monitor DPI awareness v2 not set: {e}");
            }
        }
    }
}

/// Scale a model-space point on the normalized 0..1000 grid to frame pixels.
pub fn normalized_to_frame(p: Point, frame_w: u32, frame_h: u32) -> Point {
    Point::new(
        (p.x / 1000.0) * f64::from(frame_w),
        (p.y / 1000.0) * f64::from(frame_h),
    )
}

/// The inverse: frame pixels to the 0..1000 grid.
pub fn frame_to_normalized(p: Point, frame_w: u32, frame_h: u32) -> Point {
    if frame_w == 0 || frame_h == 0 {
        return Point::new(0.0, 0.0);
    }
    Point::new(
        p.x / f64::from(frame_w) * 1000.0,
        p.y / f64::from(frame_h) * 1000.0,
    )
}

/// Map a point in the (possibly downscaled) frame back to physical desktop
/// coordinates. `captured` is the desktop region the frame shows; `scale` is
/// physical pixels per frame pixel (e.g. frame downscaled 2x => 2.0).
pub fn frame_to_desktop(p: Point, captured: Rect, scale: f64) -> Point {
    Point::new(
        f64::from(captured.x) + p.x * scale,
        f64::from(captured.y) + p.y * scale,
    )
}

/// The inverse of [`frame_to_desktop`].
pub fn desktop_to_frame(p: Point, captured: Rect, scale: f64) -> Point {
    if scale <= 0.0 {
        return Point::new(0.0, 0.0);
    }
    Point::new(
        (p.x - f64::from(captured.x)) / scale,
        (p.y - f64::from(captured.y)) / scale,
    )
}

/// Clamp a desktop point into the virtual desktop (defensive: models can emit
/// points outside the screen).
pub fn clamp_to_desktop(p: Point, desktop: VirtualDesktop) -> Point {
    Point::new(
        p.x.clamp(
            f64::from(desktop.origin.x),
            f64::from(desktop.origin.x + desktop.width - 1),
        ),
        p.y.clamp(
            f64::from(desktop.origin.y),
            f64::from(desktop.origin.y + desktop.height - 1),
        ),
    )
}

/// Downscale dimensions preserving aspect ratio so the longest edge is at
/// most `max_edge`.
pub fn fit_longest_edge(w: u32, h: u32, max_edge: u32) -> (u32, u32) {
    let longest = w.max(h);
    if longest == 0 || longest <= max_edge {
        return (w.max(1), h.max(1));
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    (
        ((f64::from(w) * scale).round() as u32).max(1),
        ((f64::from(h) * scale).round() as u32).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_grid_roundtrip() {
        let p = Point::new(500.0, 250.0);
        let f = normalized_to_frame(p, 1000, 500);
        assert_eq!(f, Point::new(500.0, 125.0));
        let back = frame_to_normalized(f, 1000, 500);
        assert!((back.x - 500.0).abs() < 1e-9 && (back.y - 250.0).abs() < 1e-9);
    }

    #[test]
    fn frame_to_desktop_handles_negative_monitor_origin() {
        // A monitor left of the primary one: the virtual desktop starts at -1920.
        let captured = Rect::new(-1920, 0, 1920, 1080);
        let p = frame_to_desktop(Point::new(100.0, 50.0), captured, 1.0);
        assert_eq!(p, Point::new(-1820.0, 50.0));
        let back = desktop_to_frame(p, captured, 1.0);
        assert_eq!(back, Point::new(100.0, 50.0));
    }

    #[test]
    fn frame_to_desktop_applies_scale() {
        let captured = Rect::new(0, 0, 3840, 1080);
        // Frame downscaled by 2: 1 frame px = 2 desktop px.
        let p = frame_to_desktop(Point::new(10.0, 10.0), captured, 2.0);
        assert_eq!(p, Point::new(20.0, 20.0));
    }

    #[test]
    fn clamp_keeps_points_on_screen() {
        let d = VirtualDesktop::new(-1920, -200, 3840, 1280);
        assert_eq!(
            clamp_to_desktop(Point::new(-5000.0, 5000.0), d),
            Point::new(-1920.0, 1079.0)
        );
    }

    #[test]
    fn fit_longest_edge_downscales_long_side() {
        assert_eq!(fit_longest_edge(3840, 2160, 1920), (1920, 1080));
        assert_eq!(fit_longest_edge(800, 600, 1920), (800, 600));
        assert_eq!(fit_longest_edge(0, 0, 1920), (1, 1));
    }

    #[test]
    fn virtual_desktop_contains() {
        let d = VirtualDesktop::new(-1920, 0, 3840, 1080);
        assert!(d.contains(Point::new(-100.0, 100.0)));
        assert!(!d.contains(Point::new(2000.0, 100.0)));
    }
}
