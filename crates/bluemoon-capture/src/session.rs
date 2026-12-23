//! The capture session: a thread that grabs frames, masks excluded apps,
//! gates on change and emits JPEG-ready frames on a channel.

use bluemoon_core::frame::{
    downscale_bgra, encode_jpeg_bgra, mask_rects, ChangeGate, DirtyGridGate, RawFrame,
};
use bluemoon_core::types::Rect;
use crossbeam_channel::{bounded, Receiver, Sender};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("capture backend failed: {0}")]
    Backend(String),
    #[error("the capture thread is not running")]
    Stopped,
}

/// What to capture and how to filter it.
#[derive(Debug, Clone)]
pub struct CaptureOptions {
    /// Desktop region; `None` = the whole virtual desktop.
    pub region: Option<Rect>,
    /// Frames per second ceiling.
    pub fps: f64,
    /// Longest edge of outgoing frames.
    pub max_edge: u32,
    pub jpeg_quality: u8,
    /// Fraction of the thumbnail that must change to send.
    pub change_threshold: f64,
    /// Send at least this often even when nothing changes.
    pub heartbeat_ms: u64,
    /// Exe names (lowercase, e.g. `1password.exe`) whose windows are masked.
    pub exclude_apps: Vec<String>,
    /// Optional Private one-app allowlist (lowercase exe name): everything outside this app is masked black.
    pub only_app: Option<String>,
    /// Spatial dirty-grid size (8 means 8x8; 0 disables dirty-grid suppression).
    pub dirty_grid_size: u32,
    /// Consecutive active ticks before a repeating cell is suppressed.
    pub dirty_grid_stable_ticks: u32,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            region: None,
            fps: 4.0,
            max_edge: 1280,
            jpeg_quality: 75,
            change_threshold: 0.02,
            heartbeat_ms: 2000,
            exclude_apps: Vec::new(),
            only_app: None,
            dirty_grid_size: 8,
            dirty_grid_stable_ticks: 3,
        }
    }
}

/// One frame on its way to the brain.
#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub jpeg: Vec<u8>,
    pub raw: RawFrame,
    /// The desktop region this frame shows.
    pub region: Rect,
    /// Physical pixels per frame pixel (1.0 when not downscaled).
    pub scale: f64,
    pub ts_ms: u64,
    /// Whether it passed the change gate (heartbeats count as changed).
    pub changed: bool,
    /// Monotonic emitted frame sequence number.
    pub seq: u64,
}

/// Owns the capture thread.
pub struct CaptureSession {
    stop: Arc<AtomicBool>,
    rx: Receiver<CapturedFrame>,
    join: Option<std::thread::JoinHandle<()>>,
    pub region: Rect,
    last_error: Arc<Mutex<Option<String>>>,
    /// The time of the last request for a fresh picture.
    want_after: Arc<AtomicU64>,
}

impl CaptureSession {
    pub fn start(opts: CaptureOptions) -> Result<Self, CaptureError> {
        bluemoon_core::coord::init_dpi_awareness();
        let region = opts.region.unwrap_or_else(crate::display::virtual_desktop);
        if region.is_empty() {
            return Err(CaptureError::Backend("empty capture region".into()));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let last_error = Arc::new(Mutex::new(None));
        let (tx, rx) = bounded::<CapturedFrame>(4);
        let want_after = Arc::new(AtomicU64::new(0));
        let join = {
            let want_after = want_after.clone();
            let stop = stop.clone();
            let last_error = last_error.clone();
            std::thread::Builder::new()
                .name("bluemoon-capture".into())
                .spawn(move || run_loop(opts, region, stop, want_after, tx, last_error))
                .map_err(|e| CaptureError::Backend(e.to_string()))?
        };
        Ok(Self {
            stop,
            rx,
            join: Some(join),
            region,
            last_error,
            want_after,
        })
    }

    /// Block until the next frame (or the timeout).
    pub fn next_frame(&self, timeout: std::time::Duration) -> Option<CapturedFrame> {
        self.rx.recv_timeout(timeout).ok()
    }

    /// A picture of the screen after this call. Older pictures in the queue can
    /// show a field that moved since, so the password mask would miss it.
    pub fn fresh_frame(&self, timeout: std::time::Duration) -> Option<CapturedFrame> {
        let since = now_ms().max(1);
        self.want_after.store(since, Ordering::SeqCst);
        let end = std::time::Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            let f = self.rx.recv_timeout(left).ok()?;
            if f.jpeg.is_empty() {
                return None;
            }
            if f.ts_ms > since {
                return Some(f);
            }
        }
    }

