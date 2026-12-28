//! Things that are on this PC: drives, folders and files. They come before any
//! website, need no model, and never open a browser. "Go to D drive" once opened
//! Google Drive, because no rule knew the letter.

use std::path::PathBuf;

use crate::words::key;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    /// Show it in its folder.
    Find,
    Open,
    Play,
}

/// What the person wants from this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Local {
    /// A drive or a folder, as a path or a `shell:` name.
    Place(String),
    File {
        verb: Verb,
        /// The words that name the file, its kind or its folder.
        what: String,
        place: Option<String>,
        is_folder: bool,
        /// The words say that it is on this PC. If not, a miss is no error: a
        /// song can also be on a website.
        is_sure: bool,
    },
}

const GO: &[&str] = &[
    "go to",
    "go into",
    "go in",
    "navigate to",
    "navigate",
    "locate",
    "open up",
    "open",
    "show me",
    "take me to",
    "browse to",
    "browse",
    "get into",
    "enter",
    "find",
    "check",
];
/// The start of an order about a file.
const STARTS: &[&str] = &[
    "find", "locate", "open", "play", "watch", "listen", "look", "search", "show", "navigate",
    "go", "run", "start", "where", "browse", "get", "pull", "bring",
];
/// These ask for more than to open a file. The agent does them.
const OTHER_WORK: &[&str] = &[
    "send",
    "forward",
    "email",
    "mail",
    "attach",
    "rename",
    "delete",
    "remove",
    "move",
    "copy",
    "write",
    "type",
    "upload",
    "edit",
    "convert",
    "zip",
    "unzip",
    "compress",
    "extract",
    "summarize",
    "tell",
    "close",
    "save",
    "sort",
    "create",
    "make",
    "print",
    "share",
    "click",
    "press",
    "scroll",
    "download",
    "install",
    "change",
    "replace",
    "add",
    "read",
];
/// These name something in a program or on the web.
const NOT_LOCAL: &[&str] = &[
    "menu", "tab", "button", "explorer", "manager", "website", "site", "google", "online",
    "youtube", "spotify", "netflix", "browser", "chrome", "internet", "web", "github", "page",
    "link", "result", "results", "playlist", "channel", "cloud", "onedrive", "dropbox", "app",
    "virus", "viruses", "malware", "updates", "problems", "errors", "liked",
];
/// Words that only hold the sentence together.
const GLUE: &[&str] = &[
    "go",
    "to",
    "into",
    "find",
    "locate",
    "navigate",
    "search",
    "for",
    "look",
    "the",
    "a",
    "an",
    "my",
    "and",
    "then",
    "it",
    "that",
    "this",
    "file",
    "files",
    "called",
    "named",
    "with",
    "name",
    "please",
    "me",
    "folder",
    "folders",
    "directory",
    "open",
    "up",
    "play",
    "watch",
    "start",
    "run",
    "in",
    "on",
    "from",
    "inside",
    "there",
    "which",
    "is",
    "of",
    "show",
    "where",
    "listen",
    "browse",
    "you",
    "can",
    "will",
    "just",
    "now",
    "hey",
    "i",
    "want",
    "have",
    "get",
    "pull",
    "bring",
    "one",
    "computer",
    "pc",
    "laptop",
    "its",
    "within",
    "under",
    "at",
    "here",
];
/// "The first video" is on the screen, not on the disk.
const ON_SCREEN: &[&str] = &[
    "first",
    "second",
    "third",
    "fourth",
    "next",
    "previous",
    "again",
    "some",
    "something",
    "random",
    "top",
];

/// The drive for a spoken letter. "D" sounds like "T" and "B", so a letter with
/// no drive can mean the one drive that sounds the same.
fn drive(letter: &str, drives: &[char]) -> Option<String> {
    let letter = match letter {
        "dee" => 'd',
        "see" | "sea" => 'c',
        "ee" => 'e',
        one if one.len() == 1 => one.chars().next()?,
        _ => return None,
    };
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    const ALIKE: &str = "bcdegptvz";
    let exact = drives.iter().find(|d| d.eq_ignore_ascii_case(&letter));
    let alike: Vec<&char> = drives
        .iter()
        .filter(|d| ALIKE.contains(d.to_ascii_lowercase()) && !d.eq_ignore_ascii_case(&'c'))
        .collect();
    let found = exact.or_else(|| match alike.as_slice() {
        [one] if ALIKE.contains(letter) => Some(*one),
        _ => None,
    });
    found.map(|d| format!("{}:\\", d.to_ascii_uppercase()))
}

