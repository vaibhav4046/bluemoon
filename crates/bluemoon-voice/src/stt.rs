//! Speech to text: one trait, cloud and local adapters.
//!
//! The local option is not a bundled model - it is a loopback-only HTTP
//! endpoint speaking the OpenAI transcription dialect (whisper.cpp's server,
//! faster-whisper, LM Studio...). That keeps `cargo build` dependency-free
//! while still letting voice stay on the machine.

use serde_json::Value;
use std::future::Future;
use std::pin::Pin;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SttError {
    #[error("no API key: set {0}")]
    KeyMissing(String),
    #[error("refusing non-loopback URL for local speech: {0}")]
    NotLoopback(String),
    #[error("audio too long ({seconds:.0} s, limit {limit_s:.0} s) for {vendor}")]
    AudioTooLong {
        vendor: String,
        seconds: f64,
        limit_s: f64,
    },
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("transport: {0}")]
    Transport(String),
    #[error("bad response: {0}")]
    BadResponse(String),
}

/// Normalize `"pt-BR"` / `"pt_BR"` -> `"pt"`, `""` / `"auto"` / `"detect"` -> `""`.
pub fn normalize_language(code: Option<&str>) -> Result<String, String> {
    let raw = code
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");
    if matches!(raw.as_str(), "" | "auto" | "detect") {
        return Ok(String::new());
    }
    let base = raw.split('-').next().unwrap_or("");
    if !(2..=3).contains(&base.len()) || !base.chars().all(|c| c.is_ascii_lowercase()) {
        return Err(format!(
            "unknown language {code:?}: use an ISO 639-1 code such as en, es, fr, or auto"
        ));
    }
    Ok(base.to_string())
}

pub fn language_name(code: &str) -> &str {
    match code {
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "pt" => "Portuguese",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "zh" => "Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "ru" => "Russian",
        "it" => "Italian",
        "nl" => "Dutch",
        "pl" => "Polish",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        other => other,
    }
}

/// A boxed transcribe future, keeping the trait object-safe.
pub type SttFuture<'a> = Pin<Box<dyn Future<Output = Result<String, SttError>> + Send + 'a>>;

/// Anything that turns PCM16 into text.
pub trait SttProvider: Send + Sync {
    /// Human name, e.g. `openai:whisper-1`.
    fn name(&self) -> &str;

    /// Transcribe one utterance (mono PCM16 at `rate`).
    fn transcribe<'a>(&'a self, samples: &'a [i16], rate: u32) -> SttFuture<'a>;
}

fn host_of(url: &str) -> &str {
    let rest = url.split("://").nth(1).unwrap_or("");
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if let Some(end) = authority.find(']') {
        &authority[..=end] // [::1]
    } else {
        authority.split(':').next().unwrap_or("")
    }
}

/// Strict loopback check for local whisper servers: only literal `127.0.0.0/8`
/// or `::1` pass (never DNS names like `localhost` that hosts files can reroute).
pub fn is_loopback_ip(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.contains('@') {
        return false;
    }
    let host = host_of(trimmed);
    let clean = host.trim_start_matches('[').trim_end_matches(']');
    match clean.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => false,
    }
}

fn build_client(loopback_only: bool) -> reqwest::Client {
    if loopback_only {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    } else {
        reqwest::Client::new()
    }
}

