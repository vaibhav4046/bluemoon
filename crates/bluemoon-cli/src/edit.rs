//! Move the text cursor and edit by voice, and free wording for commands.
//!
//! No model call: the words become key presses at once.

use crate::words::key;
/// "3", "three" and "3 times" all mean three. At most 50.
fn count(words: &[&str]) -> Option<usize> {
    const NAMES: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    let words = match words {
        [rest @ .., "times"] => rest,
        other => other,
    };
    match words {
        [] => Some(1),
        [n] => n
            .parse()
            .ok()
            .or_else(|| NAMES.iter().position(|w| w == n).map(|i| i + 1))
            // The recognizer writes "two" and "four" as these.
            .or(match *n {
                "to" | "too" => Some(2),
                "for" => Some(4),
                _ => None,
            })
            .filter(|n| (1..=50).contains(n)),
        _ => None,
    }
}

fn times(chord: &'static str, n: usize) -> Vec<&'static str> {
    vec![chord; n]
}

/// Select the words, then erase them. Ctrl+Backspace is not the same in all
/// applications: Notepad counts the space between two words as one step.
fn delete_words(n: usize) -> Vec<&'static str> {
    let mut chords = times("control+shift+left", n);
    chords.push("backspace");
    chords
}

/// The key presses for one editing phrase. The whole sentence must be the
/// phrase, so these words stay usable in dictation.
pub fn keys(spoken: &str) -> Option<Vec<&'static str>> {
    let said = key(spoken);
    let fixed: Option<&[&'static str]> = match said.as_str() {
        "go to start" | "go to the start" | "go to line start" | "start of line" => Some(&["home"]),
        "go to end" | "go to the end" | "go to line end" | "end of line" => Some(&["end"]),
        "go to top" | "go to the top" => Some(&["control+home"]),
        "go to bottom" | "go to the bottom" => Some(&["control+end"]),
        "select all" => Some(&["control+a"]),
        "select word" => Some(&["control+left", "control+shift+right"]),
        "select line" => Some(&["home", "shift+end"]),
        "delete line" => Some(&["home", "shift+end", "delete"]),
        "copy" | "copy that" => Some(&["control+c"]),
        "paste" | "paste that" => Some(&["control+v"]),
        "cut" | "cut that" => Some(&["control+x"]),
        "undo" | "undo that" => Some(&["control+z"]),
        "redo" | "redo that" => Some(&["control+y"]),
        "go back" | "back" => Some(&["alt+left"]),
        "go forward" | "forward" => Some(&["alt+right"]),
        "escape" => Some(&["escape"]),
        "alt tab" | "last window" | "switch window" => Some(&["alt+tab"]),
        "address bar" | "go to the address bar" | "go to address bar" => Some(&["control+l"]),
        "find on this page" | "search this page" => Some(&["control+f"]),
        "make it bold" | "bold that" | "make that bold" => Some(&["control+b"]),
        "next field" => Some(&["tab"]),
        "previous field" => Some(&["shift+tab"]),
        "page up" => Some(&["pageup"]),
        "page down" => Some(&["pagedown"]),
        // Never a plain Enter: in a chat that sends the message.
        "new paragraph" => Some(&["shift+enter", "shift+enter"]),
        "arrow up" => Some(&["up"]),
        "arrow down" => Some(&["down"]),
        "arrow left" => Some(&["left"]),
        "arrow right" => Some(&["right"]),
        _ => None,
    };
    if let Some(chords) = fixed {
        return Some(chords.to_vec());
    }
    let words: Vec<&str> = said.split(' ').collect();
    let rest = match words.as_slice() {
        ["go" | "cursor", rest @ ..] | ["move", "cursor", rest @ ..] => rest,
        ["delete", "last", "word"] | ["delete", "the", "last", "word"] | ["delete", "word"] => {
            return Some(delete_words(1))
        }
        ["delete", n @ .., "words"] => return Some(delete_words(count(n)?)),
        ["backspace", n @ ..] => return Some(times("backspace", count(n)?)),
        _ => return None,
    };
    let (direction, rest) = rest.split_first()?;
    let (by_word, rest) = match rest {
        [n @ .., "word" | "words"] => (true, n),
        other => (false, other),
    };
    let chord = match (*direction, by_word) {
        ("left", false) => "left",
        ("right", false) => "right",
        ("up", false) => "up",
        ("down", false) => "down",
        ("left", true) => "control+left",
        ("right", true) => "control+right",
        _ => return None,
    };
    Some(times(chord, count(rest)?))
}

