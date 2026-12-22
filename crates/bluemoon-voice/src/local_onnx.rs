//! Local offline speech recognition through sherpa-onnx (ONNX Runtime).
//!
//! Weights come from the pinned catalog in [`crate::local_speech`] and are
//! installed with `bluemoon speech-model install <spec>`. This module only
//! loads them and runs Whisper on 16 kHz mono audio: no network, no key, no
//! external server.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use sherpa_rs::transducer::{TransducerConfig, TransducerRecognizer};
use sherpa_rs::whisper::{WhisperConfig, WhisperRecognizer};

use crate::local_speech;
use crate::stt::{clean_transcript, normalize_language, SttError, SttFuture, SttProvider};

/// Catalog specs the local engine can load, best default first.
pub const LOADABLE: &[&str] = &[
    // First: with an Indian-English voice, noise and a poor microphone it heard
    // 23 of 40 commands, and whisper-base.en 13 of 40. It is also quicker.
    "sherpa:parakeet-v3",
    "sherpa:whisper-base.en",
    "sherpa:whisper-small",
    "sherpa:whisper-base",
    "sherpa:whisper-tiny.en",
    "sherpa:whisper-tiny",
];

/// The two model families that the engine runs.
enum Engine {
    Whisper(WhisperRecognizer),
    /// Parakeet: encoder, decoder and joiner.
    Transducer(TransducerRecognizer),
}

impl Engine {
    fn transcribe(&mut self, audio: &[f32]) -> String {
        match self {
            Engine::Whisper(r) => r.transcribe(16_000, audio).text,
            Engine::Transducer(r) => r.transcribe(16_000, audio),
        }
    }
}

/// Offline speech recognition on the CPU.
pub struct LocalOnnxStt {
    inner: Arc<Mutex<Engine>>,
    dir: PathBuf,
}

impl LocalOnnxStt {
    /// Model directory to load: the env override, else the best installed spec.
    pub fn installed_dir() -> Option<PathBuf> {
        if let Ok(dir) = std::env::var("BLUEMOON_LOCAL_STT_MODEL") {
            let path = PathBuf::from(dir);
            if path.is_dir() {
                return Some(path);
            }
        }
        LOADABLE
            .iter()
            .find(|spec| local_speech::installed(spec))
            .and_then(|spec| local_speech::model_dir(spec))
    }

    /// Whether any local model is installed.
    pub fn available() -> bool {
        Self::installed_dir().is_some()
    }

    /// Find the encoder, decoder and tokens files in `dir` (int8 preferred).
    pub fn model_files(dir: &Path) -> Result<(PathBuf, PathBuf, PathBuf), String> {
        let entries =
            std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let mut encoders = Vec::new();
        let mut decoders = Vec::new();
        let mut tokens = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(".onnx") && name.contains("encoder") {
                encoders.push(path);
            } else if name.ends_with(".onnx") && name.contains("decoder") {
                decoders.push(path);
            } else if name.ends_with("tokens.txt") {
                tokens.push(path);
            }
        }
        let pick = |mut files: Vec<PathBuf>, what: &str| -> Result<PathBuf, String> {
            files.sort_by_key(|p| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if name.contains(".int8.") {
                    0
                } else {
                    1
                }
            });
            files
                .into_iter()
                .next()
                .ok_or_else(|| format!("no {what} file in {}", dir.display()))
        };
        Ok((
            pick(encoders, "encoder")?,
            pick(decoders, "decoder")?,
            pick(tokens, "tokens")?,
        ))
    }

    /// Load one model directory. `language` is an ISO 639-1 hint ("" = English).
    pub fn load(dir: &Path, language: Option<&str>) -> Result<Self, String> {
        let (encoder, decoder, tokens) = Self::model_files(dir)?;
        if let Some(joiner) = joiner_file(dir) {
            let recognizer = TransducerRecognizer::new(TransducerConfig {
                encoder: encoder.to_string_lossy().into_owned(),
                decoder: decoder.to_string_lossy().into_owned(),
                joiner: joiner.to_string_lossy().into_owned(),
                tokens: tokens.to_string_lossy().into_owned(),
                model_type: "nemo_transducer".into(),
                num_threads: 4,
                sample_rate: 16_000,
                feature_dim: 80,
                ..Default::default()
            })
            .map_err(|e| format!("cannot load the local speech model: {e}"))?;
            return Ok(Self {
                inner: Arc::new(Mutex::new(Engine::Transducer(recognizer))),
                dir: dir.to_path_buf(),
            });
        }
        let language = normalize_language(language).unwrap_or_default();
        let language = if language.is_empty() {
            "en".to_string()
        } else {
            language
        };
        let recognizer = WhisperRecognizer::new(WhisperConfig {
            encoder: encoder.to_string_lossy().into_owned(),
            decoder: decoder.to_string_lossy().into_owned(),
            tokens: tokens.to_string_lossy().into_owned(),
            language,
            num_threads: Some(4),
            ..Default::default()
        })
        .map_err(|e| format!("cannot load the local speech model: {e}"))?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Engine::Whisper(recognizer))),
            dir: dir.to_path_buf(),
        })
    }

    /// Load an installed model. `spec` picks an exact pinned model; `None`
    /// takes the best installed one.
    pub fn from_spec(spec: Option<&str>, language: Option<&str>) -> Result<Self, String> {
        let dir = match spec {
            Some(spec) => {
                if !local_speech::installed(spec) {
                    return Err(format!(
                        "local speech model {spec:?} is not installed (run `bluemoon speech-model install {spec}`)"
                    ));
                }
                local_speech::model_dir(spec)
                    .ok_or_else(|| format!("unknown local speech model {spec:?}"))?
            }
            None => Self::installed_dir().ok_or_else(|| {
                "no local speech model is installed (run `bluemoon speech-model install sherpa:whisper-base.en`)"
                    .to_string()
            })?,
        };
        Self::load(&dir, language)
    }

    /// The model directory this recognizer loaded.
    pub fn model_dir(&self) -> &Path {
        &self.dir
    }
}

