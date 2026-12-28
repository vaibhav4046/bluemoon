//! "Go to ChatGPT and type hello": open an application and type into it.
//!
//! No model call. The words keep their spelling, so names stay correct.

/// What one spoken sentence asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compose {
    /// The application to open. `None` types at the cursor.
    pub app: Option<String>,
    /// The words to type. `None` opens the application only.
    pub text: Option<String>,
    /// Press Enter after the text.
    pub send: bool,
    /// Save the file after the text.
    pub save: bool,
    /// Type the next sentences as dictation.
    pub dictate: bool,
}

/// Applications that "type in ..." and "ask ..." can name without "open".
const KNOWN: &[&str] = &["chatgpt", "claude", "gemini", "notepad", "word"];
/// "Go to ..." with one of these moves inside a window. It opens nothing.
const NOT_APPS: &[&str] = &[
    "sleep", "bed", "tab", "page", "next", "previous", "top", "bottom", "end", "and",
];

/// One word: how it was said, and in lowercase letters and digits only.
type Word<'a> = (&'a str, String);

fn words(spoken: &str) -> Vec<Word<'_>> {
    let mut out: Vec<Word<'_>> = Vec::new();
    for word in spoken.split_whitespace() {
        let key: String = word
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        if key.is_empty() {
            continue;
        }
        // The recognizer writes "chat GPT" as two words.
        match out.last_mut() {
            Some(last) if key == "gpt" && last.1 == "chat" => last.1 = "chatgpt".into(),
            _ => out.push((word, key)),
        }
    }
    out
}

