//! "Connect your AI": sign in, paste a key, or give the address of a server.
//!
//! A sign-in always runs in the program of the company that owns the account.
//! Blue Moon starts that program and asks it for its state. It never sees a
//! password. Keys go to the Windows Credential Manager and are never sent back
//! to the page.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_core::secrets;
use bluemoon_llm::{ChatRequest, Message, Role};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::Value;

/// A service with its own sign-in program.
#[derive(Debug, Clone, Copy)]
struct SignIn {
    id: &'static str,
    name: &'static str,
    logo: &'static str,
    /// The model that Blue Moon uses after the sign-in.
    spec: &'static str,
    /// Arguments that open the sign-in of the program.
    args: &'static [&'static str],
    get: &'static str,
    note: &'static str,
}

const SIGN_INS: &[SignIn] = &[
    SignIn {
        id: "chatgpt",
        name: "ChatGPT",
        logo: "openai",
        spec: "chatgpt",
        args: &["login"],
        get: "https://developers.openai.com/codex/cli",
        note: "Uses your ChatGPT plan through Codex, the program of OpenAI.",
    },
    SignIn {
        id: "claude",
        name: "Claude",
        logo: "claude",
        spec: "claude-code:haiku",
        args: &["auth", "login"],
        get: "https://claude.com/claude-code",
        note: "Uses your Claude plan through Claude Code, the program of Anthropic.",
    },
    SignIn {
        id: "hermes",
        name: "Hermes",
        logo: "hermesagent",
        spec: "hermes:default",
        args: &["auth", "add", "nous", "--type", "oauth"],
        get: "https://hermes-agent.nousresearch.com",
        note: "Uses your Nous account through the local bridge of Hermes.",
    },
];

/// A service that gives keys.
#[derive(Debug, Clone, Copy)]
struct KeyService {
    id: &'static str,
    name: &'static str,
    logo: &'static str,
    get: &'static str,
}

const KEYS: &[KeyService] = &[
    KeyService {
        id: "opencode",
        name: "OpenCode Zen",
        logo: "opencode",
        get: "https://opencode.ai/auth",
    },
    KeyService {
        id: "gemini",
        name: "Google Gemini",
        logo: "gemini",
        get: "https://aistudio.google.com/apikey",
    },
    KeyService {
        id: "openrouter",
        name: "OpenRouter",
        logo: "openrouter",
        get: "https://openrouter.ai/settings/keys",
    },
    KeyService {
        id: "openai",
        name: "OpenAI",
        logo: "openai",
        get: "https://platform.openai.com/api-keys",
    },
    KeyService {
        id: "anthropic",
        name: "Anthropic",
        logo: "anthropic",
        get: "https://platform.claude.com/settings/keys",
    },
    KeyService {
        id: "groq",
        name: "Groq",
        logo: "groq",
        get: "https://console.groq.com/keys",
    },
    KeyService {
        id: "deepseek",
        name: "DeepSeek",
        logo: "deepseek",
        get: "https://platform.deepseek.com/api_keys",
    },
    KeyService {
        id: "xai",
        name: "xAI Grok",
        logo: "xai",
        get: "https://console.x.ai",
    },
];

/// The start of the name of a server that the user typed in. The address
/// follows, so a key belongs to one address and never goes to another one.
const OWN: &str = "own-";
const HERMES_BRIDGE: &str = "http://127.0.0.1:8645/v1";
/// Small, quick models first: the voice loop needs a fast answer.
const QUICK_FIRST: &[&str] = &[
    "flash-lite",
    "luna",
    "haiku",
    "nano",
    "mini",
    "flash",
    "fast",
];
const NOT_CHAT: &[&str] = &[
    "embed",
    "image",
    "video",
    "audio",
    "tts",
    "whisper",
    "live",
    "realtime",
    "moderation",
    "guard",
    "imagen",
    "veo",
    "banana",
    "decision",
    "transcribe",
    "search",
    "codex",
];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Account {
    pub id: &'static str,
    pub name: &'static str,
    pub logo: &'static str,
    pub get: &'static str,
    pub note: &'static str,
    pub installed: bool,
    pub ready: bool,
    /// The user pasted a key, so the page can remove it.
    pub stored: bool,
    /// Why the program does not work, when it does not.
    pub problem: Option<String>,
    pub spec: String,
}

