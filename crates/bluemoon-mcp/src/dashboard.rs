//! The embedded web dashboard: a zero-dependency single-page UI served by the
//! local daemon, plus the JSON API over Blue Moon's own trace runs.
//!
//! Design constraints, enforced by tests in this module:
//! - No external requests: fonts, scripts and styles are all embedded.
//! - WCAG 2.2 AA contrast in both themes (tokens are audited mathematically).
//! - Landmarks, `aria-live` regions, `:focus-visible`, reduced motion and
//!   forced-colors support are present.
//! - The whole bundle stays under 150 KB.
//! - Mutating API routes require the bearer token.

use axum::{
    extract::{
        ws::{Message as WsMessage, WebSocket, WebSocketUpgrade},
        Path as UrlPath, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use bluemoon_core::config::BlueMoonConfig;
use bluemoon_core::Mode;
use rust_embed::RustEmbed;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::DesktopControl;

/// The embedded UI files.
#[derive(RustEmbed)]
#[folder = "ui/"]
struct Ui;

/// The size of the files that match, checked against a budget by a test.
#[cfg(test)]
fn bundle_bytes(is_counted: impl Fn(&str) -> bool) -> usize {
    Ui::iter()
        .filter(|f| is_counted(f))
        .map(|f| Ui::get(&f).map(|c| c.data.len()).unwrap_or(0))
        .sum()
}

/// Everything the dashboard routes need.
pub struct DashboardState {
    pub desktop: Arc<dyn DesktopControl>,
    pub token: String,
    pub runs_dir: PathBuf,
    pub cfg: BlueMoonConfig,
}

/// Is the address in the browser an address of this PC?
fn is_local_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The page contains the session token. A website can point its own name at
/// 127.0.0.1 and read the page, so only the names of this PC get an answer.
async fn only_this_pc(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .map(|h| h.to_str().unwrap_or_default());
    if host.is_some_and(|h| !is_local_host(h)) {
        return (StatusCode::FORBIDDEN, "Open this page from this PC.").into_response();
    }
    next.run(request).await
}

/// Build the dashboard router.
pub fn router(state: Arc<DashboardState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/assets/{*file}", get(asset))
        .route("/api/status", get(api_status))
        .route("/api/config", get(api_config))
        .route("/api/apps", get(api_apps))
        .route("/api/models", get(api_models))
        .route("/api/local-models", get(api_local_models))
        .route("/api/speech", get(api_speech))
        .route("/api/windows", get(api_windows))
        .route("/api/frame", get(api_frame))
        .route("/api/connect", post(api_connect))
        .route("/connect", get(connect_page))
        .route("/api/accounts", get(api_accounts))
        .route("/api/accounts/signin", post(api_account_signin))
        .route("/api/accounts/key", post(api_account_key))
        .route("/api/accounts/remove", post(api_account_remove))
        .route("/api/accounts/models", post(api_account_models))
        .route("/api/accounts/use", post(api_account_use))
        .route("/api/runs", get(api_runs))
        .route("/api/replay/{id}", get(api_replay))
        .route("/api/metrics", get(api_metrics))
        .route("/api/notes", get(api_notes_get).post(api_notes_post))
        .route("/api/compare", get(api_compare))
        .route("/api/act", post(api_act))
        .route("/api/task", post(api_task))
        .route("/api/voice", post(api_voice))
        .route(
            "/api/voice/settings",
            get(api_voice_settings_get)
                .post(api_voice_settings_post)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route("/api/steer", post(api_steer))
        .route("/api/private", post(api_private))
        .route("/api/model", post(api_model))
        .route("/api/chat/clear", post(api_chat_clear))
        .route("/api/live/start", post(api_live_start))
        .route("/api/live/stop", post(api_live_stop))
        .route("/api/stop", post(api_stop))
        .route("/api/mode", post(api_mode))
        .route("/api/dictation", post(api_dictation))
        .route("/ws", get(ws))
        .layer(axum::middleware::from_fn(only_this_pc))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// static UI
// ---------------------------------------------------------------------------

async fn index(State(s): State<Arc<DashboardState>>) -> Response {
    page(&s, "index.html")
}

async fn connect_page(State(s): State<Arc<DashboardState>>) -> Response {
    page(&s, "connect.html")
}

fn page(s: &DashboardState, file: &str) -> Response {
    match Ui::get(file) {
        Some(f) => {
            let html = String::from_utf8_lossy(&f.data).into_owned();
            // Inject same-origin session token on loopback HTML so reloads and
            // bookmarks stay paired without ever exposing credentials cross-origin.
            let escaped = s.token.replace('&', "&amp;").replace('"', "&quot;");
            let meta = format!(r#"  <meta name="wf-token" content="{escaped}">"#);
            let body = if html.contains("</head>") {
                html.replacen("</head>", &format!("{meta}\n</head>"), 1)
            } else {
                html
            };
            (
                [
                    (header::CACHE_CONTROL, "no-store"),
                    // No other website can show this page in a frame.
                    (header::X_FRAME_OPTIONS, "DENY"),
                ],
                Html(body),
            )
                .into_response()
        }
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "the page is missing from the bundle",
        )
            .into_response(),
    }
}

async fn asset(UrlPath(file): UrlPath<String>) -> Response {
    let Some(f) = Ui::get(&file) else {
        return (StatusCode::NOT_FOUND, "no such asset").into_response();
    };
    let mime = mime_of(&file);
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-store"),
        ],
        f.data,
    )
        .into_response()
}

/// Content type by extension (the only three kinds the bundle has).
pub fn mime_of(file: &str) -> &'static str {
    match file.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

// ---------------------------------------------------------------------------
// auth
// ---------------------------------------------------------------------------

/// Constant-time bearer check. Every mutating route calls this first.
pub fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(given) = value.strip_prefix("Bearer ") else {
        return false;
    };
    let (a, b) = (given.as_bytes(), token.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn require_auth(headers: &HeaderMap, state: &DashboardState) -> Option<Response> {
    if authorized(headers, &state.token) {
        None
    } else {
        Some(
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "missing or wrong bearer token (set it in Settings)"})),
            )
                .into_response(),
        )
    }
}

// ---------------------------------------------------------------------------
// status / config
// ---------------------------------------------------------------------------

