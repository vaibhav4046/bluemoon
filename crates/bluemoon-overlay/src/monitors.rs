//! Multi-monitor geometry helpers for placing the island, captions, and
//! confirmation modal on the active cursor/task monitor.

use bluemoon_core::types::{Point, Rect};

/// One display monitor in virtual-desktop physical coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub rect: Rect,
    pub is_primary: bool,
    /// Effective DPI. 96 is 100% scale.
    pub dpi: u32,
}

/// Pick the monitor containing `cursor`, falling back to the primary monitor,
/// then the first monitor in the list.
pub fn select_monitor(monitors: &[MonitorRect], cursor: Option<Point>) -> Option<MonitorRect> {
    if let Some(p) = cursor {
        if let Some(m) = monitors.iter().find(|m| m.rect.contains(p)) {
            return Some(*m);
        }
    }
    monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
        .copied()
}

/// Compute twice the horizontal center of `monitor` in virtual-window pixels
/// relative to `virtual_origin_x`, matching `island_span` geometry.
pub fn span_for_monitor(monitor: Rect, virtual_origin_x: i32) -> f32 {
    let center_x = monitor.x - virtual_origin_x + monitor.width / 2;
    (center_x * 2) as f32
}

/// Enumerate all connected monitors via Win32 `EnumDisplayMonitors`.
#[cfg(windows)]
pub fn list_monitors() -> Vec<MonitorRect> {
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    const MONITORINFOF_PRIMARY: u32 = 1;

    unsafe extern "system" fn collect(
        hmon: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let out = &mut *(data.0 as *mut Vec<MonitorRect>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcMonitor;
            let (mut dpi, mut dpi_y) = (96, 96);
            if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).is_err() {
                dpi = 96;
            }
            out.push(MonitorRect {
                rect: Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
                is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
                dpi,
            });
        }
        BOOL(1)
    }

    let mut out: Vec<MonitorRect> = Vec::new();
    // SAFETY: EnumDisplayMonitors invokes `collect` synchronously.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut out as *mut _ as isize),
        );
    }
    out
}

#[cfg(windows)]
pub fn active_cursor_monitor() -> Option<MonitorRect> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    // SAFETY: writes to stack POINT.
    let cursor = unsafe { GetCursorPos(&mut pt) }
        .ok()
        .map(|_| Point::new(f64::from(pt.x), f64::from(pt.y)));
    let monitors = list_monitors();
    select_monitor(&monitors, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_cursor_monitor_then_primary() {
        let mons = [
            MonitorRect {
                rect: Rect::new(-1920, 0, 1920, 1080),
                is_primary: false,
                dpi: 96,
            },
            MonitorRect {
                rect: Rect::new(0, 0, 1920, 1080),
                is_primary: true,
                dpi: 144,
            },
        ];
        assert_eq!(
            select_monitor(&mons, Some(Point::new(-500.0, 200.0))),
            Some(mons[0])
        );
        assert_eq!(select_monitor(&mons, None), Some(mons[1]));
        assert_eq!(
            select_monitor(&mons, Some(Point::new(9000.0, 9000.0))),
            Some(mons[1])
        );
        // Span for left monitor starts at 0 relative to virtual_origin_x = -1920.
        assert_eq!(span_for_monitor(mons[0].rect, -1920), 1920.0);
        // Span for primary monitor centered at x = 2880 relative to -1920.
        assert_eq!(span_for_monitor(mons[1].rect, -1920), 5760.0);
    }
}