/// A program on the PATH. Relative folders are skipped, so a file in the
/// present folder cannot take the place of the real program.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .flat_map(|d| ["exe", "cmd"].map(|ext| d.join(format!("{name}.{ext}"))))
        .find(|p| p.is_file())
}

fn program(id: &str, cfg: &BlueMoonConfig) -> Option<PathBuf> {
    match id {
        "chatgpt" => bluemoon_llm::chatgpt::find_codex(&cfg.model.codex_bin),
        "claude" => bluemoon_llm::claude_code::find_claude(),
        "hermes" => on_path("hermes"),
        _ => None,
    }
}

/// Run a program without a window and read its answer.
fn quiet(program: &PathBuf, args: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let out = command.output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn is_signed_in(id: &str, program: &PathBuf) -> bool {
    match id {
        "chatgpt" => matches!(
            bluemoon_llm::chatgpt::login_status(program),
            "chatgpt" | "api-key"
        ),
        "claude" => quiet(program, &["auth", "status"]).is_some_and(|t| claude_says_yes(&t)),
        "hermes" => quiet(program, &["proxy", "status"]).is_some_and(|t| hermes_says_yes(&t)),
        _ => false,
    }
}

/// Codex refuses all work when its own settings file has an error.
fn codex_problem(program: &PathBuf) -> Option<String> {
    let mut command = Command::new(program);
    command.args(["login", "status"]).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let out = command.output().ok()?;
    codex_settings_error(&String::from_utf8_lossy(&out.stderr))
}

fn codex_settings_error(text: &str) -> Option<String> {
    let place = text
        .lines()
        .find_map(|l| l.split_once("Error loading configuration: "))?
        .1;
    let line = place
        .split(".toml:")
        .nth(1)
        .and_then(|r| r.split(':').next())
        .unwrap_or("?");
    Some(format!(
        "Codex cannot read its settings file. Correct line {line} of .codex\\config.toml, or update Codex."
    ))
}

fn claude_says_yes(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("loggedIn")?.as_bool())
        .unwrap_or(false)
}

fn hermes_says_yes(text: &str) -> bool {
    text.lines()
        .any(|l| l.trim_start().starts_with("[nous") && !l.contains("not logged in"))
}

/// The state of all services. It starts programs, so call it off the main thread.
pub fn list(cfg: &BlueMoonConfig) -> (Vec<Account>, Vec<Account>) {
    let sign_ins = std::thread::scope(|scope| {
        let looks: Vec<_> = SIGN_INS
            .iter()
            .map(|s| {
                scope.spawn(move || {
                    let program = program(s.id, cfg);
                    let ready = program.as_ref().is_some_and(|p| is_signed_in(s.id, p));
                    let problem = program
                        .as_ref()
                        .filter(|_| s.id == "chatgpt" && !ready)
                        .and_then(codex_problem);
                    Account {
                        id: s.id,
                        name: s.name,
                        logo: s.logo,
                        get: s.get,
                        note: s.note,
                        installed: program.is_some(),
                        ready,
                        stored: false,
                        problem,
                        spec: s.spec.into(),
                    }
                })
            })
            .collect();
        looks.into_iter().filter_map(|l| l.join().ok()).collect()
    });
    let keys = KEYS
        .iter()
        .map(|k| Account {
            id: k.id,
            name: k.name,
            logo: k.logo,
            get: k.get,
            note: "",
            installed: true,
            ready: matches!(bluemoon_llm::key_for(cfg, k.id), Ok(Some(_))),
            stored: secrets::stored_key(k.id).is_some(),
            problem: None,
            spec: String::new(),
        })
        .collect();
    (sign_ins, keys)
}

/// Open the sign-in of the service in its own window. The user does the rest.
pub fn sign_in(id: &str, cfg: &BlueMoonConfig) -> Result<(), String> {
    let service = SIGN_INS
        .iter()
        .find(|s| s.id == id)
        .ok_or("There is no sign-in with that name.")?;
    let program = program(id, cfg).ok_or_else(|| {
        format!(
            "Install the program of {} first. Use the Get button.",
            service.name
        )
    })?;
    let mut command = Command::new(program);
    command.args(service.args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("The sign-in did not open: {e}"))
}

