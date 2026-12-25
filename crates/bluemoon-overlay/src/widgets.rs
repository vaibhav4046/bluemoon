//! Pure overlay widget geometry: the status pill under the orb. Hit-testing
//! lives here so click decisions are unit tested without a window; the
//! Direct2D layer only draws what these return.

use crate::ink::CompanionState;
use bluemoon_core::types::Rect;

/// Smallest gap between the screen edge and the island.
pub const EDGE_MARGIN: f32 = 24.0;
/// The island floats just below the top edge.
pub const PILL_TOP: f32 = 8.0;
/// At rest the island is very small.
pub const REST_W: f32 = 58.0;
pub const REST_H: f32 = 22.0;
/// While Blue Moon works it grows.
pub const PILL_W: f32 = 112.0;
pub const PILL_H: f32 = 30.0;
/// Open, to show one or two lines of text.
pub const PILL_OPEN_W: f32 = 340.0;
pub const PILL_OPEN_H: f32 = 52.0;
/// Wider, so that a question is one line that can be read.
pub const PILL_ASK_W: f32 = 660.0;
/// Moon center of a working island.
pub const ORB_Y: f32 = PILL_TOP + PILL_H * 0.5;

/// Center of the moon in window-local coordinates.
pub fn orb_center(window_w: f32) -> (f32, f32) {
    (window_w * 0.5, ORB_Y)
}

/// A damped spring for the island size. It overshoots a little, then settles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub w: f32,
    pub h: f32,
    vw: f32,
    vh: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self::at(REST_W, REST_H)
    }
}

impl Spring {
    const STIFFNESS: f32 = 420.0;
    const DAMPING: f32 = 30.0;

    pub fn at(w: f32, h: f32) -> Self {
        Self {
            w,
            h,
            vw: 0.0,
            vh: 0.0,
        }
    }

    /// Move toward the target for `dt_ms` milliseconds.
    pub fn step(&mut self, target: (f32, f32), dt_ms: u64) {
        // Small steps keep the spring stable after a slow frame. The sum of the
        // steps is the real time, so uneven frames do not change the speed.
        let mut left = dt_ms.min(64);
        while left > 0 {
            let step = left.min(4);
            left -= step;
            let dt = step as f32 / 1000.0;
            self.vw += (Self::STIFFNESS * (target.0 - self.w) - Self::DAMPING * self.vw) * dt;
            self.vh += (Self::STIFFNESS * (target.1 - self.h) - Self::DAMPING * self.vh) * dt;
            self.w += self.vw * dt;
            self.h += self.vh * dt;
        }
        if (target.0 - self.w).abs() < 0.3
            && (target.1 - self.h).abs() < 0.3
            && self.vw.abs() < 4.0
            && self.vh.abs() < 4.0
        {
            *self = Self::at(target.0, target.1);
        }
    }

    pub fn settled(&self, target: (f32, f32)) -> bool {
        *self == Self::at(target.0, target.1)
    }
}

/// True on the stop square of the open island. The closed island has none.
pub fn stop_hit(pill: &Rect, x: f32) -> bool {
    pill.width as f32 >= PILL_W * 0.9 && x >= (pill.x + pill.width - 26) as f32
}

fn point_in(rect: &Rect, x: f32, y: f32) -> bool {
    let rx = rect.x as f32;
    let ry = rect.y as f32;
    x >= rx && y >= ry && x < rx + rect.width as f32 && y < ry + rect.height as f32
}

/// Where the island and the question card go on the overlay window. Their
/// layout is in DIP (96 per inch); the window is in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Twice the center of the monitor, from the left of the window.
    pub span: f32,
    /// The top of the monitor, from the top of the window.
    pub top: f32,
    pub width: f32,
    pub height: f32,
    /// 1.0 at 96 DPI.
    pub scale: f32,
}

impl Placement {
    /// `origin` is the top left corner of the window on the desktop.
    pub fn for_monitor(monitor: Rect, dpi: u32, origin: (i32, i32)) -> Self {
        Self {
            span: crate::monitors::span_for_monitor(monitor, origin.0),
            top: (monitor.y - origin.1) as f32,
            width: monitor.width as f32,
            height: monitor.height as f32,
            scale: dpi.max(96) as f32 / 96.0,
        }
    }

    /// The window width that the island layout uses, in DIP.
    pub fn island_width(&self) -> f32 {
        self.span / self.scale
    }

    /// A window pixel in island coordinates.
    pub fn island_local(&self, x: f32, y: f32) -> (f32, f32) {
        (x / self.scale, (y - self.top) / self.scale)
    }

    /// An island point in window pixels.
    pub fn island_window(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.scale, self.top + y * self.scale)
    }
}

