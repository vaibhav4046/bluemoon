//! Cursor easing curves, sampled as pure functions.
//!
//! A human-looking pointer move is a cubic ease-in-out along a straight line:
//! it accelerates out of the start, coasts, and decelerates into the target.

/// Which movement style to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorProfile {
    /// One instant jump.
    Instant,
    /// A few quick steps.
    Fast,
    /// A smooth eased glide.
    #[default]
    Human,
}

impl CursorProfile {
    /// How many intermediate samples to emit for a move of `distance` px.
    pub fn steps(self, distance: f64) -> u32 {
        match self {
            CursorProfile::Instant => 0,
            CursorProfile::Fast => ((distance / 120.0) as u32).clamp(2, 8),
            CursorProfile::Human => ((distance / 60.0) as u32).clamp(4, 24),
        }
    }
}

/// Cubic ease-in-out on 0..=1.
pub fn ease_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Sample the path from `(x0, y0)` to `(x1, y1)` (excluding the start point,
/// including the end point) with eased timing.
pub fn sample_path(x0: f64, y0: f64, x1: f64, y1: f64, steps: u32) -> Vec<(f64, f64)> {
    if steps == 0 {
        return vec![(x1, y1)];
    }
    (1..=steps)
        .map(|i| {
            let t = f64::from(i) / f64::from(steps);
            let e = ease_in_out(t);
            (x0 + (x1 - x0) * e, y0 + (y1 - y0) * e)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_is_monotone_and_pinned() {
        assert_eq!(ease_in_out(0.0), 0.0);
        assert_eq!(ease_in_out(1.0), 1.0);
        let mut last = 0.0;
        for i in 0..=100 {
            let v = ease_in_out(f64::from(i) / 100.0);
            assert!(v >= last, "must not go backwards");
            last = v;
        }
    }

    #[test]
    fn paths_start_after_origin_and_end_exactly_at_target() {
        let pts = sample_path(0.0, 0.0, 100.0, 50.0, 8);
        assert_eq!(pts.len(), 8);
        assert_eq!(*pts.last().unwrap(), (100.0, 50.0));
        assert!(pts[0].0 > 0.0);
    }

    #[test]
    fn zero_steps_is_a_jump() {
        assert_eq!(sample_path(1.0, 2.0, 3.0, 4.0, 0), vec![(3.0, 4.0)]);
    }

    #[test]
    fn profiles_scale_with_distance_and_are_bounded() {
        assert_eq!(CursorProfile::Instant.steps(500.0), 0);
        assert_eq!(CursorProfile::Human.steps(0.0), 4);
        assert!(CursorProfile::Human.steps(10_000.0) <= 24);
        assert!(CursorProfile::Fast.steps(10_000.0) <= 8);
    }
}
