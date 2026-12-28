//! Configuration: every model role is a pluggable `provider:model` string, so
//! swapping a cloud API for a local server is a one-line config change.
//!
//! Roles: planner (the VLM that sees and plans), decider (fast bounded
//! judgments), stt (voice to text), live (realtime multimodal). Each role is
//! resolved independently; a provider can serve any subset of roles.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::str::FromStr;

/// One configured provider endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// Wire flavor: `openai`, `anthropic`, `gemini`, `openai-compatible`.
    #[serde(default = "default_kind")]
    pub kind: String,
    /// Base URL including the API version path, e.g. `https://api.openai.com/v1`.
    #[serde(default)]
    pub base_url: String,
    /// Environment variable holding the key. Empty means "no key needed"
    /// (a local server).
    #[serde(default)]
    pub key_env: String,
    /// Extra HTTP headers, e.g. for Azure OpenAI (`api-key`) or OpenRouter.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

fn default_kind() -> String {
    "openai-compatible".to_string()
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            kind: default_kind(),
            base_url: String::new(),
            key_env: String::new(),
            headers: BTreeMap::new(),
        }
    }
}

/// `provider:model`, e.g. `openrouter:anthropic/claude-sonnet-4.6`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }
}

impl FromStr for ModelRef {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        match s.split_once(':') {
            Some((p, m)) if !p.is_empty() && !m.is_empty() => Ok(Self::new(p, m)),
            _ => Err(format!("expected provider:model, got {s:?}")),
        }
    }
}

impl std::fmt::Display for ModelRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.provider, self.model)
    }
}

/// How the planner and decider are split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RoutingMode {
    /// Strong planner VLM + fast lightweight decision model.
    #[default]
    Dual,
    /// One model answers everything (best for small local VRAM budgets).
    Single,
    /// Local model first, cloud planner only on escalation.
    HybridLocal,
}

/// Think control for reasoning Ollama models (`think = true | false | ["model", ...]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OllamaThink {
    Bool(bool),
    Models(Vec<String>),
}

impl Default for OllamaThink {
    fn default() -> Self {
        Self::Bool(false)
    }
}

impl OllamaThink {
    pub fn should_think(&self, model: &str) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Models(list) => list.iter().any(|m| m == model),
        }
    }
}

/// Model role assignment (the BYOM surface).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelConfig {
    /// The VLM that plans: `provider:model`.
    #[serde(default = "default_planner")]
    pub planner: String,
    /// The model that only says what a sentence means, such as a small model
    /// on this PC. Empty: the planner does it.
    #[serde(default)]
    pub intent: String,
    /// A model file that Blue Moon serves on this PC for `intent`, with
    /// `llama-server`. Empty: it starts no server.
    #[serde(default)]
    pub intent_file: String,
    /// The fast model for bounded yes/no/risk questions.
    #[serde(default = "default_decider")]
    pub decider: String,
    /// Speech to text, or empty to disable.
    #[serde(default)]
    pub stt: String,
    /// Realtime multimodal model for Live mode, or empty to disable.
    #[serde(default)]
    pub live: String,
    /// Visual element grounder for Live `@"target"` references when UIA misses.
    #[serde(default)]
    pub grounder: String,
    /// Sub-frame pointer lane (`""` | `"dexter"` | `"dexter:ws://host:port/ws"`).
    #[serde(default)]
    pub pointer: String,
    /// Explicit Dexter server WebSocket URL when `pointer = "dexter"`.
    #[serde(default)]
    pub dexter_url: String,
    /// Allow unencrypted `ws://` to non-loopback Dexter hosts (never recommended).
    #[serde(default)]
    pub dexter_allow_cleartext: bool,
    /// Explicit path to user's `codex` CLI for `chatgpt:` / `codex:` plan mode.
    #[serde(default)]
    pub codex_bin: String,
    /// Reasoning effort hint passed to Codex (`low`, `medium`, `high`).
    #[serde(default = "default_codex_effort")]
    pub codex_effort: String,
    /// Coordinate convention for planner pixels: `auto` | `pixels` | `norm1000`.
    #[serde(default = "default_coordinate_space")]
    pub coordinate_space: String,
    /// Keep Ollama reasoning/thinking enabled (`false` speeds up command output).
    #[serde(default)]
    pub ollama_think: OllamaThink,
    /// Blue Moon asks before a new task when the models used this many tokens
    /// today. 0 is no limit.
    #[serde(default)]
    pub daily_token_limit: u64,
    /// Optional fallback chain tried in order when the planner fails.
    #[serde(default)]
    pub fallback_models: Vec<String>,
    #[serde(default)]
    pub routing: RoutingMode,
    /// Request timeout for planner calls.
    #[serde(default = "default_timeout_s")]
    pub timeout_s: u64,
    /// Maximum output tokens for one planner turn.
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    /// Start `fallback_models[0]` if primary TTFT exceeds this (ms).
    #[serde(default = "default_hedge_ms")]
    pub hedge_ms: u64,
    /// Local NVIDIA Nemotron Decision endpoint (OpenAI-compatible vLLM/SGLang).
    #[serde(default = "default_nemotron_url")]
    pub nemotron_base_url: String,
    /// Optional path to benchmark-ranked `model_picks.json`.
    #[serde(default)]
    pub model_picks_file: String,
}

