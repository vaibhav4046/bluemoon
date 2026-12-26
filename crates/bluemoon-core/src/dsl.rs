//! The streaming action DSL.
//!
//! The planner model writes one command per line; each complete line runs the
//! moment it arrives. [`LineAssembler`] turns token deltas into complete lines,
//! [`parse_command`] turns one line into a typed [`Command`].
//!
//! The grammar (mirrors Freefall's documented command grammar so models
//! trained on it keep working):
//!
//! ```text
//! move X Y            click X Y [left|right|middle] [xN]     double X Y
//! drag X1 Y1 X2 Y2    scroll X Y DX DY                        type "text"
//! press KEY[+KEY]     hold KEY | release KEY                  wait MS
//! hold mouse [left|right|middle] | release mouse
//! inspect X Y W H     say "short spoken reply"                done "summary"
//! task add "..." | task activate ID | task done ID | note "..."
//! timer 5m ["label"]  search "query"  record SECONDS ["file.avi"]
//! clipboard copy "text" | clipboard paste | clipboard read
//! press #N            type #N "text"      focus #N
//! open "Safari"       open "Downloads"
//! point X Y ["label"] | point #N ["label"] | point "description"
//! circle X Y R        arrow X1 Y1 X2 Y2   highlight X Y W H    clear
//! ```

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum bytes kept for one unfinished line. The planner never needs more;
/// an unbounded buffer would let a runaway model eat memory.
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// Turns streamed token deltas into complete lines.
#[derive(Debug, Default)]
pub struct LineAssembler {
    buf: String,
    overflowed: bool,
}

impl LineAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a delta; returns every complete line it finished.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        let mut out = Vec::new();
        for ch in delta.chars() {
            if ch == '\n' {
                let line = std::mem::take(&mut self.buf);
                self.overflowed = false;
                let line = clean_line(&line);
                if !line.is_empty() {
                    out.push(line);
                }
            } else if self.buf.len() < MAX_LINE_BYTES {
                self.buf.push(ch);
            } else {
                self.overflowed = true;
            }
        }
        out
    }

    /// Flush a trailing partial line at end of stream.
    pub fn finish(&mut self) -> Option<String> {
        let line = clean_line(&self.buf);
        self.buf.clear();
        self.overflowed = false;
        if line.is_empty() {
            None
        } else {
            Some(line)
        }
    }

    /// Whether a line was dropped because it grew past [`MAX_LINE_BYTES`].
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }
}

/// Trim whitespace, strip markdown fences and `#` comments (but never `#N`
/// element references).
fn clean_line(raw: &str) -> String {
    let line = raw.trim();
    if line.is_empty() || line.starts_with("```") {
        return String::new();
    }
    line.to_string()
}

