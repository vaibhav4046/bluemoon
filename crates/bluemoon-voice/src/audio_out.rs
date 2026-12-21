//! Real-time WASAPI / `cpal` PCM16LE audio output player for Live voice replies.
//!
//! Accepts variable sample-rate mono PCM16LE chunks, linearly resamples to the
//! default output device's sample rate, fills all output channels cleanly, and
//! supports instant `stop()` on human barge-in.

use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Default)]
struct PlaybackQueue {
    samples: VecDeque<i16>,
}

/// Asynchronous PCM16 audio output player backed by `cpal` default output device.
pub struct AudioPlayer {
    queue: Arc<Mutex<PlaybackQueue>>,
    device_rate: u32,
    #[cfg(not(test))]
    _stream: Option<cpal::Stream>,
}

// `cpal::Stream` is `!Send` on some targets, though safe on Windows WASAPI when kept alive on creator thread.
#[cfg(not(test))]
unsafe impl Send for AudioPlayer {}
#[cfg(not(test))]
unsafe impl Sync for AudioPlayer {}

impl AudioPlayer {
    /// Start audio output on the default Windows playback device (returns `None` on headless hosts).
    pub fn start() -> Option<Self> {
        #[cfg(test)]
        {
            Some(Self::mock(24_000))
        }
        #[cfg(not(test))]
        {
            use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
            use cpal::SampleFormat;
            let host = cpal::default_host();
            let device = host.default_output_device()?;
            let config = device.default_output_config().ok()?;
            let device_rate = config.sample_rate().0;
            let channels = usize::from(config.channels()).max(1);
            let queue = Arc::new(Mutex::new(PlaybackQueue::default()));
            let q_cb = queue.clone();
            let stream_cfg: cpal::StreamConfig = config.clone().into();
            let stream = match config.sample_format() {
                SampleFormat::F32 => device.build_output_stream(
                    &stream_cfg,
                    move |data: &mut [f32], _| {
                        let mut q = q_cb.lock();
                        for frame in data.chunks_mut(channels) {
                            let s = q
                                .samples
                                .pop_front()
                                .map(|v| f32::from(v) / 32768.0)
                                .unwrap_or(0.0);
                            for ch in frame {
                                *ch = s;
                            }
                        }
                    },
                    |err| tracing::warn!("audio output error: {err}"),
                    None,
                ),
                SampleFormat::I16 => device.build_output_stream(
                    &stream_cfg,
                    move |data: &mut [i16], _| {
                        let mut q = q_cb.lock();
                        for frame in data.chunks_mut(channels) {
                            let s = q.samples.pop_front().unwrap_or(0);
                            for ch in frame {
                                *ch = s;
                            }
                        }
                    },
                    |err| tracing::warn!("audio output error: {err}"),
                    None,
                ),
                _ => return None,
            }
            .ok()?;
            stream.play().ok()?;
            Some(Self {
                queue,
                device_rate,
                _stream: Some(stream),
            })
        }
    }

    pub fn mock(device_rate: u32) -> Self {
        Self {
            queue: Arc::new(Mutex::new(PlaybackQueue::default())),
            device_rate: device_rate.max(8000),
            #[cfg(not(test))]
            _stream: None,
        }
    }

    /// Enqueue mono PCM16LE bytes recorded at `sample_rate` for playback.
    pub fn push_pcm16(&self, pcm16le: &[u8], sample_rate: u32) {
        if pcm16le.len() < 2 {
            return;
        }
        let mono: Vec<i16> = pcm16le
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        let resampled = if sample_rate == 0 || sample_rate == self.device_rate {
            mono
        } else {
            crate::mic::resample(&mono, sample_rate, self.device_rate)
        };
        let mut q = self.queue.lock();
        // Bound buffer (~8 seconds) so runaway bursts do not lag endlessly.
        let cap = (self.device_rate as usize) * 8;
        while q.samples.len() + resampled.len() > cap && !q.samples.is_empty() {
            q.samples.pop_front();
        }
        q.samples.extend(resampled);
    }

    /// Clear queued audio immediately (human barge-in).
    pub fn stop(&self) {
        self.queue.lock().samples.clear();
    }

    pub fn queued_samples(&self) -> usize {
        self.queue.lock().samples.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_pushes_resamples_and_stops() {
        let player = AudioPlayer::mock(48_000);
        let pcm = [0u8, 0, 16, 39, 32, 78, 48, 117]; // 4 samples @ 24kHz
        player.push_pcm16(&pcm, 24_000);
        assert!(player.queued_samples() >= 6);
        player.stop();
        assert_eq!(player.queued_samples(), 0);
    }
}