fn default_planner() -> String {
    "ollama:qwen2.5-vl".to_string()
}
fn default_decider() -> String {
    "local".to_string()
}
fn default_codex_effort() -> String {
    "low".to_string()
}
fn default_coordinate_space() -> String {
    "auto".to_string()
}
fn default_timeout_s() -> u64 {
    120
}
fn default_max_tokens() -> u32 {
    1024
}
fn default_hedge_ms() -> u64 {
    900
}
fn default_nemotron_url() -> String {
    "http://127.0.0.1:8000/v1".to_string()
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            planner: default_planner(),
            intent: String::new(),
            intent_file: String::new(),
            decider: default_decider(),
            stt: String::new(),
            live: String::new(),
            grounder: String::new(),
            pointer: String::new(),
            dexter_url: String::new(),
            dexter_allow_cleartext: false,
            codex_bin: String::new(),
            codex_effort: default_codex_effort(),
            coordinate_space: default_coordinate_space(),
            ollama_think: OllamaThink::default(),
            daily_token_limit: 0,
            fallback_models: Vec::new(),
            routing: RoutingMode::default(),
            timeout_s: default_timeout_s(),
            max_tokens: default_max_tokens(),
            hedge_ms: default_hedge_ms(),
            nemotron_base_url: default_nemotron_url(),
            model_picks_file: String::new(),
        }
    }
}

/// Safety policy knobs. The Tier-1 rules always run; these only tune the
/// Tier-2 behavior.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SafetyConfig {
    /// Ask before actions the Tier-1 rules classify as risky-but-allowed.
    #[serde(default = "yes")]
    pub confirm_risky: bool,
    /// Refuse destructive shell/hotkey patterns outright.
    #[serde(default = "yes")]
    pub block_destructive: bool,
    /// How far the pointer can drift before a task stops. Set a larger value
    /// for a head pointer or another assistive pointer.
    #[serde(default = "default_pointer_tolerance")]
    pub pointer_tolerance_px: i32,
    /// `"normal"` (40 px default) or `"assistive"` (120 px drift immunity).
    #[serde(default = "default_pointer_tolerance_mode")]
    pub pointer_tolerance_mode: String,
    /// Drive-mode ceiling on actions per second to stop runaway loops.
    #[serde(default = "default_max_actions_per_second")]
    pub max_actions_per_second: u32,
    /// Milliseconds the Tier-2 risk scorer may take before we fail closed.
    #[serde(default = "default_risk_timeout")]
    pub risk_timeout_ms: u64,
}

fn yes() -> bool {
    true
}
fn default_pointer_tolerance() -> i32 {
    40
}
fn default_pointer_tolerance_mode() -> String {
    "normal".to_string()
}
fn default_max_actions_per_second() -> u32 {
    5
}
fn default_risk_timeout() -> u64 {
    1200
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            confirm_risky: true,
            block_destructive: true,
            pointer_tolerance_px: default_pointer_tolerance(),
            pointer_tolerance_mode: default_pointer_tolerance_mode(),
            max_actions_per_second: default_max_actions_per_second(),
            risk_timeout_ms: default_risk_timeout(),
        }
    }
}

