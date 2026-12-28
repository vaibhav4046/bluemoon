//! Microphone capture through WASAPI (via cpal).
//!
//! The cpal stream is created, played and dropped on one dedicated thread -
//! WASAPI streams are thread-affine - and chunks of mono i16 audio arrive on a
//! channel. The device's native rate is kept; the caller resamples if needed.

use crossbeam_channel::{bounded, Receiver};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Input device names on this machine.
pub fn devices() -> Result<Vec<String>, String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let mut out = Vec::new();
    if let Ok(list) = host.input_devices() {
        for d in list {
            if let Ok(name) = d.name() {
                out.push(name);
            }
        }
    }
    Ok(out)
}

/// The name of the microphone in use.
pub fn input_name() -> Option<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host().default_input_device()?.name().ok()
}

/// The name of the current output device.
pub fn output_name() -> Option<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host().default_output_device()?.name().ok()
}

/// Pieces of 30 ms that can wait: 30 s. A full queue throws sound away, and a busy
/// PC can stop the reader for some seconds.
const WAITING_CHUNKS: usize = 1000;

/// A running microphone capture.
pub struct MicCapture {
    stop: Arc<AtomicBool>,
    rx: Receiver<Vec<i16>>,
    rate: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

impl MicCapture {
    /// Start capturing from the default input device in ~30 ms chunks.
    pub fn start() -> Result<Self, String> {
        Self::open(false, None)
    }

    /// Start with the microphone that has `name` in its name. An empty name,
    /// or a name that is not there, takes the standard microphone.
    pub fn start_named(name: &str) -> Result<Self, String> {
        let name = name.trim().to_lowercase();
        Self::open(false, Some(name).filter(|n| !n.is_empty()))
    }

    /// Capture what the PC itself plays (WASAPI loopback).
    pub fn start_loopback() -> Result<Self, String> {
        Self::open(true, None)
    }

    /// Play a recording as if a person speaks now. Tests of the whole voice
    /// loop use it.
    pub fn from_recording(samples: Vec<i16>, rate: u32) -> Self {
        let (tx, rx) = bounded::<Vec<i16>>(64);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let join = std::thread::spawn(move || {
            let chunk = rate as usize * 30 / 1000;
            let began = std::time::Instant::now();
            for (n, part) in samples.chunks(chunk.max(1)).enumerate() {
                let due = std::time::Duration::from_millis(30 * (n as u64 + 1));
                std::thread::sleep(due.saturating_sub(began.elapsed()));
                if flag.load(Ordering::SeqCst) || tx.send(part.to_vec()).is_err() {
                    return;
                }
            }
        });
        Self {
            stop,
            rx,
            rate,
            join: Some(join),
        }
    }

    fn open(loopback: bool, name: Option<String>) -> Result<Self, String> {
        let (tx, rx) = bounded::<Vec<i16>>(WAITING_CHUNKS);
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        let stop_thread = stop.clone();
        let join = std::thread::Builder::new()
            .name("bluemoon-mic".into())
            .spawn(move || mic_thread(tx, stop_thread, ready_tx, loopback, name))
            .map_err(|e| e.to_string())?;
        let rate = ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| "mic did not start".to_string())??;
        Ok(Self {
            stop,
            rx,
            rate,
            join: Some(join),
        })
    }

    /// Sample rate of the captured audio.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Block for the next chunk of mono audio.
    pub fn next_chunk(&self, timeout: std::time::Duration) -> Option<Vec<i16>> {
        self.rx.recv_timeout(timeout).ok()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for MicCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn mic_thread(
    tx: crossbeam_channel::Sender<Vec<i16>>,
    stop: Arc<AtomicBool>,
    ready: std::sync::mpsc::Sender<Result<u32, String>>,
    loopback: bool,
    name: Option<String>,
) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;

    let host = cpal::default_host();
    // On Windows an input stream on the output device records what it plays.
    let found = if loopback {
        host.default_output_device()
    } else {
        let named = name.and_then(|name| {
            host.input_devices()
                .ok()?
                .find(|d| d.name().is_ok_and(|n| n.to_lowercase().contains(&name)))
        });
        named.or_else(|| host.default_input_device())
    };
    let Some(device) = found else {
        let _ = ready.send(Err("no default input device".into()));
        return;
    };
    let described = if loopback {
        device.default_output_config()
    } else {
        device.default_input_config()
    };
    let config = match described {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(format!("input config: {e}")));
            return;
        }
    };
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let stream_config = cpal::StreamConfig {
        channels: config.channels(),
        sample_rate: config.sample_rate(),
        buffer_size: cpal::BufferSize::Default,
    };
    let chunk_samples = (rate as usize / 1000 * 30).max(1); // 30 ms
    let mut acc: Vec<i16> = Vec::with_capacity(chunk_samples);
    let tx2 = tx.clone();

    let mut push = move |mono: i16| {
        acc.push(mono);
        if acc.len() >= chunk_samples {
            let _ = tx2.try_send(std::mem::take(&mut acc));
            acc = Vec::with_capacity(chunk_samples);
        }
    };

    let err_fn = |e| eprintln!("audio stream error: {e}");
    let stream = match config.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            &stream_config,
            move |data: &[f32], _| {
                for frame in data.chunks(channels) {
                    let sum: f32 = frame.iter().sum();
                    push((sum / channels as f32 * 32767.0).clamp(-32768.0, 32767.0) as i16);
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &stream_config,
            move |data: &[i16], _| {
                for frame in data.chunks(channels) {
                    let sum: i32 = frame.iter().map(|s| i32::from(*s)).sum();
                    push((sum / channels as i32) as i16);
                }
            },
            err_fn,
            None,
        ),
        other => {
            let _ = ready.send(Err(format!("unsupported sample format {other:?}")));
            return;
        }
    };
    let stream = match stream {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(format!("build stream: {e}")));
            return;
        }
    };
    if let Err(e) = stream.play() {
        let _ = ready.send(Err(format!("play: {e}")));
        return;
    }
    let _ = ready.send(Ok(rate));
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    drop(stream);
}

/// Linear resample of mono i16 audio. Pure, so it is tested.
pub fn resample(samples: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == to || samples.is_empty() || from == 0 || to == 0 {
        return samples.to_vec();
    }
    let ratio = f64::from(from) / f64::from(to);
    let out_len = (samples.len() as f64 / ratio).ceil() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let i0 = pos.floor() as usize;
        let frac = pos - i0 as f64;
        let s0 = f64::from(*samples.get(i0).unwrap_or(&0));
        let s1 = f64::from(*samples.get(i0 + 1).unwrap_or(&samples[samples.len() - 1]));
        out.push((s0 + (s1 - s0) * frac).clamp(-32768.0, 32767.0) as i16);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_identity() {
        let s = vec![1i16, 2, 3];
        assert_eq!(resample(&s, 16_000, 16_000), s);
    }

    #[test]
    fn resample_downshifts_length() {
        let s = vec![100i16; 48_000];
        let out = resample(&s, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|v| *v == 100));
    }

    #[test]
    fn resample_upshifts_length() {
        let s = vec![5i16; 8_000];
        let out = resample(&s, 8_000, 16_000);
        assert_eq!(out.len(), 16_000);
    }

    #[test]
    fn resample_empty() {
        assert!(resample(&[], 48_000, 16_000).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn device_enumeration_works() {
        // The list may be empty on a machine without a mic, but it must not error.
        assert!(devices().is_ok());
    }
}
