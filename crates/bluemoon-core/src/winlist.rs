//! Top-level window enumeration and process identity on Windows.
//!
//! Used by capture (which windows to shoot / mask), UIA (which HWND to walk)
//! and the executor (is this still the same app?). Process identity is
//! (pid, creation time): a recycled pid is a different app.

use crate::types::Rect;
use serde::{Deserialize, Serialize};

/// One visible top-level window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowInfo {
    /// The raw HWND value.
    pub hwnd: isize,
    pub pid: u32,
    /// Lowercase executable name without path, e.g. `notepad.exe`.
    pub exe: String,
    pub title: String,
    /// Extended frame bounds (what the user sees), physical pixels.
    pub rect: Rect,
    pub visible: bool,
}

/// A process identity that survives pid reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Creation time in 100 ns units since 1601.
    pub created: u64,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::System::ProcessStatus::GetModuleBaseNameW;
    use windows::Win32::System::Threading::GetProcessTimes;
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible,
    };

    /// The full path of the program of a process.
    pub fn exe_path(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        // SAFETY: OpenProcess with query rights; handle closed below.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let read = QueryFullProcessImageNameW(
                handle,
                windows::Win32::System::Threading::PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(handle);
            read.ok()?;
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    /// The exe name of a process, lowercase, or "" if it cannot be read.
    pub fn exe_name(pid: u32) -> String {
        exe_path(pid)
            .and_then(|full| full.rsplit(['\\', '/']).next().map(str::to_ascii_lowercase))
            .unwrap_or_default()
    }

    /// (pid, creation time) for one process.
    pub fn identity(pid: u32) -> Option<ProcessIdentity> {
        // SAFETY: OpenProcess + GetProcessTimes on the returned handle.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut created = FILETIME::default();
            let mut exited = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            let ok =
                GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user).is_ok();
            let _ = CloseHandle(handle);
            if !ok {
                return None;
            }
            let t = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            Some(ProcessIdentity { pid, created: t })
        }
    }

    pub fn current_pid() -> u32 {
        // SAFETY: no arguments.
        unsafe { GetCurrentProcessId() }
    }
    /// True for a layered or click-through window. You can see through it.
    pub fn is_see_through(hwnd: isize) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
        };
        // SAFETY: reads a style word; an invalid handle gives 0.
        let style = unsafe { GetWindowLongPtrW(HWND(hwnd as *mut _), GWL_EXSTYLE) } as u32;
        style & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0
    }

    /// Every visible, non-cloaked, non-minimized top-level window in native
    /// top-to-bottom Z-order.
    pub fn list_windows_zorder() -> Vec<WindowInfo> {
        let mut out: Vec<WindowInfo> = Vec::new();
        let out_ptr = &mut out as *mut Vec<WindowInfo>;
        // SAFETY: EnumWindows calls the callback synchronously; the pointer
        // to `out` outlives the call.
        unsafe {
            let _ = EnumWindows(
                Some(enum_proc),
                windows::Win32::Foundation::LPARAM(out_ptr as isize),
            );
        }
        out
    }

    /// Every visible, non-cloaked, non-minimized top-level window.
    pub fn list_windows() -> Vec<WindowInfo> {
        let mut out = list_windows_zorder();
        out.sort_by_key(|w| (w.rect.y, w.rect.x));
        out
    }

    unsafe extern "system" fn enum_proc(
        hwnd: HWND,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> windows::Win32::Foundation::BOOL {
        let out = &mut *(lparam.0 as *mut Vec<WindowInfo>);
        if let Some(info) = window_info(hwnd) {
            out.push(info);
        }
        true.into()
    }

    fn window_info(hwnd: HWND) -> Option<WindowInfo> {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return None;
            }
            // Cloaked windows (other virtual desktops, UWP ghosts) are not on screen.
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4)
                .is_ok()
                && cloaked != 0
            {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return None;
            }
            // Extended frame bounds are what the user sees; fall back to the
            // plain window rect for apps that do not report them.
            let mut rect = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
            .is_err()
            {
                let _ = GetWindowRect(hwnd, &mut rect);
            }
            let r = Rect::new(
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            );
            if r.is_empty() {
                return None;
            }
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf);
            let title = String::from_utf16_lossy(&buf[..len.max(0) as usize]);
            Some(WindowInfo {
                hwnd: hwnd.0 as isize,
                pid,
                exe: exe_name(pid),
                title,
                rect: r,
                visible: true,
            })
        }
    }

    pub fn foreground() -> Option<WindowInfo> {
        // SAFETY: no arguments; returns the foreground HWND or null.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        window_info(hwnd)
    }

    pub fn windows_of_process(pid: u32) -> Vec<WindowInfo> {
        list_windows()
            .into_iter()
            .filter(|w| w.pid == pid)
            .collect()
    }

    /// Find the process whose exe name matches (e.g. "notepad"), topmost first.
    pub fn topmost_app(exe: &str) -> Option<WindowInfo> {
        let needle = exe.trim().to_ascii_lowercase();
        let needle = if needle.ends_with(".exe") {
            needle
        } else {
            format!("{needle}.exe")
        };
        let mut wins: Vec<WindowInfo> = list_windows()
            .into_iter()
            .filter(|w| w.exe == needle || w.exe.starts_with(&needle))
            .collect();
        wins.sort_by_key(|w| std::cmp::Reverse(w.rect.width * w.rect.height));
        wins.into_iter().next()
    }

    /// Union of a process's window rectangles.
    pub fn bounds_of_process(pid: u32) -> Option<Rect> {
        let wins = windows_of_process(pid);
        let first = wins.first()?.rect;
        let mut union = first;
        for w in &wins[1..] {
            let x1 = union.x.min(w.rect.x);
            let y1 = union.y.min(w.rect.y);
            let x2 = (union.x + union.width).max(w.rect.x + w.rect.width);
            let y2 = (union.y + union.height).max(w.rect.y + w.rect.height);
            union = Rect::new(x1, y1, x2 - x1, y2 - y1);
        }
        Some(union)
    }

    /// Lowercase alphanumeric characters only, so "anti-gravity" matches "Antigravity".
    pub(super) fn compact_match(s: &str) -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }

    /// Find a window by exe name or title substring; the foreground window
    /// when the query is empty.
    pub fn find_window(query: &str) -> Option<WindowInfo> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return foreground();
        }
        if let Some(w) = topmost_app(&q) {
            return Some(w);
        }
        let wins = list_windows();
        if let Some(w) = wins
            .iter()
            .find(|w| w.title.to_ascii_lowercase().contains(&q))
        {
            return Some(w.clone());
        }
        let cq = compact_match(&q);
        if cq.is_empty() {
            return None;
        }
        wins.into_iter()
            .find(|w| compact_match(&w.title).contains(&cq) || compact_match(&w.exe).contains(&cq))
    }

    /// Bring a window to the foreground, restoring it if minimized.
    pub fn activate(hwnd: isize) -> Result<(), String> {
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::{
            SetForegroundWindow, ShowWindow, SW_RESTORE,
        };
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: plain window handle; every call checks its own BOOL result.
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            if SetForegroundWindow(h).as_bool() {
                return Ok(());
            }
            // Windows lets the program with the last input change the front
            // window. A mouse event that moves nothing makes this program that one.
            {
                use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};
                let nothing = INPUT {
                    r#type: INPUT_MOUSE,
                    ..Default::default()
                };
                SendInput(&[nothing], std::mem::size_of::<INPUT>() as i32);
            }
            if SetForegroundWindow(h).as_bool() {
                return Ok(());
            }
            // The foreground lock refuses cross-process activation; attach to
            // the foreground thread's input queue and retry.
            let fg = GetForegroundWindow();
            let fg_tid = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            let attached = fg_tid != 0 && AttachThreadInput(me, fg_tid, true).as_bool();
            let ok = SetForegroundWindow(h).as_bool();
            if attached {
                let _ = AttachThreadInput(me, fg_tid, false);
            }
            if ok {
                Ok(())
            } else {
                Err("the foreground lock refused to activate the window".into())
            }
        }
    }

    /// Arrange a window: `maximize`, `minimize`, `restore`, `next-screen`, or a
    /// part of the work area of its screen, as `part_of` names it.
    pub fn arrange(hwnd: isize, action: &str) -> Result<(), String> {
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            IsZoomed, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOZORDER, SW_MAXIMIZE,
            SW_MINIMIZE, SW_RESTORE,
        };
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: window handle from the caller; BOOL/Result returns checked.
        unsafe {
            match action {
                "maximize" => {
                    let _ = ShowWindow(h, SW_MAXIMIZE);
                    return Ok(());
                }
                "minimize" => {
                    let _ = ShowWindow(h, SW_MINIMIZE);
                    return Ok(());
                }
                "restore" => {
                    let _ = ShowWindow(h, SW_RESTORE);
                    return Ok(());
                }
                "next-screen" => return to_next_screen(h),
                action if super::part_of(Rect::new(0, 0, 100, 100), action).is_some() => {}
                other => return Err(format!("unknown window action {other:?}")),
            }
            if IsZoomed(h).as_bool() || IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return Err("GetMonitorInfo failed for the window's monitor".into());
            }
            let work = info.rcWork;
            let to = super::part_of(from_win(work), action)
                .ok_or_else(|| format!("unknown window action {action:?}"))?;
            SetWindowPos(
                h,
                HWND::default(),
                to.x,
                to.y,
                to.width,
                to.height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .map_err(|e| format!("SetWindowPos failed: {e}"))
        }
    }

    fn from_win(r: windows::Win32::Foundation::RECT) -> Rect {
        Rect::new(
            r.left,
            r.top,
            (r.right - r.left).max(0),
            (r.bottom - r.top).max(0),
        )
    }

    /// The work areas of all screens, from left to right.
    fn screens() -> Vec<Rect> {
        use windows::Win32::Foundation::{BOOL, RECT};
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };
        unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(m, &mut info).as_bool() {
                (*(out.0 as *mut Vec<Rect>)).push(from_win(info.rcWork));
            }
            true.into()
        }
        let mut all: Vec<Rect> = Vec::new();
        // SAFETY: the call is synchronous, and `all` lives longer than it.
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(each),
                LPARAM(&mut all as *mut Vec<Rect> as isize),
            );
        }
        all.sort_by_key(|r| (r.x, r.y));
        all
    }

    /// Move a window to the next screen, at the same place and share of it.
    fn to_next_screen(h: HWND) -> Result<(), String> {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, IsZoomed, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOZORDER,
            SW_MAXIMIZE, SW_RESTORE,
        };
        // SAFETY: window handle from the caller; BOOL/Result returns checked.
        unsafe {
            let is_full = IsZoomed(h).as_bool();
            if is_full || IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let mut now = Default::default();
            GetWindowRect(h, &mut now).map_err(|e| format!("the window has no place: {e}"))?;
            let to = super::on_next_screen(from_win(now), &screens())
                .ok_or("there is only one screen")?;
            SetWindowPos(
                h,
                HWND::default(),
                to.x,
                to.y,
                to.width,
                to.height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .map_err(|e| format!("SetWindowPos failed: {e}"))?;
            if is_full {
                let _ = ShowWindow(h, SW_MAXIMIZE);
            }
            Ok(())
        }
    }

    /// Put the front windows, four at most, in the corners of their screen.
    pub fn arrange_corners() -> Result<usize, String> {
        const SMALLEST: (i32, i32) = (300, 200);
        let me = current_pid();
        let front: Vec<WindowInfo> = list_windows_zorder()
            .into_iter()
            .filter(|w| {
                w.pid != me
                    && !w.title.trim().is_empty()
                    && w.title != "Program Manager"
                    && w.rect.width >= SMALLEST.0
                    && w.rect.height >= SMALLEST.1
                    && !is_see_through(w.hwnd)
            })
            .take(super::CORNERS.len())
            .collect();
        if front.is_empty() {
            return Err("there is no window to place".into());
        }
        for (w, corner) in front.iter().zip(super::CORNERS) {
            arrange(w.hwnd, corner)?;
        }
        Ok(front.len())
    }

    /// Ask a window to close (WM_CLOSE); the app may still prompt.
    pub fn close_window(hwnd: isize) -> Result<(), String> {
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        let h = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: Posting WM_CLOSE to a live handle; the Result is checked.
        unsafe {
            PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0))
                .map_err(|e| format!("PostMessage(WM_CLOSE) failed: {e}"))
        }
    }

    // Keeps the GetModuleBaseNameW import honest if the exe path changes.
    #[allow(dead_code)]
    fn module_base_name(pid: u32) -> String {
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_VM_READ, false, pid) else {
                return String::new();
            };
            let mut buf = [0u16; 512];
            let len = GetModuleBaseNameW(handle, None, &mut buf);
            let _ = CloseHandle(handle);
            String::from_utf16_lossy(&buf[..len as usize])
        }
    }
}

