//! Windows system tray & single-instance daemon (`bluemoon tray`).
//!
//! Runs the embedded web dashboard on loopback, optionally keeps the Direct2D
//! companion overlay alive, and anchors a notification-area icon backed by a
//! hidden message-only window (`HWND_MESSAGE`). A named Win32 mutex enforces
//! one tray daemon per user session.

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_core::Mode;
use std::sync::Arc;

/// Options for [`run_tray`].
#[derive(Debug, Clone)]
pub struct TrayOptions {
    pub bind: String,
    pub token: Option<String>,
    pub overlay: bool,
    /// Turn on hands-free voice at the start.
    pub voice: bool,
    /// A hosted model that is ready on this PC, to ask about on a first start.
    pub offer: Option<String>,
}

/// Build the compact Skydive Companion Popover URL from the dashboard root URL.
pub fn popover_url(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    format!("{trimmed}/?view=popover")
}

/// Attach `#token=<token>` URL fragment for zero-friction local browser pairing.
pub fn with_token_fragment(url: &str, token: &str) -> String {
    let clean = url.split('#').next().unwrap_or(url);
    if token.is_empty() {
        clean.to_string()
    } else {
        format!("{clean}#token={token}")
    }
}

/// Actions dispatched by the tray popup menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMenuAction {
    OpenPopover,
    OpenDashboard,
    ConnectAi,
    SetMode(Mode),
    StopTasks,
    ToggleOverlay,
    StartWithWindows,
    CheckForUpdates,
    Quit,
}

impl TrayMenuAction {
    pub const ID_OPEN_POPOVER: u16 = 1000;
    pub const ID_OPEN_DASHBOARD: u16 = 1001;
    pub const ID_CONNECT_AI: u16 = 1002;
    pub const ID_MODE_DRY_RUN: u16 = 1010;
    pub const ID_MODE_BACKGROUND: u16 = 1011;
    pub const ID_MODE_DRIVE: u16 = 1012;
    pub const ID_MODE_GUIDE: u16 = 1013;
    pub const ID_STOP_TASKS: u16 = 1020;
    pub const ID_TOGGLE_OVERLAY: u16 = 1021;
    pub const ID_START_WITH_WINDOWS: u16 = 1022;
    pub const ID_CHECK_FOR_UPDATES: u16 = 1023;
    pub const ID_QUIT: u16 = 1099;

    pub fn to_id(self) -> u16 {
        match self {
            TrayMenuAction::OpenPopover => Self::ID_OPEN_POPOVER,
            TrayMenuAction::OpenDashboard => Self::ID_OPEN_DASHBOARD,
            TrayMenuAction::ConnectAi => Self::ID_CONNECT_AI,
            TrayMenuAction::SetMode(Mode::DryRun) => Self::ID_MODE_DRY_RUN,
            TrayMenuAction::SetMode(Mode::Background) => Self::ID_MODE_BACKGROUND,
            TrayMenuAction::SetMode(Mode::Drive) => Self::ID_MODE_DRIVE,
            TrayMenuAction::SetMode(Mode::Guide) => Self::ID_MODE_GUIDE,
            TrayMenuAction::StopTasks => Self::ID_STOP_TASKS,
            TrayMenuAction::ToggleOverlay => Self::ID_TOGGLE_OVERLAY,
            TrayMenuAction::Quit => Self::ID_QUIT,
            TrayMenuAction::StartWithWindows => Self::ID_START_WITH_WINDOWS,
            TrayMenuAction::CheckForUpdates => Self::ID_CHECK_FOR_UPDATES,
        }
    }

    pub fn from_id(id: u16) -> Option<Self> {
        match id {
            Self::ID_OPEN_POPOVER => Some(Self::OpenPopover),
            Self::ID_OPEN_DASHBOARD => Some(Self::OpenDashboard),
            Self::ID_CONNECT_AI => Some(Self::ConnectAi),
            Self::ID_MODE_DRY_RUN => Some(Self::SetMode(Mode::DryRun)),
            Self::ID_MODE_BACKGROUND => Some(Self::SetMode(Mode::Background)),
            Self::ID_MODE_DRIVE => Some(Self::SetMode(Mode::Drive)),
            Self::ID_MODE_GUIDE => Some(Self::SetMode(Mode::Guide)),
            Self::ID_STOP_TASKS => Some(Self::StopTasks),
            Self::ID_START_WITH_WINDOWS => Some(Self::StartWithWindows),
            Self::ID_CHECK_FOR_UPDATES => Some(Self::CheckForUpdates),
            Self::ID_TOGGLE_OVERLAY => Some(Self::ToggleOverlay),
            Self::ID_QUIT => Some(Self::Quit),
            _ => None,
        }
    }
}