/// One line that fits: the newest words stay, an ellipsis stands for the rest.
pub fn fit_tail(text: &str, fits: impl Fn(&str) -> bool) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if fits(&line) {
        return line;
    }
    let cut = |from: usize| format!("\u{2026}{}", &line[from..]);
    let words: Vec<usize> = line.match_indices(' ').map(|(i, _)| i + 1).collect();
    if let Some(&from) = words.get(words.partition_point(|&i| !fits(&cut(i)))) {
        return cut(from);
    }
    // Not even the last word fits: keep its end.
    let last = words.last().copied().unwrap_or(0);
    let chars: Vec<usize> = line[last..].char_indices().map(|(i, _)| last + i).collect();
    let at = chars.partition_point(|&i| !fits(&cut(i)));
    cut(chars.get(at).copied().unwrap_or(line.len()))
}

/// The small sign at the right of the island. Its shape tells the state, so
/// that color is not the only sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Microphone,
    Bars,
    Dots,
    Chevrons,
    Check,
    Bang,
    Square,
    /// A question mark: the person must act.
    Question,
}

/// One part of a glyph, in DIP from its center.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    /// From, to, and width.
    Line(f32, f32, f32, f32, f32),
    /// Center and radius.
    Dot(f32, f32, f32),
}

impl Glyph {
    pub fn for_state(state: CompanionState) -> Self {
        match state {
            CompanionState::Idle => Glyph::Microphone,
            CompanionState::Listening => Glyph::Bars,
            CompanionState::Thinking => Glyph::Dots,
            CompanionState::Working => Glyph::Chevrons,
            CompanionState::Done => Glyph::Check,
            CompanionState::Error => Glyph::Bang,
            CompanionState::Paused => Glyph::Square,
            CompanionState::Waiting => Glyph::Question,
        }
    }

    pub fn marks(self) -> &'static [Mark] {
        use Mark::{Dot, Line};
        match self {
            Glyph::Microphone => &[
                Line(0.0, -3.5, 0.0, 0.0, 3.6),
                Dot(0.0, -3.5, 1.8),
                Dot(0.0, 0.0, 1.8),
                Line(-3.8, -0.5, -2.8, 2.2, 1.2),
                Line(-2.8, 2.2, 0.0, 3.4, 1.2),
                Line(0.0, 3.4, 2.8, 2.2, 1.2),
                Line(2.8, 2.2, 3.8, -0.5, 1.2),
                Line(0.0, 3.4, 0.0, 5.5, 1.2),
            ],
            Glyph::Bars => &[
                Line(-3.5, -2.5, -3.5, 2.5, 2.0),
                Line(0.0, -5.0, 0.0, 5.0, 2.0),
                Line(3.5, -3.0, 3.5, 3.0, 2.0),
            ],
            Glyph::Dots => &[Dot(-4.0, 0.0, 1.5), Dot(0.0, 0.0, 1.5), Dot(4.0, 0.0, 1.5)],
            Glyph::Chevrons => &[
                Line(-4.0, -3.5, -0.5, 0.0, 1.6),
                Line(-0.5, 0.0, -4.0, 3.5, 1.6),
                Line(0.5, -3.5, 4.0, 0.0, 1.6),
                Line(4.0, 0.0, 0.5, 3.5, 1.6),
            ],
            Glyph::Check => &[
                Line(-4.5, 0.0, -1.5, 3.2, 1.8),
                Line(-1.5, 3.2, 4.5, -3.2, 1.8),
            ],
            Glyph::Bang => &[Line(0.0, -5.0, 0.0, 1.5, 2.2), Dot(0.0, 4.2, 1.3)],
            Glyph::Square => &[Line(-3.5, 0.0, 3.5, 0.0, 7.0)],
            Glyph::Question => &[
                Line(-3.0, -2.8, -1.2, -4.8, 2.0),
                Line(-1.2, -4.8, 1.8, -4.6, 2.0),
                Line(1.8, -4.6, 3.0, -2.6, 2.0),
                Line(3.0, -2.6, 0.0, 0.2, 2.0),
                Line(0.0, 0.2, 0.0, 1.6, 2.0),
                Dot(0.0, 4.6, 1.4),
            ],
        }
    }
}

/// The status pill: a state dot, a one-word headline and an optional detail
/// revealed by clicking the pill. In the overlay it is always hit-testable;
/// the rest of the window passes clicks through.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusPill {
    pub state: CompanionState,
    pub detail: String,
    pub expanded: bool,
    /// Open for a short time because the text changed.
    pub peek: bool,
}

impl StatusPill {
    pub fn new(state: CompanionState, detail: impl Into<String>) -> Self {
        Self {
            state,
            detail: detail.into(),
            expanded: false,
            peek: false,
        }
    }

