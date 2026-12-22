//! Screen recording to a motion-JPEG AVI.
//!
//! Windows Graphics Capture already delivers JPEG-ready frames; an AVI
//! container is just RIFF chunks around those JPEGs, so recording needs no
//! media encoder and no extra dependency. The result plays in Windows Media
//! Player, VLC, and anything that understands MJPEG.
//!
//! Frames are buffered in memory (a short proof clip is a few MB) and the
//! headers are written once at [`AviWriter::finish`], when the frame count and
//! index are known.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use bluemoon_core::types::Rect;

use crate::session::{CaptureOptions, CaptureSession};

/// Upper bound on one recording (10 minutes at 10 fps).
pub const MAX_FRAMES: usize = 6000;
/// Upper bound on buffered JPEG bytes.
pub const MAX_BYTES: usize = 512 * 1024 * 1024;

/// What one finished recording produced.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordReport {
    pub path: PathBuf,
    pub frames: usize,
    pub seconds: f64,
    pub fps: u32,
    pub bytes: u64,
}

/// Builds a motion-JPEG AVI from JPEG frames.
pub struct AviWriter {
    path: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    frames: Vec<Vec<u8>>,
    bytes: usize,
    truncated: bool,
}

impl AviWriter {
    pub fn new(path: impl Into<PathBuf>, width: u32, height: u32, fps: u32) -> Self {
        Self {
            path: path.into(),
            width,
            height,
            fps: fps.clamp(1, 120),
            frames: Vec::new(),
            bytes: 0,
            truncated: false,
        }
    }

