//! The installed applications, from the Start menu, and the spoken name.

use crate::words::{distance, key};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct App {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "AppID")]
    pub id: String,
}

static APPS: OnceLock<Vec<App>> = OnceLock::new();

/// Read the list in the background. It takes some seconds, one time.
pub fn warm() {
    std::thread::spawn(|| {
        installed();
    });
}

/// All applications in the Start menu. Empty when Windows does not give them.
pub fn installed() -> &'static [App] {
    APPS.get_or_init(|| read().unwrap_or_default())
}

#[cfg(windows)]
fn read() -> Option<Vec<App>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; \
        ConvertTo-Json -Compress @(Get-StartApps | Select-Object Name,AppID)";
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim_start_matches('\u{feff}').trim())
        .map_err(|e| eprintln!("cannot read the Start menu: {e}"))
        .ok()
}

#[cfg(not(windows))]
fn read() -> Option<Vec<App>> {
    None
}

/// The application that a spoken name means. The full name wins, then the start
/// of a name, then all words in a name, then a name with one or two wrong letters.
pub fn best<'a>(spoken: &str, apps: &'a [App]) -> Option<&'a App> {
    let said = key(spoken);
    let joined = said.replace(' ', "");
    if joined.is_empty() {
        return None;
    }
    let mut named: Vec<(String, &App)> = apps
        .iter()
        .map(|a| (key(&a.name), a))
        .filter(|(n, _)| {
            !["uninstall", "help", "documentation", "website", "manual"]
                .iter()
                .any(|w| n.split(' ').any(|x| x == *w))
        })
        .collect();
    named.sort_by_key(|(n, _)| n.len());
    let find = |test: &dyn Fn(&str) -> bool| named.iter().find(|(n, _)| test(n)).map(|(_, a)| *a);
    find(&|n| n.replace(' ', "") == joined)
        .or_else(|| find(&|n| n.starts_with(&format!("{said} "))))
        .or_else(|| {
            find(&|n| {
                let have: Vec<&str> = n.split(' ').collect();
                said.split(' ').all(|w| have.contains(&w))
            })
        })
        .or_else(|| {
            let allowed = match joined.chars().count() {
                0..=4 => return None,
                5..=7 => 1,
                _ => 2,
            };
            find(&|n| distance(&n.replace(' ', ""), &joined) <= allowed)
        })
}

/// Names that people open and that are web pages, not programs.
pub const SITES: &[&str] = &[
    "chatgpt",
    "claude",
    "gemini",
    "youtube",
    "gmail",
    "google",
    "whatsapp",
    "instagram",
    "linkedin",
    "reddit",
    "spotify",
    "netflix",
    "discord",
    "notion",
    "canva",
    "figma",
    "github",
    "wikipedia",
    "amazon",
    "twitter",
    "calendar",
    "maps",
    "drive",
    "sheets",
    "docs",
    "slides",
    "notepad",
    "calculator",
    "settings",
    "chrome",
    "edge",
    "word",
    "excel",
    "powerpoint",
    "outlook",
    "paint",
    "terminal",
];

/// "Claude app" and "Claude website": the name, and what the user wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    App,
    Website,
    Any,
}

pub fn want(name: &str) -> (&str, Want) {
    let name = name.trim();
    for (end, want) in [
        (" website", Want::Website),
        (" web site", Want::Website),
        (" site", Want::Website),
        (" application", Want::App),
        (" app", Want::App),
    ] {
        let cut = name.len().saturating_sub(end.len());
        if name.is_char_boundary(cut) && cut > 0 && name[cut..].eq_ignore_ascii_case(end) {
            return (name[..cut].trim_end(), want);
        }
    }
    (name, Want::Any)
}

/// The application with exactly this name.
pub fn exact<'a>(name: &str, apps: &'a [App]) -> Option<&'a App> {
    let joined = key(name).replace(' ', "");
    apps.iter()
        .find(|a| !joined.is_empty() && key(&a.name).replace(' ', "") == joined)
}

/// True when "open <name>" needs no guess.
pub fn is_known(name: &str, apps: &[App]) -> bool {
    let said = key(name);
    SITES.contains(&said.replace(' ', "").as_str())
        || name.contains('.')
        || crate::executor::resolve_open_target(name) != name
        || exact(name, apps).is_some()
        || apps
            .iter()
            .any(|a| key(&a.name).starts_with(&format!("{said} ")))
}