/// Get the model in use ready, after a start of Blue Moon.
pub fn prepare(cfg: &BlueMoonConfig) {
    if !cfg.model.planner.starts_with("hermes:") {
        return;
    }
    let cfg = cfg.clone();
    std::thread::spawn(move || {
        if let Err(e) = start_hermes_bridge(&cfg) {
            tracing::warn!("{e}");
        }
    });
}

/// Start the local bridge of Hermes when it does not run.
fn start_hermes_bridge(cfg: &BlueMoonConfig) -> Result<(), String> {
    let address = "127.0.0.1:8645";
    let is_open = || {
        address.parse().is_ok_and(|a| {
            std::net::TcpStream::connect_timeout(&a, Duration::from_millis(300)).is_ok()
        })
    };
    if is_open() {
        return Ok(());
    }
    let program = program("hermes", cfg).ok_or("Hermes is not installed.")?;
    let mut command = Command::new(program);
    command
        .args(["proxy", "start", "--provider", "nous"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn().map_err(|e| e.to_string())?;
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(12) {
        if is_open() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("The bridge of Hermes did not start. Sign in to Hermes first.".into())
}

/// Only names from the list can have a key.
fn known_key_service(id: &str) -> Result<(), String> {
    (id.starts_with(OWN) || KEYS.iter().any(|k| k.id == id))
        .then_some(())
        .ok_or_else(|| "There is no service with that name.".into())
}

/// The key without spaces around it, when it looks like a key.
pub fn clean_key<'a>(id: &str, key: &'a str) -> Result<&'a str, String> {
    known_key_service(id)?;
    let key = key.trim();
    let is_plain = key.chars().all(|c| c.is_ascii_graphic());
    if !(8..=400).contains(&key.len()) || !is_plain {
        return Err("This does not look like a key. Copy the full key again.".into());
    }
    Ok(key)
}

pub fn remove_key(id: &str) -> Result<(), String> {
    known_key_service(id)?;
    secrets::delete_key(id)
}

/// A new key for an own server. The old key comes back when the test fails.
pub struct KeyOnTrial {
    name: String,
    old: Option<String>,
    is_kept: bool,
}

impl KeyOnTrial {
    pub fn start(name: &str, key: &str) -> Result<Self, String> {
        let key = clean_key(name, key)?;
        let old = secrets::stored_key(name);
        secrets::set_key(name, key)?;
        Ok(Self {
            name: name.into(),
            old,
            is_kept: false,
        })
    }

    pub fn keep(mut self) {
        self.is_kept = true;
    }
}

impl Drop for KeyOnTrial {
    fn drop(&mut self) {
        if self.is_kept {
            return;
        }
        let undo = match &self.old {
            Some(old) => secrets::set_key(&self.name, old),
            None => secrets::delete_key(&self.name),
        };
        if let Err(e) = undo {
            tracing::error!("cannot restore the key of {}: {e}", self.name);
        }
    }
}

/// Models for a chat, the quick ones first.
pub fn rank(mut names: Vec<String>) -> Vec<String> {
    names.retain(|n| {
        let low = n.to_lowercase();
        !NOT_CHAT.iter().any(|w| low.contains(w))
    });
    let place = |n: &String| {
        let low = n.to_lowercase();
        QUICK_FIRST
            .iter()
            .position(|w| low.contains(w))
            .unwrap_or(QUICK_FIRST.len())
    };
    // Inside a group the newest version comes first: "3.5" before "2.5".
    names.sort_by(|a, b| place(a).cmp(&place(b)).then_with(|| b.cmp(a)));
    names.dedup();
    names
}

fn names_in(body: &serde_json::Value) -> Vec<String> {
    let rows = body
        .get("data")
        .or_else(|| body.get("models"))
        .and_then(serde_json::Value::as_array);
    rows.into_iter()
        .flatten()
        .filter_map(|m| m.get("id").or_else(|| m.get("name"))?.as_str())
        .map(|n| n.trim_start_matches("models/").to_string())
        .collect()
}

/// Ask the service for its models. This also proves that the key works.
pub async fn models(
    cfg: &BlueMoonConfig,
    id: &str,
    new_key: Option<&str>,
) -> Result<Vec<String>, String> {
    let provider = cfg.provider(id);
    if provider.base_url.is_empty() {
        return Err("This service has no address.".into());
    }
    bluemoon_core::config::check_base_url(id, &provider.base_url)?;
    let key = match new_key {
        Some(key) => key.to_string(),
        None => bluemoon_llm::key_for(cfg, id)
            .map_err(|e| e.to_string())?
            .unwrap_or_default(),
    };
    let base = provider.base_url.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let request = match id {
        "anthropic" => client
            .get(format!(
                "{}/v1/models?limit=100",
                base.trim_end_matches("/v1")
            ))
            .header("x-api-key", &key)
            .header("anthropic-version", "2023-06-01"),
        "gemini" => client
            .get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=200")
            .header("x-goog-api-key", &key),
        _ => {
            let get = client.get(format!("{base}/models"));
            if key.is_empty() {
                get
            } else {
                get.bearer_auth(&key)
            }
        }
    };
    // This list of OpenRouter is public, so it proves nothing about the key.
    if id == "openrouter" {
        if key.trim().is_empty() {
            return Err("The service refused this key.".into());
        }
        let proof = client.get(format!("{base}/key")).bearer_auth(&key);
        let proof = proof
            .send()
            .await
            .map_err(|_| "The service does not answer.".to_string())?;
        match proof.status().as_u16() {
            200..=299 => {}
            429 => return Err("The service says: too many requests, or no credit.".into()),
            _ => return Err("The service refused this key.".into()),
        }
    }
    let answer = request
        .send()
        .await
        .map_err(|_| "The service does not answer. Check the internet connection.".to_string())?;
    match answer.status().as_u16() {
        200..=299 => {}
        401 if answer.text().await.unwrap_or_default().contains("expired") => {
            return Err("This key is too old. Get a new key and paste it.".into());
        }
        400 | 401 | 403 => return Err("The service refused this key.".into()),
        429 => return Err("The service says: too many requests, or no credit.".into()),
        code => return Err(format!("The service answered with error {code}.")),
    }
    let body = answer.json().await.map_err(|e| e.to_string())?;
    let found = rank(names_in(&body));
    if found.is_empty() {
        return Err("The service gave no chat models.".into());
    }
    Ok(found)
}

/// Say what went wrong in one short sentence.
fn plain_error(error: impl std::fmt::Display) -> String {
    let text = error.to_string();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&["expired"]) {
        "This key is too old. Get a new key and paste it.".into()
    } else if has(&["Model access is disabled"]) {
        "This model is off in your account. Select another model, or turn it on there.".into()
    } else if has(&["HTTP 401", "HTTP 403"]) {
        "The service refused this key.".into()
    } else if has(&["HTTP 402", "HTTP 429"]) {
        "The service says: too many requests, or no credit.".into()
    } else if has(&["HTTP 404"]) {
        "The service does not have this model.".into()
    } else if has(&["transport error"]) {
        "The address does not answer. Is the server on?".into()
    } else {
        text.chars().take(200).collect()
    }
}