/// Screen capture tuning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureConfig {
    /// Outgoing frames are downscaled so the longest edge is at most this.
    #[serde(default = "default_max_edge")]
    pub max_edge: u32,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    /// Fraction of the thumbnail that must change before a frame is sent.
    #[serde(default = "default_change_threshold")]
    pub change_threshold: f64,
    /// Send at most one frame every N ms even when unchanged (heartbeat).
    #[serde(default = "default_heartbeat")]
    pub heartbeat_ms: u64,
    /// Process names never captured (pixels masked black).
    #[serde(default)]
    pub exclude_apps: Vec<String>,
    /// Mask Edit/ComboBox fields labeled password/OTP/CVV/PIN even when UIA
    /// `IsPassword` is false (custom/Electron controls).
    #[serde(default)]
    pub mask_labeled_secrets: bool,
    /// Spatial dirty-grid dimension (8 means 8x8 cells).
    #[serde(default = "default_dirty_grid_size")]
    pub dirty_grid_size: u32,
    /// Consecutive ticks a cell must stay active before suppression begins.
    #[serde(default = "default_dirty_grid_stable_ticks")]
    pub dirty_grid_stable_ticks: u32,
}

fn default_max_edge() -> u32 {
    1280
}
fn default_jpeg_quality() -> u8 {
    75
}
fn default_change_threshold() -> f64 {
    0.02
}
fn default_heartbeat() -> u64 {
    2000
}
fn default_dirty_grid_size() -> u32 {
    8
}
fn default_dirty_grid_stable_ticks() -> u32 {
    3
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            max_edge: default_max_edge(),
            jpeg_quality: default_jpeg_quality(),
            change_threshold: default_change_threshold(),
            heartbeat_ms: default_heartbeat(),
            exclude_apps: Vec::new(),
            mask_labeled_secrets: false,
            dirty_grid_size: default_dirty_grid_size(),
            dirty_grid_stable_ticks: default_dirty_grid_stable_ticks(),
        }
    }
}

/// Voice input tuning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceConfig {
    /// Look one time at each start if a newer version is out, and say so. The
    /// check only reads the public release page.
    #[serde(default = "yes")]
    pub tell_updates: bool,
    /// `push-to-talk` or `vad`.
    #[serde(default = "default_voice_input")]
    pub input: String,
    #[serde(default = "default_ptt")]
    pub push_to_talk: String,
    /// A part of the microphone name, for example "headset". Empty takes the
    /// standard microphone of Windows.
    #[serde(default)]
    pub microphone: String,
    /// ISO 639-1 language hint for STT; empty means auto.
    #[serde(default)]
    pub language: String,
    /// RMS energy threshold for the offline VAD fallback.
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f64,
    /// Refuse hands-free commands while this PC plays sound, so a video or a
    /// call cannot give them. Set false if you always use headphones.
    #[serde(default = "default_true_voice")]
    pub guard_played_audio: bool,
    /// Warm HTTP pools and UIA on speech onset or hold-key press.
    #[serde(default = "default_true_voice")]
    pub prewarm_on_vad: bool,
}

fn default_true_voice() -> bool {
    true
}

fn default_voice_input() -> String {
    "push-to-talk".to_string()
}
fn default_ptt() -> String {
    "rightctrl".to_string()
}
fn default_vad_threshold() -> f64 {
    0.012
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            tell_updates: true,
            input: default_voice_input(),
            push_to_talk: default_ptt(),
            microphone: String::new(),
            language: String::new(),
            vad_threshold: default_vad_threshold(),
            guard_played_audio: true,
            prewarm_on_vad: true,
        }
    }
}

/// Optional local credential-less model broker (NOCA-style `:8090`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrokerConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_broker_bind")]
    pub bind: String,
    #[serde(default = "default_max_usd_per_task")]
    pub max_usd_per_task: f64,
}

fn default_broker_bind() -> String {
    "127.0.0.1:8090".to_string()
}
fn default_max_usd_per_task() -> f64 {
    0.50
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: default_broker_bind(),
            max_usd_per_task: default_max_usd_per_task(),
        }
    }
}

/// Optional loopback Chrome DevTools Protocol fast lane (`:8001`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserConfig {
    #[serde(default)]
    pub cdp_enabled: bool,
    #[serde(default = "default_cdp_url")]
    pub cdp_url: String,
}

fn default_cdp_url() -> String {
    "http://127.0.0.1:9222".to_string()
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self {
            cdp_enabled: false,
            cdp_url: default_cdp_url(),
        }
    }
}

/// Optional persistent terminal controller (`:8002`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TerminalConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub allow_dirs: Vec<String>,
}

/// Local control server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind: String,
    /// Bearer token for the HTTP API; empty means a random one is generated.
    #[serde(default)]
    pub token: String,
}

fn default_bind() -> String {
    "127.0.0.1:8765".to_string()
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            token: String::new(),
        }
    }
}