    /// A task runs, so the island shows the stop square.
    pub fn stoppable(&self) -> bool {
        // A message such as "Not a command" can arrive while a task runs, so
        // "done" and "error" keep the square.
        !matches!(self.state, CompanionState::Idle | CompanionState::Paused)
    }

    /// The headline is the state's one-word label.
    pub fn title(&self) -> &'static str {
        self.state.label()
    }

    pub fn has_detail(&self) -> bool {
        !self.detail.trim().is_empty()
    }

    /// Toggle the detail; returns true when the pill has a detail to toggle.
    pub fn toggle(&mut self) -> bool {
        if !self.has_detail() {
            return false;
        }
        self.expanded = !self.expanded;
        true
    }

    pub fn is_open(&self) -> bool {
        (self.expanded || self.peek) && self.has_detail()
    }

    /// The size that the island grows or shrinks to.
    pub fn target_size(&self, window_w: f32) -> (f32, f32) {
        let is_long = self.detail.chars().count() > 34;
        let (w, h) = if self.is_open() {
            let waits = self.state == CompanionState::Waiting && is_long;
            (if waits { PILL_ASK_W } else { PILL_OPEN_W }, PILL_OPEN_H)
        } else if matches!(self.state, CompanionState::Idle | CompanionState::Paused) {
            (REST_W, REST_H)
        } else {
            (PILL_W, PILL_H)
        };
        (w.min((window_w - 2.0 * EDGE_MARGIN).max(80.0)), h)
    }

    pub fn rect(&self, window_w: f32) -> Rect {
        let (w, h) = self.target_size(window_w);
        Rect::new(
            ((window_w - w) * 0.5).round() as i32,
            PILL_TOP.round() as i32,
            w.round() as i32,
            h.round() as i32,
        )
    }

    /// Point-in-pill test in window-local pixels.
    pub fn hit(&self, x: f32, y: f32, window_w: f32) -> bool {
        point_in(&self.rect(window_w), x, y)
    }
}