/// The always-visible privacy line, in plain words.
/// Returns (text, css category).
pub fn disclosure(
    cfg: &BlueMoonConfig,
    mode: Mode,
    private_app: Option<&str>,
    active: bool,
) -> (String, &'static str) {
    let planner = cfg.model.planner.as_str();
    let (provider, model) = planner.split_once(':').unwrap_or(("custom", planner));
    let model_short = model.split('/').next_back().unwrap_or(model);
    if provider == "fake" || provider == "mock" {
        return ("Demo mode (offline)".to_string(), "none");
    }
    if mode == Mode::Guide {
        return ("Guide (points, never acts)".to_string(), "none");
    }
    if !active {
        return ("Ready (nothing sent)".to_string(), "none");
    }
    if let Some(app) = private_app {
        return (
            format!("Private: {app} -> {} ({model_short})", title(provider)),
            "private",
        );
    }
    if matches!(
        provider,
        "ollama"
            | "lmstudio"
            | "vllm"
            | "llama-cpp"
            | "jan"
            | "gpt4all"
            | "koboldcpp"
            | "anythingllm"
            | "foundry-local"
    ) {
        return (
            format!("Local only -> {} ({model_short})", title(provider)),
            "local",
        );
    }
    (
        format!("Screen -> {} ({model_short})", title(provider)),
        "cloud",
    )
}

fn title(s: &str) -> String {
    match s {
        "openrouter" => "OpenRouter".into(),
        "openai" => "OpenAI".into(),
        "lmstudio" => "LM Studio".into(),
        "llama-cpp" => "llama.cpp".into(),
        "vllm" => "vLLM".into(),
        "xai" => "xAI".into(),
        "azure-openai" => "Azure OpenAI".into(),
        "deepseek" => "DeepSeek".into(),
        "ollama" => "Ollama".into(),
        "gemini" => "Gemini".into(),
        "anthropic" => "Anthropic".into(),
        "groq" => "Groq".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(f) => f.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

fn status_snapshot(s: &DashboardState) -> Value {
    let mode = s
        .desktop
        .current_mode_str()
        .parse::<Mode>()
        .unwrap_or(Mode::DryRun);
    let mut recent_tasks = s.desktop.tasks().unwrap_or_default();
    recent_tasks.sort_by_key(|a| std::cmp::Reverse(a.id));
    let working = recent_tasks.iter().any(|t| t.status == "running");
    let live_active = s.desktop.live_active();
    recent_tasks.truncate(5);

    let private_app = s.desktop.private_app();
    let planner = s
        .desktop
        .current_planner()
        .unwrap_or_else(|| s.cfg.model.planner.clone());
    let mut cfg_view = s.cfg.clone();
    cfg_view.model.planner = planner.clone();
    let active = working || live_active || mode != Mode::DryRun;
    let private_label = private_app.as_deref().or(if mode == Mode::Background {
        Some("target app")
    } else {
        None
    });
    let (text, vis) = disclosure(&cfg_view, mode, private_label, active);
    let label = if working {
        "Working"
    } else if live_active {
        "Live"
    } else {
        match mode {
            Mode::Drive => "Ready",
            Mode::Background => "Ready (Background)",
            Mode::Guide => "Guide Ready",
            Mode::DryRun => "Preview Only",
        }
    };
    let state_word = if working {
        "working"
    } else if live_active {
        "listening"
    } else {
        "idle"
    };
    let clocks = latest_clocks(&s.runs_dir);
    let hw = bluemoon_core::hardware::HardwareProfile::detect();
    json!({
        "label": label,
        "state": state_word,
        "disclosure": text,
        "visibility": vis,
        "mode": mode.as_str(),
        "dictation": s.desktop.dictation(),
        "planner": planner,
        "decider": s.cfg.model.decider,
        "grounder": if s.cfg.model.grounder.is_empty() { Value::Null } else { json!(s.cfg.model.grounder) },
        "pointer": if s.cfg.model.pointer.is_empty() { Value::Null } else { json!(s.cfg.model.pointer) },
        "routing": s.cfg.model.routing,
        "fallback_models": s.cfg.model.fallback_models,
        "stt": if s.cfg.model.stt.is_empty() { Value::Null } else { json!(s.cfg.model.stt) },
        "live": if s.cfg.model.live.is_empty() { Value::Null } else { json!(s.cfg.model.live) },
        "live_active": live_active,
        "private_app": private_app,
        "exclusions": s.cfg.capture.exclude_apps,
        "hardware": hw,
        "clocks": clocks,
        "tasks": recent_tasks,
        "chat": s.desktop.chat_history(),
    })
}

async fn api_status(State(s): State<Arc<DashboardState>>) -> Json<Value> {
    Json(status_snapshot(&s))
}

async fn api_apps() -> Json<Value> {
    Json(json!({
        "hardware": bluemoon_core::hardware::HardwareProfile::detect(),
        "clients": bluemoon_core::connect::detect_clients(),
        "local_servers": bluemoon_core::connect::discover_local_servers(),
        "cloud_providers": bluemoon_core::connect::discover_cloud_providers(),
    }))
}

async fn api_models(
    State(s): State<Arc<DashboardState>>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<Value> {
    let refresh = params
        .get("refresh")
        .is_some_and(|v| v == "1" || v == "true");
    let mut catalogs = serde_json::Map::new();
    for vendor in bluemoon_llm::catalog::CATALOG_VENDORS {
        let entry = if refresh {
            match bluemoon_llm::catalog::load(vendor, &s.cfg, true) {
                Ok(c) => {
                    let capable: Vec<_> = c.filtered(true, true).into_iter().take(40).collect();
                    json!({ "source": c.source, "total": c.models.len(), "capable_count": capable.len(), "models": capable })
                }
                Err(e) => json!({ "error": e }),
            }
        } else {
            match bluemoon_llm::catalog::load_cached(vendor) {
                Some(c) => {
                    let capable: Vec<_> = c.filtered(true, true).into_iter().take(40).collect();
                    json!({ "source": c.source, "total": c.models.len(), "capable_count": capable.len(), "models": capable })
                }
                None => {
                    json!({ "source": "uncached", "total": 0, "capable_count": 0, "models": [] })
                }
            }
        };
        catalogs.insert((*vendor).to_string(), entry);
    }
    Json(Value::Object(catalogs))
}

async fn api_local_models() -> Json<Value> {
    let models = tokio::task::spawn_blocking(bluemoon_core::connect::list_local_models)
        .await
        .unwrap_or_default();
    let count = models.len();
    Json(json!({ "models": models, "count": count }))
}

async fn api_speech() -> Json<Value> {
    let recognizer = bluemoon_voice::recognizer_available();
    let voices = bluemoon_voice::list_voices();
    let local_models = bluemoon_voice::local_speech::list_models();
    Json(json!({
        "native_stt": match recognizer {
            Ok(name) => json!({ "available": true, "recognizer": name }),
            Err(reason) => json!({ "available": false, "reason": reason }),
        },
        "voices": voices,
        "local_models": local_models,
    }))
}

async fn api_connect(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bluemoon.exe"));
    let dry_run = body
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if body.get("all").and_then(Value::as_bool) == Some(true) {
        let mut outcomes = Vec::new();
        for res in bluemoon_core::connect::connect_detected_clients(&exe, dry_run) {
            match res {
                Ok(o) => outcomes.push(o),
                Err(e) => {
                    return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e})))
                        .into_response()
                }
            }
        }
        return Json(json!({"ok": true, "outcomes": outcomes})).into_response();
    }
    let client = body
        .get("client")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if client.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "missing client or all=true"})),
        )
            .into_response();
    }
    match bluemoon_core::connect::connect_client(client, &exe, dry_run) {
        Ok(o) => Json(json!({"ok": true, "outcome": o})).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

// ---------------------------------------------------------------------------
// accounts: sign in, keys, own servers
// ---------------------------------------------------------------------------

/// The settings with the saved services, so a change counts at once.
fn present_config(s: &DashboardState) -> BlueMoonConfig {
    s.cfg.with_saved_services()
}

fn account_error(e: impl std::fmt::Display) -> Response {
    let text = bluemoon_core::secrets::scrub_secrets(&e.to_string(), &[]);
    (StatusCode::BAD_REQUEST, Json(json!({ "error": text }))).into_response()
}

fn word<'a>(body: &'a Value, name: &str) -> &'a str {
    body.get(name).and_then(Value::as_str).unwrap_or_default()
}

