//! ChatGPT plan / Codex CLI provider (`chatgpt:` / `codex:`).
//!
//! Mirrors Freefall's `chatgpt.py` natively on Windows: searches trusted user
//! and system install locations (never relative/CWD entries), runs `codex app-server`
//! with a stripped environment (zero API keys leaked), read-only sandbox,
//! shell/browser/computer-use disabled, and a single dynamic tool
//! `freefall_commands` returning Blue Moon DSL lines.

use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError, Role};
use base64::Engine as _;
use futures_util::stream;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc;
#[cfg(windows)]
use windows::Win32::Foundation::HANDLE;
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
};

pub const TOOL_NAME: &str = "freefall_commands";
pub const MAX_LINES_PER_CALL: usize = 24;
pub const MAX_LINE_CHARS: usize = 2000;

const DISABLE_FEATURES: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "apps",
    "plugins",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "in_app_browser",
    "image_generation",
    "view_image",
    "multi_agent",
    "multi_agent_v2",
    "memories",
    "hooks",
    "goals",
    "sleep_tool",
    "tool_suggest",
    "web_search_request",
    "web_search_cached",
    "standalone_web_search",
    "skill_mcp_dependency_install",
    "request_permissions_tool",
];

const ENV_KEEP: &[&str] = &[
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "TERM",
    "CODEX_HOME",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
    "all_proxy",
];

const ALLOWED_ITEMS: &[&str] = &[
    "userMessage",
    "agentMessage",
    "reasoning",
    "plan",
    "dynamicToolCall",
    "contextCompaction",
];

fn tool_spec() -> Value {
    json!({
        "type": "function",
        "name": TOOL_NAME,
        "description": "Hand Blue Moon the next DSL command lines to execute on Windows (click, type, press, done).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "lines": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "maxItems": MAX_LINES_PER_CALL,
                    "description": "Command lines in order, one command per string."
                }
            },
            "required": ["lines"],
            "additionalProperties": false
        }
    })
}

