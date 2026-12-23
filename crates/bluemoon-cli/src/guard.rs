//! The user is always first. While the agent works, a press of Esc two times
//! stops it, and so does the user's own mouse or keyboard.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bluemoon_input::monitor::{HookState, UserMonitor, UserSignal};

/// Time between two looks. A person does not notice it.
const LOOK: Duration = Duration::from_millis(15);

/// After an answer in a dialog, the hand of the user still moves the mouse.
const AFTER_ANSWER: Duration = Duration::from_millis(1500);
/// Until this time, in ms since the start, the mouse belongs to a dialog.
static ASKING_UNTIL: AtomicU64 = AtomicU64::new(0);

pub const STOPPED: &str = "Stopped.";
pub const TOOK_OVER: &str = "You took over, so I stopped.";

/// What a signal means for a task. In background mode the user keeps working,
/// so only Esc stops it.
fn reason(signal: Option<UserSignal>, stops_on_input: bool) -> Option<&'static str> {
    match signal? {
        UserSignal::Stop => Some(STOPPED),
        UserSignal::Takeover => stops_on_input.then_some(TOOK_OVER),
    }
}

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn is_asking() -> bool {
    now_ms() < ASKING_UNTIL.load(Ordering::SeqCst)
}

/// Ask the user something while a task runs. The click on the answer is not a
/// takeover. Esc two times still stops the task.
pub fn while_asking<T>(ask: impl FnOnce() -> T) -> T {
    ASKING_UNTIL.store(u64::MAX, Ordering::SeqCst);
    let answer = ask();
    let until = now_ms() + AFTER_ANSWER.as_millis() as u64;
    ASKING_UNTIL.store(until, Ordering::SeqCst);
    answer
}

/// Watches the user until it goes away.
pub struct Guard {
    done: Arc<AtomicBool>,
    why: Arc<Mutex<Option<&'static str>>>,
}

impl Guard {
    /// Set `stop` when the user stops the task or takes over.
    /// `tolerance` is how far the pointer can drift with no effect.
    pub fn watch(stop: Arc<AtomicBool>, stops_on_input: bool, tolerance: i32) -> Self {
        let state = shared_state(tolerance);
        state.reset();
        let done = Arc::new(AtomicBool::new(false));
        let why = Arc::new(Mutex::new(None));
        let (over, said) = (done.clone(), why.clone());
        std::thread::spawn(move || {
            #[cfg(windows)]
            let _hooks = match bluemoon_input::hooks::HookThread::install(state.clone()) {
                Ok(hooks) => hooks,
                Err(e) => {
                    // Without a way to stop it, the agent must not work.
                    eprintln!("cannot watch for Esc: {e}");
                    *said.lock() = Some("I cannot watch for your stop key, so I did not start.");
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
            };
            let monitor = UserMonitor::from_state(state);
            while !over.load(Ordering::SeqCst) {
                if is_asking() {
                    monitor.clear_takeover();
                }
                if let Some(text) = reason(monitor.signal(), stops_on_input) {
                    *said.lock() = Some(text);
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(LOOK);
            }
        });
        Self { done, why }
    }

    /// Why the user stopped the task, if that occurred.
    pub fn why(&self) -> Option<&'static str> {
        *self.why.lock()
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
    }
}

/// Effective pointer drift tolerance from `pointer_tolerance_mode` and px knob.
pub fn effective_tolerance_px(mode: &str, configured_px: i32) -> i32 {
    if mode.eq_ignore_ascii_case("assistive") {
        configured_px.max(120)
    } else {
        configured_px.max(1)
    }
}

/// The hooks write in one place for the whole program. Updates deadzone live.
fn shared_state(tolerance: i32) -> Arc<HookState> {
    static STATE: std::sync::OnceLock<Arc<HookState>> = std::sync::OnceLock::new();
    let state = STATE
        .get_or_init(|| Arc::new(HookState::new(tolerance)))
        .clone();
    state.set_deadzone_px(tolerance);
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hands_of_the_user_stop_the_agent() {
        assert_eq!(reason(Some(UserSignal::Takeover), true), Some(TOOK_OVER));
        assert_eq!(reason(Some(UserSignal::Takeover), false), None);
        assert_eq!(reason(Some(UserSignal::Stop), false), Some(STOPPED));
        assert_eq!(reason(None, true), None);
    }

    #[test]
    fn a_signal_sets_the_stop_flag_quickly() {
        // First: a click on the answer of a dialog is not a takeover.
        let stop = Arc::new(AtomicBool::new(false));
        let guard = Guard::watch(stop.clone(), true, 40);
        std::thread::sleep(Duration::from_millis(300));
        if guard.why().is_none() {
            while_asking(|| {
                shared_state(40).on_user_click();
                std::thread::sleep(Duration::from_millis(100));
            });
            assert!(!stop.load(Ordering::SeqCst));
        }
        ASKING_UNTIL.store(0, Ordering::SeqCst);
        drop(guard);
        std::thread::sleep(Duration::from_millis(100));

        let stop = Arc::new(AtomicBool::new(false));
        let guard = Guard::watch(stop.clone(), true, 40);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!stop.load(Ordering::SeqCst) || guard.why().is_some());
        shared_state(40).on_user_key();
        std::thread::sleep(Duration::from_millis(100));
        assert!(stop.load(Ordering::SeqCst));
        assert!(guard.why().is_some());
    }
}
