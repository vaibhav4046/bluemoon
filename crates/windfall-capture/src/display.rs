//! Monitor enumeration.
//!
//! Display ids are the trailing number of the device name (`\\.\DISPLAY2` ->
//! 2), the same convention Freefall uses, with the primary monitor first.

use serde::{Deserialize, Serialize};
use windfall_core::types::Rect;

/// One monitor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayGeometry {
    /// Stable-ish display number from the device name.
    pub id: u32,
    /// Full monitor rectangle in physical virtual-desktop pixels.
    pub rect: Rect,
    pub is_main: bool,
    /// Working area (excludes the taskbar).
    pub work: Rect,
    /// DPI scale factor (1.0 at 100%); capture coordinates stay physical.
    pub scale: f64,
    pub name: String,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    /// The primary-monitor flag of MONITORINFO.dwFlags.
    const MONITORINFOF_PRIMARY: u32 = 0x0000_0001;

    unsafe extern "system" fn enum_monitor(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let out = &mut *(lparam.0 as *mut Vec<DisplayGeometry>);
        if let Some(d) = monitor_info(hmonitor) {
            out.push(d);
        }
        true.into()
    }

    fn monitor_info(hmonitor: HMONITOR) -> Option<DisplayGeometry> {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: mi is a valid MONITORINFOEXW of the declared size.
        if !unsafe { GetMonitorInfoW(hmonitor, &mut mi.monitorInfo) }.as_bool() {
            return None;
        }
        let m = &mi.monitorInfo;
        let name = String::from_utf16_lossy(&mi.szDevice)
            .trim_end_matches('\0')
            .to_string();
        let id = name
            .trim_end_matches(|c: char| !c.is_ascii_digit())
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .parse::<u32>()
            .unwrap_or(0);
        Some(DisplayGeometry {
            id,
            rect: Rect::new(
                m.rcMonitor.left,
                m.rcMonitor.top,
                m.rcMonitor.right - m.rcMonitor.left,
                m.rcMonitor.bottom - m.rcMonitor.top,
            ),
            is_main: m.dwFlags & MONITORINFOF_PRIMARY != 0,
            work: Rect::new(
                m.rcWork.left,
                m.rcWork.top,
                m.rcWork.right - m.rcWork.left,
                m.rcWork.bottom - m.rcWork.top,
            ),
            scale: 1.0,
            name,
        })
    }

    pub fn displays() -> Vec<DisplayGeometry> {
        // Monitor rectangles are only physical pixels once this process is
        // per-monitor DPI aware; ensure it (idempotent) before enumerating.
        windfall_core::coord::init_dpi_awareness();
        let mut out: Vec<DisplayGeometry> = Vec::new();
        let ptr = &mut out as *mut Vec<DisplayGeometry>;
        // SAFETY: EnumDisplayMonitors runs the callback synchronously and
        // `out` outlives it.
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(enum_monitor), LPARAM(ptr as isize));
        }
        out.sort_by_key(|d| (std::cmp::Reverse(d.is_main), d.rect.x, d.rect.y));
        out
    }

    pub fn cursor_position() -> Option<windfall_core::types::Point> {
        let mut p = windows::Win32::Foundation::POINT::default();
        // SAFETY: writes into our stack POINT.
        unsafe { GetCursorPos(&mut p).ok()? };
        Some(windfall_core::types::Point::new(
            f64::from(p.x),
            f64::from(p.y),
        ))
    }

    /// Keep MONITORINFO referenced so the import stays meaningful if the
    /// extended struct changes.
    #[allow(dead_code)]
    fn plain(m: &MONITORINFO) -> RECT {
        m.rcMonitor
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn displays() -> Vec<DisplayGeometry> {
        vec![DisplayGeometry {
            id: 1,
            rect: Rect::new(0, 0, 1920, 1080),
            is_main: true,
            work: Rect::new(0, 0, 1920, 1040),
            scale: 1.0,
            name: "DISPLAY1".into(),
        }]
    }

    pub fn cursor_position() -> Option<windfall_core::types::Point> {
        Some(windfall_core::types::Point::new(960.0, 540.0))
    }
}

pub use imp::*;

/// Pick a display: `0` means the one under the cursor; `1..N` index the list
/// (primary first). Falls back to the primary monitor.
pub fn pick_display(index: usize) -> Option<DisplayGeometry> {
    let all = displays();
    if index == 0 {
        if let Some(cursor) = cursor_position() {
            if let Some(d) = all.iter().find(|d| d.rect.contains(cursor)) {
                return Some(d.clone());
            }
        }
        return all.first().cloned();
    }
    all.get(index - 1).cloned()
}

/// The union of every monitor: the whole virtual desktop.
pub fn virtual_desktop() -> Rect {
    let all = displays();
    let Some(first) = all.first() else {
        return Rect::new(0, 0, 1920, 1080);
    };
    let mut u = first.rect;
    for d in &all[1..] {
        let x1 = u.x.min(d.rect.x);
        let y1 = u.y.min(d.rect.y);
        let x2 = (u.x + u.width).max(d.rect.x + d.rect.width);
        let y2 = (u.y + u.height).max(d.rect.y + d.rect.height);
        u = Rect::new(x1, y1, x2 - x1, y2 - y1);
    }
    u
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_list_is_well_formed() {
        let all = displays();
        assert!(!all.is_empty());
        for d in &all {
            assert!(!d.rect.is_empty());
            assert!(d.rect.width > 0 && d.rect.height > 0);
        }
        // Main display, when known, comes first.
        if all.iter().any(|d| d.is_main) {
            assert!(all[0].is_main);
        }
    }

    #[test]
    fn pick_zero_is_always_some() {
        assert!(pick_display(0).is_some());
    }

    #[test]
    fn virtual_desktop_covers_every_display() {
        let all = displays();
        let vd = virtual_desktop();
        for d in &all {
            assert!(
                vd.x <= d.rect.x && vd.y <= d.rect.y,
                "union {vd:?} does not start before {:?} (all: {all:?})",
                d.rect
            );
            assert!(
                vd.x + vd.width >= d.rect.x + d.rect.width
                    && vd.y + vd.height >= d.rect.y + d.rect.height,
                "union {vd:?} does not cover {:?} (all: {all:?})",
                d.rect
            );
        }
    }
}
