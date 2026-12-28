//! Use the screen by voice: "click Save", "show numbers", "click 5".
//!
//! No model call. The names come from Windows UI Automation, so a command
//! takes only the time to read the window.

use crate::words::key;
use bluemoon_uia::UiaElement;

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    Click {
        target: String,
        kind: Kind,
    },
    ShowNumbers,
    HideNumbers,
    Confirm,
    /// Move the mouse pointer to a control. Do not press it.
    Point {
        target: String,
    },
    /// Mark a control. Do not press it.
    Show {
        target: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Single,
    Double,
    Right,
}

/// Read one spoken command. A bare "click" stays the click at the pointer.
pub fn parse(spoken: &str) -> Option<UiCommand> {
    let words = key(spoken);
    match words.as_str() {
        "show numbers" => return Some(UiCommand::ShowNumbers),
        "hide numbers" => return Some(UiCommand::HideNumbers),
        "confirm" => return Some(UiCommand::Confirm),
        _ => {}
    }
    // "Press send" names a button: no key has that name.
    if let Some(name) = words.strip_prefix("press ") {
        let name = name.strip_prefix("the ").unwrap_or(name);
        let name = name.strip_suffix(" button").unwrap_or(name);
        let is_key = |w: &str| bluemoon_input::keys::vk(w).is_some();
        const NOT_A_NAME: &[&str] = &["it", "this", "that", "here", "key", "keys", "page", "caps"];
        let could_be = |w: &str| !is_key(w) && !NOT_A_NAME.contains(&w);
        if name.split([' ', '+']).count() <= 3 && name.split([' ', '+']).all(could_be) {
            return Some(UiCommand::Click {
                target: name.to_string(),
                kind: Kind::Single,
            });
        }
    }
    if let Some(target) = point_target(&words) {
        return Some(UiCommand::Point { target });
    }
    let asked = [
        "where is the ",
        "where is ",
        "wheres the ",
        "wheres ",
        "point to the ",
        "point to ",
    ]
    .iter()
    .find_map(|p| words.strip_prefix(p));
    if let Some(rest) = asked {
        let rest = rest.strip_suffix(" button").unwrap_or(rest);
        // A long question is for the agent.
        return (!rest.is_empty() && rest.split(' ').count() <= 4).then(|| UiCommand::Show {
            target: rest.to_string(),
        });
    }
    let (kind, rest) = [
        ("double click ", Kind::Double),
        ("right click ", Kind::Right),
        ("click on ", Kind::Single),
        ("click ", Kind::Single),
        ("tap ", Kind::Single),
        ("select ", Kind::Single),
    ]
    .iter()
    .find_map(|(prefix, kind)| Some((*kind, words.strip_prefix(prefix)?)))?;
    let rest = rest.strip_prefix("the ").unwrap_or(rest);
    let rest = [" button", " link", " tab", " menu"]
        .iter()
        .find_map(|suffix| rest.strip_suffix(suffix))
        .unwrap_or(rest);
    (!rest.is_empty()).then(|| UiCommand::Click {
        target: rest.to_string(),
        kind,
    })
}

/// "take my cursor to where the plus sign is": "plus sign".
fn point_target(words: &str) -> Option<String> {
    let words: Vec<&str> = words.split(' ').collect();
    let at = words
        .iter()
        .take(5)
        .position(|w| ["cursor", "mouse", "pointer"].contains(w))?;
    let moves = words[..at]
        .iter()
        .any(|w| ["take", "move", "put", "bring", "get", "point"].contains(w));
    let mut rest = &words[at + 1..];
    let drop_first = [
        "to", "on", "over", "onto", "where", "the", "there", "a", "at",
    ];
    while rest.first().is_some_and(|w| drop_first.contains(w)) {
        rest = &rest[1..];
    }
    while rest
        .last()
        .is_some_and(|w| ["is", "there", "and", "please"].contains(w))
    {
        rest = &rest[..rest.len() - 1];
    }
    // "left 200" is a direction, not a thing.
    let direction = rest
        .first()
        .is_some_and(|w| ["left", "right", "up", "down"].contains(w));
    (moves && !direction && (1..=5).contains(&rest.len())).then(|| rest.join(" "))
}

