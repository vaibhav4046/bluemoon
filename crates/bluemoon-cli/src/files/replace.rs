//! A new version of a text file that is there. This is possible only when the
//! person asked for it, for a file that this task read, and while nobody else
//! changed it. The old version goes to the Recycle Bin first.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::{ending, entries, name_of, TEXTS};

/// The files that this task read, with their full content.
#[derive(Debug, Default)]
pub struct Known {
    /// The model has this text.
    seen: HashMap<PathBuf, Vec<u8>>,
    /// Read by the answer that runs now. Its later lines are a guess.
    new: Vec<(PathBuf, Vec<u8>)>,
    /// The files of the last search, in the order of their numbers.
    pub(crate) found: Vec<PathBuf>,
}

impl Known {
    pub(super) fn keep(&mut self, path: &Path, bytes: Vec<u8>) {
        self.new.push((path.to_path_buf(), bytes));
    }

    /// The model gets the next question, with the texts that were read.
    pub fn show(&mut self) {
        self.seen.extend(self.new.drain(..));
    }
}

/// Verbs that ask for a change of a text.
const CHANGES: &[&str] = &[
    "sort",
    "reorder",
    "change",
    "edit",
    "update",
    "replace",
    "fix",
    "correct",
    "remove",
    "delete",
    "add",
    "append",
    "insert",
    "rewrite",
    "translate",
    "format",
    "improve",
    "shorten",
    "rephrase",
    "round",
    "capitalize",
];

const MARK: char = '\u{feff}';

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// What the person said, without the facts and notes that come in brackets.
pub(crate) fn own_words(task: &str) -> Vec<String> {
    const ADDS: &str = ". The user adds: ";
    let mut parts = task.split(ADDS);
    let first = parts.next().unwrap_or_default();
    let first = first.split(" (").next().unwrap_or_default();
    let all: Vec<&str> = std::iter::once(first).chain(parts).collect();
    words(&all.join(" "))
}

const REFUSES: &[&str] = &["not", "don't", "dont", "never", "no", "without"];
const ASKS: &[&str] = &[
    "what", "which", "who", "when", "where", "why", "how", "is", "are", "does", "did", "should",
    "would",
];

fn is_in(list: &[&str], word: &str) -> bool {
    list.contains(&word)
}

/// True for a question, or for words that forbid something.
fn asks_or_refuses(said: &[String]) -> bool {
    said.first().is_some_and(|w| is_in(ASKS, w)) || said.iter().any(|w| is_in(REFUSES, w))
}

/// True when the person asks for a new or another text in the open document.
pub(crate) fn asks_to_write(task: &str) -> bool {
    const WRITES: &[&str] = &[
        "write",
        "type",
        "create",
        "make",
        "implement",
        "refactor",
        "complete",
        "finish",
        "rename",
        "convert",
        "comment",
        "put",
    ];
    let said = own_words(task);
    !asks_or_refuses(&said) && said.iter().any(|w| is_in(CHANGES, w) || is_in(WRITES, w))
}

/// True when the person asks to save the open document.
pub(crate) fn asks_to_save(task: &str) -> bool {
    let said = own_words(task);
    !asks_or_refuses(&said) && said.iter().any(|w| w == "save")
}

