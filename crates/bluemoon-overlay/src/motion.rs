//! Pure companion-orb animation: state transitions, shimmer rings, spinner
//! arcs, a done burst and an error shake. Kept free of Win32 so every curve is
//! unit-tested; the overlay only turns an `OrbFrame` into Direct2D calls.

use crate::ink::CompanionState;

/// Cross-fade duration between two orb states.
pub const TRANSITION_MS: u64 = 260;
/// Error-shake duration (three decaying oscillations).
pub const SHAKE_MS: u64 = 420;
/// Done burst ring duration.
pub const DONE_BURST_MS: u64 = 700;
/// Listening breathing period.
pub const BREATH_MS: u64 = 1600;
/// Thinking spinner turn.
pub const THINK_TURN_MS: u64 = 1100;
/// Working spinner turn (faster than thinking).
pub const WORK_TURN_MS: u64 = 800;
/// Working trailing ring cycle.
pub const TRAIL_MS: u64 = 900;

/// A linear RGB color in 0..=1, used for cross-fading state colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Rgb {
    pub fn from_hex(hex: &str) -> Self {
        let h = hex.trim().trim_start_matches('#');
        let parse = |range: std::ops::Range<usize>| {
            h.get(range)
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .unwrap_or(255) as f32
                / 255.0
        };
        Self {
            r: parse(0..2),
            g: parse(2..4),
            b: parse(4..6),
        }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        if t <= 0.0 {
            return self;
        }
        if t >= 1.0 {
            return other;
        }
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }
}

/// One frame of the orb, in local drawing coordinates relative to its base.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbFrame {
    /// Blended state color.
    pub color: Rgb,
    /// Disc radius multiplier (pops during a state transition).
    pub radius_scale: f32,
    /// Extra pixels added to the disc radius for the soft ring.
    pub ring_radius: f32,
    /// Alpha of the soft ring.
    pub ring_alpha: f32,
    /// Extra pixels for the outer trailing/shimmer ring.
    pub trail_radius: f32,
    /// Alpha of the trailing ring.
    pub trail_alpha: f32,
    /// Shake offset in pixels.
    pub offset_x: f32,
    /// Shake offset in pixels.
    pub offset_y: f32,
    /// Spinner arc start angle, radians.
    pub arc_angle: f32,
    /// Spinner arc sweep, radians (0 = no arc).
    pub arc_sweep: f32,
    /// Alpha of the spinner arc.
    pub arc_alpha: f32,
}

