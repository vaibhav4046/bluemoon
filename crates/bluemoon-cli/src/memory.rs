//! What Blue Moon learns from its user. One file on this PC, no server.
//!
//! It learns in four ways:
//! - A sentence that failed, and then the same idea in other words that worked.
//! - "I meant ...": a direct correction.
//! - "Save this as morning": the last commands become one command.
//! - A row of commands that comes back often: it offers to save the row.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::words::{distance, key};

const MAX_PHRASES: usize = 500;
const MAX_NOTES: usize = 30;
const MAX_HISTORY: usize = 300;
/// Steps in one routine.
const MAX_STEPS: usize = 10;
/// A row of commands comes back this many times before the offer.
const OFTEN: usize = 3;
/// A new try after a failure comes within this time.
const RETRY_WITHIN: Duration = Duration::from_secs(15);
/// "Save this as ..." takes commands that are not older than this.
const RECENT: Duration = Duration::from_secs(300);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    /// A heard sentence, and the command that it means.
    phrases: BTreeMap<String, String>,
    /// Spoken words, and the text to write for them.
    shortcuts: BTreeMap<String, String>,
    /// One name for some commands in a row.
    routines: BTreeMap<String, Vec<String>>,
    /// Facts for the screen agent.
    notes: Vec<String>,
    history: Vec<String>,
}

/// A sentence that teaches, or asks for what was taught.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Teach {
    SaveAs(String),
    Note(String),
    Shortcut { say: String, write: String },
    Meant(String),
    ForgetLast,
    Forget(String),
    List,
}

/// The words after a spoken opening, with their spelling.
fn after(text: &str, opening: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let n = opening.split(' ').count();
    (words.len() > n && key(&words[..n].join(" ")) == opening).then(|| {
        words[n..]
            .join(" ")
            .trim_end_matches(['.', '!', '?', ','])
            .to_string()
    })
}

pub fn teach(text: &str) -> Option<Teach> {
    let first = |openings: &[&str]| openings.iter().find_map(|o| after(text, o));
    match key(text).as_str() {
        "forget that" => return Some(Teach::ForgetLast),
        "what do you remember" | "what have you learned" => return Some(Teach::List),
        _ => {}
    }
    // "Save this as a PDF in ..." is work, not the name of a routine.
    let is_name = |name: &String| {
        let words = key(name);
        !words.starts_with("a ") && words.split(' ').count() <= 5
    };
    if let Some(name) = first(&["save this as", "remember this as", "save that as"]).filter(is_name)
    {
        return Some(Teach::SaveAs(key(&name)));
    }
    if let Some(meant) = first(&["no i meant", "i meant", "no i said"]) {
        return Some(Teach::Meant(meant));
    }
    if let Some(rest) = first(&["when i say"]) {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let at = words
            .iter()
            .position(|w| ["write", "type"].contains(&key(w).as_str()))?;
        let say = key(&words[..at].join(" "));
        let write = crate::compose::without_quotes(&words[at + 1..].join(" "));
        return (!say.is_empty() && !write.is_empty()).then_some(Teach::Shortcut { say, write });
    }
    if let Some(fact) = first(&["remember that", "please remember that"]) {
        return Some(Teach::Note(fact));
    }
    first(&["forget the routine", "forget"]).map(|name| Teach::Forget(key(&name)))
}

/// True when two sentences are probably two tries at the same thing.
fn is_retry(failed: &str, worked: &str) -> bool {
    let a: BTreeSet<&str> = failed.split(' ').collect();
    let b: BTreeSet<&str> = worked.split(' ').collect();
    let shared = a.intersection(&b).count();
    let longest = failed.chars().count().max(worked.chars().count());
    shared * 2 >= a.len().max(b.len()) || distance(failed, worked) * 3 <= longest
}

/// Remove steps that change nothing: the same step two times in a row, and an
/// application that opens and closes again.
fn tidy(steps: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for step in steps {
        let said = key(step);
        let undone = said.strip_prefix("close ").map(|app| format!("open {app}"));
        match out.last().map(|s| key(s)) {
            Some(before) if before == said => {}
            Some(before) if undone.as_ref() == Some(&before) => {
                out.pop();
            }
            _ => out.push(step.clone()),
        }
    }
    out
}

