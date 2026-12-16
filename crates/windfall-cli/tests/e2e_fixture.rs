//! The combined end-to-end harness: a real Win32 fixture window, a mock SSE
//! model over loopback HTTP, real capture, a real UIA tree, the safety gate
//! and the background executor - one run, from prompt to button press.
//!
//! The fixture lives on its own thread with a message pump because the UIA
//! provider answers on the window's thread; blocking it would deadlock the
//! walk.

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windfall_cli::brain::{Brain, BrainConfig, DenyAll, LiveFrames, RunStatus};
use windfall_cli::executor::Executor;
use windfall_core::Mode;
use windfall_llm::openai_compat::OpenAiCompat;
use windfall_safety::gate::Gate;
use windfall_safety::scorer::HeuristicScorer;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, HMENU, MSG,
    PeekMessageW, PM_REMOVE, RegisterClassW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
    WM_COMMAND, WM_DESTROY, WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
};

static CLICKED: AtomicBool = AtomicBool::new(false);
const BUTTON_ID: usize = 4242;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            if (wp.0 & 0xFFFF) == BUTTON_ID {
                CLICKED.store(true, Ordering::SeqCst);
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// A fixture window living on its own pumped thread.
struct Fixture {
    hwnd: isize,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Fixture {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel::<isize>();
        let stop_thread = stop.clone();
        let join = std::thread::spawn(move || {
            // SAFETY: standard window setup on this thread; destroyed below.
            unsafe {
                let hinst = GetModuleHandleW(None).unwrap();
                let class = w!("WindfallE2eFixture");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: windows::Win32::Foundation::HINSTANCE(hinst.0),
                    lpszClassName: class,
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);
                let main = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    w!("Windfall e2e fixture"),
                    WS_OVERLAPPEDWINDOW,
                    150,
                    150,
                    420,
                    260,
                    HWND::default(),
                    HMENU::default(),
                    windows::Win32::Foundation::HINSTANCE(hinst.0),
                    None,
                )
                .unwrap();
                let _button = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    w!("Press me"),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    20,
                    20,
                    160,
                    36,
                    main,
                    HMENU(BUTTON_ID as *mut core::ffi::c_void),
                    windows::Win32::Foundation::HINSTANCE(hinst.0),
                    None,
                )
                .unwrap();
                let _ = ShowWindow(main, windows::Win32::UI::WindowsAndMessaging::SW_SHOW);
                let _ = tx.send(main.0 as isize);
                let mut msg = MSG::default();
                while !stop_thread.load(Ordering::SeqCst) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                let _ = DestroyWindow(main);
            }
        });
        let hwnd = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("fixture window");
        Fixture { hwnd, stop, join: Some(join) }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Serve one SSE plan per request on loopback; returns the base URL.
async fn mock_llm_server(lines: Vec<String>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let lines = lines.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let mut head = Vec::new();
                loop {
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                    if head.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let mut body = String::new();
                for line in &lines {
                    let delta = serde_json::json!({"choices":[{"delta":{"content": format!("{line}\n")}}]});
                    body.push_str(&format!("data: {delta}\n\n"));
                }
                body.push_str("data: [DONE]\n\n");
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}/v1")
}

fn cursor() -> (i32, i32) {
    let mut p = windows::Win32::Foundation::POINT::default();
    // SAFETY: writes into our POINT.
    unsafe { GetCursorPos(&mut p) }.ok();
    (p.x, p.y)
}

#[test]
fn fixture_window_end_to_end_background_run() {
    let fixture = Fixture::start();
    // Let the window settle.
    std::thread::sleep(std::time::Duration::from_millis(300));

    // Find the button through UIA once, to script the model with its centre.
    let engine = windfall_uia::engine::UiaEngine::spawn().expect("UIA engine");
    let table = engine.tree(fixture.hwnd, 150).expect("fixture tree");
    let button = table
        .iter()
        .find(|e| e.role == "Button" && e.name == "Press me")
        .expect("button in the fixture tree")
        .clone();
    let center = button.rect.center();

    // The mock model writes exactly what a planner would: click the button, done.
    let lines = vec![format!("click {:.0} {:.0}", center.x, center.y), "done \"fixture ok\"".to_string()];
    let rt = tokio::runtime::Runtime::new().unwrap();
    let base = rt.block_on(mock_llm_server(lines));
    let provider = OpenAiCompat::new("mock-http:planner", base, None, Vec::new(), 30);

    // Real capture of the fixture's region, real UIA for its window.
    windfall_core::coord::init_dpi_awareness();
    let region = windfall_core::types::Rect::new(150, 150, 420, 260);
    let capture = windfall_capture::CaptureSession::start(windfall_capture::CaptureOptions {
        region: Some(region),
        fps: 10.0,
        ..Default::default()
    })
    .expect("capture session");

    let frames = LiveFrames::new(capture, Some(engine), Some(fixture.hwnd));
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::Background).with_uia(),
        Box::new(frames),
        None,
        BrainConfig { max_turns: 3, max_seconds: 60.0, ..Default::default() },
        Box::new(DenyAll),
    );

    let before = cursor();
    let result = rt.block_on(brain.run("press the button in the fixture window"));
    assert_eq!(result.status, RunStatus::Done, "{result:?}");
    assert_eq!(result.summary, "fixture ok");

    // The button's handler ran...
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !CLICKED.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(CLICKED.load(Ordering::SeqCst), "the fixture button must have been pressed");
    // ...and the pointer never moved.
    assert_eq!(before, cursor(), "background mode must not move the cursor");
}
