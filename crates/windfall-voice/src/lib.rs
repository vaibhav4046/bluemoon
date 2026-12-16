//! Windfall voice: microphone capture, WAV replay, VAD, pluggable STT and the
//! speculative early-start pipeline.

pub mod mic;
pub mod stt;
pub mod tts;
pub mod vad;
pub mod wav;

pub use mic::{devices, resample, MicCapture};
pub use stt::{clean_transcript, MockStt, OpenAiCompatStt, SttError, SttProvider};
pub use vad::{EnergyVad, VadEvent};
pub use wav::{read_wav, read_wav_bytes, write_wav, write_wav_bytes, WavError};
