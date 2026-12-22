//! Universal AI app connectivity & local/cloud model discovery.
//!
//! Connects Blue Moon as a native MCP desktop tool server into installed AI
//! desktop apps and coding agents (Claude Desktop, Claude Code, Cursor,
//! Windsurf, Antigravity, Gemini CLI, VS Code, OpenCode) without overwriting
//! their existing servers, and probes loopback AI runtimes + configured BYOM keys.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiClientInfo {
    pub id: String,
    pub display_name: String,
    pub config_path: String,
    pub detected: bool,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalServerInfo {
    pub id: String,
    pub display_name: String,
    pub base_url: String,
    pub running: bool,
    pub example_spec: String,
}

/// One model a running local AI server offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalModelInfo {
    pub server_id: String,
    pub server_name: String,
    pub base_url: String,
    pub model: String,
    /// Ready-to-use provider spec, e.g. `ollama:gemma3:4b`.
    pub spec: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudProviderInfo {
    pub id: String,
    pub key_env: String,
    pub configured: bool,
    pub example_spec: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectOutcome {
    pub client: String,
    pub config_path: String,
    pub changed: bool,
    pub dry_run: bool,
    pub message: String,
}

struct ClientSpec {
    id: &'static str,
    display_name: &'static str,
    root_key: &'static str,
    opencode_format: bool,
    config_path: Option<PathBuf>,
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

fn roaming_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(dirs::config_dir)
}

fn client_specs() -> Vec<ClientSpec> {
    let home = home_dir();
    let appdata = roaming_dir();
    vec![
        ClientSpec {
            id: "claude-desktop",
            display_name: "Claude Desktop",
            root_key: "mcpServers",
            opencode_format: false,
            config_path: appdata
                .as_ref()
                .map(|d| d.join("Claude").join("claude_desktop_config.json")),
        },
        ClientSpec {
            id: "claude-code",
            display_name: "Claude Code",
            root_key: "mcpServers",
            opencode_format: false,
            config_path: home.as_ref().map(|h| h.join(".claude.json")),
        },
        ClientSpec {
            id: "cursor",
            display_name: "Cursor",
            root_key: "mcpServers",
            opencode_format: false,
            config_path: home.as_ref().map(|h| h.join(".cursor").join("mcp.json")),
        },
        ClientSpec {
            id: "windsurf",
            display_name: "Windsurf",
            root_key: "mcpServers",
            opencode_format: false,
            config_path: home
                .as_ref()
                .map(|h| h.join(".codeium").join("windsurf").join("mcp_config.json")),
        },
        ClientSpec {
            id: "antigravity",
            display_name: "Antigravity",
            root_key: "mcpServers",
            opencode_format: false,
            config_path: home.as_ref().map(|h| {
                h.join(".gemini")
                    .join("antigravity")
                    .join("mcp_config.json")
            }),
        },
        ClientSpec {
            id: "gemini-cli",
            display_name: "Gemini CLI",
            root_key: "mcpServers",
            opencode_format: false,
            config_path: home
                .as_ref()
                .map(|h| h.join(".gemini").join("settings.json")),
        },
        ClientSpec {
            id: "vscode",
            display_name: "VS Code",
            root_key: "servers",
            opencode_format: false,
            config_path: appdata
                .as_ref()
                .map(|d| d.join("Code").join("User").join("mcp.json")),
        },
        ClientSpec {
            id: "opencode",
            display_name: "OpenCode",
            root_key: "mcp",
            opencode_format: true,
            config_path: home
                .as_ref()
                .map(|h| h.join(".config").join("opencode").join("opencode.json")),
        },
    ]
}

fn entry_is_connected(path: &Path, root_key: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    v.get(root_key)
        .and_then(Value::as_object)
        .is_some_and(|m| m.contains_key("bluemoon"))
}

/// Inspect installed AI apps on this machine and whether Blue Moon is registered.
pub fn detect_clients() -> Vec<AiClientInfo> {
    client_specs()
        .into_iter()
        .map(|spec| {
            let Some(path) = spec.config_path else {
                return AiClientInfo {
                    id: spec.id.into(),
                    display_name: spec.display_name.into(),
                    config_path: String::new(),
                    detected: false,
                    connected: false,
                };
            };
            let parent_exists = path.parent().is_some_and(|p| p.exists());
            let file_exists = path.is_file();
            let detected = file_exists || (parent_exists && spec.id != "claude-code");
            let connected = entry_is_connected(&path, spec.root_key);
            AiClientInfo {
                id: spec.id.into(),
                display_name: spec.display_name.into(),
                config_path: path.display().to_string(),
                detected,
                connected,
            }
        })
        .collect()
}

/// Insert `"bluemoon"` into a client JSON config while preserving all existing entries.
pub fn connect_client_at(
    client_id: &str,
    path: &Path,
    root_key: &str,
    opencode_format: bool,
    bluemoon_exe: &Path,
    dry_run: bool,
) -> Result<ConnectOutcome, String> {
    let mut root: Value = if path.is_file() {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text)
                .map_err(|e| format!("invalid JSON in {}: {e}", path.display()))?
        }
    } else {
        json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| format!("top-level JSON in {} must be an object", path.display()))?;
    let exe_str = bluemoon_exe.to_string_lossy().into_owned();
    let entry = if opencode_format {
        json!({
            "type": "local",
            "command": [exe_str, "mcp"]
        })
    } else {
        json!({
            "command": exe_str,
            "args": ["mcp"]
        })
    };

    let servers_val = obj.entry(root_key.to_string()).or_insert_with(|| json!({}));
    let servers = servers_val
        .as_object_mut()
        .ok_or_else(|| format!("{} -> {:?} must be a JSON object", path.display(), root_key))?;
    let already_same = servers.get("bluemoon") == Some(&entry);
    if !already_same {
        servers.insert("bluemoon".to_string(), entry);
    }

    if dry_run || already_same {
        return Ok(ConnectOutcome {
            client: client_id.into(),
            config_path: path.display().to_string(),
            changed: !already_same,
            dry_run,
            message: if already_same {
                "already connected".into()
            } else {
                "would add bluemoon MCP entry".into()
            },
        });
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let rendered =
        serde_json::to_string_pretty(&root).map_err(|e| format!("serialize JSON: {e}"))? + "\n";
    let tmp = path.with_extension("bluemoon.tmp");
    std::fs::write(&tmp, rendered.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;

    Ok(ConnectOutcome {
        client: client_id.into(),
        config_path: path.display().to_string(),
        changed: true,
        dry_run: false,
        message: "connected".into(),
    })
}

/// Register Blue Moon MCP inside one named AI client.
pub fn connect_client(
    client_id: &str,
    bluemoon_exe: &Path,
    dry_run: bool,
) -> Result<ConnectOutcome, String> {
    let spec = client_specs()
        .into_iter()
        .find(|s| s.id == client_id)
        .ok_or_else(|| format!("unknown AI client {client_id:?}"))?;
    let path = spec
        .config_path
        .ok_or_else(|| format!("no config directory known for {client_id}"))?;
    connect_client_at(
        spec.id,
        &path,
        spec.root_key,
        spec.opencode_format,
        bluemoon_exe,
        dry_run,
    )
}

/// Register Blue Moon MCP across every detected AI client on this PC.
pub fn connect_detected_clients(
    bluemoon_exe: &Path,
    dry_run: bool,
) -> Vec<Result<ConnectOutcome, String>> {
    detect_clients()
        .into_iter()
        .filter(|c| c.detected)
        .map(|c| connect_client(&c.id, bluemoon_exe, dry_run))
        .collect()
}

pub(crate) fn tcp_open(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
}

/// The local AI runtimes Blue Moon knows how to find:
/// id, display name, port, OpenAI-style base URL, example spec.
const LOCAL_SERVERS: [(&str, &str, u16, &str, &str); 9] = [
    (
        "ollama",
        "Ollama",
        11434,
        "http://127.0.0.1:11434/v1",
        "ollama:qwen2.5-vl",
    ),
    (
        "lmstudio",
        "LM Studio",
        1234,
        "http://127.0.0.1:1234/v1",
        "lmstudio:local-model",
    ),
    (
        "jan",
        "Jan",
        1337,
        "http://127.0.0.1:1337/v1",
        "jan:local-model",
    ),
    (
        "llama-cpp",
        "llama.cpp server",
        8080,
        "http://127.0.0.1:8080/v1",
        "llama-cpp:local-model",
    ),
    (
        "vllm",
        "vLLM",
        8000,
        "http://127.0.0.1:8000/v1",
        "vllm:local-model",
    ),
    (
        "koboldcpp",
        "KoboldCpp",
        5001,
        "http://127.0.0.1:5001/v1",
        "koboldcpp:local-model",
    ),
    (
        "gpt4all",
        "GPT4All",
        4891,
        "http://127.0.0.1:4891/v1",
        "gpt4all:local-model",
    ),
    (
        "foundry-local",
        "Microsoft Foundry Local",
        5272,
        "http://127.0.0.1:5272/v1",
        "foundry-local:phi-4",
    ),
    (
        "anythingllm",
        "AnythingLLM",
        3001,
        "http://127.0.0.1:3001/api/v1/openai",
        "anythingllm:workspace",
    ),
];

/// Probe well-known local AI inference servers on loopback in parallel.
pub fn discover_local_servers() -> Vec<LocalServerInfo> {
    let handles: Vec<_> = LOCAL_SERVERS
        .into_iter()
        .map(|(id, name, port, url, spec)| {
            std::thread::spawn(move || LocalServerInfo {
                id: id.into(),
                display_name: name.into(),
                base_url: url.into(),
                running: tcp_open(port),
                example_spec: spec.into(),
            })
        })
        .collect();
    handles.into_iter().filter_map(|h| h.join().ok()).collect()
}

/// Every model the running local AI servers report, probed in parallel.
/// One short loopback request per server, no retries.
pub fn list_local_models() -> Vec<LocalModelInfo> {
    let handles: Vec<_> = LOCAL_SERVERS
        .into_iter()
        .filter(|(_, _, port, _, _)| tcp_open(*port))
        .map(|(id, name, _port, url, _spec)| {
            std::thread::spawn(move || {
                let models = if id == "ollama" {
                    models_at(url, "/api/tags", "name")
                } else {
                    models_at(url, "/v1/models", "id")
                };
                models
                    .into_iter()
                    .map(|model| LocalModelInfo {
                        server_id: id.into(),
                        server_name: name.into(),
                        base_url: url.into(),
                        spec: format!("{id}:{model}"),
                        model,
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    handles
        .into_iter()
        .filter_map(|h| h.join().ok())
        .flatten()
        .collect()
}

/// GET `path` from a loopback HTTP server and pull `"<key>":"..."` values.
pub fn models_at(base_url: &str, path: &str, key: &str) -> Vec<String> {
    match http_get(base_url, path) {
        Some(body) => parse_json_names(&body, key),
        None => Vec::new(),
    }
}

/// Pull `"<key>":"..."` values out of a JSON body (no serde needed for this).
pub fn parse_json_names(body: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(pos) = rest.find(&needle) {
        rest = &rest[pos + needle.len()..];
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

/// One GET against a loopback HTTP server, returning the whole body.
fn http_get(base_url: &str, path: &str) -> Option<String> {
    use std::io::{Read, Write};
    use std::net::ToSocketAddrs;

    let rest = base_url.split("://").nth(1).unwrap_or(base_url);
    let authority = rest.split(['/', '?']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    let addr = authority.to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(1200)))
        .ok()?;
    // One write: `write!` sends small pieces, and a quick server closes the
    // connection before it reads the last one.
    let request =
        format!("GET {path} HTTP/1.0\r\nHost: {authority}\r\nAccept: application/json\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    // Read until the server closes. A slow server that keeps the socket open
    // must not throw away the bytes that already arrived when the timeout hits.
    let mut body = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    String::from_utf8(body).ok()
}

/// Check which BYOM cloud providers have a key in the environment or Credential Manager.
/// Never returns key values.
pub fn discover_cloud_providers() -> Vec<CloudProviderInfo> {
    let presets = [
        ("openai", "OPENAI_API_KEY", "openai:gpt-4o"),
        (
            "anthropic",
            "ANTHROPIC_API_KEY",
            "anthropic:claude-sonnet-4-20250514",
        ),
        ("gemini", "GEMINI_API_KEY", "gemini:gemini-2.5-flash"),
        (
            "openrouter",
            "OPENROUTER_API_KEY",
            "openrouter:anthropic/claude-sonnet-4.6",
        ),
        ("groq", "GROQ_API_KEY", "groq:llama-3.3-70b-versatile"),
        ("deepseek", "DEEPSEEK_API_KEY", "deepseek:deepseek-chat"),
        ("xai", "XAI_API_KEY", "xai:grok-3"),
        ("qwen", "DASHSCOPE_API_KEY", "qwen:qwen-vl-max"),
        ("vercel", "AI_GATEWAY_API_KEY", "vercel:openai/gpt-4o"),
    ];
    presets
        .into_iter()
        .map(|(id, key_env, example_spec)| {
            let env_set = std::env::var(key_env).is_ok_and(|v| !v.trim().is_empty());
            let vault_set = crate::secrets::get_key(id).ok().flatten().is_some();
            CloudProviderInfo {
                id: id.into(),
                key_env: key_env.into(),
                configured: env_set || vault_set,
                example_spec: example_spec.into(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_preserves_existing_servers_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude_desktop_config.json");
        std::fs::write(
            &path,
            r#"{"mcpServers":{"other":{"command":"other.exe"}},"theme":"dark"}"#,
        )
        .unwrap();
        let exe = Path::new("C:\\Program Files\\Blue Moon\\bluemoon.exe");

        let dry =
            connect_client_at("claude-desktop", &path, "mcpServers", false, exe, true).unwrap();
        assert!(dry.changed);
        assert!(dry.dry_run);
        assert!(!entry_is_connected(&path, "mcpServers"));

        let first =
            connect_client_at("claude-desktop", &path, "mcpServers", false, exe, false).unwrap();
        assert!(first.changed);
        assert!(entry_is_connected(&path, "mcpServers"));

        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["theme"], "dark");
        assert_eq!(saved["mcpServers"]["other"]["command"], "other.exe");
        assert_eq!(saved["mcpServers"]["bluemoon"]["args"][0], "mcp");

        let second =
            connect_client_at("claude-desktop", &path, "mcpServers", false, exe, false).unwrap();
        assert!(!second.changed);
    }

    #[test]
    fn connect_supports_opencode_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        let exe = Path::new("bluemoon.exe");
        let res = connect_client_at("opencode", &path, "mcp", true, exe, false).unwrap();
        assert!(res.changed);
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["mcp"]["bluemoon"]["type"], "local");
        assert_eq!(saved["mcp"]["bluemoon"]["command"][1], "mcp");
    }

    #[test]
    fn tcp_probe_detects_live_loopback_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(tcp_open(port));
    }

    #[test]
    fn discover_local_and_cloud_lists_populate() {
        let locals = discover_local_servers();
        assert!(locals.iter().any(|s| s.id == "ollama"));
        assert!(locals.iter().any(|s| s.id == "foundry-local"));
        let clouds = discover_cloud_providers();
        assert!(clouds.iter().any(|c| c.id == "openai"));
    }

    #[test]
    fn parses_model_names_from_json() {
        let tags = r#"{"models":[{"name":"gemma3:4b"},{"name":"qwen3:8b"}]}"#;
        assert_eq!(
            parse_json_names(tags, "name"),
            vec!["gemma3:4b".to_string(), "qwen3:8b".to_string()]
        );
        let openai = r#"{"object":"list","data":[{"id":"qwen2.5-vl-7b"},{"id":"llama-3.2-3b"}]}"#;
        assert_eq!(
            parse_json_names(openai, "id"),
            vec!["qwen2.5-vl-7b".to_string(), "llama-3.2-3b".to_string()]
        );
        assert!(parse_json_names("{}", "name").is_empty());
        assert!(parse_json_names("", "id").is_empty());
    }

    #[test]
    fn models_at_reads_a_loopback_server() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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
        let models = models_at(&format!("http://{addr}"), "/api/tags", "name");
        assert_eq!(models, vec!["gemma3:4b".to_string()]);
        // A dead port is an empty list, never an error or a hang.
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        assert!(models_at(&format!("http://127.0.0.1:{dead}"), "/v1/models", "id").is_empty());
        assert!(models_at("", "/v1/models", "id").is_empty());
    }
}
