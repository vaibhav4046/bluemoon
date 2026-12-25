//! The combined end-to-end harness: a real Win32 fixture window, a mock SSE
//! model over loopback HTTP, real capture, a real UIA tree, the safety gate
//! and the background executor - one run, from prompt to button press.
//!
//! The fixture lives on its own thread with a message pump because the UIA
//! provider answers on the window's thread; blocking it would deadlock the
//! walk.

#![cfg(windows)]

use bluemoon_cli::brain::{Brain, BrainConfig, DenyAll, LiveFrames, RunStatus};
use bluemoon_cli::executor::Executor;
use bluemoon_core::Mode;
use bluemoon_llm::openai_compat::OpenAiCompat;
use bluemoon_safety::gate::Gate;
use bluemoon_safety::scorer::HeuristicScorer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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
/// The two fixture tests share one process, one window class and the same
/// statics: they must never run at the same time.
static FIXTURE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Cursor position at the moment the button handler ran, if it ran.
static CLICK_CURSOR: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);
const BUTTON_ID: usize = 4242;
/// A secret that must never appear anywhere the model, logs or the user could
/// see it.
const CANARY: &str = "BLUEMOON_SECRET_999";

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

fn current_cursor() -> (i32, i32) {
    let mut p = windows::Win32::Foundation::POINT::default();
    // SAFETY: writes into our POINT.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

fn assert_not_pointer_click(
    button: &bluemoon_core::types::Rect,
    before: (i32, i32),
    at_press: (i32, i32),
) {
    let before_pt = bluemoon_core::types::Point::new(f64::from(before.0), f64::from(before.1));
    let press_pt = bluemoon_core::types::Point::new(f64::from(at_press.0), f64::from(at_press.1));
    if button.contains(before_pt) {
        assert_eq!(
            at_press, before,
            "cursor moved inside the button ({before:?} -> {at_press:?}): the press came from the pointer"
        );
    } else {
        assert!(
            !button.contains(press_pt),
            "cursor {at_press:?} was over the button {button:?}: the press came from the pointer"
        );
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
        CLICKED.store(false, Ordering::SeqCst);
        if let Ok(mut g) = CLICK_CURSOR.lock() {
            *g = None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel::<isize>();
        let stop_thread = stop.clone();
        let join = std::thread::spawn(move || {
            // SAFETY: standard window setup on this thread; destroyed below.
            unsafe {
                let hinst = GetModuleHandleW(None).unwrap();
                let class = w!("BlueMoonE2eFixture");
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
                    w!("Blue Moon e2e fixture"),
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
                let _ = ShowWindow(main, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    main,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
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
        let hwnd = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("fixture window");
        Fixture {
            hwnd,
            stop,
            join: Some(join),
        }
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
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let lines = lines.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let mut head = Vec::new();
                let header_end = loop {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                    if let Some(pos) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                // Drain the body (a planner request carries a screen image)
                // before answering, or the client sees a reset mid-upload.
                let headers = String::from_utf8_lossy(&head[..header_end]).to_ascii_lowercase();
                let content_length: usize = headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                let mut have = head.len() - header_end;
                while have < content_length {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    have += n;
                }
                let mut body = String::new();
                for line in &lines {
                    let delta =
                        serde_json::json!({"choices":[{"delta":{"content": format!("{line}\n")}}]});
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
    let _serial = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    bluemoon_core::coord::init_dpi_awareness();
    let fixture = Fixture::start();
    // Let the window settle.
    std::thread::sleep(std::time::Duration::from_millis(300));

    // Find the button through UIA once, to script the model with its centre.
    let engine = bluemoon_uia::engine::UiaEngine::spawn().expect("UIA engine");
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
    assert_eq!(
        password_el.value, None,
        "a password value must never be read"
    );
    for el in &table {
        assert!(
            !format!("{el:?}").contains(CANARY),
            "canary leaked in element {el:?}"
        );
    }
    // Acting on it by element is refused outright.
    let refused = engine.act(
        fixture.hwnd,
        &password_el,
        bluemoon_uia::tree::UiaAction::Press,
        None,
    );
    assert!(
        refused.is_err(),
        "pressing a password field must be refused, got {refused:?}"
    );

    // Real capture of the fixture's region, real UIA for its window.
    let region = bluemoon_core::types::Rect::new(150, 150, 420, 260);
    // The mock model sees the cropped region frame (origin 150,150, scale 1.0)
    // and emits coordinates in that screenshot's pixel space.
    let lines = vec![
        format!(
            "click {:.0} {:.0}",
            center.x - f64::from(region.x),
            center.y - f64::from(region.y)
        ),
        "done \"fixture ok\"".to_string(),
    ];
    let rt = tokio::runtime::Runtime::new().unwrap();
    let base = rt.block_on(mock_llm_server(lines));
    let provider = OpenAiCompat::new("mock-http:planner", base, None, Vec::new(), 30);

    let capture = bluemoon_capture::CaptureSession::start(bluemoon_capture::CaptureOptions {
        region: Some(region),
        fps: 10.0,
        ..Default::default()
    })
    .expect("capture session");

    let frames = LiveFrames::new(capture, Some(engine), Some(fixture.hwnd));
    let trace_dir = tempfile::tempdir().expect("trace dir");
    let trace = Arc::new(
        bluemoon_core::trace::TraceStore::open(trace_dir.path(), "s_e2e").expect("trace store"),
    );
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::Background).with_uia(),
        Box::new(frames),
        Some(trace),
        BrainConfig {
            max_turns: 3,
            max_seconds: 60.0,
            ..Default::default()
        },
        Box::new(DenyAll),
    );

    let before_cursor = current_cursor();
    let result = rt.block_on(brain.run("press the button in the fixture window"));
    assert_eq!(result.status, RunStatus::Done, "{result:?}");
    assert_eq!(result.summary, "fixture ok");

    // The button's handler ran... (15 s: a loaded machine can starve the
    // fixture's UI thread even though the UIA press already succeeded)
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !CLICKED.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        CLICKED.load(Ordering::SeqCst),
        "the fixture button must have been pressed"
    );
    // The press did not come from the pointer: at the moment the handler ran,
    // the cursor was either outside the button or stayed where it started.
    let at_press = CLICK_CURSOR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .expect("handler recorded the cursor");
    assert_not_pointer_click(&button.rect, before_cursor, at_press);

    // The canary never reached the trace either.
    let trace_text = std::fs::read_to_string(trace_dir.path().join("s_e2e").join("trace.jsonl"))
        .expect("trace file");
    assert!(!trace_text.contains(CANARY), "canary leaked into the trace");
    assert!(trace_text.contains("session"), "the trace has records");
}

#[test]
fn esc_twice_through_the_real_hooks_stops_the_brain() {
    use bluemoon_input::hooks::HookThread;
    use bluemoon_input::monitor::{HookState, UserMonitor, UserSignal};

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
    let now = bluemoon_input::hooks::now_ms();
    assert!(!state.on_escape(now), "one Esc is not a stop");
    assert!(
        state.on_escape(now + 80),
        "two Esc within a second stop everything"
    );

    // A brain mid-stream sees the flag and stops without finishing its plan.
    let rt = tokio::runtime::Runtime::new().unwrap();
    let provider = bluemoon_llm::mock::MockProvider::new(
        "mock:slow",
        vec![
            bluemoon_llm::mock::MockStep::Delay(std::time::Duration::from_millis(400)),
            bluemoon_llm::mock::MockStep::Text("click 1 2\n".into()),
        ],
    );
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::DryRun),
        Box::new(bluemoon_cli::brain::NoFrames),
        None,
        BrainConfig::default(),
        Box::new(DenyAll),
    )
    .with_stop(stop);
    let started = std::time::Instant::now();
    let r = rt.block_on(brain.run("x"));
    assert_eq!(r.status, RunStatus::Stopped, "{r:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "the stop must propagate quickly"
    );
    watcher.join().expect("watcher");
    drop(hooks);
}

/// The real `bluemoon.exe` drives this fixture: a separate process, the same
/// mock model, real capture, real UIA, background mode.
///
/// Prefers the release binary (`BLUEMOON_RELEASE_BIN`), falls back to the
/// debug one cargo built for this test run.
#[test]
fn the_real_binary_presses_the_fixture_button() {
    let _serial = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let bin = {
        let release = std::env::var("BLUEMOON_RELEASE_BIN")
            .ok()
            .map(std::path::PathBuf::from);
        match release {
            Some(p) if p.is_file() => p,
            _ => std::path::PathBuf::from(env!("CARGO_BIN_EXE_bluemoon")),
        }
    };
    assert!(bin.is_file(), "agent binary not found at {}", bin.display());

    // Physical pixels everywhere: UIA rects are only truthful once this
    // process is per-monitor DPI aware.
    bluemoon_core::coord::init_dpi_awareness();
    let fixture = Fixture::start();
    std::thread::sleep(std::time::Duration::from_millis(300));

    // Where is the button? (Cross-process UIA from this test process.)
    let engine = bluemoon_uia::engine::UiaEngine::spawn().expect("UIA engine");
    let table = engine.tree(fixture.hwnd, 150).expect("fixture tree");
    let button = table
        .iter()
        .find(|e| e.role == "Button" && e.name == "Press me")
        .expect("button in the fixture tree")
        .clone();
    let center = button.rect.center();

    // A mock model and a config the child process will read.
    // The child captures the full virtual desktop downscaled to max_edge=1280,
    // so the mock model emits coordinates in that downscaled screenshot's pixel space.
    let vd = bluemoon_core::coord::VirtualDesktop::current();
    let scale = (f64::from(vd.width.max(vd.height)) / 1280.0).max(1.0);
    let fx = (center.x - f64::from(vd.origin.x)) / scale;
    let fy = (center.y - f64::from(vd.origin.y)) / scale;
    let rt = tokio::runtime::Runtime::new().unwrap();
    let base = rt.block_on(mock_llm_server(vec![
        format!("click {fx:.0} {fy:.0}"),
        "done \"binary ok\"".to_string(),
    ]));
    let dir = tempfile::tempdir().expect("config dir");
    let config = dir.path().join("bluemoon.toml");
    std::fs::write(
        &config,
        format!(
            r#"
[model]
planner = "mock-http:planner"
decider = "local"
max_turns_hint = 3

[providers.mock-http]
kind = "openai-compatible"
base_url = "{base}"
key_env = ""

[safety]
confirm_risky = true
"#
        ),
    )
    .expect("write config");

    let own_exe = std::env::current_exe()
        .expect("current exe")
        .file_name()
        .expect("file name")
        .to_string_lossy()
        .into_owned();

    let before_cursor = current_cursor();
    let mut child = std::process::Command::new(&bin)
        .args([
            "run",
            "press the button in the fixture window",
            "--mode",
            "background",
            "--target-app",
            &own_exe,
            "--provider",
            "mock-http:planner",
            "--config",
            config.to_str().unwrap(),
            "--yes",
            "--max-turns",
            "3",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn bluemoon.exe");

    // Bounded wait: 120 s, then kill.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("bluemoon.exe did not finish within 120 s");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let mut out = String::new();
    if let Some(mut s) = child.stdout.take() {
        use std::io::Read;
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        use std::io::Read;
        let _ = s.read_to_string(&mut out);
    }
    assert!(status.success(), "bluemoon.exe failed ({status:?}):\n{out}");

    // The child pressed the button: the handler ran here.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !CLICKED.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        CLICKED.load(Ordering::SeqCst),
        "the child process must have pressed the button:\n{out}"
    );
    let at_press = CLICK_CURSOR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .expect("handler recorded the cursor");
    assert_not_pointer_click(&button.rect, before_cursor, at_press);
}

/// Window control really moves a real window on this machine.
#[test]
fn window_control_arranges_the_fixture() {
    let _serial = FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::start();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let before =
        bluemoon_core::winlist::find_window("Blue Moon e2e fixture").expect("fixture is listed");
    assert_eq!(before.hwnd, fixture.hwnd);

    bluemoon_core::winlist::arrange(fixture.hwnd, "left").expect("arrange left");
    std::thread::sleep(std::time::Duration::from_millis(200));
    let after = bluemoon_core::winlist::find_window("Blue Moon e2e fixture").expect("still listed");
    assert_ne!(after.rect, before.rect, "the window moved");
    assert!(
        after.rect.x <= before.rect.x,
        "left tile hugs the work-area edge: {after:?} vs {before:?}"
    );

    let corner = |name| {
        bluemoon_core::winlist::arrange(fixture.hwnd, name).expect("arrange corner");
        std::thread::sleep(std::time::Duration::from_millis(200));
        bluemoon_core::winlist::find_window("Blue Moon e2e fixture")
            .expect("still listed")
            .rect
    };
    let (first, last) = (corner("top-left"), corner("bottom-right"));
    assert!(last.x > first.x && last.y > first.y, "{first:?} {last:?}");
    // With one screen this says so. It never loses the window.
    let _ = bluemoon_core::winlist::arrange(fixture.hwnd, "next-screen");

    bluemoon_core::winlist::arrange(fixture.hwnd, "restore").expect("restore");
}
