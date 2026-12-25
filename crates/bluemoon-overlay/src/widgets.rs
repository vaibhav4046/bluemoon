//! Pure geometry and content of the island: what it says, and how big it is.
//! It has no button and takes no mouse input, so there is no hit test. The
//! Direct2D layer only measures the text and draws what these return.

use crate::ink::CompanionState;
use bluemoon_core::types::Rect;

/// Smallest gap between the screen edge and the island.
pub const EDGE_MARGIN: f32 = 24.0;
/// The island floats just below the top edge.
pub const PILL_TOP: f32 = 8.0;
/// At rest the island is very small.
pub const REST_W: f32 = 44.0;
pub const REST_H: f32 = 22.0;
/// While Blue Moon works it grows: the moon and a sign.
pub const PILL_W: f32 = 96.0;
pub const PILL_H: f32 = 30.0;
/// With text: never narrower or lower than this.
pub const OPEN_MIN_W: f32 = 240.0;
pub const OPEN_MIN_H: f32 = 40.0;
/// Space left and right of the text: edge, moon, gap, gap, sign, edge.
pub const PAD: f32 = 14.0;
pub const MOON_SLOT: f32 = 28.0;
pub const SIGN_SLOT: f32 = 12.0;
pub const TEXT_LEFT: f32 = PAD + MOON_SLOT + 8.0;
pub const CHROME_W: f32 = TEXT_LEFT + 10.0 + SIGN_SLOT + PAD;
/// Space above and below the text.
pub const PAD_Y: f32 = 10.0;
/// Room around the island for its shadow.
pub const SHADOW: f32 = 20.0;
/// Moon center of a working island.
pub const ORB_Y: f32 = PILL_TOP + PILL_H * 0.5;

/// Center of the moon in window-local coordinates.
pub fn orb_center(window_w: f32) -> (f32, f32) {
    (window_w * 0.5, ORB_Y)
}

/// The widest text, and its size, to try one after the other. A long sentence
/// makes the island wider, then taller, then the text smaller. Nothing is cut.
pub fn text_budgets(screen_w: f32) -> [(f32, f32); 5] {
    let most = (screen_w - 2.0 * EDGE_MARGIN - CHROME_W).max(120.0);
    [
        (520.0, 15.0),
        (720.0, 15.0),
        (960.0, 14.0),
        (most, 13.0),
        (most, 11.0),
    ]
    .map(|(w, size): (f32, f32)| (w.min(most), size))
}

/// The open island around a text of this size.
pub fn open_size(text_w: f32, text_h: f32, screen_w: f32) -> (f32, f32) {
    let widest = (screen_w - 2.0 * EDGE_MARGIN).max(80.0);
    let w = (text_w + CHROME_W).ceil().max(OPEN_MIN_W).min(widest);
    (w, (text_h + 2.0 * PAD_Y).ceil().max(OPEN_MIN_H))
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

/// Where the island goes on the overlay window. Its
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
    /// No mark. A square would look like a stop button, and there is none.
    Blank,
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
            CompanionState::Paused => Glyph::Blank,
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
            Glyph::Blank => &[],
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

/// How bright and how large a line of the island is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// What matters now.
    Main,
    /// The words of the person above an answer, or how to end.
    Quiet,
}

/// What the island shows.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusPill {
    pub state: CompanionState,
    /// What Blue Moon says: the step, the result or the question.
    pub detail: String,
    /// The words of the person, as they were heard.
    pub heard: String,
    /// A quiet line at the bottom: how to end this by voice.
    pub hint: String,
    /// The text shows. Else the island is small.
    pub peek: bool,
}

impl StatusPill {
    pub fn new(state: CompanionState, detail: impl Into<String>) -> Self {
        Self {
            state,
            detail: detail.into(),
            heard: String::new(),
            hint: String::new(),
            peek: false,
        }
    }

