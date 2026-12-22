//! Pure planning: DSL command -> primitive input operations.
//!
//! The same plan feeds two executors: the dry-run printer (which shows what
//! would happen and injects nothing) and the Windows backend (which performs
//! it). Keeping this pure means every mapping decision is tested on any OS.

use bluemoon_core::dsl::Command;
use bluemoon_core::types::MouseButton;
use thiserror::Error;

/// One primitive input operation.
#[derive(Debug, Clone, PartialEq)]
pub enum InputOp {
    /// Move the pointer to absolute virtual-desktop coordinates.
    Move {
        x: f64,
        y: f64,
    },
    MouseDown {
        button: MouseButton,
    },
    MouseUp {
        button: MouseButton,
    },
    /// Scroll in pixels, 120 for one wheel step; positive dy scrolls down, positive dx right.
    Wheel {
        dx: i32,
        dy: i32,
    },
    KeyDown {
        key: String,
    },
    KeyUp {
        key: String,
    },
    /// One character typed as unicode (never through the keyboard layout).
    Unicode(char),
    /// Let the desktop breathe between events.
    Sleep {
        ms: u64,
    },
}

#[derive(Debug, Error, PartialEq)]
pub enum PlanError {
    #[error("{0} is not an input command")]
    NotInput(String),
    #[error("unknown key {0:?}")]
    BadKey(String),
    #[error("release without a matching hold: {0}")]
    Unheld(String),
}

/// What the agent is currently holding down, so it can always let go.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Held {
    keys: Vec<String>,
    buttons: Vec<MouseButton>,
}

impl Held {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    pub fn buttons(&self) -> &[MouseButton] {
        &self.buttons
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    /// Every held thing, buttons first - what a nack message reports.
    pub fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .buttons
            .iter()
            .map(|b| format!("mouse_{}", b.as_str()))
            .collect();
        out.extend(self.keys.iter().cloned());
        out
    }

    fn press_key(&mut self, key: &str) {
        if !self.keys.iter().any(|k| k == key) {
            self.keys.push(key.to_string());
        }
    }

    fn release_key(&mut self, key: &str) {
        self.keys.retain(|k| k != key);
    }

    fn press_button(&mut self, b: MouseButton) {
        if !self.buttons.contains(&b) {
            self.buttons.push(b);
        }
    }

    fn release_button(&mut self, b: MouseButton) {
        self.buttons.retain(|x| *x != b);
    }

    /// Operations that let go of everything: mouse buttons first (a held
    /// button is where danger fires), then keys in reverse press order.
    pub fn release_all_ops(&mut self) -> Vec<InputOp> {
        let mut ops = Vec::new();
        for b in std::mem::take(&mut self.buttons) {
            ops.push(InputOp::MouseUp { button: b });
        }
        for k in std::mem::take(&mut self.keys).into_iter().rev() {
            ops.push(InputOp::KeyUp { key: k });
        }
        ops
    }
}