/// What people call a picture on a button, and the name that programs give it.
fn other_names(target: &str) -> &'static [&'static str] {
    const PICTURES: &[(&[&str], &[&str])] = &[
        (&["plus"], &["new tab", "add", "new", "create"]),
        (&["cross", "x"], &["close"]),
        (&["dots"], &["settings and more", "more", "options", "menu"]),
        (&["hamburger", "lines"], &["menu", "navigation"]),
        (&["gear", "cog"], &["settings"]),
        (&["magnifier", "magnifying"], &["search"]),
        (&["bell"], &["notifications"]),
        (&["house"], &["home"]),
        (&["bin", "trash"], &["delete", "recycle bin"]),
        (&["mic"], &["microphone", "dictate", "voice"]),
    ];
    PICTURES
        .iter()
        .find(|(said, _)| target.split(' ').any(|w| said.contains(&w)))
        .map_or(&[], |(_, names)| *names)
}

/// True when a word names a picture and not a control: "house", "bell".
pub fn is_picture_word(target: &str) -> bool {
    !other_names(target).is_empty()
}

/// The control for a name or for a picture: "plus sign" finds "New Tab".
pub fn find_control<'a>(target: &str, elements: &'a [UiaElement]) -> Option<&'a UiaElement> {
    best_match(target, elements).or_else(|| {
        let bare = ["sign", "icon", "symbol", "button"]
            .iter()
            .fold(target.to_string(), |t, w| t.replace(w, ""));
        best_match(bare.trim(), elements)
            .filter(|_| !bare.trim().is_empty())
            .or_else(|| {
                other_names(target)
                    .iter()
                    .find_map(|name| best_match(name, elements))
            })
    })
}

/// Is this a number of the list on the screen, not the name of a control?
pub fn is_number(target: &str) -> bool {
    number(target).is_some()
}

/// A spoken number, as digits or as a word up to twenty.
fn number(text: &str) -> Option<u32> {
    const WORDS: [&str; 20] = [
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
        "twenty",
    ];
    let text = text.strip_prefix("number ").unwrap_or(text);
    text.parse()
        .ok()
        .or_else(|| WORDS.iter().position(|w| *w == text).map(|i| i as u32 + 1))
}

/// The control that the words mean. The full name wins, then the start of a
/// name, then all spoken words in a name. Two equal names: the first one.
pub fn best_match<'a>(target: &str, elements: &'a [UiaElement]) -> Option<&'a UiaElement> {
    let usable = |e: &&UiaElement| e.enabled && !e.is_password;
    if let Some(n) = number(target) {
        return elements.iter().filter(usable).find(|e| e.id == n);
    }
    let named = || {
        elements
            .iter()
            .filter(usable)
            .map(|e| (key(&e.name), e))
            .filter(|(name, _)| !name.is_empty())
    };
    let words: Vec<&str> = target.split(' ').collect();
    named()
        .find(|(name, _)| name == target)
        .or_else(|| named().find(|(name, _)| name.starts_with(&format!("{target} "))))
        .or_else(|| {
            named().find(|(name, _)| {
                let have: Vec<&str> = name.split(' ').collect();
                words.iter().all(|w| have.contains(w))
            })
        })
        .map(|(_, e)| e)
}

/// Buttons that send, delete or pay need a spoken "confirm". So does a button
/// with no name, because an icon can also send or delete.
pub fn needs_confirm(element: &UiaElement) -> bool {
    bluemoon_safety::target::press_reason(&element.role, &element.name).is_some()
}

#[cfg(windows)]
pub use win::VoiceUi;

#[cfg(windows)]
mod win {
    use super::*;
    use bluemoon_overlay::{InkItem, Overlay};
    use bluemoon_uia::{UiaAction, UiaEngine, UiaError};
    use std::time::{Duration, Instant};