pub fn center_of(rect: &Rect) -> (f32, f32) {
    (
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_end_of_an_open_island_stops() {
        let open = Rect::new(100, 8, 240, 30);
        assert!(stop_hit(&open, 330.0));
        assert!(!stop_hit(&open, 200.0));
        let closed = Rect::new(100, 8, 40, 30);
        assert!(!stop_hit(&closed, 139.0));
    }

    #[test]
    fn uneven_frames_move_the_island_the_same_distance() {
        let target = (300.0, 60.0);
        let mut slow = Spring::default();
        let mut fine = Spring::default();
        for _ in 0..4 {
            slow.step(target, 17);
        }
        for _ in 0..17 {
            fine.step(target, 4);
        }
        assert!((slow.w - fine.w).abs() < 2.0, "{} {}", slow.w, fine.w);
    }

    #[test]
    fn notch_hangs_from_the_top_center() {
        assert_eq!(orb_center(1920.0), (960.0, ORB_Y));
        let pill = StatusPill::new(CompanionState::Working, "Reading the screen");
        let r = pill.rect(1920.0);
        assert_eq!(r.x + r.width / 2, 960);
        assert_eq!(r.y, PILL_TOP as i32);
        assert_eq!(r.height, PILL_H as i32);
    }

    #[test]
    fn pill_toggles_detail_and_hit_tests_only_its_rect() {
        let mut pill = StatusPill::new(CompanionState::Thinking, "planning the next step");
        let collapsed = pill.rect(1280.0);
        assert!(pill.hit(640.0, 10.0, 1280.0));
        assert!(!pill.hit(10.0, 100.0, 1280.0));
        // Just below the collapsed pill is not a hit.
        let below_y = collapsed.y as f32 + collapsed.height as f32 + 2.0;
        assert!(!pill.hit(640.0, below_y, 1280.0));

        assert!(pill.toggle());
        assert!(pill.expanded);
        let expanded = pill.rect(1280.0);
        assert_eq!(expanded.height, (PILL_OPEN_H) as i32);
        assert_eq!(expanded.y, collapsed.y);
        // The extra detail strip now hits.
        assert!(pill.hit(640.0, below_y, 1280.0));
        assert!(pill.toggle());
        assert!(!pill.expanded);
    }

    #[test]
    fn island_rests_small_and_springs_open() {
        let mut pill = StatusPill::new(CompanionState::Idle, "Opening Notepad");
        assert_eq!(pill.target_size(1920.0), (REST_W, REST_H));
        pill.peek = true;
        let target = pill.target_size(1920.0);
        assert_eq!(target, (PILL_OPEN_W, PILL_OPEN_H));
        let mut spring = Spring::default();
        let mut widest: f32 = 0.0;
        for _ in 0..120 {
            spring.step(target, 16);
            widest = widest.max(spring.w);
        }
        assert!(spring.settled(target), "{spring:?}");
        assert!(
            widest > PILL_OPEN_W && widest < PILL_OPEN_W * 1.15,
            "{widest}"
        );
    }

    #[test]
    fn pill_without_detail_does_not_expand() {
        let mut pill = StatusPill::new(CompanionState::Idle, "   ");
        assert!(!pill.has_detail());
        assert!(!pill.toggle());
        assert!(!pill.expanded);
    }

    #[test]
    fn pill_stays_on_screen_for_narrow_windows() {
        let pill = StatusPill::new(CompanionState::Error, "x");
        let r = pill.rect(300.0);
        assert!(r.x >= EDGE_MARGIN as i32);
        assert!(r.x + r.width <= 300 - EDGE_MARGIN as i32);
    }

    /// One unit of width for each character.
    fn most(max: usize) -> impl Fn(&str) -> bool {
        move |s| s.chars().count() <= max
    }

    #[test]
    fn long_text_keeps_the_newest_words_on_one_line() {
        assert_eq!(fit_tail("open\nNotepad", most(20)), "open Notepad");
        assert_eq!(
            fit_tail("open the file and read the last line", most(15)),
            "\u{2026}the last line"
        );
        assert_eq!(
            fit_tail("go to supercalifragilistic", most(8)),
            "\u{2026}ilistic"
        );
        assert_eq!(
            fit_tail("caf\u{e9}\u{e9}\u{e9}\u{e9}", most(3)),
            "\u{2026}\u{e9}\u{e9}"
        );
        let long = "word ".repeat(60);
        let shown = fit_tail(&long, most(36));
        assert!(shown.chars().count() <= 36 && shown.ends_with("word"));
    }

    #[test]
    fn each_state_has_its_own_glyph() {
        use CompanionState::*;
        let table = [
            (Idle, Glyph::Microphone),
            (Listening, Glyph::Bars),
            (Thinking, Glyph::Dots),
            (Working, Glyph::Chevrons),
            (Done, Glyph::Check),
            (Error, Glyph::Bang),
            (Paused, Glyph::Square),
            (Waiting, Glyph::Question),
        ];
        for (i, (state, glyph)) in table.iter().enumerate() {
            assert_eq!(Glyph::for_state(*state), *glyph);
            for (_, other) in &table[i + 1..] {
                assert_ne!(glyph.marks(), other.marks());
            }
        }
    }

    #[test]
    fn at_100_percent_the_island_is_where_it_was() {
        let p = Placement::for_monitor(Rect::new(0, 0, 1920, 1080), 96, (0, 0));
        assert_eq!(p.island_width(), 1920.0);
        assert_eq!(p.island_window(960.0, 8.0), (960.0, 8.0));
    }

    #[test]
    fn a_lower_monitor_gets_the_island_at_its_own_top() {
        let p = Placement::for_monitor(Rect::new(0, 1080, 1920, 1080), 96, (-1920, 0));
        assert_eq!(
            p.island_window(p.island_width() * 0.5, PILL_TOP),
            (2880.0, 1088.0)
        );
    }

    #[test]
    fn the_stop_area_scales_at_150_percent() {
        let p = Placement::for_monitor(Rect::new(0, 0, 2880, 1620), 144, (0, 0));
        assert_eq!(p.scale, 1.5);
        let mut pill = StatusPill::new(CompanionState::Working, "Reading the screen");
        pill.peek = true;
        let r = pill.rect(p.island_width());
        let (left, top) = p.island_window(r.x as f32, r.y as f32);
        assert_eq!((left, top), (1185.0, 12.0));
        let right = left + r.width as f32 * 1.5;
        // The stop area is 26 DIP, which is 39 pixels here.
        for (x, stops) in [
            (right - 1.0, true),
            (right - 38.0, true),
            (right - 41.0, false),
        ] {
            let (lx, ly) = p.island_local(x, 40.0);
            assert!(pill.hit(lx, ly, p.island_width()));
            assert_eq!(stop_hit(&r, lx), stops, "x = {x}");
        }
        let (lx, ly) = p.island_local(right + 2.0, 40.0);
        assert!(!pill.hit(lx, ly, p.island_width()));
    }

    #[test]
    fn only_a_long_question_makes_the_island_wider() {
        let mut pill = StatusPill::new(CompanionState::Waiting, "Do the robot check.");
        pill.peek = true;
        assert_eq!(pill.target_size(1920.0), (PILL_OPEN_W, PILL_OPEN_H));
        pill.detail = "Press \"Send\"? This sends a message. Say yes or no.".into();
        assert_eq!(pill.target_size(1920.0), (PILL_ASK_W, PILL_OPEN_H));
        pill.state = CompanionState::Done;
        assert_eq!(pill.target_size(1920.0), (PILL_OPEN_W, PILL_OPEN_H));
    }
}