impl SttProvider for LocalOnnxStt {
    fn name(&self) -> &str {
        "local:onnx"
    }

    fn transcribe<'a>(&'a self, samples: &'a [i16], rate: u32) -> SttFuture<'a> {
        Box::pin(async move {
            let sixteen_k = crate::mic::resample(samples, rate, 16_000);
            let audio: Vec<f32> = sixteen_k.iter().map(|s| f32::from(*s) / 32768.0).collect();
            let inner = self.inner.clone();
            let text = tokio::task::spawn_blocking(move || {
                let mut recognizer = inner.lock();
                recognizer.transcribe(&audio)
            })
            .await
            .map_err(|e| SttError::Transport(format!("local speech task failed: {e}")))?;
            Ok(clean_transcript(&text))
        })
    }
}

/// The third file that only a transducer model has.
fn joiner_file(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        (name.starts_with("joiner") && name.ends_with(".onnx")).then(|| entry.path())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_model_files_and_prefers_int8() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("m-encoder.onnx"), b"x").unwrap();
        std::fs::write(dir.path().join("m-encoder.int8.onnx"), b"x").unwrap();
        std::fs::write(dir.path().join("m-decoder.onnx"), b"x").unwrap();
        std::fs::write(dir.path().join("m-decoder.int8.onnx"), b"x").unwrap();
        std::fs::write(dir.path().join("m-tokens.txt"), b"x").unwrap();
        let (encoder, decoder, tokens) = LocalOnnxStt::model_files(dir.path()).unwrap();
        assert!(encoder.to_string_lossy().contains("int8"), "{encoder:?}");
        assert!(decoder.to_string_lossy().contains("int8"), "{decoder:?}");
        assert!(tokens.to_string_lossy().ends_with("tokens.txt"));
    }

    #[test]
    fn missing_files_are_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = LocalOnnxStt::model_files(dir.path()).unwrap_err();
        assert!(err.contains("no encoder file"), "{err}");
        std::fs::write(dir.path().join("m-encoder.onnx"), b"x").unwrap();
        let err = LocalOnnxStt::model_files(dir.path()).unwrap_err();
        assert!(err.contains("no decoder file"), "{err}");
    }

    #[test]
    fn uninstalled_spec_is_a_clear_error() {
        let err = match LocalOnnxStt::from_spec(Some("sherpa:not-a-model"), Some("en")) {
            Ok(_) => panic!("expected an error"),
            Err(e) => e,
        };
        assert!(err.contains("not installed"), "{err}");
    }
}