/// Clean a raw transcript: drop `[tags]`, `(noise)`, `*actions*` and music notes.
pub fn clean_transcript(raw: &str) -> String {
    let mut out = String::new();
    let mut paren = 0i32;
    let mut star = false;
    for ch in raw.chars() {
        match ch {
            '[' | '(' => paren += 1,
            ']' | ')' => paren = (paren - 1).max(0),
            '*' => star = !star,
            '♪' => {}
            c if paren == 0 && !star => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The OpenAI transcription dialect over HTTP (OpenAI, Groq, whisper.cpp's
/// server, faster-whisper).
pub struct OpenAiCompatStt {
    name: String,
    base_url: String,
    key: Option<String>,
    model: String,
    client: reqwest::Client,
    loopback_only: bool,
    language: Option<String>,
}

impl OpenAiCompatStt {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        key: Option<String>,
        model: impl Into<String>,
        loopback_only: bool,
    ) -> Self {
        Self {
            name: name.into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            key,
            model: model.into(),
            client: build_client(loopback_only),
            loopback_only,
            language: None,
        }
    }

    /// A local whisper-style server: loopback only, no key.
    pub fn local(base_url: impl Into<String>) -> Self {
        Self::new("whisper-local", base_url, None, "whisper-1", true)
    }

    pub fn with_language(mut self, language: Option<String>) -> Self {
        self.language = language;
        self
    }
}

impl SttProvider for OpenAiCompatStt {
    fn name(&self) -> &str {
        &self.name
    }

    fn transcribe<'a>(&'a self, samples: &'a [i16], rate: u32) -> SttFuture<'a> {
        Box::pin(async move {
            if self.loopback_only && !is_loopback_ip(&self.base_url) {
                return Err(SttError::NotLoopback(self.base_url.clone()));
            }
            let effective_samples: std::borrow::Cow<'_, [i16]>;
            let effective_rate: u32;
            if self.loopback_only && rate != 16_000 && rate > 0 {
                effective_samples =
                    std::borrow::Cow::Owned(crate::mic::resample(samples, rate, 16_000));
                effective_rate = 16_000;
            } else {
                effective_samples = std::borrow::Cow::Borrowed(samples);
                effective_rate = rate;
            }
            let wav = crate::wav::write_wav_bytes(&effective_samples, effective_rate);
            let mut form = reqwest::multipart::Form::new()
                .text("model", self.model.clone())
                .text("response_format", "json")
                .part(
                    "file",
                    reqwest::multipart::Part::bytes(wav)
                        .file_name("audio.wav")
                        .mime_str("audio/wav")
                        .map_err(|e| SttError::Transport(e.to_string()))?,
                );
            if let Some(lang) = &self.language {
                form = form.text("language", lang.clone());
            }
            let mut req = self
                .client
                .post(format!("{}/audio/transcriptions", self.base_url))
                .multipart(form)
                .timeout(std::time::Duration::from_secs(120));
            if let Some(key) = &self.key {
                req = req.bearer_auth(key);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| SttError::Transport(e.to_string()))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let message = resp.text().await.unwrap_or_default();
                return Err(SttError::Http {
                    status,
                    message: bluemoon_llm::redact::scrub(&message),
                });
            }
            let v: Value = resp
                .json()
                .await
                .map_err(|e| SttError::BadResponse(e.to_string()))?;
            let text = v["text"].as_str().unwrap_or_default();
            Ok(clean_transcript(text))
        })
    }
}

/// Probe a local loopback Whisper server (`/models` or `/`) without sending audio.
pub async fn probe_local(base_url: &str) -> String {
    if !is_loopback_ip(base_url) {
        return format!("REFUSED: {base_url} must listen on 127.0.0.1 or ::1 only");
    }
    let clean = base_url.trim().trim_end_matches('/');
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(1))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let origin = if let Some((scheme, rest)) = clean.split_once("://") {
        let auth = rest.split('/').next().unwrap_or("");
        format!("{scheme}://{auth}/")
    } else {
        clean.to_string()
    };
    for url in [format!("{clean}/models"), origin] {
        match client.get(&url).send().await {
            Ok(r) if r.status().is_redirection() => {
                return format!("REFUSED: {url} redirects elsewhere");
            }
            Ok(r) if r.status().as_u16() < 400 => {
                return format!("answers at {clean}");
            }
            Ok(_) => {}
            Err(_) => return format!("not running ({clean})"),
        }
    }
    format!("answers at {clean} (GET model list failed)")
}

/// Google Gemini audio transcription (`generateContent` with inline `audio/wav`).
pub struct GeminiStt {
    name: String,
    model: String,
    base_url: String,
    key: String,
    language: Option<String>,
    client: reqwest::Client,
}

impl GeminiStt {
    pub fn new(
        model: impl Into<String>,
        base_url: impl Into<String>,
        key: String,
        language: Option<String>,
    ) -> Self {
        let raw_model = model.into();
        let clean_model = raw_model.trim().trim_start_matches("models/").to_string();
        let m = if clean_model.is_empty() {
            "gemini-2.5-flash-lite".to_string()
        } else {
            clean_model
        };
        Self {
            name: format!("gemini:{m}"),
            model: m,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            key,
            language,
            client: reqwest::Client::new(),
        }
    }
}

impl SttProvider for GeminiStt {
    fn name(&self) -> &str {
        &self.name
    }

    fn transcribe<'a>(&'a self, samples: &'a [i16], rate: u32) -> SttFuture<'a> {
        Box::pin(async move {
            use base64::Engine as _;
            let wav = crate::wav::write_wav_bytes(samples, rate);
            let b64 = base64::engine::general_purpose::STANDARD.encode(wav);
            let prompt = match self.language.as_deref().filter(|s| !s.is_empty()) {
                Some(code) => format!(
                    "The speaker uses {}. Transcribe this audio verbatim. Return only the spoken words, or an empty string if there is no speech.",
                    language_name(code)
                ),
                None => "Transcribe this audio verbatim. Return only the spoken words, or an empty string if there is no speech.".to_string(),
            };
            let mut gen_cfg = serde_json::json!({ "temperature": 0.0, "maxOutputTokens": 256 });
            let m_lc = self.model.to_ascii_lowercase();
            if m_lc.contains("flash") || m_lc.contains("lite") {
                gen_cfg["thinkingConfig"] = serde_json::json!({ "thinkingBudget": 0 });
            }
            let payload = serde_json::json!({
                "contents": [{
                    "role": "user",
                    "parts": [
                        { "inline_data": { "mime_type": "audio/wav", "data": b64 } },
                        { "text": prompt }
                    ]
                }],
                "generationConfig": gen_cfg
            });
            let url = format!("{}/models/{}:generateContent", self.base_url, self.model);
            let resp = self
                .client
                .post(url)
                .header("x-goog-api-key", &self.key)
                .json(&payload)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await
                .map_err(|e| SttError::Transport(e.to_string()))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let message = resp.text().await.unwrap_or_default();
                return Err(SttError::Http {
                    status,
                    message: bluemoon_llm::redact::scrub(&message),
                });
            }
            let v: Value = resp
                .json()
                .await
                .map_err(|e| SttError::BadResponse(e.to_string()))?;
            let mut out = String::new();
            if let Some(parts) = v["candidates"][0]["content"]["parts"].as_array() {
                for p in parts {
                    if p["thought"] == true {
                        continue;
                    }
                    if let Some(t) = p["text"].as_str() {
                        out.push_str(t);
                    }
                }
            }
            Ok(clean_transcript(&out))
        })
    }
}