    /// The headline is the state's one-word label.
    pub fn title(&self) -> &'static str {
        self.state.label()
    }

    /// The blocks of text, from the top. The heard words go when the answer
    /// already says them.
    pub fn lines(&self) -> Vec<(Tone, String)> {
        let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let (heard, detail) = (plain(&self.heard), plain(&self.detail));
        let said = heard.trim_end_matches(['.', '?', '!']).to_lowercase();
        let is_said = !said.is_empty() && detail.to_lowercase().contains(&said);
        let mut lines = Vec::new();
        if !heard.is_empty() && !is_said {
            let tone = if detail.is_empty() {
                Tone::Main
            } else {
                Tone::Quiet
            };
            lines.push((tone, heard));
        }
        if !detail.is_empty() {
            lines.push((Tone::Main, detail));
        }
        if !lines.is_empty() && !self.hint.is_empty() {
            lines.push((Tone::Quiet, self.hint.clone()));
        }
        lines
    }

    pub fn is_open(&self) -> bool {
        self.peek && !(self.detail.trim().is_empty() && self.heard.trim().is_empty())
    }

    /// The size of the island with no text.
    pub fn small_size(&self) -> (f32, f32) {
        if matches!(self.state, CompanionState::Idle | CompanionState::Paused) {
            (REST_W, REST_H)
        } else {
            (PILL_W, PILL_H)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn island_rests_small_and_springs_open() {
        let mut pill = StatusPill::new(CompanionState::Idle, "Opening Notepad");
        assert_eq!(pill.small_size(), (REST_W, REST_H));
        assert!(!pill.is_open());
        pill.peek = true;
        assert!(pill.is_open());
        let target = open_size(300.0, 20.0, 1920.0);
        let mut spring = Spring::default();
        let mut widest: f32 = 0.0;
        for _ in 0..120 {
            spring.step(target, 16);
            widest = widest.max(spring.w);
        }
        assert!(spring.settled(target), "{spring:?}");
        assert!(widest > target.0 && widest < target.0 * 1.15, "{widest}");
    }

    #[test]
    fn a_long_text_makes_the_island_wider_and_the_text_smaller() {
        let budgets = text_budgets(1920.0);
        assert!(budgets
            .windows(2)
            .all(|b| b[0].0 <= b[1].0 && b[0].1 >= b[1].1));
        // A small screen at 300 percent: no budget is wider than the screen.
        for (w, _) in text_budgets(640.0) {
            assert!(w + CHROME_W <= 640.0 - 2.0 * EDGE_MARGIN, "{w}");
        }
        assert_eq!(open_size(10.0, 10.0, 1920.0), (OPEN_MIN_W, OPEN_MIN_H));
        assert_eq!(open_size(5000.0, 90.0, 800.0), (752.0, 110.0));
    }

    #[test]
    fn the_heard_words_stand_above_the_answer_and_are_said_one_time() {
        let mut pill = StatusPill::new(CompanionState::Working, "");
        pill.heard = "Open\nNotepad.".into();
        assert_eq!(pill.lines(), [(Tone::Main, "Open Notepad.".into())]);
        pill.detail = "Opening Notepad".into();
        assert_eq!(pill.lines()[0], (Tone::Quiet, "Open Notepad.".into()));
        assert_eq!(pill.lines()[1], (Tone::Main, "Opening Notepad".into()));
        // "Not a command: ..." already has the words.
        pill.detail = "Not a command: open notepad".into();
        assert_eq!(pill.lines().len(), 1);
    }

    #[test]
    fn stopped_has_no_mark_that_looks_like_a_button() {
        assert!(Glyph::for_state(CompanionState::Paused).marks().is_empty());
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
            (Paused, Glyph::Blank),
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
    fn at_150_percent_the_island_stays_in_the_middle_of_its_monitor() {
        let p = Placement::for_monitor(Rect::new(0, 0, 2880, 1620), 144, (0, 0));
        assert_eq!(p.scale, 1.5);
        assert_eq!(p.island_width(), 1920.0);
        assert_eq!(p.island_window(960.0, PILL_TOP), (1440.0, 12.0));
    }
}
