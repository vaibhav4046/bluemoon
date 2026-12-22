//! The zero-config start path: pick the friendliest usable model.
//!
//! A non-technical person should never have to understand provider strings.
//! If a local model is running, use it (free, private, no key). If the
//! configured cloud model has a key, respect that choice. Otherwise say so
//! plainly and still start the useful parts.

use std::time::Duration;

/// What `bluemoon start` decided to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// The model already configured by the person, with a key.
    Configured(String),
    /// A model served on this PC (free, no key).
    Local(String),
    /// Nothing usable; start anyway and explain.
    None,
}

/// Choose a model from a few plain facts. Pure so it is easy to test.
///
/// `configured` is the planner spec from the config, `keyed` says whether its
/// provider has a key, and `local_models` is what the local server reports.
pub fn choose(configured: &str, keyed: bool, local_models: &[String]) -> Pick {
    let configured = configured.trim();
    // A signed-in CLI needs no key, so a local model must not replace it.
    let signed_in_cli = ["claude-code:", "chatgpt:", "codex:"]
        .iter()
        .any(|p| configured.starts_with(p));
    if !configured.is_empty() && (keyed || signed_in_cli) {
        return Pick::Configured(configured.to_string());
    }
    match best_local(local_models) {
        Some(model) => Pick::Local(format!("ollama:{model}")),
        None if !configured.is_empty() => Pick::Configured(configured.to_string()),
        None => Pick::None,
    }
}

/// Models that this PC can use now, best first, when the user made no choice.
/// Each one is small and quick, because the voice loop needs a fast answer.
pub fn suggest(has_key: &dyn Fn(&str) -> bool, has_claude: bool) -> Option<&'static str> {
    const KEYED: &[(&str, &str)] = &[
        ("gemini", "gemini:gemini-3.5-flash-lite"),
        ("openai", "openai:gpt-6-luna"),
        ("anthropic", "anthropic:claude-haiku-5-5"),
        ("openrouter", "openrouter:anthropic/claude-haiku-5.5"),
    ];
    KEYED
        .iter()
        .find(|(provider, _)| has_key(provider))
        .map(|(_, spec)| *spec)
        .or(has_claude.then_some("claude-code:haiku"))
}

/// Ask one time before a hosted model gets anything. The answer is saved, so
/// the next start does not ask.
#[cfg(windows)]
pub fn ask_to_use(spec: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONQUESTION, MB_SETFOREGROUND, MB_YESNO,
    };
    let text = format!(
        "Blue Moon can use {spec}, which is ready on this PC.\n\n\
         It gets the text of commands that Blue Moon does not know. For long tasks \
         it also gets pictures of your screen. Your voice stays on this PC.\n\n\
         Use this model?"
    );
    // SAFETY: a plain message box with two strings that live during the call.
    let answer = unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from("Blue Moon"),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND,
        )
    };
    answer == IDYES
}

#[cfg(not(windows))]
pub fn ask_to_use(_: &str) -> bool {
    false
}

/// Write the first settings file. A file that exists is never changed.
pub fn save_choice(dir: &std::path::Path, planner: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join("bluemoon.toml"))?
        .write_all(format!("[model]\nplanner = {planner:?}\n").as_bytes())
}

/// Which in-process speech spec `start` should switch to, if any.
///
/// Only fills an empty STT role: an explicit choice (native, a cloud model)
/// is never overridden.
pub fn choose_stt(configured: &str, local_available: bool) -> Option<&'static str> {
    if configured.trim().is_empty() && local_available {
        Some("local")
    } else {
        None
    }
}

/// The most useful model of a local server's list, prefer small capable ones.
pub fn best_local(models: &[String]) -> Option<String> {
    let clean: Vec<&String> = models
        .iter()
        .filter(|m| !m.trim().is_empty() && !m.contains("embed"))
        .collect();
    for needle in [
        "gemma3:4b",
        "gemma3",
        "qwen3:4b",
        "qwen3",
        "llama3.2",
        "phi",
    ] {
        if let Some(m) = clean.iter().find(|m| m.starts_with(needle)) {
            return Some((*m).clone());
        }
    }
    clean.first().map(|m| (*m).clone())
}

/// Model names reported by a local Ollama server, or none if it is not
/// running. One short loopback request, no retries, never blocks a start.
pub fn ollama_models(base_url: &str) -> Vec<String> {
    bluemoon_core::connect::models_at(base_url, "/api/tags", "name")
}

/// Model ids reported by an OpenAI-compatible server (LM Studio, llama.cpp,
/// vLLM) on `/v1/models`, or none if it is not running.
pub fn openai_models(base_url: &str) -> Vec<String> {
    let base = base_url.trim_end_matches('/');
    let base = base.strip_suffix("/v1").unwrap_or(base);
    bluemoon_core::connect::models_at(base, "/v1/models", "id")
}