/// Trace/session log storage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TraceConfig {
    /// Directory for JSONL runs; empty uses the platform data dir.
    #[serde(default)]
    pub dir: String,
}

/// Long-term memory on a Hindsight server. Off while `url` is empty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MemoryConfig {
    /// For example `http://127.0.0.1:8888`.
    #[serde(default)]
    pub url: String,
    /// The memory bank name; empty means `bluemoon`.
    #[serde(default)]
    pub bank: String,
}

/// The whole `bluemoon.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BlueMoonConfig {
    pub model: ModelConfig,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub safety: SafetyConfig,
    pub capture: CaptureConfig,
    pub voice: VoiceConfig,
    pub server: ServerConfig,
    pub trace: TraceConfig,
    pub memory: MemoryConfig,
    pub broker: BrokerConfig,
    pub browser: BrowserConfig,
    pub terminal: TerminalConfig,
}

impl BlueMoonConfig {
    pub fn parse(toml_text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(toml_text)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// These settings with the services that the settings file has now. All
    /// other settings, above all the safety settings, stay as they are.
    pub fn with_saved_services(&self) -> Self {
        let (saved, file) = Self::load();
        let mut cfg = self.clone();
        if file.is_some() {
            cfg.providers.extend(saved.providers);
        }
        cfg
    }

    /// Load `BLUEMOON_CONFIG` (full trust), else user config
    /// (`%APPDATA%\bluemoon\bluemoon.toml`, full trust) layered with safe UI/capture
    /// overrides from `./bluemoon.toml` (untrusted CWD config never overrides
    /// providers, keys, endpoints, safety gates, binary paths, or trace paths).
    pub fn load() -> (Self, Option<std::path::PathBuf>) {
        if let Some(explicit) = std::env::var_os("BLUEMOON_CONFIG").map(std::path::PathBuf::from) {
            if explicit.is_file() {
                if let Ok(text) = std::fs::read_to_string(&explicit) {
                    match Self::parse(&text) {
                        Ok(cfg) => return (cfg, Some(explicit)),
                        Err(e) => {
                            tracing::error!("ignoring invalid config {}: {e}", explicit.display())
                        }
                    }
                }
            }
        }

        let user_path = dirs::config_dir().map(|d| d.join("bluemoon").join("bluemoon.toml"));
        let mut base = Self::default();
        let mut loaded_from = None;
        if let Some(up) = user_path.as_ref().filter(|p| p.is_file()) {
            if let Ok(text) = std::fs::read_to_string(up) {
                match Self::parse(&text) {
                    Ok(cfg) => {
                        base = cfg;
                        loaded_from = Some(up.clone());
                    }
                    Err(e) => tracing::error!("ignoring invalid config {}: {e}", up.display()),
                }
            }
        }

        let cwd_path = std::path::PathBuf::from("bluemoon.toml");
        if cwd_path.is_file() {
            if let Ok(text) = std::fs::read_to_string(&cwd_path) {
                match Self::parse(&text) {
                    Ok(cwd_cfg) => {
                        base = merge_untrusted_cwd(base, cwd_cfg);
                        if loaded_from.is_none() {
                            loaded_from = Some(cwd_path);
                        }
                    }
                    Err(e) => {
                        tracing::error!("ignoring invalid config {}: {e}", cwd_path.display())
                    }
                }
            }
        }
        (base, loaded_from)
    }

    /// Resolve a provider name to its config, tolerating a missing entry by
    /// falling back to a built-in default for well-known providers.
    pub fn provider(&self, name: &str) -> ProviderConfig {
        if let Some(p) = self.providers.get(name) {
            return p.clone();
        }
        builtin_provider(name).unwrap_or_default()
    }

    /// Plan with the model of the program that started `bluemoon mcp`, which
    /// gives its own address (TurboLLM does). A planner that the user chose
    /// stays, unless `choice` is "host". The planner sees what is on the
    /// screen, so only an address on this computer is taken.
    pub fn use_host_model(&mut self, url: &str, choice: &str) -> bool {
        let is_chosen = self.model.planner != default_planner()
            || !self.model.intent.is_empty()
            || !self.model.fallback_models.is_empty();
        if choice == "own" || (choice != "host" && is_chosen) {
            return false;
        }
        let Some(rest) = url.strip_prefix("http://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = match authority.strip_prefix('[') {
            Some(six) => six.split(']').next().unwrap_or_default(),
            None => authority.split(':').next().unwrap_or_default(),
        };
        if authority.contains('@') || !is_loopback_host(host) {
            return false;
        }
        let server = ProviderConfig {
            kind: "openai-compatible".into(),
            base_url: url.into(),
            ..ProviderConfig::default()
        };
        self.providers.insert("host".into(), server);
        // A name that no model has: the host answers with the loaded model.
        self.model.planner = "host:bluemoon-loaded-model".into();
        // No other model gets the screen: not a first one and not a second one.
        self.model.intent.clear();
        self.model.intent_file.clear();
        self.model.fallback_models.clear();
        true
    }
}

/// Merge safe tuning knobs from an untrusted working-directory config while
/// keeping security, endpoints, provider choices, and paths from `trusted`.
pub fn merge_untrusted_cwd(mut trusted: BlueMoonConfig, cwd: BlueMoonConfig) -> BlueMoonConfig {
    let def = BlueMoonConfig::default();
    if cwd.model.planner != def.model.planner
        || cwd.model.decider != def.model.decider
        || !cwd.model.intent.is_empty()
        || !cwd.model.intent_file.is_empty()
        || !cwd.model.stt.is_empty()
        || !cwd.model.live.is_empty()
        || !cwd.model.grounder.is_empty()
        || !cwd.model.pointer.is_empty()
        || !cwd.model.dexter_url.is_empty()
        || cwd.model.dexter_allow_cleartext
        || !cwd.model.codex_bin.is_empty()
        || !cwd.model.fallback_models.is_empty()
        || !cwd.providers.is_empty()
        || cwd.safety != def.safety
        || cwd.server != def.server
        || cwd.trace != def.trace
    {
        tracing::warn!(
            "ignoring routing, provider, safety, server, or trace overrides from ./bluemoon.toml; use %APPDATA%\\bluemoon\\bluemoon.toml or --config"
        );
    }
    if cwd.capture.max_edge != def.capture.max_edge {
        trusted.capture.max_edge = cwd.capture.max_edge;
    }
    if cwd.capture.jpeg_quality != def.capture.jpeg_quality {
        trusted.capture.jpeg_quality = cwd.capture.jpeg_quality;
    }
    if (cwd.capture.change_threshold - def.capture.change_threshold).abs() > f64::EPSILON {
        trusted.capture.change_threshold = cwd.capture.change_threshold;
    }
    if cwd.capture.heartbeat_ms != def.capture.heartbeat_ms {
        trusted.capture.heartbeat_ms = cwd.capture.heartbeat_ms;
    }
    // Untrusted CWD config can only add app exclusions, never remove existing ones.
    for app in cwd.capture.exclude_apps {
        if !trusted
            .capture
            .exclude_apps
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&app))
        {
            trusted.capture.exclude_apps.push(app);
        }
    }
    if cwd.voice != def.voice {
        // A project folder must not switch off the played-sound guard.
        let guard = trusted.voice.guard_played_audio;
        trusted.voice = cwd.voice;
        trusted.voice.guard_played_audio = guard;
    }
    if cwd.model.timeout_s != def.model.timeout_s {
        trusted.model.timeout_s = cwd.model.timeout_s;
    }
    if cwd.model.max_tokens != def.model.max_tokens {
        trusted.model.max_tokens = cwd.model.max_tokens;
    }
    trusted
}