/// A place at the start of `words`, and the words after it.
fn place_at<'a, 'b>(
    words: &'b [&'a str],
    is_inside: bool,
    drives: &[char],
) -> Option<(String, &'b [&'a str])> {
    let skip = words
        .iter()
        .take_while(|w| ["the", "my", "this", "local"].contains(*w))
        .count();
    // "this pc" needs its first word.
    let bare = &words[skip..];
    let at = |i: usize| bare.get(i).copied().unwrap_or_default();
    const DISKS: &[&str] = &["drive", "disk", "disc", "partition", "colon"];
    if DISKS.contains(&at(1)) {
        if let Some(found) = drive(at(0), drives) {
            // "D colon drive"
            let more = usize::from(DISKS.contains(&at(2)));
            return Some((found, &bare[2 + more..]));
        }
    }
    if DISKS.contains(&at(0)) {
        if let Some(found) = drive(at(1), drives) {
            return Some((found, &bare[2..]));
        }
    }
    if ["pc", "computer"].contains(&at(0)) && skip > 0 {
        return Some(("shell:MyComputerFolder".into(), &bare[1..]));
    }
    if (at(0), at(1)) == ("recycle", "bin") {
        return Some(("shell:RecycleBinFolder".into(), &bare[2..]));
    }
    let has_folder = ["folder", "directory"].contains(&at(1));
    // "open photos" and "open music" can be applications.
    let (name, needs_folder) = match at(0) {
        "downloads" | "download" => ("shell:Downloads", at(0) == "download"),
        "documents" => ("shell:Personal", false),
        "desktop" => ("shell:Desktop", false),
        "pictures" | "photos" => ("shell:My Pictures", true),
        "videos" => ("shell:My Video", true),
        "music" => ("shell:My Music", true),
        "screenshots" => ("shell:Screenshots", true),
        _ => return None,
    };
    if needs_folder && !has_folder && !is_inside {
        return None;
    }
    Some((name.into(), &bare[1 + usize::from(has_folder)..]))
}

/// Read a sentence about this PC. `drives` are the letters that are there.
pub fn parse_with(said: &str, drives: &[char]) -> Option<Local> {
    let said = key(&crate::edit::plain(said));
    let all: Vec<&str> = said.split(' ').filter(|w| !w.is_empty()).collect();
    let first = *all.first()?;
    if !STARTS.contains(&first) && !["take", "enter", "check"].contains(&first) {
        return None;
    }
    if matches!(all.as_slice(), ["go", "to" | "in" | "into", "download"]) {
        return Some(Local::Place("shell:Downloads".into()));
    }
    // "Find the file race results": "results" is its name, not a web page.
    let says_file = all.contains(&"file");
    let not_local = |w: &&str| NOT_LOCAL.contains(w) && !(says_file && w.starts_with("result"));
    // "... and drop it into the folder": a second order is work.
    let is_second = all.windows(3).any(|w| {
        w[0] == "and" && w[2] == "it" && !["play", "open", "watch", "show"].contains(&w[1])
    });
    if is_second || all.iter().any(|w| OTHER_WORK.contains(w) || not_local(w)) {
        return None;
    }
    // "go to D drive", with or without more after it.
    let mut rest: &[&str] = &all;
    let mut place = None;
    for go in GO {
        let go: Vec<&str> = go.split(' ').collect();
        if let Some(after) = all.strip_prefix(go.as_slice()) {
            if let Some((found, left)) = place_at(after, false, drives) {
                place = Some(found);
                rest = left;
                break;
            }
        }
    }
    // "... I just saved it there" tells why. The order is complete before it.
    let is_place_only = rest.first() == Some(&"i")
        || rest
            .iter()
            .all(|w| ["please", "now", "for", "me", "and", "then", "na", "thanks"].contains(w));
    if let (Some(place), true) = (&place, is_place_only) {
        return Some(Local::Place(place.clone()));
    }
    // "The file that I just saved" has no name. The agent finds out which it is.
    if all
        .windows(2)
        .any(|w| w == ["that", "i"] || w == ["look", "at"])
    {
        return None;
    }
    // "Check D drive" is an order here, "check the file in my computer" is work.
    if !STARTS.contains(&first) && place.is_none() {
        return None;
    }
    // "... from D drive" in the middle or at the end.
    let mut words: Vec<&str> = rest.to_vec();
    if place.is_none() {
        for at in 0..words.len() {
            if !["in", "on", "from", "inside", "within", "of", "under"].contains(&words[at]) {
                continue;
            }
            let tail: Vec<&str> = words[at + 1..].to_vec();
            let found = place_at(&tail, true, drives).map(|(p, left)| (p, left.to_vec()));
            if let Some((found, left)) = found {
                words.truncate(at);
                words.extend(left);
                place = Some(found);
                break;
            }
        }
    }
    let has = |list: &[&str]| all.iter().any(|w| list.contains(w));
    let verb = if has(&["play", "watch", "listen"]) {
        Verb::Play
    } else if has(&["open", "run", "start"]) {
        // "Open D drive and find the budget": only the place was to open.
        let only_place = first == "open" && place.is_some() && rest.first() != Some(&"open");
        if only_place && has(&["find", "locate", "search", "look"]) {
            Verb::Find
        } else {
            Verb::Open
        }
    } else {
        Verb::Find
    };
    let is_folder = has(&["folder", "directory"]) && verb != Verb::Play;
    let names_the_pc = said.contains("my computer")
        || said.contains("this computer")
        || said.contains("my pc")
        || said.contains("this pc")
        || said.contains("my laptop");
    // "Open the document tax plan" names one. "Open a new document" does not.
    let names_document = all.windows(3).any(|w| w[..2] == ["the", "document"]);
    let is_sure = place.is_some()
        || has(&["file", "files", "folder", "directory"])
        || names_the_pc
        || names_document;
    let what: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| !GLUE.contains(w))
        .collect();
    if what.is_empty() || what.iter().any(|w| ON_SCREEN.contains(w)) {
        return None;
    }
    // Only a kind, such as "play music": that is no file, but "play a movie from
    // D drive" is one.
    let has_name = what.iter().any(|w| !crate::files::find::is_kind(w));
    if !is_sure && (verb != Verb::Play || !has_name) {
        return None;
    }
    Some(Local::File {
        verb,
        what: what.join(" "),
        place: place.map(|p| p.to_string()),
        is_folder,
        is_sure,
    })
}

