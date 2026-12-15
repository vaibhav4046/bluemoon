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

/// Model role assignment (the BYOM surface).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelConfig {
    /// The VLM that plans: `provider:model`.
    #[serde(default = "default_planner")]
    pub planner: String,
    /// The fast model for bounded yes/no/risk questions.
    #[serde(default = "default_decider")]
    pub decider: String,
    /// Speech to text, or empty to disable.
    #[serde(default)]
    pub stt: String,
    /// Realtime multimodal model for Live mode, or empty to disable.
    #[serde(default)]
    pub live: String,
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
}

fn default_planner() -> String {
    "ollama:qwen2.5-vl".to_string()
}
fn default_decider() -> String {
    "local".to_string()
}
fn default_timeout_s() -> u64 {
    120
}
fn default_max_tokens() -> u32 {
    1024
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            planner: default_planner(),
            decider: default_decider(),
            stt: String::new(),
            live: String::new(),
            fallback_models: Vec::new(),
            routing: RoutingMode::default(),
            timeout_s: default_timeout_s(),
            max_tokens: default_max_tokens(),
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
    /// Milliseconds the Tier-2 risk scorer may take before we fail closed.
    #[serde(default = "default_risk_timeout")]
    pub risk_timeout_ms: u64,
}

fn yes() -> bool {
    true
}
fn default_risk_timeout() -> u64 {
    1200
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            confirm_risky: true,
            block_destructive: true,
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

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            max_edge: default_max_edge(),
            jpeg_quality: default_jpeg_quality(),
            change_threshold: default_change_threshold(),
            heartbeat_ms: default_heartbeat(),
            exclude_apps: Vec::new(),
        }
    }
}

/// Voice input tuning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceConfig {
    /// `push-to-talk` or `vad`.
    #[serde(default = "default_voice_input")]
    pub input: String,
    #[serde(default = "default_ptt")]
    pub push_to_talk: String,
    /// ISO 639-1 language hint for STT; empty means auto.
    #[serde(default)]
    pub language: String,
    /// RMS energy threshold for the offline VAD fallback.
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f64,
}

fn default_voice_input() -> String {
    "push-to-talk".to_string()
}
fn default_ptt() -> String {
    "ctrl+space".to_string()
}
fn default_vad_threshold() -> f64 {
    0.012
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            input: default_voice_input(),
            push_to_talk: default_ptt(),
            language: String::new(),
            vad_threshold: default_vad_threshold(),
        }
    }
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

/// The whole `windfall.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WindfallConfig {
    pub model: ModelConfig,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub safety: SafetyConfig,
    pub capture: CaptureConfig,
    pub voice: VoiceConfig,
    pub server: ServerConfig,
    pub trace: TraceConfig,
}

impl WindfallConfig {
    pub fn parse(toml_text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(toml_text)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// Load `WINDFALL_CONFIG`, else `./windfall.toml`, else the per-user file,
    /// else defaults. Returns the config and where it came from.
    pub fn load() -> (Self, Option<std::path::PathBuf>) {
        let candidates = [
            std::env::var_os("WINDFALL_CONFIG").map(std::path::PathBuf::from),
            Some(std::path::PathBuf::from("windfall.toml")),
            dirs::config_dir().map(|d| d.join("windfall").join("windfall.toml")),
        ];
        for c in candidates.into_iter().flatten() {
            if c.is_file() {
                if let Ok(text) = std::fs::read_to_string(&c) {
                    match Self::parse(&text) {
                        Ok(cfg) => return (cfg, Some(c)),
                        Err(e) => tracing::error!("ignoring invalid config {}: {e}", c.display()),
                    }
                }
            }
        }
        (Self::default(), None)
    }

    /// Resolve a provider name to its config, tolerating a missing entry by
    /// falling back to a built-in default for well-known providers.
    pub fn provider(&self, name: &str) -> ProviderConfig {
        if let Some(p) = self.providers.get(name) {
            return p.clone();
        }
        builtin_provider(name).unwrap_or_default()
    }
}

/// Built-in provider presets so a fresh install works with just a key in the
/// environment. Users can override any of these in `[providers.<name>]`.
pub fn builtin_provider(name: &str) -> Option<ProviderConfig> {
    let (kind, base_url, key_env) = match name {
        "openai" => ("openai", "https://api.openai.com/v1", "OPENAI_API_KEY"),
        "anthropic" => (
            "anthropic",
            "https://api.anthropic.com/v1",
            "ANTHROPIC_API_KEY",
        ),
        "gemini" => (
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta",
            "GEMINI_API_KEY",
        ),
        "openrouter" => (
            "openai-compatible",
            "https://openrouter.ai/api/v1",
            "OPENROUTER_API_KEY",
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
        "azure-openai" => ("openai-compatible", "", "AZURE_OPENAI_API_KEY"),
        "ollama" => ("openai-compatible", "http://127.0.0.1:11434/v1", ""),
        "lmstudio" => ("openai-compatible", "http://127.0.0.1:1234/v1", ""),
        "vllm" => ("openai-compatible", "http://127.0.0.1:8000/v1", ""),
        "llama-cpp" => ("openai-compatible", "http://127.0.0.1:8080/v1", ""),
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
        let cfg = WindfallConfig::parse("").unwrap();
        assert_eq!(cfg.model.routing, RoutingMode::Dual);
        assert!(cfg.safety.confirm_risky);
        assert_eq!(cfg.capture.max_edge, 1280);
        assert_eq!(cfg.server.bind, "127.0.0.1:8765");
    }

    #[test]
    fn partial_config_keeps_defaults_elsewhere() {
        let cfg = WindfallConfig::parse(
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
        let cloud = WindfallConfig::parse(
            r#"[model]
planner = "openai:gpt-4o""#,
        )
        .unwrap();
        let local = WindfallConfig::parse(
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
    }

    #[test]
    fn config_roundtrips_through_toml() {
        let cfg = WindfallConfig::parse(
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
        let again = WindfallConfig::parse(&text).unwrap();
        assert_eq!(cfg, again);
    }
}
