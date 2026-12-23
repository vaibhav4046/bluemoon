//! Shared state between the hook thread and the session.
//!
//! The hooks never block the session: they flip atomics, and the session polls
//! them before every command and between brain messages. `Esc` twice within
//! one second stops everything; any physical mouse move past the deadzone or
//! key press is a takeover.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::Arc;

/// The window in which a second Esc counts as "stop everything".
pub const ESC_WINDOW_MS: u64 = 1000;

/// What the user did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserSignal {
    /// The user moved the mouse or typed: pause the agent.
    Takeover,
    /// Esc twice: stop everything now.
    Stop,
}

/// State written by the hook callbacks, read by the session.
#[derive(Debug)]
pub struct HookState {
    stop: AtomicBool,
    takeover: AtomicBool,
    esc_last_ms: AtomicU64,
    last_mouse: Mutex<(i32, i32)>,
    /// How far the pointer may drift (assistive devices need a bigger box).
    deadzone_px: AtomicI32,
}

impl HookState {
    pub fn new(deadzone_px: i32) -> Self {
        Self {
            stop: AtomicBool::new(false),
            takeover: AtomicBool::new(false),
            esc_last_ms: AtomicU64::new(u64::MAX),
            last_mouse: Mutex::new((i32::MIN, i32::MIN)),
            deadzone_px: AtomicI32::new(deadzone_px.max(1)),
        }
    }

    pub fn deadzone_px(&self) -> i32 {
        self.deadzone_px.load(Ordering::SeqCst)
    }

    pub fn set_deadzone_px(&self, deadzone_px: i32) {
        self.deadzone_px.store(deadzone_px.max(1), Ordering::SeqCst);
    }

    /// Record one Esc key-down at `now_ms`. Returns true if this one stops.
    pub fn on_escape(&self, now_ms: u64) -> bool {
        let last = self.esc_last_ms.swap(now_ms, Ordering::SeqCst);
        let stop = last != u64::MAX && now_ms.saturating_sub(last) <= ESC_WINDOW_MS;
        if stop {
            self.stop.store(true, Ordering::SeqCst);
        }
        stop
    }

    /// Record a pointer position; true if it moved past the deadzone.
    pub fn on_mouse_move(&self, x: i32, y: i32) -> bool {
        let mut last = self.last_mouse.lock();
        let moved = if last.0 == i32::MIN {
            false
        } else {
            let dx = i64::from(x - last.0);
            let dy = i64::from(y - last.1);
            let dz = i64::from(self.deadzone_px());
            dx * dx + dy * dy > dz * dz
        };
        // The start point stays, so a slow move also adds up.
        if moved || last.0 == i32::MIN {
            *last = (x, y);
        }
        if moved {
            self.takeover.store(true, Ordering::SeqCst);
        }
        moved
    }

    /// The agent moved the pointer. The next move of the user starts here.
    pub fn on_own_move(&self, x: i32, y: i32) {
        *self.last_mouse.lock() = (x, y);
    }

    pub fn on_user_key(&self) {
        self.takeover.store(true, Ordering::SeqCst);
    }

    pub fn on_user_click(&self) {
        self.takeover.store(true, Ordering::SeqCst);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub fn is_takeover(&self) -> bool {
        self.takeover.load(Ordering::SeqCst)
    }

    /// Forget a takeover once the session has paused for it.
    pub fn clear_takeover(&self) {
        self.takeover.store(false, Ordering::SeqCst);
    }

    pub fn reset(&self) {
        self.stop.store(false, Ordering::SeqCst);
        self.takeover.store(false, Ordering::SeqCst);
        self.esc_last_ms.store(u64::MAX, Ordering::SeqCst);
        *self.last_mouse.lock() = (i32::MIN, i32::MIN);
    }
}

/// The session's handle on the hook state.
#[derive(Debug, Clone)]
pub struct UserMonitor {
    state: Arc<HookState>,
}

impl UserMonitor {
    pub fn new(deadzone_px: i32) -> Self {
        Self {
            state: Arc::new(HookState::new(deadzone_px)),
        }
    }

    /// Wrap an existing state (the hook thread owns the same Arc).
    pub fn from_state(state: Arc<HookState>) -> Self {
        Self { state }
    }

    pub fn state(&self) -> Arc<HookState> {
        self.state.clone()
    }

    /// What the user did since this was last cleared, if anything.
    pub fn signal(&self) -> Option<UserSignal> {
        if self.state.is_stopped() {
            Some(UserSignal::Stop)
        } else if self.state.is_takeover() {
            Some(UserSignal::Takeover)
        } else {
            None
        }
    }

    pub fn clear_takeover(&self) {
        self.state.clear_takeover();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_escapes_within_a_second_stop() {
        let s = HookState::new(12);
        assert!(!s.on_escape(1000));
        assert!(s.on_escape(1800));
        assert!(s.is_stopped());
    }

    #[test]
    fn slow_escapes_do_not_stop() {
        let s = HookState::new(12);
        assert!(!s.on_escape(1000));
        assert!(!s.on_escape(2500));
        assert!(!s.is_stopped());
    }

    #[test]
    fn mouse_move_past_deadzone_is_takeover() {
        let s = HookState::new(10);
        assert!(!s.on_mouse_move(100, 100)); // first report just sets the origin
        assert!(!s.on_mouse_move(105, 103)); // inside the deadzone
        assert!(!s.is_takeover());
        assert!(s.on_mouse_move(130, 100));
        assert!(s.is_takeover());
    }

    #[test]
    fn a_slow_move_adds_up_and_the_agent_does_not_count() {
        let s = HookState::new(10);
        s.on_mouse_move(0, 0);
        for x in 1..=9 {
            assert!(!s.on_mouse_move(x, 0));
        }
        assert!(s.on_mouse_move(12, 0));
        s.clear_takeover();
        s.on_own_move(500, 500);
        assert!(!s.on_mouse_move(503, 500));
        assert!(!s.is_takeover());
    }

    #[test]
    fn assistive_deadzone_tolerates_drift() {
        let s = HookState::new(40);
        s.on_mouse_move(0, 0);
        assert!(!s.on_mouse_move(30, 20));
        assert!(!s.is_takeover());
    }

    #[test]
    fn monitor_reports_and_clears() {
        let m = UserMonitor::new(10);
        assert_eq!(m.signal(), None);
        m.state().on_user_key();
        assert_eq!(m.signal(), Some(UserSignal::Takeover));
        m.clear_takeover();
        assert_eq!(m.signal(), None);
        m.state().reset();
    }

    #[test]
    fn stop_beats_takeover() {
        let m = UserMonitor::new(10);
        m.state().on_user_click();
        m.state().on_escape(1000);
        m.state().on_escape(1100);
        assert_eq!(m.signal(), Some(UserSignal::Stop));
    }
}