    pub fn try_next(&self) -> Option<CapturedFrame> {
        self.rx.try_recv().ok()
    }

    /// The last backend error, if the thread is struggling.
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().clone()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Crop `frame` to `region`, where `region` is in the frame's own desktop
/// coordinates and `origin` is the desktop position of the frame's top-left.
pub fn crop(frame: &RawFrame, origin: bluemoon_core::types::Point, region: Rect) -> RawFrame {
    let x0 = ((region.x as f64 - origin.x).max(0.0)) as u32;
    let y0 = ((region.y as f64 - origin.y).max(0.0)) as u32;
    let x1 = (((region.x + region.width) as f64 - origin.x) as u32).min(frame.width);
    let y1 = (((region.y + region.height) as f64 - origin.y) as u32).min(frame.height);
    if x1 <= x0 || y1 <= y0 {
        return RawFrame::new(1, 1, vec![0, 0, 0, 255]);
    }
    let w = x1 - x0;
    let h = y1 - y0;
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in y0..y1 {
        let start = ((y * frame.width + x0) * 4) as usize;
        out.extend_from_slice(&frame.bgra[start..start + (w * 4) as usize]);
    }
    RawFrame::new(w, h, out)
}

/// Paint every pixel outside `keep` rectangles solid black (Private 1-app mode).
pub fn mask_outside_rects(frame: &mut RawFrame, keep: &[Rect]) {
    let w = frame.width as i32;
    let h = frame.height as i32;
    for y in 0..h {
        for x in 0..w {
            let inside = keep
                .iter()
                .any(|r| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height);
            if !inside {
                let idx = ((y as u32 * frame.width + x as u32) * 4) as usize;
                if idx + 3 < frame.bgra.len() {
                    frame.bgra[idx] = 0;
                    frame.bgra[idx + 1] = 0;
                    frame.bgra[idx + 2] = 0;
                    frame.bgra[idx + 3] = 255;
                }
            }
        }
    }
}

/// Mask the windows of excluded apps (and everything outside `only_app` in Private mode).
fn mask_excluded(frame: &mut RawFrame, region: Rect, excludes: &[String], only_app: Option<&str>) {
    if excludes.is_empty() && only_app.is_none() {
        return;
    }
    let windows = bluemoon_core::winlist::list_windows();
    if let Some(target) = only_app.map(str::trim).filter(|s| !s.is_empty()) {
        let needle = target.to_ascii_lowercase();
        let keep: Vec<Rect> = windows
            .iter()
            .filter(|w| w.exe.to_ascii_lowercase().contains(&needle))
            .map(|w| {
                Rect::new(
                    w.rect.x - region.x,
                    w.rect.y - region.y,
                    w.rect.width,
                    w.rect.height,
                )
            })
            .collect();
        // Fail-closed: if the chosen app has no visible window, keep is empty -> full black mask.
        mask_outside_rects(frame, &keep);
    }
    if !excludes.is_empty() {
        let rects: Vec<Rect> = windows
            .into_iter()
            .filter(|w| excludes.iter().any(|x| w.exe.contains(x.as_str())))
            .map(|w| {
                Rect::new(
                    w.rect.x - region.x,
                    w.rect.y - region.y,
                    w.rect.width,
                    w.rect.height,
                )
            })
            .collect();
        mask_rects(frame, &rects);
    }
}

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Send a frame unless shutdown was requested.
///
/// The frame channel is bounded and the consumer may stop draining at any
/// time (paused brain, teardown after a run). A blocking `send` here would
/// deadlock `stop()`, which joins this thread: poll in short slices and
/// re-check the flag so shutdown always completes.
fn send_or_stop(tx: &Sender<CapturedFrame>, mut frame: CapturedFrame, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        match tx.send_timeout(frame, std::time::Duration::from_millis(25)) {
            Ok(()) => return true,
            Err(crossbeam_channel::SendTimeoutError::Timeout(f)) => frame = f,
            Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => return false,
        }
    }
}

