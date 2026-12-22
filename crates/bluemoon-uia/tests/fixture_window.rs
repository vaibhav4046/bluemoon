//! A real Win32 fixture window: does UI Automation see it, press its button
//! without moving the pointer, and never read the password field?
//!
//! This is the proof that background mode works against a real desktop app,
//! not a fake.

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, PeekMessageW,
    RegisterClassW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, HMENU, HWND_BOTTOM,
    MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_COMMAND, WM_DESTROY, WNDCLASSW, WS_CHILD, WS_EX_CLIENTEDGE, WS_EX_NOACTIVATE,
    WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
};

static CLICKED: AtomicBool = AtomicBool::new(false);
/// Cursor position at the moment the button handler ran, if it ran.
static CLICK_CURSOR: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);
const BUTTON_ID: usize = 1001;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            if (wp.0 & 0xFFFF) == BUTTON_ID {
                CLICKED.store(true, Ordering::SeqCst);
                let mut p = windows::Win32::Foundation::POINT::default();
                let _ = GetCursorPos(&mut p);
                // Never panic inside a window proc: use the lock if it is healthy.
                if let Ok(mut g) = CLICK_CURSOR.lock() {
                    *g = Some((p.x, p.y));
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn pump(ms: u64) {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    let mut msg = MSG::default();
    while std::time::Instant::now() < end {
        // SAFETY: standard message pump.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn uia_presses_the_fixture_button_without_moving_the_cursor() {
    bluemoon_core::coord::init_dpi_awareness();
    // SAFETY: standard window setup; everything is destroyed at the end.
    let main = unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let class = w!("BlueMoonFixtureWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: windows::Win32::Foundation::HINSTANCE(hinst.0),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let main = CreateWindowExW(
            WS_EX_NOACTIVATE,
            class,
            w!("Blue Moon fixture"),
            WS_OVERLAPPEDWINDOW,
            100,
            100,
            480,
            320,
            HWND::default(),
            HMENU::default(),
            windows::Win32::Foundation::HINSTANCE(hinst.0),
            None,
        )
        .unwrap();
        let button = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("Click me"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            20,
            20,
            140,
            32,
            main,
            HMENU(BUTTON_ID as *mut core::ffi::c_void),
            windows::Win32::Foundation::HINSTANCE(hinst.0),
            None,
        )
        .unwrap();
        let password = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(0x0020), // ES_PASSWORD
            20,
            70,
            200,
            28,
            main,
            HMENU::default(),
            windows::Win32::Foundation::HINSTANCE(hinst.0),
            None,
        )
        .unwrap();
        let _ = SetWindowTextW(password, w!("hunter2-secret"));
        let _ = ShowWindow(main, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(button, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            main,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        main
    };
    pump(300);

    // UIA runs on a worker thread: the fixture's own provider answers on THIS
    // thread, so this thread must keep pumping while UIA waits.
    let hwnd = main.0 as isize;
    let worker = std::thread::spawn(move || {
        use bluemoon_uia::engine::UiaEngine;
        use bluemoon_uia::tree::UiaAction;
        let engine = UiaEngine::spawn().expect("UIA engine on Windows");
        let table = engine.tree(hwnd, 150).expect("tree of the fixture window");
        assert!(!table.is_empty());
        let button = table
            .iter()
            .find(|e| e.role == "Button" && e.name == "Click me")
            .expect("button in the tree")
            .clone();
        // Patterns are probed at act time (the tree stays cheap), so the real
        // assertion is the press below actually reaching the button handler.
        // The password value never appears in anything the model would see.
        for el in &table {
            assert_ne!(
                el.value.as_deref(),
                Some("hunter2-secret"),
                "password leaked in {el:?}"
            );
            assert!(
                !el.value.as_deref().unwrap_or("").contains("hunter"),
                "password leaked in {el:?}"
            );
        }
        engine
            .act(hwnd, &button, UiaAction::Press, None)
            .expect("press via UIA");
        // The handler ran synchronously during Invoke; at that moment the
        // cursor was not over the button: the press came from UIA, not the
        // pointer. (Comparing positions across the run would race a human
        // moving the mouse.)
        // WM_COMMAND arrives through the message pump: wait for the handler.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let at_press = loop {
            let seen = *CLICK_CURSOR.lock().unwrap_or_else(|e| e.into_inner());
            if seen.is_some() || std::time::Instant::now() > deadline {
                break seen;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let at_press = at_press.expect("handler recorded the cursor");
        assert!(
            !button.rect.contains(bluemoon_core::types::Point::new(
                f64::from(at_press.0),
                f64::from(at_press.1)
            )),
            "cursor {at_press:?} was over the button {:?}: the press came from the pointer",
            button.rect
        );
    });

    while !worker.is_finished() {
        pump(10);
    }
    worker.join().expect("UIA worker");
    pump(100);
    assert!(
        CLICKED.load(Ordering::SeqCst),
        "the button's WM_COMMAND must have run"
    );

    // SAFETY: our own window.
    unsafe {
        let _ = DestroyWindow(main);
    }
    pump(50);
}
