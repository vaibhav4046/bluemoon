//! Find a file of the person when its full name or its place is not known. Only
//! names, folders and dates are looked at, never what is in a file, and only in
//! the folders that belong to the person.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use super::{ending, name_of, PICTURES, VIDEOS};

const MOST: usize = 8;
const TIME: Duration = Duration::from_secs(3);
/// A full drive needs longer.
pub(crate) const DRIVE_TIME: Duration = Duration::from_secs(8);
/// After a name that fits word for word, the search looks only this long for more.
const AFTER_A_HIT: Duration = Duration::from_millis(500);
/// The score of a word that is in the name, letter for letter.
const BEST_FIT: u32 = 4;
/// Threads that read folders. A disk answers many small questions at once.
const READERS: usize = 8;
/// Folders of tools. A person does not look for these files.
const SKIPPED: &[&str] = &[
    "node_modules",
    "target",
    "venv",
    "site-packages",
    "__pycache__",
    "appdata",
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "$recycle.bin",
    "system volume information",
];
pub(crate) const SONGS: &[&str] = &["mp3", "m4a", "wav", "flac", "aac", "ogg", "wma", "opus"];
/// Words that say what kind of file it is.
const KINDS: &[(&[&str], &[&str])] = &[
    (&["pdf", "pdfs"], &["pdf"]),
    (
        &["photo", "photos", "picture", "pictures", "image", "images"],
        PICTURES,
    ),
    (&["video", "videos", "film", "movie"], VIDEOS),
    (&["song", "songs", "music", "recording", "audio"], SONGS),
    (
        &["document", "documents"],
        &["docx", "doc", "odt", "rtf", "pdf", "txt", "md"],
    ),
    (&["spreadsheet", "excel"], &["xlsx", "xls", "ods", "csv"]),
    (
        &["presentation", "slides", "powerpoint"],
        &["pptx", "ppt", "odp"],
    ),
    (&["zip", "archive"], &["zip", "7z", "rar"]),
];
/// Words that say nothing about a name.
const SMALL: &[&str] = &[
    "the", "my", "a", "an", "of", "for", "from", "with", "about", "file", "files", "last",
    "latest", "newest", "recent", "new", "old", "and", "in", "on", "to",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    pub path: PathBuf,
    changed: SystemTime,
    pub score: u32,
}

/// Does this word say only what kind of file it is?
pub(crate) fn is_kind(word: &str) -> bool {
    KINDS.iter().any(|(names, _)| names.contains(&word))
}

/// The folders of the person, and the drives beside the one of Windows.
pub(crate) fn everywhere() -> Vec<PathBuf> {
    let windows = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let others = crate::local::drives()
        .iter()
        .map(|d| format!("{d}:\\"))
        .filter(|root| !root.starts_with(&windows))
        .map(PathBuf::from);
    places().into_iter().chain(others).collect()
}

/// The folders of the person that are on this PC.
pub(crate) fn places() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let cloud = std::env::var_os("OneDrive").map(PathBuf::from);
    let names = [
        "Desktop",
        "Documents",
        "Downloads",
        "Pictures",
        "Videos",
        "Music",
    ];
    let own = home.iter().flat_map(|h| names.map(|n| h.join(n)));
    own.chain(cloud).filter(|p| p.is_dir()).collect()
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Is one word of a name the spoken word, or does it sound like it? A name is
/// often heard with another spelling: "orchid" and "ORCID".
fn fit(has: &[String], want: &str) -> u32 {
    if has.iter().any(|w| w == want) {
        return BEST_FIT;
    }
    // "invoices" finds "invoice", and "tax" finds "taxes".
    let stem = want
        .strip_suffix('s')
        .filter(|s| s.len() > 2)
        .unwrap_or(want);
    if has.iter().any(|w| w.starts_with(stem)) {
        return 3;
    }
    let near = |w: &String| {
        want.len() >= 5
            && w.len() >= 4
            && crate::words::distance(w, want) <= want.len() / 5
            && w.starts_with(&want[..want.chars().next().map_or(0, char::len_utf8)])
    };
    u32::from(has.iter().any(near)) * 2
}

