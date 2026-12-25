//! Screen frame sources and fail-closed password masking.

use bluemoon_core::types::Rect;
use bluemoon_uia::tree::UiaElement;
#[cfg(windows)]
use std::time::Duration;

/// Safety margin added to every side of a masked secret rectangle.
pub const SECRET_MASK_MARGIN_PX: i32 = 4;

/// Expand a rectangle on all four sides using saturating arithmetic.
pub fn expand_rect(rect: Rect, margin: i32) -> Rect {
    let x = rect.x.saturating_sub(margin);
    let y = rect.y.saturating_sub(margin);
    let w = rect.width.saturating_add(margin.saturating_mul(2));
    let h = rect.height.saturating_add(margin.saturating_mul(2));
    Rect::new(x, y, w.max(0), h.max(0))
}

/// True when two desktop rectangles intersect with positive area.
pub fn rects_overlap(a: Rect, b: Rect) -> bool {
    let ax2 = a.x.saturating_add(a.width);
    let ay2 = a.y.saturating_add(a.height);
    let bx2 = b.x.saturating_add(b.width);
    let by2 = b.y.saturating_add(b.height);
    a.x < bx2 && ax2 > b.x && a.y < by2 && ay2 > b.y
}

/// Black out pre-collected secret rectangles (expanded by `SECRET_MASK_MARGIN_PX`)
/// inside a JPEG. Returns `None` if `rects` is `None` or masking fails.
pub fn mask_secret_rects(
    jpeg: &[u8],
    rects: Option<&[Rect]>,
    origin: (f64, f64),
    scale: f64,
    quality: u8,
) -> Option<Vec<u8>> {
    let rects = rects?;
    if rects.is_empty() {
        return Some(jpeg.to_vec());
    }
    let scaled: Vec<Rect> = rects
        .iter()
        .map(|&r| {
            expand_rect(
                bluemoon_core::frame::in_picture(r, origin, scale),
                SECRET_MASK_MARGIN_PX,
            )
        })
        .collect();
    bluemoon_core::frame::mask_jpeg(jpeg, &scaled, quality).ok()
}

/// True when `inner` lies completely inside `outer`.
pub fn rect_contained_in(inner: Rect, outer: Rect) -> bool {
    let ix2 = inner.x.saturating_add(inner.width);
    let iy2 = inner.y.saturating_add(inner.height);
    let ox2 = outer.x.saturating_add(outer.width);
    let oy2 = outer.y.saturating_add(outer.height);
    inner.x >= outer.x && inner.y >= outer.y && ix2 <= ox2 && iy2 <= oy2
}

