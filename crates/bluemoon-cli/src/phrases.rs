//! What one spoken sentence means. Words only: nothing here acts on the PC.

use crate::words::key;

/// What the recognizer can add after the last word.
const END: [char; 6] = ['.', '!', '?', ',', '/', ' '];
/// Words that send an utterance to the agent.
const WAKE: &[&str] = &["hey blue moon", "blue moon", "bluemoon"];
/// What to do with one transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Type(String),
    Press(&'static str),
    Command(String),
    /// "bullet point <text>": a list item on a new line.
    Bullet(String),
    Undo,
    Stop,
    Sleep,
    Wake,
    /// Command mode on or off: every sentence is a command, or it is text.
    Control(bool),
    Ignore,
}

/// The text after the wake words, with its original spelling.
pub fn after_wake(text: &str) -> Option<String> {
    let k = key(text);
    let wake = WAKE
        .iter()
        .find(|w| k == **w || k.starts_with(&format!("{w} ")))?;
    // Skip the same number of words in the original text.
    let skip = wake.split(' ').count();
    let rest: Vec<&str> = text
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .skip(skip)
        .collect();
    Some(rest.join(" ").trim_end_matches(END).to_string())
}

/// True while a sentence clearly needs more words, so a pause to think does not
/// end it: "When I say my street, ..." or "Open Notepad and type ...".
pub fn is_open_ended(partial: &str) -> bool {
    let said = after_wake(partial).map_or_else(|| key(partial), |rest| key(&rest));
    let teaches = said.starts_with("when i say") || said.starts_with("remember that");
    // A lesson with its text can end at a normal pause.
    let has_text = [" write ", " type "].iter().any(|w| {
        said.split_once(w)
            .is_some_and(|(_, text)| text.contains(' '))
    });
    let unfinished = [
        "and", "then", "type", "write", "to", "called", "ask", "search", "for", "the", "a", "in",
        "i meant", "with", "uh", "um", "uhm", "umm", "erm", "open", "close", "you to", "my",
    ]
    .iter()
    .any(|w| said == *w || said.ends_with(&format!(" {w}")));
    // Words that ask for more. A comma does too.
    let trails = ["but", "because", "so", "or", "an", "of", "if"]
        .iter()
        .any(|w| said.ends_with(&format!(" {w}")));
    (teaches && !has_text) || unfinished || trails || partial.trim_end().ends_with(',')
}

/// True when a sentence can end here: every rule knows it, and the name that it
/// opens exists. Else the user probably only takes a breath.
pub fn is_complete(text: &str) -> bool {
    let last = crate::stream::split(text).last;
    let known_name = |part: &str| {
        crate::stream::opens(part).is_none_or(|name| {
            let (name, _) = crate::apps::want(&name);
            crate::apps::is_known(name, crate::apps::installed())
        })
    };
    // More words after "go to D drive" still find the place: it is remembered.
    let is_place = matches!(
        crate::local::parse(&last),
        Some(crate::local::Local::Place(_))
    ) || matches!(
        crate::everyday::parse(&last),
        Some(crate::everyday::Job::Open(_))
    );
    is_place
        || crate::repair::repair(&last).is_some()
        || is_yes(&key(&last))
        || (crate::stream::is_command(&last) && known_name(&last))
}

/// Other writing than Latin. Commands are in English, so this is noise that
/// the recognizer took for another language.
pub fn is_other_writing(text: &str) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic());
    let (all, other) = letters.fold((0, 0), |(all, other), c| {
        (all + 1, other + usize::from(u32::from(c) > 0x24f))
    });
    other * 2 > all
}

/// Words that start a task that Blue Moon offered.
pub fn is_yes(words: &str) -> bool {
    [
        "yes",
        "yes please",
        "yes do it",
        "do it",
        "go ahead",
        "confirm",
    ]
    .contains(&words)
}

/// Remove hesitation sounds.
pub fn polish(text: &str) -> String {
    const FILLERS: &[&str] = &["um", "uh", "uhm", "umm", "erm", "hmm"];
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|w| !FILLERS.contains(&key(w).as_str()))
        .collect();
    let mut out = crate::tidy::drop_stutters(&words.join(" "));
    if let Some(first) = out.chars().next() {
        if text.starts_with(char::is_uppercase) {
            out.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
        }
    }
    out
}