/// DeepSeek `/tools/asr` transcription (enforces 120 s max audio length).
pub struct DeepSeekStt {
    base_url: String,
    key: String,
    client: reqwest::Client,
}

impl DeepSeekStt {
    pub fn new(base_url: impl Into<String>, key: String) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            key,
            client: reqwest::Client::new(),
        }
    }
}

impl SttProvider for DeepSeekStt {
    fn name(&self) -> &str {
        "deepseek:asr"
    }

    fn transcribe<'a>(&'a self, samples: &'a [i16], rate: u32) -> SttFuture<'a> {
        Box::pin(async move {
            let secs = samples.len() as f64 / f64::from(rate.max(1));
            if secs > 120.0 {
                return Err(SttError::AudioTooLong {
                    vendor: "DeepSeek".into(),
                    seconds: secs,
                    limit_s: 120.0,
                });
            }
            let wav = crate::wav::write_wav_bytes(samples, rate);
            let form = reqwest::multipart::Form::new().part(
                "file",
                reqwest::multipart::Part::bytes(wav)
                    .file_name("audio.wav")
                    .mime_str("audio/wav")
                    .map_err(|e| SttError::Transport(e.to_string()))?,
            );
            let resp = self
                .client
                .post(format!("{}/tools/asr", self.base_url))
                .bearer_auth(&self.key)
                .multipart(form)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await
                .map_err(|e| SttError::Transport(e.to_string()))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let message = resp.text().await.unwrap_or_default();
                return Err(SttError::Http {
                    status,
                    message: bluemoon_llm::redact::scrub(&message),
                });
            }
            let v: Value = resp
                .json()
                .await
                .map_err(|e| SttError::BadResponse(e.to_string()))?;
            let text = v["text"].as_str().unwrap_or_default();
            Ok(clean_transcript(text))
        })
    }
}

