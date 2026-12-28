//! Pure logic over accessibility elements: pruning a raw UIA walk into the
//! compact numbered table the planner sees, describing it, and snapping pixel
//! clicks to the nearest real control.
//!
//! Nothing here touches COM, so every rule is tested on any OS.

use bluemoon_core::types::{Point, Rect};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Hard cap on elements sent to the model in one turn (Freefall's wire cap
/// for AX elements is 150 in the common case).
pub const MAX_ELEMENTS: usize = 150;
/// Values longer than this are shortened in the prompt.
pub const MAX_VALUE_CHARS: usize = 60;

/// One element as the UIA walk found it, before pruning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RawElement {
    pub role: String,
    pub name: String,
    pub automation_id: String,
    pub value: Option<String>,
    pub rect: Rect,
    pub enabled: bool,
    pub is_password: bool,
    pub offscreen: bool,
    pub patterns: Vec<String>,
    pub runtime_id: Vec<i32>,
    pub dialog: Option<String>,
    pub ancestor: Option<String>,
}

/// One element in the numbered table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiaElement {
    /// The number after `#`.
    pub id: u32,
    pub role: String,
    pub name: String,
    pub automation_id: String,
    /// Never set for password fields.
    pub value: Option<String>,
    pub rect: Rect,
    pub enabled: bool,
    pub is_password: bool,
    pub patterns: Vec<String>,
    pub runtime_id: Vec<i32>,
    pub dialog: Option<String>,
    pub ancestor: Option<String>,
}

/// Control types worth showing: the interactive ones.
pub fn is_actionable(role: &str) -> bool {
    matches!(
        role,
        "Button"
            | "Edit"
            | "ComboBox"
            | "MenuItem"
            | "TabItem"
            | "CheckBox"
            | "Hyperlink"
            | "ListItem"
            | "TreeItem"
            | "Document"
            | "RadioButton"
            | "Slider"
            | "Spinner"
            | "SplitButton"
            | "SearchBox"
            | "Text"
            | "ToolTip"
            | "Menu"
            | "ScrollBar"
    )
}

/// A control that reacts to a press on the text in it.
pub fn holds_text(role: &str) -> bool {
    matches!(
        role,
        "Hyperlink" | "Button" | "SplitButton" | "MenuItem" | "TabItem"
    )
}

/// Number already-pruned elements in order: `#1..#N`, never copying a
/// password value.
pub fn number(raws: Vec<RawElement>) -> Vec<UiaElement> {
    raws.into_iter()
        .enumerate()
        .map(|(i, e)| UiaElement {
            id: i as u32 + 1,
            role: e.role,
            name: e.name,
            automation_id: e.automation_id,
            value: if e.is_password { None } else { e.value },
            rect: e.rect,
            enabled: e.enabled,
            is_password: e.is_password,
            patterns: e.patterns,
            runtime_id: e.runtime_id,
            dialog: e.dialog,
            ancestor: e.ancestor,
        })
        .collect()
}

/// Prune and number: keep on-screen, non-empty actionable elements, sort in
/// reading order (top to bottom, left to right), assign `#1..#N`, and never
/// copy a password value.
pub fn prune(raw: Vec<RawElement>, max: usize) -> Vec<UiaElement> {
    let mut kept: Vec<RawElement> = raw
        .into_iter()
        .filter(|e| !e.offscreen && !e.rect.is_empty() && is_actionable(&e.role))
        .collect();
    keep_top(&mut kept, max, None, |e| e);
    number(kept)
}

