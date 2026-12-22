//! Blue Moon voice: microphone capture, WAV replay, VAD, pluggable STT and the
//! speculative early-start pipeline.

pub mod audio_out;
pub mod local_onnx;
pub mod local_speech;
pub mod mic;
pub mod mic_volume;
pub mod native_stt;
pub mod stt;
pub mod tts;
pub mod vad;
pub mod wav;

pub use audio_out::AudioPlayer;
pub use local_onnx::LocalOnnxStt;
pub use mic::{devices, resample, MicCapture};
pub use native_stt::{recognizer_available, WindowsNativeStt};
pub use stt::{
    clean_transcript, normalize_language, probe_local, resolve_stt, DeepSeekStt, GeminiStt,
    MockStt, OpenAiCompatStt, SttError, SttProvider,
};
pub use tts::{list_voices, Speaker, WindowsTts};
pub use vad::{rms_dbfs, silero, Detector, EnergyVad, VadEvent};
pub use wav::{read_wav, read_wav_bytes, write_wav, write_wav_bytes, WavError};
