//! Pure companion flight, ripple, speech-bubble, and Drop geometry math.
//!
//! Ported from Freefall's `Flight.swift`, `BuddyViews.swift`, and
//! `BuddyModel.swift` so every curve and silhouette is unit-tested off-screen.

/// Cubic ease-in-out curve in `0.0..=1.0`.
pub fn ease_in_out_cubic(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if u < 0.5 {
        4.0 * u * u * u
    } else {
        1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
    }
}

/// Number of fading trail dots behind a flying Drop.
pub const TRAIL_SAMPLES: usize = 12;
/// Time spacing between consecutive trail dots, in milliseconds.
pub const TRAIL_STEP_MS: u64 = 22;
/// Maximum rotation tilt during flight, in degrees.
pub const MAX_TILT_DEG: f32 = 40.0;

/// Arc lift perpendicular (up-screen) to the straight path.
pub fn arc_lift(distance_px: f32) -> f32 {
    (distance_px * 0.22).min(110.0)
}

/// Flight duration clamped to `[550 ms, 1200 ms]`.
pub fn flight_duration_ms(distance_px: f32) -> u64 {
    let secs = (distance_px / 900.0).clamp(0.55, 1.2);
    (secs * 1000.0).round() as u64
}

/// Pose of the Drop along a [`Flight`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightPose {
    pub x: f32,
    pub y: f32,
    pub tilt_deg: f32,
    pub scale: f32,
}

/// One dot in the flight motion trail.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailDot {
    pub x: f32,
    pub y: f32,
    pub diameter: f32,
    pub alpha: f32,
}

/// Quadratic Bézier flight from `start` to `end` that arcs up the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flight {
    pub start: (f32, f32),
    pub control: (f32, f32),
    pub end: (f32, f32),
    pub duration_ms: u64,
    pub start_ms: u64,
}

impl Flight {
    pub fn plan(start: (f32, f32), end: (f32, f32), start_ms: u64) -> Self {
        let dx = end.0 - start.0;
        let dy = end.1 - start.1;
        let d = dx.hypot(dy).max(0.001);
        let mid = ((start.0 + end.0) * 0.5, (start.1 + end.1) * 0.5);
        // Pick the unit normal pointing up the screen (negative Y).
        let mut nx = -dy / d;
        let mut ny = dx / d;
        if ny > 0.0 || (ny == 0.0 && nx > 0.0) {
            nx = -nx;
            ny = -ny;
        }
        let lift = arc_lift(d);
        let control = (mid.0 + nx * lift, mid.1 + ny * lift);
        Self {
            start,
            control,
            end,
            duration_ms: flight_duration_ms(d),
            start_ms,
        }
    }

