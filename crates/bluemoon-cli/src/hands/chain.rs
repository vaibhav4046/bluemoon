//! Lets one answer go on after the window changed. A later line can name a
//! control that the model did not see yet, and "done" can name a part of the
//! title or address that code tests. Both save a turn of the model.

use std::sync::atomic::{AtomicBool, Ordering};

use bluemoon_uia::UiaElement;

use super::{first_read, has_page, is_browser_title, new_lines, page_of, read_window, Act, Window};

/// Reads of a new window until the named control is there.
const NAME_LOOKS: usize = 6;
/// Looks at the title until it shows what "done" says.
const PROOF_LOOKS: usize = 4;

/// A control by its kind and its full name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    roles: &'static [&'static str],
    pub(super) name: String,
}

impl Name {
    /// The step before opened the page with this name. The first part of a
    /// title is the name of the page.
    pub(super) fn is_page(&self, title: &str, old_title: &str) -> bool {
        let page = title.split(" - ").next().unwrap_or_default();
        title != old_title && plain(page) == plain(&self.name)
    }
}

/// The kinds that a line can name. The list shows the Windows words, and models
/// also use the plain ones.
fn roles(word: &str) -> Option<&'static [&'static str]> {
    Some(match word.to_ascii_lowercase().as_str() {
        "link" | "hyperlink" => &["Hyperlink"],
        "button" => &["Button", "SplitButton"],
        "splitbutton" => &["SplitButton"],
        "tab" | "tabitem" => &["TabItem"],
        "menuitem" => &["MenuItem"],
        "listitem" => &["ListItem"],
        "treeitem" => &["TreeItem"],
        "dataitem" => &["DataItem"],
        "field" | "box" => &["Edit", "ComboBox"],
        "edit" => &["Edit"],
        "combobox" => &["ComboBox"],
        "checkbox" => &["CheckBox"],
        "radiobutton" => &["RadioButton"],
        "text" => &["Text"],
        "document" => &["Document"],
        _ => return None,
    })
}

/// `link "Talk"`: the kinds, and the text after the first quote.
fn kind_and_rest(rest: &str) -> Option<(&'static [&'static str], &str)> {
    let (word, after) = rest.split_once(' ')?;
    Some((roles(word)?, after.trim().strip_prefix('"')?))
}

/// `press link "Talk"` or `set field "Name" "Ada"`. The number is not known.
pub(super) fn parse_named(verb: &str, rest: &str) -> Option<Act> {
    let (roles, quoted) = kind_and_rest(rest)?;
    let (name, act) = match verb.to_ascii_lowercase().as_str() {
        verb @ ("set" | "type" | "pick" | "select") => {
            let (name, after) = quoted.split_once('"')?;
            let text = after
                .trim_start_matches([' ', '=', ':'])
                .strip_prefix('"')?;
            let text = new_lines(&text[..text.rfind('"')?]);
            let is_pick = verb.ends_with("ick") || verb == "select";
            (
                name,
                if is_pick {
                    Act::Pick(0, text)
                } else {
                    Act::Set(0, text)
                },
            )
        }
        verb => {
            let act = match verb {
                "press" | "click" => Act::Press(0),
                "dbl" => Act::Dbl(0),
                "menu" => Act::Menu(0),
                "on" | "tick" | "check" => Act::On(0),
                "off" | "untick" | "uncheck" => Act::Off(0),
                _ => return None,
            };
            (&quoted[..quoted.rfind('"')?], act)
        }
    };
    let name = name.trim().to_string();
    (!name.is_empty()).then(|| Act::Named(Box::new(act), Name { roles, name }))
}

/// A line that starts to name a control, and a part of it is missing.
pub(super) fn is_cut_name(verb: &str, rest: &str) -> bool {
    const VERBS: &[&str] = &[
        "set", "type", "pick", "select", "press", "click", "dbl", "menu", "on", "tick", "check",
        "off", "untick", "uncheck",
    ];
    VERBS.contains(&verb.to_ascii_lowercase().as_str())
        && kind_and_rest(rest).is_some()
        && (rest.matches('"').count() % 2 == 1 || parse_named(verb, rest).is_none())
}