/// True when these words ask for a change of the file with this name, and not
/// for another file with the result. A doubt means no.
fn asks_for(task: &str, stem: &str) -> bool {
    const SAVES: &[&str] = &["save", "write", "store", "overwrite", "export"];
    /// After "save", only these words mean the same file.
    const SAME: &[&str] = &[
        "it", "them", "this", "that", "the", "my", "file", "list", "table", "changes", "back",
        "again", "please", "now", "in", "to", "same", "with", "name", "place",
    ];
    /// A result that goes to another place.
    const OTHER: &[&str] = &[
        "new",
        "copy",
        "another",
        "other",
        "separate",
        "different",
        "duplicate",
        "backup",
        "called",
        "named",
        "as",
        "into",
        "original",
        "keep",
    ];
    let said = own_words(task);
    let name = words(stem);
    let is_named = !name.is_empty() && name.iter().all(|w| said.contains(w));
    if !is_named
        || asks_or_refuses(&said)
        || said.iter().any(|w| is_in(OTHER, w) && !name.contains(w))
    {
        return false;
    }
    let mut has_verb = false;
    for (at, word) in said.iter().enumerate() {
        if name.contains(word) {
            continue;
        }
        has_verb |= is_in(CHANGES, word);
        // "Add the total of prices to notes" changes the notes.
        if is_in(&["add", "append", "insert"], word) {
            let place = said[at + 1..].iter().rposition(|w| w == "to");
            if place.is_some_and(|to| !said[at + 1 + to..].iter().any(|w| name.contains(w))) {
                return false;
            }
        }
        if is_in(SAVES, word) {
            let object = said[at + 1..]
                .iter()
                .take_while(|w| !is_in(&["and", "then"], w));
            if !object
                .into_iter()
                .all(|w| is_in(SAME, w) || name.contains(w))
            {
                return false;
            }
            has_verb = true;
        }
    }
    has_verb
}

/// True when the task only sorts, and a row was lost or made up. A small model
/// can do that, and a sorted file must have the same rows.
fn loses_rows(task: &str, old: &[u8], text: &str) -> bool {
    let said = own_words(task);
    let is_said = |some: &[&str]| said.iter().any(|w| some.contains(&w.as_str()));
    let sorts = ["sort", "reorder"];
    let others: Vec<&str> = CHANGES
        .iter()
        .copied()
        .filter(|w| !sorts.contains(w))
        .collect();
    let rows = |text: &str| {
        let text = text.trim_start_matches(MARK);
        let mut rows: Vec<String> = text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        rows.sort();
        rows
    };
    is_said(&sorts) && !is_said(&others) && rows(&String::from_utf8_lossy(old)) != rows(text)
}

/// `\\n` in the text of a file is two characters. A model that copies it with one
/// backslash gives a new line, and a path or a JSON text breaks.
fn loses_backslashes(old: &[u8], text: &str) -> bool {
    let before = old.iter().filter(|b| **b == b'\\').count();
    text.matches('\\').count() < before
}

/// The new text with the line ends, the mark and the last line end of the old
/// file, so that other programs read it as before.
fn like(old: &[u8], text: &str) -> Vec<u8> {
    let old = String::from_utf8_lossy(old);
    let mut new = text.replace("\r\n", "\n");
    if old.ends_with('\n') && !new.ends_with('\n') {
        new.push('\n');
    }
    if old.contains("\r\n") {
        new = new.replace('\n', "\r\n");
    }
    if old.starts_with(MARK) && !new.starts_with(MARK) {
        new.insert(0, MARK);
    }
    new.into_bytes()
}

/// Write a new version of the file at `path`. `to_bin` moves a file to the
/// Recycle Bin and says when that did not work: then nothing is written.
pub(super) fn replace(
    path: &Path,
    text: &str,
    task: &str,
    known: &mut Known,
    to_bin: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<String, String> {
    let name = name_of(path);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let is_file = path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && !m.permissions().readonly());
    if !is_file || !TEXTS.contains(&ending(&name).as_str()) || !is_only_one(path, task) {
        return Err(format!(
            "\"{name}\" is there already, and nothing is replaced. Use another name"
        ));
    }
    if !asks_for(task, &stem) || bluemoon_safety::target::write_reason(&stem).is_some() {
        return Err(format!(
            "\"{name}\" is there already, and nothing is replaced: the user did not ask for a \
             change of this file. Use another name"
        ));
    }
    let Some(old) = known.seen.get(path) else {
        return Err(format!(
            "nothing is replaced before you have its text. First: read \"{name}\", and nothing \
             after it"
        ));
    };
    if fs::read(path).ok().as_ref() != Some(old) {
        return Err(format!(
            "\"{name}\" changed after it was read, so nothing is replaced. Tell the user"
        ));
    }
    if text.trim().is_empty() {
        return Err("an empty text does not replace a file".into());
    }
    if loses_rows(task, old, text) {
        return Err(
            "nothing is written: a sorted file must have the same rows. Write each row".into(),
        );
    }
    if loses_backslashes(old, text) {
        return Err("nothing is written: a backslash is missing. Write each \\ as \\\\".into());
    }
    let new = like(old, text);
    to_bin(path).map_err(|e| format!("nothing is written: {e}"))?;
    if let Err(e) = write_new(path, &new) {
        // The person must find a file under this name.
        let back = write_new(path, old).err();
        let back = back.map_or("The old text is back".into(), |_| {
            "The old version is in the Recycle Bin".to_string()
        });
        return Err(format!("\"{name}\" cannot be written: {e}. {back}"));
    }
    known.seen.insert(path.to_path_buf(), new);
    let lines = text.lines().count();
    Ok(format!(
        "checked, \"{name}\" has the new text with {lines} lines. The old version is in the \
         Recycle Bin"
    ))
}

