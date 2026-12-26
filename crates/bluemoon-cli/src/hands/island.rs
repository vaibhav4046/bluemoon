//! What the island says about a step, in plain words. It never says what is
//! typed, and it drops the question part of an address.

use bluemoon_core::dsl::Command;
use bluemoon_uia::UiaElement;

use super::Act;
use crate::files::FileAct;

/// A name from the screen or from the model, short enough for the island.
fn short(text: &str) -> String {
    const MOST: usize = 24;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MOST {
        return line;
    }
    let start: String = line.chars().take(MOST).collect();
    format!("{}\u{2026}", start.trim_end())
}

/// "https://me@arxiv.org/search?q=x" is "arxiv.org/search".
fn place(target: &str) -> String {
    let target = target.split(['?', '#']).next().unwrap_or_default();
    let target = target.split_once("://").map_or(target, |(_, rest)| rest);
    let target = target.rsplit_once('@').map_or(target, |(_, rest)| rest);
    short(target.trim_end_matches('/'))
}

fn with(verb: &str, name: &str) -> String {
    let name = short(name);
    if name.is_empty() {
        verb.to_string()
    } else {
        format!("{verb} {name}")
    }
}

/// A chord such as "ctrl+s" is safe to show. Anything longer is not a chord.
fn chord(keys: &str) -> String {
    let is_chord = keys.len() <= 20 && !keys.contains(char::is_whitespace);
    if is_chord {
        with("Pressing", keys)
    } else {
        "Pressing a key".into()
    }
}

pub(super) fn step_words(action: &Act, control: Option<&UiaElement>) -> String {
    let name = control.map_or("", |c| c.name.as_str());
    match action {
        Act::Open(target) => with("Opening", &place(target)),
        Act::Press(_) | Act::Again(_) => with("Pressing", name),
        Act::Dbl(_) => with("Opening", name),
        Act::Set(..) => with("Writing in", name),
        Act::Pick(..) => with("Choosing in", name),
        Act::On(_) => with("Ticking", name),
        Act::Off(_) => with("Clearing", name),
        Act::Add(_) => with("Selecting", name),
        Act::Menu(_) => with("Opening the menu of", name),
        Act::Type(_) => "Typing".into(),
        Act::Key(keys) => chord(keys),
        Act::Scroll(true) => "Scrolling down".into(),
        Act::Scroll(false) => "Scrolling up".into(),
        Act::File(FileAct::Read(_)) => "Reading a file".into(),
        Act::File(_) => "Working with files".into(),
        Act::Find(_) => "Looking for the file".into(),
        Act::Reveal(_) => "Opening its folder".into(),
        _ => "Working".into(),
    }
}

/// The question before a risky command: what is done, to what, and why it
/// asks. The person sees only this, so it names the target in full and never
/// what is typed.
pub(crate) fn question(
    command: &Command,
    controls: &[UiaElement],
    window: &str,
    reason: &str,
) -> String {
    use bluemoon_safety::target::shown_address;
    let clip = |text: &str| {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        match line.char_indices().nth(160) {
            Some((at, _)) => format!("{}\u{2026}", &line[..at]),
            None => line,
        }
    };
    let quoted = |name: &str| format!("\"{}\"", clip(name));
    let place = if window.trim().is_empty() {
        "the front window".to_string()
    } else {
        quoted(window)
    };
    let by_id = |id: &u32| match controls.iter().find(|c| c.id == *id) {
        Some(c) if !c.name.trim().is_empty() => quoted(&c.name),
        _ => format!("control #{id} in {place}"),
    };
    // The smallest control at the point is the one that gets the click.
    let at = |x: f64, y: f64| {
        let point = bluemoon_core::types::Point::new(x, y);
        controls
            .iter()
            .filter(|c| c.rect.contains(point) && !c.name.trim().is_empty())
            .min_by_key(|c| i64::from(c.rect.width) * i64::from(c.rect.height))
            .map_or_else(
                || format!("the point {x:.0}, {y:.0} in {place}"),
                |c| quoted(&c.name),
            )
    };
    let keys = |keys: String| {
        let is_chord = keys.len() <= 20 && !keys.contains(char::is_whitespace);
        if is_chord {
            keys
        } else {
            "a key".into()
        }
    };
    let mut why = reason;
    let mut what = match command {
        Command::Open { target } if target.contains(['.', ':']) => {
            why = why.strip_prefix(&format!("{target}: ")).unwrap_or(why);
            format!("Open {}", shown_address(target))
        }
        Command::Open { target } => format!("Open {}", clip(target)),
        Command::PressElement { element } => format!("Press {}", by_id(element)),
        Command::Click { x, y, .. } => format!("Click {}", at(*x, *y)),
        Command::Double { x, y } => format!("Double click {}", at(*x, *y)),
        Command::Drag { x1, y1, x2, y2 } => {
            format!("Drag from {} to {}", at(*x1, *y1), at(*x2, *y2))
        }
        Command::HoldMouse { .. } => format!("Hold the mouse button in {place}"),
        Command::ReleaseMouse => format!("Release the mouse button in {place}"),
        Command::TypeInto { element, .. } => format!("Write in {}", by_id(element)),
        Command::Type { .. } => format!("Type text in {place}"),
        Command::Press { keys: k } => format!("Press {} in {place}", keys(k.join("+"))),
        Command::Hold { key } => format!("Hold {} in {place}", keys(key.clone())),
        Command::Release { key } => format!("Release {} in {place}", keys(key.clone())),
        Command::ClipboardPaste => format!("Paste in {place}"),
        Command::Window { action, app } => format!("{} the window of {}", clip(action), clip(app)),
        _ => format!("Do this step in {place}"),
    };
    // Text for the address bar goes somewhere: the address is the target.
    if let Command::Type { text } | Command::TypeInto { text, .. } = command {
        if let Some(rest) = why.strip_prefix(&format!("\"{}\": ", text.trim())) {
            (what, why) = (format!("Open {}", shown_address(text.trim())), rest);
        }
    }
    // "\"Send\": this sends a message" must not say the name two times.
    if let Some((head, rest)) = why.split_once("\": ") {
        if head.starts_with('"') && what.contains(&head[1..]) {
            why = rest;
        }
    }
    let why = why.trim_end_matches(['.', '?']);
    let mut letters = why.chars();
    let why: String = letters
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(letters).collect());
    format!("{what}? {why}.")
}