impl OrbFrame {
    /// The static frame for a settled state (also the reduced-motion frame
    /// except for the ring, which is suppressed when animations are off).
    fn settled(_state: CompanionState, color: Rgb, ring: bool) -> Self {
        Self {
            color,
            radius_scale: 1.0,
            ring_radius: 5.0,
            ring_alpha: if ring { 0.35 } else { 0.0 },
            trail_radius: 0.0,
            trail_alpha: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
            arc_angle: 0.0,
            arc_sweep: 0.0,
            arc_alpha: 0.0,
        }
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn frac(now_ms: u64, period_ms: u64) -> f32 {
    if period_ms == 0 {
        return 0.0;
    }
    (now_ms % period_ms) as f32 / period_ms as f32
}

/// Stateful animator: remembers the color it is leaving and when the latest
/// transition started. Callers pass monotonic milliseconds so tests can drive
/// it deterministically.
#[derive(Debug, Clone)]
pub struct OrbAnimator {
    from: Rgb,
    state: CompanionState,
    started_ms: u64,
    transitioning: bool,
}

impl OrbAnimator {
    pub fn new(state: CompanionState, now_ms: u64) -> Self {
        Self {
            from: Rgb::from_hex(state.color()),
            state,
            started_ms: now_ms,
            transitioning: false,
        }
    }

    pub fn state(&self) -> CompanionState {
        self.state
    }

    /// Change the target state. Re-setting the current target is a no-op; an
    /// interrupted transition starts from the exact color on screen so there
    /// is no jump.
    pub fn set_state(&mut self, state: CompanionState, now_ms: u64) {
        if state == self.state {
            return;
        }
        let current = self.frame(now_ms, true).color;
        self.from = current;
        self.state = state;
        self.started_ms = now_ms;
        self.transitioning = true;
    }

    fn transition_t(&self, now_ms: u64) -> f32 {
        if !self.transitioning {
            return 1.0;
        }
        let elapsed = now_ms.saturating_sub(self.started_ms);
        (elapsed as f32 / TRANSITION_MS as f32).clamp(0.0, 1.0)
    }

    /// Compute the frame at `now_ms`. With `animate == false` (Windows
    /// animation effects disabled or reduced motion) the target state is
    /// returned immediately: no ring, no shake, no spinner.
    pub fn frame(&self, now_ms: u64, animate: bool) -> OrbFrame {
        let target = Rgb::from_hex(self.state.color());
        if !animate {
            return OrbFrame::settled(self.state, target, false);
        }

        let p = self.transition_t(now_ms);
        let elapsed = now_ms.saturating_sub(self.started_ms);
        let mut frame =
            OrbFrame::settled(self.state, self.from.lerp(target, ease_out_cubic(p)), true);

        // Pop the disc while the colors cross-fade.
        frame.radius_scale = 1.0 + 0.20 * (std::f32::consts::PI * p).sin();

        // Transition shockwave: a ring leaving the disc.
        if p < 1.0 {
            frame.trail_radius = 6.0 + 18.0 * ease_out_cubic(p);
            frame.trail_alpha = 0.50 * (1.0 - p);
        }

        match self.state {
            CompanionState::Idle | CompanionState::Paused => {}
            CompanionState::Listening => {
                let breath = 0.5 - 0.5 * (std::f32::consts::TAU * frac(now_ms, BREATH_MS)).cos();
                frame.ring_radius = 5.0 + 4.0 * breath;
                frame.ring_alpha = 0.35 + 0.25 * breath;
            }
            CompanionState::Thinking => {
                frame.ring_alpha = 0.30;
                frame.arc_angle = std::f32::consts::TAU * frac(now_ms, THINK_TURN_MS);
                frame.arc_sweep = 1.55;
                frame.arc_alpha = 0.90;
            }
            CompanionState::Working => {
                frame.ring_alpha = 0.30;
                frame.arc_angle = std::f32::consts::TAU * frac(now_ms, WORK_TURN_MS);
                frame.arc_sweep = 2.15;
                frame.arc_alpha = 0.95;
                let phase = frac(now_ms, TRAIL_MS);
                frame.trail_radius = 6.0 + 11.0 * phase;
                frame.trail_alpha = frame.trail_alpha.max(0.34 * (1.0 - phase));
            }
            CompanionState::Waiting => {
                // A wide, slow ring: it asks for the person until it ends.
                let breath = 0.5 - 0.5 * (std::f32::consts::TAU * frac(now_ms, BREATH_MS)).cos();
                frame.ring_radius = 5.0 + 9.0 * breath;
                frame.ring_alpha = 0.90 - 0.45 * breath;
            }
            CompanionState::Error => {
                if elapsed < SHAKE_MS {
                    let q = elapsed as f32 / SHAKE_MS as f32;
                    let decay = 1.0 - q;
                    frame.offset_x = (q * std::f32::consts::TAU * 3.0).sin() * 6.0 * decay;
                    frame.ring_radius = 5.0 + 4.0 * q;
                    frame.ring_alpha = 0.35 + 0.40 * decay;
                }
            }
            CompanionState::Done => {
                if elapsed < DONE_BURST_MS {
                    let q = elapsed as f32 / DONE_BURST_MS as f32;
                    let burst = 5.0 + 16.0 * ease_out_cubic(q);
                    frame.ring_radius = burst;
                    frame.ring_alpha = frame.ring_alpha.max(0.65 * (1.0 - q));
                }
            }
        }
        frame
    }

    /// Whether a repaint timer is still needed at `now_ms`. Idle, Paused and
    /// settled Done/Error states return false so the overlay stops ticking.
    pub fn needs_animation(&self, now_ms: u64, animate: bool) -> bool {
        if !animate {
            return false;
        }
        if self.transition_t(now_ms) < 1.0 {
            return true;
        }
        let elapsed = now_ms.saturating_sub(self.started_ms);
        match self.state {
            CompanionState::Listening
            | CompanionState::Thinking
            | CompanionState::Working
            | CompanionState::Waiting => true,
            CompanionState::Error => elapsed < SHAKE_MS,
            CompanionState::Done => elapsed < DONE_BURST_MS,
            CompanionState::Idle | CompanionState::Paused => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_rgb(hex: &str) -> Rgb {
        Rgb::from_hex(hex)
    }

    #[test]
    fn hex_parses_and_crossfades() {
        let a = Rgb::from_hex("#000000");
        let b = Rgb::from_hex("#ffffff");
        assert!((a.r - 0.0).abs() < 1e-6);
        assert!((b.r - 1.0).abs() < 1e-6);
        let mid = a.lerp(b, 0.5);
        assert!((mid.r - 0.5).abs() < 1e-6);
        // Clamps outside 0..1.
        assert!((a.lerp(b, 2.0).g - 1.0).abs() < 1e-6);
        assert!((a.lerp(b, -1.0).g - 0.0).abs() < 1e-6);
    }

    #[test]
    fn transition_blends_then_settles() {
        let mut anim = OrbAnimator::new(CompanionState::Idle, 0);
        anim.set_state(CompanionState::Working, 1000);
        let from = hex_rgb(CompanionState::Idle.color());
        let to = hex_rgb(CompanionState::Working.color());
        let at_start = anim.frame(1000, true);
        assert_eq!(at_start.color, from);
        assert_eq!(anim.frame(1000 + TRANSITION_MS, true).color, to);
        let mid = anim.frame(1000 + TRANSITION_MS / 2, true);
        assert_ne!(mid.color, from);
        assert_ne!(mid.color, to);
        // Color is strictly between the endpoints on every channel that moved.
        if (from.r - to.r).abs() > 0.01 {
            assert!(mid.color.r > from.r.min(to.r) && mid.color.r < from.r.max(to.r));
        }
        // Pop happens mid-transition only.
        let before = anim.frame(1000 + TRANSITION_MS, true);
        assert!((before.radius_scale - 1.0).abs() < 1e-6);
        assert!(mid.radius_scale > 1.05);
    }

    #[test]
    fn interrupted_transition_starts_from_current_color() {
        let mut anim = OrbAnimator::new(CompanionState::Idle, 0);
        anim.set_state(CompanionState::Done, 100);
        let mid_time = 100 + TRANSITION_MS / 2;
        let mid_color = anim.frame(mid_time, true).color;
        anim.set_state(CompanionState::Error, mid_time);
        let restarted = anim.frame(mid_time, true);
        assert_eq!(restarted.color, mid_color, "no visual jump on retarget");
        let end = anim.frame(mid_time + TRANSITION_MS, true);
        assert_eq!(end.color, hex_rgb(CompanionState::Error.color()));
    }

    #[test]
    fn setting_same_state_is_a_noop() {
        let mut anim = OrbAnimator::new(CompanionState::Thinking, 50);
        anim.set_state(CompanionState::Thinking, 900);
        // If the start time had moved, the frame at 950 would be near `from`,
        // not steady Thinking motion.
        let a = anim.frame(950, true);
        let b = anim.frame(1050, true);
        assert_ne!(a.arc_angle, b.arc_angle);
    }

    #[test]
    fn reduced_motion_is_static_and_instant() {
        let mut anim = OrbAnimator::new(CompanionState::Idle, 0);
        anim.set_state(CompanionState::Error, 10);
        let frame = anim.frame(10, false);
        assert_eq!(frame.color, hex_rgb(CompanionState::Error.color()));
        assert_eq!(frame.radius_scale, 1.0);
        assert_eq!(frame.ring_alpha, 0.0);
        assert_eq!(frame.trail_alpha, 0.0);
        assert_eq!(frame.offset_x, 0.0);
        assert_eq!(frame.arc_alpha, 0.0);
        assert!(!anim.needs_animation(10, false));
        assert!(!anim.needs_animation(20, false));
    }

    #[test]
    fn active_states_keep_animating() {
        for state in [
            CompanionState::Listening,
            CompanionState::Thinking,
            CompanionState::Working,
        ] {
            let anim = OrbAnimator::new(state, 0);
            assert!(anim.needs_animation(500, true), "{state:?} should tick");
            let a = anim.frame(600, true);
            let b = anim.frame(760, true);
            assert_ne!(a, b, "{state:?} should move between frames");
        }
    }

    #[test]
    fn listening_breathing_and_thinking_spinner_have_expected_shape() {
        let listen = OrbAnimator::new(CompanionState::Listening, 0);
        let low = listen.frame(0, true);
        let high = listen.frame(BREATH_MS / 2, true);
        assert!(high.ring_radius > low.ring_radius);
        assert!(high.ring_alpha > low.ring_alpha);

        let think = OrbAnimator::new(CompanionState::Thinking, 0);
        let a = think.frame(0, true);
        let b = think.frame(THINK_TURN_MS / 4, true);
        assert!((a.arc_angle - 0.0).abs() < 1e-6);
        assert!((b.arc_angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert!(a.arc_sweep > 0.0 && a.arc_alpha > 0.5);
    }

    #[test]
    fn working_has_faster_spinner_and_trail() {
        let work = OrbAnimator::new(CompanionState::Working, 0);
        let a = work.frame(0, true);
        let b = work.frame(WORK_TURN_MS / 4, true);
        assert!((b.arc_angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        let think = OrbAnimator::new(CompanionState::Thinking, 0);
        assert!(
            b.arc_angle > think.frame(WORK_TURN_MS / 4, true).arc_angle,
            "working spins faster than thinking"
        );
        assert!(a.arc_sweep > 2.0);
        // Trail expands and fades across its cycle.
        let t0 = work.frame(100, true);
        let t1 = work.frame(100 + TRAIL_MS / 2, true);
        assert!(t1.trail_radius > t0.trail_radius || t0.trail_alpha > t1.trail_alpha);
    }

    #[test]
    fn error_shakes_then_stops() {
        let mut anim = OrbAnimator::new(CompanionState::Working, 0);
        anim.set_state(CompanionState::Error, 1000);
        // Sample after the color transition, while the shake decay is active.
        let early = anim.frame(1000 + 40, true);
        assert!(
            early.offset_x.abs() > 0.5,
            "shake should move the orb early"
        );
        let after = anim.frame(1000 + SHAKE_MS + 10, true);
        assert_eq!(after.offset_x, 0.0);
        assert_eq!(after.offset_y, 0.0);
        assert!(anim.needs_animation(1000 + 300, true));
        assert!(!anim.needs_animation(1000 + SHAKE_MS, true));
    }

    #[test]
    fn done_bursts_then_stops() {
        let mut anim = OrbAnimator::new(CompanionState::Working, 0);
        anim.set_state(CompanionState::Done, 2000);
        let burst = anim.frame(2000 + 200, true);
        assert!(burst.ring_alpha > 0.35);
        let settled = anim.frame(2000 + DONE_BURST_MS + 5, true);
        assert!((settled.ring_alpha - 0.35).abs() < 1e-6);
        assert!(!anim.needs_animation(2000 + DONE_BURST_MS, true));
    }

    #[test]
    fn idle_and_paused_stop_the_clock_once_settled() {
        for state in [CompanionState::Idle, CompanionState::Paused] {
            let anim = OrbAnimator::new(state, 0);
            assert!(!anim.needs_animation(0, true));
        }
        // But a transition into Idle still ticks until it finishes.
        let mut anim = OrbAnimator::new(CompanionState::Working, 0);
        anim.set_state(CompanionState::Idle, 100);
        assert!(anim.needs_animation(100, true));
        assert!(!anim.needs_animation(100 + TRANSITION_MS, true));
    }

    #[test]
    fn waiting_keeps_moving_unless_motion_is_off() {
        let anim = OrbAnimator::new(CompanionState::Waiting, 0);
        assert!(anim.needs_animation(3_600_000, true));
        assert_ne!(anim.frame(0, true), anim.frame(BREATH_MS / 2, true));
        assert!(!anim.needs_animation(0, false));
        assert_eq!(anim.frame(0, false), anim.frame(BREATH_MS / 2, false));
    }

    #[test]
    fn every_state_settles_to_its_exact_token_color() {
        for state in [
            CompanionState::Idle,
            CompanionState::Listening,
            CompanionState::Thinking,
            CompanionState::Working,
            CompanionState::Paused,
            CompanionState::Error,
            CompanionState::Done,
            CompanionState::Waiting,
        ] {
            let mut anim = OrbAnimator::new(CompanionState::Idle, 0);
            anim.set_state(state, 100);
            let frame = anim.frame(100 + TRANSITION_MS + DONE_BURST_MS, true);
            assert_eq!(frame.color, hex_rgb(state.color()), "{state:?}");
        }
    }
}
