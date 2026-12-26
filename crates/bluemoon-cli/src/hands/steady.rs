//! Small rules that save a turn of the model: what a press on a text means, a
//! scroll that moved nothing, and a page that is not whole yet.

use std::time::Duration;

use bluemoon_safety::target::key_reason;
use bluemoon_uia::UiaElement;

use super::{page_of, Act, Window, MAX_CONTROLS, SETTLE, WORTH_KEEPING};

/// A new page must keep still for this long. A shop sends its head first and
/// the results some moments later.
const PAGE_REST: Duration = Duration::from_millis(300);

/// A text in a link has no press of its own, and a click on its place can hit
/// a panel that is still there. So the link itself gets the press. A text with
/// a risky name stays the target when the name of its link hides the risk.
pub(super) fn press_target(
    window: &mut dyn Window,
    action: &Act,
    control: UiaElement,
) -> UiaElement {
    let is_press = matches!(action, Act::Press(_) | Act::Again(_) | Act::Dbl(_));
    if !is_press || control.role != "Text" {
        return control;
    }
    let Some(holder) = window.holder(&control) else {
        return control;
    };
    // "Reply" alone has its own question, about text that is already written.
    let is_risk = key_reason(&control.role, &control.name).is_some()
        || control.name.trim().eq_ignore_ascii_case("reply");
    let hides_risk = is_risk && key_reason(&holder.role, &holder.name).is_none();
    if hides_risk {
        control
    } else {
        holder
    }
}

/// True when a scroll changed the height of something. A row of pictures that
/// turns by itself moves only to the side.
pub(super) fn moved(before: &[UiaElement], now: &[UiaElement]) -> bool {
    let mut has_same = false;
    for old in before {
        let same = now
            .iter()
            .find(|c| c.runtime_id == old.runtime_id && c.name == old.name);
        if let Some(new) = same {
            if new.rect.y != old.rect.y {
                return true;
            }
            has_same = true;
        }
    }
    !has_same
}

pub(super) fn end_of_window(down: bool) -> String {
    let end = if down { "end" } else { "top" };
    format!(
        "The last scroll moved nothing: this is the {end} of the window. Do not scroll that way \
         again. Use what the list and the text show, or another way"
    )
}

/// A full list is not the whole window. The model must know that a control can
/// be there without a number.
pub(super) fn more_controls(count: usize) -> &'static str {
    if count < MAX_CONTROLS {
        return "";
    }
    "\n(The window has more controls than this list. For one that you see only in the text of the \
     page, use its kind and exact name: press button \"Name\")"
}

/// The button that refuses cookies. Its panel can cover the whole page, and then
/// no press on the page does anything.
fn refuses_cookies(control: &UiaElement) -> bool {
    let name = control.name.trim().to_lowercase();
    let refuses = ["reject", "decline", "refuse", "deny"]
        .iter()
        .any(|w| name.starts_with(w));
    let is_all = ["reject all", "decline all", "refuse all", "deny all"].contains(&name.as_str());
    control.role == "Button" && refuses && (is_all || name.contains("cookie"))
}

/// The button that refuses the cookies of the page in front. A real panel also has
/// a button to accept, and a task about cookies is for the model.
pub(super) fn cookies_to_refuse<'a>(
    title: &str,
    task: &str,
    controls: &'a [UiaElement],
) -> Option<&'a UiaElement> {
    let accepts = |c: &UiaElement| {
        let name = c.name.trim().to_lowercase();
        c.role == "Button"
            && ["accept", "allow", "agree"]
                .iter()
                .any(|w| name.starts_with(w))
    };
    let is_panel = super::is_browser_title(title)
        && !task.to_lowercase().contains("cookie")
        && controls.iter().any(accepts);
    controls.iter().find(|c| is_panel && refuses_cookies(c))
}