/// "Google bought them" and "search me" are talk in a room. "search for" and
/// "search YouTube for" are orders. Only for speech with no name in front.
pub fn is_talk_about_search(text: &str) -> bool {
    let words = key(&crate::edit::plain(text.trim_end_matches(END)));
    after_wake(text).is_none()
        && (words.starts_with("google ")
            || (words.starts_with("search ")
                && !words.contains(" for ")
                && !words.starts_with("search for ")))
}

/// True when command mode can run this without a model. Other speech is
/// ignored there, so a video in the room cannot start a task.
fn is_instant(words: &str) -> bool {
    crate::local::parse(words).is_some()
        || crate::everyday::parse(words).is_some()
        || crate::voice_ui::parse(words).is_some()
        || crate::compose::parse(words).is_some()
        || crate::edit::keys(words).is_some()
        || close_target(words).is_some()
        || crate::captions::parse(words).is_some()
        || crate::autostart::parse(words).is_some()
        || crate::update::is_asked(words)
        || crate::update::is_install_asked(words)
        || file_ask(words).is_some()
        || is_guide(words)
        || is_shortcut(words)
        || crate::edit::tabs(words).is_some()
        || open_many(words).is_some()
        || words
            .strip_prefix("switch to ")
            .is_some_and(|app| app.split(' ').count() <= 3)
}

/// A question about how to do something. The agent shows it and presses nothing.
pub fn is_guide(words: &str) -> bool {
    [
        "show me how to ",
        "teach me how to ",
        "teach me to ",
        "how do i ",
        "guide me ",
    ]
    .iter()
    .any(|p| words.starts_with(p))
}

/// Phrases that need no model and no frame: tabs, zoom, volume, media, windows.
fn is_shortcut(words: &str) -> bool {
    let ctx = bluemoon_core::instant::InstantCtx {
        frame: None,
        pointer: None,
        platform: "windows",
    };
    let mut state = bluemoon_core::instant::InstantState::default();
    bluemoon_core::instant::match_instant(words, &ctx, &mut state, 0).is_some() || at_pointer(words)
}

/// A name starts with a capital letter. The recognizer often drops it.
fn titled(name: &str) -> String {
    let mut letters = name.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// The answer to a question on the screen. Only clear words count.
pub fn yes_or_no(words: &str) -> Option<bool> {
    const YES: &[&str] = &[
        "yes",
        "yes please",
        "yes do it",
        "confirm",
        "i agree",
        "allow",
        "allow it",
        "go ahead",
    ];
    const NO: &[&str] = &[
        "no",
        "no thanks",
        "no thank you",
        "cancel",
        "dont",
        "dont do it",
        "do not do it",
        "stop",
        "never mind",
    ];
    YES.contains(&words)
        .then_some(true)
        .or_else(|| NO.contains(&words).then_some(false))
}

/// Commands that a video may give without harm: at worst it pauses itself. The
/// user needs them exactly while something plays.
pub fn is_safe_over_sound(words: &str) -> bool {
    let is_harmless = crate::captions::parse(words).is_some();
    if words.starts_with("volume ") || is_harmless {
        return true;
    }
    [
        "pause",
        "pause it",
        "pause the video",
        "pause the music",
        "pause music",
        "play",
        "play it",
        "play the video",
        "play music",
        "resume",
        "unpause",
        "stop the video",
        "stop the music",
        "mute",
        "unmute",
        "louder",
        "quieter",
        "next track",
        "previous track",
        "next song",
        "full screen",
        "fullscreen",
        "exit full screen",
        "exit fullscreen",
    ]
    .contains(&words)
}

/// The microphone also hears the video, so the user's words can come after
/// other words: "... and then we add salt. Blue Moon, pause."
pub fn last_words_for_us(text: &str) -> Option<String> {
    let said = key(text);
    let (at, wake) = WAKE
        .iter()
        .filter_map(|w| said.rfind(&format!("{w} ")).map(|at| (at, *w)))
        .max()?;
    let rest = said[at + wake.len()..].trim();
    is_safe_over_sound(rest).then(|| rest.to_string())
}

/// "new folder called Invoices" and "rename this to Invoices", in Explorer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileAsk {
    NewFolder(Option<String>),
    Rename(String),
}