/// OpenAI-compatible multimodal Chat Completions audio transcription (`input_audio` WAV).
///
/// Works with OpenCode Zen (`opencode-zen:gemini-3.5-flash-lite`) and any OpenAI-compatible
/// gateway that supports `input_audio` parts on `/chat/completions`.
pub struct OpenAiChatAudioStt {
    name: String,
    base_url: String,
    key: Option<String>,
    model: String,
    language: Option<String>,
    client: reqwest::Client,
}

impl OpenAiChatAudioStt {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        key: Option<String>,
        model: impl Into<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            name: name.into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            key,
            model: model.into(),
            language,
            client: reqwest::Client::new(),
        }
    }
}

impl SttProvider for OpenAiChatAudioStt {
    fn name(&self) -> &str {
        &self.name
    }

    fn transcribe<'a>(&'a self, samples: &'a [i16], rate: u32) -> SttFuture<'a> {
        Box::pin(async move {
            use base64::Engine as _;
            let (effective_samples, effective_rate): (std::borrow::Cow<'_, [i16]>, u32) =
                if rate != 16_000 && rate > 0 {
                    (
                        std::borrow::Cow::Owned(crate::mic::resample(samples, rate, 16_000)),
                        16_000,
                    )
                } else {
                    (std::borrow::Cow::Borrowed(samples), rate.max(16_000))
                };
            let wav = crate::wav::write_wav_bytes(&effective_samples, effective_rate);
            let b64 = base64::engine::general_purpose::STANDARD.encode(wav);
            let prompt = match self.language.as_deref().filter(|s| !s.is_empty()) {
                Some(code) => format!(
                    "The speaker uses {}. Transcribe the spoken words verbatim. Output only the spoken words, or an empty string if there is no speech.",
                    language_name(code)
                ),
                None => "Transcribe the spoken words verbatim. Output only the spoken words, or an empty string if there is no speech.".to_string(),
            };
            let payload = serde_json::json!({
                "model": self.model,
                "temperature": 0.0,
                "max_tokens": 128,
                "messages": [{
                    "role": "user",
                    "content": [
                        { "type": "text", "text": prompt },
                        { "type": "input_audio", "input_audio": { "data": b64, "format": "wav" } }
                    ]
                }]
            });
            let mut req = self
                .client
                .post(format!("{}/chat/completions", self.base_url))
                .json(&payload)
                .timeout(std::time::Duration::from_secs(30));
            if let Some(key) = &self.key {
                req = req.bearer_auth(key);
            }
            if self.base_url.to_ascii_lowercase().contains("opencode.ai") {
                req = req.header("x-opencode-session", uuid::Uuid::new_v4().to_string());
            }
            let resp = req
                .send()
                .await
                .map_err(|e| SttError::Transport(e.to_string()))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let message = resp.text().await.unwrap_or_default();
                return Err(SttError::Http {
                    status,
                    message: bluemoon_llm::redact::scrub(&message),
                });
            }
            let v: Value = resp
                .json()
                .await
                .map_err(|e| SttError::BadResponse(e.to_string()))?;
            let text = v["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or_default();
            Ok(clean_transcript(text))
        })
    }
}

/// Resolve any Freefall/Blue Moon STT spec (`native`, `windows:sapi`, `whisper-local`,
/// `openai:<model>`, `groq:<model>`, `gemini:<model>`, `deepseek:asr`,
/// `openai-compatible:<model>`, `mock:<text>`). Uses Vault + env keys via `bluemoon_llm::key_for`.
pub fn resolve_stt(
    spec: &str,
    cfg: &bluemoon_core::config::BlueMoonConfig,
) -> Result<Box<dyn SttProvider>, SttError> {
    let trimmed = spec.trim();
    let lang = normalize_language(Some(&cfg.voice.language))
        .ok()
        .filter(|s| !s.is_empty());

    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("native")
        || trimmed.eq_ignore_ascii_case("windows:sapi")
    {
        return Ok(Box::new(crate::native_stt::WindowsNativeStt::new(lang)));
    }
    if let Some(rest) = trimmed
        .strip_prefix("mock:")
        .or_else(|| trimmed.strip_prefix("fake:"))
    {
        return Ok(Box::new(MockStt {
            text: rest.to_string(),
        }));
    }
    if trimmed == "whisper-local" || trimmed.starts_with("whisper-local:") {
        let model = trimmed
            .split_once(':')
            .map(|(_, m)| m)
            .filter(|m| !m.is_empty())
            .unwrap_or("whisper-1");
        let base = std::env::var("BLUEMOON_WHISPER_URL")
            .or_else(|_| std::env::var("FREEFALL_WHISPER_URL"))
            .unwrap_or_else(|_| cfg.provider("whisper-local").base_url);
        let base = if base.trim().is_empty() {
            "http://127.0.0.1:8178/v1".to_string()
        } else {
            base
        };
        if !is_loopback_ip(&base) {
            return Err(SttError::NotLoopback(base));
        }
        return Ok(Box::new(
            OpenAiCompatStt::new("whisper-local", base, None, model, true).with_language(lang),
        ));
    }
    if crate::local_onnx::LOADABLE
        .iter()
        .any(|s| trimmed.eq_ignore_ascii_case(s))
        || trimmed.eq_ignore_ascii_case("local")
        || trimmed.eq_ignore_ascii_case("sherpa")
        || trimmed.eq_ignore_ascii_case("onnx")
    {
        let spec = crate::local_onnx::LOADABLE
            .iter()
            .find(|s| trimmed.eq_ignore_ascii_case(s))
            .copied();
        return match crate::local_onnx::LocalOnnxStt::from_spec(spec, lang.as_deref()) {
            Ok(stt) => Ok(Box::new(stt)),
            Err(e) => Err(SttError::Transport(e)),
        };
    }
    if crate::local_speech::is_local_spec(trimmed) {
        return Err(SttError::Transport(format!(
            "local speech model {trimmed:?} weights are managed via `bluemoon speech-model`, but only the sherpa:whisper-* specs load in-process today; use `stt = \"local\"`, or pair this model with a `whisper-local` server or `native` Windows SAPI"
        )));
    }
    let (provider_name, model) = trimmed.split_once(':').unwrap_or(("openai", trimmed));
    let p = cfg.provider(provider_name);
    if p.base_url.is_empty() {
        return Err(SttError::BadResponse(format!(
            "unknown STT provider {provider_name:?}"
        )));
    }
    bluemoon_core::config::check_base_url(provider_name, &p.base_url)
        .map_err(SttError::BadResponse)?;
    let key = bluemoon_llm::key_for(cfg, provider_name).map_err(|e| match e {
        bluemoon_llm::ProviderError::KeyMissing(k) => SttError::KeyMissing(k),
        other => SttError::Transport(other.to_string()),
    })?;
    if provider_name == "gemini" || provider_name == "google" {
        let k = key.ok_or_else(|| SttError::KeyMissing("GEMINI_API_KEY".into()))?;
        return Ok(Box::new(GeminiStt::new(model, p.base_url, k, lang)));
    }
    if provider_name == "deepseek" {
        let k = key.ok_or_else(|| SttError::KeyMissing("DEEPSEEK_API_KEY".into()))?;
        return Ok(Box::new(DeepSeekStt::new(p.base_url, k)));
    }
    let full_name = if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{provider_name}:{model}")
    };
    let model_lc = model.to_ascii_lowercase();
    let uses_chat_audio = provider_name.starts_with("opencode")
        || p.base_url.to_ascii_lowercase().contains("opencode.ai")
        || (!model_lc.contains("whisper")
            && !model_lc.contains("transcribe")
            && (model_lc.contains("gemini") || model_lc.contains("audio")));
    if uses_chat_audio {
        return Ok(Box::new(OpenAiChatAudioStt::new(
            full_name, p.base_url, key, model, lang,
        )));
    }
    Ok(Box::new(
        OpenAiCompatStt::new(full_name, p.base_url, key, model, false).with_language(lang),
    ))
}