async fn api_accounts(State(s): State<Arc<DashboardState>>, headers: HeaderMap) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let cfg = present_config(&s);
    let looks = tokio::task::spawn_blocking(move || {
        let (sign_ins, keys) = crate::accounts::list(&cfg);
        (
            sign_ins,
            keys,
            bluemoon_core::connect::list_local_models(),
            bluemoon_core::connect::detect_clients(),
        )
    });
    let Ok((sign_ins, keys, local, clients)) = looks.await else {
        return account_error("The list is not available.");
    };
    let planner = s
        .desktop
        .current_planner()
        .unwrap_or_else(|| s.cfg.model.planner.clone());
    Json(json!({
        "planner": planner, "sign_ins": sign_ins, "keys": keys, "local": local, "clients": clients,
    }))
    .into_response()
}

async fn api_account_signin(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    match crate::accounts::sign_in(word(&body, "id"), &present_config(&s)) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => account_error(e),
    }
}

/// Keep a key only when the service accepts it. The key never comes back.
async fn api_account_key(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let id = word(&body, "id");
    let key = match crate::accounts::clean_key(id, word(&body, "key")) {
        Ok(key) => key,
        Err(e) => return account_error(e),
    };
    let models = match crate::accounts::models(&present_config(&s), id, Some(key)).await {
        Ok(models) => models,
        Err(e) => return account_error(e),
    };
    match bluemoon_core::secrets::set_key(id, key) {
        Ok(()) => Json(json!({"ok": true, "models": models})).into_response(),
        Err(e) => account_error(e),
    }
}

async fn api_account_remove(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    match crate::accounts::remove_key(word(&body, "id")) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => account_error(e),
    }
}

async fn api_account_models(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    match crate::accounts::models(&present_config(&s), word(&body, "id"), None).await {
        Ok(models) => Json(json!({"ok": true, "models": models})).into_response(),
        Err(e) => account_error(e),
    }
}

/// Test a model, then use it now and after the next start.
async fn api_account_use(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let mut cfg = present_config(&s);
    let mut spec = word(&body, "spec").trim().to_string();
    let url = word(&body, "url");
    let mut server = None;
    let mut trial = None;
    if !url.is_empty() {
        let (name, address) = match crate::accounts::custom_server(url) {
            Ok(found) => found,
            Err(e) => return account_error(e),
        };
        let key = word(&body, "key");
        if !key.is_empty() {
            match crate::accounts::KeyOnTrial::start(&name, key) {
                Ok(new) => trial = Some(new),
                Err(e) => return account_error(e),
            }
        }
        spec = format!("{name}:{spec}");
        server = Some((name, address));
    }
    let server = server
        .as_ref()
        .map(|(n, a): &(String, String)| (n.as_str(), a.as_str()));
    // Read the new settings back through the same way as a start does.
    match crate::accounts::with_model("", &spec, server).map(|t| BlueMoonConfig::parse(&t)) {
        Ok(Ok(new)) => {
            cfg.model.planner = spec.clone();
            cfg.providers.extend(new.providers);
        }
        Ok(Err(e)) => return account_error(e),
        Err(e) => return account_error(e),
    }
    let took = match crate::accounts::test(&cfg, &spec).await {
        Ok(ms) => ms as u64,
        Err(e) => return account_error(e),
    };
    if let Err(e) = crate::accounts::save_model(&spec, server) {
        return account_error(e);
    }
    match s.desktop.set_planner(&spec) {
        Ok(_) => {
            if let Some(trial) = trial {
                trial.keep();
            }
            Json(json!({"ok": true, "planner": spec, "ms": took})).into_response()
        }
        Err(e) => account_error(e),
    }
}

async fn api_config(State(s): State<Arc<DashboardState>>) -> Json<Value> {
    let planner = s
        .desktop
        .current_planner()
        .unwrap_or_else(|| s.cfg.model.planner.clone());
    Json(json!({
        "planner": planner,
        "decider": s.cfg.model.decider,
        "grounder": s.cfg.model.grounder,
        "pointer": s.cfg.model.pointer,
        "stt": s.cfg.model.stt,
        "live": s.cfg.model.live,
        "routing": s.cfg.model.routing,
        "coordinate_space": s.cfg.model.coordinate_space,
        "fallback_models": s.cfg.model.fallback_models,
        "mode": s.desktop.current_mode_str(),
        "exclude_apps": s.cfg.capture.exclude_apps,
        "providers": s.cfg.providers.keys().collect::<Vec<_>>(),
    }))
}

// ---------------------------------------------------------------------------
// runs / replay / metrics / compare (pure functions over JSONL)
// ---------------------------------------------------------------------------

/// One run directory: `runs/<id>/trace.jsonl`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RunSummary {
    pub id: String,
    pub events: usize,
}

/// One event ready for the replay timeline.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ReplayEvent {
    pub seq: usize,
    pub ts_ms: u64,
    pub kind: String,
    pub text: String,
}

/// A whole run.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RunDetail {
    pub id: String,
    pub events: Vec<ReplayEvent>,
    /// The newest six-clock breakdown in the run.
    pub clocks: Value,
}

/// Aggregate local metrics over every run.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Metrics {
    pub runs: usize,
    pub commands: usize,
    pub done: usize,
    pub blocked: usize,
    pub refused: usize,
    pub median_ttfa_ms: Option<f64>,
    pub p95_ttfa_ms: Option<f64>,
}

/// Per-model comparison built from real runs.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CompareGroup {
    pub model: String,
    pub runs: usize,
    pub commands: usize,
    pub blocked: usize,
    pub median_ttfa_ms: Option<f64>,
}

fn read_jsonl(path: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

fn run_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(u64, String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let trace = e.path().join("trace.jsonl");
            if !trace.is_file() {
                return None;
            }
            let secs = std::fs::metadata(&trace)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            Some((secs, e.file_name().to_string_lossy().into_owned(), trace))
        })
        .collect();
    // Newest modified first; tie-break by id descending for same-second fixtures.
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    out.into_iter().map(|(_, id, p)| (id, p)).collect()
}

