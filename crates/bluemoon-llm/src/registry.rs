//! Resolve a `provider:model` string to a live provider using the config.

use crate::anthropic::Anthropic;
use crate::chatgpt::ChatGptCodexProvider;
use crate::fallback::FallbackProvider;
use crate::gemini::Gemini;
use crate::gemini_computer_use::GeminiComputerUse;
use crate::live::{FakeLive, LiveBackend, LiveToolSpec};
use crate::live_gemini::GeminiLiveBackend;
use crate::live_openai::OpenAiRealtimeBackend;
use crate::live_qwen::QwenOmniBackend;
use crate::mock::MockProvider;
use crate::openai_compat::OpenAiCompat;
use crate::openai_responses::OpenAiResponses;
use crate::provider::{ModelProvider, ProviderError};
use bluemoon_core::config::{check_base_url, default_key_envs, BlueMoonConfig, ModelRef};
use bluemoon_core::secrets;

fn canonical_vault_name(provider: &str) -> &str {
    match provider {
        "claude" => "anthropic",
        "google" | "gemini-live" | "gemini-computer-use" => "gemini",
        "openai-responses" | "openai-realtime" | "realtime" => "openai",
        "qwen-live" | "dashscope" => "qwen",
        other => other,
    }
}

/// Read the API key for `provider`:
/// 1. `BLUEMOON_KEY_ENV_<PROVIDER>` override
/// 2. Configured `p.key_env`, then Freefall multi-env fallback names (`GOOGLE_API_KEY`, `CLAUDE_API_KEY`, ...)
/// 3. Windows Credential Manager vault (`bluemoon/<provider>` or canonical alias)
pub fn key_for(cfg: &BlueMoonConfig, provider: &str) -> Result<Option<String>, ProviderError> {
    let p = cfg.provider(provider);
    if let Ok(Some(v)) = secrets::key_env_override(provider)
        .map(std::env::var)
        .transpose()
    {
        if !v.trim().is_empty() {
            return Ok(Some(v));
        }
    }
    // The user pasted this key for this service, so an old key in an
    // environment variable must not win.
    if let Some(v) = secrets::stored_key(provider) {
        return Ok(Some(v));
    }
    if !p.key_env.is_empty() {
        if let Ok(v) = std::env::var(&p.key_env) {
            if !v.trim().is_empty() {
                return Ok(Some(v));
            }
        }
    }
    for env_name in default_key_envs(provider) {
        if let Ok(v) = std::env::var(env_name) {
            if !v.trim().is_empty() {
                return Ok(Some(v));
            }
        }
    }
    for alias in [provider, canonical_vault_name(provider)] {
        if let Ok(Some(secret)) = secrets::get_key(alias) {
            if !secret.trim().is_empty() {
                return Ok(Some(secret));
            }
        }
    }
    if p.key_env.is_empty() {
        Ok(None)
    } else {
        Err(ProviderError::KeyMissing(p.key_env))
    }
}

fn parse_provider_spec(spec: &str) -> Result<ModelRef, ProviderError> {
    let trimmed = spec.trim();
    if let Some((p, m)) = trimmed.split_once(':') {
        if p.is_empty() {
            return Err(ProviderError::Protocol(format!(
                "expected provider:model, got {spec:?}"
            )));
        }
        if m.is_empty() && !matches!(p, "chatgpt" | "codex" | "fake" | "mock") {
            return Err(ProviderError::Protocol(format!(
                "provider spec {spec:?} needs a model, e.g. {p}:<model>"
            )));
        }
        return Ok(ModelRef::new(p, m));
    }
    if matches!(trimmed, "chatgpt" | "codex" | "fake" | "mock") {
        return Ok(ModelRef::new(trimmed, ""));
    }
    trimmed.parse().map_err(ProviderError::Protocol)
}

/// Build the provider named by `spec` (`provider:model`).
pub fn resolve(spec: &str, cfg: &BlueMoonConfig) -> Result<Box<dyn ModelProvider>, ProviderError> {
    let m = parse_provider_spec(spec)?;
    if m.provider == "mock" || m.provider == "fake" {
        return Ok(Box::new(MockProvider::demo()));
    }
    if m.provider == "claude-code" {
        return Ok(Box::new(crate::claude_code::ClaudeCode::new(&m.model)?));
    }
    let p = cfg.provider(&m.provider);
    if !p.base_url.is_empty() {
        check_base_url(&m.provider, &p.base_url).map_err(ProviderError::Protocol)?;
    }
    let name = format!("{}:{}", m.provider, m.model);
    let timeout_s = cfg.model.timeout_s;
    match p.kind.as_str() {
        "anthropic" => Ok(Box::new(Anthropic::new(
            name,
            p.base_url,
            key_for(cfg, &m.provider)?,
            timeout_s,
        ))),
        "gemini" => Ok(Box::new(Gemini::new(
            name,
            p.base_url,
            key_for(cfg, &m.provider)?,
            timeout_s,
        ))),
        "gemini-computer-use" => Ok(Box::new(GeminiComputerUse::new(
            name,
            p.base_url,
            key_for(cfg, &m.provider)?,
            timeout_s,
        ))),
        "openai-responses" => {
            let headers = p.headers.into_iter().collect();
            Ok(Box::new(OpenAiResponses::new(
                name,
                p.base_url,
                key_for(cfg, &m.provider)?,
                headers,
                timeout_s,
            )))
        }
        "chatgpt" => Ok(Box::new(ChatGptCodexProvider::new(
            &m.model,
            &cfg.model.codex_bin,
            &cfg.model.codex_effort,
        )?)),
        "openai" | "openai-compatible" => {
            let headers = p.headers.into_iter().collect();
            let mut compat = OpenAiCompat::new(
                name,
                p.base_url,
                key_for(cfg, &m.provider)?,
                headers,
                timeout_s,
            );
            if m.provider == "ollama" {
                compat = compat.with_think(cfg.model.ollama_think.should_think(&m.model));
            }
            Ok(Box::new(compat))
        }
        other => Err(ProviderError::Protocol(format!(
            "unsupported provider kind {other:?}"
        ))),
    }
}

