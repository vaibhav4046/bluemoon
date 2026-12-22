//! Low-level keyboard and mouse hooks on their own thread.
//!
//! The hooks are **listen-only**: they never swallow input, they only observe.
//! Physical events flip flags in the shared [`HookState`]; the agent's own
//! events (tagged with [`OUR_TAG`](crate::OUR_TAG) or marked injected) are
//! ignored, so Blue Moon can never trip over its own input.
//!
//! `WH_KEYBOARD_LL`/`WH_MOUSE_LL` hooks require a message pump on the
//! installing thread, which is why this lives in a dedicated thread. Dropping
//! the returned [`HookThread`] posts `WM_QUIT` and joins it, guaranteeing
//! `UnhookWindowsHookEx` on every exit path including panics.

use crate::monitor::HookState;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_QUIT,
};

/// The state the callbacks write into. One hook set per process.
static HOOK_STATE: OnceLock<Arc<HookState>> = OnceLock::new();

/// Milliseconds on a process-wide monotonic clock.
pub fn now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// A running hook thread. Drop it to unhook.
pub struct HookThread {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl HookThread {
    /// Install both hooks and wait until they are live.
    pub fn install(state: Arc<HookState>) -> Result<Self, String> {
        let _ = HOOK_STATE.set(state);
        let (tx, rx) = mpsc::channel::<Result<u32, String>>();
        let join = std::thread::Builder::new()
            .name("bluemoon-hooks".into())
            .spawn(move || hook_thread(tx))
            .map_err(|e| e.to_string())?;
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                join: Some(join),
            }),
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => {
                let _ = join.join();
                Err("hook thread did not start within 5 s".into())
            }
        }
    }
}

impl Drop for HookThread {
    fn drop(&mut self) {
        // Ask the pump to end; GetMessageW then returns 0 and the thread
        // unhooks both hooks before exiting.
        // SAFETY: PostThreadMessageW to a thread id we own.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn hook_thread(tx: mpsc::Sender<Result<u32, String>>) {
    // The hook handles are used only on this thread, so they live here.
    // SAFETY: standard hook installation on this thread; our callbacks match
    // the HOOKPROC signature.
    let (kb, ms) = unsafe {
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0);
        let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0);
        match (kb, ms) {
            (Ok(kb), Ok(ms)) => (kb, ms),
            (kb, ms) => {
                if let Ok(h) = kb {
                    let _ = UnhookWindowsHookEx(h);
                }
                if let Ok(h) = ms {
                    let _ = UnhookWindowsHookEx(h);
                }
                let _ = tx.send(Err("could not install low-level input hooks".into()));
                return;
            }
        }
    };
    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread_id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    let _ = tx.send(Ok(thread_id));

    let mut msg = MSG::default();
    loop {
        // SAFETY: standard message pump; returns 0 on WM_QUIT, -1 on error.
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if !r.as_bool() {
            break;
        }
    }

    // SAFETY: we installed these handles on this thread.
    unsafe {
        let _ = UnhookWindowsHookEx(kb);
        let _ = UnhookWindowsHookEx(ms);
    }
}

/// True when this event came from an agent (ours) rather than a human.
fn is_injected(extra_info: usize, injected_flag: bool) -> bool {
    injected_flag || extra_info == crate::OUR_TAG
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let injected = is_injected(kb.dwExtraInfo, kb.flags.contains(LLKHF_INJECTED));
        if !injected {
            if let Some(state) = HOOK_STATE.get() {
                let msg = wparam.0 as u32;
                let is_down = msg == 0x0100 || msg == 0x0104; // WM_KEYDOWN | WM_SYSKEYDOWN
                if is_down {
                    if kb.vkCode == 0x1B {
                        state.on_escape(now_ms());
                    } else if !matches!(kb.vkCode, 0x10..=0x12 | 0xA0..=0xA5) {
                        // Shift, Ctrl or Alt alone does nothing, and the right
                        // Ctrl key is the hold-to-talk key.
                        state.on_user_key();
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let injected = is_injected(ms.dwExtraInfo, ms.flags & LLMHF_INJECTED != 0);
        if !injected {
            if let Some(state) = HOOK_STATE.get() {
                match wparam.0 as u32 {
                    0x0200 => {
                        state.on_mouse_move(ms.pt.x, ms.pt.y);
                    }
                    // button down, wheel, x-button, h-wheel
                    0x0201 | 0x0204 | 0x0207 | 0x020A | 0x020B | 0x020E => state.on_user_click(),
                    _ => {}
                }
            }
        } else if wparam.0 as u32 == 0x0200 {
            if let Some(state) = HOOK_STATE.get() {
                state.on_own_move(ms.pt.x, ms.pt.y);
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Count of hook callback errors, for diagnostics.
static HOOK_ERRORS: AtomicU32 = AtomicU32::new(0);

pub fn hook_errors() -> u32 {
    HOOK_ERRORS.load(Ordering::Relaxed)
}