/// The corners, in the order in which windows fill them.
pub const CORNERS: [&str; 4] = ["top-left", "top-right", "bottom-left", "bottom-right"];

/// The part of a work area that an action names.
pub fn part_of(work: Rect, action: &str) -> Option<Rect> {
    let (half_w, half_h) = (work.width / 2, work.height / 2);
    let right = work.x + half_w;
    let lower = work.y + half_h;
    Some(match action {
        "left" => Rect::new(work.x, work.y, half_w, work.height),
        "right" => Rect::new(right, work.y, half_w, work.height),
        "top" => Rect::new(work.x, work.y, work.width, half_h),
        "bottom" => Rect::new(work.x, lower, work.width, half_h),
        "top-left" => Rect::new(work.x, work.y, half_w, half_h),
        "top-right" => Rect::new(right, work.y, half_w, half_h),
        "bottom-left" => Rect::new(work.x, lower, half_w, half_h),
        "bottom-right" => Rect::new(right, lower, half_w, half_h),
        "center" => {
            let (w, h) = (work.width * 3 / 5, work.height * 3 / 5);
            Rect::new(
                work.x + (work.width - w) / 2,
                work.y + (work.height - h) / 2,
                w,
                h,
            )
        }
        _ => return None,
    })
}

/// The same place and share on the next screen. `None` with only one screen.
#[cfg_attr(not(windows), allow(dead_code))]
fn on_next_screen(window: Rect, screens: &[Rect]) -> Option<Rect> {
    if screens.len() < 2 {
        return None;
    }
    let middle = window.center();
    let now = screens
        .iter()
        .position(|s| s.contains(middle))
        .unwrap_or_default();
    let (from, to) = (screens[now], screens[(now + 1) % screens.len()]);
    let share = |part: i32, of: i32, new: i32| part * new / of.max(1);
    let width = share(window.width, from.width, to.width).min(to.width);
    let height = share(window.height, from.height, to.height).min(to.height);
    let x = share(window.x - from.x, from.width, to.width);
    let y = share(window.y - from.y, from.height, to.height);
    Some(Rect::new(
        to.x + x.clamp(0, to.width - width),
        to.y + y.clamp(0, to.height - height),
        width,
        height,
    ))
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn four_corners_fill_the_work_area() {
        let work = Rect::new(100, 40, 1600, 1000);
        let parts: Vec<Rect> = CORNERS.iter().filter_map(|c| part_of(work, c)).collect();
        assert_eq!(parts[0], Rect::new(100, 40, 800, 500));
        assert_eq!(parts[3], Rect::new(900, 540, 800, 500));
        assert_eq!(parts.len(), 4);
        assert_eq!(part_of(work, "sideways"), None);
    }

    #[test]
    fn a_window_keeps_its_share_on_the_next_screen() {
        let screens = [Rect::new(0, 0, 1000, 800), Rect::new(1000, 0, 2000, 1600)];
        let window = Rect::new(500, 0, 500, 400);
        let moved = on_next_screen(window, &screens).unwrap();
        assert_eq!(moved, Rect::new(2000, 0, 1000, 800));
        // From the last screen it goes to the first.
        assert_eq!(on_next_screen(moved, &screens), Some(window));
        assert_eq!(on_next_screen(window, &screens[..1]), None);
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn exe_path(_pid: u32) -> Option<String> {
        None
    }
    pub fn exe_name(_pid: u32) -> String {
        String::new()
    }
    pub fn identity(_pid: u32) -> Option<ProcessIdentity> {
        None
    }
    pub fn current_pid() -> u32 {
        std::process::id()
    }
    pub fn list_windows_zorder() -> Vec<WindowInfo> {
        Vec::new()
    }
    pub fn list_windows() -> Vec<WindowInfo> {
        Vec::new()
    }
    pub fn foreground() -> Option<WindowInfo> {
        None
    }
    pub fn windows_of_process(_pid: u32) -> Vec<WindowInfo> {
        Vec::new()
    }
    pub fn topmost_app(_exe: &str) -> Option<WindowInfo> {
        None
    }
    pub fn bounds_of_process(_pid: u32) -> Option<Rect> {
        None
    }
    pub fn find_window(_query: &str) -> Option<WindowInfo> {
        None
    }
    pub fn activate(_hwnd: isize) -> Result<(), String> {
        Err("window control is Windows-only".into())
    }
    pub fn arrange(_hwnd: isize, _action: &str) -> Result<(), String> {
        Err("window control is Windows-only".into())
    }
    pub fn arrange_corners() -> Result<usize, String> {
        Err("window control is Windows-only".into())
    }
    pub fn close_window(_hwnd: isize) -> Result<(), String> {
        Err("window control is Windows-only".into())
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_identity_roundtrips_on_this_machine() {
        let pid = current_pid();
        if cfg!(windows) {
            let id = identity(pid).expect("own process identity");
            assert_eq!(id.pid, pid);
            assert!(id.created > 0);
            assert_eq!(identity(pid).unwrap(), id, "creation time is stable");
        }
    }

    #[test]
    fn own_exe_name_is_readable() {
        if cfg!(windows) {
            let name = exe_name(current_pid());
            assert!(!name.is_empty(), "own exe name");
        }
    }

    #[test]
    fn window_list_is_well_formed() {
        for w in list_windows() {
            assert!(!w.rect.is_empty());
            assert!(w.pid > 0);
        }
    }

    #[test]
    fn find_window_is_foreground_for_empty_and_none_for_unknown() {
        assert_eq!(find_window(""), foreground());
        assert!(find_window("bluemoon-no-such-app-xyz").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn compact_match_ignores_hyphens_and_case() {
        assert_eq!(imp::compact_match("anti-gravity"), "antigravity");
        assert_eq!(imp::compact_match("Antigravity IDE"), "antigravityide");
    }
}
