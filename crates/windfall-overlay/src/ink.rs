//! Teach-mode ink: what to draw, kept pure and testable.
//!
//! The overlay draws these; the brain produces them from DSL lines
//! (`circle`, `arrow`, `highlight`, `clear`).

use serde::{Deserialize, Serialize};
use windfall_core::dsl::Command;
use windfall_core::types::Rect;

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
}

impl InkItem {
    /// Turn one DSL command into ink, if it is an ink command.
    pub fn from_command(cmd: &Command) -> Option<InkItem> {
        match cmd {
            Command::Circle { x, y, r } => Some(InkItem::Circle {
                x: *x,
                y: *y,
                r: *r,
                color: "#4285ff".into(),
            }),
            Command::Arrow { x1, y1, x2, y2 } => Some(InkItem::Arrow {
                x1: *x1,
                y1: *y1,
                x2: *x2,
                y2: *y2,
                color: "#4285ff".into(),
            }),
            Command::Highlight { x, y, w, h } => Some(InkItem::Highlight {
                rect: Rect::new(*x, *y, *w, *h),
                color: "#ffb02e".into(),
            }),
            _ => None,
        }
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
