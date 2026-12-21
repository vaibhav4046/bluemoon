//! Opt-in smoke test for the sherpa-onnx local speech engine.
//!
//! It needs real ONNX model files and a 16 kHz WAV, so it skips silently
//! unless `BLUEMOON_SHERPA_MODEL_DIR` (and optionally `BLUEMOON_SHERPA_WAV`)
//! are set. Run it explicitly:
//!
//! ```text
//! $env:BLUEMOON_SHERPA_MODEL_DIR = '...\sherpa-whisper-tiny.en'
//! $env:BLUEMOON_SHERPA_WAV = '...\test-speech.wav'
//! cargo test -p bluemoon-voice --test sherpa_smoke -- --nocapture
//! ```

use std::path::Path;

use bluemoon_voice::{LocalOnnxStt, SttProvider};

#[tokio::test]
async fn transcribes_a_wav_when_the_model_is_present() {
    let Ok(root) = std::env::var("BLUEMOON_SHERPA_MODEL_DIR") else {
        eprintln!("skipped: BLUEMOON_SHERPA_MODEL_DIR is not set");
        return;
    };
    if root.trim().is_empty() {
        eprintln!("skipped: BLUEMOON_SHERPA_MODEL_DIR is empty");
        return;
    }
    let wav = std::env::var("BLUEMOON_SHERPA_WAV").unwrap_or_default();
    if wav.trim().is_empty() {
        eprintln!("skipped: BLUEMOON_SHERPA_WAV is not set");
        return;
    }
    let (samples, rate) = bluemoon_voice::read_wav(Path::new(&wav)).expect("read the WAV");
    let stt = LocalOnnxStt::load(Path::new(&root), Some("en")).expect("load the local model");
    let text = stt.transcribe(&samples, rate).await.expect("transcribe");
    println!("TEXT={text:?}");
    assert!(
        !text.trim().is_empty(),
        "the model returned an empty transcript"
    );
}