    /// Buffer one JPEG frame. Once a limit is hit, later frames are dropped
    /// and the recording is marked truncated instead of failing mid-flight.
    pub fn add_jpeg(&mut self, jpeg: &[u8]) -> Result<(), String> {
        if jpeg.is_empty() {
            return Err("empty frame".into());
        }
        if self.frames.len() >= MAX_FRAMES || self.bytes + jpeg.len() > MAX_BYTES {
            self.truncated = true;
            return Ok(());
        }
        self.bytes += jpeg.len();
        self.frames.push(jpeg.to_vec());
        Ok(())
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Write the AVI and return what landed on disk.
    pub fn finish(self) -> Result<RecordReport, String> {
        if self.frames.is_empty() {
            return Err("no frames recorded".into());
        }
        if self.width == 0 || self.height == 0 {
            return Err("frame size is unknown".into());
        }
        let max_frame = self.frames.iter().map(Vec::len).max().unwrap_or(0) as u32;
        let file = self.assemble(max_frame);
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let mut out = std::fs::File::create(&self.path).map_err(|e| e.to_string())?;
        out.write_all(&file).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
        Ok(RecordReport {
            path: self.path,
            frames: self.frames.len(),
            seconds: self.frames.len() as f64 / f64::from(self.fps),
            fps: self.fps,
            bytes: file.len() as u64,
        })
    }

    fn assemble(&self, max_frame: u32) -> Vec<u8> {
        let frames = self.frames.len() as u32;

        // avih: MainAVIHeader (56 bytes).
        let mut avih = Vec::with_capacity(56);
        put_u32(&mut avih, 1_000_000 / self.fps); // dwMicroSecPerFrame
        put_u32(&mut avih, max_frame.saturating_mul(self.fps)); // dwMaxBytesPerSec
        put_u32(&mut avih, 0); // dwPaddingGranularity
        put_u32(&mut avih, 0x10); // AVIF_HASINDEX
        put_u32(&mut avih, frames); // dwTotalFrames
        put_u32(&mut avih, 0); // dwInitialFrames
        put_u32(&mut avih, 1); // dwStreams
        put_u32(&mut avih, max_frame); // dwSuggestedBufferSize
        put_u32(&mut avih, self.width);
        put_u32(&mut avih, self.height);
        for _ in 0..4 {
            put_u32(&mut avih, 0); // dwReserved[4]
        }

        // strh: AVIStreamHeader (56 bytes).
        let mut strh = Vec::with_capacity(56);
        strh.extend_from_slice(b"vids");
        strh.extend_from_slice(b"MJPG");
        put_u32(&mut strh, 0); // dwFlags
        put_u16(&mut strh, 0); // wPriority
        put_u16(&mut strh, 0); // wLanguage
        put_u32(&mut strh, 0); // dwInitialFrames
        put_u32(&mut strh, 1); // dwScale
        put_u32(&mut strh, self.fps); // dwRate
        put_u32(&mut strh, 0); // dwStart
        put_u32(&mut strh, frames); // dwLength
        put_u32(&mut strh, max_frame); // dwSuggestedBufferSize
        put_u32(&mut strh, u32::MAX); // dwQuality (-1: default)
        put_u32(&mut strh, 0); // dwSampleSize
        put_i16(&mut strh, 0); // rcFrame.left
        put_i16(&mut strh, 0); // rcFrame.top
        put_i16(&mut strh, self.width as i16); // rcFrame.right
        put_i16(&mut strh, self.height as i16); // rcFrame.bottom

        // strf: BITMAPINFOHEADER (40 bytes) describing the JPEG stream.
        let mut strf = Vec::with_capacity(40);
        put_u32(&mut strf, 40); // biSize
        put_u32(&mut strf, self.width); // biWidth
        put_u32(&mut strf, self.height); // biHeight
        put_u16(&mut strf, 1); // biPlanes
        put_u16(&mut strf, 24); // biBitCount
        strf.extend_from_slice(b"MJPG"); // biCompression
        put_u32(&mut strf, self.width * self.height * 3); // biSizeImage
        put_u32(&mut strf, 0); // biXPelsPerMeter
        put_u32(&mut strf, 0); // biYPelsPerMeter
        put_u32(&mut strf, 0); // biClrUsed
        put_u32(&mut strf, 0); // biClrImportant

        let strl = list(
            b"strl",
            &[chunk(b"strh", &strh), chunk(b"strf", &strf)].concat(),
        );
        let hdrl = list(b"hdrl", &[chunk(b"avih", &avih), strl].concat());

        // movi: one 00dc chunk per frame, plus the idx1 index.
        let mut movi_chunks = Vec::with_capacity(self.bytes + self.frames.len() * 8);
        let mut index = Vec::with_capacity(self.frames.len() * 16);
        for frame in &self.frames {
            // Offsets are relative to the 'movi' fourcc, which is the first
            // four bytes of the list data: the first chunk starts at 4.
            let offset = 4 + movi_chunks.len() as u32;
            movi_chunks.extend_from_slice(b"00dc");
            put_u32(&mut movi_chunks, frame.len() as u32);
            movi_chunks.extend_from_slice(frame);
            if frame.len() % 2 == 1 {
                movi_chunks.push(0); // RIFF chunks are word-aligned
            }
            index.extend_from_slice(b"00dc");
            put_u32(&mut index, 0x10); // AVIIF_KEYFRAME
            put_u32(&mut index, offset);
            put_u32(&mut index, frame.len() as u32);
        }
        let movi = list(b"movi", &movi_chunks);

        let body = [hdrl, movi, chunk(b"idx1", &index)].concat();
        let mut file = Vec::with_capacity(body.len() + 12);
        file.extend_from_slice(b"RIFF");
        put_u32(&mut file, (body.len() + 4) as u32);
        file.extend_from_slice(b"AVI ");
        file.extend_from_slice(&body);
        file
    }
}

/// Where recordings go when no path is given: `Videos\bluemoon-clip-<stamp>.avi`.
pub fn default_clip_path() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    base.join("Videos")
        .join(format!("bluemoon-clip-{stamp}.avi"))
}

/// How a screen recording is captured.
#[derive(Debug, Clone)]
pub struct RecordOptions {
    pub fps: f64,
    pub max_edge: u32,
    pub jpeg_quality: u8,
}

impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            fps: 10.0,
            max_edge: 1280,
            jpeg_quality: 80,
        }
    }
}