/// Default Win32 named mutex for the tray daemon.
pub const DEFAULT_MUTEX_NAME: &str = "Local\\BlueMoonSingleInstance";

/// Process-lifetime single-instance guard backed by a Win32 named mutex.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: isize,
}

impl SingleInstanceGuard {
    /// Acquire the default single-instance mutex.
    pub fn try_acquire() -> Result<Self, String> {
        Self::try_acquire_named(DEFAULT_MUTEX_NAME)
    }

    /// Acquire a named single-instance mutex (parameterized for tests).
    pub fn try_acquire_named(name: &str) -> Result<Self, String> {
        #[cfg(windows)]
        {
            use windows::core::HSTRING;
            use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
            use windows::Win32::System::Threading::CreateMutexW;

            let wide = HSTRING::from(name);
            // SAFETY: creates or opens a named kernel mutex; handle is checked
            // for ERROR_ALREADY_EXISTS and closed on Drop.
            let handle = unsafe { CreateMutexW(None, false, &wide) }
                .map_err(|e| format!("single-instance mutex failed: {e}"))?;
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err("Blue Moon is already running".to_string());
            }
            Ok(Self {
                handle: handle.0 as isize,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = name;
            Ok(Self {})
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.handle != 0 {
            // SAFETY: `self.handle` is a valid mutex handle owned by this guard.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(self.handle as *mut core::ffi::c_void),
                );
            }
            self.handle = 0;
        }
    }
}

fn random_token() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..48)
        .map(|_| rng.sample(rand::distributions::Alphanumeric) as char)
        .collect()
}

