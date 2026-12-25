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
        _ => "Working".into(),
    }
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