/// Plan one command. `held` carries holds across commands and is updated
/// exactly as the plan would perform it.
pub fn plan(
    cmd: &Command,
    held: &mut Held,
    pointer: &mut Option<(f64, f64)>,
) -> Result<Vec<InputOp>, PlanError> {
    let mut ops = Vec::new();
    let goto = |ops: &mut Vec<InputOp>, x: f64, y: f64, pointer: &mut Option<(f64, f64)>| {
        ops.push(InputOp::Move { x, y });
        *pointer = Some((x, y));
    };
    match cmd {
        Command::Move { x, y } => goto(&mut ops, *x, *y, pointer),
        Command::Click {
            x,
            y,
            button,
            count,
        } => {
            let b = parse_button(button)?;
            goto(&mut ops, *x, *y, pointer);
            for _ in 0..(*count).clamp(1, 3) {
                ops.push(InputOp::MouseDown { button: b });
                ops.push(InputOp::MouseUp { button: b });
            }
        }
        Command::Double { x, y } => {
            goto(&mut ops, *x, *y, pointer);
            for _ in 0..2 {
                ops.push(InputOp::MouseDown {
                    button: MouseButton::Left,
                });
                ops.push(InputOp::MouseUp {
                    button: MouseButton::Left,
                });
            }
        }
        Command::Drag { x1, y1, x2, y2 } => {
            goto(&mut ops, *x1, *y1, pointer);
            ops.push(InputOp::MouseDown {
                button: MouseButton::Left,
            });
            ops.push(InputOp::Move { x: *x2, y: *y2 });
            ops.push(InputOp::MouseUp {
                button: MouseButton::Left,
            });
            *pointer = Some((*x2, *y2));
        }
        Command::Scroll { x, y, dx, dy } => {
            goto(&mut ops, *x, *y, pointer);
            ops.push(InputOp::Wheel { dx: *dx, dy: *dy });
        }
        Command::HoldMouse { button } => {
            let b = parse_button(button)?;
            held.press_button(b);
            ops.push(InputOp::MouseDown { button: b });
        }
        Command::ReleaseMouse => {
            for b in held.buttons().to_vec() {
                held.release_button(b);
                ops.push(InputOp::MouseUp { button: b });
            }
        }
        Command::Type { text } | Command::TypeInto { text, .. } => {
            for ch in text.chars() {
                if ch == '\n' {
                    ops.push(InputOp::KeyDown {
                        key: "return".into(),
                    });
                    ops.push(InputOp::KeyUp {
                        key: "return".into(),
                    });
                } else {
                    ops.push(InputOp::Unicode(ch));
                }
            }
        }
        Command::Press { keys } => {
            let mut down: Vec<String> = Vec::new();
            for k in keys.iter().map(|k| crate::keys::normalize(k)) {
                if crate::keys::vk(&k).is_none() {
                    return Err(PlanError::BadKey(k));
                }
                ops.push(InputOp::KeyDown { key: k.clone() });
                down.push(k);
            }
            for k in down.into_iter().rev() {
                ops.push(InputOp::KeyUp { key: k });
            }
        }
        Command::Hold { key } => {
            let k = crate::keys::normalize(key);
            if crate::keys::vk(&k).is_none() {
                return Err(PlanError::BadKey(k));
            }
            held.press_key(&k);
            ops.push(InputOp::KeyDown { key: k });
        }
        Command::Release { key } => {
            let k = crate::keys::normalize(key);
            if key == "all" {
                ops.extend(held.release_all_ops());
            } else {
                if !held.keys().contains(&k) {
                    return Err(PlanError::Unheld(k));
                }
                held.release_key(&k);
                ops.push(InputOp::KeyUp { key: k });
            }
        }
        Command::Wait { ms } => ops.push(InputOp::Sleep { ms: *ms }),
        other => return Err(PlanError::NotInput(format!("{other:?}"))),
    }
    Ok(ops)
}

