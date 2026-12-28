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
    let _turn = the_persons_turn();
    ask()
}

/// The question after the person used the mouse during a task.
const GO_ON: &str = "You used the mouse, so I paused. Go on? Say yes or no.";
/// Silence for this long means no.
const GO_ON_TIME: Duration = Duration::from_secs(30);

/// Does the task go on after the person used the mouse or the keys?
pub fn wants_to_go_on(island: &bluemoon_overlay::Overlay) -> bool {
    while_asking(|| island.ask(GO_ON, GO_ON_TIME)) == Some(true)
}

/// The mouse and the keys are the person's until this is dropped, and for a
/// moment after it. Only Esc two times, or a stop, ends the task.
pub fn the_persons_turn() -> PersonsTurn {
    ASKING_UNTIL.store(u64::MAX, Ordering::SeqCst);
    PersonsTurn
}

pub struct PersonsTurn;

impl Drop for PersonsTurn {
    fn drop(&mut self) {
        let until = now_ms() + AFTER_ANSWER.as_millis() as u64;
        ASKING_UNTIL.store(until, Ordering::SeqCst);
    }
}

/// Run `work` until it ends, or until `is_over` is true. A model that is slow
/// or dead must not hold a "stop": the drop of `work` ends its request.
pub async fn unless<T>(
    is_over: impl Fn() -> bool,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    let watch = async {
        while !is_over() {
            tokio::time::sleep(LOOK).await;
        }
    };
    tokio::select! {
        biased;
        () = watch => None,
        done = work => Some(done),
    }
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
                let is_asking = is_asking();
                if is_asking {
                    monitor.clear_takeover();
                }
                // A move can arrive just after the line above: it counts neither.
                if let Some(text) = reason(monitor.signal(), stops_on_input && !is_asking) {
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

/// A model server that takes the question and then says nothing for 60 s. The
/// receiver gets one message when the caller ends the connection.
#[cfg(test)]
pub(crate) fn stalled_model() -> (
    Arc<dyn bluemoon_llm::ModelProvider>,
    std::sync::mpsc::Receiver<()>,
) {
    use std::io::Read;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    let (ended, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut call in server.incoming().flatten() {
            let ended = ended.clone();
            std::thread::spawn(move || {
                let _ = call.set_read_timeout(Some(Duration::from_secs(60)));
                while matches!(call.read(&mut [0; 4096]), Ok(n) if n > 0) {}
                let _ = ended.send(());
            });
        }
    });
    let model = bluemoon_llm::openai_compat::OpenAiCompat::new("fake:x", url, None, vec![], 60);
    (Arc::new(model), rx)
}

/// A desktop that only notes its tasks. Each of them has this status.
#[cfg(test)]
pub(crate) struct FakeDesktop {
    pub asked: Mutex<Vec<String>>,
    pub stops: AtomicU64,
    status: &'static str,
}

#[cfg(test)]
impl FakeDesktop {
    pub fn new(status: &'static str) -> Self {
        Self {
            asked: Mutex::default(),
            stops: AtomicU64::new(0),
            status,
        }
    }
}

#[cfg(test)]
impl bluemoon_mcp::DesktopControl for FakeDesktop {
    fn observe(&self) -> Result<bluemoon_mcp::Observation, String> {
        Err("no screen".into())
    }
    fn run_task(&self, text: &str, _: Option<String>, _: Option<String>) -> Result<u64, String> {
        self.asked.lock().push(text.into());
        Ok(self.asked.lock().len() as u64)
    }
    fn task_status(&self, id: u64) -> Result<bluemoon_mcp::TaskState, String> {
        self.tasks()?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or_else(|| "no task".into())
    }
    fn tasks(&self) -> Result<Vec<bluemoon_mcp::TaskState>, String> {
        let count = self.asked.lock().len() as u64;
        let task = |id| bluemoon_mcp::TaskState {
            id,
            status: self.status.into(),
            summary: String::new(),
        };
        Ok((1..=count).map(task).collect())
    }
    fn act(&self, _: &[String]) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn stop(&self) -> Result<(), String> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn set_mode(&self, _: &str) -> Result<String, String> {
        Ok(String::new())
    }
    fn decide(
        &self,
        _: &[bluemoon_mcp::DecisionQuestion],
    ) -> Result<Vec<bluemoon_mcp::DecisionAnswer>, String> {
        Err("no decider".into())
    }
}

/// A stop flag that gets set after `ms`.
#[cfg(test)]
pub(crate) fn stop_after(ms: u64) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        flag.store(true, Ordering::SeqCst);
    });
    stop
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

    #[test]
    fn in_the_persons_turn_only_esc_stops() {
        let stop = Arc::new(AtomicBool::new(false));
        let turn = the_persons_turn();
        let guard = Guard::watch(stop.clone(), true, 40);
        std::thread::sleep(Duration::from_millis(300));
        for _ in 0..20 {
            shared_state(40).on_user_click();
            shared_state(40).on_user_key();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!stop.load(Ordering::SeqCst), "{:?}", guard.why());
        shared_state(40).on_escape(1);
        shared_state(40).on_escape(2);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(guard.why(), Some(STOPPED));
        drop(guard);
        drop(turn);

        // After the turn, and its short end, a key is a takeover again.
        std::thread::sleep(AFTER_ANSWER + Duration::from_millis(100));
        let stop = Arc::new(AtomicBool::new(false));
        let guard = Guard::watch(stop.clone(), true, 40);
        std::thread::sleep(Duration::from_millis(300));
        shared_state(40).on_user_key();
        std::thread::sleep(Duration::from_millis(100));
        assert!(stop.load(Ordering::SeqCst), "{:?}", guard.why());
    }
}