    const MAX_CONTROLS: usize = 300;
    /// How long "confirm" is valid.
    const CONFIRM_WINDOW: Duration = Duration::from_secs(10);

    fn not_here(target: &str) -> String {
        format!("I do not see \"{target}\" in this window")
    }

    fn front_is(hwnd: isize) -> bool {
        bluemoon_core::winlist::foreground().is_some_and(|w| w.hwnd == hwnd)
    }

    /// Keeps the UI Automation engine and the last numbers between commands.
    #[derive(Default)]
    pub struct VoiceUi {
        engine: Option<UiaEngine>,
        /// The window and its controls while numbers are on screen.
        shown: Option<(isize, Vec<UiaElement>)>,
        /// A risky control that waits for "confirm".
        waiting: Option<(isize, UiaElement, Kind, Instant)>,
    }

    impl VoiceUi {
        fn read(&mut self) -> Result<(isize, Vec<UiaElement>), String> {
            let window = bluemoon_core::winlist::foreground().ok_or("no window in front")?;
            if self.engine.is_none() {
                self.engine = Some(UiaEngine::spawn().map_err(|e| e.to_string())?);
            }
            let engine = self.engine.as_ref().ok_or("no UI Automation")?;
            let elements = engine
                .tree(window.hwnd, MAX_CONTROLS)
                .map_err(|e| e.to_string())?;
            Ok((window.hwnd, elements))
        }

        /// True while a risky control waits for a yes.
        pub fn is_waiting(&self) -> bool {
            self.waiting
                .as_ref()
                .is_some_and(|(_, _, _, at)| at.elapsed() < CONFIRM_WINDOW)
        }

        pub fn forget(&mut self) {
            self.waiting = None;
        }

        /// True when typed words go to a text field of the page, or to the
        /// document of an editor.
        pub fn can_type(&mut self, is_editor: bool) -> bool {
            use bluemoon_uia::engine::Focus;
            if self.engine.is_none() {
                self.engine = UiaEngine::spawn().ok();
            }
            match self.engine.as_ref().map(UiaEngine::focus) {
                Some(Ok(Focus::TextBox)) => true,
                Some(Ok(Focus::Document)) => is_editor,
                _ => false,
            }
        }

        /// Press with UI Automation. The mouse is used only when the control
        /// cannot be pressed that way, never after another failure.
        fn press(&mut self, hwnd: isize, element: &UiaElement, kind: Kind) -> Result<(), String> {
            if !front_is(hwnd) {
                return Err("The window changed. Say the command again.".into());
            }
            if kind == Kind::Single {
                if let Some(engine) = &self.engine {
                    match engine.act(hwnd, element, UiaAction::Press, None) {
                        Ok(()) => return Ok(()),
                        Err(UiaError::Unsupported(_)) => {}
                        // A stale target must never become a blind click.
                        Err(e) => return Err(e.to_string()),
                    }
                }
            }
            let at = element.rect.center();
            let line = match kind {
                Kind::Single => format!("click {:.0} {:.0}", at.x, at.y),
                Kind::Double => format!("double {:.0} {:.0}", at.x, at.y),
                Kind::Right => format!("click {:.0} {:.0} right", at.x, at.y),
            };
            let command = bluemoon_core::dsl::parse_command(&line).map_err(|e| format!("{e}"))?;
            crate::session::send(&command)
        }