/// Make sure a local Ollama server is answering, starting it when it is
/// installed but not running. Returns the model list (empty if unavailable).
pub fn ensure_ollama(base_url: &str) -> Vec<String> {
    let models = ollama_models(base_url);
    if !models.is_empty() {
        return models;
    }
    if !spawn_ollama() {
        return models;
    }
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(150));
        let models = ollama_models(base_url);
        if !models.is_empty() {
            return models;
        }
    }
    Vec::new()
}

/// Start `ollama serve` in the background without a console window.
fn spawn_ollama() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let exe = ollama_exe_in(
            std::env::var_os("LOCALAPPDATA")
                .map(std::path::PathBuf::from)
                .as_deref(),
        );
        Command::new(exe)
            .arg("serve")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Where the Ollama executable is, given an optional `%LOCALAPPDATA%`.
pub fn ollama_exe_in(local_appdata: Option<&std::path::Path>) -> std::path::PathBuf {
    if let Some(exe) = std::env::var_os("OLLAMA_EXE").map(std::path::PathBuf::from) {
        if exe.is_file() {
            return exe;
        }
    }
    if let Some(base) = local_appdata {
        let exe = base.join("Programs").join("Ollama").join("ollama.exe");
        if exe.is_file() {
            return exe;
        }
    }
    std::path::PathBuf::from("ollama.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn keeps_a_keyed_model() {
        assert_eq!(
            choose("openai:gpt-5", true, &local(&["gemma3:4b"])),
            Pick::Configured("openai:gpt-5".into())
        );
    }

    #[test]
    fn suggests_a_key_first_and_then_claude_code() {
        assert_eq!(suggest(&|p| p == "openai", true), Some("openai:gpt-6-luna"));
        assert_eq!(suggest(&|_| false, true), Some("claude-code:haiku"));
        assert_eq!(suggest(&|_| false, false), None);
    }

    #[test]
    fn the_first_choice_is_saved_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        save_choice(dir.path(), "claude-code:haiku").unwrap();
        assert!(save_choice(dir.path(), "other:model").is_err());
        let text = std::fs::read_to_string(dir.path().join("bluemoon.toml")).unwrap();
        let cfg = bluemoon_core::config::BlueMoonConfig::parse(&text).unwrap();
        assert_eq!(cfg.model.planner, "claude-code:haiku");
    }

    #[test]
    fn keeps_a_signed_in_cli() {
        assert_eq!(
            choose("claude-code:haiku", false, &local(&["gemma3:4b"])),
            Pick::Configured("claude-code:haiku".into())
        );
    }

    #[test]
    fn prefers_a_local_model_when_no_key() {
        assert_eq!(
            choose("openai:gpt-5", false, &local(&["qwen3:8b", "gemma3:4b"])),
            Pick::Local("ollama:gemma3:4b".into())
        );
        assert_eq!(
            choose("", false, &local(&["qwen3:8b"])),
            Pick::Local("ollama:qwen3:8b".into())
        );
    }

    #[test]
    fn falls_back_to_the_configured_spec_then_none() {
        assert_eq!(
            choose("openai:gpt-5", false, &[]),
            Pick::Configured("openai:gpt-5".into())
        );
        assert_eq!(choose("", false, &[]), Pick::None);
    }

    #[test]
    fn best_local_skips_embedding_models() {
        assert_eq!(best_local(&local(&["nomic-embed-text"])), None);
        assert_eq!(
            best_local(&local(&["nomic-embed-text", "phi3:mini"])),
            Some("phi3:mini".into())
        );
        assert_eq!(best_local(&[]), None);
    }

    #[test]
    fn choose_stt_only_fills_an_empty_role() {
        assert_eq!(choose_stt("", true), Some("local"));
        assert_eq!(choose_stt("  ", true), Some("local"));
        assert_eq!(choose_stt("", false), None);
        assert_eq!(choose_stt("native", true), None);
        assert_eq!(choose_stt("openai:whisper-1", true), None);
    }

    #[test]
    fn finds_the_ollama_executable() {
        let dir = std::env::temp_dir().join(format!("wf-ollama-{}", std::process::id()));
        let exe = dir.join("Programs").join("Ollama").join("ollama.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"stub").unwrap();
        assert_eq!(ollama_exe_in(Some(&dir)), exe);
        let empty = std::env::temp_dir().join(format!("wf-empty-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            ollama_exe_in(Some(&empty)),
            std::path::PathBuf::from("ollama.exe")
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }
}