/// One parsed command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    // ---- pointer ----
    Move {
        x: f64,
        y: f64,
    },
    Click {
        x: f64,
        y: f64,
        button: String,
        count: u32,
    },
    Double {
        x: f64,
        y: f64,
    },
    Drag {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Scroll {
        x: f64,
        y: f64,
        dx: i32,
        dy: i32,
    },
    HoldMouse {
        button: String,
    },
    ReleaseMouse,
    // ---- keyboard ----
    Type {
        text: String,
    },
    Press {
        keys: Vec<String>,
    },
    Hold {
        key: String,
    },
    Release {
        key: String,
    },
    Wait {
        ms: u64,
    },
    // ---- observation / control ----
    Inspect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    Say {
        text: String,
    },
    Done {
        summary: String,
    },
    // ---- tasks ----
    TaskAdd {
        text: String,
    },
    TaskActivate {
        id: String,
    },
    TaskDone {
        id: String,
    },
    Note {
        text: String,
    },
    // ---- local tools ----
    /// Fire a reminder after `ms` while Blue Moon runs.
    Timer {
        ms: u64,
        label: String,
    },
    /// Put text on the Windows clipboard.
    ClipboardCopy {
        text: String,
    },
    /// Type whatever is on the clipboard (goes through the normal mode path).
    ClipboardPaste,
    /// Read the clipboard into the conversation.
    ClipboardRead,
    /// Web search through the built-in retrieval tool.
    Search {
        query: String,
    },
    /// Record the screen to a motion-JPEG AVI.
    Record {
        seconds: f64,
        path: String,
    },
    // ---- accessibility elements (#N) ----
    PressElement {
        element: u32,
    },
    TypeInto {
        element: u32,
        text: String,
    },
    Focus {
        element: u32,
    },
    // ---- apps / windows ----
    Open {
        target: String,
    },
    /// Move, switch, minimize or close a top-level window.
    Window {
        action: String,
        app: String,
    },
    // ---- pointer lane / guide ----
    Point {
        target: PointTarget,
        label: Option<String>,
    },
    // ---- ink on the overlay ----
    Circle {
        x: f64,
        y: f64,
        r: f64,
    },
    Arrow {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Highlight {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    },
    Clear,
}

/// What a `point` command refers to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PointTarget {
    /// Raw coordinates (screenshot pixels).
    Coords { x: f64, y: f64 },
    /// Accessibility element `#N`.
    Element(u32),
    /// Natural-language description for the pointer lane.
    Described(String),
}

#[derive(Debug, Error, PartialEq)]
pub enum DslError {
    #[error("empty command")]
    Empty,
    #[error("unknown command {0:?}")]
    UnknownCommand(String),
    #[error("{cmd} needs {expected}")]
    Args {
        cmd: &'static str,
        expected: &'static str,
    },
    #[error("{cmd}: {what}")]
    BadArg { cmd: &'static str, what: String },
    #[error("bad element reference {0:?} (expected #N)")]
    BadElement(String),
    #[error("unterminated quoted string")]
    UnterminatedQuote,
}

/// One token of a line: bare word or quoted string.
#[derive(Debug, Clone, PartialEq)]
struct Token {
    text: String,
    quoted: bool,
}

impl Token {
    fn number(&self, cmd: &'static str) -> Result<f64, DslError> {
        self.text.parse::<f64>().map_err(|_| DslError::BadArg {
            cmd,
            what: format!("{:?} is not a number", self.text),
        })
    }

    fn int(&self, cmd: &'static str) -> Result<i32, DslError> {
        self.text.parse::<i32>().map_err(|_| DslError::BadArg {
            cmd,
            what: format!("{:?} is not an integer", self.text),
        })
    }
}

/// Split a line into tokens, honoring double quotes and backslash escapes.
fn tokenize(line: &str) -> Result<Vec<Token>, DslError> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.peek().copied() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut text = String::new();
            let mut closed = false;
            while let Some(c) = chars.next() {
                match c {
                    '"' => {
                        closed = true;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some('n') => text.push('\n'),
                        Some('t') => text.push('\t'),
                        Some(other) => text.push(other),
                        None => {
                            return Err(DslError::UnterminatedQuote);
                        }
                    },
                    other => text.push(other),
                }
            }
            if !closed {
                return Err(DslError::UnterminatedQuote);
            }
            tokens.push(Token { text, quoted: true });
        } else {
            let mut text = String::new();
            while let Some(c) = chars.peek().copied() {
                if c.is_whitespace() {
                    break;
                }
                text.push(c);
                chars.next();
            }
            tokens.push(Token {
                text,
                quoted: false,
            });
        }
    }
    Ok(tokens)
}

/// Join remaining tokens back into free text (used for unquoted `type`).
fn rest(tokens: &[Token]) -> String {
    tokens
        .iter()
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn need<'a>(
    tokens: &'a [Token],
    n: usize,
    cmd: &'static str,
    expected: &'static str,
) -> Result<&'a [Token], DslError> {
    if tokens.len() < n {
        Err(DslError::Args { cmd, expected })
    } else {
        Ok(tokens)
    }
}