fn candidate_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(home) = dirs::home_dir() {
        out.push(home.join(".local").join("bin"));
        out.push(home.join(".cargo").join("bin"));
        out.push(home.join(".bun").join("bin"));
        out.push(home.join(".npm-global").join("bin"));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        out.push(PathBuf::from(appdata).join("npm"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let lp = PathBuf::from(local);
        out.push(lp.join("Programs").join("codex"));
        // The ChatGPT app for Windows brings its own copy.
        out.push(lp.join("OpenAI").join("Codex").join("bin"));
        out.push(lp.join("Microsoft").join("WinGet").join("Links"));
    }
    out
}

fn path_dirs(path_var: &str, cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::env::split_paths(path_var) {
        if !entry.is_absolute() {
            continue;
        }
        if let Some(c) = cwd {
            if entry == c {
                continue;
            }
        }
        out.push(entry);
    }
    out
}

fn codex_file_in_dir(dir: &Path) -> Option<PathBuf> {
    for name in ["codex.exe", "codex.cmd", "codex"] {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Locate the user's trusted Codex CLI without ever checking relative or CWD paths.
pub fn find_codex(explicit_bin: &str) -> Option<PathBuf> {
    let env_override = std::env::var("BLUEMOON_CODEX_BIN")
        .or_else(|_| std::env::var("FREEFALL_CODEX_BIN"))
        .unwrap_or_default();
    let explicit = if !explicit_bin.trim().is_empty() {
        explicit_bin.trim()
    } else {
        env_override.trim()
    };
    if !explicit.is_empty() {
        let p = PathBuf::from(explicit);
        if p.is_absolute() && p.is_file() {
            return Some(p);
        }
        return None;
    }

    let cwd = std::env::current_dir().ok();
    let mut seen = HashSet::new();
    let raw_path = std::env::var("PATH").unwrap_or_default();
    for dir in candidate_dirs()
        .into_iter()
        .chain(path_dirs(&raw_path, cwd.as_deref()))
    {
        if !seen.insert(dir.clone()) || !dir.is_dir() {
            continue;
        }
        if let Some(found) = codex_file_in_dir(&dir) {
            return Some(found);
        }
    }
    None
}

/// Construct a stripped environment for the Codex subprocess (no API keys leak).
pub fn child_env(codex: &Path, source_env: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = source_env
        .iter()
        .filter(|(k, _)| {
            ENV_KEEP.iter().any(|keep| keep.eq_ignore_ascii_case(k))
                || k.to_ascii_uppercase().starts_with("LC_")
        })
        .cloned()
        .collect();
    let cwd = std::env::current_dir().ok();
    let mut dirs_seen = Vec::new();
    if let Some(parent) = codex.parent() {
        if parent.is_absolute() && parent.is_dir() {
            dirs_seen.push(parent.to_path_buf());
        }
    }
    for d in candidate_dirs() {
        if d.is_dir() && !dirs_seen.contains(&d) {
            dirs_seen.push(d);
        }
    }
    if let Some((_, raw_path)) = source_env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
    {
        for d in path_dirs(raw_path, cwd.as_deref()) {
            if d.is_dir() && !dirs_seen.contains(&d) {
                dirs_seen.push(d);
            }
        }
    }
    if let Ok(joined) = std::env::join_paths(dirs_seen) {
        out.push(("PATH".into(), joined.to_string_lossy().into_owned()));
    }
    out
}

/// Classify `codex login status` into `"chatgpt" | "api-key" | "signed-out" | "unknown"`.
pub fn classify_login_status(stdout: &str, stderr: &str, ok: bool) -> &'static str {
    let text = format!("{stdout}\n{stderr}").to_ascii_lowercase();
    if text.contains("not logged in") || text.contains("logged out") {
        "signed-out"
    } else if text.contains("chatgpt") {
        "chatgpt"
    } else if text.contains("api key") || text.contains("api-key") {
        "api-key"
    } else if ok && text.contains("logged in") {
        "chatgpt"
    } else {
        "unknown"
    }
}

/// Check Codex login state without printing sensitive output.
pub fn login_status(codex: &Path) -> &'static str {
    let env_vec: Vec<(String, String)> = std::env::vars().collect();
    let trimmed = child_env(codex, &env_vec);
    let mut cmd = Command::new(codex);
    cmd.args(["login", "status"])
        .env_clear()
        .envs(trimmed)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match cmd.output() {
        Ok(out) => classify_login_status(
            &String::from_utf8_lossy(&out.stdout),
            &String::from_utf8_lossy(&out.stderr),
            out.status.success(),
        ),
        Err(_) => "unknown",
    }
}

/// The CLI and all processes that it starts. The "codex.cmd" of npm is cmd.exe
/// with node below it, and a kill of cmd.exe alone leaves node at work.
struct Tree {
    child: Child,
    /// The job object that holds the child and its children.
    #[cfg(windows)]
    job: Option<OwnedHandle>,
}

impl Tree {
    fn new(child: Child) -> Self {
        Self {
            #[cfg(windows)]
            job: job_of(&child),
            child,
        }
    }

    fn kill(&mut self) {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            // SAFETY: the handle is a job object that this value owns.
            let _ = unsafe { TerminateJobObject(HANDLE(job.as_raw_handle()), 1) };
        }
        let _ = self.child.kill();
    }
}

/// A new job object with this process in it. Its later children join it.
#[cfg(windows)]
fn job_of(child: &Child) -> Option<OwnedHandle> {
    // SAFETY: no name and no security attributes. The new handle has one owner.
    let job = unsafe { CreateJobObjectW(None, None) }.ok()?;
    // SAFETY: `job` is open, and nothing else closes it.
    let job = unsafe { OwnedHandle::from_raw_handle(job.0) };
    // SAFETY: both handles are open for the whole call.
    let added = unsafe {
        AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))
    };
    added.ok().map(|()| job)
}

/// The CLI process of one turn. It dies with the turn, and at once when nobody
/// reads the answer: a stopped task must not leave it at work.
struct Cli(Arc<Mutex<Tree>>);