/// Returns true when a field label looks like a password, OTP, CVV, PIN, card,
/// seed phrase, or secret key. Used when `capture.mask_labeled_secrets` is on
/// to mask custom/Electron controls that do not set UIA `IsPassword`.
pub fn is_labeled_secret(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    const HARMLESS: &[&str] = &[
        "forgot password",
        "forgotten password",
        "show password",
        "hide password",
        "reveal password",
        "view password",
        "search",
        "filter",
    ];
    if HARMLESS.iter().any(|h| low.contains(h)) {
        return false;
    }
    const PHRASES: &[&str] = &[
        "card number",
        "security code",
        "verification code",
        "one-time code",
        "one time code",
        "pin code",
        "pin number",
        "enter pin",
        "enter your pin",
        "enter the pin",
        "seed phrase",
        "recovery phrase",
        "api key",
        "secret key",
        "private key",
        "access token",
    ];
    if PHRASES.iter().any(|p| low.contains(p)) {
        return true;
    }
    // "PIN" in capitals only: "Pin chat" is not a secret field.
    if name
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| matches!(w, "PIN" | "MPIN"))
    {
        return true;
    }
    const WORDS: &[&str] = &[
        "password",
        "passcode",
        "passphrase",
        "pwd",
        "otp",
        "2fa",
        "cvv",
        "cvc",
        "mpin",
        "iban",
        "secret",
        "token",
    ];
    low.split(|c: char| !c.is_alphanumeric())
        .any(|w| WORDS.contains(&w))
}

/// Take out what the list has two times: an equal link at the same place, and the
/// text inside a link or a button that already has these words as its name. On
/// YouTube this is a third of the page, and each copy takes the place of content.
pub fn drop_copies<T>(items: &mut Vec<T>, element: impl Fn(&T) -> &RawElement) {
    const KINDS: &[&str] = &["Hyperlink", "Button", "TabItem", "MenuItem", "ListItem"];
    let mut holders: HashMap<String, Vec<(String, Rect)>> = HashMap::new();
    let mut keep = Vec::with_capacity(items.len());
    for e in items.iter().map(&element) {
        let name = e.name.trim();
        let is_kind = KINDS.contains(&e.role.as_str()) && !name.is_empty();
        if !is_kind {
            keep.push(true);
            continue;
        }
        let same = holders.entry(name.to_string()).or_default();
        let is_copy = same
            .iter()
            .any(|(role, at)| *role == e.role && *at == e.rect);
        if !is_copy {
            same.push((e.role.clone(), e.rect));
        }
        keep.push(!is_copy);
    }
    for (e, keep) in items.iter().map(&element).zip(&mut keep) {
        if e.role == "Text" {
            let held = holders.get(e.name.trim());
            *keep = !held.is_some_and(|h| h.iter().any(|(_, at)| at.contains(e.rect.center())));
        }
    }
    let mut keep = keep.into_iter();
    items.retain(|_| keep.next().unwrap_or(true));
}

/// Sorts in reading order and cuts at `max`. A password field always stays,
/// because the picture mask needs its place. With `wanted`, the controls that
/// the task is about stay too.
pub fn keep_top<T>(
    items: &mut Vec<T>,
    max: usize,
    wanted: Option<&Wanted>,
    element: impl Fn(&T) -> &RawElement,
) {
    let max = max.min(MAX_ELEMENTS);
    items.sort_by_key(|t| (element(t).rect.y, element(t).rect.x));
    if items.len() <= max {
        return;
    }
    let all: Vec<&RawElement> = items.iter().map(&element).collect();
    let mut keep = vec![false; all.len()];
    let mut free = max;
    let mut take = |at: usize, free: &mut usize| {
        if *free > 0 && !keep[at] {
            keep[at] = true;
            *free -= 1;
        }
    };
    for at in (0..all.len()).filter(|&at| all[at].is_password) {
        take(at, &mut free);
    }
    if let Some(wanted) = wanted {
        for (at, e) in all.iter().enumerate() {
            if e.role == "Document" || (wanted.always)(&e.role, &e.name) {
                take(at, &mut free);
            }
        }
        // The other half stays in reading order, for "the third story".
        let rest = free - free / 2;
        for (at, label) in wanted.best(&all) {
            if free <= rest {
                break;
            }
            take(at, &mut free);
            // Without its label nobody can tell this button from its twins.
            if let Some(label) = label {
                take(label, &mut free);
            }
        }
    }
    for at in 0..all.len() {
        take(at, &mut free);
    }
    let mut keep = keep.into_iter();
    items.retain(|_| keep.next().unwrap_or(false));
}