fn parse_button(s: &str) -> Result<MouseButton, PlanError> {
    s.parse().map_err(|_| PlanError::BadKey(s.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cmd: Command, held: &mut Held, pointer: &mut Option<(f64, f64)>) -> Vec<InputOp> {
        plan(&cmd, held, pointer).unwrap()
    }

    #[test]
    fn click_moves_then_presses() {
        let (mut held, mut p) = (Held::new(), None);
        let ops = run(
            Command::Click {
                x: 10.0,
                y: 20.0,
                button: "right".into(),
                count: 2,
            },
            &mut held,
            &mut p,
        );
        assert_eq!(
            ops,
            vec![
                InputOp::Move { x: 10.0, y: 20.0 },
                InputOp::MouseDown {
                    button: MouseButton::Right
                },
                InputOp::MouseUp {
                    button: MouseButton::Right
                },
                InputOp::MouseDown {
                    button: MouseButton::Right
                },
                InputOp::MouseUp {
                    button: MouseButton::Right
                },
            ]
        );
        assert_eq!(p, Some((10.0, 20.0)));
    }

    #[test]
    fn drag_hits_both_points() {
        let (mut held, mut p) = (Held::new(), None);
        let ops = run(
            Command::Drag {
                x1: 1.0,
                y1: 2.0,
                x2: 30.0,
                y2: 40.0,
            },
            &mut held,
            &mut p,
        );
        assert_eq!(ops[0], InputOp::Move { x: 1.0, y: 2.0 });
        assert_eq!(ops[2], InputOp::Move { x: 30.0, y: 40.0 });
        assert!(matches!(ops[1], InputOp::MouseDown { .. }));
        assert!(matches!(ops[3], InputOp::MouseUp { .. }));
    }

    #[test]
    fn type_is_unicode_per_char_and_newline_is_return() {
        let (mut held, mut p) = (Held::new(), None);
        let ops = run(
            Command::Type {
                text: "aé\n".into(),
            },
            &mut held,
            &mut p,
        );
        assert_eq!(
            ops,
            vec![
                InputOp::Unicode('a'),
                InputOp::Unicode('é'),
                InputOp::KeyDown {
                    key: "return".into()
                },
                InputOp::KeyUp {
                    key: "return".into()
                },
            ]
        );
    }

    #[test]
    fn press_combo_goes_down_in_order_up_in_reverse() {
        let (mut held, mut p) = (Held::new(), None);
        let ops = run(
            Command::Press {
                keys: vec!["ctrl".into(), "shift".into(), "s".into()],
            },
            &mut held,
            &mut p,
        );
        assert_eq!(
            ops,
            vec![
                InputOp::KeyDown {
                    key: "control".into()
                },
                InputOp::KeyDown {
                    key: "shift".into()
                },
                InputOp::KeyDown { key: "s".into() },
                InputOp::KeyUp { key: "s".into() },
                InputOp::KeyUp {
                    key: "shift".into()
                },
                InputOp::KeyUp {
                    key: "control".into()
                },
            ]
        );
    }

    #[test]
    fn holds_accumulate_and_release() {
        let (mut held, mut p) = (Held::new(), None);
        run(
            Command::Hold {
                key: "shift".into(),
            },
            &mut held,
            &mut p,
        );
        run(
            Command::HoldMouse {
                button: "left".into(),
            },
            &mut held,
            &mut p,
        );
        assert_eq!(
            held.names(),
            vec!["mouse_left".to_string(), "shift".to_string()]
        );
        let ops = run(Command::Release { key: "all".into() }, &mut held, &mut p);
        assert_eq!(
            ops,
            vec![
                InputOp::MouseUp {
                    button: MouseButton::Left
                },
                InputOp::KeyUp {
                    key: "shift".into()
                },
            ]
        );
        assert!(held.is_empty());
    }

    #[test]
    fn release_of_unheld_key_is_an_error() {
        let (mut held, mut p) = (Held::new(), None);
        assert_eq!(
            plan(
                &Command::Release {
                    key: "shift".into()
                },
                &mut held,
                &mut p
            ),
            Err(PlanError::Unheld("shift".into()))
        );
    }

    #[test]
    fn unknown_key_is_an_error() {
        let (mut held, mut p) = (Held::new(), None);
        assert_eq!(
            plan(
                &Command::Press {
                    keys: vec!["fn".into()]
                },
                &mut held,
                &mut p
            ),
            Err(PlanError::BadKey("fn".into()))
        );
    }

    #[test]
    fn non_input_commands_are_refused() {
        let (mut held, mut p) = (Held::new(), None);
        assert!(matches!(
            plan(&Command::Say { text: "x".into() }, &mut held, &mut p),
            Err(PlanError::NotInput(_))
        ));
    }

    #[test]
    fn wait_becomes_sleep() {
        let (mut held, mut p) = (Held::new(), None);
        assert_eq!(
            run(Command::Wait { ms: 40 }, &mut held, &mut p),
            vec![InputOp::Sleep { ms: 40 }]
        );
    }

    #[test]
    fn release_all_ops_releases_buttons_before_keys() {
        let mut held = Held::new();
        held.press_key("shift");
        held.press_key("control");
        held.press_button(MouseButton::Left);
        let ops = held.release_all_ops();
        assert_eq!(
            ops[0],
            InputOp::MouseUp {
                button: MouseButton::Left
            }
        );
        assert_eq!(
            ops[1],
            InputOp::KeyUp {
                key: "control".into()
            }
        );
        assert_eq!(
            ops[2],
            InputOp::KeyUp {
                key: "shift".into()
            }
        );
    }
}