/// Record the whole desktop for `duration` into an AVI at `path`.
pub fn record_screen(
    path: impl Into<PathBuf>,
    duration: Duration,
    opts: RecordOptions,
) -> Result<RecordReport, String> {
    let secs = duration.as_secs_f64();
    if !(0.5..=600.0).contains(&secs) {
        return Err("record between 0.5 and 600 seconds".into());
    }
    let path = path.into();
    let region: Rect = crate::display::virtual_desktop();
    let session = CaptureSession::start(CaptureOptions {
        region: Some(region),
        fps: opts.fps.clamp(1.0, 30.0),
        max_edge: opts.max_edge,
        jpeg_quality: opts.jpeg_quality,
        // A proof clip wants every frame, not only changed ones.
        change_threshold: 0.0,
        heartbeat_ms: (1000.0 / opts.fps).max(50.0) as u64,
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;

    let started = Instant::now();
    let mut frames: Vec<Vec<u8>> = Vec::new();
    let mut dims = (0u32, 0u32);
    while started.elapsed() < duration {
        if let Some(f) = session.next_frame(Duration::from_millis(300)) {
            if dims == (0, 0) {
                dims = (f.raw.width, f.raw.height);
            }
            frames.push(f.jpeg);
        }
    }
    drop(session);
    if frames.is_empty() {
        return Err("no frames arrived from the capture backend".into());
    }
    let elapsed = started.elapsed().as_secs_f64().max(0.1);
    let fps = ((frames.len() as f64 / elapsed).round() as u32).clamp(1, 60);
    let mut writer = AviWriter::new(path, dims.0, dims.1, fps);
    for frame in frames {
        writer.add_jpeg(&frame)?;
    }
    writer.finish()
}

fn put_u32(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(&n.to_le_bytes());
}

fn put_u16(out: &mut Vec<u8>, n: u16) {
    out.extend_from_slice(&n.to_le_bytes());
}

fn put_i16(out: &mut Vec<u8>, n: i16) {
    out.extend_from_slice(&n.to_le_bytes());
}

/// One RIFF chunk: tag, byte length, payload, pad to even length.
fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 9);
    out.extend_from_slice(tag);
    put_u32(&mut out, data.len() as u32);
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// A LIST chunk with `tag` as its list type.
fn list(tag: &[u8; 4], children: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(children.len() + 12);
    out.extend_from_slice(b"LIST");
    put_u32(&mut out, (children.len() + 4) as u32);
    out.extend_from_slice(tag);
    out.extend_from_slice(children);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluemoon_core::frame::{encode_jpeg_bgra, RawFrame};

    fn find_all(hay: &[u8], needle: &[u8]) -> Vec<usize> {
        let mut out = Vec::new();
        let mut i = 0;
        while i + needle.len() <= hay.len() {
            if &hay[i..i + needle.len()] == needle {
                out.push(i);
                i += needle.len();
            } else {
                i += 1;
            }
        }
        out
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn avi_round_trips_its_own_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.avi");
        let raw = RawFrame::new(16, 12, vec![90; 16 * 12 * 4]);
        let jpeg = encode_jpeg_bgra(16, 12, &raw.bgra, 80).unwrap();

        let mut writer = AviWriter::new(&path, 16, 12, 10);
        for _ in 0..3 {
            writer.add_jpeg(&jpeg).unwrap();
        }
        let report = writer.finish().unwrap();
        assert_eq!(report.frames, 3);
        assert_eq!(report.fps, 10);
        assert!((report.seconds - 0.3).abs() < 1e-9);

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"AVI ");
        assert_eq!(u32_at(&bytes, 4) as usize, bytes.len() - 8);

        // Both the stream header and the format header say MJPG.
        assert!(find_all(&bytes, b"MJPG").len() >= 2);

        let avih = find_all(&bytes, b"avih")[0];
        assert_eq!(u32_at(&bytes, avih + 8 + 16), 3, "dwTotalFrames");
        assert_eq!(u32_at(&bytes, avih + 8 + 32), 16, "dwWidth");
        assert_eq!(u32_at(&bytes, avih + 8 + 36), 12, "dwHeight");

        // Every index entry points at a real 00dc chunk with the JPEG size.
        let movi = find_all(&bytes, b"movi")[0];
        let idx1 = find_all(&bytes, b"idx1")[0];
        let idx_size = u32_at(&bytes, idx1 + 4) as usize;
        assert_eq!(idx_size, 3 * 16);
        for i in 0..3 {
            let entry = idx1 + 8 + i * 16;
            assert_eq!(&bytes[entry..entry + 4], b"00dc");
            let offset = u32_at(&bytes, entry + 8) as usize;
            let size = u32_at(&bytes, entry + 12) as usize;
            assert_eq!(size, jpeg.len());
            let at = movi + offset;
            assert_eq!(&bytes[at..at + 4], b"00dc");
            assert_eq!(u32_at(&bytes, at + 4) as usize, jpeg.len());
            assert_eq!(&bytes[at + 8..at + 8 + size], &jpeg[..]);
        }
    }

    #[test]
    fn empty_writer_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let w = AviWriter::new(dir.path().join("empty.avi"), 8, 8, 10);
        assert!(w.finish().is_err());
    }

    #[test]
    fn rejects_empty_frames_and_bad_durations() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = AviWriter::new(dir.path().join("x.avi"), 8, 8, 10);
        assert!(w.add_jpeg(&[]).is_err());
        assert!(record_screen(
            dir.path().join("y.avi"),
            Duration::from_millis(100),
            RecordOptions::default()
        )
        .is_err());
    }
}
