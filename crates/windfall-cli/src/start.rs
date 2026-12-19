//! The zero-config start path: pick the friendliest usable model.
//!
//! A non-technical person should never have to understand provider strings.
//! If a local model is running, use it (free, private, no key). If the
//! configured cloud model has a key, respect that choice. Otherwise say so
//! plainly and still start the useful parts.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// What `windfall start` decided to use.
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
    if !configured.is_empty() && keyed {
        return Pick::Configured(configured.to_string());
    }
    match best_local(local_models) {
        Some(model) => Pick::Local(format!("ollama:{model}")),
        None if !configured.is_empty() => Pick::Configured(configured.to_string()),
        None => Pick::None,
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

/// Host and port from a provider base URL like `http://127.0.0.1:11434`.
fn host_port(base_url: &str) -> Option<String> {
    let rest = base_url.split("://").nth(1).unwrap_or(base_url);
    let authority = rest.split(['/', '?']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    let host = authority.split(':').next().unwrap_or(authority);
    let port = authority.split(':').nth(1).unwrap_or("80");
    Some(format!("{host}:{port}"))
}

/// Model names reported by a local Ollama server, or none if it is not
/// running. One short loopback request, no retries, never blocks a start.
pub fn ollama_models(base_url: &str) -> Vec<String> {
    let Some(addr) = host_port(base_url) else {
        return Vec::new();
    };
    let Ok(mut addrs) = addr.to_socket_addrs() else {
        return Vec::new();
    };
    let Some(sock) = addrs.next() else {
        return Vec::new();
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&sock, Duration::from_millis(300)) else {
        return Vec::new();
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let request = "GET /api/tags HTTP/1.0\r\nHost: 127.0.0.1\r\nAccept: application/json\r\n\r\n";
    if stream.write_all(request.as_bytes()).is_err() {
        return Vec::new();
    }
    let mut body = String::new();
    if stream.read_to_string(&mut body).is_err() {
        return Vec::new();
    }
    parse_tags(&body)
}

/// Pull `"name":"..."` values out of an `/api/tags` response.
pub fn parse_tags(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(pos) = rest.find("\"name\"") {
        rest = &rest[pos + 6..];
        let Some(colon) = rest.find(':') else { break };
        rest = &rest[colon + 1..];
        let Some(start) = rest.find('"') else { break };
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else { break };
        let name = &after[..end];
        if !name.is_empty() {
            out.push(name.to_string());
        }
        rest = &after[end..];
    }
    out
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
    use std::net::TcpListener;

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
    fn parses_the_tags_body() {
        let body = r#"{"models":[{"name":"gemma3:4b","model":"gemma3:4b"},{"name":"qwen3:8b"}]}"#;
        assert_eq!(parse_tags(body), local(&["gemma3:4b", "qwen3:8b"]));
        assert!(parse_tags("{}").is_empty());
    }

    #[test]
    fn parses_host_and_port() {
        assert_eq!(
            host_port("http://127.0.0.1:11434").as_deref(),
            Some("127.0.0.1:11434")
        );
        assert_eq!(
            host_port("http://localhost:8080/v1").as_deref(),
            Some("localhost:8080")
        );
        assert_eq!(
            host_port("https://example.com").as_deref(),
            Some("example.com:80")
        );
        assert_eq!(host_port(""), None);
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

    #[test]
    fn talks_to_a_loopback_tags_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf);
                let body = r#"{"models":[{"name":"gemma3:4b"}]}"#;
                let response = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(response.as_bytes());
            }
        });
        let models = ollama_models(&format!("http://{addr}"));
        assert_eq!(models, local(&["gemma3:4b"]));
    }

    #[test]
    fn a_closed_port_is_not_an_error() {
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        assert!(ollama_models(&format!("http://127.0.0.1:{port}")).is_empty());
        assert!(ollama_models("").is_empty());
    }
}