/// Every run in the directory, newest first.
pub fn list_runs(dir: &Path) -> Vec<RunSummary> {
    run_dirs(dir)
        .into_iter()
        .map(|(id, path)| RunSummary {
            id,
            events: read_jsonl(&path).len(),
        })
        .collect()
}

/// Human text for one trace record.
fn event_text(rec: &Value) -> String {
    let kind = rec.get("kind").and_then(Value::as_str).unwrap_or("event");
    match kind {
        "session" => format!(
            "task: {} [{} / {}]",
            rec.get("task").and_then(Value::as_str).unwrap_or(""),
            rec.get("provider").and_then(Value::as_str).unwrap_or("?"),
            rec.get("mode").and_then(Value::as_str).unwrap_or("?")
        ),
        "command" => {
            let line = rec.get("line").and_then(Value::as_str).unwrap_or("");
            let out = rec
                .get("outcome")
                .map(|o| {
                    o.get("outcome")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string()
                })
                .unwrap_or_default();
            if out.is_empty() {
                line.to_string()
            } else {
                format!("{line} -> {out}")
            }
        }
        "safety" => format!(
            "{} [{}]",
            rec.get("line").and_then(Value::as_str).unwrap_or(""),
            rec.get("verdict").and_then(Value::as_str).unwrap_or("?")
        ),
        "timing" => format!(
            "{}: total {} ms",
            rec.get("cmd").and_then(Value::as_str).unwrap_or("?"),
            rec.get("total_ms")
                .and_then(Value::as_f64)
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "-".into())
        ),
        other => format!(
            "{other} {}",
            rec.get("message").and_then(Value::as_str).unwrap_or("")
        ),
    }
}

/// Load one run for replay.
pub fn load_run(dir: &Path, id: &str) -> Option<RunDetail> {
    // Only plain directory names: never a path.
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return None;
    }
    let path = dir.join(id).join("trace.jsonl");
    let records = read_jsonl(&path);
    if records.is_empty() && !path.is_file() {
        return None;
    }
    let mut clocks = json!({});
    let events: Vec<ReplayEvent> = records
        .iter()
        .enumerate()
        .map(|(i, rec)| {
            if rec.get("kind").and_then(Value::as_str) == Some("timing") {
                if let Some(c) = rec.get("clocks") {
                    clocks = c.clone();
                }
            }
            ReplayEvent {
                seq: i + 1,
                ts_ms: rec.get("ts_ms").and_then(Value::as_u64).unwrap_or(0),
                kind: rec
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("event")
                    .to_string(),
                text: event_text(rec),
            }
        })
        .collect();
    Some(RunDetail {
        id: id.to_string(),
        events,
        clocks,
    })
}

