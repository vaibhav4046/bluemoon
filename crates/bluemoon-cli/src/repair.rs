//! The recognizer hears "crawl down" or "open Lord". Blue Moon knows all its
//! commands, so it can take the one that sounds most like the words.

use crate::apps::{self, sound, App, SITES};
use crate::stream::{is_command, opens};
use crate::words::{distance, key};

/// Commands that are safe to guess: each one is easy to undo. A command that
/// closes, deletes, sends or confirms is never guessed.
const GUESSABLE: &[&str] = &[
    "new tab",
    "next tab",
    "previous tab",
    "reopen tab",
    "refresh",
    "go back",
    "go forward",
    "scroll up",
    "scroll down",
    "page up",
    "page down",
    "zoom in",
    "zoom out",
    "reset zoom",
    "volume up",
    "volume down",
    "mute",
    "unmute",
    "pause",
    "play",
    "next track",
    "previous track",
    "select all",
    "select line",
    "select word",
    "copy that",
    "undo that",
    "go to the end",
    "go to the start",
    "go to the top",
    "go to the bottom",
    "show numbers",
    "hide numbers",
    "show desktop",
    "take a screenshot",
    "full screen",
    "exit full screen",
    "maximize",
    "minimize",
    "snap left",
    "snap right",
    "dictation mode",
    "control mode",
    "start captions",
    "stop captions",
    "stop listening",
    "again",
];
/// A guess needs at least this many sounds, or it says too little.
const FEWEST_SOUNDS: usize = 3;

/// The name to open, when no application has the spoken name. Well-known names
/// come first: "cloud" is Claude, also on a PC with "Google Cloud SDK".
fn app_name(name: &str, installed: &[App]) -> Option<String> {
    // Real programs that are not on each PC. "Teams" sounds like "docs", but
    // nobody means that.
    const REAL: &[&str] = &[
        "teams",
        "skype",
        "zoom",
        "slack",
        "steam",
        "telegram",
        "signal",
        "onenote",
        "onedrive",
        "trello",
        "obsidian",
        "firefox",
        "brave",
        "opera",
        "vlc",
        "blender",
        "photoshop",
    ];
    if apps::is_known(name, installed) || REAL.contains(&key(name).as_str()) {
        return None;
    }
    apps::sounds_like(name, &[], 8)
        .or_else(|| {
            apps::best(name, installed)
                .is_none()
                .then(|| apps::sounds_like(name, installed, 4))
                .flatten()
        })
        .filter(|n| !bluemoon_safety::rules::names_a_shell(n))
}

/// The last word must sound like the name itself. "Pin it" is near to "open
/// twitter" as a whole, but "it" is not "twitter".
fn ends_like(said: &str, site: &str) -> bool {
    let word = said.rsplit(' ').next().unwrap_or_default();
    let (last, name) = (sound(word), sound(site));
    let far = distance(&last, &name);
    let is_spelled_near = distance(word, site) * 2 <= word.len().max(site.len());
    is_spelled_near && (far == 0 || (far == 1 && last.len().min(name.len()) >= FEWEST_SOUNDS))
}

/// The one command that sounds like the words. `None` when no command is near,
/// or when two are equally near.
fn closest(words: &str) -> Option<String> {
    let said = key(words);
    let heard = sound(&said);
    // "Format the D drive" must not become "open drive".
    const NEVER: &[&str] = &[
        "send",
        "pay",
        "buy",
        "format",
        "delete",
        "erase",
        "wipe",
        "remove",
        "uninstall",
        "alt",
    ];
    let is_other = said.split(' ').next().is_some_and(|w| NEVER.contains(&w));
    if is_other || said.split(' ').count() > 5 || heard.len() < FEWEST_SOUNDS {
        return None;
    }
    let mut scores: Vec<(usize, String)> = GUESSABLE
        .iter()
        .map(|c| (*c).to_string())
        .chain(
            SITES
                .iter()
                .filter(|s| ends_like(&said, s))
                .map(|s| format!("open {s}")),
        )
        .filter_map(|command| {
            let sounds = sound(&command);
            let far = distance(&sounds, &heard);
            let spelling = distance(&command, &said);
            // A wrong ear changes the sound of a word, not the number of words:
            // "yeet this tab" is not "next tab".
            let same_words = command.split(' ').count() == said.split(' ').count();
            let near = (same_words || command.starts_with("open "))
                && far * 3 <= sounds.len().max(heard.len())
                && spelling * 2 <= command.len().max(said.len()) + 2;
            near.then_some((far * 2 + spelling, command))
        })
        .collect();
    scores.sort();
    let (best, command) = scores.first()?;
    let clear = scores.get(1).is_none_or(|(second, _)| second > best);
    clear.then(|| command.clone())
}

/// A heard address that sounds the same as a known site is that site: "gethup.com"
/// is github.com. `None` when no address changes.
pub fn known_address(text: &str) -> Option<String> {
    let name = |host: &str| sound(host.split('.').next().unwrap_or_default());
    let mut is_better = false;
    let words: Vec<String> = text
        .split(' ')
        .map(|word| {
            let end = word.trim_end_matches(['.', ',', '?', '!']);
            let real = bluemoon_safety::target::looks_like(end)
                .filter(|real| !end.contains(['@', '/']) && name(real) == name(end));
            let Some(real) = real else {
                return word.to_string();
            };
            is_better = true;
            format!("{real}{}", &word[end.len()..])
        })
        .collect();
    is_better.then(|| words.join(" "))
}

