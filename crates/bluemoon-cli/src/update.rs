//! "Check for updates". Only when the user asks: there is no background check
//! and no telemetry. Nothing is downloaded or run.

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
            "Version {} is out. Run the install command from the Blue Moon page to get it.",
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
    }
}