/// "close three of the tabs", "open two new tabs": the key and how often.
pub fn tabs(spoken: &str) -> Option<Vec<&'static str>> {
    const SMALL: &[&str] = &["of", "the", "these", "those", "my", "new", "more", "last"];
    let said = key(spoken);
    let words: Vec<&str> = said.split(' ').filter(|w| !SMALL.contains(w)).collect();
    match words.as_slice() {
        ["close", n, "tabs"] => Some(times("control+w", count(&[n])?.min(20))),
        ["open", n, "tabs"] => Some(times("control+t", count(&[n])?.min(20))),
        ["close", "this", "tab"] => Some(times("control+w", 1)),
        _ => None,
    }
}

/// Remove polite openings and use one verb for each job, so free wording works.
/// The words after the verb keep their spelling.
pub fn plain(spoken: &str) -> String {
    const OPENINGS: &[&str] = &[
        "please",
        "now",
        "okay",
        "ok",
        "hey",
        "just",
        "so",
        "yeah",
        "can you",
        "could you",
        "would you",
        "i want you to",
        "i want to",
        "i need to",
        "go ahead and",
        "let's",
    ];
    const VERBS: &[(&str, &str)] = &[
        ("launch", "open"),
        ("start up", "open"),
        ("switch over to", "switch to"),
        ("hit", "press"),
    ];
    // A person thinks aloud: "close, uh, Firefox".
    const THINKING: &[&str] = &["um", "uh", "uhm", "umm", "erm", "hmm"];
    let mut words: Vec<&str> = spoken
        .split_whitespace()
        .filter(|w| !THINKING.contains(&key(w).as_str()))
        .collect();
    // "Not the Claude website, open the Claude app": only the last part counts.
    if words
        .first()
        .is_some_and(|w| ["no", "not"].contains(&key(w).as_str()))
    {
        let after_comma = (1..words.len()).rev().find(|i| {
            words[i - 1].ends_with([',', '.'])
                && ["open", "close", "go", "click", "switch", "type"]
                    .contains(&key(words[*i]).as_str())
        });
        if let Some(at) = after_comma {
            words.drain(..at);
        }
    }
    // "The cursor is there, just type hello": the order is at the end. A comma
    // or a period must come before it, so "I will just type it" stays talk.
    const PLACE: &[&str] = &["cursor"];
    let is_text = words
        .first()
        .is_some_and(|w| ["type", "write"].contains(&key(w).as_str()));
    let order = (1..words.len().saturating_sub(2)).find(|&i| {
        !is_text
            && words[i - 1].ends_with([',', '.'])
            && key(words[i]) == "just"
            && key(words[i + 1]) == "type"
            && words[..i].iter().any(|w| PLACE.contains(&key(w).as_str()))
    });
    if let Some(at) = order {
        words.drain(..at);
    }
    if words.len() > 2 && key(words[0]) == "just" && key(words[1]) == "type" {
        words.remove(0);
        // "type in the hello" means "type hello".
        if words.len() == 4 && key(&words[1..].join(" ")) == "in the hello" {
            words.drain(1..3);
        }
    }
    let starts = |words: &[&str], phrase: &str| {
        let n = phrase.split(' ').count();
        (words.len() > n && key(&words[..n].join(" ")) == key(phrase)).then_some(n)
    };
    while let Some(n) = OPENINGS.iter().find_map(|o| starts(&words, o)) {
        words.drain(..n);
    }
    for (said, means) in VERBS {
        if let Some(n) = starts(&words, said) {
            words.splice(..n, means.split(' '));
            break;
        }
    }
    // "Notepad close it": the name came first.
    let turned = words.len() >= 3
        && words.len() <= 4
        && key(words[words.len() - 1]) == "it"
        && ["close", "open"].contains(&key(words[words.len() - 2]).as_str())
        && !words
            .iter()
            .any(|w| ["and", "then"].contains(&key(w).as_str()));
    if !is_text && turned {
        words.truncate(words.len() - 1);
        words.rotate_right(1);
    }
    // "Close this tab please": the last word is no part of the order.
    if !is_text && words.len() > 2 && words.last().is_some_and(|w| key(w) == "please") {
        words.pop();
    }
    words.join(" ")
}

/// Text that appears while you speak. A word is typed when two looks at the
/// audio agree on it, so it rarely changes afterwards.
#[derive(Debug, Default)]
pub struct Live {
    previous: String,
    /// What is on screen now from this sentence.
    pub typed: String,
}