/// Start the single-instance tray daemon and block on the Win32 message loop.
pub fn run_tray(opts: TrayOptions, cfg: BlueMoonConfig) -> i32 {
    #[cfg(windows)]
    {
        win::run_tray_win(opts, cfg)
    }
    #[cfg(not(windows))]
    {
        let _ = (opts, cfg);
        eprintln!("bluemoon tray is Windows-only");
        2
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::desktop::LocalDesktop;
    use bluemoon_mcp::DesktopControl;
    use bluemoon_overlay::{CompanionState, Overlay};
    use std::cell::RefCell;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_SPACE,
    };
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, LoadIconW, LoadImageW,
        PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, TrackPopupMenu,
        TranslateMessage, HICON, HMENU, HWND_MESSAGE, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR,
        MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SM_CXSMICON, SM_CYSMICON,
        TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
        WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    };

    const WM_BLUEMOON_TRAY: u32 = WM_APP + 1;
    const TRAY_ICON_ID: u32 = 1;
    const HOTKEY_TALK_ID: i32 = 1;

    struct TrayContext {
        url: String,
        token: String,
        desktop: Arc<LocalDesktop>,
        overlay: Option<Arc<Overlay>>,
    }

    thread_local! {
        static TRAY_CTX: RefCell<Option<TrayContext>> = const { RefCell::new(None) };
    }

    fn open_url(url: &str) {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }

    fn open_popover(base_url: &str, token: &str) {
        let url = with_token_fragment(&popover_url(base_url), token);
        let edge_candidates = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ];
        let app_arg = format!("--app={url}");
        for exe in edge_candidates {
            if std::path::Path::new(exe).is_file()
                && std::process::Command::new(exe)
                    .args([&app_arg, "--window-size=392,700"])
                    .spawn()
                    .is_ok()
            {
                return;
            }
        }
        if std::process::Command::new("msedge.exe")
            .args([&app_arg, "--window-size=392,700"])
            .spawn()
            .is_err()
        {
            open_url(&url);
        }
    }

    fn trigger_talk_hotkey() {
        let target = TRAY_CTX.with(|c| {
            let guard = c.borrow();
            let ctx = guard.as_ref()?;
            if let Some(ov) = &ctx.overlay {
                ov.set_pill(CompanionState::Listening, "Listening (Ctrl+Shift+Space)");
            }
            Some((ctx.url.clone(), ctx.token.clone()))
        });
        if let Some((u, tok)) = target {
            open_popover(&u, &tok);
        }
    }

    fn build_and_track_menu(hwnd: HWND) -> Option<TrayMenuAction> {
        let (mode, has_overlay) = TRAY_CTX.with(|cell| {
            let guard = cell.borrow();
            match guard.as_ref() {
                Some(ctx) => (ctx.desktop.current_mode(), ctx.overlay.is_some()),
                None => (Mode::DryRun, false),
            }
        });

        // SAFETY: creating, populating and tracking a Win32 popup menu on this
        // window's owning thread, then destroying it before returning.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return None;
            };
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayMenuAction::ID_OPEN_POPOVER as usize,
                w!("Open Companion Popover"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayMenuAction::ID_OPEN_DASHBOARD as usize,
                w!("Open Full Studio"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayMenuAction::ID_CONNECT_AI as usize,
                w!("Connect your AI"),
            );
            let starts = if crate::autostart::is_on() {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            let _ = AppendMenuW(
                menu,
                MF_STRING | starts,
                TrayMenuAction::ID_START_WITH_WINDOWS as usize,
                w!("Start with Windows"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayMenuAction::ID_CHECK_FOR_UPDATES as usize,
                w!("Check for updates"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            for (m, id, label) in [
                (
                    Mode::DryRun,
                    TrayMenuAction::ID_MODE_DRY_RUN,
                    w!("Mode: Dry-run"),
                ),
                (
                    Mode::Background,
                    TrayMenuAction::ID_MODE_BACKGROUND,
                    w!("Mode: Background"),
                ),
                (
                    Mode::Drive,
                    TrayMenuAction::ID_MODE_DRIVE,
                    w!("Mode: Drive"),
                ),
                (
                    Mode::Guide,
                    TrayMenuAction::ID_MODE_GUIDE,
                    w!("Mode: Guide"),
                ),
            ] {
                let flags = MF_STRING | if mode == m { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(menu, flags, id as usize, label);
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayMenuAction::ID_STOP_TASKS as usize,
                w!("Stop active tasks"),
            );
            let overlay_flags = MF_STRING
                | if has_overlay {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(
                menu,
                overlay_flags,
                TrayMenuAction::ID_TOGGLE_OVERLAY as usize,
                w!("Companion overlay"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayMenuAction::ID_QUIT as usize,
                w!("Quit"),
            );

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                hwnd,
                None,
            );
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            if cmd.0 > 0 {
                TrayMenuAction::from_id(cmd.0 as u16)
            } else {
                None
            }
        }
    }

    fn dispatch_action(hwnd: HWND, action: TrayMenuAction) {
        match action {
            TrayMenuAction::OpenPopover => {
                let target = TRAY_CTX.with(|c| {
                    c.borrow()
                        .as_ref()
                        .map(|ctx| (ctx.url.clone(), ctx.token.clone()))
                });
                if let Some((u, tok)) = target {
                    open_popover(&u, &tok);
                }
            }
            TrayMenuAction::OpenDashboard => {
                let target = TRAY_CTX.with(|c| {
                    c.borrow()
                        .as_ref()
                        .map(|ctx| with_token_fragment(&ctx.url, &ctx.token))
                });
                if let Some(u) = target {
                    open_url(&u);
                }
            }
            TrayMenuAction::ConnectAi => {
                let target = TRAY_CTX.with(|c| {
                    c.borrow()
                        .as_ref()
                        .map(|ctx| with_token_fragment(&format!("{}connect", ctx.url), &ctx.token))
                });
                if let Some(u) = target {
                    open_url(&u);
                }
            }
            TrayMenuAction::SetMode(m) => {
                TRAY_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        let _ = ctx.desktop.set_mode(m.as_str());
                        if let Some(ov) = &ctx.overlay {
                            ov.set_pill(CompanionState::Idle, format!("Mode: {}", m.as_str()));
                        }
                    }
                });
            }
            TrayMenuAction::StopTasks => {
                TRAY_CTX.with(|c| {
                    if let Some(ctx) = c.borrow().as_ref() {
                        let _ = ctx.desktop.stop();
                        if let Some(ov) = &ctx.overlay {
                            ov.set_pill(CompanionState::Paused, "Tasks stopped");
                        }
                    }
                });
            }
            TrayMenuAction::ToggleOverlay => {
                TRAY_CTX.with(|c| {
                    if let Some(ctx) = c.borrow_mut().as_mut() {
                        if ctx.overlay.take().is_some() {
                            ctx.desktop.set_overlay(None);
                        } else if let Ok(ov) = Overlay::start() {
                            ov.set_orb(CompanionState::Idle);
                            let ov = Arc::new(ov);
                            ctx.desktop.set_overlay(Some(ov.clone()));
                            ctx.overlay = Some(ov);
                        }
                    }
                });
            }
            TrayMenuAction::StartWithWindows => {
                if let Err(e) = crate::autostart::set(!crate::autostart::is_on()) {
                    tracing::warn!("{e}");
                }
            }
            TrayMenuAction::CheckForUpdates => {
                let overlay = TRAY_CTX.with(|c| c.borrow().as_ref()?.overlay.clone());
                // The check waits for the network, so the menu must not wait.
                std::thread::spawn(move || {
                    let text = crate::update::check().unwrap_or_else(|e| e);
                    match overlay {
                        Some(ov) => ov.set_pill(CompanionState::Done, text.as_str()),
                        None => eprintln!("{text}"),
                    }
                });
            }
            TrayMenuAction::Quit => {
                TRAY_CTX.with(|c| {
                    if let Some(mut ctx) = c.borrow_mut().take() {
                        let _ = ctx.desktop.stop();
                        ctx.desktop.set_overlay(None);
                        drop(ctx.overlay.take());
                    }
                });
                // SAFETY: destroys our own message-only window and exits the loop.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                    PostQuitMessage(0);
                }
            }
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_BLUEMOON_TRAY => {
                let event = (lp.0 as u32) & 0xFFFF;
                if event == WM_LBUTTONUP {
                    dispatch_action(hwnd, TrayMenuAction::OpenPopover);
                } else if matches!(event, WM_RBUTTONUP | WM_CONTEXTMENU) {
                    if let Some(action) = build_and_track_menu(hwnd) {
                        dispatch_action(hwnd, action);
                    }
                }
                LRESULT(0)
            }
            WM_HOTKEY if wp.0 == HOTKEY_TALK_ID as usize => {
                trigger_talk_hotkey();
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = UnregisterHotKey(hwnd, HOTKEY_TALK_ID);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    fn write_tip(dst: &mut [u16; 128], text: &str) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let n = wide.len().min(dst.len() - 1);
        dst[..n].copy_from_slice(&wide[..n]);
        dst[n] = 0;
    }

    /// The Blue Moon icon built into this program (resource 1, see build.rs), at the
    /// tray's own size, so Windows does not shrink a large icon and blur the dots.
    // 1 is the resource number (MAKEINTRESOURCE), not an address: a "dangling" u16 pointer would be 2.
    #[allow(clippy::manual_dangling_ptr)]
    fn app_icon() -> HICON {
        unsafe {
            GetModuleHandleW(None)
                .and_then(|module| {
                    LoadImageW(
                        HINSTANCE(module.0),
                        PCWSTR(1 as *const u16),
                        IMAGE_ICON,
                        GetSystemMetrics(SM_CXSMICON),
                        GetSystemMetrics(SM_CYSMICON),
                        LR_DEFAULTCOLOR,
                    )
                })
                .map(|handle| HICON(handle.0))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default()
        }
    }

    /// Ask one time before a hosted model gets anything. An answer is saved, so
    /// the next start does not ask. Silence is a no that is not saved.
    fn offer_model(spec: &str, overlay: &Overlay, desktop: &LocalDesktop) {
        let question = format!("Use {spec}? It gets your commands and screen.");
        let wait = std::time::Duration::from_secs(60);
        let Some(yes) = overlay.ask(&question, wait) else {
            return;
        };
        if yes {
            if let Err(e) = desktop.set_planner(spec) {
                eprintln!("cannot use {spec}: {e}");
                return;
            }
        }
        let planner = desktop.current_planner().unwrap_or_default();
        let folder = crate::memory::folder();
        if let Some(Err(e)) = folder.map(|d| crate::start::save_choice(&d, &planner)) {
            eprintln!("cannot save the settings: {e}");
        }
    }

    pub fn run_tray_win(opts: TrayOptions, cfg: BlueMoonConfig) -> i32 {
        let addr: std::net::SocketAddr = match opts.bind.parse() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("bad address {:?}: {e}", opts.bind);
                return 2;
            }
        };
        if !addr.ip().is_loopback() {
            eprintln!(
                "refusing to serve on non-loopback {addr}: the desktop behind this is powerful"
            );
            return 2;
        }

        let _guard = match SingleInstanceGuard::try_acquire() {
            Ok(g) => g,
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        };

        let rt = match tokio::runtime::Runtime::new() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("tokio runtime: {e}");
                return 1;
            }
        };

        let listener = match rt.block_on(tokio::net::TcpListener::bind(addr)) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("cannot listen on {addr}: {e}");
                return 2;
            }
        };
        let bound_addr = listener.local_addr().unwrap_or(addr);
        let url = format!("http://{bound_addr}/");
        let token = opts.token.unwrap_or_else(random_token);
        let desktop = Arc::new(LocalDesktop::new(cfg.clone()));
        // Tray defaults to interactive Control (drive) mode with Safety Gate active.
        let _ = desktop.set_mode("drive");
        let state = Arc::new(bluemoon_mcp::dashboard::DashboardState {
            desktop: desktop.clone(),
            token: token.clone(),
            runs_dir: bluemoon_core::trace::TraceStore::default_dir(),
            cfg,
        });
        let app = bluemoon_mcp::dashboard::router(state);
        rt.spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let overlay = if opts.overlay {
            match Overlay::start() {
                Ok(ov) => {
                    ov.set_orb(CompanionState::Idle);
                    let ov = Arc::new(ov);
                    desktop.set_overlay(Some(ov.clone()));
                    Some(ov)
                }
                Err(e) => {
                    eprintln!("companion overlay unavailable: {e}");
                    None
                }
            }
        } else {
            None
        };

        if opts.voice {
            if let Err(e) = desktop.clone().set_dictation("handsfree") {
                eprintln!("voice: {e}");
            }
        }
        if let (Some(spec), Some(ov)) = (opts.offer, overlay.clone()) {
            let desktop = desktop.clone();
            std::thread::spawn(move || offer_model(&spec, &ov, desktop.as_ref()));
        }
        eprintln!("Blue Moon tray active: {}#token={token}", url);
        eprintln!("token for actions (auto-paired when launched from tray): {token}");

        TRAY_CTX.with(|c| {
            *c.borrow_mut() = Some(TrayContext {
                url,
                token,
                desktop,
                overlay,
            });
        });

        // SAFETY: register a hidden message-only window, attach the Shell tray
        // icon, pump Win32 messages until Quit, and remove the icon on exit.
        unsafe {
            let Ok(hinst) = GetModuleHandleW(None) else {
                eprintln!("GetModuleHandleW failed");
                return 1;
            };
            let class = w!("BlueMoonTrayWindow");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: windows::Win32::Foundation::HINSTANCE(hinst.0),
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from("Blue Moon Tray"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                HMENU::default(),
                windows::Win32::Foundation::HINSTANCE(hinst.0),
                None,
            ) else {
                eprintln!("CreateWindowExW failed");
                return 1;
            };

            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: TRAY_ICON_ID,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: WM_BLUEMOON_TRAY,
                hIcon: app_icon(),
                ..Default::default()
            };
            write_tip(&mut nid.szTip, "Blue Moon - Voice & Screen Agent");
            if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                eprintln!("Shell_NotifyIconW(NIM_ADD) failed");
                let _ = DestroyWindow(hwnd);
                return 1;
            }
            if RegisterHotKey(
                hwnd,
                HOTKEY_TALK_ID,
                MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
                u32::from(VK_SPACE.0),
            )
            .is_err()
            {
                eprintln!("global talk hotkey Ctrl+Shift+Space is held by another app");
            }

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            TRAY_CTX.with(|c| {
                if let Some(mut ctx) = c.borrow_mut().take() {
                    let _ = ctx.desktop.stop();
                    ctx.desktop.set_overlay(None);
                    drop(ctx.overlay.take());
                }
            });
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_guard_blocks_second_acquire_and_releases_on_drop() {
        let name = format!("Local\\BlueMoonTestMutex_{}", uuid::Uuid::new_v4().simple());
        let first =
            SingleInstanceGuard::try_acquire_named(&name).expect("first acquire must succeed");
        if cfg!(windows) {
            let second = SingleInstanceGuard::try_acquire_named(&name);
            assert!(
                second.is_err(),
                "second acquire must fail while first is alive"
            );
        }
        drop(first);
        let third = SingleInstanceGuard::try_acquire_named(&name)
            .expect("re-acquire after drop must succeed");
        drop(third);
    }

    #[test]
    fn menu_action_ids_roundtrip() {
        let actions = [
            TrayMenuAction::OpenPopover,
            TrayMenuAction::OpenDashboard,
            TrayMenuAction::SetMode(Mode::DryRun),
            TrayMenuAction::SetMode(Mode::Background),
            TrayMenuAction::SetMode(Mode::Drive),
            TrayMenuAction::SetMode(Mode::Guide),
            TrayMenuAction::StopTasks,
            TrayMenuAction::ToggleOverlay,
            TrayMenuAction::Quit,
        ];
        for a in actions {
            assert_eq!(TrayMenuAction::from_id(a.to_id()), Some(a));
        }
        assert_eq!(TrayMenuAction::from_id(0), None);
        assert_eq!(TrayMenuAction::from_id(9999), None);
    }

    #[test]
    fn popover_url_adds_view_query_cleanly() {
        assert_eq!(
            popover_url("http://127.0.0.1:8765/"),
            "http://127.0.0.1:8765/?view=popover"
        );
        assert_eq!(
            popover_url("http://127.0.0.1:8765"),
            "http://127.0.0.1:8765/?view=popover"
        );
    }
}