fn median_p95(mut values: Vec<f64>) -> (Option<f64>, Option<f64>) {
    if values.is_empty() {
        return (None, None);
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = if values.len() % 2 == 0 {
        (values[values.len() / 2 - 1] + values[values.len() / 2]) / 2.0
    } else {
        values[values.len() / 2]
    };
    let p95_idx = ((values.len() as f64 - 1.0) * 0.95).round() as usize;
    (Some(median), Some(values[p95_idx.min(values.len() - 1)]))
}

/// Aggregate metrics over all runs.
pub fn metrics(dir: &Path) -> Metrics {
    let mut m = Metrics::default();
    let mut ttfa = Vec::new();
    for (_, path) in run_dirs(dir) {
        m.runs += 1;
        for rec in read_jsonl(&path) {
            match rec.get("kind").and_then(Value::as_str).unwrap_or("") {
                "command" => {
                    m.commands += 1;
                    let line = rec.get("line").and_then(Value::as_str).unwrap_or("");
                    let outcome = rec
                        .get("outcome")
                        .and_then(|o| o.get("outcome"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if line.starts_with("done") && outcome != "failed" {
                        m.done += 1;
                    }
                    if outcome == "refused" {
                        m.refused += 1;
                    }
                }
                "safety" => {
                    if rec.get("verdict").and_then(Value::as_str) == Some("block") {
                        m.blocked += 1;
                    }
                }
                "timing" => {
                    if let Some(t) = rec.get("ttfa_ms").and_then(Value::as_f64) {
                        ttfa.push(t);
                    }
                }
                _ => {}
            }
        }
    }
    let (median, p95) = median_p95(ttfa);
    m.median_ttfa_ms = median;
    m.p95_ttfa_ms = p95;
    m
}

/// The newest timing record's clocks, for the live panel.
pub fn latest_clocks(dir: &Path) -> Value {
    for (_, path) in run_dirs(dir) {
        for rec in read_jsonl(&path).into_iter().rev() {
            if rec.get("kind").and_then(Value::as_str) == Some("timing") {
                if let Some(c) = rec.get("clocks") {
                    return c.clone();
                }
            }
        }
    }
    json!({})
}

/// Per-model groups from the runs' `session` records.
pub fn compare(dir: &Path) -> Vec<CompareGroup> {
    use std::collections::BTreeMap;
    let mut groups: BTreeMap<String, (usize, usize, usize, Vec<f64>)> = BTreeMap::new();
    for (_, path) in run_dirs(dir) {
        let records = read_jsonl(&path);
        let model = records
            .iter()
            .find(|r| r.get("kind").and_then(Value::as_str) == Some("session"))
            .and_then(|r| r.get("provider"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let g = groups.entry(model).or_default();
        g.0 += 1;
        for rec in &records {
            match rec.get("kind").and_then(Value::as_str).unwrap_or("") {
                "command" => g.1 += 1,
                "safety" if rec.get("verdict").and_then(Value::as_str) == Some("block") => g.2 += 1,
                "timing" => {
                    if let Some(t) = rec.get("ttfa_ms").and_then(Value::as_f64) {
                        g.3.push(t);
                    }
                }
                _ => {}
            }
        }
    }
    groups
        .into_iter()
        .map(|(model, (runs, commands, blocked, ttfa))| CompareGroup {
            model,
            runs,
            commands,
            blocked,
            median_ttfa_ms: median_p95(ttfa).0,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// API handlers
// ---------------------------------------------------------------------------

async fn api_runs(State(s): State<Arc<DashboardState>>) -> Json<Value> {
    Json(json!({ "runs": list_runs(&s.runs_dir) }))
}

async fn api_replay(
    State(s): State<Arc<DashboardState>>,
    UrlPath(id): UrlPath<String>,
) -> Response {
    match load_run(&s.runs_dir, &id) {
        Some(run) => Json(run).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({"error": "no such run"}))).into_response(),
    }
}

async fn api_metrics(State(s): State<Arc<DashboardState>>) -> Json<Metrics> {
    Json(metrics(&s.runs_dir))
}

async fn api_compare(State(s): State<Arc<DashboardState>>) -> Json<Value> {
    Json(json!({ "groups": compare(&s.runs_dir) }))
}

async fn api_notes_get() -> Json<Value> {
    let notes = bluemoon_core::notes::AppNotes::open();
    Json(json!({ "apps": notes.all() }))
}

async fn api_notes_post(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let app = body.get("app").and_then(Value::as_str).unwrap_or_default();
    let text = body.get("text").and_then(Value::as_str).unwrap_or_default();
    let notes = bluemoon_core::notes::AppNotes::open();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if let Err(e) = notes.add(app, line) {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response();
        }
    }
    match notes.save() {
        Ok(()) => Json(json!({"ok": true, "app": app})).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
            .into_response(),
    }
}

async fn api_act(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let lines: Vec<String> = body
        .get("lines")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if lines.is_empty() || lines.len() > 12 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "lines must have 1..12 entries"})),
        )
            .into_response();
    }
    match s.desktop.act(&lines) {
        Ok(results) => Json(json!({"results": results})).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_task(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let text = body.get("text").and_then(Value::as_str).unwrap_or_default();
    if text.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "empty task"})),
        )
            .into_response();
    }
    let mode = body.get("mode").and_then(Value::as_str).map(str::to_string);
    match s.desktop.run_task(text, mode, None) {
        Ok(id) => Json(json!({"id": id, "message": format!("task {id} started")})).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

fn friendly_stt_error(e: &bluemoon_voice::SttError) -> String {
    match e {
        bluemoon_voice::SttError::Http { status: 429, .. } => {
            "Speech model hit its rate/daily limit (HTTP 429). Try again or switch speech model in Settings.".into()
        }
        bluemoon_voice::SttError::Http { status: 401 | 403, .. } => {
            "Speech provider rejected the API key. Check Settings -> Models.".into()
        }
        bluemoon_voice::SttError::Http { status, .. } => {
            format!("Speech service returned HTTP {status}. Try again.")
        }
        bluemoon_voice::SttError::KeyMissing(k) => {
            format!("Speech API key missing ({k}). Set it in Settings -> Models.")
        }
        other => {
            let s = other.to_string();
            let first = s.lines().next().unwrap_or(&s);
            if first.len() > 160 {
                format!("{}...", &first[..160])
            } else {
                first.to_string()
            }
        }
    }
}

async fn api_voice(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let body = body.map(|b| b.0).unwrap_or_else(|| json!({}));
    let max_seconds = body
        .get("max_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(2, 20);
    let auto_run = body
        .get("auto_run")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mode = body.get("mode").and_then(Value::as_str).map(str::to_string);

    let stt_spec = if s.cfg.model.stt.trim().is_empty() {
        "native"
    } else {
        s.cfg.model.stt.trim()
    };
    let stt = match bluemoon_voice::resolve_stt(stt_spec, &s.cfg) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": format!("Speech setup error ({stt_spec}): {e}")})),
            )
                .into_response();
        }
    };

    let rec = tokio::task::spawn_blocking(move || -> Result<(Vec<i16>, u32), String> {
        let mic =
            bluemoon_voice::MicCapture::start().map_err(|e| format!("Microphone error: {e}"))?;
        let rate = mic.rate();
        let mut vad = bluemoon_voice::EnergyVad::new(rate);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(max_seconds);
        let mut utterance: Vec<i16> = Vec::new();
        while std::time::Instant::now() < deadline {
            let Some(chunk) = mic.next_chunk(std::time::Duration::from_millis(250)) else {
                continue;
            };
            match vad.push(&chunk) {
                bluemoon_voice::VadEvent::Start => {}
                bluemoon_voice::VadEvent::Speech(u) => utterance = u,
                bluemoon_voice::VadEvent::End(u) => {
                    utterance = u;
                    break;
                }
                bluemoon_voice::VadEvent::Idle => {}
            }
        }
        if utterance.is_empty() {
            if let Some(u) = vad.flush() {
                utterance = u;
            }
        }
        Ok((utterance, rate))
    })
    .await;

    let (utterance, rate) = match rec {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response();
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("Voice capture task failed: {e}")})),
            )
                .into_response();
        }
    };

    if utterance.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": "No speech heard. Check microphone and speak clearly."})),
        )
            .into_response();
    }

    let primary_res = stt.transcribe(&utterance, rate).await;
    let transcript = match primary_res {
        Ok(t) if !t.trim().is_empty() => t.trim().to_string(),
        primary_other => {
            // If cloud STT failed or returned blank, fall back to offline Windows SAPI.
            let fallback = if stt_spec != "native" {
                bluemoon_voice::resolve_stt("native", &s.cfg)
                    .ok()
                    .map(|fb| async move { fb.transcribe(&utterance, rate).await })
            } else {
                None
            };
            if let Some(fut) = fallback {
                match fut.await {
                    Ok(t) if !t.trim().is_empty() => t.trim().to_string(),
                    _ => match primary_other {
                        Ok(_) => String::new(),
                        Err(e) => {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({"error": friendly_stt_error(&e)})),
                            )
                                .into_response();
                        }
                    },
                }
            } else {
                match primary_other {
                    Ok(_) => String::new(),
                    Err(e) => {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": friendly_stt_error(&e)})),
                        )
                            .into_response();
                    }
                }
            }
        }
    };

    if transcript.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": "Could not hear clear words. Try speaking again."})),
        )
            .into_response();
    }

    let task_id = if auto_run {
        match s.desktop.run_task(&transcript, mode, None) {
            Ok(id) => Some(id),
            Err(e) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e})))
                    .into_response();
            }
        }
    } else {
        None
    };

    Json(json!({
        "ok": true,
        "transcript": transcript,
        "task_id": task_id,
    }))
    .into_response()
}

async fn api_chat_clear(State(s): State<Arc<DashboardState>>, headers: HeaderMap) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    s.desktop.clear_chat();
    Json(json!({ "ok": true })).into_response()
}

async fn api_voice_settings_get(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    // The saved values, so that the form does not undo a change that waits
    // for a restart.
    let saved = crate::accounts::settings_file()
        .ok()
        .and_then(|file| std::fs::read_to_string(file).ok())
        .and_then(|text| BlueMoonConfig::parse(&text).ok());
    let cfg = saved.as_ref().unwrap_or(&s.cfg);
    Json(json!({
        "microphone": cfg.voice.microphone,
        "stt": cfg.model.stt,
        "language": cfg.voice.language,
        "guard_played_audio": cfg.voice.guard_played_audio,
        "prewarm_on_vad": cfg.voice.prewarm_on_vad,
        "pointer_tolerance_mode": cfg.safety.pointer_tolerance_mode,
        "pointer_tolerance_px": cfg.safety.pointer_tolerance_px,
    }))
    .into_response()
}