/// What to do when the last press changed nothing and a cookie panel is there.
pub(super) fn cookie_panel(last: Option<&String>, controls: &[UiaElement]) -> String {
    let button = controls.iter().find(|c| refuses_cookies(c));
    let had_no_effect =
        |row: &String| row.contains(super::SAME) || row.contains("the window title is the same");
    match button.filter(|_| last.is_some_and(had_no_effect)) {
        Some(button) => format!(
            "\n(A cookie panel covers the page, so a press on the page does nothing. \
             First: press {})",
            button.id
        ),
        None => String::new(),
    }
}

/// False while the lower half of the page has nothing: the rest is on its way.
pub(super) fn is_filled(controls: &[UiaElement]) -> bool {
    let Some(page) = page_of(controls) else {
        return true;
    };
    let middle = page.rect.center().y;
    controls.iter().any(|c| {
        let at = c.rect.center();
        c.id != page.id && page.rect.contains(at) && at.y > middle
    })
}

/// True when a page that just opened can be shown to the model. A short page
/// is waited for until the usual limit, and a slow read had its time.
pub(super) fn is_whole(
    is_filled: bool,
    still_for: Duration,
    waited: Duration,
    read_took: Duration,
) -> bool {
    read_took >= WORTH_KEEPING || waited >= SETTLE || is_filled && still_for >= PAGE_REST
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluemoon_core::types::Rect;

    fn control(id: u32, role: &str, x: i32, y: i32) -> UiaElement {
        UiaElement {
            id,
            role: role.into(),
            name: format!("Name {id}"),
            automation_id: String::new(),
            value: None,
            rect: Rect::new(x, y, 100, 20),
            enabled: true,
            is_password: false,
            patterns: Vec::new(),
            runtime_id: vec![id as i32],
            dialog: None,
            ancestor: None,
        }
    }

    #[test]
    fn only_a_button_that_refuses_cookies_is_named_and_only_after_no_effect() {
        let named = |name: &str, last: &str| {
            let mut button = control(7, "Button", 0, 0);
            button.name = name.into();
            cookie_panel(Some(&last.to_string()), &[button])
        };
        let none = "Press(1): pressed, nothing changed";
        assert!(named("Reject all", none).contains("press 7"));
        assert!(named("Decline optional cookies", none).contains("press 7"));
        for other in ["Accept all cookies", "Reject offer", "Cookie settings"] {
            assert_eq!(named(other, none), "", "{other}");
        }
        assert_eq!(named("Reject all", "Press(1): pressed"), "");
    }

    #[test]
    fn a_scroll_counts_only_when_something_went_up_or_down() {
        let at = |x, y| vec![control(1, "Button", 0, 10), control(2, "Hyperlink", x, y)];
        assert!(!moved(&at(0, 50), &at(0, 50)));
        assert!(!moved(&at(0, 50), &at(300, 50)), "a row turned");
        assert!(moved(&at(0, 450), &at(0, 50)));
        assert!(moved(&at(0, 50), &[control(9, "Text", 0, 0)]), "all is new");
    }

    #[test]
    fn a_new_page_waits_for_its_lower_half_and_not_forever() {
        let ms = Duration::from_millis;
        let mut page = control(1, "Document", 0, 0);
        page.rect = Rect::new(0, 0, 800, 600);
        let head = vec![page.clone(), control(2, "Hyperlink", 0, 40)];
        let full = [head.clone(), vec![control(3, "Hyperlink", 0, 500)]].concat();
        assert!(!is_filled(&head) && is_filled(&full));
        assert!(is_filled(&[control(1, "Button", 0, 0)]), "no web page");
        assert!(!is_whole(false, ms(900), ms(1000), ms(80)));
        assert!(is_whole(false, ms(900), ms(1500), ms(80)));
        assert!(!is_whole(true, ms(100), ms(400), ms(80)));
        assert!(is_whole(true, ms(300), ms(500), ms(80)));
        assert!(is_whole(false, ms(0), ms(900), ms(900)), "a slow read");
    }
}
