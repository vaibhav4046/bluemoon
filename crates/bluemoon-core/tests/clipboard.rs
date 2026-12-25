//! The clipboard of the person comes back with all its formats. The test has a
//! window station of its own, so it never touches the clipboard of the PC.

#![cfg(windows)]

use bluemoon_core::clipboard::{change_count, save, ClipboardBackend, SystemClipboard};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::StationsAndDesktops::{CreateWindowStationW, SetProcessWindowStation};

unsafe fn add(format: u32, bytes: &[u8]) {
    let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), GlobalLock(block).cast(), bytes.len());
    let _ = GlobalUnlock(block);
    SetClipboardData(format, HANDLE(block.0)).unwrap();
}

#[test]
fn all_formats_come_back_and_a_secret_is_not_touched() {
    const WINSTA_ALL_ACCESS: u32 = 0x37F;
    // SAFETY: plain calls; only this process changes its window station.
    unsafe {
        let own = CreateWindowStationW(PCWSTR::null(), 0, WINSTA_ALL_ACCESS, None).unwrap();
        SetProcessWindowStation(own).unwrap();
        let rows = RegisterClipboardFormatW(w!("Blue Moon test rows"));
        SystemClipboard.set_text("first").unwrap();
        OpenClipboard(HWND::default()).unwrap();
        add(rows, b"a;b;c");
        CloseClipboard().unwrap();

        let saved = save().unwrap();
        let before = change_count();
        SystemClipboard.set_text("the text of the editor").unwrap();
        assert_ne!(change_count(), before);
        saved.put_back().unwrap();
        assert_eq!(SystemClipboard.get_text().unwrap(), "first");
        OpenClipboard(HWND::default()).unwrap();
        let block = HGLOBAL(GetClipboardData(rows).unwrap().0);
        let start = GlobalLock(block) as *const u8;
        assert_eq!(std::slice::from_raw_parts(start, 5), b"a;b;c");
        let _ = GlobalUnlock(block);

        // An empty clipboard is empty again.
        EmptyClipboard().unwrap();
        CloseClipboard().unwrap();
        let empty = save().unwrap();
        SystemClipboard.set_text("x").unwrap();
        empty.put_back().unwrap();
        assert!(SystemClipboard.get_text().is_err());

        // A password manager marks its text.
        SystemClipboard.set_text("hunter2").unwrap();
        OpenClipboard(HWND::default()).unwrap();
        let mark = w!("ExcludeClipboardContentFromMonitorProcessing");
        add(RegisterClipboardFormatW(mark), &[0]);
        CloseClipboard().unwrap();
        assert!(save().is_err());
    }
}