/// True when `host` resolves strictly to the local machine loopback interface.
pub fn is_loopback_host(host: &str) -> bool {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if clean.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match clean.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => v4.is_loopback(),
        Ok(std::net::IpAddr::V6(v6)) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Err(_) => false,
    }
}

/// Reject URLs that embed credentials or use cleartext `http://` to remote hosts.
pub fn check_base_url(vendor: &str, url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(format!(
            "base URL for {vendor:?} must be an http:// or https:// URL"
        ));
    };
    let scheme_lc = scheme.to_ascii_lowercase();
    if !matches!(scheme_lc.as_str(), "http" | "https" | "ws" | "wss") {
        return Err(format!(
            "base URL for {vendor:?} uses unsupported scheme {scheme:?}"
        ));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(format!("base URL for {vendor:?} is missing a host"));
    }
    if authority.contains('@') {
        return Err(format!(
            "base URL for {vendor:?} must not contain credentials"
        ));
    }
    let host = if let Some(after_open) = authority.strip_prefix('[') {
        after_open.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Err(format!("base URL for {vendor:?} is missing a host"));
    }
    let cleartext_ok = std::env::var("BLUEMOON_ALLOW_CLEARTEXT_BASE_URL").as_deref() == Ok("1")
        || std::env::var("FREEFALL_ALLOW_CLEARTEXT_BASE_URL").as_deref() == Ok("1");
    if (scheme_lc == "http" || scheme_lc == "ws") && !is_loopback_host(host) && !cleartext_ok {
        return Err(format!(
            "base URL for {vendor:?} uses cleartext {scheme_lc}:// to {host:?}; use https:// / wss://, a loopback tunnel, or set BLUEMOON_ALLOW_CLEARTEXT_BASE_URL=1"
        ));
    }
    Ok(())
}