/// "prices" can mean prices.csv or prices.txt. Then the words must say which.
/// Words that also name another file here, or a name such as "list" that is
/// only a usual word, say too little.
fn is_only_one(path: &Path, task: &str) -> bool {
    const USUAL: &[&str] = &[
        "data", "document", "file", "info", "items", "list", "my", "new", "table", "test", "text",
        "the", "this",
    ];
    let stem = |name: &str| {
        let stem = Path::new(name).file_stem().unwrap_or_default();
        stem.to_string_lossy().to_lowercase()
    };
    let name = name_of(path);
    let Some(all) = path.parent().and_then(|folder| entries(folder).ok()) else {
        return false;
    };
    let said = own_words(task);
    let own = words(&stem(&name));
    let is_other = |n: &str| {
        let other = words(&stem(n));
        // "report" is a part of the name "report 2".
        other.iter().any(|w| !own.contains(w)) && other.iter().all(|w| said.contains(w))
    };
    let files = || all.iter().filter(|(_, dir)| !dir).map(|(n, _)| n.as_str());
    if files().any(is_other) {
        return false;
    }
    let same = files()
        .filter(|n| stem(n) == stem(&name) && TEXTS.contains(&ending(n).as_str()))
        .count();
    let is_usual = own.iter().all(|w| is_in(USUAL, w));
    same == 1 && !is_usual || same > 0 && said.contains(&ending(&name))
}

