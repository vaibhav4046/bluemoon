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
    PeekMessageW, PM_REMOVE, RegisterClassW, SetWindowTextW, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_DESTROY, WNDCLASSW, WS_CHILD, WS_EX_CLIENTEDGE,
    WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
};

static CLICKED: AtomicBool = AtomicBool::new(false);
/// Cursor position at the moment the button handler ran, if it ran.
static CLICK_CURSOR: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);
const BUTTON_ID: usize = 4242;
/// A secret that must never appear anywhere the model, logs or the user could
/// see it.
const CANARY: &str = "WINDFALL_SECRET_999";

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            if (wp.0 & 0xFFFF) == BUTTON_ID {
                CLICKED.store(true, Ordering::SeqCst);
                let mut p = windows::Win32::Foundation::POINT::default();
                // SAFETY: writes into our POINT.
                let _ = GetCursorPos(&mut p);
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
                // A real password field holding a canary: nothing may ever read it.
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
                let _ = SetWindowTextW(password, &windows::core::HSTRING::from(CANARY));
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

    // The canary password: present as an element, never as a value.
    let password_el = table
        .iter()
        .find(|e| e.is_password)
        .expect("password element in the fixture tree")
        .clone();
    assert_eq!(password_el.value, None, "a password value must never be read");
    for el in &table {
        assert!(!format!("{el:?}").contains(CANARY), "canary leaked in element {el:?}");
    }
    // Acting on it by element is refused outright.
    let refused = engine.act(
        fixture.hwnd,
        &password_el,
        windfall_uia::tree::UiaAction::Press,
        None,
    );
    assert!(refused.is_err(), "pressing a password field must be refused, got {refused:?}");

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
    let trace_dir = tempfile::tempdir().expect("trace dir");
    let trace = Arc::new(
        windfall_core::trace::TraceStore::open(trace_dir.path(), "s_e2e").expect("trace store"),
    );
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::Background).with_uia(),
        Box::new(frames),
        Some(trace),
        BrainConfig { max_turns: 3, max_seconds: 60.0, ..Default::default() },
        Box::new(DenyAll),
    );

    let result = rt.block_on(brain.run("press the button in the fixture window"));
    assert_eq!(result.status, RunStatus::Done, "{result:?}");
    assert_eq!(result.summary, "fixture ok");

    // The button's handler ran...
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !CLICKED.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(CLICKED.load(Ordering::SeqCst), "the fixture button must have been pressed");
    // The press did not come from the pointer: at the moment the handler ran,
    // the cursor was somewhere else entirely. (Comparing start/end positions
    // would race a human moving the mouse during the run.)
    let at_press = CLICK_CURSOR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .expect("handler recorded the cursor");
    assert!(
        !button.rect.contains(windfall_core::types::Point::new(f64::from(at_press.0), f64::from(at_press.1))),
        "cursor {at_press:?} was over the button {:?}: the press came from the pointer",
        button.rect
    );

    // The canary never reached the trace either.
    let trace_text =
        std::fs::read_to_string(trace_dir.path().join("s_e2e").join("trace.jsonl")).expect("trace file");
    assert!(!trace_text.contains(CANARY), "canary leaked into the trace");
    assert!(trace_text.contains("session"), "the trace has records");
}

#[test]
fn esc_twice_through_the_real_hooks_stops_the_brain() {
    use windfall_input::hooks::HookThread;
    use windfall_input::monitor::{HookState, UserMonitor, UserSignal};

    // Real listen-only hooks on their own thread, exactly as a session runs them.
    let state = Arc::new(HookState::new(12));
    let hooks = HookThread::install(state.clone()).expect("hooks install");

    // What a session does: map the hook signal onto the brain's stop flag.
    let stop = Arc::new(AtomicBool::new(false));
    let (watch_state, watch_stop) = (state.clone(), stop.clone());
    let watcher = std::thread::spawn(move || {
        let monitor = UserMonitor::from_state(watch_state);
        while monitor.signal() != Some(UserSignal::Stop) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        watch_stop.store(true, Ordering::SeqCst);
    });

    // Exactly what keyboard_proc does on two real Esc key-downs within 1 s.
    let now = windfall_input::hooks::now_ms();
    assert!(!state.on_escape(now), "one Esc is not a stop");
    assert!(state.on_escape(now + 80), "two Esc within a second stop everything");

    // A brain mid-stream sees the flag and stops without finishing its plan.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let provider = windfall_llm::mock::MockProvider::new(
        "mock:slow",
        vec![
            windfall_llm::mock::MockStep::Delay(std::time::Duration::from_millis(400)),
            windfall_llm::mock::MockStep::Text("click 1 2\n".into()),
        ],
    );
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::DryRun),
        Box::new(windfall_cli::brain::NoFrames),
        None,
        BrainConfig::default(),
        Box::new(DenyAll),
    )
    .with_stop(stop);
    let started = std::time::Instant::now();
    let r = rt.block_on(brain.run("x"));
    assert_eq!(r.status, RunStatus::Stopped, "{r:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "the stop must propagate quickly");
    watcher.join().expect("watcher");
    drop(hooks);
}