/// `"The page is open" if "Moon"`: what to say, and what the title must show.
pub(super) fn parse_proof(rest: &str) -> Option<Act> {
    let (said, proof) = match rest.strip_prefix("if \"") {
        Some(proof) => ("", proof),
        None => rest.rsplit_once("\" if \"")?,
    };
    let proof = proof.trim().strip_suffix('"')?;
    let said = said.trim().trim_start_matches('"');
    (!proof.contains('"')).then(|| Act::DoneIf(new_lines(said), proof.trim().to_string()))
}

fn plain(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Wider than the rule that asks: it also has "Delete", "Reply" and "Confirm".
/// The model did not see this control, so a doubt costs one look.
pub(super) fn can_harm(control: &UiaElement) -> bool {
    use bluemoon_safety::{scorer::HeuristicScorer, target};
    let is_field = ["Edit", "ComboBox", "Document"].contains(&control.role.as_str());
    target::key_reason(&control.role, &control.name).is_some()
        || !is_field
            && (HeuristicScorer::risk_of(&control.name).0 > 0.0
                || target::enter_can_send(std::iter::once(("Button", control.name.as_str()))))
}

/// The one control with this name. `None` when there is none yet.
pub(super) fn only_one(
    controls: &[UiaElement],
    name: &Name,
    is_cut: bool,
) -> Result<Option<UiaElement>, String> {
    let wanted = plain(&name.name);
    let mut found = controls
        .iter()
        .filter(|c| name.roles.contains(&c.role.as_str()) && plain(&c.name) == wanted);
    let Some(control) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() {
        return Err("more than one control has this name. Use the number".into());
    }
    if is_cut {
        return Err("a part of the window was not read. Use the number".into());
    }
    if !control.enabled {
        return Err("it is disabled now".into());
    }
    if can_harm(control) {
        return Err("look at the window first, then use its number".into());
    }
    Ok(Some(control.clone()))
}

/// The step before a named line, and the title when it began.
pub(super) struct Left {
    pub title: String,
    /// The step opens another page, so the old one must be gone.
    pub is_page: bool,
    /// The step changed nothing.
    pub is_same: bool,
}

impl Left {
    /// The title had this text before the step.
    pub(super) fn had(&self, proof: &str) -> bool {
        plain(&self.title).contains(&plain(proof))
    }
}

/// Wait for the new window and find the named control in it.
pub(super) fn find_after(
    window: &mut dyn Window,
    name: &Name,
    left: &Left,
    stop: &AtomicBool,
) -> Result<(UiaElement, Vec<UiaElement>), String> {
    const UNMOVED: &str = "the window did not change";
    if left.is_same && !left.is_page {
        return Err(UNMOVED.into());
    }
    // A control with these words, and its twins, stay in a list that is cut.
    window.look_for(&name.name);
    window.pause();
    let mut controls = first_read(window, left.is_page, stop)?;
    let mut why = UNMOVED;
    for look in 0..NAME_LOOKS {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let title = window.title();
        let is_here = !left.is_page || title != left.title;
        if is_here && has_page(&title, &controls) {
            if let Some(control) = only_one(&controls, name, window.is_cut())? {
                return Ok((control, controls));
            }
            // One more look for a page that still loads. A wrong name must not
            // cost more than a turn of the model.
            if why != UNMOVED {
                break;
            }
            why = "the new window has no such control";
        }
        if look + 1 < NAME_LOOKS {
            window.wait_for_page();
            controls = read_window(window, stop)?;
        }
    }
    Err(why.into())
}

/// While a page loads, its title is its address.
pub(crate) fn is_loading(title: &str) -> bool {
    let page = title.split(" - ").next().unwrap_or_default().trim();
    is_browser_title(title) && !page.contains(char::is_whitespace) && page.contains(['.', '/'])
}

/// True when the title, or the address of the page, has this text. The title of
/// a page that still loads proves nothing.
pub(super) fn is_shown(proof: &str, title: &str, controls: &[UiaElement], opened: bool) -> bool {
    let proof = plain(proof);
    if proof.chars().filter(|c| c.is_alphanumeric()).count() < 3 || !has_page(title, controls) {
        return false;
    }
    if !is_loading(title) && plain(title).contains(&proof) {
        return true;
    }
    // The agent chose the address itself, and a page with an error has it too.
    !opened
        && page_of(controls)
            .and_then(|page| page.value.as_deref())
            .is_some_and(|v| v.contains("://") && plain(v).contains(&proof))
}

/// Look until the window shows `proof`. The error says what the title is.
pub(super) fn wait_for_proof(
    window: &mut dyn Window,
    proof: &str,
    opened: bool,
    stop: &AtomicBool,
) -> Result<bool, String> {
    for look in 0..PROOF_LOOKS {
        // Reading also checks that the window is still the one of the task.
        let controls = read_window(window, stop)?;
        if is_shown(proof, &window.title(), &controls, opened) {
            return Ok(true);
        }
        if stop.load(Ordering::SeqCst) || look + 1 == PROOF_LOOKS {
            break;
        }
        window.wait_for_page();
    }
    Ok(false)
}

/// True when each word of the task that says something is in `done`: the names
/// and texts of the steps, and the title. "Sorted by price" is not in a title
/// with the words of the search only, so the model has to look.
pub(super) fn covers(task: &str, done: &str) -> bool {
    /// Words that ask for a page or an application, and small words.
    const PLAIN: &[&str] = &[
        "a", "an", "the", "of", "on", "in", "at", "to", "for", "from", "with", "about", "and",
        "then", "my", "me", "this", "that", "its", "it", "is", "i", "want", "please", "can", "you",
        "go", "open", "show", "visit", "launch", "start", "press", "click", "search", "find",
        "look", "up", "page", "site", "website", "web", "article", "app", "link", "button", "tab",
        "window", "browser",
    ];
    const STEM: usize = 4;
    if task.contains("The user adds:") {
        return false;
    }
    let words = |text: &str| -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    // Facts and notes about the user come in brackets.
    let asked = words(task.split(" (").next().unwrap_or(task));
    let done = words(done);
    asked
        .iter()
        .filter(|w| !PLAIN.contains(&w.as_str()))
        .all(|w| {
            done.iter()
                .any(|d| d == w || w.chars().count() >= STEM && d.starts_with(w.as_str()))
        })
}

#[cfg(test)]
mod tests {
    use super::super::parse_line;
    use super::*;

    #[test]
    fn a_line_can_name_its_control() {
        let named = |line: &str| match parse_line(line) {
            Some(Act::Named(act, name)) => Some((*act, name.name)),
            _ => None,
        };
        let is = |act, name: &str| Some((act, name.to_string()));
        assert_eq!(named("press link \"Talk\""), is(Act::Press(0), "Talk"));
        assert_eq!(
            named("- `click Hyperlink \"Talk\"`"),
            is(Act::Press(0), "Talk")
        );
        assert_eq!(
            named("set field \"Name\" \"Ada \\n B\""),
            is(Act::Set(0, "Ada \n B".into()), "Name")
        );
        assert_eq!(
            named("pick combobox \"Size\" = \"Large\""),
            is(Act::Pick(0, "Large".into()), "Size")
        );
        assert_eq!(named("on checkbox \"Gift\""), is(Act::On(0), "Gift"));
        for bad in [
            "press the \"Save\" button",
            "press link Talk",
            "again link \"Talk\"",
            "press link \"\"",
        ] {
            assert_eq!(named(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_or_a_proof_that_is_cut_stops_the_answer() {
        use super::super::is_unclosed;
        for cut in [
            "press link \"Tal",
            "set field \"Name",
            "set field \"Name\"",
            "set field \"Name\" \"Ad",
            "done \"All set\" if \"Orde",
        ] {
            assert!(is_unclosed(cut), "{cut}");
        }
        for whole in [
            "press link \"Talk\"",
            "done \"ok\" if \"Orders\"",
            "done \"ok\"",
            "press #3",
        ] {
            assert!(!is_unclosed(whole), "{whole}");
        }
    }

    #[test]
    fn done_can_carry_a_proof() {
        assert_eq!(
            parse_line("done \"The page is open\" if \"Moon\""),
            Some(Act::DoneIf("The page is open".into(), "Moon".into()))
        );
        assert_eq!(
            parse_line("done \"it works if you wait\""),
            Some(Act::Done("it works if you wait".into()))
        );
    }

    #[test]
    fn each_word_of_the_task_must_be_in_a_step_or_the_title() {
        let done = "https://wiki.example/Oslo All photos Oslo: Album";
        for task in [
            "open the page about Oslo",
            "please open Oslo and show its photos",
            "open Oslo (facts about the user: likes tea)",
        ] {
            assert!(covers(task, done), "{task}");
        }
        for task in [
            "open Oslo sorted by date",
            "open the first link about Oslo",
            "open Oslo and go to page 2",
            "open Oslo. The user adds: go back",
        ] {
            assert!(!covers(task, done), "{task}");
        }
    }
}