        /// Do one command. The result is a short text for the island.
        pub fn run(
            &mut self,
            command: UiCommand,
            overlay: Option<&Overlay>,
        ) -> Result<String, String> {
            let waiting = self.waiting.take();
            match command {
                UiCommand::Confirm => {
                    let (hwnd, element, kind, asked) =
                        waiting.ok_or("nothing waits for confirm")?;
                    if asked.elapsed() > CONFIRM_WINDOW {
                        return Err("Too late. Say the command again.".into());
                    }
                    self.press(hwnd, &element, kind)?;
                    Ok(format!("Clicked {}", element.name))
                }
                UiCommand::HideNumbers => {
                    self.shown = None;
                    if let Some(ov) = overlay {
                        ov.clear();
                    }
                    Ok(String::new())
                }
                UiCommand::ShowNumbers => {
                    let (hwnd, elements) = self.read()?;
                    let count = elements.len();
                    if let Some(ov) = overlay {
                        let origin = bluemoon_core::coord::VirtualDesktop::current().origin;
                        ov.set_ink(
                            elements
                                .iter()
                                .map(|e| InkItem::Label {
                                    x: f64::from(e.rect.x - origin.x),
                                    y: f64::from(e.rect.y - origin.y),
                                    text: e.id.to_string(),
                                    color: "#6FA8FF".into(),
                                })
                                .collect(),
                        );
                    }
                    self.shown = Some((hwnd, elements));
                    Ok(format!("{count} numbers. Say click and a number."))
                }
                UiCommand::Point { target } => {
                    let (_, elements) = self.read()?;
                    let element =
                        find_control(&target, &elements).ok_or_else(|| not_here(&target))?;
                    let at = element.rect.center();
                    let line = format!("move {:.0} {:.0}", at.x, at.y);
                    let command =
                        bluemoon_core::dsl::parse_command(&line).map_err(|e| format!("{e}"))?;
                    crate::session::send(&command)?;
                    Ok(format!("{} is here. Say press.", element.name))
                }
                UiCommand::Show { target } => {
                    let (_, elements) = self.read()?;
                    let element =
                        find_control(&target, &elements).ok_or_else(|| not_here(&target))?;
                    if let Some(ov) = overlay {
                        let origin = bluemoon_core::coord::VirtualDesktop::current().origin;
                        let mut rect = element.rect;
                        rect.x -= origin.x + 6;
                        rect.y -= origin.y + 6;
                        rect.width += 12;
                        rect.height += 12;
                        ov.set_ink(vec![InkItem::Highlight {
                            rect,
                            color: "#6FA8FF".into(),
                        }]);
                    }
                    Ok(format!("{} is here", element.name))
                }
                UiCommand::Click { target, kind } => {
                    // A number means the numbers on screen, in the same window.
                    let shown = self.shown.take();
                    let (hwnd, elements) = if number(&target).is_some() {
                        shown
                            .filter(|(hwnd, _)| front_is(*hwnd))
                            .ok_or("Say show numbers first")?
                    } else {
                        self.read()?
                    };
                    if let Some(ov) = overlay {
                        ov.clear();
                    }
                    let element = find_control(&target, &elements)
                        .ok_or_else(|| not_here(&target))?
                        .clone();
                    if needs_confirm(&element) {
                        let text = format!("Say confirm to click {}", element.name);
                        self.waiting = Some((hwnd, element, kind, Instant::now()));
                        return Ok(text);
                    }
                    self.press(hwnd, &element, kind)?;
                    Ok(format!("Clicked {}", element.name))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use bluemoon_core::types::Rect;

    fn control(id: u32, name: &str) -> UiaElement {
        UiaElement {
            id,
            role: "Button".into(),
            name: name.into(),
            automation_id: String::new(),
            value: None,
            rect: Rect::new(0, 0, 10, 10),
            enabled: true,
            is_password: false,
            patterns: Vec::new(),
            runtime_id: Vec::new(),
            dialog: None,
            ancestor: None,
        }
    }

    /// Clicks a real window. Open the `bm-click-test` window first, then:
    /// `cargo test -p bluemoon-cli --lib click_live -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn click_live() {
        let mut ui = VoiceUi::default();
        for spoken in [
            "click save",
            "click next page",
            "click delete file",
            "confirm",
        ] {
            let front = bluemoon_core::winlist::foreground().unwrap();
            assert_eq!(front.title, "bm-click-test", "another window has the focus");
            let started = std::time::Instant::now();
            let result = ui.run(parse(spoken).unwrap(), None);
            println!(
                "{spoken:>18}: {:>4} ms  {result:?}",
                started.elapsed().as_millis()
            );
        }
    }

    #[test]
    fn a_number_is_not_a_name() {
        assert!(is_number("40") && is_number("two"));
        assert!(!is_number("comments") && !is_number("423 comments"));
    }

    #[test]
    fn spoken_commands_are_read() {
        assert_eq!(
            parse("Click the Save button."),
            Some(UiCommand::Click {
                target: "save".into(),
                kind: Kind::Single
            })
        );
        assert_eq!(
            parse("Double click report"),
            Some(UiCommand::Click {
                target: "report".into(),
                kind: Kind::Double
            })
        );
        assert_eq!(parse("Show numbers."), Some(UiCommand::ShowNumbers));
        assert_eq!(parse("click"), None);
        assert_eq!(parse("the click was loud"), None);
    }

    #[test]
    fn press_with_a_name_is_a_button_and_with_a_key_is_a_key() {
        let named = |said: &str| matches!(parse(said), Some(UiCommand::Click { .. }));
        assert!(named("press submit") && named("press the save draft"));
        assert_eq!(
            parse("press the publish button"),
            Some(UiCommand::Click {
                target: "publish".into(),
                kind: Kind::Single
            })
        );
        for key in [
            "press enter",
            "press control s",
            "press page down",
            "press f5",
            "press tab",
        ] {
            assert!(!named(key), "{key}");
        }
    }

    #[test]
    fn where_is_marks_and_does_not_press() {
        for said in ["Where is the Save button?", "Where's save", "point to Save"] {
            let want = UiCommand::Show {
                target: "save".into(),
            };
            assert_eq!(parse(said), Some(want), "{said}");
        }
        assert_eq!(parse("where is the best place to eat tonight"), None);
    }

    #[test]
    fn the_cursor_goes_to_a_thing() {
        for (said, target) in [
            (
                "Take my cursor to where the plus sign is there",
                "plus sign",
            ),
            ("move the mouse to Save", "save"),
            ("put my pointer on the address bar please", "address bar"),
        ] {
            let want = UiCommand::Point {
                target: target.into(),
            };
            assert_eq!(parse(said), Some(want), "{said}");
        }
        assert_eq!(parse("take my cursor"), None);
        assert_eq!(parse("the mouse ran to the kitchen"), None);
    }

    #[test]
    fn a_picture_finds_its_button() {
        let controls = [
            control(1, "Close"),
            control(2, "New Tab"),
            control(3, "News"),
        ];
        let id = |t: &str| find_control(t, &controls).map(|e| e.id);
        assert_eq!(id("plus sign"), Some(2));
        assert_eq!(id("cross"), Some(1));
        assert_eq!(id("rocket"), None);
    }

    #[test]
    fn the_closest_name_wins() {
        let controls = [
            control(1, "Save as"),
            control(2, "Save"),
            control(3, "Open recent file"),
        ];
        assert_eq!(best_match("save", &controls).map(|e| e.id), Some(2));
        assert_eq!(best_match("open", &controls).map(|e| e.id), Some(3));
        assert_eq!(best_match("recent file", &controls).map(|e| e.id), Some(3));
        assert_eq!(best_match("three", &controls).map(|e| e.id), Some(3));
        assert_eq!(best_match("print", &controls).map(|e| e.id), None);
    }

    #[test]
    fn password_and_disabled_controls_are_never_chosen() {
        let mut secret = control(1, "Password");
        secret.is_password = true;
        let mut off = control(2, "Apply");
        off.enabled = false;
        assert!(best_match("password", &[secret]).is_none());
        assert!(best_match("apply", &[off]).is_none());
    }

    #[test]
    fn send_and_delete_need_confirm() {
        assert!(needs_confirm(&control(1, "Send")));
        assert!(needs_confirm(&control(2, "Delete chat")));
        assert!(!needs_confirm(&control(3, "Next")));
        // These can be undone, or say nothing about sending.
        assert!(!needs_confirm(&control(4, "Delete file")));
        assert!(!needs_confirm(&control(5, " ")));
    }
}