/// One short question, to prove that a model answers. The answer is its time.
pub async fn test(cfg: &BlueMoonConfig, spec: &str) -> Result<u128, String> {
    let mut with_bridge = cfg.clone();
    if spec.starts_with("hermes:") {
        with_bridge.providers.insert(
            "hermes".into(),
            bluemoon_core::config::ProviderConfig {
                kind: "openai-compatible".into(),
                base_url: HERMES_BRIDGE.into(),
                ..Default::default()
            },
        );
        let cfg = cfg.clone();
        tokio::task::spawn_blocking(move || start_hermes_bridge(&cfg))
            .await
            .map_err(|e| e.to_string())??;
    }
    let model = bluemoon_llm::resolve(spec, &with_bridge).map_err(plain_error)?;
    let began = Instant::now();
    let ask = async {
        let mut stream = model.stream(ChatRequest {
            messages: vec![Message {
                role: Role::User,
                content: "Reply with the word OK only.".into(),
            }],
            images: Vec::new(),
            // A thinking model needs room before its first word.
            max_tokens: 400,
        });
        let mut text = String::new();
        while let Some(part) = stream.next().await {
            text.push_str(&part.map_err(plain_error)?);
        }
        Ok::<_, String>(text)
    };
    let text = tokio::time::timeout(Duration::from_secs(40), ask)
        .await
        .map_err(|_| "The model did not answer in 40 seconds.".to_string())??;
    if text.trim().is_empty() {
        return Err("The model gave an empty answer.".into());
    }
    Ok(began.elapsed().as_millis())
}