impl Cli {
    fn new(child: Child, is_gone: impl Fn() -> bool + Send + 'static) -> Self {
        let child = Arc::new(Mutex::new(Tree::new(child)));
        let watched = Arc::downgrade(&child);
        std::thread::spawn(move || {
            while let Some(child) = watched.upgrade() {
                if is_gone() {
                    // The read of its answer then ends.
                    child.lock().unwrap_or_else(PoisonError::into_inner).kill();
                    break;
                }
                drop(child);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        Self(child)
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let mut tree = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        tree.kill();
        let _ = tree.child.wait();
    }
}

/// Provider running turns via the user's authenticated Codex CLI (`app-server`).
pub struct ChatGptCodexProvider {
    name: String,
    model: String,
    codex_bin: PathBuf,
    effort: String,
}

impl ChatGptCodexProvider {
    pub fn new(model: &str, explicit_bin: &str, effort: &str) -> Result<Self, ProviderError> {
        let bin = find_codex(explicit_bin).ok_or_else(|| {
            ProviderError::Protocol(
                "trusted Codex CLI not found; install Codex CLI, run `codex login`, or set model.codex_bin"
                    .into(),
            )
        })?;
        let clean_model = model.trim().to_string();
        let name = if clean_model.is_empty() {
            "chatgpt:default".to_string()
        } else {
            format!("chatgpt:{clean_model}")
        };
        Ok(Self {
            name,
            model: clean_model,
            codex_bin: bin,
            effort: effort.to_string(),
        })
    }

    fn run_turn_blocking(
        &self,
        req: &ChatRequest,
        is_gone: impl Fn() -> bool + Send + 'static,
    ) -> Result<Vec<String>, ProviderError> {
        let empty_dir =
            std::env::temp_dir().join(format!("bluemoon-codex-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&empty_dir).map_err(|e| ProviderError::Transport(e.to_string()))?;
        let _cleanup = TempDirGuard(empty_dir.clone());

        let env_vec: Vec<(String, String)> = std::env::vars().collect();
        let trimmed = child_env(&self.codex_bin, &env_vec);
        let mut cmd = Command::new(&self.codex_bin);
        cmd.arg("app-server");
        for feat in DISABLE_FEATURES {
            cmd.arg("--disable").arg(feat);
        }
        cmd.env_clear()
            .envs(trimmed)
            .current_dir(&empty_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd
            .spawn()
            .map_err(|e| ProviderError::Transport(format!("failed to start codex: {e}")))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| ProviderError::Transport("codex stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ProviderError::Transport("codex stdout unavailable".into()))?;
        let _cli = Cli::new(child, is_gone);

        let system_text: String = req
            .messages
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let user_text: String = req
            .messages
            .iter()
            .filter(|m| m.role != Role::System)
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");

        fn send_json(
            stdin: &mut std::process::ChildStdin,
            msg: &Value,
        ) -> Result<(), ProviderError> {
            writeln!(stdin, "{msg}")
                .and_then(|_| stdin.flush())
                .map_err(|e| ProviderError::Transport(e.to_string()))
        }

        let mut req_id = 1u64;
        let init_id = req_id;
        req_id += 1;
        send_json(
            &mut stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": init_id,
                "method": "initialize",
                "params": {
                    "clientInfo": { "name": "bluemoon", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "experimentalApi": true }
                }
            }),
        )?;

        let mut thread_req_id = 0u64;
        let mut turn_req_id = 0u64;
        let mut collected_lines = Vec::new();
        let mut reader = BufReader::new(stdout);
        let mut line_buf = String::new();

        while reader
            .read_line(&mut line_buf)
            .map_err(|e| ProviderError::Transport(e.to_string()))?
            > 0
        {
            let trimmed_line = line_buf.trim().to_string();
            line_buf.clear();
            if trimmed_line.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(&trimmed_line) else {
                continue;
            };
            if let Some(id) = v.get("id").and_then(Value::as_u64) {
                if let Some(err) = v.get("error") {
                    return Err(ProviderError::Protocol(format!("codex error: {err}")));
                }
                if id == init_id {
                    let _ = send_json(
                        &mut stdin,
                        &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                    );
                    let mut thread_params = json!({
                        "sandbox": "read-only",
                        "approvalPolicy": "never",
                        "ephemeral": true,
                        "cwd": empty_dir.to_string_lossy(),
                        "developerInstructions": format!(
                            "You are running inside Blue Moon through the Codex CLI. Deliver commands via tool `{TOOL_NAME}` only.\n\n{system_text}"
                        ),
                        "dynamicTools": [tool_spec()],
                    });
                    if !self.model.is_empty() {
                        thread_params["model"] = json!(self.model);
                    }
                    thread_req_id = req_id;
                    req_id += 1;
                    send_json(
                        &mut stdin,
                        &json!({ "jsonrpc": "2.0", "id": thread_req_id, "method": "thread/start", "params": thread_params }),
                    )?;
                } else if id == thread_req_id {
                    let thread_id = v["result"]["thread"]["id"]
                        .as_str()
                        .or_else(|| v["result"]["threadId"].as_str())
                        .unwrap_or("")
                        .to_string();
                    if thread_id.is_empty() {
                        return Err(ProviderError::Protocol(
                            "codex thread/start returned no thread id".into(),
                        ));
                    }
                    let mut input_items = vec![json!({ "type": "text", "text": user_text })];
                    for img in &req.images {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&img.jpeg);
                        input_items.push(json!({
                            "type": "image",
                            "url": format!("data:image/jpeg;base64,{b64}")
                        }));
                    }
                    let mut turn_params = json!({
                        "threadId": thread_id,
                        "input": input_items,
                    });
                    if !self.effort.is_empty() {
                        turn_params["effort"] = json!(self.effort);
                    }
                    turn_req_id = req_id;
                    req_id += 1;
                    send_json(
                        &mut stdin,
                        &json!({ "jsonrpc": "2.0", "id": turn_req_id, "method": "turn/start", "params": turn_params }),
                    )?;
                } else if id != turn_req_id {
                    // Server-initiated RPC request (tool call or disallowed approval).
                    if v.get("method").and_then(Value::as_str) == Some("item/tool/call") {
                        let params = &v["params"];
                        if params["tool"].as_str() == Some(TOOL_NAME) {
                            if let Some(lines) = params["arguments"]["lines"].as_array() {
                                for item in lines.iter().take(MAX_LINES_PER_CALL) {
                                    if let Some(s) = item.as_str() {
                                        let bounded: String =
                                            s.chars().take(MAX_LINE_CHARS).collect();
                                        collected_lines.push(bounded);
                                    }
                                }
                            }
                            let _ = send_json(
                                &mut stdin,
                                &json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": { "success": true, "contentItems": [{ "type": "inputText", "text": "accepted" }] }
                                }),
                            );
                        } else {
                            return Err(ProviderError::Protocol(
                                "codex called disallowed tool".into(),
                            ));
                        }
                    } else {
                        return Err(ProviderError::Protocol(
                            "codex requested disallowed approval/action".into(),
                        ));
                    }
                }
                continue;
            }

            let method = v.get("method").and_then(Value::as_str).unwrap_or("");
            if method == "item/started" || method == "item/completed" {
                if let Some(kind) = v["params"]["item"]["type"].as_str() {
                    if !ALLOWED_ITEMS.contains(&kind) {
                        return Err(ProviderError::Protocol(format!(
                            "codex used forbidden item type {kind}"
                        )));
                    }
                }
            } else if method == "turn/completed" {
                break;
            }
        }
        Ok(collected_lines)
    }
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl ModelProvider for ChatGptCodexProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn stream<'a>(&'a self, request: ChatRequest) -> ItemStream<'a, Result<String, ProviderError>> {
        let (tx, rx) = mpsc::channel::<Result<String, ProviderError>>(32);
        let name = self.name.clone();
        let model = self.model.clone();
        let codex_bin = self.codex_bin.clone();
        let effort = self.effort.clone();
        // Weak: the watch must not keep the answer open after the turn.
        let reader = tx.downgrade();
        let is_gone = move || reader.upgrade().is_some_and(|tx| tx.is_closed());
        tokio::task::spawn_blocking(move || {
            let p = ChatGptCodexProvider {
                name,
                model,
                codex_bin,
                effort,
            };
            match p.run_turn_blocking(&request, is_gone) {
                Ok(lines) => {
                    for line in lines {
                        if tx.blocking_send(Ok(format!("{line}\n"))).is_err() {
                            return;
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                }
            }
        });
        Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_env_strips_api_keys_and_relative_paths() {
        let codex = PathBuf::from(r"C:\Users\dev\.local\bin\codex.exe");
        let env = vec![
            ("OPENAI_API_KEY".into(), "sk-secret".into()),
            ("ANTHROPIC_API_KEY".into(), "sk-ant-secret".into()),
            ("USERPROFILE".into(), r"C:\Users\dev".into()),
            ("PATH".into(), r".;relative\bin;C:\Windows\System32".into()),
        ];
        let cleaned = child_env(&codex, &env);
        assert!(!cleaned.iter().any(|(k, _)| k.contains("API_KEY")));
        assert!(cleaned.iter().any(|(k, _)| k == "USERPROFILE"));
        if let Some((_, p)) = cleaned.iter().find(|(k, _)| k == "PATH") {
            for entry in std::env::split_paths(p) {
                assert!(entry.is_absolute(), "relative PATH leaked: {entry:?}");
            }
        }
    }

    /// `cmd.exe` stands for a CLI that gives no answer: it waits at its prompt.
    #[cfg(windows)]
    #[test]
    fn a_dropped_answer_kills_the_cli() {
        use futures_util::StreamExt;
        let provider = ChatGptCodexProvider {
            name: "chatgpt:fake".into(),
            model: String::new(),
            codex_bin: PathBuf::from(std::env::var_os("ComSpec").unwrap()),
            effort: String::new(),
        };
        let (done, over) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let mut answer = provider.stream(ChatRequest {
                    messages: Vec::new(),
                    images: Vec::new(),
                    max_tokens: 1,
                });
                let wait = std::time::Duration::from_millis(300);
                assert!(tokio::time::timeout(wait, answer.next()).await.is_err());
            });
            // This waits for the thread that reads the CLI.
            drop(runtime);
            let _ = done.send(());
        });
        assert!(over.recv_timeout(std::time::Duration::from_secs(2)).is_ok());
    }

    /// npm installs `codex.cmd`: cmd.exe starts node, and node holds the pipe.
    #[cfg(windows)]
    #[test]
    fn a_dropped_answer_kills_what_the_cli_started() {
        use futures_util::StreamExt;
        let dir = std::env::temp_dir().join(format!("bluemoon-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("codex.cmd");
        let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/PING.EXE");
        std::fs::write(
            &script,
            format!("@\"{}\" -n 31 127.0.0.1\r\n", ping.display()),
        )
        .unwrap();
        let provider = ChatGptCodexProvider {
            name: "chatgpt:fake".into(),
            model: String::new(),
            codex_bin: script,
            effort: String::new(),
        };
        let (done, over) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let mut answer = provider.stream(ChatRequest {
                    messages: Vec::new(),
                    images: Vec::new(),
                    max_tokens: 1,
                });
                let wait = std::time::Duration::from_millis(700);
                assert!(tokio::time::timeout(wait, answer.next()).await.is_err());
            });
            // This waits for the thread that reads the pipe.
            drop(runtime);
            let _ = done.send(());
        });
        let ended = over.recv_timeout(std::time::Duration::from_secs(3)).is_ok();
        let _ = std::fs::remove_dir_all(dir);
        assert!(ended);
    }

    #[test]
    fn find_codex_rejects_relative_explicit_path() {
        assert!(find_codex("codex.exe").is_none());
        assert!(find_codex(r".\codex.exe").is_none());
    }

    #[test]
    fn login_status_classification_matches_freefall() {
        assert_eq!(
            classify_login_status("Logged in using ChatGPT", "", true),
            "chatgpt"
        );
        assert_eq!(classify_login_status("Using API key", "", true), "api-key");
        assert_eq!(
            classify_login_status("Not logged in", "", false),
            "signed-out"
        );
    }
}