    pub fn progress(&self, now_ms: u64) -> f32 {
        if self.duration_ms == 0 {
            return 1.0;
        }
        let elapsed = now_ms.saturating_sub(self.start_ms);
        (elapsed as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
    }

    pub fn finished(&self, now_ms: u64) -> bool {
        now_ms >= self.start_ms.saturating_add(self.duration_ms)
    }

    pub fn point(&self, e: f32) -> (f32, f32) {
        let e = e.clamp(0.0, 1.0);
        let a = (1.0 - e) * (1.0 - e);
        let b = 2.0 * (1.0 - e) * e;
        let c = e * e;
        (
            a * self.start.0 + b * self.control.0 + c * self.end.0,
            a * self.start.1 + b * self.control.1 + c * self.end.1,
        )
    }

    pub fn tangent(&self, e: f32) -> (f32, f32) {
        let e = e.clamp(0.0, 1.0);
        (
            2.0 * (1.0 - e) * (self.control.0 - self.start.0)
                + 2.0 * e * (self.end.0 - self.control.0),
            2.0 * (1.0 - e) * (self.control.1 - self.start.1)
                + 2.0 * e * (self.end.1 - self.control.1),
        )
    }

    pub fn pose(&self, now_ms: u64) -> FlightPose {
        let u = self.progress(now_ms);
        let e = ease_in_out_cubic(u);
        let (x, y) = self.point(e);
        let (tx, ty) = self.tangent(e);
        // Rotate toward travel; Drop tip points up-left (-135 deg) at rest.
        let mut angle = ty.atan2(tx).to_degrees() + 135.0;
        while angle > 180.0 {
            angle -= 360.0;
        }
        while angle < -180.0 {
            angle += 360.0;
        }
        let w = (std::f32::consts::PI * u).sin();
        let tilt_deg = (angle * w).clamp(-MAX_TILT_DEG, MAX_TILT_DEG);
        FlightPose {
            x,
            y,
            tilt_deg,
            scale: 1.0 + 0.12 * w,
        }
    }

    pub fn trail(&self, now_ms: u64) -> Vec<TrailDot> {
        if self.finished(now_ms) {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(TRAIL_SAMPLES);
        for i in 1..=TRAIL_SAMPLES {
            let offset = (i as u64) * TRAIL_STEP_MS;
            if now_ms <= self.start_ms.saturating_add(offset) {
                break;
            }
            let t = now_ms - offset;
            let k = (i - 1) as f32 / (TRAIL_SAMPLES - 1) as f32;
            let (x, y) = self.point(ease_in_out_cubic(self.progress(t)));
            out.push(TrailDot {
                x,
                y,
                diameter: 7.0 - 6.0 * k,
                alpha: 0.45 * (1.0 - k),
            });
        }
        out
    }
}

/// Expanding ring emitted when the Drop lands on a target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickRipple {
    pub x: f32,
    pub y: f32,
    pub start_ms: u64,
}

impl ClickRipple {
    pub const DURATION_MS: u64 = 600;

    pub fn new(x: f32, y: f32, start_ms: u64) -> Self {
        Self { x, y, start_ms }
    }

    pub fn finished(&self, now_ms: u64) -> bool {
        now_ms >= self.start_ms.saturating_add(Self::DURATION_MS)
    }

    /// Returns `(radius, alpha)` while active.
    pub fn state(&self, now_ms: u64) -> Option<(f32, f32)> {
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed >= Self::DURATION_MS {
            return None;
        }
        let k = elapsed as f32 / Self::DURATION_MS as f32;
        let radius = 13.0 * (0.4 + 1.2 * k);
        let alpha = 0.7 * (1.0 - k);
        Some((radius, alpha))
    }
}

/// Type-on speech bubble shown beside the Drop (`say "..."`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechBubble {
    pub text: String,
    pub start_ms: u64,
}

impl SpeechBubble {
    pub const FADE_MS: u64 = 400;

    pub fn new(text: impl Into<String>, start_ms: u64) -> Self {
        Self {
            text: text.into(),
            start_ms,
        }
    }

    fn type_duration_ms(&self) -> u64 {
        let chars = self.text.chars().count() as u64;
        (chars * 22).min(900)
    }

    fn hold_end_ms(&self) -> u64 {
        let words = self.text.split_whitespace().count() as u64;
        self.start_ms + self.type_duration_ms() + 3000 + words * 40
    }

    pub fn visible_chars(&self, now_ms: u64) -> usize {
        let total = self.text.chars().count();
        if total == 0 {
            return 0;
        }
        let type_ms = self.type_duration_ms().max(1);
        let per_char = (type_ms as f32 / total as f32).max(1.0);
        let elapsed = now_ms.saturating_sub(self.start_ms) as f32;
        ((elapsed / per_char) as usize).min(total)
    }

    pub fn visible_text(&self, now_ms: u64) -> String {
        let n = self.visible_chars(now_ms);
        self.text.chars().take(n).collect()
    }

    pub fn opacity(&self, now_ms: u64) -> f32 {
        let fade_start = self.hold_end_ms();
        if now_ms < fade_start {
            return 1.0;
        }
        let past = now_ms - fade_start;
        (1.0 - past as f32 / Self::FADE_MS as f32).max(0.0)
    }

    pub fn expired(&self, now_ms: u64) -> bool {
        now_ms > self.hold_end_ms().saturating_add(Self::FADE_MS)
    }
}