/// The settings text with a new model, and a server when one is given. All
/// other lines and comments stay.
pub fn with_model(text: &str, spec: &str, server: Option<(&str, &str)>) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("The settings file has an error: {e}"))?;
    if !doc.contains_key("model") {
        doc["model"] = toml_edit::table();
    }
    doc["model"]["planner"] = toml_edit::value(spec);
    if let Some((name, base_url)) = server {
        if !doc.contains_key("providers") {
            let mut all = toml_edit::Table::new();
            all.set_implicit(true);
            doc["providers"] = toml_edit::Item::Table(all);
        }
        if doc["providers"].get(name).is_none() {
            doc["providers"][name] = toml_edit::table();
        }
        doc["providers"][name]["kind"] = toml_edit::value("openai-compatible");
        doc["providers"][name]["base_url"] = toml_edit::value(base_url);
    }
    let text = doc.to_string();
    BlueMoonConfig::parse(&text).map_err(|e| e.to_string())?;
    Ok(text)
}

pub fn settings_file() -> Result<PathBuf, String> {
    // The same file that `BlueMoonConfig::load` reads.
    if let Some(file) = std::env::var_os("BLUEMOON_CONFIG").map(PathBuf::from) {
        return Ok(file);
    }
    let dir = dirs::config_dir()
        .ok_or("Windows gives no folder for settings.")?
        .join("bluemoon");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("bluemoon.toml"))
}

/// Save the model, so the next start uses it too.
pub fn save_model(spec: &str, server: Option<(&str, &str)>) -> Result<(), String> {
    let hermes = spec
        .starts_with("hermes:")
        .then_some(("hermes", HERMES_BRIDGE));
    change_file(&settings_file()?, |old| {
        with_model(old, spec, server.or(hermes))
    })
}

/// Read the settings text, change it, and put the new text in place in one step.
fn change_file(
    path: &std::path::Path,
    change: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    // Two saves at the same time would share one temporary file.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let old = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let new = change(&old)?;
    let temporary = path.with_extension("new.toml");
    let mut file = std::fs::File::create(&temporary).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, new.as_bytes()).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&temporary, path).map_err(|e| e.to_string())
}

/// One setting of the voice page, checked. Nothing else can be written.
fn voice_value(key: &str, value: &Value) -> Option<(&'static str, &'static str, toml_edit::Value)> {
    let text = value.as_str();
    Some(match key {
        "microphone" => {
            let name = text?;
            let fits = name.chars().count() <= 128 && !name.chars().any(char::is_control);
            ("voice", "microphone", fits.then(|| name.into())?)
        }
        "language" => {
            let code = text?;
            let fits = code.is_empty()
                || (code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase()));
            ("voice", "language", fits.then(|| code.into())?)
        }
        "guard_played_audio" => ("voice", "guard_played_audio", value.as_bool()?.into()),
        "pointer_tolerance_mode" => {
            let mode = text.filter(|m| ["normal", "assistive"].contains(m))?;
            ("safety", "pointer_tolerance_mode", mode.into())
        }
        "pointer_tolerance_px" => {
            // A very large value turns off the stop on mouse movement.
            let px = value.as_i64().filter(|px| (1..=400).contains(px))?;
            // The limit for the page is checked against the file, in `with_voice`.
            ("safety", "pointer_tolerance_px", px.into())
        }
        _ => return None,
    })
}