impl Live {
    /// The change on screen after one more look: backspaces, then new text.
    pub fn hear(&mut self, text: &str) -> (usize, String) {
        let agreed: Vec<&str> = self
            .previous
            .split_whitespace()
            .zip(text.split_whitespace())
            .take_while(|(a, b)| key(a) == key(b))
            .map(|(_, b)| b)
            .collect();
        self.previous = text.to_string();
        let agreed = agreed.join(" ");
        let agreed = agreed.trim_end_matches(['.', ',', '!', '?']);
        // Never take back words for a shorter guess.
        if agreed.len() <= self.typed.len() {
            return (0, String::new());
        }
        self.finish(agreed)
    }

    /// The change that turns the screen into `target`.
    pub fn finish(&mut self, target: &str) -> (usize, String) {
        let same = self
            .typed
            .chars()
            .zip(target.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let erase = self.typed.chars().count() - same;
        let add: String = target.chars().skip(same).collect();
        self.typed = target.to_string();
        (erase, add)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_order_at_the_end_of_a_sentence_counts() {
        assert_eq!(plain("Cursor is there, just type hello."), "type hello.");
        assert_eq!(plain("just type in the hello."), "type hello.");
        assert_eq!(
            plain("I will just type it later"),
            "I will just type it later"
        );
        for text in [
            "If the form fails, just type your name",
            "type if it fails, just type your name",
        ] {
            assert_eq!(plain(text), text);
        }
        assert_eq!(plain("just type in the morning"), "type in the morning");
    }

    use super::*;

    #[test]
    fn editing_phrases_become_keys() {
        assert_eq!(keys("Go left."), Some(vec!["left"]));
        assert_eq!(keys("go right three times"), Some(vec!["right"; 3]));
        assert_eq!(keys("cursor left 2 words"), Some(vec!["control+left"; 2]));
        assert_eq!(
            keys("delete two words"),
            Some(vec![
                "control+shift+left",
                "control+shift+left",
                "backspace"
            ])
        );
        assert_eq!(keys("Select all"), Some(vec!["control+a"]));
        assert_eq!(keys("go to the end"), Some(vec!["end"]));
        for other in [
            "go to ChatGPT",
            "go left and then stop",
            "delete the file",
            "go back to the inbox",
        ] {
            assert_eq!(keys(other), None, "{other}");
        }
    }

    #[test]
    fn every_chord_is_a_real_key() {
        for spoken in [
            "go back",
            "go forward",
            "go left",
            "go right",
            "go up",
            "go down",
            "cursor left 1 word",
            "select word",
            "select line",
            "delete line",
            "copy",
            "paste",
            "cut",
            "undo",
            "redo",
            "escape",
            "next field",
            "previous field",
            "page up",
            "page down",
            "go to top",
            "go to bottom",
            "backspace 2",
            "delete word",
            "go to start",
            "go to end",
        ] {
            for chord in keys(spoken).unwrap_or_else(|| panic!("{spoken}")) {
                for name in chord.split('+') {
                    assert!(bluemoon_input::keys::vk(name).is_some(), "{spoken}: {name}");
                }
            }
        }
    }

    #[test]
    fn some_tabs_close_at_once() {
        assert_eq!(tabs("Close three of the tabs."), Some(vec!["control+w"; 3]));
        assert_eq!(tabs("open two new tabs"), Some(vec!["control+t"; 2]));
        assert_eq!(tabs("close all the tabs"), None);
    }

    #[test]
    fn free_wording_becomes_the_plain_command() {
        assert_eq!(plain("Can you please launch Notepad"), "open Notepad");
        assert_eq!(plain("i want you to hit enter"), "press enter");
        assert_eq!(plain("Just open VS Code"), "open VS Code");
        assert_eq!(
            plain("Not Claude website, open Claude app"),
            "open Claude app"
        );
        // A lone word is a command, not an opening.
        assert_eq!(plain("okay"), "okay");
    }

    #[test]
    fn words_appear_when_two_looks_agree() {
        let mut live = Live::default();
        assert_eq!(live.hear("Send the"), (0, String::new()));
        assert_eq!(live.hear("Send the report."), (0, "Send the".into()));
        assert_eq!(live.hear("Send the report today"), (0, " report".into()));
        // A shorter guess takes nothing back.
        assert_eq!(live.hear("Send"), (0, String::new()));
        assert_eq!(
            live.finish("Send the reports today. "),
            (0, "s today. ".into())
        );
        let mut wrong = Live {
            typed: "blew moon".into(),
            ..Default::default()
        };
        assert_eq!(wrong.finish(""), (9, String::new()));
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn words_before_just_type_stay_unless_they_name_the_cursor() {
        for said in [
            "When the box appears, just type your password.",
            "If you get stuck there, just type help.",
        ] {
            assert_eq!(plain(said), said);
        }
    }
}
