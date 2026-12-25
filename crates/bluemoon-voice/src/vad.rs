//! Energy-based voice activity detection, the offline fallback when no ONNX
//! VAD model is installed.
//!
//! Stateful on purpose: a 30 ms chunk is not speech or silence by itself, the
//! utterance around it decides. Starts after `start_ms` of voiced audio,
//! ends after `hangover_ms` of silence or at `max_utterance_s`.

/// RMS in dBFS of PCM16 samples.
pub fn rms_dbfs(samples: &[i16]) -> f64 {
    if samples.is_empty() {
        return -100.0;
    }
    let sum: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    let rms = (sum / samples.len() as f64).sqrt();
    if rms <= 0.0 {
        return -100.0;
    }
    20.0 * (rms / 32768.0).log10()
}

/// What the VAD says about the chunk just fed.
#[derive(Debug, Clone, PartialEq)]
pub enum VadEvent {
    /// Nothing happening.
    Idle,
    /// Speech started; the pre-roll is included in the utterance.
    Start,
    /// Speech ongoing; the full utterance so far.
    Speech(Vec<i16>),
    /// Speech ended; the final utterance.
    End(Vec<i16>),
}

/// Answers "is this chunk speech?" for chunks of the capture rate.
pub type Detector = Box<dyn FnMut(&[i16]) -> bool>;

/// The Silero model as a detector. It tells speech from fans, keys and music.
/// `None` when the model is not installed.
pub fn silero(rate: u32) -> Option<Detector> {
    let spec = "sherpa:silero-vad";
    if !crate::local_speech::installed(spec) {
        return None;
    }
    let model = crate::local_speech::model_dir(spec)?.join("silero_vad.onnx");
    let mut vad = sherpa_rs::silero_vad::SileroVad::new(
        sherpa_rs::silero_vad::SileroVadConfig {
            model: model.to_string_lossy().into_owned(),
            min_silence_duration: 0.1,
            min_speech_duration: 0.1,
            max_speech_duration: 30.0,
            ..Default::default()
        },
        60.0,
    )
    .ok()?;
    Some(Box::new(move |chunk: &[i16]| {
        let audio: Vec<f32> = crate::mic::resample(chunk, rate, 16_000)
            .iter()
            .map(|s| f32::from(*s) / 32768.0)
            .collect();
        vad.accept_waveform(audio);
        let speech = vad.is_speech();
        // Only the live answer is used, so finished segments are dropped.
        vad.clear();
        speech
    }))
}

/// Sentence boundaries. Speech is decided by loudness, or by a [`Detector`].
pub struct EnergyVad {
    detector: Option<Detector>,
    rate: u32,
    margin_db: f64,
    min_db: f64,
    start_ms: f64,
    hangover_ms: f64,
    max_utterance_s: f64,
    noise_db: f64,
    in_speech: bool,
    voiced_ms: f64,
    silence_ms: f64,
    utterance: Vec<i16>,
    /// Samples of the utterance up to its last voiced chunk.
    voiced_end: usize,
    pre_roll: std::collections::VecDeque<i16>,
    pre_roll_max: usize,
}

impl EnergyVad {
    pub fn new(rate: u32) -> Self {
        Self {
            detector: None,
            rate,
            margin_db: 12.0,
            min_db: -45.0,
            start_ms: 90.0,
            hangover_ms: 500.0,
            max_utterance_s: 20.0,
            noise_db: -60.0,
            in_speech: false,
            voiced_ms: 0.0,
            silence_ms: 0.0,
            utterance: Vec::new(),
            voiced_end: 0,
            pre_roll: std::collections::VecDeque::new(),
            pre_roll_max: (rate as f64 * 0.3) as usize,
        }
    }

    /// Set the silence that ends an utterance.
    pub fn with_hangover_ms(mut self, ms: f64) -> Self {
        self.hangover_ms = ms;
        self
    }

    /// Use a model to decide what is speech.
    pub fn with_detector(mut self, detector: Option<Detector>) -> Self {
        self.detector = detector;
        self
    }

    /// True between sentences.
    pub fn is_idle(&self) -> bool {
        !self.in_speech && self.voiced_ms == 0.0
    }

    /// Silence at the end of the sentence in progress.
    pub fn silence_ms(&self) -> f64 {
        self.silence_ms
    }

    /// Where the voice stopped, in samples of the last sentence. Audio up to
    /// here holds every word.
    pub fn voiced_end(&self) -> usize {
        self.voiced_end
    }

    pub fn set_hangover_ms(&mut self, ms: f64) {
        self.hangover_ms = ms;
    }