async fn api_voice_settings_post(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    match crate::accounts::settings_file()
        .and_then(|file| crate::accounts::save_voice(&file, &body))
    {
        Ok(()) => Json(json!({"ok": true, "restart_required": true})).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_windows(State(s): State<Arc<DashboardState>>) -> Json<Value> {
    Json(json!({
        "apps": s.desktop.running_apps(),
        "private_app": s.desktop.private_app(),
    }))
}

async fn api_frame(State(s): State<Arc<DashboardState>>, headers: HeaderMap) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let desktop = s.desktop.clone();
    let private_app = desktop.private_app();
    let res = tokio::task::spawn_blocking(move || desktop.observe()).await;
    match res {
        Ok(Ok(obs)) => Json(json!({
            "jpeg_b64": obs.jpeg_b64,
            "width": obs.width,
            "height": obs.height,
            "elements_count": obs.elements.len(),
            "private_app": private_app,
        }))
        .into_response(),
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("frame capture failed: {e}") })),
        )
            .into_response(),
    }
}

async fn api_steer(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let text = body.get("text").and_then(Value::as_str).unwrap_or_default();
    match s.desktop.steer(text) {
        Ok(message) => Json(json!({"ok": true, "message": message})).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_private(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let app = body.get("app").and_then(Value::as_str).map(str::to_string);
    match s.desktop.set_private_app(app) {
        Ok(selected) => Json(json!({
            "ok": true,
            "private_app": selected,
            "message": selected.as_deref().map(|a| format!("Private mode: only {a}")).unwrap_or_else(|| "Whole screen access".into()),
        }))
        .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_model(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let spec = body
        .get("planner")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match s.desktop.set_planner(spec) {
        Ok(selected) => Json(json!({
            "ok": true,
            "planner": selected,
            "message": format!("Switched AI model to {selected}"),
        }))
        .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_live_start(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let body = body.map(|b| b.0).unwrap_or_else(|| json!({}));
    let prompt = body.get("prompt").and_then(Value::as_str);
    let mode = body.get("mode").and_then(Value::as_str).map(str::to_string);
    match s.desktop.start_live(prompt, mode) {
        Ok(message) => {
            Json(json!({"ok": true, "live_active": true, "message": message})).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_live_stop(State(s): State<Arc<DashboardState>>, headers: HeaderMap) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    match s.desktop.stop_live() {
        Ok(()) => {
            Json(json!({"ok": true, "live_active": false, "message": "Live session stopped"}))
                .into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_stop(State(s): State<Arc<DashboardState>>, headers: HeaderMap) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    match s.desktop.stop() {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_dictation(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or_default();
    let (desktop, mode) = (s.desktop.clone(), mode.to_string());
    // The start waits for the microphone, so it must not hold a server thread.
    let result = tokio::task::spawn_blocking(move || desktop.set_dictation(&mode))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    match result {
        Ok(mode) => Json(json!({"ok": true, "mode": mode})).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

async fn api_mode(
    State(s): State<Arc<DashboardState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(deny) = require_auth(&headers, &s) {
        return deny;
    }
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or_default();
    match s.desktop.set_mode(mode) {
        Ok(message) => Json(json!({"ok": true, "message": message})).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

/// Live updates over WebSocket: the status snapshot every 2 s.
/// A browser names the page that opens a socket. Any website can try, so only
/// this page is permitted. Programs on this PC send no name.
fn is_own_page(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let from = origin.to_str().ok().and_then(|o| o.split_once("://"));
    matches!(
        (from, host),
        (Some((scheme, from)), Some(host))
            if (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                && from.eq_ignore_ascii_case(host)
    )
}

async fn ws(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    State(s): State<Arc<DashboardState>>,
) -> Response {
    if !is_own_page(&headers) {
        return (StatusCode::FORBIDDEN, "Open this page from Blue Moon.").into_response();
    }
    ws.on_upgrade(move |socket| ws_loop(socket, s))
}

async fn ws_loop(mut socket: WebSocket, s: Arc<DashboardState>) {
    let mut rx = s.desktop.subscribe_events();
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let snap = status_snapshot(&s);
                let payload = json!({
                    "kind": "status",
                    "data": snap,
                });
                if socket.send(WsMessage::Text(payload.to_string().into())).await.is_err() {
                    return;
                }
            }
            ev = async {
                match rx.as_mut() {
                    Some(r) => r.recv().await.ok(),
                    None => std::future::pending().await,
                }
            } => {
                if let Some(msg) = ev {
                    if socket.send(WsMessage::Text(msg.to_string().into())).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// tests: contrast, HTML audit, API integration
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // ---- contrast audit -------------------------------------------------

    fn parse_hex(color: &str) -> Option<(f64, f64, f64)> {
        let c = color.trim().trim_start_matches('#');
        if c.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&c[0..2], 16).ok()? as f64;
        let g = u8::from_str_radix(&c[2..4], 16).ok()? as f64;
        let b = u8::from_str_radix(&c[4..6], 16).ok()? as f64;
        Some((r, g, b))
    }

    fn luminance((r, g, b): (f64, f64, f64)) -> f64 {
        let lin = |c: f64| {
            let c = c / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    fn contrast(a: &str, b: &str) -> Option<f64> {
        let (la, lb) = (luminance(parse_hex(a)?), luminance(parse_hex(b)?));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        Some((hi + 0.05) / (lo + 0.05))
    }

    /// All `--var: #hex` pairs of a block (CSS comments stripped first).
    fn tokens_of(css: &str, selector: &str) -> std::collections::BTreeMap<String, String> {
        let mut out = std::collections::BTreeMap::new();
        let start = css
            .find(selector)
            .unwrap_or_else(|| panic!("no {selector} block"));
        let rest = &css[start..];
        // Skip past the selector itself: the first ':' belongs to it.
        let open = rest.find('{').unwrap_or(0) + 1;
        let rest = &rest[open..];
        let end = rest.find('}').unwrap_or(rest.len());
        let block = strip_comments(&rest[..end]);
        for decl in block.split(';') {
            let Some((name, value)) = decl.split_once(':') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();
            if name.starts_with("--") && value.starts_with('#') {
                out.insert(name.to_string(), value.to_string());
            }
        }
        out
    }

    fn strip_comments(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(start) = rest.find("/*") {
            out.push_str(&rest[..start]);
            match rest[start..].find("*/") {
                Some(end) => rest = &rest[start + end + 2..],
                None => {
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn audit_theme(name: &str, vars: &std::collections::BTreeMap<String, String>) {
        let get = |k: &str| {
            vars.get(k)
                .unwrap_or_else(|| panic!("{name}: missing {k}"))
                .clone()
        };
        let canvas = get("--bg-canvas");
        let surface = get("--bg-surface");
        // Normal text: 4.5:1 against both backgrounds it can sit on.
        for key in ["--text-primary", "--text-secondary", "--text-muted"] {
            for bg in [&canvas, &surface] {
                let ratio = contrast(&get(key), bg).unwrap();
                assert!(
                    ratio >= 4.5,
                    "{name}: {key} on {bg} is {ratio:.2}:1, needs 4.5"
                );
            }
        }
        // Meaningful UI (focus borders, accents, state dots): 3:1.
        for key in [
            "--accent-primary",
            "--border-strong",
            "--state-danger",
            "--state-done",
            "--state-paused",
        ] {
            let ratio = contrast(&get(key), &canvas).unwrap();
            assert!(
                ratio >= 3.0,
                "{name}: {key} on canvas is {ratio:.2}:1, needs 3.0"
            );
        }
    }

    #[test]
    fn design_tokens_meet_wcag_aa_contrast_in_both_themes() {
        let css =
            String::from_utf8_lossy(&Ui::get("tokens.css").expect("tokens.css").data).into_owned();
        audit_theme("dark", &tokens_of(&css, ":root {"));
        audit_theme("light", &tokens_of(&css, "[data-theme=\"light\"] {"));
    }

    // ---- HTML/ARIA/zero-CDN audit ---------------------------------------

    fn ui_file(name: &str) -> String {
        String::from_utf8_lossy(
            &Ui::get(name)
                .unwrap_or_else(|| panic!("{name} missing"))
                .data,
        )
        .into_owned()
    }

    #[test]
    fn no_external_urls_anywhere_in_the_bundle() {
        for file in ["index.html", "app.css", "app.js", "tokens.css"] {
            // The SVG XML namespace is an identifier, never a fetched URL.
            let text = ui_file(file).replace("http://www.w3.org/2000/svg", "");
            assert!(!text.contains("http://"), "{file} has an http:// reference");
            assert!(
                !text.contains("https://"),
                "{file} has an https:// reference"
            );
            assert!(!text.contains("cdn."), "{file} reaches for a CDN");
        }
    }

    #[test]
    fn landmarks_and_aria_live_regions_exist() {
        let html = ui_file("index.html");
        for needle in ["<header", "<nav", "<main", "<aside", "<section", "<dialog"] {
            assert!(html.contains(needle), "missing landmark {needle}");
        }
        assert!(
            html.contains("aria-live=\"polite\""),
            "no polite live region"
        );
        assert!(
            html.contains("aria-live=\"assertive\""),
            "no assertive live region for safety"
        );
        assert!(html.contains("aria-label"), "icon buttons must be labeled");
        assert!(
            html.contains("role=\"tablist\""),
            "the mode switch needs a tablist"
        );
        assert!(html.contains("<label"), "form controls need labels");
    }

    #[test]
    fn css_covers_focus_motion_and_forced_colors() {
        let css = ui_file("app.css");
        for needle in [
            ":focus-visible",
            "@media (prefers-reduced-motion: reduce)",
            "@media (forced-colors: active)",
            "repeat(12, minmax(0, 1fr))",
            "max-width: 639px",
            "max-width: 1023px",
            "overflow-x: hidden",
        ] {
            assert!(css.contains(needle), "app.css is missing {needle}");
        }
        // Never kill the focus outline globally.
        assert!(!css.contains("outline: none") || css.contains(":focus-visible"));
        assert!(css.contains(":focus-visible"));
    }

    #[test]
    fn js_uses_raf_batching_and_no_eval() {
        let js = ui_file("app.js");
        assert!(
            js.contains("requestAnimationFrame"),
            "updates must be batched into a frame"
        );
        assert!(!js.contains("eval("), "no eval");
        assert!(!js.contains("document.write"), "no document.write");
        assert!(
            js.contains("ArrowLeft"),
            "segmented control needs arrow-key navigation"
        );
    }

    #[test]
    fn each_page_stays_inside_its_budget() {
        let is_connect = |f: &str| f.starts_with("connect.") || f.starts_with("logos/");
        let studio = bundle_bytes(|f| !is_connect(f));
        let connect = bundle_bytes(is_connect);
        assert!((1..150 * 1024).contains(&studio), "studio: {studio} bytes");
        assert!(
            (1..56 * 1024).contains(&connect),
            "connect: {connect} bytes"
        );
    }

    // ---- API integration over real JSONL fixtures ------------------------

    fn fixture_runs() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, lines: &[&str]| {
            let run = dir.path().join(name);
            std::fs::create_dir_all(&run).unwrap();
            std::fs::write(run.join("trace.jsonl"), lines.join("\n") + "\n").unwrap();
        };
        write(
            "s_002",
            &[
                r#"{"ts_ms":10,"session":"s_002","kind":"session","task":"open notepad","provider":"ollama:qwen2.5-vl","mode":"dry-run"}"#,
                r#"{"ts_ms":11,"session":"s_002","kind":"command","line":"click 10 10","outcome":{"outcome":"planned"}}"#,
                r#"{"ts_ms":12,"session":"s_002","kind":"timing","cmd":"click","clocks":{"observe":4.0,"infer":80.0,"dispatch":0.5},"total_ms":84.5,"ttfa_ms":84.5}"#,
                r#"{"ts_ms":13,"session":"s_002","kind":"safety","line":"type \"send the email\"","verdict":"confirm","risk":1.0}"#,
            ],
        );
        write(
            "s_001",
            &[
                r#"{"ts_ms":1,"session":"s_001","kind":"session","task":"x","provider":"openrouter:anthropic/claude","mode":"dry-run"}"#,
                r#"{"ts_ms":2,"session":"s_001","kind":"command","line":"done \"ok\"","outcome":{"outcome":"ran"}}"#,
                r#"{"ts_ms":3,"session":"s_001","kind":"safety","line":"type \"rm -rf /\"","verdict":"block"}"#,
                r#"{"ts_ms":4,"session":"s_001","kind":"timing","cmd":"click","clocks":{"observe":2.0,"infer":200.0,"dispatch":1.0},"total_ms":203.0,"ttfa_ms":203.0}"#,
            ],
        );
        dir
    }

    #[test]
    fn list_and_load_runs() {
        let dir = fixture_runs();
        let runs = list_runs(dir.path());
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].id, "s_002"); // newest first
        assert_eq!(runs[0].events, 4);

        let run = load_run(dir.path(), "s_002").unwrap();
        assert_eq!(run.events.len(), 4);
        assert_eq!(run.events[0].seq, 1);
        assert!(run.events[0].text.contains("open notepad"));
        assert!(run.events[1].text.contains("click 10 10"));
        assert_eq!(run.clocks["infer"], 80.0);
    }

    #[test]
    fn replay_ids_can_never_escape_the_runs_dir() {
        let dir = fixture_runs();
        assert!(load_run(dir.path(), "..\\..\\secret").is_none());
        assert!(load_run(dir.path(), "s_002/../../etc").is_none());
        assert!(load_run(dir.path(), "missing").is_none());
    }

    #[test]
    fn metrics_are_real_aggregates() {
        let dir = fixture_runs();
        let m = metrics(dir.path());
        assert_eq!(m.runs, 2);
        assert_eq!(m.commands, 2);
        assert_eq!(m.done, 1);
        assert_eq!(m.blocked, 1);
        // ttfa values 84.5 and 203.0 -> median 143.75, p95 ~ 203
        assert!((m.median_ttfa_ms.unwrap() - 143.75).abs() < 1e-6);
        assert!((m.p95_ttfa_ms.unwrap() - 203.0).abs() < 1e-6);
    }

    #[test]
    fn compare_groups_by_model() {
        let dir = fixture_runs();
        let groups = compare(dir.path());
        assert_eq!(groups.len(), 2);
        let ollama = groups
            .iter()
            .find(|g| g.model.starts_with("ollama"))
            .unwrap();
        assert_eq!(ollama.runs, 1);
        assert_eq!(ollama.commands, 1);
    }

    #[test]
    fn empty_runs_dir_is_graceful() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list_runs(dir.path()).is_empty());
        let m = metrics(dir.path());
        assert_eq!(m.runs, 0);
        assert_eq!(m.median_ttfa_ms, None);
        assert_eq!(latest_clocks(dir.path()), json!({}));
    }

    #[test]
    fn disclosure_is_plain_and_accurate() {
        let mut cfg = BlueMoonConfig::default();
        cfg.model.planner = "ollama:qwen2.5-vl".into();
        assert_eq!(
            disclosure(&cfg, Mode::DryRun, None, false),
            ("Ready (nothing sent)".into(), "none")
        );
        assert!(disclosure(&cfg, Mode::Background, None, true)
            .0
            .starts_with("Local only -> Ollama"));
        cfg.model.planner = "openrouter:anthropic/claude-sonnet-4.6".into();
        let (text, vis) = disclosure(&cfg, Mode::Drive, None, true);
        assert!(text.contains("OpenRouter"), "{text}");
        assert_eq!(vis, "cloud");
        cfg.model.planner = "fake:demo".into();
        assert_eq!(
            disclosure(&cfg, Mode::DryRun, None, false).0,
            "Demo mode (offline)"
        );
        cfg.model.planner = "ollama:qwen2.5-vl".into();
        assert_eq!(
            disclosure(&cfg, Mode::Guide, None, false).0,
            "Guide (points, never acts)"
        );
        let (text, vis) = disclosure(&cfg, Mode::Background, Some("Notepad"), true);
        assert!(text.starts_with("Private: Notepad"), "{text}");
        assert_eq!(vis, "private");
    }

    // ---- browser-facing HTTP behavior -----------------------------------

    use crate::tests::FakeDesktop;

    fn state(dir: &Path) -> Arc<DashboardState> {
        Arc::new(DashboardState {
            desktop: Arc::new(FakeDesktop::default()),
            token: "test-token".into(),
            runs_dir: dir.to_path_buf(),
            cfg: BlueMoonConfig::default(),
        })
    }

    async fn body_string(resp: Response) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[tokio::test]
    async fn other_host_names_get_nothing() {
        use tower::ServiceExt;
        for (host, status) in [
            ("127.0.0.1:8765", StatusCode::OK),
            ("localhost:8765", StatusCode::OK),
            ("[::1]:8765", StatusCode::OK),
            ("evil.example:8765", StatusCode::FORBIDDEN),
            ("127.0.0.1.evil.example", StatusCode::FORBIDDEN),
        ] {
            let dir = fixture_runs();
            let request = axum::http::Request::builder()
                .uri("/connect")
                .header("host", host)
                .body(axum::body::Body::empty())
                .unwrap();
            let answer = router(state(dir.path())).oneshot(request).await.unwrap();
            assert_eq!(answer.status(), status, "{host}");
        }
    }

    #[test]
    fn another_website_gets_no_events() {
        let with = |origin: Option<&str>| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, "127.0.0.1:8765".parse().unwrap());
            if let Some(origin) = origin {
                headers.insert(header::ORIGIN, origin.parse().unwrap());
            }
            is_own_page(&headers)
        };
        assert!(with(None));
        assert!(with(Some("http://127.0.0.1:8765")));
        assert!(with(Some("HTTP://127.0.0.1:8765")));
        assert!(!with(Some("ftp://127.0.0.1:8765")));
        assert!(!with(Some("foo://127.0.0.1:8765")));
        assert!(!with(Some("https://evil.example")));
        assert!(!with(Some("http://localhost:3000")));
        assert!(!with(Some("null")));
    }

    #[tokio::test]
    async fn index_serves_the_ui() {
        use tower::ServiceExt;
        let dir = fixture_runs();
        let app = router(state(dir.path()));
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_string(resp).await;
        assert!(body.contains("<main"));
        assert!(body.contains("app.js"));
    }

    #[tokio::test]
    async fn assets_have_correct_types() {
        use tower::ServiceExt;
        let dir = fixture_runs();
        let app = router(state(dir.path()));
        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/assets/app.css")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "text/css; charset=utf-8"
        );
    }

    #[tokio::test]
    async fn mutating_routes_require_the_token() {
        use tower::ServiceExt;
        let dir = fixture_runs();
        let app = router(state(dir.path()));
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/stop")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/stop")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, "Bearer test-token")
                    .body(axum::body::Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        for uri in [
            "/api/voice",
            "/api/steer",
            "/api/private",
            "/api/model",
            "/api/live/start",
            "/api/live/stop",
        ] {
            let unauth = router(state(dir.path()))
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(axum::body::Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                unauth.status(),
                StatusCode::UNAUTHORIZED,
                "{uri} must require auth"
            );
        }
    }

    #[tokio::test]
    async fn voice_settings_need_the_token_and_a_small_body() {
        use tower::ServiceExt;
        let dir = fixture_runs();
        // No case here gets as far as the settings file.
        for (token, body, status) in [
            (None, "{}".to_string(), StatusCode::UNAUTHORIZED),
            (Some("wrong"), "{}".to_string(), StatusCode::UNAUTHORIZED),
            (
                Some("test-token"),
                format!("{{\"microphone\":\"{}\"}}", "x".repeat(5000)),
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
        ] {
            let mut request = axum::http::Request::builder()
                .method("POST")
                .uri("/api/voice/settings")
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(token) = token {
                request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
            }
            let request = request.body(axum::body::Body::from(body)).unwrap();
            let answer = router(state(dir.path())).oneshot(request).await.unwrap();
            assert_eq!(answer.status(), status);
        }
    }

    #[tokio::test]
    async fn runs_and_replay_endpoints_answer_json() {
        use tower::ServiceExt;
        let dir = fixture_runs();
        let app = router(state(dir.path()));
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/runs")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = body_string(resp).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["runs"].as_array().unwrap().len(), 2);

        let resp = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/replay/s_002")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: Value = serde_json::from_str(&body_string(resp).await).unwrap();
        assert_eq!(v["id"], "s_002");
        assert!(v["events"].as_array().unwrap().len() >= 4);
    }
}