/// Resolve `spec` plus any usable `cfg.model.fallback_models` into one
/// provider (returning the primary directly when no fallbacks apply).
pub fn resolve_with_fallbacks(
    spec: &str,
    cfg: &BlueMoonConfig,
) -> Result<Box<dyn ModelProvider>, ProviderError> {
    let primary = resolve(spec, cfg)?;
    let mut chain = vec![primary];
    for fb in &cfg.model.fallback_models {
        let trimmed = fb.trim();
        if trimmed.is_empty() || trimmed == spec {
            continue;
        }
        if let Ok(p) = resolve(trimmed, cfg) {
            chain.push(p);
        }
    }
    if chain.len() == 1 {
        Ok(chain.into_iter().next().expect("primary"))
    } else {
        Ok(Box::new(FallbackProvider::new(chain)))
    }
}

/// Resolve a decider spec:
/// - `local` / `heuristic` / `none` -> [`crate::decide::LocalDecider`]
/// - `fake` -> [`crate::decide::FakeDecider`]
/// - `openai:<model>` / `openai-decisions:<model>` / `decisions:<model>` -> [`crate::decide::OpenAiDecider`]
/// - `structured:<provider:model>` or any other `<provider:model>` -> [`crate::decide::StructuredDecider`]
pub fn resolve_decider(
    spec: &str,
    cfg: &BlueMoonConfig,
) -> Result<Box<dyn crate::decide::Decider>, ProviderError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Ok(Box::new(crate::decide::LocalDecider));
    }
    let lc = trimmed.to_ascii_lowercase();
    if matches!(lc.as_str(), "local" | "heuristic" | "none") {
        return Ok(Box::new(crate::decide::LocalDecider));
    }
    if lc == "fake" || lc.starts_with("fake:") {
        return Ok(Box::new(crate::decide::FakeDecider::with_answers(
            Vec::new(),
        )));
    }
    if lc == "jev" || lc.starts_with("jev:") {
        let key = key_for(cfg, "typesafe")?
            .ok_or_else(|| ProviderError::KeyMissing("TYPESAFE_API_KEY".into()))?;
        let base = cfg.provider("typesafe").base_url;
        let base = if base.is_empty() {
            "https://api.typesafe.ai/v1".to_string()
        } else {
            check_base_url("typesafe", &base).map_err(ProviderError::Protocol)?;
            base
        };
        let model = trimmed.split_once(':').map_or("", |(_, m)| m.trim());
        return Ok(Box::new(crate::decide::JevDecider::new(model, &base, key)));
    }
    if let Some(rest) = trimmed.strip_prefix("structured:") {
        return Ok(Box::new(crate::decide::StructuredDecider::new(resolve(
            rest, cfg,
        )?)));
    }
    if let Some((vendor, model)) = trimmed.split_once(':') {
        if matches!(vendor, "openai" | "openai-decisions" | "decisions") {
            let p = cfg.provider("openai");
            check_base_url("openai", &p.base_url).map_err(ProviderError::Protocol)?;
            let key = key_for(cfg, "openai")?;
            return Ok(Box::new(crate::decide::OpenAiDecider::new(
                model.trim(),
                p.base_url,
                key,
                cfg.model.timeout_s,
            )));
        }
        return Ok(Box::new(crate::decide::StructuredDecider::new(resolve(
            trimmed, cfg,
        )?)));
    }
    Err(ProviderError::Protocol(format!(
        "unknown decider spec {spec:?}; expected local, openai:<model>, or structured:<provider:model>"
    )))
}