/// A click on a number that the sentence does not have, such as "click 462
/// comments", is true only for the screen of that moment. It is never a meaning.
fn is_of_one_screen(sentence: &str, command: &str) -> bool {
    let is_click = matches!(
        crate::voice_ui::parse(command),
        Some(crate::voice_ui::UiCommand::Click { .. })
    );
    let numbers = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .map(String::from)
            .collect()
    };
    let said = numbers(sentence);
    is_click && numbers(command).iter().any(|n| !said.contains(n))
}

/// A command that sends or confirms must always come from the user's own words.
fn may_learn(command: &str) -> bool {
    let c = key(command);
    !(c.starts_with("ask ") || c.contains("press enter") || c.ends_with(" send") || c == "confirm")
}

#[derive(Debug, Default)]
pub struct Memory {
    path: Option<PathBuf>,
    data: Data,
    /// The learned sentence that ran last, for "forget that".
    last_used: Option<String>,
    /// The sentence before this one, for "I meant ...".
    last_heard: Option<(String, Instant)>,
    failed: Option<(String, Instant)>,
    recent: Vec<(String, Instant)>,
    offered: BTreeSet<Vec<String>>,
    offer: Option<(Vec<String>, Instant)>,
}

/// The folder for files of this user. It is made when it is missing.
pub fn folder() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("bluemoon");
    std::fs::create_dir_all(&dir)
        .map_err(|e| eprintln!("cannot make {}: {e}", dir.display()))
        .ok()?;
    Some(dir)
}

impl Memory {
    pub fn load() -> Self {
        Self::from_file(folder().map(|d| d.join("memory.json")))
    }

