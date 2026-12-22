//! Before the screen goes to a service on the internet for the first time, the
//! user says yes to that service by name.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bluemoon_core::config::BlueMoonConfig;

/// True for an application in `capture.exclude_apps`.
pub fn is_hidden(exe: &str, hidden: &[String]) -> bool {
    let exe = exe.to_ascii_lowercase();
    hidden
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .any(|h| !h.is_empty() && exe.contains(&h))
}

/// The name of the computer in an address.
fn host(url: &str) -> String {
    let rest = url.split("//").nth(1).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default();
    match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default().to_string(),
        None => host.split(':').next().unwrap_or_default().to_lowercase(),
    }
}

fn is_on_this_pc(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Companies, and the end of their addresses.
const COMPANIES: &[(&str, &str)] = &[
    ("anthropic.com", "Anthropic"),
    ("openai.com", "OpenAI"),
    ("googleapis.com", "Google"),
    ("opencode.ai", "OpenCode"),
    ("openrouter.ai", "OpenRouter"),
    ("groq.com", "Groq"),
    ("deepseek.com", "DeepSeek"),
    ("x.ai", "xAI"),
];

/// The company that gets the data, or `None` when it stays on this PC. The
/// address decides, because a setting can send a known name to another server.
fn service(spec: &str, cfg: &BlueMoonConfig) -> Option<String> {
    let (id, model) = spec.trim().split_once(':').unwrap_or((spec.trim(), ""));
    match id {
        "" | "mock" | "fake" | "local" => return None,
        // These use the program of the company, not an address.
        "claude-code" => return Some("Anthropic".into()),
        "chatgpt" | "codex" => return Some("OpenAI".into()),
        "hermes" => return Some("Nous Research".into()),
        "jev" => return Some("TypeSafe".into()),
        // Ollama also sells models that run on its own computers.
        "ollama" if model.ends_with("cloud") => return Some("Ollama".into()),
        _ => {}
    }
    let host = host(&cfg.provider(id).base_url);
    if is_on_this_pc(&host) {
        return None;
    }
    let company = COMPANIES
        .iter()
        .find(|(end, _)| host == *end || host.ends_with(&format!(".{end}")))
        .map(|(_, name)| name.to_string());
    Some(company.unwrap_or(if host.is_empty() { id.into() } else { host }))
}

/// All services that can get the screen in a task.
pub fn services(cfg: &BlueMoonConfig) -> BTreeSet<String> {
    let model = &cfg.model;
    [&model.planner, &model.decider, &model.live, &model.grounder]
        .into_iter()
        .chain(&model.fallback_models)
        .filter_map(|spec| service(spec, cfg))
        .collect()
}

fn file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("bluemoon").join("consent.json"))
}

fn read(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Ask for the services that the user did not accept yet. `ask` shows the
/// question. No answer means no.
pub fn is_given(cfg: &BlueMoonConfig, ask: impl FnOnce(&str) -> bool) -> bool {
    file().is_some_and(|path| is_given_in(&path, &services(cfg), ask))
}

fn is_given_in(path: &Path, wanted: &BTreeSet<String>, ask: impl FnOnce(&str) -> bool) -> bool {
    let accepted = read(path);
    let new: Vec<&str> = wanted.difference(&accepted).map(String::as_str).collect();
    if new.is_empty() {
        return true;
    }
    if !ask(&new.join(", ")) {
        return false;
    }
    let all: BTreeSet<&String> = accepted.union(wanted).collect();
    let saved = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, serde_json::to_string(&all).unwrap_or_default()));
    if let Err(e) = saved {
        // The yes still counts now. The question comes again next time.
        tracing::warn!("cannot save the consent: {e}");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_new_service_asks_one_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bluemoon").join("consent.json");
        let google = BTreeSet::from(["Google".to_string()]);
        assert!(!is_given_in(&path, &google, |_| false));
        assert!(is_given_in(&path, &google, |who| who == "Google"));
        assert!(is_given_in(&path, &google, |_| panic!("asked again")));
        let two = BTreeSet::from(["Google".to_string(), "OpenAI".to_string()]);
        assert!(is_given_in(&path, &two, |who| who == "OpenAI"));
    }

    #[test]
    fn a_model_on_this_pc_needs_no_consent() {
        let mut cfg = BlueMoonConfig::default();
        cfg.model.planner = "ollama:gemma3".into();
        cfg.model.fallback_models = vec!["claude-code:haiku".into(), "gemini:x".into()];
        let names: Vec<String> = services(&cfg).into_iter().collect();
        assert_eq!(names, ["Anthropic", "Google"]);
        for (url, local) in [
            ("http://localhost:1234/v1", true),
            ("http://[::1]:1/v1", true),
            ("https://127.evil.example/v1", false),
            ("https://localhost@evil.example/v1", false),
            ("https://api.example.com/v1", false),
        ] {
            assert_eq!(is_on_this_pc(&host(url)), local, "{url}");
        }
    }

    #[test]
    fn the_address_decides_which_company_it_is() {
        let mut cfg = BlueMoonConfig::default();
        assert_eq!(
            service("openai:gpt-6-luna", &cfg).as_deref(),
            Some("OpenAI")
        );
        assert_eq!(service("gemini:x", &cfg).as_deref(), Some("Google"));
        let proxy = bluemoon_core::config::ProviderConfig {
            base_url: "https://proxy.example/v1".into(),
            ..Default::default()
        };
        cfg.providers.insert("openai".into(), proxy);
        assert_eq!(
            service("openai:gpt-6-luna", &cfg).as_deref(),
            Some("proxy.example")
        );
        assert_eq!(service("ollama:big-cloud", &cfg).as_deref(), Some("Ollama"));
        assert_eq!(service("ollama:gemma3", &cfg), None);
    }

    #[test]
    fn hidden_applications_are_found_by_a_part_of_the_name() {
        let hidden = ["KeePass".to_string(), " ".to_string()];
        assert!(is_hidden("keepassxc.exe", &hidden));
        assert!(!is_hidden("notepad.exe", &hidden));
    }
}
