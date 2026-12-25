//! Windows that draw their own content: games, 3D and drawing programs. They
//! have no fields that Windows knows, and single letters are their commands.

use bluemoon_uia::UiaElement;

use super::{is_browser_title, Window, CHATS};

/// Programs where one letter is a tool. A list of the others can never be
/// complete: a remote desktop or a virtual machine also only draws, and there
/// the letters write a command.
const PROGRAMS: &[&str] = &[
    "3dsmax",
    "aseprite",
    "blender",
    "freecad",
    "gimp",
    "illustrator",
    "inkscape",
    "krita",
    "maya",
    "mspaint",
    "paintdotnet",
    "photoshop",
    "sketchup",
];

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

/// "gimp-3.0.exe" is "gimp" with a version.
fn is_drawing_program(exe: &str) -> bool {
    let exe = exe.to_lowercase();
    let name = exe.strip_suffix(".exe").unwrap_or(&exe);
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || ".-_ ".contains(c));
    PROGRAMS.contains(&name)
}

/// True when a single key is a command of a program that draws its content.
/// In all other programs one letter can delete, send, agree or write a command,
/// so there it asks.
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
    let title = window.title().to_lowercase();
    if !is_drawing_program(&window.app())
        || CHATS.iter().chain(NO_CANVAS).any(|w| title.contains(w))
        || bluemoon_safety::rules::names_a_shell(&title)
        || bluemoon_safety::rules::is_shell(Some(&title))
        || is_browser_title(&title)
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