/// The same for a command of the agent that sees the picture.
pub(crate) fn command_words(command: &Command, controls: &[UiaElement]) -> String {
    let name = |number: &u32| {
        let found = controls.iter().find(|c| c.id == *number);
        found.map_or("", |c| c.name.as_str())
    };
    match command {
        Command::Open { target } => with("Opening", &place(target)),
        Command::Click { .. } | Command::Double { .. } => "Clicking".into(),
        Command::PressElement { element } => with("Pressing", name(element)),
        Command::TypeInto { element, .. } => with("Writing in", name(element)),
        Command::Type { .. } => "Typing".into(),
        Command::Press { keys } => chord(&keys.join("+")),
        Command::Scroll { .. } => "Scrolling".into(),
        Command::Drag { .. } => "Dragging".into(),
        Command::Wait { .. } => "Waiting for the screen".into(),
        Command::Search { .. } => "Searching the web".into(),
        Command::ClipboardPaste => "Pasting".into(),
        Command::Done { .. } => "Finishing".into(),
        _ => "Working".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control(name: &str) -> UiaElement {
        UiaElement {
            id: 1,
            role: "Edit".into(),
            name: name.into(),
            value: Some("hunter2".into()),
            automation_id: String::new(),
            ancestor: None,
            dialog: None,
            rect: bluemoon_core::types::Rect::new(0, 0, 10, 10),
            enabled: true,
            is_password: false,
            patterns: Vec::new(),
            runtime_id: vec![1],
        }
    }

    #[test]
    fn a_question_names_the_action_and_its_target() {
        let mut send = control("Send");
        send.value = None;
        let ask = |c: Command, reason: &str| question(&c, &[send.clone()], "Mail - Edge", reason);
        assert_eq!(
            ask(
                Command::PressElement { element: 1 },
                "\"Send\": this sends a message"
            ),
            "Press \"Send\"? This sends a message."
        );
        let click = Command::Click {
            x: 5.0,
            y: 5.0,
            button: "left".into(),
            count: 1,
        };
        assert_eq!(ask(click, "this pays"), "Click \"Send\"? This pays.");
        let chord = Command::Press {
            keys: vec!["ctrl".into(), "enter".into()],
        };
        assert_eq!(
            ask(chord, "Enter can send what is written"),
            "Press ctrl+enter in \"Mail - Edge\"? Enter can send what is written."
        );
        let typed = Command::Type {
            text: "hunter2".into(),
        };
        let said = ask(typed, "this is a password field");
        assert!(
            !said.contains("hunter2") && said.contains("Mail - Edge"),
            "{said}"
        );
        let scroll = Command::Scroll {
            x: 0.0,
            y: 0.0,
            dx: 0,
            dy: 1,
        };
        assert!(!ask(scroll, "why").contains("Working"));
    }

    #[test]
    fn a_question_shows_where_an_address_really_goes() {
        let target = "https://accounts.google.com@evil.ru/signin?";
        let open = Command::Open {
            target: target.into(),
        };
        let why = format!("{target}: this address hides where it goes");
        assert_eq!(
            question(&open, &[], "", &why),
            "Open evil.ru/signin? This address hides where it goes."
        );
    }

    #[test]
    fn a_step_reads_in_plain_words() {
        let open = Act::Open("arxiv.org".into());
        assert_eq!(step_words(&open, None), "Opening arxiv.org");
        let search = control("Search");
        assert_eq!(step_words(&Act::Press(1), Some(&search)), "Pressing Search");
        assert_eq!(
            step_words(&Act::Key("enter".into()), None),
            "Pressing enter"
        );
        let long = control(&"word ".repeat(30));
        assert!(step_words(&Act::Press(1), Some(&long)).chars().count() <= 34);
    }

    #[test]
    fn the_island_never_says_what_is_typed() {
        let field = control("Name");
        for action in [
            Act::Set(1, "hunter2".into()),
            Act::Pick(1, "hunter2".into()),
            Act::Type("hunter2".into()),
            Act::Key("my pin is hunter2".into()),
            Act::Open("https://me:hunter2@shop.com/a?token=hunter2#hunter2".into()),
        ] {
            let said = step_words(&action, Some(&field));
            assert!(!said.contains("hunter2"), "{action:?}: {said}");
        }
        for line in [
            Command::Type {
                text: "hunter2".into(),
            },
            Command::TypeInto {
                element: 1,
                text: "hunter2".into(),
            },
            Command::Search {
                query: "hunter2".into(),
            },
        ] {
            let said = command_words(&line, std::slice::from_ref(&field));
            assert!(!said.contains("hunter2"), "{said}");
        }
    }
}