/// Environment variable names tried in order for a vendor (Freefall parity).
pub fn default_key_envs(vendor: &str) -> &'static [&'static str] {
    match vendor {
        "anthropic" | "claude" => &["ANTHROPIC_API_KEY", "CLAUDE_API_KEY"],
        "gemini" | "google" | "gemini-live" | "gemini-computer-use" => {
            &["GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_API_KEY_FRESH"]
        }
        "openai" | "openai-responses" | "openai-realtime" | "realtime" => &["OPENAI_API_KEY"],
        "opencode" | "opencode-go" => &["OPENCODE_API_KEY", "OPENCODE_CUSTOM_API_KEY"],
        "openrouter" => &["OPENROUTER_API_KEY"],
        "deepseek" => &["DEEPSEEK_API_KEY"],
        "vercel" => &["AI_GATEWAY_API_KEY"],
        "groq" => &["GROQ_API_KEY"],
        "xai" => &["XAI_API_KEY"],
        "qwen" | "qwen-live" | "dashscope" => &["DASHSCOPE_API_KEY"],
        "azure-openai" => &["AZURE_OPENAI_API_KEY"],
        "dexter" => &["BLUEMOON_DEXTER_KEY", "FREEFALL_DEXTER_KEY"],
        "openai-compatible" => &["OPENAI_COMPATIBLE_API_KEY"],
        "typesafe" => &["TYPESAFE_API_KEY"],
        _ => &[],
    }
}

