//! Frames: raw screen pixels, JPEG encoding for the wire, and the change gate
//! that decides whether a frame is worth sending at all.

use serde::{Deserialize, Serialize};

/// One captured frame in memory: BGRA or RGB, tightly packed.
#[derive(Debug, Clone)]
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    /// Pixels, 4 bytes each (B, G, R, A) - the layout Windows capture gives.
    pub bgra: Vec<u8>,
}

impl RawFrame {
    pub fn new(width: u32, height: u32, bgra: Vec<u8>) -> Self {
        Self {
            width,
            height,
            bgra,
        }
    }

    /// Average luma of a `gw x gh` thumbnail grid; the cheap fingerprint the
    /// change gate compares.
    pub fn thumbnail_luma(&self, gw: u32, gh: u32) -> Vec<u8> {
        let mut thumb = vec![0u8; (gw * gh) as usize];
        if self.width == 0 || self.height == 0 || gw == 0 || gh == 0 {
            return thumb;
        }
        // Sample the center of each grid cell instead of averaging: one pass,
        // no allocation per cell, and still stable across tiny shifts.
        for gy in 0..gh {
            for gx in 0..gw {
                let sx = ((gx * self.width) / gw).min(self.width - 1);
                let sy = ((gy * self.height) / gh).min(self.height - 1);
                let idx = ((sy * self.width + sx) * 4) as usize;
                let (b, g, r) = (self.bgra[idx], self.bgra[idx + 1], self.bgra[idx + 2]);
                thumb[(gy * gw + gx) as usize] =
                    ((u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000) as u8;
            }
        }
        thumb
    }
}

/// Fraction of cells whose luma moved more than `per_cell_delta` between two
/// thumbnails (0.0..=1.0).
pub fn change_ratio(a: &[u8], b: &[u8], per_cell_delta: u8) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 1.0;
    }
    let changed = a
        .iter()
        .zip(b)
        .filter(|(x, y)| x.abs_diff(**y) > per_cell_delta)
        .count();
    changed as f64 / a.len() as f64
}

/// The change gate: keeps the last thumbnail and decides if a frame is new
/// enough to send, with a heartbeat so a static screen still refreshes.
#[derive(Debug)]
pub struct ChangeGate {
    last: Option<Vec<u8>>,
    last_sent_ms: u64,
    threshold: f64,
    heartbeat_ms: u64,
}

impl ChangeGate {
    pub fn new(threshold: f64, heartbeat_ms: u64) -> Self {
        Self {
            last: None,
            last_sent_ms: 0,
            threshold,
            heartbeat_ms,
        }
    }

    /// `thumb` is the current frame's thumbnail; `now_ms` a monotonic clock.
    pub fn should_send(&mut self, thumb: &[u8], now_ms: u64) -> bool {
        let changed = match &self.last {
            None => true,
            Some(prev) => change_ratio(prev, thumb, 4) >= self.threshold,
        };
        let heartbeat_due = now_ms.saturating_sub(self.last_sent_ms) >= self.heartbeat_ms;
        if changed || heartbeat_due {
            self.last = Some(thumb.to_vec());
            self.last_sent_ms = now_ms;
            true
        } else {
            false
        }
    }
}

/// Spatial dirty-grid change gate (e.g. 8x8 cells).
///
/// Tracks how many consecutive ticks each cell has been active. If all changed
/// cells are repeat-animation cells (`active_ticks >= stable_ticks`) AND the
/// UIA/DOM element-table hash has not changed, the frame is suppressed until
/// the heartbeat expires. Any newly activated cell or element-table change
/// immediately passes the frame through.
#[derive(Debug)]
pub struct DirtyGridGate {
    grid_size: usize,
    stable_ticks: u32,
    cell_delta: u8,
    heartbeat_ms: u64,
    last_cells: Option<Vec<u8>>,
    active_ticks: Vec<u32>,
    last_uia_hash: Option<u64>,
    last_sent_ms: u64,
}

impl DirtyGridGate {
    pub fn new(grid_size: u32, stable_ticks: u32, cell_delta: u8, heartbeat_ms: u64) -> Self {
        let g = (grid_size.clamp(2, 32)) as usize;
        Self {
            grid_size: g,
            stable_ticks: stable_ticks.max(1),
            cell_delta,
            heartbeat_ms,
            last_cells: None,
            active_ticks: vec![0; g * g],
            last_uia_hash: None,
            last_sent_ms: 0,
        }
    }

    pub fn grid_size(&self) -> usize {
        self.grid_size
    }

