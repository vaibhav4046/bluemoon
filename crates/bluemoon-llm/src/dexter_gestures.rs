//! Dexter step rows to Blue Moon DSL command lines (pure, no I/O).
//!
//! Mirrors Freefall's `point/gestures.py`: turns sub-frame cursor/button/scroll
//! samples into standard `move` / `click` / `double` / `drag` / `scroll` DSL
//! lines so every Dexter action still passes through `SafetyGate` and `Executor`.

use crate::dexter_wire::{Rect, ROW_WIDTH};

pub const MOVE_MIN_PX: i32 = 3;
pub const DRAG_MIN_PX: i32 = 4;
pub const SCROLL_PX: i32 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureKind {
    Move,
    Hold,
    Release,
    Click,
    Double,
    Right,
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gesture {
    pub kind: GestureKind,
    pub x: f64,
    pub y: f64,
    pub ticks: i32,
}

/// Classify one step's 33 ms cursor rows into a single high-level gesture.
pub fn classify(
    rows: &[[f64; ROW_WIDTH]],
    held: bool,
    button_threshold: f64,
    scroll_threshold: f64,
    scroll_gain: f64,
) -> Gesture {
    let Some(last) = rows.last() else {
        return Gesture {
            kind: GestureKind::Move,
            x: 0.5,
            y: 0.5,
            ticks: 0,
        };
    };
    let (x, y) = (last[0], last[1]);
    if rows.iter().any(|r| r[3] > button_threshold) {
        return Gesture {
            kind: GestureKind::Right,
            x,
            y,
            ticks: 0,
        };
    }
    let scroll: f64 = rows
        .iter()
        .map(|r| r[4])
        .filter(|v| v.abs() >= scroll_threshold)
        .sum::<f64>()
        * scroll_gain;
    if scroll != 0.0 {
        let trunc = scroll as i32;
        let ticks = if trunc != 0 {
            trunc
        } else if scroll > 0.0 {
            1
        } else {
            -1
        };
        return Gesture {
            kind: GestureKind::Scroll,
            x,
            y,
            ticks,
        };
    }
    let left: Vec<bool> = rows.iter().map(|r| r[2] > button_threshold).collect();
    let mut prev = held;
    let mut presses = 0usize;
    for &now in &left {
        if now && !prev {
            presses += 1;
        }
        prev = now;
    }
    if presses >= 2 {
        return Gesture {
            kind: GestureKind::Double,
            x,
            y,
            ticks: 0,
        };
    }
    if left.iter().all(|&b| b) {
        return Gesture {
            kind: GestureKind::Hold,
            x,
            y,
            ticks: 0,
        };
    }
    if held {
        return Gesture {
            kind: GestureKind::Release,
            x,
            y,
            ticks: 0,
        };
    }
    if left[0] || presses > 0 {
        return Gesture {
            kind: GestureKind::Click,
            x,
            y,
            ticks: 0,
        };
    }
    Gesture {
        kind: GestureKind::Move,
        x,
        y,
        ticks: 0,
    }
}

/// Map normalized `0.0..=1.0` capture coordinates to frame pixels.
pub fn to_px(x: f64, y: f64, capture: Rect) -> (i32, i32) {
    let px = capture.x + (x.clamp(0.0, 1.0) * f64::from(capture.w)).round() as i32;
    let py = capture.y + (y.clamp(0.0, 1.0) * f64::from(capture.h)).round() as i32;
    (
        px.min(capture.x + capture.w - 1),
        py.min(capture.y + capture.h - 1),
    )
}

/// Stateful converter tracking held-drag start and last-commanded pixel point.
#[derive(Debug, Clone)]
pub struct Lane {
    pub capture: Rect,
    pub cursor: Option<(i32, i32)>,
    pub hold_from: Option<(i32, i32)>,
    pub sent: Vec<String>,
}

impl Lane {
    pub fn new(capture: Rect) -> Self {
        Self {
            capture,
            cursor: None,
            hold_from: None,
            sent: Vec::new(),
        }
    }

    pub fn held(&self) -> bool {
        self.hold_from.is_some()
    }

    pub fn lines(&mut self, g: Gesture) -> Vec<String> {
        let (x, y) = to_px(g.x, g.y, self.capture);
        let mut out = Vec::new();
        match g.kind {
            GestureKind::Hold => {
                if self.hold_from.is_none() {
                    self.hold_from = Some((x, y));
                }
            }
            GestureKind::Release => {
                let (sx, sy) = self.hold_from.take().unwrap_or((x, y));
                if (sx - x).abs() + (sy - y).abs() < DRAG_MIN_PX {
                    out.push(format!("click {sx} {sy}"));
                } else {
                    out.push(format!("drag {sx} {sy} {x} {y}"));
                }
            }
            _ => {
                self.hold_from = None;
            }
        }
        match g.kind {
            GestureKind::Click => out.push(format!("click {x} {y}")),
            GestureKind::Double => out.push(format!("double {x} {y}")),
            GestureKind::Right => out.push(format!("click {x} {y} right")),
            GestureKind::Scroll => out.push(format!("scroll {x} {y} 0 {}", -g.ticks * SCROLL_PX)),
            GestureKind::Move => {
                let moved_enough = self
                    .cursor
                    .is_none_or(|(lx, ly)| (lx - x).abs() + (ly - y).abs() >= MOVE_MIN_PX);
                if moved_enough {
                    out.push(format!("move {x} {y}"));
                    self.cursor = Some((x, y));
                }
            }
            GestureKind::Hold | GestureKind::Release => {
                self.cursor = Some((x, y));
            }
        }
        if !matches!(
            g.kind,
            GestureKind::Move | GestureKind::Hold | GestureKind::Release
        ) {
            self.cursor = Some((x, y));
        }
        self.sent.extend(out.clone());
        out
    }
}

pub fn presses_twice(rows: &[[f64; ROW_WIDTH]], threshold: f64) -> bool {
    for col in [2usize, 3] {
        let mut prev = false;
        let mut count = 0usize;
        for row in rows {
            let now = row[col] >= threshold;
            if now && !prev {
                count += 1;
            }
            prev = now;
        }
        if count >= 2 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_then_release_becomes_drag_or_click() {
        let mut lane = Lane::new(Rect {
            x: 0,
            y: 0,
            w: 1000,
            h: 1000,
        });
        let g_hold = classify(&[[0.1, 0.2, 0.9, 0.0, 0.0]], false, 0.5, 0.5, 1.0);
        assert_eq!(g_hold.kind, GestureKind::Hold);
        assert!(lane.lines(g_hold).is_empty());

        let g_rel = classify(&[[0.5, 0.6, 0.0, 0.0, 0.0]], true, 0.5, 0.5, 1.0);
        assert_eq!(g_rel.kind, GestureKind::Release);
        assert_eq!(lane.lines(g_rel), vec!["drag 100 200 500 600"]);
    }

    #[test]
    fn detects_double_click_and_scroll() {
        let rows = [
            [0.5, 0.5, 0.9, 0.0, 0.0],
            [0.5, 0.5, 0.0, 0.0, 0.0],
            [0.5, 0.5, 0.9, 0.0, 0.0],
        ];
        assert!(presses_twice(&rows, 0.5));
        assert_eq!(
            classify(&rows, false, 0.5, 0.5, 1.0).kind,
            GestureKind::Double
        );
        let scroll = classify(&[[0.2, 0.3, 0.0, 0.0, -2.0]], false, 0.5, 0.5, 1.0);
        assert_eq!(scroll.kind, GestureKind::Scroll);
        assert_eq!(scroll.ticks, -2);
    }
}
