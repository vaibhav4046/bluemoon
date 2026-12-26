//! New versions. One look at the public release page at each start (the setting
//! `voice.tell_updates` turns it off), and when the person asks. Nothing about the
//! person or the PC is sent. The installer runs only after a yes, and it checks the
//! SHA-256 of the release.

use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/vaibhav4046/bluemoon/releases/latest";
const PRESENT: &str = env!("CARGO_PKG_VERSION");

pub fn is_asked(words: &str) -> bool {
    [
        "check for updates",
        "check for an update",
        "are you up to date",
        "is there an update",
    ]
    .contains(&words)
}

/// "v0.17.1" as three numbers. Rejects extra segments.
fn numbers(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let mut next = || parts.next()?.parse::<u32>().ok();
    let triple = (next()?, next()?, next()?);
    parts.next().is_none().then_some(triple)
}

fn answer(latest: &str, present: &str) -> String {
    match (numbers(latest), numbers(present)) {
        (Some(l), Some(p)) if l > p => format!(
            "Version {} is out. Say \u{201c}update Blue Moon\u{201d}.",
            latest.trim_start_matches('v')
        ),
        (Some(_), Some(_)) => "Blue Moon is up to date.".into(),
        _ => "I could not read the version number.".into(),
    }
}

fn fetch_latest() -> Result<serde_json::Value, String> {
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let body: Result<serde_json::Value, reqwest::Error> = runtime.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("bluemoon-update-check")
            .build()?;
        let reply = client.get(LATEST).send().await?.error_for_status()?;
        reply.json().await
    });
    body.map_err(|_| "I cannot reach the update page.".to_string())
}

/// A short answer for the island and the voice.
pub fn check() -> Result<String, String> {
    let body = if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::spawn(fetch_latest)
            .join()
            .map_err(|_| "I cannot reach the update page.".to_string())??
    } else {
        fetch_latest()?
    };
    let latest = body
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    Ok(answer(latest, PRESENT))
}

/// The note for the start of the program: only when there is something new.
pub fn news() -> Option<String> {
    check().ok().filter(|said| said.contains("is out"))
}

/// "Update Blue Moon".
pub fn is_install_asked(words: &str) -> bool {
    [
        "update blue moon",
        "update yourself",
        "update now",
        "install the update",
        "install the new version",
        "get the new version",
    ]
    .contains(&words)
}

/// The installer of this version. It gets the newest release, checks its SHA-256,
/// ends this program, and replaces it. The speech model is already there.
#[cfg(windows)]
const INSTALLER: &str = include_str!("../../../install.ps1");

/// Start the installer. This program ends a moment later, and starts again.
#[cfg(windows)]
pub fn install() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let local = std::env::var_os("LOCALAPPDATA").ok_or("Windows has no folder for programs")?;
    let own = std::path::Path::new(&local).join(r"Programs\BlueMoon\bluemoon.exe");
    if me != own {
        return Err("This copy was not installed by the installer, so I cannot replace it.".into());
    }
    let script = crate::memory::folder()
        .ok_or("there is no folder for the installer")?
        .join("update.ps1");
    // PowerShell 5 reads a file with no mark as an old code page.
    let text = format!("\u{feff}{INSTALLER}\nStart-Process -FilePath $exe -ArgumentList 'start --voice' -WindowStyle Hidden\n");
    std::fs::write(&script, text).map_err(|e| format!("cannot write the installer: {e}"))?;
    let system = std::env::var_os("SystemRoot").ok_or("Windows has no folder")?;
    let powershell =
        std::path::Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    std::process::Command::new(powershell)
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .env("BLUEMOON_NO_EXTRAS", "1")
        .env_remove("BLUEMOON_SOURCE")
        .env_remove("BLUEMOON_DIR")
        .creation_flags(NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("the installer does not start: {e}"))
}

#[cfg(not(windows))]
pub fn install() -> Result<(), String> {
    Err("this works only on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_version_is_named() {
        assert!(answer("v0.18.0", "0.17.0").contains("Version 0.18.0 is out"));
        assert!(answer("v0.10.0", "0.9.9").contains("is out"));
        assert!(answer("v0.17.0", "0.17.0").contains("up to date"));
        assert!(answer("v0.16.0", "0.17.0").contains("up to date"));
        assert!(answer("nightly", "0.17.0").contains("could not read"));
        assert!(answer("v0.18.0.1", "0.17.0").contains("could not read"));
        assert!(is_asked("check for updates"));
        assert!(is_install_asked("update blue moon") && !is_install_asked("update my resume"));
    }

    #[test]
    fn a_copy_that_was_not_installed_is_not_replaced() {
        // The test program is not in the folder of the installer.
        assert!(install().is_err());
    }
}