    /// Evaluate a raw frame against the spatial heat map.
    pub fn should_send(&mut self, frame: &RawFrame, uia_hash: Option<u64>, now_ms: u64) -> bool {
        let g = self.grid_size as u32;
        let cells = frame.thumbnail_luma(g, g);
        let heartbeat_due = now_ms.saturating_sub(self.last_sent_ms) >= self.heartbeat_ms;
        let uia_changed = uia_hash.is_some() && uia_hash != self.last_uia_hash;
        let Some(prev) = self.last_cells.replace(cells.clone()) else {
            self.last_uia_hash = uia_hash;
            self.last_sent_ms = now_ms;
            return true;
        };
        let mut any_changed = false;
        let mut any_new_cell = false;
        for (i, (&cur, &old)) in cells.iter().zip(prev.iter()).enumerate() {
            if cur.abs_diff(old) > self.cell_delta {
                any_changed = true;
                self.active_ticks[i] = self.active_ticks[i].saturating_add(1);
                if self.active_ticks[i] < self.stable_ticks {
                    any_new_cell = true;
                }
            } else {
                self.active_ticks[i] = 0;
            }
        }
        let send = uia_changed || any_new_cell || (heartbeat_due && !any_changed) || heartbeat_due;
        if send {
            self.last_uia_hash = uia_hash;
            self.last_sent_ms = now_ms;
        }
        send
    }
}

/// Encode RGB(A) pixels as JPEG. `bgra` input; quality 1..=100.
pub fn encode_jpeg_bgra(
    width: u32,
    height: u32,
    bgra: &[u8],
    quality: u8,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("empty frame".into());
    }
    let expected = (width as usize) * (height as usize) * 4;
    if bgra.len() < expected {
        return Err(format!(
            "frame has {} bytes, expected {expected}",
            bgra.len()
        ));
    }
    // jpeg-encoder wants RGB per pixel; convert BGRA -> RGB in one pass.
    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for px in bgra[..expected].chunks_exact(4) {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    let mut out = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    encoder
        .encode(
            &rgb,
            width as u16,
            height as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Decode a JPEG, crop `region` (clamped to the image), and re-encode it as
/// JPEG. Returns `(jpeg, width, height)` of the crop. This is what `inspect`
/// uses to zoom into part of a screenshot.
pub fn crop_jpeg(jpeg: &[u8], region: crate::types::Rect) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(jpeg));
    let pixels = decoder.decode().map_err(|e| format!("bad JPEG: {e}"))?;
    let info = decoder.info().ok_or("JPEG has no header")?;
    let (img_w, img_h) = (u32::from(info.width), u32::from(info.height));
    let x0 = region.x.max(0).min(img_w as i32) as u32;
    let y0 = region.y.max(0).min(img_h as i32) as u32;
    let x1 = (region.x + region.width).max(0).min(img_w as i32) as u32;
    let y1 = (region.y + region.height).max(0).min(img_h as i32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return Err(format!(
            "inspect region {}x{} at {},{} is outside the {img_w}x{img_h} frame",
            region.width, region.height, region.x, region.y
        ));
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    // The decoder gives RGB8 for color JPEGs, L8 for grayscale.
    let channels = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => 3usize,
        jpeg_decoder::PixelFormat::L8 => 1usize,
        other => return Err(format!("unsupported JPEG pixel format {other:?}")),
    };
    let mut rgb = Vec::with_capacity((cw * ch * 3) as usize);
    for y in y0..y1 {
        let row = (y * img_w) as usize;
        for x in x0..x1 {
            let idx = (row + x as usize) * channels;
            match channels {
                3 => rgb.extend_from_slice(&pixels[idx..idx + 3]),
                _ => {
                    let g = pixels[idx];
                    rgb.extend_from_slice(&[g, g, g]);
                }
            }
        }
    }
    let mut out = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut out, 85);
    encoder
        .encode(&rgb, cw as u16, ch as u16, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    Ok((out, cw, ch))
}

/// A frame ready for the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncodedFrame {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
    pub ts_ms: u64,
    pub owner: Option<String>,
    pub label: String,
}

impl EncodedFrame {
    pub fn to_base64(&self) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(&self.jpeg)
    }
}

/// Nearest-neighbour downscale of BGRA pixels (fast; capture backends can
/// substitute GPU scaling later).
pub fn downscale_bgra(frame: &RawFrame, target_w: u32, target_h: u32) -> RawFrame {
    if target_w == 0 || target_h == 0 || frame.width == 0 || frame.height == 0 {
        return RawFrame::new(1, 1, vec![0, 0, 0, 0]);
    }
    let mut out = vec![0u8; (target_w as usize) * (target_h as usize) * 4];
    for y in 0..target_h {
        let sy = (y * frame.height / target_h).min(frame.height - 1);
        for x in 0..target_w {
            let sx = (x * frame.width / target_w).min(frame.width - 1);
            let src = ((sy * frame.width + sx) * 4) as usize;
            let dst = ((y * target_w + x) * 4) as usize;
            out[dst..dst + 4].copy_from_slice(&frame.bgra[src..src + 4]);
        }
    }
    RawFrame::new(target_w, target_h, out)
}

