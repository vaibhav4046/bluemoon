//! Teach-mode ink: what to draw, kept pure and testable.
//!
//! The overlay draws these; the brain produces them from DSL lines
//! (`circle`, `arrow`, `highlight`, `clear`).

use crate::tokens;
use bluemoon_core::dsl::Command;
use bluemoon_core::types::Rect;
use serde::{Deserialize, Serialize};

/// On-screen lifetime of one annotation.
pub const DEFAULT_TTL_MS: u64 = 6000;
/// Never more than this many annotations at once.
pub const MAX_ITEMS: usize = 24;

/// One thing to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InkItem {
    Circle {
        x: f64,
        y: f64,
        r: f64,
        color: String,
    },
    Arrow {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        color: String,
    },
    Highlight {
        rect: Rect,
        color: String,
    },
    Label {
        x: f64,
        y: f64,
        text: String,
        color: String,
    },
    /// Outline box (same geometry as `Highlight`, distinct style semantics).
    Box {
        rect: Rect,
        color: String,
    },
    /// Axis-aligned ellipse inside `rect`.
    Ellipse {
        rect: Rect,
        color: String,
    },
    /// Freehand pen or translucent marker stroke.
    Stroke {
        points: Vec<(f64, f64)>,
        color: String,
        width: f64,
        alpha: f64,
    },
    /// The companion orb: a filled disc in the state color with a ring.
    Orb {
        x: f64,
        y: f64,
        r: f64,
        state: CompanionState,
    },
}

/// The companion orb's eight states (colors match `tokens.css`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanionState {
    Idle,
    Listening,
    Thinking,
    Working,
    Paused,
    Error,
    Done,
    /// The person must act: a check for robots, or a yes or no.
    Waiting,
}

impl CompanionState {
    pub fn as_str(self) -> &'static str {
        match self {
            CompanionState::Idle => "idle",
            CompanionState::Listening => "listening",
            CompanionState::Thinking => "thinking",
            CompanionState::Working => "working",
            CompanionState::Paused => "paused",
            CompanionState::Error => "error",
            CompanionState::Done => "done",
            CompanionState::Waiting => "waiting",
        }
    }

    /// The state color, from `ui/tokens.css`.
    pub fn color(self) -> &'static str {
        match self {
            CompanionState::Idle => tokens::STATE_IDLE,
            CompanionState::Listening => tokens::STATE_LISTENING,
            CompanionState::Thinking => tokens::STATE_THINKING,
            CompanionState::Working => tokens::STATE_WORKING,
            CompanionState::Paused => tokens::STATE_PAUSED,
            CompanionState::Error => tokens::STATE_DANGER,
            CompanionState::Done => tokens::STATE_DONE,
            CompanionState::Waiting => tokens::STATE_WAITING,
        }
    }

    /// What the state means, in one word for the pill.
    pub fn label(self) -> &'static str {
        match self {
            CompanionState::Idle => "Idle",
            CompanionState::Listening => "Listening",
            CompanionState::Thinking => "Thinking",
            CompanionState::Working => "Working",
            CompanionState::Paused => "Paused",
            CompanionState::Error => "Error",
            CompanionState::Done => "Done",
            CompanionState::Waiting => "Your turn",
        }
    }
}

impl InkItem {
    /// Scale a normalized `0..=1000` coordinate pair into `bounds` pixels.
    pub fn scale_norm1000(nx: f64, ny: f64, bounds: Rect) -> (f64, f64) {
        let cx = nx.clamp(0.0, 1000.0) / 1000.0;
        let cy = ny.clamp(0.0, 1000.0) / 1000.0;
        (
            f64::from(bounds.x) + cx * f64::from(bounds.width),
            f64::from(bounds.y) + cy * f64::from(bounds.height),
        )
    }