/// Correct one command. `None` when it is right, or when nothing is near.
pub fn repair(part: &str) -> Option<String> {
    let said = key(part);
    if crate::edit::keys(&said).is_some() || GUESSABLE.contains(&said.as_str()) {
        return None;
    }
    // "Go to D drive" once became "open drive", and that is Google Drive.
    // "Uninstall Zoom" once became "reset zoom".
    if crate::local::parse(part).is_some()
        || crate::everyday::parse(part).is_some()
        || crate::phrases::is_click_here(&said)
    {
        return None;
    }
    // "select ball" can also be a click on "ball", but "select all" is meant.
    if said.starts_with("select ") {
        return closest(part).filter(|c| c.starts_with("select "));
    }
    // "go to the dead" is a place in the text, not an application.
    if said.starts_with("go to ") {
        // "Go to YouTube" sounds like "go to the top", but it is right.
        if opens(part).is_some_and(|name| apps::is_known(&name, apps::installed())) {
            return None;
        }
        let place = closest(part).filter(|c| sound(c) == sound(part));
        // An unknown place can be something on the screen: "go to the chat".
        return place.or_else(|| {
            let name = opens(part)?;
            apps::sounds_like(&name, &[], 5).map(|n| format!("open {n}"))
        });
    }
    if let Some(name) = opens(part) {
        let has_text = crate::compose::parse(part).is_some_and(|c| c.text.is_some());
        return (!has_text)
            .then(|| app_name(&name, apps::installed()))
            .flatten()
            .map(|n| format!("open {n}"));
    }
    if is_command(part) {
        return None;
    }
    closest(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_is_not_here_does_not_become_another_one() {
        for name in ["teams", "Skype", "telegram", "blender"] {
            assert_eq!(app_name(name, &[]), None, "{name}");
        }
    }

    #[test]
    fn a_heard_address_that_sounds_like_a_known_site_is_that_site() {
        assert_eq!(
            known_address("Blue Moon, go to gethup.com, open the rust repository.").as_deref(),
            Some("Blue Moon, go to github.com, open the rust repository.")
        );
        for right in [
            "go to github.com",
            "go to gitlab.com",
            "write to me@gethup.com",
            "open example.com and stop.",
            "go to gethip.net",
        ] {
            assert_eq!(known_address(right), None, "{right}");
        }
    }

    #[test]
    fn near_words_become_the_command() {
        // Real output of the recognizer for a poor microphone.
        for (heard, meant) in [
            ("Crawl down.", "scroll down"),
            ("Select ball.", "select all"),
            ("New time.", "new tab"),
            ("Take the screenshots", "take a screenshot"),
            ("for one cloud", "open claude"),
        ] {
            assert_eq!(repair(heard).as_deref(), Some(meant), "{heard}");
        }
    }

    #[test]
    fn right_commands_and_names_stay() {
        for said in [
            "Go to the end.",
            "go to the top",
            "Open Notepad",
            "mute",
            "open YouTube",
            "Go to YouTube",
            "go to GitHub",
        ] {
            assert_eq!(repair(said), None, "{said}");
        }
        let sdk = [App {
            name: "Google Cloud SDK Shell".into(),
            id: "x".into(),
        }];
        assert_eq!(app_name("cloud", &sdk), Some("claude".into()));
        let real = [App {
            name: "Cloud Drive".into(),
            id: "x".into(),
        }];
        assert_eq!(app_name("cloud", &real), None);
    }

    #[test]
    fn a_send_or_a_payment_is_never_guessed() {
        for said in ["send it it", "pay it now", "buy that that", "yeet that tab"] {
            assert_eq!(repair(said), None, "{said}");
        }
    }

    #[test]
    fn talk_stays_talk() {
        for said in [
            "I like tea",
            "how are you today",
            "what time is it",
            "she went home",
            "that is so funny",
            "are you coming",
            "I will call you",
            "no not that one",
            "give me a minute",
            "the food is ready",
            "did you eat",
            "see you tomorrow",
            "pin it",
            "open it",
            "pin that chat",
            "it was a good movie",
            "turn left at the shop",
            "my phone is dead",
            "yes of course",
            "where are the keys",
            "thank you so much",
            "let us go out",
            "he is on the train",
            "wait for me",
            "I do not know",
            "that costs too much",
            "come here please",
            "it is raining again",
        ] {
            assert_eq!(repair(said), None, "{said}");
        }
    }

    #[test]
    fn risky_commands_are_never_guessed() {
        for said in ["clothes window", "dilute line", "press center", "confer"] {
            let got = repair(said).unwrap_or_default();
            assert!(
                !["close", "delete", "press", "confirm"]
                    .iter()
                    .any(|w| got.starts_with(w)),
                "{said} -> {got}"
            );
        }
    }
}
