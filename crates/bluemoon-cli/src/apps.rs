//! The installed applications, from the Start menu, and the spoken name.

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

fn key(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// How many letters are different. Speech gives "antigravty" or "obsidien".
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = before + usize::from(x != *y);
            before = row[j + 1];
            row[j + 1] = cost.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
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