    /// Clip this item strictly inside `bounds`. Returns `None` for degenerate
    /// items (e.g. zero-length arrows or fully outside rectangles).
    pub fn clip_to_rect(self, bounds: Rect) -> Option<InkItem> {
        let min_x = f64::from(bounds.x);
        let min_y = f64::from(bounds.y);
        let max_x = f64::from(bounds.x.saturating_add(bounds.width));
        let max_y = f64::from(bounds.y.saturating_add(bounds.height));
        let clip_rect = |r: Rect| -> Option<Rect> {
            let x0 = r.x.max(bounds.x);
            let y0 = r.y.max(bounds.y);
            let x1 = r.x.saturating_add(r.width).min(bounds.x + bounds.width);
            let y1 = r.y.saturating_add(r.height).min(bounds.y + bounds.height);
            (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
        };
        match self {
            InkItem::Arrow {
                x1,
                y1,
                x2,
                y2,
                color,
            } => {
                let (cx1, cy1) = (x1.clamp(min_x, max_x), y1.clamp(min_y, max_y));
                let (cx2, cy2) = (x2.clamp(min_x, max_x), y2.clamp(min_y, max_y));
                let len = ((cx2 - cx1).powi(2) + (cy2 - cy1).powi(2)).sqrt();
                (len >= 1.0).then_some(InkItem::Arrow {
                    x1: cx1,
                    y1: cy1,
                    x2: cx2,
                    y2: cy2,
                    color,
                })
            }
            InkItem::Circle { x, y, r, color } => (r >= 1.0).then_some(InkItem::Circle {
                x: x.clamp(min_x, max_x),
                y: y.clamp(min_y, max_y),
                r: r.min((max_x - min_x).min(max_y - min_y) / 2.0),
                color,
            }),
            InkItem::Highlight { rect, color } => {
                clip_rect(rect).map(|rect| InkItem::Highlight { rect, color })
            }
            InkItem::Box { rect, color } => {
                clip_rect(rect).map(|rect| InkItem::Box { rect, color })
            }
            InkItem::Ellipse { rect, color } => {
                clip_rect(rect).map(|rect| InkItem::Ellipse { rect, color })
            }
            InkItem::Stroke {
                points,
                color,
                width,
                alpha,
            } => {
                let clipped: Vec<(f64, f64)> = points
                    .into_iter()
                    .map(|(x, y)| (x.clamp(min_x, max_x), y.clamp(min_y, max_y)))
                    .collect();
                (clipped.len() >= 2).then_some(InkItem::Stroke {
                    points: clipped,
                    color,
                    width: width.clamp(1.0, 24.0),
                    alpha: alpha.clamp(0.1, 1.0),
                })
            }
            InkItem::Label { x, y, text, color } => Some(InkItem::Label {
                x: x.clamp(min_x, max_x),
                y: y.clamp(min_y, max_y),
                text,
                color,
            }),
            orb @ InkItem::Orb { .. } => Some(orb),
        }
    }

    /// Turn one DSL command into ink, if it is an ink command.
    pub fn from_command(cmd: &Command) -> Option<InkItem> {
        match cmd {
            Command::Circle { x, y, r } => (*r >= 1.0).then(|| InkItem::Circle {
                x: *x,
                y: *y,
                r: *r,
                color: tokens::ACCENT_PRIMARY.into(),
            }),
            Command::Arrow { x1, y1, x2, y2 } => {
                let len = ((*x2 - *x1).powi(2) + (*y2 - *y1).powi(2)).sqrt();
                (len >= 1.0).then(|| InkItem::Arrow {
                    x1: *x1,
                    y1: *y1,
                    x2: *x2,
                    y2: *y2,
                    color: tokens::ACCENT_PRIMARY.into(),
                })
            }
            Command::Highlight { x, y, w, h } => (*w > 0 && *h > 0).then(|| InkItem::Highlight {
                rect: Rect::new(*x, *y, *w, *h),
                color: tokens::ACCENT_PRIMARY.into(),
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod orb_tests {
    use super::*;

    #[test]
    fn every_state_has_a_distinct_color_and_label() {
        let states = [
            CompanionState::Idle,
            CompanionState::Listening,
            CompanionState::Thinking,
            CompanionState::Working,
            CompanionState::Paused,
            CompanionState::Error,
            CompanionState::Done,
            CompanionState::Waiting,
        ];
        let mut colors: Vec<&str> = states.iter().map(|s| s.color()).collect();
        colors.sort();
        colors.dedup();
        assert_eq!(colors.len(), states.len(), "state colors must be distinct");
        for s in states {
            assert!(!s.label().is_empty());
            assert!(s.color().starts_with('#'));
        }
    }

    #[test]
    fn orb_serializes_and_roundtrips() {
        let item = InkItem::Orb {
            x: 10.0,
            y: 20.0,
            r: 6.0,
            state: CompanionState::Working,
        };
        let json = serde_json::to_string(&item).unwrap();
        assert!(json.contains("\"kind\":\"orb\""));
        assert!(json.contains("\"state\":\"working\""));
        let back: InkItem = serde_json::from_str(&json).unwrap();
        assert_eq!(item, back);
    }

    #[test]
    fn orb_is_not_a_board_command() {
        // The orb comes from the session state, not from model output.
        assert!(InkItem::from_command(&Command::Wait { ms: 10 }).is_none());
    }
}

/// The ink list: capped, ordered, clearable.
#[derive(Debug, Default, Clone)]
pub struct InkBoard {
    items: Vec<InkItem>,
}

impl InkBoard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one item, dropping the oldest when full.
    pub fn push(&mut self, item: InkItem) {
        if self.items.len() >= MAX_ITEMS {
            self.items.remove(0);
        }
        self.items.push(item);
    }

    /// Handle a DSL command: ink commands add, `clear` empties.
    /// Returns true when the board changed.
    pub fn apply(&mut self, cmd: &Command) -> bool {
        if matches!(cmd, Command::Clear) {
            let had = !self.items.is_empty();
            self.items.clear();
            return had;
        }
        if let Some(item) = InkItem::from_command(cmd) {
            self.push(item);
            return true;
        }
        false
    }

    pub fn items(&self) -> &[InkItem] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_commands_map() {
        assert!(matches!(
            InkItem::from_command(&Command::Circle {
                x: 1.0,
                y: 2.0,
                r: 3.0
            }),
            Some(InkItem::Circle { .. })
        ));
        assert!(matches!(
            InkItem::from_command(&Command::Arrow {
                x1: 0.0,
                y1: 0.0,
                x2: 5.0,
                y2: 5.0
            }),
            Some(InkItem::Arrow { .. })
        ));
        assert!(matches!(
            InkItem::from_command(&Command::Highlight {
                x: 0,
                y: 0,
                w: 5,
                h: 5
            }),
            Some(InkItem::Highlight { .. })
        ));
        assert!(InkItem::from_command(&Command::Click {
            x: 1.0,
            y: 1.0,
            button: "left".into(),
            count: 1
        })
        .is_none());
    }

    #[test]
    fn norm1000_scaling_clipping_and_degenerate_arrows() {
        let bounds = Rect::new(100, 50, 1000, 500);
        assert_eq!(
            InkItem::scale_norm1000(500.0, 500.0, bounds),
            (600.0, 300.0)
        );
        assert!(InkItem::from_command(&Command::Arrow {
            x1: 10.0,
            y1: 10.0,
            x2: 10.0,
            y2: 10.0,
        })
        .is_none());
        let clipped_box = InkItem::Box {
            rect: Rect::new(0, 0, 200, 100),
            color: "#6FA8FF".into(),
        }
        .clip_to_rect(bounds)
        .unwrap();
        assert_eq!(
            clipped_box,
            InkItem::Box {
                rect: Rect::new(100, 50, 100, 50),
                color: "#6FA8FF".into(),
            }
        );
        let outside = InkItem::Ellipse {
            rect: Rect::new(0, 0, 10, 10),
            color: "#6FA8FF".into(),
        }
        .clip_to_rect(bounds);
        assert!(outside.is_none());
        let pen = InkItem::Stroke {
            points: vec![(-50.0, 0.0), (2000.0, 900.0)],
            color: "#6FA8FF".into(),
            width: 40.0,
            alpha: 2.0,
        }
        .clip_to_rect(bounds)
        .unwrap();
        match pen {
            InkItem::Stroke {
                points,
                width,
                alpha,
                ..
            } => {
                assert_eq!(points, vec![(100.0, 50.0), (1100.0, 550.0)]);
                assert_eq!(width, 24.0);
                assert_eq!(alpha, 1.0);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn board_caps_at_max() {
        let mut b = InkBoard::new();
        for i in 0..(MAX_ITEMS + 5) {
            b.push(InkItem::Circle {
                x: i as f64,
                y: 0.0,
                r: 5.0,
                color: "#fff".into(),
            });
        }
        assert_eq!(b.items().len(), MAX_ITEMS);
        // Oldest were dropped: the first kept one is the 5th.
        match &b.items()[0] {
            InkItem::Circle { x, .. } => assert_eq!(*x, 5.0),
            other => panic!("wrong item {other:?}"),
        }
    }

    #[test]
    fn clear_empties() {
        let mut b = InkBoard::new();
        assert!(b.apply(&Command::Circle {
            x: 0.0,
            y: 0.0,
            r: 1.0
        }));
        assert!(b.apply(&Command::Clear));
        assert!(b.is_empty());
        // Clear on empty changes nothing.
        assert!(!b.apply(&Command::Clear));
    }

    #[test]
    fn non_ink_commands_are_ignored() {
        let mut b = InkBoard::new();
        assert!(!b.apply(&Command::Wait { ms: 10 }));
        assert!(b.is_empty());
    }
}