/// How a name sounds: groups of like consonants, with no vowels. A weak "r"
/// after a vowel goes away, so "lord" and "Claude" come near to each other.
pub fn sound(text: &str) -> String {
    let letters: Vec<char> = key(text).chars().filter(|c| !c.is_whitespace()).collect();
    let mut out = String::new();
    for (i, c) in letters.iter().enumerate() {
        let next = letters.get(i + 1).copied().unwrap_or(' ');
        let after_vowel = i > 0 && "aeiou".contains(letters[i - 1]);
        let group = match c {
            'b' | 'p' if next == 'h' => 'F',
            'b' | 'p' => 'P',
            'f' | 'v' => 'F',
            'c' if next == 'h' => 'J',
            'c' if "eiy".contains(next) => 'S',
            'c' | 'k' | 'q' | 'g' => 'K',
            'j' => 'J',
            's' if next == 'h' => 'J',
            's' | 'z' => 'S',
            'x' => 'S',
            'd' | 't' => 'T',
            'l' => 'L',
            'm' | 'n' => 'N',
            'r' if after_vowel && !"aeiouy".contains(next) => continue,
            'r' => 'R',
            _ => continue,
        };
        if !out.ends_with(group) {
            out.push(group);
        }
    }
    out
}

/// The known name that sounds like the words, when no name is spelled like
/// them.
pub fn sounds_like(spoken: &str, apps: &[App], farthest: usize) -> Option<String> {
    let said = sound(spoken);
    if said.len() < 2 {
        return None;
    }
    let names = SITES
        .iter()
        .map(|s| (*s).to_string())
        .chain(apps.iter().map(|a| a.name.clone()))
        .filter(|n| key(n).split(' ').count() <= 3);
    names
        .filter_map(|name| {
            let heard = sound(&name);
            let far = distance(&heard, &said);
            // One sound can be lost, but only from a name that keeps two.
            let near = far == 0 || (far == 1 && heard.len() >= 3);
            near.then(|| {
                let spelling = distance(&key(&name), &key(spoken));
                (far * 4 + spelling, name)
            })
        })
        .min_by_key(|(score, _)| *score)
        // A name with almost no shared letters is a guess, not a match.
        .filter(|(score, _)| *score <= farthest)
        .map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps() -> Vec<App> {
        [
            "Uninstall Obsidian",
            "Obsidian",
            "Visual Studio Code",
            "VLC media player",
            "ChatGPT Classic",
            "Antigravity",
            "Paint",
        ]
        .iter()
        .map(|n| App {
            name: (*n).into(),
            id: format!("id.{n}"),
        })
        .collect()
    }

    #[test]
    fn a_spoken_name_finds_the_application() {
        let apps = apps();
        let name = |said: &str| best(said, &apps).map(|a| a.name.as_str());
        assert_eq!(name("obsidian"), Some("Obsidian"));
        assert_eq!(name("V L C"), None);
        assert_eq!(name("vlc"), Some("VLC media player"));
        assert_eq!(name("studio code"), Some("Visual Studio Code"));
        assert_eq!(name("anti gravity"), Some("Antigravity"));
        assert_eq!(name("obsidien"), Some("Obsidian"));
        assert_eq!(name("spreadsheet"), None);
    }

    #[test]
    fn a_name_that_was_misheard_is_found_by_its_sound() {
        let apps = apps();
        let find = |said: &str| sounds_like(said, &apps, 8);
        // A real user said "open Claude", and the recognizer wrote these.
        assert_eq!(find("Lord"), Some("claude".into()));
        assert_eq!(find("cloud"), Some("claude".into()));
        assert_eq!(find("crome"), Some("chrome".into()));
        assert_eq!(find("you tube"), Some("youtube".into()));
        for nothing in ["a", "the quarterly numbers", "zebra"] {
            assert_eq!(find(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn the_user_can_ask_for_the_app_or_the_website() {
        assert_eq!(want("Claude app"), ("Claude", Want::App));
        assert_eq!(want("claude website"), ("claude", Want::Website));
        assert_eq!(want("WhatsApp"), ("WhatsApp", Want::Any));
        assert_eq!(want("app"), ("app", Want::Any));
    }

    /// `cargo test -p bluemoon-cli --lib apps_live -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn apps_live() {
        let all = installed();
        println!("{} applications", all.len());
        for said in [
            "obsidian",
            "antigravity",
            "android studio",
            "arduino",
            "nosuchapp",
        ] {
            println!("{said:?} -> {:?}", best(said, all).map(|a| &a.name));
        }
        assert!(!all.is_empty());
    }
}
