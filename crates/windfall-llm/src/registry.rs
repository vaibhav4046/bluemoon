//! Resolve a `provider:model` string to a live provider using the config.

use crate::anthropic::Anthropic;
use crate::gemini::Gemini;
use crate::mock::MockProvider;
use crate::openai_compat::OpenAiCompat;
use crate::provider::{ModelProvider, ProviderError};
use windfall_core::config::{ModelRef, WindfallConfig};

/// Read the key for a provider from its configured environment variable.
fn key_for(cfg: &WindfallConfig, provider: &str) -> Result<Option<String>, ProviderError> {
    let p = cfg.provider(provider);
    if p.key_env.is_empty() {
        return Ok(None);
    }
    match std::env::var(&p.key_env) {
        Ok(k) if !k.trim().is_empty() => Ok(Some(k)),
        _ => Err(ProviderError::KeyMissing(p.key_env.clone())),
    }
}

/// Build the provider named by `spec` (`provider:model`).
pub fn resolve(spec: &str, cfg: &WindfallConfig) -> Result<Box<dyn ModelProvider>, ProviderError> {
    let m: ModelRef = spec
        .parse()
        .map_err(|e: String| ProviderError::Protocol(e))?;
    if m.provider == "mock" || m.provider == "fake" {
        return Ok(Box::new(MockProvider::demo()));
    }
    let p = cfg.provider(&m.provider);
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
        "openai" | "openai-compatible" => {
            let headers = p.headers.into_iter().collect();
            Ok(Box::new(OpenAiCompat::new(
                name,
                p.base_url,
                key_for(cfg, &m.provider)?,
                headers,
                timeout_s,
            )))
        }
        other => Err(ProviderError::Protocol(format!(
            "unsupported provider kind {other:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_mock_without_any_config() {
        let cfg = WindfallConfig::default();
        let p = resolve("mock:demo", &cfg).unwrap();
        assert_eq!(p.name(), "mock:demo");
    }

    #[test]
    fn local_provider_needs_no_key() {
        let cfg = WindfallConfig::default();
        let p = resolve("ollama:qwen2.5-vl", &cfg).unwrap();
        assert_eq!(p.name(), "ollama:qwen2.5-vl");
    }

    #[test]
    fn missing_key_is_a_clear_error() {
        let cfg = WindfallConfig::default();
        std::env::remove_var("OPENAI_API_KEY");
        match resolve("openai:gpt-4o", &cfg) {
            Err(ProviderError::KeyMissing(name)) => assert_eq!(name, "OPENAI_API_KEY"),
            other => panic!(
                "expected KeyMissing, got {:?}",
                other.map(|p| p.name().to_string())
            ),
        }
    }

    #[test]
    fn bad_spec_errors() {
        let cfg = WindfallConfig::default();
        assert!(resolve("no-colon", &cfg).is_err());
    }
}