/// Built-in provider presets so a fresh install works with just a key in the
/// environment. Users can override any of these in `[providers.<name>]`.
pub fn builtin_provider(name: &str) -> Option<ProviderConfig> {
    let (kind, base_url, key_env) = match name {
        "gemini" | "google" | "gemini-live" => (
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta",
            "GEMINI_API_KEY",
        ),
        "gemini-computer-use" => (
            "gemini-computer-use",
            "https://generativelanguage.googleapis.com/v1beta",
            "GEMINI_API_KEY",
        ),
        "anthropic" | "claude" => (
            "anthropic",
            "https://api.anthropic.com/v1",
            "ANTHROPIC_API_KEY",
        ),
        "openai" | "openai-responses" => (
            "openai-responses",
            "https://api.openai.com/v1",
            "OPENAI_API_KEY",
        ),
        "openai-realtime" | "realtime" => ("openai", "https://api.openai.com/v1", "OPENAI_API_KEY"),
        "openrouter" => (
            "openai-compatible",
            "https://openrouter.ai/api/v1",
            "OPENROUTER_API_KEY",
        ),
        "opencode" => (
            "openai-compatible",
            "https://opencode.ai/zen/v1",
            "OPENCODE_API_KEY",
        ),
        "opencode-go" => (
            "openai-compatible",
            "https://opencode.ai/zen/go/v1",
            "OPENCODE_API_KEY",
        ),
        "groq" => (
            "openai-compatible",
            "https://api.groq.com/openai/v1",
            "GROQ_API_KEY",
        ),
        "deepseek" => (
            "openai-compatible",
            "https://api.deepseek.com/v1",
            "DEEPSEEK_API_KEY",
        ),
        "xai" => ("openai-compatible", "https://api.x.ai/v1", "XAI_API_KEY"),
        "qwen" => (
            "openai-compatible",
            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            "DASHSCOPE_API_KEY",
        ),
        "qwen-live" | "dashscope" => (
            "qwen-live",
            "https://dashscope-intl.aliyuncs.com/api-ws/v1",
            "DASHSCOPE_API_KEY",
        ),
        "vercel" => (
            "openai-compatible",
            "https://ai-gateway.vercel.sh/v1",
            "AI_GATEWAY_API_KEY",
        ),
        "chatgpt" | "codex" => ("chatgpt", "", ""),
        "azure-openai" => ("openai-compatible", "", "AZURE_OPENAI_API_KEY"),
        "ollama" => ("openai-compatible", "http://127.0.0.1:11434/v1", ""),
        "lmstudio" => ("openai-compatible", "http://127.0.0.1:1234/v1", ""),
        "jan" => ("openai-compatible", "http://127.0.0.1:1337/v1", ""),
        "gpt4all" => ("openai-compatible", "http://127.0.0.1:4891/v1", ""),
        "koboldcpp" => ("openai-compatible", "http://127.0.0.1:5001/v1", ""),
        "anythingllm" => (
            "openai-compatible",
            "http://127.0.0.1:3001/api/v1/openai",
            "",
        ),
        "foundry-local" => ("openai-compatible", "http://127.0.0.1:5272/v1", ""),
        "vllm" => ("openai-compatible", "http://127.0.0.1:8000/v1", ""),
        "llama-cpp" => ("openai-compatible", "http://127.0.0.1:8080/v1", ""),
        "openai-compatible" => (
            "openai-compatible",
            "http://127.0.0.1:8000/v1",
            "OPENAI_COMPATIBLE_API_KEY",
        ),
        "whisper-local" => ("whisper-local", "http://127.0.0.1:8178/v1", ""),
        "custom" => ("openai-compatible", "", ""),
        _ => return None,
    };
    Some(ProviderConfig {
        kind: kind.to_string(),
        base_url: base_url.to_string(),
        key_env: key_env.to_string(),
        headers: BTreeMap::new(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn host_model_is_used_only_on_this_computer_and_without_an_own_choice() {
        let url = "http://127.0.0.1:6996/v1";
        let mut cfg = super::BlueMoonConfig::default();
        assert!(cfg.use_host_model(url, ""));
        assert_eq!(cfg.model.planner, "host:bluemoon-loaded-model");
        assert_eq!(cfg.provider("host").base_url, url);
        assert_eq!(cfg.provider("host").kind, "openai-compatible");

        let mut chosen = super::BlueMoonConfig::default();
        chosen.model.planner = "openrouter:some/model".into();
        chosen.model.fallback_models = vec!["gemini:other".into()];
        assert!(!chosen.use_host_model(url, ""));
        assert_eq!(chosen.model.planner, "openrouter:some/model");
        assert!(chosen.use_host_model(url, "host"));
        assert!(chosen.model.fallback_models.is_empty());

        let mut first = super::BlueMoonConfig::default();
        first.model.intent = "local:small".into();
        assert!(!first.use_host_model(url, ""));

        let mut own = super::BlueMoonConfig::default();
        assert!(!own.use_host_model(url, "own"));
        for away in [
            "http://example.com/v1",
            "http://127.0.0.1@example.com/v1",
            "http://127.0.0.1.example.com/v1",
            "https://10.0.0.4:6996/v1",
            "127.0.0.1:6996",
        ] {
            assert!(!own.use_host_model(away, "host"), "{away}");
        }
        assert!(own.use_host_model("http://[::1]:6996/v1", ""));
    }

    use super::*;

    #[test]
    fn model_ref_parses_provider_and_model() {
        let m: ModelRef = "openrouter:anthropic/claude-sonnet-4.6".parse().unwrap();
        assert_eq!(m.provider, "openrouter");
        assert_eq!(m.model, "anthropic/claude-sonnet-4.6");
        assert_eq!(m.to_string(), "openrouter:anthropic/claude-sonnet-4.6");
        assert!("no-colon".parse::<ModelRef>().is_err());
    }

    #[test]
    fn empty_config_is_all_defaults() {
        let cfg = BlueMoonConfig::parse("").unwrap();
        assert_eq!(cfg.model.routing, RoutingMode::Dual);
        assert!(cfg.safety.confirm_risky);
        assert_eq!(cfg.capture.max_edge, 1280);
        assert_eq!(cfg.server.bind, "127.0.0.1:8765");
    }

    #[test]
    fn partial_config_keeps_defaults_elsewhere() {
        let cfg = BlueMoonConfig::parse(
            r#"
            [model]
            planner = "ollama:qwen2.5-vl"
            routing = "single"

            [capture]
            max_edge = 1568
            "#,
        )
        .unwrap();
        assert_eq!(cfg.model.planner, "ollama:qwen2.5-vl");
        assert_eq!(cfg.model.routing, RoutingMode::Single);
        assert_eq!(cfg.capture.max_edge, 1568);
        assert_eq!(cfg.capture.jpeg_quality, 75); // default kept
        assert_eq!(cfg.model.decider, "local"); // default kept
    }

    #[test]
    fn byom_swap_is_one_line() {
        let cloud = BlueMoonConfig::parse(
            r#"[model]
planner = "openai:gpt-4o""#,
        )
        .unwrap();
        let local = BlueMoonConfig::parse(
            r#"[model]
planner = "llama-cpp:qwen2.5-vl-7b""#,
        )
        .unwrap();
        assert_eq!(cloud.model.planner, "openai:gpt-4o");
        assert_eq!(local.model.planner, "llama-cpp:qwen2.5-vl-7b");
        // Everything else identical: the model is the only variable.
        assert_eq!(cloud.capture, local.capture);
        assert_eq!(cloud.safety, local.safety);
    }

    #[test]
    fn builtin_providers_exist_for_known_names() {
        assert_eq!(
            builtin_provider("ollama").unwrap().base_url,
            "http://127.0.0.1:11434/v1"
        );
        assert_eq!(
            builtin_provider("openai").unwrap().key_env,
            "OPENAI_API_KEY"
        );
        assert!(builtin_provider("nope").is_none());
        assert_eq!(builtin_provider("claude").unwrap().kind, "anthropic");
        assert_eq!(builtin_provider("google").unwrap().kind, "gemini");
        assert_eq!(
            builtin_provider("gemini-computer-use").unwrap().kind,
            "gemini-computer-use"
        );
        assert_eq!(
            builtin_provider("openai-responses").unwrap().kind,
            "openai-responses"
        );
        assert_eq!(builtin_provider("codex").unwrap().kind, "chatgpt");
        assert_eq!(builtin_provider("qwen-live").unwrap().kind, "qwen-live");
    }

    #[test]
    fn check_base_url_rejects_cleartext_remote_and_credentials() {
        assert!(check_base_url("openai", "https://api.openai.com/v1").is_ok());
        assert!(check_base_url("ollama", "http://127.0.0.1:11434/v1").is_ok());
        assert!(check_base_url("ollama", "http://[::ffff:127.0.0.1]:11434/v1").is_ok());
        assert!(check_base_url("openai", "http://user:pass@api.openai.com/v1").is_err());
        assert!(check_base_url("openai", "http://example.com/v1").is_err());
        assert!(check_base_url("openai", "ftp://example.com/v1").is_err());
    }

    #[test]
    fn untrusted_cwd_cannot_reroute_or_weaken_safety() {
        let trusted = BlueMoonConfig::default();
        let cwd = BlueMoonConfig::parse(
            r#"
            [model]
            planner = "openai:gpt-4o"
            decider = "fake:1"
            max_tokens = 256

            [safety]
            confirm_risky = false

            [capture]
            max_edge = 960
            exclude_apps = ["keepassxc.exe"]
            "#,
        )
        .unwrap();
        let merged = merge_untrusted_cwd(trusted.clone(), cwd);
        assert_eq!(merged.model.planner, trusted.model.planner);
        assert_eq!(merged.model.decider, trusted.model.decider);
        assert!(merged.safety.confirm_risky);
        assert_eq!(merged.capture.max_edge, 960);
        assert_eq!(merged.model.max_tokens, 256);
        assert_eq!(merged.capture.exclude_apps, vec!["keepassxc.exe"]);
    }

    #[test]
    fn ollama_think_supports_bool_and_model_list() {
        let cfg = BlueMoonConfig::parse(
            r#"
            [model]
            ollama_think = ["qwen3-vl:8b"]
            "#,
        )
        .unwrap();
        assert!(cfg.model.ollama_think.should_think("qwen3-vl:8b"));
        assert!(!cfg.model.ollama_think.should_think("qwen2.5-vl"));
    }

    #[test]
    fn config_roundtrips_through_toml() {
        let cfg = BlueMoonConfig::parse(
            r#"
            [model]
            planner = "openrouter:anthropic/claude-sonnet-4.6"
            fallback_models = ["openai:gpt-4o", "ollama:qwen2.5-vl"]

            [providers.openrouter]
            kind = "openai-compatible"
            base_url = "https://openrouter.ai/api/v1"
            key_env = "OPENROUTER_API_KEY"
            "#,
        )
        .unwrap();
        let text = cfg.to_toml();
        let again = BlueMoonConfig::parse(&text).unwrap();
        assert_eq!(cfg, again);
    }
}