/// What the task is about: which controls must stay in a list that is cut.
#[derive(Debug, Clone)]
pub struct Wanted {
    words: Vec<String>,
    /// Controls that a safety rule looks for. They always stay.
    always: fn(role: &str, name: &str) -> bool,
}

impl Wanted {
    pub fn new(task: &str, always: fn(role: &str, name: &str) -> bool) -> Self {
        // Words that each task has. They say nothing about a control.
        const COMMON: &[&str] = &[
            "the", "and", "then", "that", "this", "with", "for", "from", "into", "open", "click",
            "press", "select", "please", "page", "button", "link",
        ];
        let mut words = words_of(task);
        words.retain(|w| w.chars().count() > 2 && !COMMON.contains(&w.as_str()));
        words.sort();
        words.dedup();
        Self { words, always }
    }

    /// Which words of the task are in this text. "comment" is in "comments".
    fn hits(&self, text: &str) -> Vec<bool> {
        const STEM: usize = 4;
        let there = words_of(text);
        let is_like = |a: &str, b: &str| {
            a == b
                || a.chars().count().min(b.chars().count()) >= STEM
                    && (a.starts_with(b) || b.starts_with(a))
        };
        self.words
            .iter()
            .map(|w| there.iter().any(|t| is_like(w, t)))
            .collect()
    }