fn clamp_rect(r: Rect, bounds: Rect) -> Rect {
    let x0 = r.x.max(bounds.x);
    let y0 = r.y.max(bounds.y);
    let x1 =
        r.x.saturating_add(r.width)
            .min(bounds.x.saturating_add(bounds.width));
    let y1 =
        r.y.saturating_add(r.height)
            .min(bounds.y.saturating_add(bounds.height));
    Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

/// Enumerate visible, uncloaked top-level HWNDs overlapping `region` in
/// top-to-bottom Z-order, skipping Blue Moon's own overlay windows and windows
/// completely occluded by a higher-Z window.
#[cfg(windows)]
pub fn overlapping_hwnds(region: Rect, exclude_apps: &[String]) -> (Vec<isize>, Vec<isize>) {
    let self_pid = bluemoon_core::winlist::current_pid();
    let front = bluemoon_core::winlist::foreground().map(|w| w.hwnd);
    let mut inspect = Vec::new();
    let mut excluded = Vec::new();
    let mut covered: Vec<Rect> = Vec::new();
    for w in bluemoon_core::winlist::list_windows_zorder() {
        if w.pid == self_pid || !rects_overlap(w.rect, region) {
            continue;
        }
        let clipped = clamp_rect(w.rect, region);
        // The window in front always gets the password check.
        let hidden_below = covered.iter().any(|&c| rect_contained_in(clipped, c));
        if clipped.is_empty() || (hidden_below && Some(w.hwnd) != front) {
            continue;
        }
        if crate::consent::is_hidden(&w.exe, exclude_apps) {
            excluded.push(w.hwnd);
        } else {
            inspect.push(w.hwnd);
        }
        // An overlay that shows the windows below must not remove them from the check.
        if !bluemoon_core::winlist::is_see_through(w.hwnd) {
            covered.push(clipped);
        }
    }
    excluded.sort_unstable();
    (inspect, excluded)
}

/// One screenshot for the planner.
#[derive(Debug, Clone)]
pub struct FrameSnapshot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Where frames and elements come from. `NoFrames` for headless tests.
pub trait FrameSource: Send {
    fn frame(&mut self) -> Option<FrameSnapshot>;
    fn elements(&mut self) -> Vec<UiaElement>;
    fn hwnd(&self) -> Option<isize>;
    /// The next `elements` call must read the window again. A wait that takes
    /// no picture calls this, or it sees the same controls for ever.
    fn look_again(&mut self) {}
    /// The title of the window of the elements.
    fn title(&self) -> String {
        String::new()
    }
    /// Physical desktop `(origin_x, origin_y, scale)` where `physical = origin + frame * scale`.
    fn frame_transform(&self) -> (f64, f64, f64) {
        (0.0, 0.0, 1.0)
    }
}

/// The last control table. A walk of a large application takes hundreds of
/// milliseconds, so a table is used again while its picture is the newest.
#[derive(Default)]
pub(crate) struct ElementCache {
    list: Vec<UiaElement>,
    at: Option<std::time::Instant>,
    hwnd: Option<isize>,
    seq: Option<u64>,
}

impl ElementCache {
    pub(crate) fn fresh(&self, hwnd: isize, seq: Option<u64>) -> Option<Vec<UiaElement>> {
        let same_seq = self.seq.is_some() && self.seq == seq;
        let is_new = self.at.is_some_and(|t| t.elapsed().as_millis() < 400);
        (self.hwnd == Some(hwnd) && (same_seq || is_new)).then(|| self.list.clone())
    }

    pub(crate) fn keep(&mut self, hwnd: isize, seq: Option<u64>, list: Vec<UiaElement>) {
        (self.list, self.hwnd, self.seq) = (list, Some(hwnd), seq);
        self.at = Some(std::time::Instant::now());
    }

    pub(crate) fn last(&self) -> Vec<UiaElement> {
        self.list.clone()
    }

    pub(crate) fn drop_it(&mut self) {
        (self.at, self.seq) = (None, None);
    }
}

/// No capture at all: the planner runs on text alone (tests, demo).
pub struct NoFrames;

impl FrameSource for NoFrames {
    fn frame(&mut self) -> Option<FrameSnapshot> {
        None
    }
    fn elements(&mut self) -> Vec<UiaElement> {
        Vec::new()
    }
    fn hwnd(&self) -> Option<isize> {
        None
    }
}

/// A fixed frame for tests that need a screenshot size.
pub struct StaticFrame {
    pub width: u32,
    pub height: u32,
}

impl FrameSource for StaticFrame {
    fn frame(&mut self) -> Option<FrameSnapshot> {
        Some(FrameSnapshot {
            jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
            width: self.width,
            height: self.height,
        })
    }
    fn elements(&mut self) -> Vec<UiaElement> {
        Vec::new()
    }
    fn hwnd(&self) -> Option<isize> {
        None
    }
}

/// Black out password fields in a JPEG. Returns `None` when the element list
/// is missing or masking fails: no picture is better than a picture with a
/// password.
pub fn mask_password_jpeg(
    jpeg: &[u8],
    elements: Option<&[UiaElement]>,
    origin: (f64, f64),
    scale: f64,
    quality: u8,
) -> Option<Vec<u8>> {
    let elements = elements?;
    let secrets: Vec<Rect> = elements
        .iter()
        .filter(|e| e.is_password)
        .map(|e| e.rect)
        .collect();
    mask_secret_rects(jpeg, Some(&secrets), origin, scale, quality)
}

/// A real capture-backed frame source: WGC frames + bracketed multi-HWND
/// `IsPassword` sweep + the UIA element table of the bound window.
#[cfg(windows)]
pub struct LiveFrames {
    capture: bluemoon_capture::CaptureSession,
    uia: Option<bluemoon_uia::engine::UiaEngine>,
    hwnd: Option<isize>,
    /// Set in Drive mode: read the window in front, unless it is one of these.
    hidden: Option<Vec<String>>,
    /// Exe names excluded from capture; checked before and after each frame.
    exclude_apps: Vec<String>,
    /// Mask Edit/ComboBox controls with secret-like labels even if `IsPassword` is false.
    mask_labeled_secrets: bool,
    last_frame_seq: Option<u64>,
    elements: ElementCache,
    last_origin: (f64, f64),
    last_scale: f64,
}

#[cfg(windows)]
impl LiveFrames {
    /// Read the window in front at each turn, but never a hidden application.
    pub fn follow_front(mut self, hidden: Vec<String>) -> Self {
        self.exclude_apps.clone_from(&hidden);
        self.hidden = Some(hidden);
        self
    }

    /// Always track excluded apps during bracketed masking checks.
    pub fn with_exclude_apps(mut self, excludes: Vec<String>) -> Self {
        self.exclude_apps = excludes;
        self
    }

    /// Enable heuristic masking of labeled secret fields (OTP, CVV, PIN, etc.).
    pub fn with_mask_labeled_secrets(mut self, enabled: bool) -> Self {
        self.mask_labeled_secrets = enabled;
        self
    }

    pub fn new(
        capture: bluemoon_capture::CaptureSession,
        uia: Option<bluemoon_uia::engine::UiaEngine>,
        hwnd: Option<isize>,
    ) -> Self {
        Self {
            capture,
            uia,
            hwnd,
            hidden: None,
            exclude_apps: Vec::new(),
            mask_labeled_secrets: false,
            last_frame_seq: None,
            elements: ElementCache::default(),
            last_origin: (0.0, 0.0),
            last_scale: 1.0,
        }
    }

    fn update_front_hwnd(&mut self) {
        if let Some(hidden) = &self.hidden {
            let front = bluemoon_core::winlist::foreground();
            let before = self.hwnd;
            self.hwnd = front
                .filter(|w| !crate::consent::is_hidden(&w.exe, hidden))
                .map(|w| w.hwnd);
            if self.hwnd != before {
                self.elements = ElementCache::default();
            }
        }
    }

    fn sweep_passwords(&self, region: Rect) -> Option<(Option<isize>, Vec<isize>, Vec<Rect>)> {
        let fg = bluemoon_core::winlist::foreground();
        if fg
            .as_ref()
            .is_some_and(|w| crate::consent::is_hidden(&w.exe, &self.exclude_apps))
        {
            return None;
        }
        let uia = self.uia.as_ref()?;
        let (inspect, excluded) = overlapping_hwnds(region, &self.exclude_apps);
        let rects = uia
            .password_rects(
                &inspect,
                self.mask_labeled_secrets,
                Duration::from_millis(1500),
            )
            .ok()?;
        Some((fg.map(|w| w.hwnd), excluded, rects))
    }
}

#[cfg(windows)]
impl FrameSource for LiveFrames {
    fn frame(&mut self) -> Option<FrameSnapshot> {
        let before = self.sweep_passwords(self.capture.region);
        let f = self.capture.fresh_frame(Duration::from_secs(5))?;
        // Record transform immediately so pixel-space clicks remain accurate
        // even if the fail-closed check drops this frame.
        self.last_frame_seq = Some(f.seq);
        self.last_origin = (f64::from(f.region.x), f64::from(f.region.y));
        self.last_scale = if f.scale.is_finite() && f.scale > 0.01 {
            f.scale
        } else {
            1.0
        };
        let (before_fg, before_excluded, mut rects) = before?;
        let (after_fg, after_excluded, after_rects) = self.sweep_passwords(f.region)?;
        // Fail closed on foreground switch (in follow-front mode) or excluded-app change.
        if (self.hidden.is_some() && before_fg != after_fg) || before_excluded != after_excluded {
            return None;
        }
        rects.extend(after_rects);
        self.update_front_hwnd();
        let (origin, scale) = (self.last_origin, self.last_scale);
        let jpeg = mask_secret_rects(&f.jpeg, Some(&rects), origin, scale, 75)?;
        Some(FrameSnapshot {
            jpeg,
            width: f.raw.width,
            height: f.raw.height,
        })
    }

    fn frame_transform(&self) -> (f64, f64, f64) {
        (self.last_origin.0, self.last_origin.1, self.last_scale)
    }

    fn elements(&mut self) -> Vec<UiaElement> {
        self.update_front_hwnd();
        let Some(hwnd) = self.hwnd else {
            return Vec::new();
        };
        // Reuse the table for a moment or when the frame sequence has not
        // advanced: a full UIA walk can take hundreds of milliseconds on large
        // apps and the brain asks once per turn.
        if let Some(list) = self.elements.fresh(hwnd, self.last_frame_seq) {
            return list;
        }
        if let Some(uia) = &self.uia {
            if let Ok(table) = uia.tree(hwnd, bluemoon_uia::tree::MAX_ELEMENTS) {
                self.elements.keep(hwnd, self.last_frame_seq, table);
            }
        }
        self.elements.last()
    }

    fn look_again(&mut self) {
        self.elements.drop_it();
    }

    fn hwnd(&self) -> Option<isize> {
        self.hwnd
    }

    fn title(&self) -> String {
        bluemoon_core::winlist::list_windows_zorder()
            .into_iter()
            .find(|w| Some(w.hwnd) == self.hwnd)
            .map(|w| w.title)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluemoon_core::frame::encode_jpeg_bgra;
    use bluemoon_core::types::Rect;

    fn sample_element(rect: Rect, is_password: bool) -> UiaElement {
        UiaElement {
            id: 1,
            role: "Edit".into(),
            name: if is_password { "Password" } else { "Name" }.into(),
            automation_id: String::new(),
            value: None,
            rect,
            enabled: true,
            is_password,
            patterns: Vec::new(),
            runtime_id: vec![1],
            dialog: None,
            ancestor: None,
        }
    }

    fn white_jpeg() -> Vec<u8> {
        let white = vec![255u8; 64 * 64 * 4];
        encode_jpeg_bgra(64, 64, &white, 90).unwrap()
    }

    #[test]
    fn missing_element_list_drops_the_picture() {
        let jpeg = white_jpeg();
        assert!(mask_password_jpeg(&jpeg, None, (0.0, 0.0), 1.0, 90).is_none());
    }

    #[test]
    fn empty_element_list_keeps_the_picture() {
        let jpeg = white_jpeg();
        let out = mask_password_jpeg(&jpeg, Some(&[]), (0.0, 0.0), 1.0, 90).unwrap();
        assert_eq!(out, jpeg);
    }

    #[test]
    fn password_field_is_masked_black() {
        let jpeg = white_jpeg();
        let pw = sample_element(Rect::new(0, 0, 32, 64), true);
        let out = mask_password_jpeg(&jpeg, Some(&[pw]), (0.0, 0.0), 1.0, 90).unwrap();
        let (_, _, pixels) = bluemoon_core::frame::decode_jpeg_rgb(&out).unwrap();
        let at = |x: usize| pixels[(32 * 64 + x) * 3];
        assert!(at(8) < 30 && at(56) > 225, "{} {}", at(8), at(56));
    }

    #[test]
    fn bad_jpeg_with_password_field_drops_the_picture() {
        let pw = sample_element(Rect::new(0, 0, 10, 10), true);
        assert!(mask_password_jpeg(b"not a jpeg", Some(&[pw]), (0.0, 0.0), 1.0, 90).is_none());
    }

    #[test]
    fn expand_rect_and_overlap_behave_safely() {
        assert_eq!(
            expand_rect(Rect::new(10, 20, 30, 40), 4),
            Rect::new(6, 16, 38, 48)
        );
        assert!(rects_overlap(
            Rect::new(0, 0, 100, 100),
            Rect::new(50, 50, 100, 100)
        ));
        assert!(!rects_overlap(
            Rect::new(0, 0, 50, 50),
            Rect::new(50, 50, 50, 50)
        ));
        assert!(rect_contained_in(
            Rect::new(10, 10, 20, 20),
            Rect::new(0, 0, 100, 100)
        ));
        assert!(!rect_contained_in(
            Rect::new(80, 10, 30, 20),
            Rect::new(0, 0, 100, 100)
        ));
    }
}