    /// Feed one chunk (any length). Returns what changed.
    pub fn push(&mut self, chunk: &[i16]) -> VadEvent {
        let chunk_ms = chunk.len() as f64 * 1000.0 / f64::from(self.rate);
        let db = rms_dbfs(chunk);
        let threshold = self.min_db.max(self.noise_db + self.margin_db);
        let voiced = match &mut self.detector {
            Some(is_speech) => is_speech(chunk),
            None => db > threshold,
        };
        if !self.in_speech {
            // Learn the room while nobody talks.
            self.noise_db = 0.95 * self.noise_db + 0.05 * db;
            for s in chunk {
                self.pre_roll.push_back(*s);
            }
            while self.pre_roll.len() > self.pre_roll_max * 2 {
                self.pre_roll.pop_front();
            }
        }
        if self.in_speech {
            self.utterance.extend_from_slice(chunk);
            if voiced {
                self.silence_ms = 0.0;
                self.voiced_end = self.utterance.len();
            } else {
                self.silence_ms += chunk_ms;
            }
            let too_long =
                self.utterance.len() as f64 / f64::from(self.rate) >= self.max_utterance_s;
            if self.silence_ms >= self.hangover_ms || too_long {
                self.in_speech = false;
                self.voiced_ms = 0.0;
                self.silence_ms = 0.0;
                let done = std::mem::take(&mut self.utterance);
                return VadEvent::End(done);
            }
            return VadEvent::Speech(self.utterance.clone());
        }
        if voiced {
            self.voiced_ms += chunk_ms;
            if self.voiced_ms >= self.start_ms {
                self.in_speech = true;
                self.silence_ms = 0.0;
                // Include the pre-roll so the first word is not clipped.
                self.utterance = self.pre_roll.drain(..).collect();
                self.utterance.extend_from_slice(chunk);
                self.voiced_end = self.utterance.len();
                return VadEvent::Start;
            }
        } else {
            self.voiced_ms = 0.0;
        }
        VadEvent::Idle
    }

    /// Force the current utterance to end (end of file, stop pressed).
    pub fn flush(&mut self) -> Option<Vec<i16>> {
        if self.in_speech {
            self.in_speech = false;
            self.voiced_ms = 0.0;
            self.silence_ms = 0.0;
            Some(std::mem::take(&mut self.utterance))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(amp: i16, n: usize) -> Vec<i16> {
        vec![amp; n]
    }

    #[test]
    fn silence_is_idle() {
        let mut vad = EnergyVad::new(16_000);
        for _ in 0..20 {
            assert_eq!(vad.push(&chunk(0, 480)), VadEvent::Idle);
        }
    }

    #[test]
    fn speech_starts_and_ends() {
        let mut vad = EnergyVad::new(16_000);
        // 5 chunks of loud audio (30 ms each -> 150 ms > 90 ms start).
        let mut started = false;
        for _ in 0..5 {
            if matches!(vad.push(&chunk(8000, 480)), VadEvent::Start) {
                started = true;
            }
        }
        assert!(started, "speech must start");
        // Then 600 ms of silence ends it (hangover 500 ms).
        let mut ended = None;
        for _ in 0..25 {
            if let VadEvent::End(u) = vad.push(&chunk(0, 480)) {
                ended = Some(u);
                break;
            }
        }
        let utterance = ended.expect("speech must end");
        assert!(utterance.len() >= 480 * 5);
    }

    #[test]
    fn short_blips_do_not_start() {
        let mut vad = EnergyVad::new(16_000);
        assert_eq!(vad.push(&chunk(8000, 480)), VadEvent::Idle); // 30 ms < 90 ms
        assert_eq!(vad.push(&chunk(0, 480)), VadEvent::Idle);
    }

    #[test]
    fn flush_ends_an_open_utterance() {
        let mut vad = EnergyVad::new(16_000);
        for _ in 0..5 {
            vad.push(&chunk(8000, 480));
        }
        assert!(vad.flush().is_some());
        assert!(vad.flush().is_none());
    }

    #[test]
    fn rms_of_full_scale_is_near_zero_db() {
        let db = rms_dbfs(&[32767, -32768, 32767, -32768]);
        assert!(db > -1.0 && db <= 0.0, "{db}");
        assert_eq!(rms_dbfs(&[]), -100.0);
        assert_eq!(rms_dbfs(&[0, 0]), -100.0);
    }
}

/// Raises a quiet voice before the detector and the recognizer hear it. A
/// signal that is quiet and narrow, as from a poor microphone, loses sentences.
#[derive(Default)]
pub struct Gain {
    /// The loudest recent sample. It falls slowly, so a pause stays a pause.
    peak: f32,
}

impl Gain {
    pub fn raise(&mut self, chunk: &mut [i16]) {
        const TARGET: f32 = 12_000.0;
        const MOST: f32 = 8.0;
        // Under this a chunk is the room, not a voice. It stays as it is, so
        // silence still reads as silence and nothing is written for it.
        const FLOOR: f32 = 300.0;
        let loudest = chunk
            .iter()
            .map(|s| f32::from(*s).abs())
            .fold(0.0, f32::max);
        // Half in about 0.7 s: one click must not silence the gain for long.
        self.peak = (self.peak * 0.97).max(loudest);
        if loudest < FLOOR {
            return;
        }
        let by = (TARGET / self.peak.max(1.0)).clamp(1.0, MOST);
        for s in chunk {
            *s = (f32::from(*s) * by).clamp(-32_768.0, 32_767.0) as i16;
        }
    }
}

#[cfg(test)]
mod gain_tests {
    use super::Gain;

    #[test]
    fn a_quiet_voice_is_raised_and_a_loud_one_stays() {
        let mut quiet = [1_200i16, -1_500, 900];
        Gain::default().raise(&mut quiet);
        assert!(quiet[1] < -9_000, "{quiet:?}");

        let mut loud = [20_000i16, -32_768, 5];
        Gain::default().raise(&mut loud);
        assert_eq!(loud, [20_000, -32_768, 5]);

        // A short pause after loud words is not blown up to full level.
        let mut gain = Gain::default();
        gain.raise(&mut [20_000]);
        let mut pause = [100i16];
        gain.raise(&mut pause);
        assert_eq!(pause, [100]);

        // A quiet room with no voice is not raised.
        let mut room = [250i16, -120, 40];
        Gain::default().raise(&mut room);
        assert_eq!(room, [250, -120, 40]);
    }
}