/// The settings text with new voice settings. All other lines and keys stay.
pub fn with_voice(text: &str, changes: &Value) -> Result<String, String> {
    let changes = changes
        .as_object()
        .filter(|c| !c.is_empty())
        .ok_or("Send one or more settings.")?;
    let broken = |e: &dyn std::fmt::Display| format!("The settings file has an error: {e}");
    let now = BlueMoonConfig::parse(text).map_err(|e| broken(&e))?;
    // An agent can reach this page. It must not loosen what protects the owner.
    let off = changes.get("guard_played_audio") == Some(&Value::Bool(false));
    let wider = changes
        .get("pointer_tolerance_px")
        .and_then(Value::as_i64)
        .is_some_and(|px| px > 100 && px != i64::from(now.safety.pointer_tolerance_px));
    if (off && now.voice.guard_played_audio) || wider {
        return Err(
            "Make this change in the settings file. The page cannot make safety weaker.".into(),
        );
    }
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| broken(&e))?;
    for (key, value) in changes {
        let (table, name, value) = voice_value(key, value)
            .ok_or_else(|| format!("The value of \"{key}\" is not correct."))?;
        if !doc.contains_key(table) {
            doc[table] = toml_edit::table();
        }
        let mut value = value;
        // A comment on the same line stays.
        if let Some(old) = doc[table].get(name).and_then(toml_edit::Item::as_value) {
            *value.decor_mut() = old.decor().clone();
        }
        doc[table][name] = toml_edit::Item::Value(value);
    }
    let text = doc.to_string();
    BlueMoonConfig::parse(&text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// Save the voice settings. They work after a restart.
pub fn save_voice(path: &std::path::Path, changes: &Value) -> Result<(), String> {
    change_file(path, |old| with_voice(old, changes))
}

/// The name and the address of a server that the user typed in.
pub fn custom_server(base_url: &str) -> Result<(String, String), String> {
    let url = base_url.trim().trim_end_matches('/').to_string();
    bluemoon_core::config::check_base_url("own", &url)?;
    let place = reqwest::Url::parse(&url).map_err(|e| e.to_string())?;
    let host = place.host_str().ok_or("The address has no server name.")?;
    let port = place.port_or_known_default().unwrap_or_default();
    // A colon ends the name of a service in a model name.
    let name = format!("{OWN}{}-{}-{port}", place.scheme(), host.replace(':', "_"));
    Ok((name, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_programs_tell_their_state() {
        let bad = r"Error loading configuration: C:\x\.codex\config.toml:366:1: invalid type";
        assert!(codex_settings_error(bad).unwrap().contains("line 366"));
        assert!(codex_settings_error("Not logged in").is_none());
        assert!(claude_says_yes(r#"{"loggedIn": true}"#));
        assert!(!claude_says_yes(r#"{"loggedIn": false}"#));
        assert!(!claude_says_yes("not json"));
        assert!(hermes_says_yes("  [nous    ] Nous Portal - ready"));
        assert!(!hermes_says_yes("  [nous    ] Nous Portal - not logged in"));
    }

    #[test]
    fn quick_chat_models_come_first() {
        let names = [
            "text-embed-3",
            "big-pro-5",
            "gemini-2.5-flash-lite",
            "gemini-3.5-flash-lite",
            "tiny-image",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            rank(names),
            [
                "gemini-3.5-flash-lite",
                "gemini-2.5-flash-lite",
                "big-pro-5"
            ]
        );
    }

    #[test]
    fn voice_settings_are_saved_and_other_keys_stay() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bluemoon.toml");
        let old = "# mine\n[model]\nplanner = \"a:b\" # old\n\n[providers.own]\nbase_url = \"https://ai.example.com/v1\"\napi_key_env = \"MY_KEY\"\n\n[voice]\nprewarm_on_vad = false\n";
        std::fs::write(&file, old).unwrap();
        let changes = serde_json::json!({
            "microphone": "head \"set\"", "language": "de", "guard_played_audio": true,
            "pointer_tolerance_mode": "assistive", "pointer_tolerance_px": 80,
        });
        save_voice(&file, &changes).unwrap();
        let new = std::fs::read_to_string(&file).unwrap();
        for line in old.lines() {
            assert!(new.contains(line), "lost: {line}");
        }
        let cfg = BlueMoonConfig::parse(&new).unwrap();
        assert_eq!(cfg.voice.microphone, "head \"set\"");
        assert_eq!(cfg.voice.language, "de");
        assert!(cfg.voice.guard_played_audio && !cfg.voice.prewarm_on_vad);
        assert_eq!(cfg.safety.pointer_tolerance_mode, "assistive");
        assert_eq!(cfg.safety.pointer_tolerance_px, 80);

        for bad in [
            serde_json::json!({}),
            // The page cannot make safety weaker.
            serde_json::json!({"guard_played_audio": false}),
            serde_json::json!({"pointer_tolerance_px": 400}),
            serde_json::json!([1]),
            serde_json::json!({"api_key": "x"}),
            serde_json::json!({"microphone": "x".repeat(129)}),
            serde_json::json!({"microphone": "a\nb"}),
            serde_json::json!({"language": "English"}),
            serde_json::json!({"guard_played_audio": "no"}),
            serde_json::json!({"pointer_tolerance_mode": "off"}),
            serde_json::json!({"pointer_tolerance_px": 100_000}),
            // One bad value stops the good ones too.
            serde_json::json!({"language": "fr", "pointer_tolerance_px": 0}),
        ] {
            assert!(save_voice(&file, &bad).is_err(), "{bad}");
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), new);
        // A broken file is not replaced.
        std::fs::write(&file, "[voice\n").unwrap();
        assert!(save_voice(&file, &changes).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[voice\n");
    }

    #[test]
    fn a_new_model_keeps_the_other_settings() {
        let old = "# mine\n[model]\nplanner = \"a:b\" # old\ndecider = \"local\"\n\n[voice]\nmicrophone = \"headset\"\n";
        let new = with_model(old, "openai:gpt-6-luna", None).unwrap();
        assert!(new.contains("# mine") && new.contains("microphone = \"headset\""));
        assert!(new.contains("planner = \"openai:gpt-6-luna\"") && new.contains("decider"));
        let server = Some(("own-https-ai.example.com-443", "https://ai.example.com/v1"));
        let cfg = BlueMoonConfig::parse(
            &with_model("", "own-https-ai.example.com-443:big", server).unwrap(),
        )
        .unwrap();
        assert_eq!(
            cfg.provider("own-https-ai.example.com-443").base_url,
            "https://ai.example.com/v1"
        );
        assert!(with_model("[model", "a:b", None).is_err());
    }

    #[test]
    fn errors_are_plain() {
        for (raw, plain) in [
            ("HTTP 401: api_key_expired", "too old"),
            ("HTTP 401: bad key", "refused this key"),
            (
                "HTTP 403: Model access is disabled for x",
                "off in your account",
            ),
            ("HTTP 404: no", "does not have this model"),
            ("transport error: x", "does not answer"),
        ] {
            assert!(plain_error(raw).contains(plain), "{raw}");
        }
    }

    #[test]
    fn bad_keys_names_and_addresses_are_refused() {
        assert!(clean_key("evil", "sk-123456789").is_err());
        assert!(clean_key("openai", "short").is_err());
        assert!(clean_key("openai", "two words in one key").is_err());
        assert_eq!(clean_key("openai", " sk-123456789\n"), Ok("sk-123456789"));
        assert!(custom_server("http://example.com/v1").is_err());
        assert!(custom_server("file:///c:/x").is_err());
        assert!(sign_in("evil", &BlueMoonConfig::default()).is_err());
    }

    #[test]
    fn a_key_belongs_to_one_address() {
        let name = |url| custom_server(url).unwrap().0;
        assert_eq!(name("https://a.example/v1"), "own-https-a.example-443");
        assert_eq!(name("https://a.example/v1"), name("https://a.example/v2/"));
        assert_ne!(name("https://a.example/v1"), name("https://b.example/v1"));
        assert_ne!(name("http://127.0.0.1:1/v1"), name("http://127.0.0.1:2/v1"));
        assert!(!name("http://[::1]:1234/v1").contains(':'));
    }
}