/// How well an item fits. `None` when a word that names it is nowhere.
fn score(path: &Path, wanted: &[String]) -> Option<u32> {
    let in_name = words(&name_of(path));
    let in_folder = words(&path.parent().map(name_of).unwrap_or_default());
    let mut sum = 0;
    for want in wanted {
        let here = fit(&in_name, want);
        sum += if here > 0 {
            here
        } else {
            1.min(fit(&in_folder, want))
        };
        if here == 0 && fit(&in_folder, want) == 0 {
            return None;
        }
    }
    // "inception.mp4" is nearer to "inception" than "inception behind the scenes".
    let is_whole = in_name.len() <= wanted.len() + 1;
    Some(sum * 2 + u32::from(is_whole))
}

/// What to look for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Wanted {
    words: Vec<String>,
    kinds: Vec<&'static str>,
    is_folder: bool,
    /// "The newest invoice" needs all of them.
    by_age: bool,
}

impl Wanted {
    pub fn new(said: &str) -> Self {
        let all = words(said);
        let kinds = KINDS
            .iter()
            .filter(|(names, _)| all.iter().any(|w| names.contains(&w.as_str())))
            .flat_map(|(_, ends)| ends.iter().copied())
            .collect();
        let by_age = all
            .iter()
            .any(|w| ["last", "latest", "newest", "recent", "old", "new"].contains(&w.as_str()));
        let words = all
            .into_iter()
            .filter(|w| !SMALL.contains(&w.as_str()) && !is_kind(w))
            .collect();
        Self {
            words,
            kinds,
            is_folder: false,
            by_age,
        }
    }

    /// The score of a name that has each word, and no more.
    fn whole(&self) -> u32 {
        match self.words.len() as u32 {
            0 => u32::MAX,
            n => n * BEST_FIT * 2 + 1,
        }
    }

    pub fn folder(mut self) -> Self {
        self.is_folder = true;
        self
    }

    /// Only what a player can play.
    pub fn playable(mut self) -> Self {
        if self.kinds.is_empty() {
            self.kinds = VIDEOS.iter().chain(SONGS).copied().collect();
        }
        self
    }

    fn is_empty(&self) -> bool {
        self.words.is_empty() && (self.kinds.is_empty() || self.is_folder)
    }
}

/// The files that fit best. With the same fit, the newest is first.
pub(crate) fn find(said: &str, places: &[PathBuf]) -> Vec<Found> {
    look(&Wanted::new(said), places, TIME).0
}

/// Folders that wait to be read, and how many readers work.
#[derive(Default)]
struct Queue {
    folders: VecDeque<PathBuf>,
    at_work: usize,
    /// The search ends at this time.
    until: Option<Instant>,
    is_cut: bool,
}

/// Look in all folders below `places`, the nearest ones first. True: the time was
/// over before all folders were read.
pub(crate) fn look(wanted: &Wanted, places: &[PathBuf], time: Duration) -> (Vec<Found>, bool) {
    if wanted.is_empty() {
        return (Vec::new(), false);
    }
    let whole = wanted.whole();
    let queue = Mutex::new(Queue {
        folders: places.iter().cloned().collect(),
        at_work: 0,
        until: Some(Instant::now() + time),
        is_cut: false,
    });
    let more = Condvar::new();
    let all: Mutex<Vec<Found>> = Mutex::default();
    std::thread::scope(|scope| {
        for _ in 0..READERS {
            scope.spawn(|| {
                let mut mine = Vec::new();
                while let Some(folder) = next(&queue, &more) {
                    let known = mine.len();
                    let inside = read(&folder, wanted, &mut mine);
                    let is_hit = mine[known..].iter().any(|f| f.score >= whole);
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    q.folders.extend(inside);
                    q.at_work -= 1;
                    if is_hit && !wanted.by_age {
                        let soon = Instant::now() + AFTER_A_HIT;
                        q.until = q.until.map(|u| u.min(soon));
                    }
                    drop(q);
                    more.notify_all();
                }
                all.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .append(&mut mine);
            });
        }
    });
    let is_cut = queue.into_inner().unwrap_or_else(|e| e.into_inner()).is_cut;
    let mut found = all.into_inner().unwrap_or_else(|e| e.into_inner());
    // One folder can be a place and inside another place.
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup_by(|a, b| a.path == b.path);
    found.sort_by_key(|f| std::cmp::Reverse((f.score, f.changed)));
    (found.into_iter().take(MOST).collect(), is_cut)
}