/// Sampled polygon vertices for Freefall's Drop silhouette centered at `(cx, cy)`
/// with circular body `radius` and tip pointing toward `-135 deg + tilt_deg`.
pub fn drop_outline(cx: f32, cy: f32, radius: f32, tilt_deg: f32) -> Vec<(f32, f32)> {
    // In a 28pt box: center is (16, 16), r = 9, tip is (3, 3) -> distance = 13 * sqrt(2).
    let scale = radius / 9.0;
    let tip_dist = 13.0 * std::f32::consts::SQRT_2 * scale;
    let rot = tilt_deg.to_radians();
    let base_angle = -3.0 * std::f32::consts::FRAC_PI_4 + rot; // -135 deg
                                                               // Tangent offset from tip angle is acos(9 / (13*sqrt(2))) ~ 60.69 deg.
    let tangent_offset = (9.0_f32 / (13.0 * std::f32::consts::SQRT_2)).acos();

    let mut pts = Vec::with_capacity(34);
    pts.push((
        cx + tip_dist * base_angle.cos(),
        cy + tip_dist * base_angle.sin(),
    ));

    let a0 = base_angle + tangent_offset;
    let a1 = base_angle + std::f32::consts::TAU - tangent_offset;
    let steps = 32;
    for i in 0..=steps {
        let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
        pts.push((cx + radius * a.cos(), cy + radius * a.sin()));
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flight_arcs_upward_and_lands_at_end() {
        let f = Flight::plan((100.0, 500.0), (700.0, 500.0), 1000);
        // Control point must arc up the screen (smaller Y).
        assert!(f.control.1 < 500.0, "control y={}", f.control.1);
        let start = f.pose(1000);
        assert!((start.x - 100.0).abs() < 1e-3);
        assert!((start.y - 500.0).abs() < 1e-3);
        let mid = f.pose(1000 + f.duration_ms / 2);
        assert!(mid.y < 500.0, "midpoint arcs above straight line");
        assert!(mid.scale > 1.05);
        assert!(!f.finished(1000 + f.duration_ms / 2));
        let end = f.pose(1000 + f.duration_ms);
        assert!((end.x - 700.0).abs() < 1e-3);
        assert!((end.y - 500.0).abs() < 1e-3);
        assert!(f.finished(1000 + f.duration_ms));
    }

    #[test]
    fn flight_trail_grows_up_to_twelve_fading_dots_and_clears_at_landing() {
        let f = Flight::plan((0.0, 200.0), (800.0, 200.0), 0);
        let dots = f.trail(400);
        assert_eq!(dots.len(), TRAIL_SAMPLES);
        assert!(dots[0].alpha > dots[TRAIL_SAMPLES - 1].alpha);
        assert!(dots[0].diameter > dots[TRAIL_SAMPLES - 1].diameter);
        assert!(f.trail(f.duration_ms).is_empty());
    }

    #[test]
    fn click_ripple_expands_and_expires() {
        let r = ClickRipple::new(50.0, 60.0, 100);
        let a = r.state(150).expect("active early");
        let b = r.state(400).expect("active later");
        assert!(b.0 > a.0);
        assert!(b.1 < a.1);
        assert!(r.finished(100 + ClickRipple::DURATION_MS));
        assert_eq!(r.state(100 + ClickRipple::DURATION_MS), None);
    }

    #[test]
    fn speech_bubble_types_on_holds_and_expires() {
        let b = SpeechBubble::new("Opening Notepad now", 1000);
        assert!(b.visible_chars(1000) <= 1);
        assert_eq!(b.visible_text(2000), "Opening Notepad now");
        assert_eq!(b.opacity(2000), 1.0);
        assert!(!b.expired(2000));
        assert!(b.expired(10_000));
        assert_eq!(b.opacity(10_000), 0.0);
    }

    #[test]
    fn drop_outline_has_tip_pointing_up_left_at_rest() {
        let pts = drop_outline(100.0, 100.0, 11.0, 0.0);
        assert!(pts.len() > 30);
        // Tip is strictly up-left of center.
        assert!(pts[0].0 < 100.0 && pts[0].1 < 100.0);
    }
}