fn starts(words: &[Word<'_>], keys: &[&str]) -> bool {
    words.len() >= keys.len() && words.iter().zip(keys).all(|(w, k)| w.1 == *k)
}

fn is_one_of(word: Option<&Word<'_>>, keys: &[&str]) -> bool {
    word.is_some_and(|w| keys.contains(&w.1.as_str()))
}

fn name(words: &[Word<'_>]) -> String {
    let keys: Vec<&str> = words.iter().map(|w| w.1.as_str()).collect();
    keys.join(" ")
}

/// The recognizer adds quotation marks. Nobody says them.
pub fn without_quotes(text: &str) -> String {
    text.replace(['"', '\u{201c}', '\u{201d}'], "")
}

/// The words to type, and what to do after them.
fn finish(app: Option<String>, verb: &str, mut rest: &[Word<'_>]) -> Compose {
    let mut send = verb == "ask";
    for ending in [
        &["and", "press", "enter"][..],
        &["and", "send", "it"],
        &["and", "send"],
    ] {
        let Some(at) = rest.len().checked_sub(ending.len()) else {
            continue;
        };
        if starts(&rest[at..], ending) {
            (rest, send) = (&rest[..at], true);
            break;
        }
    }
    // "type ..., then save the file": the order after the comma is not text.
    let mut save = false;
    for ending in [
        &["then", "save", "the", "file"][..],
        &["and", "save", "the", "file"],
        &["then", "save", "it"],
        &["then", "save"],
    ] {
        let Some(at) = rest.len().checked_sub(ending.len()).filter(|&at| at > 0) else {
            continue;
        };
        let after_stop = rest[at - 1].0.ends_with([',', '.']);
        if after_stop && starts(&rest[at..], ending) {
            (rest, save) = (&rest[..at], true);
            break;
        }
    }
    if verb == "ask" && is_one_of(rest.first(), &["it"]) {
        rest = &rest[1..];
    }
    // "type that sounds good" types all three words.
    if verb == "ask" && is_one_of(rest.first(), &["to", "that"]) {
        rest = &rest[1..];
    }
    let text = rest.iter().map(|w| w.0).collect::<Vec<_>>().join(" ");
    let text = without_quotes(&text);
    let text = if save {
        text.trim_end_matches(',').to_string()
    } else {
        text
    };
    let dictate = text.is_empty();
    Compose {
        app,
        send: send && !dictate,
        save,
        text: (!dictate).then_some(text),
        dictate,
    }
}

/// Read one sentence. `None` when it is some other command.
/// "a mail to Sam", "a short reply": something to make, not words to type.
fn is_a_job(rest: &[Word]) -> bool {
    // "Write to the bank ..." and "write that she agrees, but not when": the
    // words tell what to write.
    let is_told = match rest.first().map(|w| w.1.as_str()) {
        Some("to") => rest.len() > 3 && is_one_of(rest.get(1), &["the", "my", "our"]),
        Some("that") => rest.len() > 3,
        Some("what" | "how" | "why" | "down") => rest.len() > 4,
        _ => false,
    };
    // "Write Anna, short and warm, and leave it in my drafts": the words tell
    // what to do with it, so they are not the text.
    let all: Vec<&str> = rest.iter().map(|w| w.1.as_str()).collect();
    let all = all.join(" ");
    let is_held = [
        "in drafts",
        "in my drafts",
        "as a draft",
        "leave it unsent",
        "let me read it",
    ]
    .iter()
    .any(|p| all.contains(p));
    if is_told || is_held {
        return true;
    }
    const KINDS: &[&str] = &[
        "mail",
        "email",
        "message",
        "reply",
        "letter",
        "answer",
        "summary",
        "report",
        "comment",
        "tweet",
        "invitation",
        "essay",
        "review",
        "poem",
        "story",
        "function",
        "script",
        "code",
        "program",
        "class",
        "method",
        "list",
        "table",
        "paragraph",
        "note",
        "headline",
        "title",
        "caption",
        "slogan",
        "haiku",
        "song",
        "joke",
        "speech",
        "quiz",
        "plan",
        "outline",
        "formula",
        "introduction",
        "conclusion",
        "abstract",
        "translation",
        "biography",
        "bio",
        "description",
        "post",
        "test",
        "text",
    ];
    // The recognizer can drop "a": "write mail to Sam".
    let is_to_someone = rest.len() > 2 && KINDS.contains(&rest[0].1.as_str()) && rest[1].1 == "to";
    let starts = is_one_of(rest.first(), &["a", "an", "the", "my"]);
    // "my zip code is 560001" is a statement. A job ends at the kind of thing,
    // or says next what it is for.
    const AFTER: &[&str] = &[
        "to", "that", "for", "about", "with", "called", "which", "of", "saying", "named", "in",
        "on", "from", "at", "but",
    ];
    let is_the_thing = |i: usize| {
        let next = rest.get(i + 1);
        KINDS.contains(&rest[i].1.as_str())
            && (rest[i].0.ends_with([',', '.'])
                || next.is_none_or(|n| AFTER.contains(&n.1.as_str())))
    };
    is_to_someone || starts && (1..rest.len().min(4)).any(is_the_thing)
}

/// "Write a mail to Sam ..." is clearly work for the screen agent.
pub fn is_job(task: &str) -> bool {
    let all = words(task);
    all.first().is_some_and(|w| w.1 == "write") && is_a_job(&all[1..])
}

pub fn parse(spoken: &str) -> Option<Compose> {
    let all = words(spoken);
    let mut w = all.as_slice();
    loop {
        if is_one_of(w.first(), &["please", "now", "okay", "ok"]) {
            w = &w[1..];
        } else if starts(w, &["can", "you"]) || starts(w, &["could", "you"]) {
            w = &w[2..];
        } else {
            break;
        }
    }
    let mut go_to = false;
    let mut opener = false;
    if starts(w, &["go", "to"]) || starts(w, &["go", "into"]) {
        (w, go_to, opener) = (&w[2..], true, true);
    } else if starts(w, &["go"]) {
        w = &w[1..];
        if starts(w, &["and"]) {
            w = &w[1..];
        }
    }
    if !opener && starts(w, &["switch", "to"]) {
        (w, opener) = (&w[2..], true);
    } else if !opener && starts(w, &["open"]) {
        (w, opener) = (&w[1..], true);
    }

    if opener {
        while is_one_of(w.first(), &["the", "my", "a"]) {
            w = &w[1..];
        }
        let verb = w
            .iter()
            .take(5)
            .position(|x| ["type", "write", "ask", "say"].contains(&x.1.as_str()));
        if let Some(at) = verb {
            let mut app = &w[..at];
            while is_one_of(app.last(), &["and", "then"]) {
                app = &app[..app.len() - 1];
            }
            if ["type", "write"].contains(&w[at].1.as_str()) {
                let raw = w[at + 1..]
                    .iter()
                    .map(|x| x.0)
                    .collect::<Vec<_>>()
                    .join(" ");
                if bluemoon_core::instant::looks_like_type_instruction(&raw) {
                    return None;
                }
            }
            return (1..=3)
                .contains(&app.len())
                .then(|| finish(Some(name(app)), &w[at].1, &w[at + 1..]));
        }
        // "github.com" keeps a dot inside the word. A full stop does not.
        let is_address = |said: &str| said.trim_end_matches(['.', ',', '?', '!']).contains('.');
        let plain = go_to
            && (1..=3).contains(&w.len())
            && !w
                .iter()
                .any(|x| NOT_APPS.contains(&x.1.as_str()) || is_address(x.0));
        return plain.then(|| Compose {
            app: Some(name(w)),
            text: None,
            send: false,
            save: false,
            dictate: false,
        });
    }

    let verb = w.first()?.1.as_str();
    let rest = &w[1..];
    match verb {
        "ask" if is_one_of(rest.first(), KNOWN) => {
            Some(finish(Some(rest[0].1.clone()), verb, &rest[1..]))
        }
        // "write a mail to Sam" is work. The words are not the text.
        "write" if is_a_job(rest) => None,

        "type" | "write" => {
            if is_one_of(rest.first(), &["in", "into", "on"]) && is_one_of(rest.get(1), KNOWN) {
                return Some(finish(Some(rest[1].1.clone()), verb, &rest[2..]));
            }
            let n = rest.len();
            if n > 2 && is_one_of(rest.get(n - 2), &["in", "into", "on"]) {
                if let Some(app) = rest.last().filter(|a| KNOWN.contains(&a.1.as_str())) {
                    return Some(finish(Some(app.1.clone()), verb, &rest[..n - 2]));
                }
            }
            let raw = rest.iter().map(|w| w.0).collect::<Vec<_>>().join(" ");
            if bluemoon_core::instant::looks_like_type_instruction(&raw) {
                return None;
            }
            (!rest.is_empty()).then(|| finish(None, verb, rest))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_after_typing_is_an_order_and_code_is_a_job() {
        let ask = parse("type the harbor is near the meadow, then save the file").unwrap();
        assert_eq!(ask.text.as_deref(), Some("the harbor is near the meadow"));
        assert!(ask.save && !ask.send);
        let ask = parse("type I will work hard and save it").unwrap();
        assert!(!ask.save, "no comma, so all words are text");
        assert!(is_job("write a Python function called add, then save"));
        assert!(is_job(
            "write a list with three lines, river, falcon, and water"
        ));
    }

    #[test]
    fn a_writing_job_is_known_at_once() {
        assert!(is_job("write a mail to Sam that says I am late"));
        assert!(is_job("Write mail to Sam."));
        assert!(!is_job("write I will be late"));
        for job in [
            "write a slogan for a bike shop",
            "write a short joke about cats",
            "write to the bank that the card is lost",
            "write that she agrees, but not when",
            "write down what the speaker says about prices",
            "write Omar, short and warm, and leave it in my drafts",
            "write a text but keep it polite",
        ] {
            assert!(is_job(job), "{job}");
            assert_eq!(parse(job), None, "{job}");
        }
        for text in [
            "write to be or not",
            "write what a day",
            "write that is all",
        ] {
            assert!(parse(text).is_some(), "{text}");
        }
        assert_eq!(parse("type my email password here"), None);
        assert_eq!(parse("type we meet at nine, hang on, at ten"), None);
        assert!(parse("type hold on tight").is_some());
    }

    #[test]
    fn typed_text_keeps_the_word_that() {
        is(
            "type that sounds good",
            None,
            Some("that sounds good"),
            false,
            false,
        );
    }

    fn is(spoken: &str, app: Option<&str>, text: Option<&str>, send: bool, dictate: bool) {
        assert_eq!(
            parse(spoken),
            Some(Compose {
                app: app.map(str::to_string),
                text: text.map(str::to_string),
                send,
                save: false,
                dictate,
            }),
            "{spoken:?}"
        );
    }

    #[test]
    fn work_is_not_text_to_type() {
        assert_eq!(parse("write a mail to Sam about Friday"), None);
        assert_eq!(parse("write a short reply that says yes"), None);
        is(
            "write a dog is here",
            None,
            Some("a dog is here"),
            false,
            false,
        );
        is(
            "type a mail to Sam",
            None,
            Some("a mail to Sam"),
            false,
            false,
        );
    }

    #[test]
    fn go_type_in_an_app_opens_it_and_starts_dictation() {
        is("Go type in ChatGPT.", Some("chatgpt"), None, false, true);
        is(
            "go and type in chat GPT",
            Some("chatgpt"),
            None,
            false,
            true,
        );
    }

    #[test]
    fn open_and_type_keeps_the_spelling() {
        is(
            "Go to ChatGPT and type Hello World.",
            Some("chatgpt"),
            Some("Hello World."),
            false,
            false,
        );
        is(
            "Open Notepad and write buy milk",
            Some("notepad"),
            Some("buy milk"),
            false,
            false,
        );
        is(
            "type in ChatGPT what is Rust",
            Some("chatgpt"),
            Some("what is Rust"),
            false,
            false,
        );
        is(
            "type what is Rust in ChatGPT",
            Some("chatgpt"),
            Some("what is Rust"),
            false,
            false,
        );
    }

    #[test]
    fn ask_sends_the_text() {
        is(
            "Ask ChatGPT what is Rust?",
            Some("chatgpt"),
            Some("what is Rust?"),
            true,
            false,
        );
        is(
            "go to Claude and ask it to say hi",
            Some("claude"),
            Some("say hi"),
            true,
            false,
        );
        is(
            "open ChatGPT and type hello and press enter",
            Some("chatgpt"),
            Some("hello"),
            true,
            false,
        );
    }

    #[test]
    fn single_steps() {
        is("go to YouTube", Some("youtube"), None, false, false);
        is("Type Hello World", None, Some("Hello World"), false, false);
        is(
            "Type \"I am here.\"",
            None,
            Some("I am here."),
            false,
            false,
        );
    }

    #[test]
    fn other_speech_is_not_taken() {
        for spoken in [
            "go to sleep",
            // A web address is not an application name. The recognizer can
            // hear it wrong, so the model reads it.
            "go to gethub.com",
            "go to arciv.org.",
            "go back",
            "go to the next tab",
            "open Notepad",
            "open youtube and play music",
            "I will go to bed and type later",
            "ask him about it",
            "click Save",
            "type in the hello",
            "type in the hello, where my cursor is there, just the hello, not the full words",
            "write mail to Sam",
            "open Notepad and type in the box",
        ] {
            assert_eq!(parse(spoken), None, "{spoken:?}");
        }
    }
    #[test]
    fn words_that_name_a_place_are_work() {
        for said in [
            "type Blue Moon in the text input box and then submit the form",
            "type Sam in the name field",
        ] {
            assert_eq!(parse(said), None, "{said}");
        }
        assert!(parse("type the cat is in the house").is_some());
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn a_statement_is_text_and_and_save_it_is_text() {
        assert!(!is_job("write my zip code is 560001"));
        assert!(!is_job("write the class starts at nine"));
        assert!(is_job("write a short reply."));
        assert!(is_job("write the mail to Sam"));
        let ask = parse("type cut out the coupon, and save it.").unwrap();
        assert!(!ask.save);
    }
}