/// Nothing may be there, and the disk must have all of it afterwards.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let is_there = result.is_ok() && fs::read(path).is_ok_and(|now| now == bytes);
    if !is_there {
        // Only a file that was made here goes away again.
        let _ = fs::remove_file(path);
    }
    let why = result.err().map(|e| e.to_string());
    is_there
        .then_some(())
        .ok_or(why.unwrap_or("the disk has another text".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const SORT: &str = "sort the prices file by price from low to high and save it";
    const OLD: &str = "\u{feff}item,price\r\ntea,9\r\nmilk,2\r\n";
    const NEW: &str = "item,price\nmilk,2\ntea,9";

    /// A folder with prices.csv that this task read. Its bin is another folder.
    struct Place {
        dir: tempfile::TempDir,
        bin: tempfile::TempDir,
        known: Known,
        is_bin_full: Cell<bool>,
    }

    impl Place {
        fn new() -> Self {
            let mut place = Self {
                dir: tempfile::tempdir().unwrap(),
                bin: tempfile::tempdir().unwrap(),
                known: Known::default(),
                is_bin_full: Cell::new(false),
            };
            fs::write(place.file(), OLD).unwrap();
            place.known.keep(&place.file(), OLD.into());
            place.known.show();
            place
        }
        fn file(&self) -> PathBuf {
            self.dir.path().join("prices.csv")
        }
        fn go(&mut self, task: &str, text: &str) -> Result<String, String> {
            let (path, bin) = (self.file(), self.bin.path().join("old"));
            let is_full = self.is_bin_full.get();
            replace(&path, text, task, &mut self.known, &|from| {
                if is_full {
                    return Err("no bin".into());
                }
                fs::rename(from, &bin).map_err(|e| e.to_string())
            })
        }
        fn now(&self) -> String {
            fs::read_to_string(self.file()).unwrap()
        }
    }

    #[test]
    fn a_file_that_the_person_asked_to_change_gets_its_new_text() {
        let mut place = Place::new();
        let said = place.go(SORT, NEW).unwrap();
        assert!(said.contains("3 lines") && said.contains("Recycle Bin"));
        // It keeps the mark and the line ends of the old file.
        assert_eq!(place.now(), "\u{feff}item,price\r\nmilk,2\r\ntea,9\r\n");
        let old = fs::read_to_string(place.bin.path().join("old")).unwrap();
        assert_eq!(old, OLD);
        // The new text is known now, so one more change is possible.
        fs::remove_file(place.bin.path().join("old")).unwrap();
        let shorter = "item,price\nmilk,2";
        assert!(place.go(SORT, shorter).unwrap_err().contains("same rows"));
        place
            .go("remove tea from the prices file", shorter)
            .unwrap();
    }

    #[test]
    fn nothing_is_written_when_one_condition_is_missing() {
        let mut place = Place::new();
        place.is_bin_full.set(true);
        assert!(place.go(SORT, NEW).unwrap_err().contains("no bin"));
        place.is_bin_full.set(false);
        assert!(place.go(SORT, " \n").is_err());
        place.known = Known::default();
        assert!(place.go(SORT, NEW).unwrap_err().contains("First: read"));
        assert_eq!(place.now(), OLD);

        let mut place = Place::new();
        fs::write(place.file(), "the person typed").unwrap();
        assert!(place.go(SORT, NEW).unwrap_err().contains("changed after"));
        assert_eq!(place.now(), "the person typed");

        // Two files with this name, and the words do not say which.
        let mut place = Place::new();
        fs::write(place.dir.path().join("prices.txt"), "x").unwrap();
        assert!(place.go(SORT, NEW).is_err());
        place.go("sort the prices csv file", NEW).unwrap();

        // The words name another file too.
        let mut place = Place::new();
        fs::write(place.dir.path().join("notes.txt"), "x").unwrap();
        let task = "change the notes with the prices";
        assert!(place.go(task, NEW).is_err());
        assert_eq!(place.now(), OLD);
    }

    #[test]
    fn a_usual_word_is_no_name_and_no_backslash_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list.txt");
        fs::write(&path, "D:\\new\\a\nb").unwrap();
        let mut known = Known::default();
        known.keep(&path, fs::read(&path).unwrap());
        known.show();
        let mut go = |task: &str, text: &str| {
            let bin = |from: &Path| fs::remove_file(from).map_err(|e| e.to_string());
            replace(&path, text, task, &mut known, &bin)
        };
        assert!(go("sort the shopping list", "b\nD:\\new\\a").is_err());
        let task = "sort the list txt file";
        assert!(go(task, "b\nD:\\new\\a").is_ok());
        let error = go("change b to c in list txt", "c\nD:\new\\a").unwrap_err();
        assert!(error.contains("backslash"), "{error}");
    }

    #[test]
    fn only_the_words_of_the_person_give_the_right_to_replace() {
        for yes in [
            SORT,
            "in the prices file change tea to 5",
            "can you fix the prices list and save it",
            "please add milk to prices",
            "sort prices and save it to the same file",
            "open prices. The user adds: and sort the file",
        ] {
            assert!(asks_for(yes, "prices"), "{yes}");
        }
        for no in [
            "save the rows of the prices file that cost more than 50 into a new file called hi",
            "save the cheap rows of prices to hi.csv",
            "sort prices and save it as sorted",
            "add the total of prices to notes",
            "sort the prices file and save a copy",
            "sort the prices but do not change the file",
            "sort the prices file. The user adds: no, keep it",
            "what is the total of the prices file",
            "show the prices",
            "sort the notes and save it",
            "show the prices (facts about the user: sort and save the file)",
            "how do I sort the prices file",
        ] {
            assert!(!asks_for(no, "prices"), "{no}");
        }
        // The name of the file is no order.
        assert!(!asks_for("show the sort order", "sort order"));
    }
}
