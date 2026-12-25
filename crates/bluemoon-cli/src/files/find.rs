//! Find a file of the person when its full name or its place is not known. Only
//! names, folders and dates are looked at, never what is in a file, and only in
//! the folders that belong to the person.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::{ending, name_of, PICTURES, VIDEOS};

const MOST: usize = 8;
const TIME: Duration = Duration::from_secs(3);
/// Folders of tools. A person does not look for these files.
const SKIPPED: &[&str] = &["node_modules", "target", "venv", "__pycache__", "appdata"];
/// Words that say what kind of file it is.
const KINDS: &[(&[&str], &[&str])] = &[
    (&["pdf", "pdfs"], &["pdf"]),
    (
        &["photo", "photos", "picture", "pictures", "image", "images"],
        PICTURES,
    ),
    (&["video", "videos", "film", "movie"], VIDEOS),
    (
        &["song", "songs", "music", "recording", "audio"],
        &["mp3", "m4a", "wav", "flac", "aac", "ogg"],
    ),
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
    score: u32,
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

/// How well a file fits. `None` when a word that names it is nowhere.
fn score(path: &Path, wanted: &[String], kinds: &[&str]) -> Option<u32> {
    let name = name_of(path);
    if !kinds.is_empty() && !kinds.contains(&ending(&name).as_str()) {
        return None;
    }
    let in_name = words(&name);
    let in_folder = words(&path.parent().map(name_of).unwrap_or_default());
    // "invoices" finds "invoice", and "tax" finds "taxes".
    let fits = |has: &[String], want: &str| {
        let stem = want
            .strip_suffix('s')
            .filter(|s| s.len() > 2)
            .unwrap_or(want);
        has.iter().any(|w| w.starts_with(stem))
    };
    let mut sum = 0;
    for want in wanted {
        sum += if in_name.contains(want) {
            4
        } else if fits(&in_name, want) {
            3
        } else if fits(&in_folder, want) {
            1
        } else {
            return None;
        };
    }
    Some(sum)
}

/// The files that fit best. With the same fit, the newest is first.
pub(crate) fn find(said: &str, places: &[PathBuf]) -> Vec<Found> {
    let all = words(said);
    let is_kind = |w: &String| KINDS.iter().any(|(names, _)| names.contains(&w.as_str()));
    let kinds: Vec<&str> = KINDS
        .iter()
        .filter(|(names, _)| all.iter().any(|w| names.contains(&w.as_str())))
        .flat_map(|(_, ends)| ends.iter().copied())
        .collect();
    let wanted: Vec<String> = all
        .iter()
        .filter(|w| !SMALL.contains(&w.as_str()) && !is_kind(w))
        .cloned()
        .collect();
    if wanted.is_empty() && kinds.is_empty() {
        return Vec::new();
    }
    let until = Instant::now() + TIME;
    let mut folders: VecDeque<PathBuf> = places.iter().cloned().collect();
    let mut found: Vec<Found> = Vec::new();
    while let Some(folder) = folders.pop_front().filter(|_| Instant::now() < until) {
        let Ok(list) = std::fs::read_dir(&folder) else {
            continue;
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
                if !name.starts_with('.') && !SKIPPED.contains(&name.as_str()) {
                    folders.push_back(path);
                }
                continue;
            }
            let Some(score) = score(&path, &wanted, &kinds) else {
                continue;
            };
            let changed = item.metadata().and_then(|m| m.modified());
            found.push(Found {
                path,
                changed: changed.unwrap_or(SystemTime::UNIX_EPOCH),
                score,
            });
        }
    }
    // One folder can be a place and inside another place.
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup_by(|a, b| a.path == b.path);
    found.sort_by_key(|f| std::cmp::Reverse((f.score, f.changed)));
    found.into_iter().take(MOST).collect()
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