pub fn file_ask(task: &str) -> Option<FileAsk> {
    let words: Vec<&str> = task.split_whitespace().collect();
    let after = |phrase: &str| {
        let n = phrase.split(' ').count();
        (words.len() >= n && key(&words[..n].join(" ")) == phrase).then(|| {
            // These characters are not permitted in a file name.
            words[n..]
                .join(" ")
                .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "")
                .trim_end_matches(['.', '!'])
                .to_string()
        })
    };
    for start in [
        "new folder",
        "make a new folder",
        "make a folder",
        "create a folder",
        "create a new folder",
    ] {
        for named in [" called", " named", ""] {
            if let Some(name) = after(&format!("{start}{named}")) {
                let extra = named.is_empty() && !name.is_empty();
                return (!extra)
                    .then(|| FileAsk::NewFolder(Some(titled(&name)).filter(|n| !n.is_empty())));
            }
        }
    }
    [
        "rename this to",
        "rename it to",
        "rename this file to",
        "rename this folder to",
    ]
    .iter()
    .find_map(|p| after(p))
    .filter(|name| !name.is_empty())
    .map(FileAsk::Rename)
}

/// Scrolls and clicks that need a place on the screen, but no model.
pub fn at_pointer(words: &str) -> bool {
    is_click_here(words) || at_pointer_plainly(words)
}

/// "Where my cursor is, just click on that". Real words of the first user: once
/// they became "show numbers".
pub fn is_click_here(words: &str) -> bool {
    const POINTER: &[&str] = &["cursor", "mouse", "pointer"];
    const CLICK: &[&str] = &["click", "press", "tap"];
    const REST: &[&str] = &[
        "where", "my", "the", "is", "are", "it", "there", "here", "just", "on", "that", "this",
        "at", "place", "now", "please", "and", "right", "to", "a", "do", "left", "position", "i",
        "am", "pointing", "have", "s",
    ];
    let all: Vec<&str> = words.split(' ').collect();
    let has = |list: &[&str]| all.iter().any(|w| list.contains(w));
    has(POINTER)
        && has(CLICK)
        && all
            .iter()
            .all(|w| POINTER.contains(w) || CLICK.contains(w) || REST.contains(w))
}

fn at_pointer_plainly(words: &str) -> bool {
    [
        "scroll",
        "again",
        "keep going",
        "keep scrolling",
        "a little more",
        "a bit more",
        "click",
        "click here",
        "click it",
        "click that",
        "press",
        "press it",
        "press that",
        "press here",
        "press there",
        "double click",
        "right click",
    ]
    .iter()
    .any(|p| words == *p || (*p == "scroll" && words.starts_with("scroll ")))
}

/// "open Chrome and Notepad": each application, if all of them are names.
pub fn open_many(task: &str) -> Option<Vec<String>> {
    const VERBS: &[&str] = &[
        "add",
        "ask",
        "click",
        "close",
        "copy",
        "find",
        "go",
        "make",
        "play",
        "press",
        "read",
        "say",
        "search",
        "select",
        "send",
        "show",
        "start",
        "tell",
        "then",
        "turn",
        "type",
        "write",
        "calculate",
        "create",
        "delete",
        "look",
        "watch",
        "check",
        "put",
        "set",
    ];
    let said = key(task);
    let names: Vec<String> = said
        .strip_prefix("open ")?
        .split(" and ")
        .map(|n| n.trim_start_matches("open ").trim().to_string())
        .collect();
    let all_names = names.iter().all(|n| {
        let first = n.split(' ').next().unwrap_or("");
        !n.is_empty() && n.split(' ').count() <= 2 && !VERBS.contains(&first)
    });
    ((2..=4).contains(&names.len()) && all_names).then_some(names)
}

/// The window that "close ..." names. Empty means the window in front.
/// "close tab" is a key press, not a window.
pub fn close_target(words: &str) -> Option<String> {
    let said = key(words);
    let rest = said.strip_prefix("close ")?;
    if rest.ends_with("tab") || rest.ends_with("tabs") {
        return None;
    }
    let rest = rest.strip_prefix("the ").unwrap_or(rest);
    let rest = rest.strip_suffix(" window").unwrap_or(rest);
    let rest = rest.strip_suffix(" app").unwrap_or(rest);
    if ["window", "this", "it", "this window", "that"].contains(&rest) {
        return Some(String::new());
    }
    (rest.split(' ').count() <= 3).then(|| rest.to_string())
}