/// Read a sentence about the drives of this PC.
pub fn parse(said: &str) -> Option<Local> {
    parse_with(said, drives())
}

/// Letters of the drives that hold files, without the network and empty readers.
pub fn drives() -> &'static [char] {
    static ALL: std::sync::OnceLock<Vec<char>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        #[cfg(windows)]
        {
            use windows::core::PCWSTR;
            use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
            const REMOVABLE: u32 = 2;
            const FIXED: u32 = 3;
            // SAFETY: the call takes nothing.
            let there = unsafe { GetLogicalDrives() };
            ('A'..='Z')
                .enumerate()
                .filter(|(at, _)| there & (1 << at) != 0)
                .filter(|(_, letter)| {
                    let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
                    // SAFETY: `root` ends with a zero and lives longer than the call.
                    let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
                    [REMOVABLE, FIXED].contains(&kind)
                })
                .map(|(_, letter)| letter)
                .collect()
        }
        #[cfg(not(windows))]
        Vec::new()
    })
}

/// What the island calls a place.
pub fn name_of(place: &str) -> String {
    match place {
        "shell:Personal" => "Documents".into(),
        "shell:My Video" => "Videos".into(),
        "shell:MyComputerFolder" => "This PC".into(),
        "shell:RecycleBinFolder" => "The Recycle Bin".into(),
        shell if shell.starts_with("shell:") => shell[6..].trim_start_matches("My ").into(),
        drive => format!("Drive {}", drive.trim_end_matches([':', '\\'])),
    }
}