/// A rectangle on the screen as a rectangle in a picture that starts at
/// `origin` and has `scale` screen pixels for one picture pixel.
pub fn in_picture(rect: crate::types::Rect, origin: (f64, f64), scale: f64) -> crate::types::Rect {
    let scale = if scale.is_finite() && scale > 0.01 {
        scale
    } else {
        1.0
    };
    let start = |v: i32, origin: f64| ((f64::from(v) - origin) / scale).floor() as i32;
    let end = |v: i32, origin: f64| ((f64::from(v) - origin) / scale).ceil() as i32;
    let (x, y) = (start(rect.x, origin.0), start(rect.y, origin.1));
    crate::types::Rect::new(
        x,
        y,
        end(rect.x + rect.width, origin.0) - x,
        end(rect.y + rect.height, origin.1) - y,
    )
}

/// Decode an RGB24 JPEG into `(width, height, rgb_bytes)`.
pub fn decode_jpeg_rgb(jpeg: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(jpeg));
    let pixels = decoder.decode().map_err(|e| format!("bad JPEG: {e}"))?;
    let info = decoder.info().ok_or("JPEG has no header")?;
    if info.pixel_format != jpeg_decoder::PixelFormat::RGB24 {
        return Err("unsupported JPEG pixel format".into());
    }
    Ok((u32::from(info.width), u32::from(info.height), pixels))
}

/// Black out rectangles of a JPEG. Used for password fields: they can show the
/// password, and no model needs it.
pub fn mask_jpeg(
    jpeg: &[u8],
    rects: &[crate::types::Rect],
    quality: u8,
) -> Result<Vec<u8>, String> {
    let (width, height, pixels) = decode_jpeg_rgb(jpeg)?;
    let bgra = pixels
        .chunks_exact(3)
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect();
    let mut frame = RawFrame {
        width,
        height,
        bgra,
    };
    mask_rects(&mut frame, rects);
    encode_jpeg_bgra(width, height, &frame.bgra, quality)
}