/// Connect the realtime WebSocket backend named by `spec` (`provider:model`).
pub fn resolve_live(
    spec: &str,
    cfg: &BlueMoonConfig,
    system_instruction: &str,
    tools: &[LiveToolSpec],
) -> Result<Box<dyn LiveBackend>, ProviderError> {
    let m: ModelRef = spec
        .parse()
        .map_err(|e: String| ProviderError::Protocol(e))?;
    if m.provider == "mock" || m.provider == "fake" {
        return Ok(Box::new(FakeLive::new(Vec::new())));
    }
    let p = cfg.provider(&m.provider);
    if !p.base_url.is_empty() {
        check_base_url(&m.provider, &p.base_url).map_err(ProviderError::Protocol)?;
    }
    let key = key_for(cfg, &m.provider)?;
    if p.kind == "qwen-live" || matches!(m.provider.as_str(), "qwen-live" | "qwen" | "dashscope") {
        let base = if p.base_url.contains("compatible-mode") || p.base_url.is_empty() {
            crate::live_qwen::DEFAULT_BASE_URL
        } else {
            &p.base_url
        };
        let backend = QwenOmniBackend::connect(&m.model, base, key, system_instruction, tools)?;
        return Ok(Box::new(backend));
    }
    if p.kind == "gemini" || m.provider == "gemini-live" {
        let backend =
            GeminiLiveBackend::connect(&m.model, &p.base_url, key, system_instruction, tools)?;
        return Ok(Box::new(backend));
    }
    if matches!(
        p.kind.as_str(),
        "openai" | "openai-responses" | "openai-compatible"
    ) || matches!(m.provider.as_str(), "openai-realtime" | "realtime")
    {
        let backend =
            OpenAiRealtimeBackend::connect(&m.model, &p.base_url, key, system_instruction, tools)?;
        return Ok(Box::new(backend));
    }
    Err(ProviderError::Protocol(format!(
        "provider kind {:?} does not support Live WebSocket mode",
        p.kind
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_mock_without_any_config() {
        let cfg = BlueMoonConfig::default();
        let p = resolve("mock:demo", &cfg).unwrap();
        assert_eq!(p.name(), "mock:demo");
    }

    #[test]
    fn local_provider_needs_no_key() {
        let cfg = BlueMoonConfig::default();
        let p = resolve("ollama:qwen2.5-vl", &cfg).unwrap();
        assert_eq!(p.name(), "ollama:qwen2.5-vl");
    }

    /// A provider entry with a unique name and an env var that is never set,
    /// so lookups cannot hit the developer's real keys or Windows Credential
    /// Manager vault (and never open a network connection in a unit test).
    fn provider_missing_key(cfg: &mut BlueMoonConfig, name: &str, kind: &str, key_env: &str) {
        std::env::remove_var(key_env);
        cfg.providers.insert(
            name.into(),
            bluemoon_core::config::ProviderConfig {
                kind: kind.into(),
                base_url: String::new(),
                key_env: key_env.into(),
                headers: Default::default(),
            },
        );
    }

    #[test]
    fn missing_key_is_a_clear_error() {
        let mut cfg = BlueMoonConfig::default();
        provider_missing_key(
            &mut cfg,
            "unit-missing-openai",
            "openai",
            "BLUEMOON_UNIT_MISSING_OPENAI_KEY",
        );
        match resolve("unit-missing-openai:gpt-4o", &cfg) {
            Err(ProviderError::KeyMissing(name)) => {
                assert_eq!(name, "BLUEMOON_UNIT_MISSING_OPENAI_KEY")
            }
            other => panic!(
                "expected KeyMissing, got {:?}",
                other.map(|p| p.name().to_string())
            ),
        }
    }

    #[test]
    fn bad_spec_errors() {
        let cfg = BlueMoonConfig::default();
        assert!(resolve("no-colon", &cfg).is_err());
    }

    #[test]
    fn resolve_with_fallbacks_keeps_primary_identity() {
        let mut cfg = BlueMoonConfig::default();
        cfg.model.fallback_models = vec!["ollama:qwen2.5-vl".into()];
        let p = resolve_with_fallbacks("mock:demo", &cfg).unwrap();
        assert_eq!(p.name(), "mock:demo");
    }

    #[test]
    fn resolves_live_mock_without_config() {
        let cfg = BlueMoonConfig::default();
        let l = resolve_live("fake:live", &cfg, "sys", &[]).unwrap();
        assert_eq!(l.name(), "fake:live");
    }

    #[test]
    fn resolve_live_checks_missing_keys_and_unsupported_kinds() {
        let mut cfg = BlueMoonConfig::default();
        provider_missing_key(
            &mut cfg,
            "unit-missing-gemini-live",
            "gemini",
            "BLUEMOON_UNIT_MISSING_GEMINI_KEY",
        );
        // key_for errors before any WebSocket connect is attempted.
        match resolve_live(
            "unit-missing-gemini-live:gemini-2.5-flash",
            &cfg,
            "sys",
            &[],
        ) {
            Err(ProviderError::KeyMissing(k)) => {
                assert_eq!(k, "BLUEMOON_UNIT_MISSING_GEMINI_KEY")
            }
            Ok(_) => panic!("expected KeyMissing"),
            Err(e) => panic!("unexpected err: {e:?}"),
        }
        cfg.providers.insert(
            "ant-nokey".into(),
            bluemoon_core::config::ProviderConfig {
                kind: "anthropic".into(),
                base_url: "https://api.anthropic.com/v1".into(),
                key_env: String::new(),
                headers: Default::default(),
            },
        );
        assert!(matches!(
            resolve_live("ant-nokey:claude", &cfg, "sys", &[]),
            Err(ProviderError::Protocol(_))
        ));
    }
}