    /// The fields and the controls with task words, the best first, each with
    /// the place of its label. A word that many controls have says little about
    /// one of them: a list of results has the words of the search in each row,
    /// and only one control has "sort".
    fn best(&self, all: &[&RawElement]) -> Vec<(usize, Option<usize>)> {
        let hits: Vec<Vec<bool>> = all.iter().map(|e| self.hits(&e.name)).collect();
        let how_many = |word: usize| hits.iter().filter(|h| h[word]).count().max(1);
        let weights: Vec<f64> = (0..self.words.len())
            .map(|word| 1.0 / how_many(word) as f64)
            .collect();
        let weigh = |at: usize| -> f64 {
            let own = hits[at].iter().zip(&weights);
            own.filter(|(hit, _)| **hit).map(|(_, weight)| weight).sum()
        };
        let mut found: Vec<(f64, usize, Option<usize>)> = Vec::new();
        for (at, e) in all.iter().enumerate() {
            if ["Text", "Document"].contains(&e.role.as_str()) {
                continue;
            }
            let is_field = ["Edit", "ComboBox", "SearchBox"].contains(&e.role.as_str());
            let weight = weigh(at) + f64::from(u8::from(is_field));
            if weight == 0.0 {
                continue;
            }
            let label = label_of(at, all, |e| (&e.role, &e.name, e.rect));
            let near = label.map_or(0.0, weigh);
            found.push((weight + near, at, label));
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        found
            .into_iter()
            .map(|(_, at, label)| (at, label))
            .collect()
    }
}

fn words_of(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The text next to a control that shares its name with others: which product
/// does this "Add to cart" button belong to? `all` is in reading order, and
/// `view` gives the role, the name and the place.
pub fn label_of<T>(at: usize, all: &[T], view: impl Fn(&T) -> (&str, &str, Rect)) -> Option<usize> {
    let (role, name, rect) = view(&all[at]);
    let is_twin = |c: &&T| {
        let (r, n, _) = view(c);
        r == role && n == name
    };
    if role == "Text" || all.iter().filter(is_twin).take(2).count() < 2 {
        return None;
    }
    let is_label = |i: &usize| {
        let (r, n, _) = view(&all[*i]);
        ["Text", "ListItem", "DataItem", "Hyperlink"].contains(&r)
            && !n.trim().is_empty()
            && n != name
    };
    let on_line = |i: &usize| {
        let r = view(&all[*i]).2;
        let half = f64::from(r.height.max(rect.height)) / 2.0;
        (r.center().y - rect.center().y).abs() <= half
    };
    let gap = |i: &usize| {
        let r = view(&all[*i]).2;
        let left = rect.x - (r.x + r.width);
        let right = r.x - (rect.x + rect.width);
        left.max(right).max(0)
    };
    (0..all.len())
        .filter(|i| is_label(i) && on_line(i))
        .min_by_key(gap)
        // A card has its text above the button, so before it in the list.
        .or_else(|| (0..at).rev().find(is_label))
}

/// The text a planner reads for one element:
/// `#3 Edit "Search" = "hello" (disabled) @120,340`.
pub fn describe(e: &UiaElement) -> String {
    let mut out = format!("#{} {}", e.id, e.role);
    if !e.name.is_empty() {
        out.push_str(&format!(" \"{}\"", e.name));
    }
    if let Some(v) = &e.value {
        if !v.is_empty() {
            let v: String = v.chars().take(MAX_VALUE_CHARS).collect();
            // Line breaks stay visible, or a rewrite joins the lines.
            let v = v.replace("\r\n", "\n").replace(['\r', '\n'], "\\n");
            out.push_str(&format!(" = \"{}\"", v.replace('"', "'")));
        }
    }
    if !e.enabled {
        out.push_str(" (disabled)");
    }
    let c = e.rect.center();
    out.push_str(&format!(" @{},{}", c.x.round() as i64, c.y.round() as i64));
    out
}

/// The whole table as prompt lines.
pub fn describe_table(elements: &[UiaElement]) -> String {
    elements.iter().map(describe).collect::<Vec<_>>().join("\n")
}

/// All the names an element answers to, for risk checks: the model should not
/// be able to hide a Delete button behind an empty title.
pub fn element_names(e: &UiaElement) -> Vec<&str> {
    let mut out = vec![e.role.as_str(), e.name.as_str(), e.automation_id.as_str()];
    if let Some(v) = &e.value {
        out.push(v);
    }
    if let Some(d) = &e.dialog {
        out.push(d);
    }
    if let Some(a) = &e.ancestor {
        out.push(a);
    }
    out.retain(|s| !s.is_empty());
    out
}

/// Hybrid grounding: snap a model-written pixel point to the nearest element
/// whose rectangle contains it (or whose centre is within `max_radius`).
/// Small local VLMs guess pixels badly; the accessibility tree knows exactly.
pub fn snap_to_element(p: Point, elements: &[UiaElement], max_radius: f64) -> Option<&UiaElement> {
    // Prefer an element that actually contains the point, smallest area first
    // (the most specific control, not the whole window).
    let mut containing: Vec<&UiaElement> = elements.iter().filter(|e| e.rect.contains(p)).collect();
    containing.sort_by_key(|e| e.rect.width * e.rect.height);
    if let Some(e) = containing.first() {
        return Some(e);
    }
    // Else the nearest centre within the radius.
    elements
        .iter()
        .filter_map(|e| {
            let c = e.rect.center();
            let d = ((c.x - p.x).powi(2) + (c.y - p.y).powi(2)).sqrt();
            (d <= max_radius).then_some((d, e))
        })
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, e)| e)
}

/// What to do with an element, in preference order of UIA patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiaAction {
    /// Press / invoke.
    Press,
    /// Put keyboard focus there.
    Focus,
    /// Select it, without opening it.
    Select,
    /// Select it too: the others stay selected.
    AddSelect,
    /// Set a text value.
    SetValue,
}

/// How to perform an action: which pattern, and whether it is possible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActPlan {
    Invoke,
    Toggle,
    Select,
    AddSelect,
    Expand,
    SetValue,
    Focus,
    /// No pattern fits: the caller falls back to the drive mode or reports it.
    Impossible {
        reason: &'static str,
    },
}