/// The next folder, or `None` when all is read or the time is over.
fn next(queue: &Mutex<Queue>, more: &Condvar) -> Option<PathBuf> {
    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let left = q
            .until
            .and_then(|u| u.checked_duration_since(Instant::now()));
        let Some(left) = left else {
            q.is_cut = true;
            return None;
        };
        if let Some(folder) = q.folders.pop_front() {
            q.at_work += 1;
            return Some(folder);
        }
        if q.at_work == 0 {
            return None;
        }
        q = more
            .wait_timeout(q, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

/// Read one folder: note what fits, and give the folders inside it.
fn read(folder: &Path, wanted: &Wanted, found: &mut Vec<Found>) -> Vec<PathBuf> {
    let mut inside = Vec::new();
    let Ok(list) = std::fs::read_dir(folder) else {
        return inside;
    };
    for item in list.flatten() {
        let Ok(kind) = item.file_type() else {
            continue;
        };
        // A link can lead in a circle, or out of the folders of the person.
        if kind.is_symlink() || super::is_hidden(&item) {
            continue;
        }
        let path = item.path();
        if kind.is_dir() {
            let name = name_of(&path).to_lowercase();
            if name.starts_with('.') || SKIPPED.contains(&name.as_str()) {
                continue;
            }
            inside.push(path.clone());
        }
        let is_kind =
            wanted.kinds.is_empty() || wanted.kinds.contains(&ending(&name_of(&path)).as_str());
        if kind.is_dir() != wanted.is_folder || (!wanted.is_folder && !is_kind) {
            continue;
        }
        let Some(score) = score(&path, &wanted.words) else {
            continue;
        };
        let changed = item.metadata().and_then(|m| m.modified());
        found.push(Found {
            path,
            changed: changed.unwrap_or(SystemTime::UNIX_EPOCH),
            score,
        });
    }
    inside
}

/// The list for the model: a number, the name, the folder and the age. It has
/// no full path, because that holds the name of the person.
pub(crate) fn list(found: &[Found], places: &[PathBuf]) -> String {
    let now = SystemTime::now();
    let row = |(at, f): (usize, &Found)| {
        let days = now
            .duration_since(f.changed)
            .map_or(0, |d| d.as_secs() / 86_400);
        let age = match days {
            0 => "today".to_string(),
            1 => "yesterday".to_string(),
            n => format!("{n} days ago"),
        };
        let folder = f.path.parent().unwrap_or(&f.path);
        let near = places.iter().find_map(|place| {
            let rest = folder.strip_prefix(place).ok()?;
            Some(PathBuf::from(name_of(place)).join(rest))
        });
        let near = near.unwrap_or_default().display().to_string();
        format!(
            "{}. \"{}\" in {}, changed {age}",
            at + 1,
            name_of(&f.path),
            near.trim_end_matches('\\')
        )
    };
    let rows: Vec<String> = found.iter().enumerate().map(row).collect();
    rows.join("\n")
}

/// Open the folder of the file, with the file selected. Nothing runs.
#[cfg(windows)]
pub(crate) fn reveal(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if !path.is_file() {
        return Err("this file is not there now".into());
    }
    let system = std::env::var_os("SystemRoot").ok_or("Windows has no folder")?;
    // A path cannot have a quote, so it stays one argument.
    std::process::Command::new(Path::new(&system).join("explorer.exe"))
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("File Explorer does not start: {e}"))
}

#[cfg(not(windows))]
pub(crate) fn reveal(_: &Path) -> Result<(), String> {
    Err("this works only on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_files() -> (tempfile::TempDir, Vec<PathBuf>) {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("Documents");
        for name in [
            "Invoice March.pdf",
            "invoice_april.docx",
            "holiday.jpg",
            "Taxes 2026/bank letter.pdf",
            "code/node_modules/invoice.js",
        ] {
            let path = docs.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let old = SystemTime::now() - Duration::from_secs(5 * 86_400);
        let march = std::fs::File::options()
            .write(true)
            .open(docs.join("Invoice March.pdf"));
        march.unwrap().set_modified(old).unwrap();
        (dir, vec![docs])
    }

    fn names(said: &str, places: &[PathBuf]) -> Vec<String> {
        let found = find(said, places);
        found.iter().map(|f| name_of(&f.path)).collect()
    }

    #[test]
    fn a_search_that_was_cut_says_so() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("deep")).unwrap();
        std::fs::write(dir.path().join("deep").join("sunrise.bat"), "").unwrap();
        let places = [dir.path().to_path_buf()];
        let wanted = Wanted::new("sunrise");
        let (found, is_cut) = look(&wanted, &places, Duration::from_secs(5));
        assert_eq!((found.len(), is_cut), (1, false));
        assert!(
            found[0].score >= wanted.whole(),
            "an exact name ends the search"
        );
        assert!(!wanted.by_age && Wanted::new("newest invoice").by_age);
        let (none, is_cut) = look(&wanted, &places, Duration::ZERO);
        assert!(none.is_empty() && is_cut);
    }

    #[test]
    fn a_file_is_found_by_words_kind_and_folder() {
        let (_dir, places) = some_files();
        let both = ["invoice_april.docx", "Invoice March.pdf"];
        assert_eq!(names("my last invoice", &places), both);
        assert_eq!(names("invoices pdf", &places), ["Invoice March.pdf"]);
        assert_eq!(names("tax letter", &places), ["bank letter.pdf"]);
        assert_eq!(names("photo", &places), ["holiday.jpg"]);
        assert!(names("passport", &places).is_empty());
        assert!(names("the last file", &places).is_empty());
    }

    #[test]
    fn a_misheard_name_a_folder_and_a_film_are_found() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "Movies/Inception.mkv",
            "Movies/Inception behind the scenes.mkv",
            "Movies/Inception.txt",
            "Orchid/list.txt",
        ] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let places = [dir.path().to_path_buf()];
        let first = |w: Wanted| {
            let (found, _) = look(&w, &places, DRIVE_TIME);
            found.first().map(|f| name_of(&f.path))
        };
        for said in ["inception", "movies inception", "inseption"] {
            let best = first(Wanted::new(said).playable());
            assert_eq!(best.as_deref(), Some("Inception.mkv"), "{said}");
        }
        assert_eq!(first(Wanted::new("orcid").folder()), Some("Orchid".into()));
        assert_eq!(first(Wanted::new("matrix").playable()), None);
    }

    #[test]
    fn the_list_has_no_full_path() {
        let (dir, places) = some_files();
        let said = list(&find("invoice march", &places), &places);
        assert_eq!(
            said,
            "1. \"Invoice March.pdf\" in Documents, changed 5 days ago"
        );
        let said = list(&find("bank", &places), &places);
        assert!(said.contains(r"in Documents\Taxes 2026,"), "{said}");
        assert!(!said.contains(&dir.path().display().to_string()));
    }
}