/// Paint solid black over rectangles - the privacy mask for excluded apps.
pub fn mask_rects(frame: &mut RawFrame, rects: &[crate::types::Rect]) {
    for r in rects {
        let x0 = r.x.max(0) as u32;
        let y0 = r.y.max(0) as u32;
        let x1 = ((r.x + r.width).max(0) as u32).min(frame.width);
        let y1 = ((r.y + r.height).max(0) as u32).min(frame.height);
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = ((y * frame.width + x) * 4) as usize;
                frame.bgra[idx..idx + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_grid_suppresses_repeat_banner_but_sends_new_region_or_uia_change() {
        let w = 64u32;
        let h = 64u32;
        let mut gate = DirtyGridGate::new(8, 3, 4, 10_000);
        let frame_with = |banner: u8, popup: u8| {
            let mut bgra = vec![200u8; (w * h * 4) as usize];
            // Top-left cell (animated banner).
            for y in 0..8 {
                for x in 0..8 {
                    let idx = ((y * w + x) * 4) as usize;
                    bgra[idx..idx + 3].copy_from_slice(&[banner, banner, banner]);
                }
            }
            // Bottom-right cell (new popup).
            for y in 56..64 {
                for x in 56..64 {
                    let idx = ((y * w + x) * 4) as usize;
                    bgra[idx..idx + 3].copy_from_slice(&[popup, popup, popup]);
                }
            }
            RawFrame::new(w, h, bgra)
        };
        let mut sent = 0u32;
        for tick in 0..10u64 {
            let banner = if tick % 2 == 0 { 10 } else { 240 };
            if gate.should_send(&frame_with(banner, 200), Some(1), tick * 100) {
                sent += 1;
            }
        }
        // Frame 0 + 2 warmup ticks pass; remaining 7 repeat-banner ticks are suppressed.
        assert!(sent <= 3, "expected <=3 sent frames, got {sent}");
        // A new cell lighting up must send immediately.
        assert!(gate.should_send(&frame_with(240, 20), Some(1), 1100));
        // A UIA hash change must send immediately even with identical pixels.
        assert!(gate.should_send(&frame_with(240, 20), Some(2), 1200));
    }

    #[test]
    fn a_screen_place_follows_the_picture() {
        let field = crate::types::Rect::new(900, 300, 150, 30);
        // A screen of 1920 in a picture of 1280.
        assert_eq!(
            in_picture(field, (0.0, 0.0), 1.5),
            crate::types::Rect::new(600, 200, 100, 20)
        );
        // A monitor to the left of the main one.
        assert_eq!(
            in_picture(field, (-1920.0, 0.0), 1.0),
            crate::types::Rect::new(2820, 300, 150, 30)
        );
    }

    #[test]
    fn a_password_field_goes_black() {
        let white = vec![255u8; 64 * 64 * 4];
        let jpeg = encode_jpeg_bgra(64, 64, &white, 90).unwrap();
        let hidden = mask_jpeg(&jpeg, &[crate::types::Rect::new(0, 0, 32, 64)], 90).unwrap();
        let pixels = jpeg_decoder::Decoder::new(std::io::Cursor::new(hidden))
            .decode()
            .unwrap();
        let at = |x: usize| pixels[(32 * 64 + x) * 3];
        assert!(at(8) < 30 && at(56) > 225, "{} {}", at(8), at(56));
    }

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
    fn thumbnail_is_grid_sized() {
        let f = solid(64, 32, [10, 20, 30, 255]);
        let t = f.thumbnail_luma(8, 4);
        assert_eq!(t.len(), 32);
    }

    #[test]
    fn identical_frames_have_zero_change() {
        let a = solid(64, 32, [10, 20, 30, 255]).thumbnail_luma(8, 4);
        let b = solid(64, 32, [10, 20, 30, 255]).thumbnail_luma(8, 4);
        assert_eq!(change_ratio(&a, &b, 4), 0.0);
    }

    #[test]
    fn black_vs_white_is_full_change() {
        let a = solid(64, 32, [0, 0, 0, 255]).thumbnail_luma(8, 4);
        let b = solid(64, 32, [255, 255, 255, 255]).thumbnail_luma(8, 4);
        assert_eq!(change_ratio(&a, &b, 4), 1.0);
    }

    #[test]
    fn gate_sends_on_change_and_heartbeat_only() {
        let mut gate = ChangeGate::new(0.1, 1000);
        let a = vec![10u8; 16];
        let b = vec![200u8; 16];
        assert!(gate.should_send(&a, 0)); // first frame always
        assert!(!gate.should_send(&a, 100)); // unchanged, no heartbeat
        assert!(gate.should_send(&a, 1100)); // heartbeat
        assert!(gate.should_send(&b, 1200)); // changed
    }

    #[test]
    fn jpeg_encodes_and_decodes_dimensions() {
        let f = solid(16, 8, [40, 80, 120, 255]);
        let jpeg = encode_jpeg_bgra(f.width, f.height, &f.bgra, 80).unwrap();
        assert!(jpeg.len() > 4);
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]); // JPEG SOI
    }

    #[test]
    fn crop_jpeg_honors_bounds() {
        // A real 64x48 JPEG to crop from.
        let src = RawFrame::new(
            64,
            48,
            [90u8, 60, 30, 255]
                .iter()
                .copied()
                .cycle()
                .take(64 * 48 * 4)
                .collect(),
        );
        let jpeg = encode_jpeg_bgra(src.width, src.height, &src.bgra, 80).unwrap();

        // A normal region.
        let (out, w, h) = crop_jpeg(&jpeg, crate::types::Rect::new(10, 10, 20, 15)).unwrap();
        assert_eq!((w, h), (20, 15));
        assert_eq!(&out[..2], &[0xFF, 0xD8]);

        // A region that runs off the edge is clamped, never panics.
        let (_, w, h) = crop_jpeg(&jpeg, crate::types::Rect::new(50, 40, 100, 100)).unwrap();
        assert_eq!((w, h), (14, 8));

        // Fully outside or empty: a clear error.
        assert!(crop_jpeg(&jpeg, crate::types::Rect::new(100, 100, 10, 10)).is_err());
        assert!(crop_jpeg(&jpeg, crate::types::Rect::new(0, 0, 0, 0)).is_err());
        // Not a JPEG.
        assert!(crop_jpeg(&[1, 2, 3], crate::types::Rect::new(0, 0, 1, 1)).is_err());
    }

    #[test]
    fn jpeg_rejects_short_buffer() {
        assert!(encode_jpeg_bgra(10, 10, &[0; 4], 80).is_err());
    }

    #[test]
    fn downscale_halves_dimensions() {
        let f = solid(64, 32, [1, 2, 3, 255]);
        let d = downscale_bgra(&f, 32, 16);
        assert_eq!((d.width, d.height), (32, 16));
        assert_eq!(d.bgra.len(), 32 * 16 * 4);
    }

    #[test]
    fn mask_paints_black() {
        let mut f = solid(10, 10, [255, 255, 255, 255]);
        mask_rects(&mut f, &[crate::types::Rect::new(2, 2, 3, 3)]);
        let idx = ((2 * 10 + 2) * 4) as usize;
        assert_eq!(&f.bgra[idx..idx + 3], &[0, 0, 0]);
        let outside = 0usize;
        assert_eq!(&f.bgra[outside..outside + 3], &[255, 255, 255]);
    }
}
