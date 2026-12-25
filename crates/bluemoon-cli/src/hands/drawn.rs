//! Windows that draw their own content: games, 3D and drawing programs. They
//! have no fields that Windows knows, and single letters are their commands.

use bluemoon_uia::UiaElement;

use super::{is_browser_title, Window, CHATS};

/// Parts that each window has. They say nothing about the content.
const FRAME: &[&str] = &["Window", "Pane", "TitleBar", "MenuBar", "Custom", "Image"];
const CAPTION: &[&str] = &["minimize", "maximize", "restore", "close", "system"];

/// True when the list has only the frame of the window: a list tells the model
/// nothing, and a picture does.
pub(super) fn draws_itself(controls: &[UiaElement]) -> bool {
    controls.iter().all(|c| {
        let is = |text: &str| CAPTION.contains(&text.trim().to_lowercase().as_str());
        FRAME.contains(&c.role.as_str()) || is(&c.name) || is(&c.automation_id)
    })
}

/// One letter or digit, also with Shift. "." and "-" are a part of a number.
fn is_short_key(chord: &str) -> bool {
    let chord = chord.to_lowercase().replace(' ', "");
    let last = chord.strip_prefix("shift+").unwrap_or(&chord);
    let mut chars = last.chars();
    let is_one =
        matches!((chars.next(), chars.next()), (Some(c), None) if c.is_ascii_alphanumeric());
    is_one || ["period", "minus", ".", "-"].contains(&chord.as_str())
}

/// True when a single key is a command of a program that draws its content.
/// In a browser, a mail or chat program, a shell or a question, one letter can
/// delete, send or agree, so there it asks.
pub(super) fn is_drawing_key(chord: &str, window: &mut dyn Window) -> bool {
    const NO_CANVAS: &[&str] = &["mail", "thunderbird", "terminal", "console", "putty", "ssh"];
    if !is_short_key(chord) {
        return false;
    }
    let Some((role, _)) = window.focused() else {
        return false;
    };
    if !["Window", "Pane", "Custom", "Image"].contains(&role.as_str()) {
        return false;
    }
    let (title, app) = (window.title().to_lowercase(), window.app().to_lowercase());
    let is_other = |text: &str| {
        CHATS.iter().chain(NO_CANVAS).any(|w| text.contains(w))
            || bluemoon_safety::rules::names_a_shell(text)
            || bluemoon_safety::rules::is_shell(Some(text))
    };
    if app.is_empty()
        || is_other(&title)
        || is_other(&app)
        || is_browser_title(&title)
        || crate::executor::is_browser(&app)
    {
        return false;
    }
    // "Y" agrees in a dialog.
    let answers = ["yes", "no", "ok", "cancel", "confirm"];
    !window.is_cut()
        && window.read().is_ok_and(|controls| {
            !controls.iter().any(|c| {
                c.role == "Button" && answers.contains(&c.name.trim().to_lowercase().as_str())
            })
        })
}
