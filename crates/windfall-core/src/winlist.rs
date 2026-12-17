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
    use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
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

    /// The exe name of a process, lowercase, or "" if it cannot be read.
    pub fn exe_name(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        // SAFETY: OpenProcess with query rights; handle closed below.
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return String::new();
            };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let mut name = String::new();
            if QueryFullProcessImageNameW(
                handle,
                windows::Win32::System::Threading::PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
            {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                name = full
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or(&full)
                    .to_ascii_lowercase();
            }
            let _ = CloseHandle(handle);
            name
        }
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

    /// Every visible, non-cloaked, non-minimized top-level window.
    pub fn list_windows() -> Vec<WindowInfo> {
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

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn exe_name(_pid: u32) -> String {
        String::new()
    }
    pub fn identity(_pid: u32) -> Option<ProcessIdentity> {
        None
    }
    pub fn current_pid() -> u32 {
        std::process::id()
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
}
