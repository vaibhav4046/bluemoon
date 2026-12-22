//! Spoken answers, off by default. The voice is the offline voice of Windows.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use bluemoon_voice::tts::{Speaker, WindowsTts};

/// Longer answers stay on the screen only.
const MOST_CHARS: usize = 240;

static IS_ON: AtomicBool = AtomicBool::new(false);

fn voice() -> Option<&'static WindowsTts> {
    static VOICE: OnceLock<Option<WindowsTts>> = OnceLock::new();
    VOICE.get_or_init(|| WindowsTts::start().ok()).as_ref()
}

pub fn set(is_on: bool) {
    IS_ON.store(is_on, Ordering::SeqCst);
    if !is_on {
        stop();
    }
}

/// "speak your answers" and "stop speaking".
pub fn parse(words: &str) -> Option<bool> {
    const ON: &[&str] = &[
        "speak your answers",
        "speak the answers",
        "speak to me",
        "answer out loud",
        "read your answers",
        "talk to me",
    ];
    const OFF: &[&str] = &[
        "stop speaking",
        "stop talking",
        "do not speak",
        "dont speak",
        "be quiet",
        "be silent",
    ];
    ON.contains(&words)
        .then_some(true)
        .or_else(|| OFF.contains(&words).then_some(false))
}

fn first_part(text: &str) -> String {
    if text.chars().count() <= MOST_CHARS {
        return text.to_string();
    }
    let start: String = text.chars().take(MOST_CHARS).collect();
    match start.rfind(['.', '!', '?']) {
        Some(end) => start[..=end].to_string(),
        None => start,
    }
}

/// Say an answer, when the user switched the voice on.
pub fn say(text: &str) {
    if !IS_ON.load(Ordering::SeqCst) || text.trim().is_empty() {
        return;
    }
    if let Some(Err(e)) = voice().map(|v| v.speak(&first_part(text))) {
        tracing::warn!("cannot speak: {e}");
    }
}

pub fn stop() {
    // Do not start the voice only to stop it.
    if IS_ON.load(Ordering::SeqCst) {
        if let Some(voice) = voice() {
            voice.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_voice_has_clear_commands() {
        assert_eq!(parse("speak your answers"), Some(true));
        assert_eq!(parse("stop speaking"), Some(false));
        assert_eq!(parse("speak"), None);
    }

    #[test]
    fn a_long_answer_ends_at_a_sentence() {
        let long = format!("First sentence. {}", "word ".repeat(80));
        assert_eq!(first_part(&long), "First sentence.");
        assert_eq!(first_part("Done."), "Done.");
        assert!(first_part(&"\u{0905}".repeat(500)).chars().count() <= MOST_CHARS);
    }
}