/// The folder on the disk for a place, to look inside it.
pub fn folder_of(place: &str) -> Option<PathBuf> {
    let home = || std::env::var_os("USERPROFILE").map(PathBuf::from);
    let cloud = || std::env::var_os("OneDrive").map(PathBuf::from);
    // The cloud can hold these three folders in place of the home folder.
    let own = |name: &str| {
        let both = [cloud(), home()];
        both.into_iter()
            .flatten()
            .map(|h| h.join(name))
            .find(|p| p.is_dir())
    };
    match place {
        "shell:Downloads" => Some(home()?.join("Downloads")),
        "shell:Personal" => own("Documents"),
        "shell:Desktop" => own("Desktop"),
        "shell:My Pictures" => own("Pictures"),
        "shell:Screenshots" => own("Pictures").map(|p| p.join("Screenshots")),
        "shell:My Video" => Some(home()?.join("Videos")),
        "shell:My Music" => Some(home()?.join("Music")),
        other if other.starts_with("shell:") => None,
        path => Some(PathBuf::from(path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CD: &[char] = &['C', 'D'];

    fn place(said: &str) -> Option<String> {
        match parse_with(said, CD)? {
            Local::Place(p) => Some(p),
            Local::File { .. } => None,
        }
    }

    fn file(said: &str) -> Option<(Verb, String, Option<String>)> {
        match parse_with(said, CD)? {
            Local::File {
                verb, what, place, ..
            } => Some((verb, what, place)),
            Local::Place(_) => None,
        }
    }

    #[test]
    fn drives_and_folders_are_places_on_this_pc() {
        for said in [
            // The real words of the first user.
            "go to D Drive",
            "Hey, go to the D drive.",
            "open D drive",
            "open drive D",
            "locate D drive",
            "navigate to the D drive",
            "go to local disk D",
            "open dee drive",
            "show me the D drive",
            "can you open my D drive please",
            // There is no T or B drive: these sound like D.
            "go to T drive",
            "open B drive",
        ] {
            assert_eq!(place(said).as_deref(), Some("D:\\"), "{said}");
        }
        assert_eq!(place("open the C drive").as_deref(), Some("C:\\"));
        for (said, shell) in [
            ("open my downloads folder", "shell:Downloads"),
            ("go to downloads", "shell:Downloads"),
            ("open the pictures folder", "shell:My Pictures"),
            ("open the recycle bin", "shell:RecycleBinFolder"),
            ("open this pc", "shell:MyComputerFolder"),
        ] {
            assert_eq!(place(said).as_deref(), Some(shell), "{said}");
        }
        // Two drives sound like "T": nobody can know which.
        assert_eq!(parse_with("go to T drive", &['C', 'D', 'E']), None);
    }

    #[test]
    fn a_file_on_a_drive_is_found_opened_or_played() {
        let d = || Some("D:\\".to_string());
        for (said, verb, what, place) in [
            (
                "locate D drive and navigate the file holiday video and play it",
                Verb::Play,
                "holiday video",
                d(),
            ),
            (
                "go to D drive, find Inception and play it",
                Verb::Play,
                "inception",
                d(),
            ),
            (
                "play the movie Inception from D drive",
                Verb::Play,
                "movie inception",
                d(),
            ),
            (
                "play Inception on the D drive",
                Verb::Play,
                "inception",
                d(),
            ),
            (
                "open the file budget 2026 in my documents",
                Verb::Open,
                "budget 2026",
                Some("shell:Personal".into()),
            ),
            ("find the file passport", Verb::Find, "passport", None),
            (
                "open the folder called holiday",
                Verb::Open,
                "holiday",
                None,
            ),
            (
                "where is the file tax letter",
                Verb::Find,
                "tax letter",
                None,
            ),
            ("play despacito", Verb::Play, "despacito", None),
            (
                "go to the D drive and open the folder movies and play Inception",
                Verb::Play,
                "movies inception",
                d(),
            ),
            ("play a movie from D drive", Verb::Play, "movie", d()),
        ] {
            assert_eq!(file(said), Some((verb, what.into(), place)), "{said}");
        }
    }

    #[test]
    fn other_sentences_are_left_alone() {
        for said in [
            "open YouTube",
            "open drive",
            "open Google Drive",
            "play music",
            "play the video",
            "play the first video",
            "play lofi on YouTube",
            "search YouTube for lofi music and play the first video",
            "open the file menu",
            "open file explorer",
            "find the invoice from june and forward it to my accountant",
            "open photos",
            "search for flights to Oslo",
            "go to the end",
            "find the file report and send it to Sam",
            "I will drive to the bank",
            "open the settings",
            "check my computer for viruses",
            "check the file in my computer",
        ] {
            assert_eq!(parse_with(said, CD), None, "{said}");
        }
    }

    #[test]
    fn a_song_can_be_elsewhere_but_a_file_cannot() {
        let sure = |said| {
            matches!(
                parse_with(said, CD),
                Some(Local::File { is_sure: true, .. })
            )
        };
        assert!(sure("play the file despacito"));
        assert!(sure("play despacito from D drive"));
        assert!(!sure("play despacito"));
    }
}