/// "bullet point milk": the words of the list item. The order must start the
/// sentence, so talk about bullet points stays text.
fn bullet_item(sentence: &str) -> Option<String> {
    let mut words = sentence.split_whitespace();
    let order = format!("{} {}", key(words.next()?), key(words.next()?));
    let item = words.collect::<Vec<_>>().join(" ");
    (order == "bullet point" && !key(&item).is_empty()).then_some(item)
}

/// Words that only mean: end what you do. The island has no button, so the
/// usual ways to say it all count.
pub fn is_stop_order(text: &str) -> bool {
    let said = after_wake(text).map_or_else(|| key(text), |rest| key(&rest));
    [
        "stop",
        "cancel",
        "stop stop",
        "stop stop stop",
        "stop it",
        "stop that",
        "stop now",
        "stop please",
        "please stop",
    ]
    .contains(&said.as_str())
}

/// Decide what one transcript means. `awake` is false after "stop listening".
/// The order without "now" before it and "please", "thanks" after it. Words
/// that are to be written keep everything.
fn without_courtesy(text: &str) -> String {
    let said = key(text);
    let takes_text = said
        .split(' ')
        .any(|w| ["type", "write", "say", "says", "saying", "remind", "bullet"].contains(&w));
    if takes_text {
        return text.to_string();
    }
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let is =
        |word: Option<&&str>, any: &[&str]| word.is_some_and(|w| any.contains(&key(w).as_str()));
    while words.len() > 1 && is(words.first(), &["now", "okay", "ok"]) {
        words.remove(0);
    }
    loop {
        if words.len() > 1 && is(words.last(), &["please", "thanks", "now"]) {
            words.pop();
        } else if words.len() > 2
            && is(words.last(), &["you"])
            && is(words.get(words.len() - 2), &["thank"])
        {
            words.truncate(words.len() - 2);
        } else {
            return words.join(" ");
        }
    }
}

pub fn route(text: &str, awake: bool) -> Action {
    route_in(text, awake, false)
}

/// The same, with command mode when `control` is true.
pub fn route_in(text: &str, awake: bool, control: bool) -> Action {
    // "Now new line" and "open my calendar, thanks" are the same orders. Text
    // that is dictated keeps each word.
    let tidied;
    let text = if control || after_wake(text).is_some() {
        tidied = without_courtesy(text);
        tidied.as_str()
    } else {
        text
    };
    let command = after_wake(text);
    let k = command.as_deref().map(key).unwrap_or_else(|| key(text));
    if !awake {
        let wakes = k == "start listening" || (command.is_some() && k == "wake up");
        return if wakes { Action::Wake } else { Action::Ignore };
    }
    // "Remove what you have written": only the words that Blue Moon typed.
    let erases = ["remove ", "delete ", "erase "]
        .iter()
        .any(|v| k.starts_with(v))
        && [
            "you wrote",
            "you have written",
            "you typed",
            "you have typed",
        ]
        .iter()
        .any(|end| k.ends_with(end));
    if erases {
        return Action::Undo;
    }
    match k.as_str() {
        "stop listening" => return Action::Sleep,
        "new line" => return Action::Press("shift+enter"),
        "press enter" => return Action::Press("enter"),
        "scratch that" => return Action::Undo,
        "control mode" | "command mode" => return Action::Control(true),
        "dictation mode" => return Action::Control(false),
        _ => {}
    }
    if let Some(item) = bullet_item(&polish(command.as_deref().unwrap_or(text))) {
        return Action::Bullet(item);
    }
    if let Some(rest) = command {
        return match k.as_str() {
            "" => Action::Ignore,
            "sleep" | "go to sleep" => Action::Sleep,
            _ if is_stop_order(&k) => Action::Stop,
            _ => Action::Command(crate::edit::plain(&rest)),
        };
    }
    let clean = polish(text);
    if control {
        if is_stop_order(&k) {
            return Action::Stop;
        }
        let said = crate::edit::plain(clean.trim_end_matches(END));
        return if is_instant(&key(&said)) {
            Action::Command(said)
        } else {
            Action::Ignore
        };
    }
    // A whole sentence that moves the cursor or edits is not text.
    if crate::edit::keys(&clean).is_some() {
        return Action::Command(clean.trim_end_matches(END).to_string());
    }
    if key(&clean).is_empty() {
        return Action::Ignore;
    }
    Action::Type(clean)
}