/// Decide how to act on an element using the patterns it exposes.
pub fn plan_act(e: &UiaElement, action: UiaAction) -> ActPlan {
    let has = |p: &str| e.patterns.iter().any(|x| x == p);
    if e.is_password {
        return ActPlan::Impossible {
            reason: "password field: never acted on by element",
        };
    }
    if !e.enabled {
        return ActPlan::Impossible {
            reason: "element is disabled",
        };
    }
    match action {
        UiaAction::SetValue => {
            if has("value") {
                ActPlan::SetValue
            } else {
                ActPlan::Focus
            }
        }
        UiaAction::Focus => ActPlan::Focus,
        UiaAction::Select if has("selection") => ActPlan::Select,
        UiaAction::AddSelect if has("selection") => ActPlan::AddSelect,
        UiaAction::Select | UiaAction::AddSelect => ActPlan::Impossible {
            reason: "it cannot be selected",
        },
        UiaAction::Press => {
            if has("invoke") {
                ActPlan::Invoke
            } else if has("toggle") {
                ActPlan::Toggle
            } else if has("selection") {
                ActPlan::Select
            } else if has("expand") {
                ActPlan::Expand
            } else if has("focus") {
                // Focus + Return is how a plain edit field is "pressed".
                ActPlan::Focus
            } else {
                ActPlan::Impossible {
                    reason: "no actionable pattern",
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(role: &str, name: &str, x: i32, y: i32) -> RawElement {
        RawElement {
            role: role.into(),
            name: name.into(),
            rect: Rect::new(x, y, 100, 30),
            enabled: true,
            runtime_id: vec![42, x],
            ..Default::default()
        }
    }

    #[test]
    fn a_copy_takes_no_place_in_the_list() {
        let mut items = vec![
            raw("Hyperlink", "Home", 10, 10),
            raw("Hyperlink", "Home", 10, 10),
            raw("Text", "Home", 12, 12),
            // The same word at another place is another thing.
            raw("Text", "Home", 10, 500),
            raw("Hyperlink", "Home", 10, 300),
            raw("Edit", "", 10, 10),
            raw("Edit", "", 10, 10),
            raw("Text", "2 new", 12, 12),
        ];
        drop_copies(&mut items, |e| e);
        let left: Vec<_> = items.iter().map(|e| (e.role.as_str(), e.rect.y)).collect();
        assert_eq!(
            left,
            [
                ("Hyperlink", 10),
                ("Text", 500),
                ("Hyperlink", 300),
                ("Edit", 10),
                ("Edit", 10),
                ("Text", 12)
            ]
        );
    }

    #[test]
    fn prune_filters_and_numbers_in_reading_order() {
        let mut offscreen = raw("Button", "Hidden", 0, 0);
        offscreen.offscreen = true;
        let raw_err = vec![
            raw("Button", "Second", 10, 200),
            raw("Edit", "First", 10, 10),
            raw("Pane", "Container", 0, 0), // not actionable
            offscreen,
            raw("Button", "Third", 300, 200),
        ];
        let table = prune(raw_err, MAX_ELEMENTS);
        assert_eq!(table.len(), 3);
        assert_eq!(table[0].name, "First");
        assert_eq!(table[0].id, 1);
        assert_eq!(table[1].name, "Second");
        assert_eq!(table[2].name, "Third");
        assert_eq!(table[2].id, 3);
    }

    #[test]
    fn prune_never_copies_password_values() {
        let mut pw = raw("Edit", "Password", 0, 0);
        pw.is_password = true;
        pw.value = Some("hunter2".into());
        let table = prune(vec![pw], MAX_ELEMENTS);
        assert_eq!(table[0].value, None);
        assert!(table[0].is_password);
    }

    #[test]
    fn prune_caps_the_table() {
        let many: Vec<RawElement> = (0..300)
            .map(|i| raw("Button", &format!("B{i}"), i, i))
            .collect();
        assert_eq!(prune(many, MAX_ELEMENTS).len(), MAX_ELEMENTS);
    }

    #[test]
    fn labeled_secret_matches_sensitive_fields_and_skips_harmless() {
        assert!(is_labeled_secret("Password"));
        assert!(is_labeled_secret("Enter OTP"));
        assert!(is_labeled_secret("Card number"));
        assert!(is_labeled_secret("CVV"));
        assert!(is_labeled_secret("Recovery phrase"));
        assert!(is_labeled_secret("API key"));
        assert!(is_labeled_secret("UPI PIN"));
        assert!(!is_labeled_secret("Forgot password?"));
        assert!(!is_labeled_secret("Show password"));
        assert!(!is_labeled_secret("Search passwords"));
        assert!(!is_labeled_secret("Email"));
        assert!(!is_labeled_secret("Pin chat"));
        assert!(!is_labeled_secret(""));
    }

    #[test]
    fn a_password_field_below_the_cap_stays() {
        let mut many: Vec<RawElement> = (0..300)
            .map(|i| raw("Button", &format!("B{i}"), i, i))
            .collect();
        let mut pw = raw("Edit", "Password", 0, 900);
        pw.is_password = true;
        many.push(pw);
        let table = prune(many, MAX_ELEMENTS);
        assert_eq!(table.len(), MAX_ELEMENTS);
        assert_eq!(table[MAX_ELEMENTS - 1].name, "Password");
    }

    fn long_page() -> Vec<RawElement> {
        (0..300)
            .map(|i| raw("Hyperlink", &format!("Item {i}"), 0, i * 40))
            .collect()
    }

    fn cut_for(task: &str, mut items: Vec<RawElement>) -> Vec<String> {
        let wanted = Wanted::new(task, |role, name| role == "Button" && name == "Send");
        keep_top(&mut items, MAX_ELEMENTS, Some(&wanted), |e| e);
        items.into_iter().map(|e| e.name).collect()
    }

    #[test]
    fn a_cut_list_keeps_the_fields_and_the_words_of_the_task() {
        let mut page = long_page();
        page.push(raw("Hyperlink", "View history", 0, 20_000));
        page.push(raw("Edit", "Filter", 0, 20_040));
        page.push(raw("Button", "Send", 0, 20_080));
        let kept = cut_for("open the history of this page", page);
        assert_eq!(kept.len(), MAX_ELEMENTS);
        // In reading order, with the start of the page still there.
        assert_eq!(kept[146], "Item 146");
        assert_eq!(kept[147..], ["View history", "Filter", "Send"]);
    }

    #[test]
    fn many_controls_with_a_task_word_leave_room_for_the_others() {
        let mut page = long_page();
        page.extend((0..300).map(|i| raw("Hyperlink", &format!("history {i}"), 0, 20_000 + i)));
        let kept = cut_for("the history", page);
        let others = kept.iter().filter(|n| n.starts_with("Item")).count();
        assert_eq!(others, MAX_ELEMENTS / 2);
    }

    #[test]
    fn a_rare_word_of_the_task_wins_over_a_word_of_each_row() {
        let mut page = long_page();
        page.extend((0..200).map(|i| {
            let name = format!("Garden chair {i} at a low price");
            raw("Hyperlink", &name, 0, 13_000 + i)
        }));
        page.push(raw("Button", "Sort by: Featured", 0, 14_000));
        page.push(raw("ComboBox", "Department", 0, 14_040));
        let task = "search for a garden chair and sort them by price low to high";
        let kept = cut_for(task, page);
        assert_eq!(kept.len(), MAX_ELEMENTS);
        assert_eq!(kept[148..], ["Sort by: Featured", "Department"]);
    }

    #[test]
    fn a_twin_far_down_keeps_its_own_label() {
        let mut page = long_page();
        for (i, product) in ["Red cup", "Green mug", "Blue lamp"].iter().enumerate() {
            let y = 20_000 + 200 * i as i32;
            page.push(raw("Text", product, 0, y));
            page.push(raw("Button", "Add to cart", 0, y + 60));
        }
        let kept = cut_for("add the green mug to the cart", page);
        let at = kept.iter().position(|n| n == "Green mug").unwrap();
        assert_eq!(kept[at + 1], "Add to cart");
    }

    #[test]
    fn describe_has_the_prompt_shape() {
        let mut e = prune(vec![raw("Edit", "Search", 10, 20)], 10).remove(0);
        e.value = Some("hello".into());
        let d = describe(&e);
        assert_eq!(d, "#1 Edit \"Search\" = \"hello\" @60,35");
        e.enabled = false;
        assert!(describe(&e).contains("(disabled)"));
    }

    #[test]
    fn describe_caps_long_values() {
        let mut e = prune(vec![raw("Edit", "Log", 0, 0)], 10).remove(0);
        e.value = Some("x".repeat(500));
        let d = describe(&e);
        assert!(d.len() < 120);
    }

    #[test]
    fn snap_prefers_the_smallest_containing_element() {
        let mut big = raw("Pane", "Window", 0, 0);
        big.rect = Rect::new(0, 0, 1000, 800);
        let mut small = raw("Button", "OK", 100, 100);
        small.rect = Rect::new(90, 90, 40, 20);
        let table = prune(vec![big, small], 10);
        let hit = snap_to_element(Point::new(100.0, 100.0), &table, 8.0).unwrap();
        assert_eq!(hit.name, "OK");
    }

    #[test]
    fn snap_falls_back_to_nearest_centre_within_radius() {
        let table = prune(vec![raw("Button", "Near", 100, 100)], 10);
        // Point 5 px from the centre of the button.
        let c = table[0].rect.center();
        let hit = snap_to_element(Point::new(c.x + 5.0, c.y), &table, 10.0).unwrap();
        assert_eq!(hit.name, "Near");
        assert!(snap_to_element(Point::new(c.x + 500.0, c.y), &table, 10.0).is_none());
    }

    #[test]
    fn plan_act_prefers_patterns() {
        let mut e = prune(vec![raw("Button", "Save", 0, 0)], 10).remove(0);
        e.patterns = vec!["invoke".into()];
        assert_eq!(plan_act(&e, UiaAction::Press), ActPlan::Invoke);
        e.patterns = vec!["toggle".into()];
        assert_eq!(plan_act(&e, UiaAction::Press), ActPlan::Toggle);
        e.patterns = vec!["focus".into()];
        assert_eq!(plan_act(&e, UiaAction::Press), ActPlan::Focus);
        e.patterns = vec![];
        assert!(matches!(
            plan_act(&e, UiaAction::Press),
            ActPlan::Impossible { .. }
        ));
        // A file has "invoke" (open) and "selection": Select never opens it.
        e.patterns = vec!["invoke".into(), "selection".into()];
        assert_eq!(plan_act(&e, UiaAction::Select), ActPlan::Select);
        e.patterns = vec!["invoke".into()];
        assert!(matches!(
            plan_act(&e, UiaAction::Select),
            ActPlan::Impossible { .. }
        ));
    }

    #[test]
    fn plan_act_refuses_password_and_disabled() {
        let mut e = prune(vec![raw("Edit", "Password", 0, 0)], 10).remove(0);
        e.is_password = true;
        assert!(matches!(
            plan_act(&e, UiaAction::Press),
            ActPlan::Impossible { .. }
        ));
        e.is_password = false;
        e.enabled = false;
        assert!(matches!(
            plan_act(&e, UiaAction::Press),
            ActPlan::Impossible { .. }
        ));
    }

    #[test]
    fn plan_act_set_value_needs_value_pattern() {
        let mut e = prune(vec![raw("Edit", "Name", 0, 0)], 10).remove(0);
        e.patterns = vec!["value".into()];
        assert_eq!(plan_act(&e, UiaAction::SetValue), ActPlan::SetValue);
        e.patterns = vec![];
        assert_eq!(plan_act(&e, UiaAction::SetValue), ActPlan::Focus);
    }

    #[test]
    fn element_names_includes_every_identity_field() {
        let mut e = prune(vec![raw("Button", "Submit order", 0, 0)], 10).remove(0);
        e.automation_id = "btnSubmit".into();
        e.dialog = Some("Checkout".into());
        let names = element_names(&e);
        assert!(names.contains(&"Submit order"));
        assert!(names.contains(&"btnSubmit"));
        assert!(names.contains(&"Checkout"));
    }
}