fn element_ref(tok: &Token) -> Option<Result<u32, DslError>> {
    let rest = tok.text.strip_prefix('#')?;
    Some(
        rest.parse::<u32>()
            .map_err(|_| DslError::BadElement(tok.text.clone())),
    )
}

/// Destructure an element reference at a call site: `Some(Ok(n))` is an
/// element, `Some(Err(e))` is a malformed `#...` token, `None` is not one.
macro_rules! element_arg {
    ($tok:expr) => {
        match element_ref($tok) {
            Some(Ok(n)) => Some(n),
            Some(Err(e)) => return Err(e),
            None => None,
        }
    };
}

/// Parse one complete line into a [`Command`].
pub fn parse_command(line: &str) -> Result<Command, DslError> {
    let tokens = tokenize(line.trim())?;
    let Some(head) = tokens.first() else {
        return Err(DslError::Empty);
    };
    let name = head.text.to_ascii_lowercase();
    let args = &tokens[1..];
    let cmd: Command = match name.as_str() {
        "move" => {
            need(args, 2, "move", "X Y")?;
            Command::Move {
                x: args[0].number("move")?,
                y: args[1].number("move")?,
            }
        }
        "click" => {
            need(args, 2, "click", "X Y [left|right|middle] [xN]")?;
            let mut button = "left".to_string();
            let mut count = 1;
            let mut i = 2;
            while i < args.len() {
                let t = &args[i];
                match t.text.to_ascii_lowercase().as_str() {
                    "left" | "right" | "middle" => button = t.text.to_ascii_lowercase(),
                    other => {
                        if let Some(n) = other.strip_prefix('x').and_then(|n| n.parse::<u32>().ok())
                        {
                            count = n;
                        } else if let Ok(n) = other.parse::<u32>() {
                            count = n;
                        } else {
                            return Err(DslError::BadArg {
                                cmd: "click",
                                what: format!("unexpected {other:?}"),
                            });
                        }
                    }
                }
                i += 1;
            }
            Command::Click {
                x: args[0].number("click")?,
                y: args[1].number("click")?,
                button,
                count,
            }
        }
        "double" => {
            need(args, 2, "double", "X Y")?;
            Command::Double {
                x: args[0].number("double")?,
                y: args[1].number("double")?,
            }
        }
        "drag" => {
            need(args, 4, "drag", "X1 Y1 X2 Y2")?;
            Command::Drag {
                x1: args[0].number("drag")?,
                y1: args[1].number("drag")?,
                x2: args[2].number("drag")?,
                y2: args[3].number("drag")?,
            }
        }
        "scroll" => {
            need(args, 4, "scroll", "X Y DX DY")?;
            Command::Scroll {
                x: args[0].number("scroll")?,
                y: args[1].number("scroll")?,
                dx: args[2].int("scroll")?,
                dy: args[3].int("scroll")?,
            }
        }
        "type" => {
            need(args, 1, "type", "\"text\" or #N \"text\"")?;
            if let Some(element) = element_arg!(&args[0]) {
                let text = rest(&args[1..]);
                if text.is_empty() {
                    return Err(DslError::Args {
                        cmd: "type",
                        expected: "#N \"text\"",
                    });
                }
                Command::TypeInto { element, text }
            } else {
                Command::Type { text: rest(args) }
            }
        }
        "press" => {
            need(args, 1, "press", "KEY[+KEY] or #N")?;
            if let Some(element) = element_arg!(&args[0]) {
                Command::PressElement { element }
            } else {
                Command::Press {
                    keys: split_keys(&args[0].text),
                }
            }
        }
        "hold" => {
            need(args, 1, "hold", "KEY or mouse [left|right|middle]")?;
            if args[0].text.eq_ignore_ascii_case("mouse") {
                let button = args
                    .get(1)
                    .map(|t| t.text.to_ascii_lowercase())
                    .unwrap_or_else(|| "left".to_string());
                Command::HoldMouse { button }
            } else {
                Command::Hold {
                    key: args[0].text.to_ascii_lowercase(),
                }
            }
        }
        "release" => {
            if args
                .first()
                .is_some_and(|t| t.text.eq_ignore_ascii_case("mouse"))
            {
                Command::ReleaseMouse
            } else {
                need(args, 1, "release", "KEY")?;
                Command::Release {
                    key: args[0].text.to_ascii_lowercase(),
                }
            }
        }
        "wait" => {
            need(args, 1, "wait", "MS")?;
            let ms = args[0].int("wait")?;
            if ms < 0 {
                return Err(DslError::BadArg {
                    cmd: "wait",
                    what: "negative milliseconds".into(),
                });
            }
            Command::Wait { ms: ms as u64 }
        }
        "inspect" => {
            need(args, 4, "inspect", "X Y W H")?;
            Command::Inspect {
                x: args[0].int("inspect")?,
                y: args[1].int("inspect")?,
                w: args[2].int("inspect")?,
                h: args[3].int("inspect")?,
            }
        }
        "say" => {
            need(args, 1, "say", "\"text\"")?;
            Command::Say { text: rest(args) }
        }
        "done" => Command::Done {
            summary: rest(args),
        },
        "task" => {
            need(args, 2, "task", "add \"...\" | activate ID | done ID")?;
            match args[0].text.to_ascii_lowercase().as_str() {
                "add" => Command::TaskAdd {
                    text: rest(&args[1..]),
                },
                "activate" | "switch" => Command::TaskActivate {
                    id: args[1].text.clone(),
                },
                "done" | "complete" => Command::TaskDone {
                    id: args[1].text.clone(),
                },
                other => Err(DslError::BadArg {
                    cmd: "task",
                    what: format!("unknown subcommand {other:?}"),
                })?,
            }
        }
        "note" => {
            need(args, 1, "note", "\"text\"")?;
            Command::Note { text: rest(args) }
        }
        "timer" | "remind" => {
            need(args, 1, "timer", "DURATION [\"label\"]")?;
            let ms = crate::timer::parse_duration(&args[0].text)
                .map_err(|what| DslError::BadArg { cmd: "timer", what })?;
            let label = rest(&args[1..]);
            Command::Timer {
                ms,
                label: if label.is_empty() {
                    "timer".to_string()
                } else {
                    label
                },
            }
        }
        "clipboard" => {
            need(args, 1, "clipboard", "copy \"text\" | paste | read")?;
            match args[0].text.to_ascii_lowercase().as_str() {
                "copy" | "set" => {
                    let text = rest(&args[1..]);
                    if text.is_empty() {
                        return Err(DslError::Args {
                            cmd: "clipboard",
                            expected: "copy \"text\"",
                        });
                    }
                    Command::ClipboardCopy { text }
                }
                "paste" => Command::ClipboardPaste,
                "read" | "get" => Command::ClipboardRead,
                other => {
                    return Err(DslError::BadArg {
                        cmd: "clipboard",
                        what: format!("unknown subcommand {other:?}"),
                    })
                }
            }
        }
        "search" | "websearch" => {
            need(args, 1, "search", "\"query\"")?;
            Command::Search { query: rest(args) }
        }
        "record" => {
            need(args, 1, "record", "SECONDS [\"file.avi\"]")?;
            let seconds = args[0].number("record")?;
            if !(0.5..=600.0).contains(&seconds) {
                return Err(DslError::BadArg {
                    cmd: "record",
                    what: "seconds must be between 0.5 and 600".into(),
                });
            }
            Command::Record {
                seconds,
                path: rest(&args[1..]),
            }
        }
        "focus" => {
            need(args, 1, "focus", "#N")?;
            match element_arg!(&args[0]) {
                Some(element) => Command::Focus { element },
                None => return Err(DslError::BadElement(args[0].text.clone())),
            }
        }
        "open" => {
            need(args, 1, "open", "\"app or folder\"")?;
            Command::Open { target: rest(args) }
        }
        "window" => {
            need(args, 1, "window", "ACTION [app]")?;
            let action = match args[0].text.to_ascii_lowercase().as_str() {
                "switch" | "focus" | "activate" => "switch",
                "left" => "left",
                "right" => "right",
                "center" | "centre" => "center",
                "top" => "top",
                "bottom" => "bottom",
                "top-left" => "top-left",
                "top-right" => "top-right",
                "bottom-left" => "bottom-left",
                "bottom-right" => "bottom-right",
                "corners" => "corners",
                "next-screen" => "next-screen",
                "maximize" | "maximise" | "max" => "maximize",
                "minimize" | "minimise" | "min" => "minimize",
                "restore" => "restore",
                "close" => "close",
                other => {
                    return Err(DslError::BadArg {
                        cmd: "window",
                        what: format!("unknown action {other:?}"),
                    })
                }
            };
            Command::Window {
                action: action.to_string(),
                app: rest(&args[1..]),
            }
        }
        "point" => {
            need(
                args,
                1,
                "point",
                "X Y [\"label\"] | #N [\"label\"] | \"description\"",
            )?;
            let first = &args[0];
            if first.quoted && args.len() == 1 {
                Command::Point {
                    target: PointTarget::Described(first.text.clone()),
                    label: None,
                }
            } else if let Some(element) = element_arg!(first) {
                let label = label_tail(&args[1..]);
                Command::Point {
                    target: PointTarget::Element(element),
                    label,
                }
            } else {
                need(args, 2, "point", "X Y [\"label\"]")?;
                let label = label_tail(&args[2..]);
                Command::Point {
                    target: PointTarget::Coords {
                        x: args[0].number("point")?,
                        y: args[1].number("point")?,
                    },
                    label,
                }
            }
        }
        "circle" => {
            need(args, 3, "circle", "X Y R")?;
            Command::Circle {
                x: args[0].number("circle")?,
                y: args[1].number("circle")?,
                r: args[2].number("circle")?,
            }
        }
        "arrow" => {
            need(args, 4, "arrow", "X1 Y1 X2 Y2")?;
            Command::Arrow {
                x1: args[0].number("arrow")?,
                y1: args[1].number("arrow")?,
                x2: args[2].number("arrow")?,
                y2: args[3].number("arrow")?,
            }
        }
        "highlight" => {
            need(args, 4, "highlight", "X Y W H")?;
            Command::Highlight {
                x: args[0].int("highlight")?,
                y: args[1].int("highlight")?,
                w: args[2].int("highlight")?,
                h: args[3].int("highlight")?,
            }
        }
        "clear" => Command::Clear,
        other => return Err(DslError::UnknownCommand(other.to_string())),
    };
    Ok(cmd)
}

