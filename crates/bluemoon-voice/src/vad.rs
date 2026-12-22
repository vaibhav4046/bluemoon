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

/// The energy VAD.
#[derive(Debug)]
pub struct EnergyVad {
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
    pre_roll: std::collections::VecDeque<i16>,
    pre_roll_max: usize,
}

impl EnergyVad {
    pub fn new(rate: u32) -> Self {
        Self {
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
            pre_roll: std::collections::VecDeque::new(),
            pre_roll_max: (rate as f64 * 0.3) as usize,
        }
    }

    /// Set the silence that ends an utterance.
    pub fn with_hangover_ms(mut self, ms: f64) -> Self {
        self.hangover_ms = ms;
        self
    }

    pub fn set_hangover_ms(&mut self, ms: f64) {
        self.hangover_ms = ms;
    }

    /// Feed one chunk (any length). Returns what changed.
    pub fn push(&mut self, chunk: &[i16]) -> VadEvent {
        let chunk_ms = chunk.len() as f64 * 1000.0 / f64::from(self.rate);
        let db = rms_dbfs(chunk);
        let threshold = self.min_db.max(self.noise_db + self.margin_db);
        let voiced = db > threshold;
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
