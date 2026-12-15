//! WAV reading and writing without dependencies.
//!
//! Handles the RIFF chunks real recorders produce (odd-sized chunks and a
//! `LIST` block before `data` are common), refuses truncated files, and always
//! writes canonical 16-bit PCM.

use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum WavError {
    #[error("not a RIFF/WAVE file")]
    NotWav,
    #[error("unsupported WAV format (only PCM16 is supported, got format {0})")]
    Unsupported(u16),
    #[error("truncated WAV: expected {expected} bytes of audio, found {found}")]
    Truncated { expected: usize, found: usize },
    #[error("no data chunk")]
    NoData,
    #[error("I/O: {0}")]
    Io(String),
}

/// Read a WAV file as mono-ish PCM16 plus its sample rate.
/// Multi-channel audio is downmixed to mono by averaging.
pub fn read_wav_bytes(bytes: &[u8]) -> Result<(Vec<i16>, u32), WavError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWav);
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None; // (format, channels, rate, bits)
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body_start = pos + 8;
        let body_end = body_start.saturating_add(size).min(bytes.len());
        let body = &bytes[body_start..body_end];
        match id {
            b"fmt " if body.len() >= 16 => {
                let format = u16::from_le_bytes(body[0..2].try_into().unwrap());
                let channels = u16::from_le_bytes(body[2..4].try_into().unwrap());
                let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                let bits = u16::from_le_bytes(body[14..16].try_into().unwrap());
                fmt = Some((format, channels, rate, bits));
            }
            b"data" => data = Some(body),
            _ => {}
        }
        pos = body_start + size + (size & 1); // chunks are word-aligned
    }
    let (format, channels, rate, _bits) = fmt.ok_or(WavError::NotWav)?;
    if format != 1 {
        return Err(WavError::Unsupported(format));
    }
    let data = data.ok_or(WavError::NoData)?;
    let channels = channels.max(1) as usize;
    let frames = data.len() / 2 / channels;
    let expected = frames * channels * 2;
    if data.len() < expected {
        return Err(WavError::Truncated {
            expected,
            found: data.len(),
        });
    }
    let mut out = Vec::with_capacity(frames);
    for i in 0..frames {
        let mut sum = 0i32;
        for c in 0..channels {
            let idx = (i * channels + c) * 2;
            sum += i32::from(i16::from_le_bytes([data[idx], data[idx + 1]]));
        }
        out.push((sum / channels as i32) as i16);
    }
    Ok((out, rate))
}

/// Read a WAV file.
pub fn read_wav(path: &std::path::Path) -> Result<(Vec<i16>, u32), WavError> {
    let bytes = std::fs::read(path).map_err(|e| WavError::Io(e.to_string()))?;
    read_wav_bytes(&bytes)
}

/// Write mono PCM16 as a canonical WAV file.
pub fn write_wav_bytes(samples: &[i16], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Write a WAV file.
pub fn write_wav(path: &std::path::Path, samples: &[i16], rate: u32) -> Result<(), WavError> {
    std::fs::write(path, write_wav_bytes(samples, rate)).map_err(|e| WavError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let samples: Vec<i16> = vec![0, 100, -100, 32767, -32768, 42];
        let bytes = write_wav_bytes(&samples, 16_000);
        let (back, rate) = read_wav_bytes(&bytes).unwrap();
        assert_eq!(back, samples);
        assert_eq!(rate, 16_000);
    }

    #[test]
    fn stereo_is_downmixed() {
        // Two frames of stereo: (L,R) = (100, 200), (-100, -200)
        let mut data = Vec::new();
        for s in [100i16, 200, -100, -200] {
            data.extend_from_slice(&s.to_le_bytes());
        }
        let mut wav = write_wav_bytes(&[0], 8000);
        // Replace the data chunk with our stereo data (fake stereo header).
        wav.truncate(44);
        wav.extend_from_slice(&data);
        let data_len = data.len() as u32;
        wav[40..44].copy_from_slice(&data_len.to_le_bytes());
        wav[4..8].copy_from_slice(&(36 + data_len).to_le_bytes());
        wav[22..24].copy_from_slice(&2u16.to_le_bytes()); // channels
        let (mono, _) = read_wav_bytes(&wav).unwrap();
        assert_eq!(mono, vec![150, -150]);
    }

    #[test]
    fn rejects_non_wav() {
        assert_eq!(read_wav_bytes(b"hello world"), Err(WavError::NotWav));
    }

    #[test]
    fn skips_unknown_chunks() {
        let mut wav = write_wav_bytes(&[7, 8], 8000);
        // Insert a LIST chunk before data (offset 36).
        let list = b"LIST\x04\x00\x00\x00abcd";
        wav.splice(36..36, list.iter().copied());
        let riff_len = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&riff_len.to_le_bytes());
        let (s, _) = read_wav_bytes(&wav).unwrap();
        assert_eq!(s, vec![7, 8]);
    }

    #[test]
    fn refuses_float_format() {
        let mut wav = write_wav_bytes(&[1], 8000);
        wav[20..22].copy_from_slice(&3u16.to_le_bytes()); // IEEE float
        assert!(matches!(
            read_wav_bytes(&wav),
            Err(WavError::Unsupported(3))
        ));
    }
}