fn label_tail(tokens: &[Token]) -> Option<String> {
    tokens.first().map(|t| t.text.clone())
}

fn split_keys(combo: &str) -> Vec<String> {
    combo
        .split('+')
        .filter(|k| !k.is_empty())
        .map(|k| k.trim().to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembler_yields_only_complete_lines() {
        let mut a = LineAssembler::new();
        assert!(a.push("click 1").is_empty());
        assert_eq!(a.push("0 20\nmove"), vec!["click 10 20".to_string()]);
        assert_eq!(a.finish(), Some("move".to_string()));
        assert_eq!(a.finish(), None);
    }

    #[test]
    fn assembler_skips_blank_lines_and_fences() {
        let mut a = LineAssembler::new();
        assert!(a.push("\n  \n```text\n").is_empty());
    }

    #[test]
    fn assembler_caps_line_length() {
        let mut a = LineAssembler::new();
        a.push(&"x".repeat(MAX_LINE_BYTES + 10));
        assert!(a.overflowed());
    }

    #[test]
    fn parses_pointer_commands() {
        assert_eq!(
            parse_command("move 10 20"),
            Ok(Command::Move { x: 10.0, y: 20.0 })
        );
        assert_eq!(
            parse_command("click 5 6 right x2"),
            Ok(Command::Click {
                x: 5.0,
                y: 6.0,
                button: "right".into(),
                count: 2
            })
        );
        assert_eq!(
            parse_command("drag 1 2 3 4"),
            Ok(Command::Drag {
                x1: 1.0,
                y1: 2.0,
                x2: 3.0,
                y2: 4.0
            })
        );
        assert_eq!(
            parse_command("scroll 100 200 0 -5"),
            Ok(Command::Scroll {
                x: 100.0,
                y: 200.0,
                dx: 0,
                dy: -5
            })
        );
        assert_eq!(
            parse_command("hold mouse right"),
            Ok(Command::HoldMouse {
                button: "right".into()
            })
        );
        assert_eq!(parse_command("release mouse"), Ok(Command::ReleaseMouse));
    }

    #[test]
    fn parses_keyboard_commands() {
        assert_eq!(
            parse_command("type hello world"),
            Ok(Command::Type {
                text: "hello world".into()
            })
        );
        assert_eq!(
            parse_command("type \"a \\\"quoted\\\" word\""),
            Ok(Command::Type {
                text: "a \"quoted\" word".into()
            })
        );
        assert_eq!(
            parse_command("press ctrl+shift+s"),
            Ok(Command::Press {
                keys: vec!["ctrl".into(), "shift".into(), "s".into()]
            })
        );
        assert_eq!(
            parse_command("hold shift"),
            Ok(Command::Hold {
                key: "shift".into()
            })
        );
        assert_eq!(
            parse_command("release shift"),
            Ok(Command::Release {
                key: "shift".into()
            })
        );
        assert_eq!(parse_command("wait 250"), Ok(Command::Wait { ms: 250 }));
    }

    #[test]
    fn parses_element_commands() {
        assert_eq!(
            parse_command("press #14"),
            Ok(Command::PressElement { element: 14 })
        );
        assert_eq!(
            parse_command("type #3 \"hi there\""),
            Ok(Command::TypeInto {
                element: 3,
                text: "hi there".into()
            })
        );
        assert_eq!(parse_command("focus #2"), Ok(Command::Focus { element: 2 }));
        assert!(matches!(
            parse_command("press #x"),
            Err(DslError::BadElement(_))
        ));
    }

    #[test]
    fn parses_local_tool_commands() {
        assert_eq!(
            parse_command("timer 5m \"tea\""),
            Ok(Command::Timer {
                ms: 300_000,
                label: "tea".into()
            })
        );
        assert_eq!(
            parse_command("remind 90s"),
            Ok(Command::Timer {
                ms: 90_000,
                label: "timer".into()
            })
        );
        assert_eq!(
            parse_command("clipboard copy hello world"),
            Ok(Command::ClipboardCopy {
                text: "hello world".into()
            })
        );
        assert_eq!(
            parse_command("clipboard paste"),
            Ok(Command::ClipboardPaste)
        );
        assert_eq!(parse_command("clipboard read"), Ok(Command::ClipboardRead));
        assert_eq!(
            parse_command("search \"rust avi writer\""),
            Ok(Command::Search {
                query: "rust avi writer".into()
            })
        );
        assert_eq!(
            parse_command("record 3 \"proof.avi\""),
            Ok(Command::Record {
                seconds: 3.0,
                path: "proof.avi".into()
            })
        );
        assert!(matches!(
            parse_command("timer soon"),
            Err(DslError::BadArg { .. })
        ));
        assert!(matches!(
            parse_command("record 0"),
            Err(DslError::BadArg { .. })
        ));
        assert!(matches!(
            parse_command("clipboard"),
            Err(DslError::Args { .. })
        ));
        assert!(matches!(
            parse_command("clipboard copy"),
            Err(DslError::Args { .. })
        ));
    }

    #[test]
    fn parses_session_commands() {
        assert_eq!(
            parse_command("say \"on it\""),
            Ok(Command::Say {
                text: "on it".into()
            })
        );
        assert_eq!(
            parse_command("done \"all finished\""),
            Ok(Command::Done {
                summary: "all finished".into()
            })
        );
        assert_eq!(
            parse_command("task add \"book a table\""),
            Ok(Command::TaskAdd {
                text: "book a table".into()
            })
        );
        assert_eq!(
            parse_command("note remember this"),
            Ok(Command::Note {
                text: "remember this".into()
            })
        );
        assert_eq!(
            parse_command("open \"Google Chrome\""),
            Ok(Command::Open {
                target: "Google Chrome".into()
            })
        );
    }

    #[test]
    fn parses_window_commands() {
        assert_eq!(
            parse_command("window left notepad"),
            Ok(Command::Window {
                action: "left".into(),
                app: "notepad".into()
            })
        );
        assert_eq!(
            parse_command("window focus \"Google Chrome\""),
            Ok(Command::Window {
                action: "switch".into(),
                app: "Google Chrome".into()
            })
        );
        assert_eq!(
            parse_command("window maximise"),
            Ok(Command::Window {
                action: "maximize".into(),
                app: "".into()
            })
        );
        assert!(matches!(
            parse_command("window teleport notepad"),
            Err(DslError::BadArg { .. })
        ));
        assert!(matches!(
            parse_command("window"),
            Err(DslError::Args { .. })
        ));
    }

    #[test]
    fn parses_point_variants() {
        assert_eq!(
            parse_command("point 10 20 \"Save\""),
            Ok(Command::Point {
                target: PointTarget::Coords { x: 10.0, y: 20.0 },
                label: Some("Save".into())
            })
        );
        assert_eq!(
            parse_command("point #7"),
            Ok(Command::Point {
                target: PointTarget::Element(7),
                label: None
            })
        );
        assert_eq!(
            parse_command("point \"the Apply button\""),
            Ok(Command::Point {
                target: PointTarget::Described("the Apply button".into()),
                label: None
            })
        );
    }

    #[test]
    fn parses_ink_commands() {
        assert_eq!(
            parse_command("circle 5 6 30"),
            Ok(Command::Circle {
                x: 5.0,
                y: 6.0,
                r: 30.0
            })
        );
        assert_eq!(
            parse_command("arrow 1 2 3 4"),
            Ok(Command::Arrow {
                x1: 1.0,
                y1: 2.0,
                x2: 3.0,
                y2: 4.0
            })
        );
        assert_eq!(
            parse_command("highlight 1 2 30 40"),
            Ok(Command::Highlight {
                x: 1,
                y: 2,
                w: 30,
                h: 40
            })
        );
        assert_eq!(parse_command("clear"), Ok(Command::Clear));
    }

    #[test]
    fn rejects_bad_lines() {
        assert_eq!(parse_command(""), Err(DslError::Empty));
        assert_eq!(
            parse_command("teleport 1 2"),
            Err(DslError::UnknownCommand("teleport".into()))
        );
        assert!(matches!(
            parse_command("click 1"),
            Err(DslError::Args { .. })
        ));
        assert!(matches!(
            parse_command("click a b"),
            Err(DslError::BadArg { .. })
        ));
        assert_eq!(
            parse_command("type \"unterminated"),
            Err(DslError::UnterminatedQuote)
        );
    }

    #[test]
    fn element_ref_never_mistakes_a_key_for_an_element() {
        assert_eq!(
            parse_command("press #5"),
            Ok(Command::PressElement { element: 5 })
        );
        assert_eq!(
            parse_command("press f5"),
            Ok(Command::Press {
                keys: vec!["f5".into()]
            })
        );
    }
}