    fn from_file(path: Option<PathBuf>) -> Self {
        let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
        let data = match text.as_deref().map(serde_json::from_str) {
            Some(Ok(data)) => data,
            Some(Err(e)) => {
                // Keep the damaged file: a save would erase what it still has.
                eprintln!("cannot read the memory file: {e}");
                if let Some(p) = &path {
                    let _ = std::fs::rename(p, p.with_extension("damaged.json"));
                }
                Data::default()
            }
            None => Data::default(),
        };
        Self {
            path,
            data,
            ..Default::default()
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        // A new file replaces the old one in one step, so a crash loses nothing.
        let new = path.with_extension("new.json");
        let written = serde_json::to_string_pretty(&self.data)
            .map_err(|e| e.to_string())
            .and_then(|text| std::fs::write(&new, text).map_err(|e| e.to_string()))
            .and_then(|()| std::fs::rename(&new, path).map_err(|e| e.to_string()));
        if let Err(e) = written {
            eprintln!("cannot save the memory: {e}");
        }
    }

    /// True for a sentence, routine or lesson that the user taught.
    pub fn knows(&self, sentence: &str) -> bool {
        self.data.phrases.contains_key(sentence)
            || self.routine(sentence).is_some()
            || teach(sentence).is_some()
    }

    /// The learned command for a sentence.
    pub fn command_for(&mut self, sentence: &str) -> Option<String> {
        let command = self.data.phrases.get(sentence)?.clone();
        // Older versions stored such a click.
        if is_of_one_screen(sentence, &command) {
            return None;
        }
        self.last_used = Some(sentence.into());
        Some(command)
    }

    pub fn learn(&mut self, sentence: &str, command: &str) -> bool {
        let full = self.data.phrases.len() >= MAX_PHRASES;
        let is_same = sentence == key(command);
        let is_for_now = !may_learn(command) || is_of_one_screen(sentence, command);
        if full || sentence.is_empty() || is_same || is_for_now {
            return false;
        }
        self.data.phrases.insert(sentence.into(), command.into());
        self.last_used = Some(sentence.into());
        self.save();
        true
    }

    /// The steps of a routine: "morning", "start my morning", "run morning routine".
    pub fn routine(&self, sentence: &str) -> Option<Vec<String>> {
        let mut name = sentence;
        for start in ["run ", "start ", "do "] {
            name = name.strip_prefix(start).unwrap_or(name);
        }
        for start in ["my ", "the "] {
            name = name.strip_prefix(start).unwrap_or(name);
        }
        let short = [" routine", " workflow"]
            .iter()
            .find_map(|end| name.strip_suffix(end))
            .unwrap_or(name);
        [sentence, name, short]
            .iter()
            .find_map(|n| self.data.routines.get(*n))
            .cloned()
    }

    /// Facts for the agent.
    pub fn notes(&self) -> &[String] {
        &self.data.notes
    }

    /// Replace spoken shortcuts in text: "my email" becomes the address.
    pub fn expand(&self, text: &str) -> String {
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut out: Vec<String> = Vec::new();
        let mut at = 0;
        while at < words.len() {
            // The longest shortcut wins.
            let found = (1..=(words.len() - at).min(6)).rev().find_map(|n| {
                let said = words[at..at + n].join(" ");
                let write = self.data.shortcuts.get(&key(&said))?;
                let tail: String = said
                    .chars()
                    .rev()
                    .take_while(|c| ".,!?;:".contains(*c))
                    .collect();
                Some((
                    n,
                    format!("{write}{}", tail.chars().rev().collect::<String>()),
                ))
            });
            let (n, piece) = found.unwrap_or_else(|| (1, words[at].to_string()));
            out.push(piece);
            at += n;
        }
        out.join(" ")
    }

    /// Note a sentence that did nothing or went wrong.
    pub fn missed(&mut self, sentence: &str) {
        if sentence.contains(' ') {
            self.failed = Some((sentence.into(), Instant::now()));
        }
    }

    pub fn heard(&mut self, sentence: &str) {
        self.last_heard = Some((sentence.into(), Instant::now()));
    }

    /// Note a command that worked. The answer is a message for the user when
    /// something was learned, or when a row of commands comes back often.
    pub fn worked(&mut self, sentence: &str, command: &str) -> Option<String> {
        let now = Instant::now();
        let failed = self
            .failed
            .take()
            .filter(|(_, at)| at.elapsed() < RETRY_WITHIN)
            .map(|(s, _)| s)
            .filter(|s| is_retry(s, sentence));
        let mut message = None;
        if let Some(failed) = failed.filter(|f| self.learn(f, command)) {
            message = Some(format!("Learned: \"{failed}\" means \"{command}\"."));
        }
        // Scrolls and cursor moves are not steps of a routine.
        let is_step = crate::edit::keys(command).is_none()
            && !crate::phrases::at_pointer(&key(command))
            && may_learn(command)
            && crate::desktop::safe_to_remember(command);
        if !is_step {
            return message;
        }
        self.recent.push((command.into(), now));
        let keep = self.recent.len().saturating_sub(MAX_STEPS);
        self.recent.drain(..keep);
        // Typed text is private. It stays out of the file.
        if crate::compose::parse(command).is_some_and(|c| c.text.is_some()) {
            return message;
        }
        self.data.history.push(command.into());
        let keep = self.data.history.len().saturating_sub(MAX_HISTORY);
        self.data.history.drain(..keep);
        self.save();
        message.or_else(|| self.often())
    }

    /// The longest row of 2 to 4 commands that ends now and came back often.
    fn often(&mut self) -> Option<String> {
        let history = &self.data.history;
        let row = (2..=4).rev().find_map(|n| {
            let row = history.get(history.len().checked_sub(n)?..)?;
            let different = row.iter().collect::<BTreeSet<_>>().len() == n;
            let mut times = 0;
            let mut at = 0;
            while at + n <= history.len() {
                let same = history[at..at + n] == *row;
                times += usize::from(same);
                at += if same { n } else { 1 };
            }
            (different && times >= OFTEN).then(|| row.to_vec())
        })?;
        let known = self.data.routines.values().any(|r| *r == row);
        if known || !self.offered.insert(row.clone()) {
            return None;
        }
        let text = format!(
            "You often do this: {}. Say \"save this as\" and a name.",
            row.join(", ")
        );
        self.offer = Some((row, Instant::now()));
        Some(text)
    }

    /// Learn from a teaching sentence. The answer is a message for the user.
    /// `Teach::Meant` only stores the correction: the caller runs the command.
    pub fn apply(&mut self, teach: &Teach) -> Result<String, String> {
        let keep = |text: &str| {
            crate::desktop::safe_to_remember(text)
                .then_some(())
                .ok_or("I do not keep passwords, codes or risky words.")
        };
        let message = match teach {
            Teach::SaveAs(name) => {
                let offer = self
                    .offer
                    .take()
                    .filter(|(_, at)| at.elapsed() < RECENT)
                    .map(|(row, _)| row);
                let steps = offer.unwrap_or_else(|| {
                    self.recent
                        .iter()
                        .filter(|(_, at)| at.elapsed() < RECENT)
                        .map(|(c, _)| c.clone())
                        .collect()
                });
                let steps = tidy(&steps);
                if steps.is_empty() {
                    return Err("There are no commands to save. Do the steps first.".into());
                }
                let text = format!("Saved \"{name}\": {}.", steps.join(", "));
                self.data.routines.insert(name.clone(), steps);
                self.recent.clear();
                text
            }
            Teach::Note(fact) => {
                keep(fact)?;
                if !self.data.notes.contains(fact) {
                    self.data.notes.push(fact.clone());
                }
                let extra = self.data.notes.len().saturating_sub(MAX_NOTES);
                self.data.notes.drain(..extra);
                "I will remember that.".into()
            }
            Teach::Shortcut { say, write } => {
                keep(say)?;
                keep(write)?;
                self.data.shortcuts.insert(say.clone(), write.clone());
                format!("When you say \"{say}\", I write \"{write}\".")
            }
            Teach::Meant(command) => {
                let wrong = self
                    .last_heard
                    .take()
                    .filter(|(_, at)| at.elapsed() < RETRY_WITHIN * 2)
                    .map(|(s, _)| s);
                self.failed = None;
                match wrong.filter(|w| self.learn(w, command)) {
                    Some(wrong) => format!("Learned: \"{wrong}\" means \"{command}\"."),
                    None => String::new(),
                }
            }
            Teach::ForgetLast => {
                let last = self.last_used.take().ok_or("There is nothing to forget.")?;
                self.data.phrases.remove(&last);
                format!("Forgot \"{last}\".")
            }
            Teach::Forget(name) => {
                let gone = self.data.routines.remove(name).is_some()
                    | self.data.shortcuts.remove(name).is_some()
                    | self.data.phrases.remove(name).is_some();
                if !gone {
                    return Err(format!("I do not know \"{name}\"."));
                }
                format!("Forgot \"{name}\".")
            }
            Teach::List => {
                let names: Vec<&str> = self.data.routines.keys().map(String::as_str).collect();
                format!(
                    "{} wordings, {} shortcuts, {} facts. Routines: {}.",
                    self.data.phrases.len(),
                    self.data.shortcuts.len(),
                    self.data.notes.len(),
                    if names.is_empty() {
                        "none".into()
                    } else {
                        names.join(", ")
                    }
                )
            }
        };
        self.save();
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_a_number_of_the_screen_is_not_a_meaning() {
        let mut m = Memory::default();
        let said = "open the comments of the first story";
        assert!(!m.learn(said, "click 462 comments"));
        assert_eq!(m.command_for(said), None);
        // Also one that an older version stored.
        m.data
            .phrases
            .insert(said.into(), "click 423 comments".into());
        assert_eq!(m.command_for(said), None);
        assert!(m.learn("show me page 2", "click page 2"));
        assert!(m.learn("too loud", "volume down"));
    }

    #[test]
    fn teaching_sentences_are_read() {
        assert_eq!(
            teach("Save this as Morning."),
            Some(Teach::SaveAs("morning".into()))
        );
        assert_eq!(teach("Save this as a PDF on the desktop"), None);
        assert_eq!(
            teach("No, I meant open Notepad."),
            Some(Teach::Meant("open Notepad".into()))
        );
        assert_eq!(
            teach("When I say my address write 12 Moon Street."),
            Some(Teach::Shortcut {
                say: "my address".into(),
                write: "12 Moon Street".into()
            })
        );
        assert_eq!(
            teach("Remember that I use Brave for work"),
            Some(Teach::Note("I use Brave for work".into()))
        );
        assert_eq!(teach("open Notepad"), None);
        assert_eq!(teach("save this"), None);
    }

    #[test]
    fn a_second_try_teaches_the_first() {
        let mut m = Memory::default();
        m.missed("open the note pad thing");
        let said = m.worked("open the notepad", "open notepad");
        assert!(said.unwrap().starts_with("Learned"));
        assert_eq!(
            m.command_for("open the note pad thing"),
            Some("open notepad".into())
        );
        // Another idea is not a second try.
        m.missed("what a nice day");
        assert_eq!(m.worked("new tab", "new tab"), None);
        assert_eq!(m.command_for("what a nice day"), None);
        // A send is never learned.
        m.missed("ask chat what is rust");
        m.worked("ask chatgpt what is rust", "ask chatgpt what is rust");
        assert_eq!(m.command_for("ask chat what is rust"), None);
    }

    #[test]
    fn i_meant_corrects_a_wrong_action() {
        let mut m = Memory::default();
        m.heard("open cloud");
        m.apply(&Teach::Meant("open Claude".into())).unwrap();
        assert_eq!(m.command_for("open cloud"), Some("open Claude".into()));
        m.apply(&Teach::ForgetLast).unwrap();
        assert_eq!(m.command_for("open cloud"), None);
    }

    #[test]
    fn a_routine_is_the_last_commands() {
        let mut m = Memory::default();
        assert!(m.apply(&Teach::SaveAs("empty".into())).is_err());
        for c in ["open chrome", "scroll down", "open gmail"] {
            m.worked(c, c);
        }
        m.apply(&Teach::SaveAs("morning".into())).unwrap();
        let steps = Some(vec!["open chrome".to_string(), "open gmail".into()]);
        for said in ["morning", "start my morning", "run the morning routine"] {
            assert_eq!(m.routine(said), steps, "{said}");
        }
        assert_eq!(m.routine("good morning everyone"), None);
    }

    #[test]
    fn a_routine_has_no_useless_steps() {
        let steps: Vec<String> = [
            "open calculator",
            "Close calculator",
            "open calculator",
            "open calculator",
            "open notepad",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(tidy(&steps), ["open calculator", "open notepad"]);
    }

    #[test]
    fn a_row_that_comes_back_is_offered_one_time() {
        let mut m = Memory::default();
        let mut offers = Vec::new();
        for round in 0..4 {
            m.worked("mute", if round % 2 == 0 { "mute" } else { "refresh" });
            for c in ["open chrome", "open gmail"] {
                offers.extend(m.worked(c, c));
            }
        }
        assert_eq!(offers.len(), 1, "{offers:?}");
        m.apply(&Teach::SaveAs("mail".into())).unwrap();
        assert_eq!(
            m.routine("mail"),
            Some(vec!["open chrome".to_string(), "open gmail".into()])
        );
    }

    #[test]
    fn shortcuts_work_inside_a_sentence() {
        let mut m = Memory::default();
        let teach = Teach::Shortcut {
            say: "my email".into(),
            write: "me@example.com".into(),
        };
        m.apply(&teach).unwrap();
        assert_eq!(
            m.expand("Write to My email, please."),
            "Write to me@example.com, please."
        );
        let secret = Teach::Note("my password is moon".into());
        assert!(m.apply(&secret).is_err());
    }

    #[test]
    fn typed_text_stays_out_of_the_file() {
        let mut m = Memory::default();
        let typed = "open notepad and type dear diary";
        m.worked(typed, typed);
        assert!(m.data.history.is_empty());
    }

    #[test]
    fn the_file_survives_a_restart_and_damage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.json");
        let mut m = Memory::from_file(Some(path.clone()));
        m.learn("too loud", "volume down");
        let mut again = Memory::from_file(Some(path.clone()));
        assert_eq!(again.command_for("too loud"), Some("volume down".into()));
        std::fs::write(&path, "{ not json").unwrap();
        assert!(Memory::from_file(Some(path.clone())).notes().is_empty());
        assert!(path.with_extension("damaged.json").is_file());
    }
}
