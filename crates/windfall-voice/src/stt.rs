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
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("transport: {0}")]
    Transport(String),
    #[error("bad response: {0}")]
    BadResponse(String),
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

fn is_loopback(url: &str) -> bool {
    matches!(host_of(url), "127.0.0.1" | "localhost" | "::1" | "[::1]")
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
            client: reqwest::Client::new(),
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
            if self.loopback_only && !is_loopback(&self.base_url) {
                return Err(SttError::NotLoopback(self.base_url.clone()));
            }
            let wav = crate::wav::write_wav_bytes(samples, rate);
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
                    message: windfall_llm::redact::scrub(&message),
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
        assert!(is_loopback("http://127.0.0.1:8178/v1"));
        assert!(is_loopback("http://localhost:8178/v1"));
        assert!(is_loopback("http://[::1]:8178/v1"));
        assert!(!is_loopback("http://192.168.1.10:8178/v1"));
        assert!(!is_loopback("https://api.openai.com/v1"));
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