/// Scripted STT for tests.
pub struct MockStt {
    pub text: String,
}

impl SttProvider for MockStt {
    fn name(&self) -> &str {
        "mock:stt"
    }

    fn transcribe<'a>(&'a self, _samples: &'a [i16], _rate: u32) -> SttFuture<'a> {
        Box::pin(async move { Ok(self.text.clone()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_detection() {
        assert!(is_loopback_ip("http://127.0.0.1:8178/v1"));
        assert!(is_loopback_ip("http://[::1]:8178/v1"));
        assert!(!is_loopback_ip("http://localhost:8178/v1"));
        assert!(!is_loopback_ip("http://192.168.1.10:8178/v1"));
        assert!(!is_loopback_ip("https://api.openai.com/v1"));
    }

    #[test]
    fn language_normalization_matches_freefall() {
        assert_eq!(normalize_language(Some("pt-BR")).unwrap(), "pt");
        assert_eq!(normalize_language(Some("auto")).unwrap(), "");
        assert!(normalize_language(Some("english-us-long")).is_err());
    }

    #[test]
    fn resolve_stt_supports_native_whisper_and_mock() {
        let cfg = bluemoon_core::config::BlueMoonConfig::default();
        assert_eq!(resolve_stt("native", &cfg).unwrap().name(), "windows:sapi");
        assert_eq!(
            resolve_stt("whisper-local", &cfg).unwrap().name(),
            "whisper-local"
        );
        assert_eq!(resolve_stt("mock:hi", &cfg).unwrap().name(), "mock:stt");
    }

    #[test]
    fn resolve_stt_routes_opencode_zen_to_chat_audio() {
        let mut cfg = bluemoon_core::config::BlueMoonConfig::default();
        cfg.providers.insert(
            "opencode-zen".into(),
            bluemoon_core::config::ProviderConfig {
                kind: "openai-compatible".into(),
                base_url: "https://opencode.ai/zen/v1".into(),
                key_env: String::new(),
                ..Default::default()
            },
        );
        let stt = resolve_stt("opencode-zen:gemini-3.5-flash-lite", &cfg).unwrap();
        assert_eq!(stt.name(), "opencode-zen:gemini-3.5-flash-lite");
    }

    #[test]
    fn local_refuses_remote_hosts() {
        let stt = OpenAiCompatStt::local("http://192.168.1.10:8178/v1");
        let rt = tokio::runtime::Runtime::new().unwrap();
        let err = rt
            .block_on(stt.transcribe(&[0i16; 160], 16_000))
            .unwrap_err();
        assert!(matches!(err, SttError::NotLoopback(_)));
    }

    #[test]
    fn transcript_cleaning() {
        assert_eq!(
            clean_transcript("open  the [BLANK_AUDIO] file"),
            "open the file"
        );
        assert_eq!(
            clean_transcript("(laughs) hello *sighs* there ♪"),
            "hello there"
        );
        assert_eq!(clean_transcript("  spaced   out  "), "spaced out");
    }

    #[tokio::test]
    async fn mock_stt_returns_its_script() {
        let stt = MockStt {
            text: "scroll down".into(),
        };
        assert_eq!(
            stt.transcribe(&[0; 100], 16_000).await.unwrap(),
            "scroll down"
        );
    }

    #[test]
    fn base64_dep_is_used() {
        // Keep the import honest: the STT wire uses base64 elsewhere.
        use base64::Engine as _;
        let s = base64::engine::general_purpose::STANDARD.encode(b"x");
        assert_eq!(s, "eA==");
    }
}