/// The words that are for Blue Moon: all in control mode, else after its name.
pub fn words_for_us(text: &str, control: bool) -> Option<String> {
    after_wake(text).or_else(|| control.then(|| text.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The README promises these with no model.
    #[test]
    fn each_order_for_this_pc_in_the_readme_is_known() {
        const README: &str = include_str!("../../../README.md");
        let table = README.split("### Your PC, with no model").nth(1).unwrap();
        let rows = table.lines().skip_while(|l| !l.starts_with("|---"));
        let mut known = 0;
        for row in rows.skip(1).take_while(|l| l.starts_with('|')) {
            let said = row.split('|').nth(1).unwrap();
            for sentence in said.split('"').skip(1).step_by(2) {
                // A PC of a build server has no drive D.
                if sentence.contains("D drive") && !crate::local::drives().contains(&'D') {
                    continue;
                }
                let words = key(&crate::edit::plain(sentence));
                assert!(is_instant(&words), "{sentence}");
                known += 1;
            }
        }
        assert!(known > 15, "{known}");
    }

    #[test]
    fn the_usual_ways_to_say_stop_are_a_stop() {
        for said in [
            "Stop.",
            "stop, stop",
            "Blue Moon, stop it",
            "Cancel!",
            "please stop",
        ] {
            assert!(is_stop_order(said), "{said}");
        }
        for said in [
            "stop the music",
            "the bus stop",
            "do not stop",
            "stop listening",
        ] {
            assert!(!is_stop_order(said), "{said}");
        }
        assert_eq!(route_in("Blue Moon, stop that", true, false), Action::Stop);
        assert_eq!(route_in("stop now", true, true), Action::Stop);
        assert_eq!(
            route_in("stop it", true, false),
            Action::Type("stop it".into())
        );
    }

    #[test]
    fn talk_about_a_search_is_no_order() {
        for talk in ["Google bought them last year", "search me"] {
            assert!(is_talk_about_search(talk), "{talk}");
        }
        for order in [
            "search for rust",
            "search youtube for jazz",
            "Blue Moon, google rust",
        ] {
            assert!(!is_talk_about_search(order), "{order}");
        }
        // A saved step still runs.
        assert!(matches!(
            route_in("google rust", true, true),
            Action::Command(_)
        ));
        assert_eq!(route_in("Stop.", true, true), Action::Stop);
    }

    #[test]
    fn a_person_can_think_while_speaking() {
        // Real words of the user, cut off at the pause.
        assert!(is_open_ended("Hey I want you to close uh"));
        assert!(is_open_ended("open"));
        assert!(!is_open_ended("close Firefox"));
        let whole = "Hey I want you to close, uh, Firefox.";
        assert_eq!(crate::edit::plain(whole), "close, Firefox.");
        assert_eq!(
            close_target(&key(&crate::edit::plain(whole))).as_deref(),
            Some("firefox")
        );
    }

    #[test]
    fn only_clear_words_answer_a_question() {
        assert_eq!(yes_or_no("yes"), Some(true));
        assert_eq!(yes_or_no("never mind"), Some(false));
        for other in ["yes but later", "i know", "okay", "no problem"] {
            assert_eq!(yes_or_no(other), None, "{other}");
        }
    }

    #[test]
    fn plain_speech_is_typed_without_fillers() {
        assert_eq!(
            route("Um, send the uh report today.", true),
            Action::Type("Send the report today.".into())
        );
        assert_eq!(route("um", true), Action::Ignore);
        assert_eq!(route("...", true), Action::Ignore);
    }

    #[test]
    fn command_mode_performs_a_compound_sentence() {
        assert_eq!(
            route_in("Go type in ChatGPT.", true, true),
            Action::Command("Go type in ChatGPT".into())
        );
        assert_eq!(
            route_in("Ask ChatGPT what is Rust?", true, true),
            Action::Command("Ask ChatGPT what is Rust".into())
        );
        assert_eq!(route_in("I like ChatGPT.", true, true), Action::Ignore);
        assert_eq!(
            route_in("Scroll down. //", true, true),
            Action::Command("Scroll down".into())
        );
    }

    #[test]
    fn command_mode_takes_shortcuts_editing_and_free_wording() {
        for said in [
            "Copy.",
            "New tab",
            "Mute",
            "volume up",
            "refresh",
            "Undo",
            "select all",
            "go left three times",
            "Close Notepad",
            "close window",
        ] {
            assert!(
                matches!(route_in(said, true, true), Action::Command(_)),
                "{said}"
            );
        }
        assert_eq!(
            route_in("Can you please launch Notepad.", true, true),
            Action::Command("open Notepad".into())
        );
        // In dictation, an editing sentence edits. Other words are text.
        assert!(matches!(route("Delete word.", true), Action::Command(_)));
        assert!(matches!(
            route("Delete the file today", true),
            Action::Type(_)
        ));
    }

    /// Ordinary requests that must not wait for a model. The first five come
    /// from the everyday set of Freefall (MIT).
    #[test]
    fn everyday_requests_need_no_model() {
        for said in [
            "press 7",
            "scroll down",
            "open safari and mail",
            "next tab",
            "type hello world",
            "scroll up two pages",
            "again",
            "click",
            "go back",
            "open downloads",
            "switch to Chrome",
            "zoom in",
        ] {
            let action = route_in(said, true, true);
            assert!(matches!(action, Action::Command(_)), "{said}");
            let words = key(said);
            let local = is_shortcut(&words)
                || crate::edit::keys(&words).is_some()
                || crate::compose::parse(&words).is_some()
                || open_many(&words).is_some();
            assert!(local, "{said} goes to a model");
        }
        assert_eq!(open_many("open calculator and add 2 and 2"), None);
        assert_eq!(open_many("open youtube and play music"), None);
    }

    #[test]
    fn a_playing_video_leaves_only_harmless_commands() {
        for said in ["pause", "volume down", "stop captions", "mute"] {
            assert!(is_safe_over_sound(said), "{said}");
        }
        for said in [
            "press enter",
            "close window",
            "open notepad",
            "confirm",
            "click send",
        ] {
            assert!(!is_safe_over_sound(said), "{said}");
        }
        assert_eq!(
            last_words_for_us("And then we add the salt. Blue Moon, pause."),
            Some("pause".into())
        );
        assert_eq!(last_words_for_us("Blue Moon, open Notepad."), None);
        assert_eq!(last_words_for_us("we pause here"), None);
    }

    #[test]
    fn folder_phrases_keep_the_spelling() {
        assert_eq!(
            file_ask("Make a new folder called Tax 2026."),
            Some(FileAsk::NewFolder(Some("Tax 2026".into())))
        );
        assert_eq!(file_ask("new folder"), Some(FileAsk::NewFolder(None)));
        assert_eq!(
            file_ask("rename this to Final Report"),
            Some(FileAsk::Rename("Final Report".into()))
        );
        assert_eq!(file_ask("new folder is a good idea"), None);
    }

    #[test]
    fn close_names_a_window_but_never_a_tab() {
        assert_eq!(
            close_target("close the Notepad window"),
            Some("notepad".into())
        );
        assert_eq!(close_target("close this"), Some(String::new()));
        assert_eq!(close_target("close tab"), None);
        assert_eq!(close_target("close two tabs"), None);
        assert_eq!(close_target("closing time"), None);
    }

    /// These are the words of a real user.
    #[test]
    fn a_breath_does_not_end_the_sentence() {
        for said in [
            "Take my cursor",
            "To where the plus sign is there, and um",
            "Go to the chat",
        ] {
            assert!(!is_complete(said), "{said}");
        }
        for said in [
            "Open Claude app",
            "Close three of the tabs",
            "Take my cursor to where the plus sign is",
            "Press",
            "Scroll down",
            "open my downloads folder",
            "open the display settings",
        ] {
            assert!(is_complete(said), "{said}");
        }
        assert!(is_other_writing("Я вот трохи урвали."));
        assert!(!is_other_writing("Open the café menu"));
    }

    #[test]
    fn an_unfinished_sentence_gets_more_time() {
        for said in [
            "When I say my street",
            "When I say my street, write",
            "Open Notepad and type",
            "Blue Moon, open Chrome and",
            "New folder called",
        ] {
            assert!(is_open_ended(said), "{said}");
        }
        for said in [
            "Mute.",
            "New tab",
            "When I say my street write 12 Moon Street",
            "Open Notepad",
        ] {
            assert!(!is_open_ended(said), "{said}");
        }
    }

    #[test]
    fn wake_words_make_a_command() {
        assert_eq!(
            route("Hey, Blue Moon, open Notepad.", true),
            Action::Command("open Notepad".into())
        );
        assert_eq!(route("Bluemoon stop", true), Action::Stop);
        assert_eq!(route("Blue moon.", true), Action::Ignore);
        // The words in the middle of a sentence stay dictation.
        assert!(matches!(route("We saw a blue moon", true), Action::Type(_)));
    }

    #[test]
    fn editing_phrases_must_be_the_whole_utterance() {
        assert_eq!(route("New line.", true), Action::Press("shift+enter"));
        assert_eq!(route("Press enter", true), Action::Press("enter"));
        assert_eq!(route("Scratch that.", true), Action::Undo);
        assert_eq!(
            route_in("Now new line, thank you.", true, true),
            Action::Press("shift+enter")
        );
        assert_eq!(
            route("Blue Moon, open my files thanks", true),
            Action::Command("open my files".into())
        );
        assert_eq!(
            route("Blue Moon, type see you now", true),
            Action::Command("type see you now".into())
        );
        assert_eq!(
            route("Delete the last thing you typed.", true),
            Action::Undo
        );
        assert_ne!(
            route("delete the file you wrote yesterday", true),
            Action::Undo
        );
        assert!(matches!(
            route("a new line of shoes", true),
            Action::Type(_)
        ));
    }

    #[test]
    fn layout_and_arrow_words_must_be_the_whole_order() {
        for said in [
            "Bullet point, milk and eggs.",
            "Um, bullet point milk and eggs.",
        ] {
            let item = Action::Bullet("milk and eggs.".into());
            assert_eq!(route(said, true), item, "{said}");
            assert_eq!(route_in(said, true, true), item, "{said}");
        }
        assert_eq!(
            route("Blue Moon, bullet point milk", true),
            Action::Bullet("milk".into())
        );
        for said in ["New paragraph.", "Arrow up.", "arrow left"] {
            assert!(matches!(route(said, true), Action::Command(_)), "{said}");
            assert!(
                matches!(route_in(said, true, true), Action::Command(_)),
                "{said}"
            );
        }
        for talk in [
            "I made a bullet point about it",
            "Bullet points are useful",
            "Bullet point.",
            "Start a new paragraph here",
            "The arrow up there is red",
        ] {
            assert!(matches!(route(talk, true), Action::Type(_)), "{talk}");
        }
        assert_eq!(route("bullet point milk", false), Action::Ignore);
    }

    #[test]
    fn command_mode_needs_no_wake_words_and_ignores_talk() {
        assert_eq!(route("Control mode.", true), Action::Control(true));
        assert_eq!(
            route_in("Click Save.", true, true),
            Action::Command("Click Save".into())
        );
        assert_eq!(
            route_in("scroll down", true, true),
            Action::Command("scroll down".into())
        );
        assert_eq!(route_in("and then he said no", true, true), Action::Ignore);
        assert_eq!(
            route_in("dictation mode", true, true),
            Action::Control(false)
        );
        // In dictation mode the same words are text.
        assert!(matches!(route("Click Save.", true), Action::Type(_)));
    }

    #[test]
    fn asleep_ignores_all_but_the_wake_phrase() {
        assert_eq!(route("Stop listening.", true), Action::Sleep);
        assert_eq!(route("delete everything", false), Action::Ignore);
        assert_eq!(route("Blue Moon, open cmd", false), Action::Ignore);
        assert_eq!(route("Start listening", false), Action::Wake);
        assert_eq!(route("Blue Moon, wake up", false), Action::Wake);
    }
}