fn run_loop(
    opts: CaptureOptions,
    region: Rect,
    stop: Arc<AtomicBool>,
    want_after: Arc<AtomicU64>,
    tx: Sender<CapturedFrame>,
    last_error: Arc<Mutex<Option<String>>>,
) {
    let frame_interval = std::time::Duration::from_secs_f64(1.0 / opts.fps.clamp(0.5, 60.0));
    let mut gate = ChangeGate::new(opts.change_threshold, opts.heartbeat_ms);
    let mut dirty_gate = (opts.dirty_grid_size >= 2 && opts.change_threshold > 0.0).then(|| {
        DirtyGridGate::new(
            opts.dirty_grid_size,
            opts.dirty_grid_stable_ticks,
            4,
            opts.heartbeat_ms,
        )
    });
    let mut failures = 0u32;
    let mut seq = 0u64;
    let mut last_sent = 0u64;

    // GDI reads the screen as it is now. WGC keeps old pictures in its own
    // queue, and then the password mask does not match the picture.
    // ponytail: GDI only; use WGC again when each frame carries its own time.
    #[cfg(windows)]
    let mut wgc: Option<crate::wgc::WgcCapture> = None;
    #[cfg(not(windows))]
    let mut wgc: Option<()> = None;

    while !stop.load(Ordering::SeqCst) {
        let started = std::time::Instant::now();
        // The time of the picture is the time of the grab, not of the encode.
        let grabbed = now_ms();
        let want = want_after.load(Ordering::SeqCst);
        let asked = want > last_sent;
        let raw = match grab(&mut wgc, region) {
            Ok(f) => {
                failures = 0;
                f
            }
            Err(e) => {
                failures += 1;
                *last_error.lock() = Some(e.clone());
                if failures >= 5 {
                    seq += 1;
                    let _ = send_or_stop(
                        &tx,
                        CapturedFrame {
                            jpeg: Vec::new(),
                            raw: RawFrame::new(1, 1, vec![0, 0, 0, 255]),
                            region,
                            scale: 1.0,
                            ts_ms: now_ms(),
                            changed: false,
                            seq,
                        },
                        &stop,
                    );
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
        };

        let mut raw = crop(
            &raw,
            bluemoon_core::types::Point::new(region.x as f64, region.y as f64),
            region,
        );
        mask_excluded(
            &mut raw,
            region,
            &opts.exclude_apps,
            opts.only_app.as_deref(),
        );

        let thumb = raw.thumbnail_luma(64, 36);
        let due = gate.should_send(&thumb, now_ms())
            && dirty_gate
                .as_mut()
                .is_none_or(|dg| dg.should_send(&raw, None, now_ms()));
        // A request is open until a picture from after it goes out.
        if due || (asked && grabbed > want) {
            let (tw, th) =
                bluemoon_core::coord::fit_longest_edge(raw.width, raw.height, opts.max_edge);
            let scaled = downscale_bgra(&raw, tw, th);
            let scale = f64::from(raw.width) / f64::from(tw);
            match encode_jpeg_bgra(scaled.width, scaled.height, &scaled.bgra, opts.jpeg_quality) {
                Ok(jpeg) => {
                    seq += 1;
                    let frame = CapturedFrame {
                        jpeg,
                        raw: scaled,
                        region,
                        scale,
                        ts_ms: grabbed,
                        changed: true,
                        seq,
                    };
                    last_sent = grabbed;
                    if !send_or_stop(&tx, frame, &stop) {
                        return; // shutdown requested or consumer gone
                    }
                }
                Err(e) => *last_error.lock() = Some(e),
            }
        }

        let elapsed = started.elapsed();
        if elapsed < frame_interval {
            std::thread::sleep(frame_interval - elapsed);
        }
    }
}

#[cfg(windows)]
fn grab(wgc: &mut Option<crate::wgc::WgcCapture>, region: Rect) -> Result<RawFrame, String> {
    if let Some(cap) = wgc {
        match cap.grab() {
            Ok(f) => return Ok(f),
            Err(e) => {
                // A dead WGC session never recovers by itself: drop to GDI.
                *wgc = None;
                return Err(format!("wgc: {e}"));
            }
        }
    }
    crate::gdi::grab(region).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn grab(_wgc: &mut Option<()>, _region: Rect) -> Result<RawFrame, String> {
    Err("screen capture is Windows-only".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, px: [u8; 4]) -> RawFrame {
        RawFrame::new(
            w,
            h,
            px.iter()
                .copied()
                .cycle()
                .take((w * h * 4) as usize)
                .collect(),
        )
    }

    #[test]
    fn crop_extracts_the_region() {
        let f = solid(100, 100, [9, 9, 9, 255]);
        let c = crop(
            &f,
            bluemoon_core::types::Point::new(0.0, 0.0),
            Rect::new(10, 20, 30, 40),
        );
        assert_eq!((c.width, c.height), (30, 40));
        assert_eq!(c.bgra.len(), 30 * 40 * 4);
    }

    #[test]
    fn crop_clamps_to_the_frame() {
        let f = solid(50, 50, [9, 9, 9, 255]);
        let c = crop(
            &f,
            bluemoon_core::types::Point::new(0.0, 0.0),
            Rect::new(40, 40, 100, 100),
        );
        assert_eq!((c.width, c.height), (10, 10));
    }

    #[test]
    fn crop_fully_outside_is_a_tiny_black_frame() {
        let f = solid(50, 50, [9, 9, 9, 255]);
        let c = crop(
            &f,
            bluemoon_core::types::Point::new(0.0, 0.0),
            Rect::new(100, 100, 10, 10),
        );
        assert_eq!((c.width, c.height), (1, 1));
    }

    #[test]
    fn mask_outside_keeps_only_private_app_pixels() {
        let mut f = solid(20, 20, [200, 150, 100, 255]);
        mask_outside_rects(&mut f, &[Rect::new(5, 5, 6, 6)]);
        // Inside (7, 7) untouched.
        let inside = ((7 * 20 + 7) * 4) as usize;
        assert_eq!(&f.bgra[inside..inside + 4], &[200, 150, 100, 255]);
        // Outside (0, 0) masked black.
        assert_eq!(&f.bgra[0..4], &[0, 0, 0, 255]);
        // Empty keep list masks everything fail-closed.
        let mut g = solid(8, 8, [50, 60, 70, 255]);
        mask_outside_rects(&mut g, &[]);
        assert_eq!(&g.bgra[0..4], &[0, 0, 0, 255]);
    }

    #[cfg(windows)]
    #[test]
    fn session_captures_real_frames() {
        let opts = CaptureOptions {
            region: Some(Rect::new(0, 0, 320, 200)),
            fps: 10.0,
            ..Default::default()
        };
        let session = CaptureSession::start(opts).unwrap();
        let f = session
            .next_frame(std::time::Duration::from_secs(5))
            .expect("a frame within 5 s");
        assert!(!f.jpeg.is_empty());
        assert_eq!((f.raw.width, f.raw.height), (320, 200));
        assert!((1..=320).contains(&(f.raw.width)));
    }

    #[cfg(windows)]
    #[test]
    fn dropping_an_unconsumed_session_does_not_hang() {
        // Frames pile up quickly (high fps, tiny heartbeat) and nobody drains
        // the bounded channel. Shutdown must still join the worker promptly.
        let opts = CaptureOptions {
            region: Some(Rect::new(0, 0, 64, 64)),
            fps: 60.0,
            heartbeat_ms: 10,
            ..Default::default()
        };
        let session = CaptureSession::start(opts).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(800));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(session);
            let _ = tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("CaptureSession::drop blocked: the worker is stuck in a blocking send");
    }
}
