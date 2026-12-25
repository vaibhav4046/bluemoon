//! Blue Moon overlay: the click-through Direct2D layer - teach-mode ink and
//! the island at the top of the screen.

pub mod flight;
pub mod ink;
#[cfg(windows)]
mod island_window;
pub mod monitors;
#[cfg(windows)]
mod moon_dots;
pub mod motion;
#[cfg(windows)]
mod paint;
pub mod tokens;
pub mod widgets;

#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub use overlay::Overlay;
#[cfg(windows)]
pub use paint::render_png;

pub use flight::{ClickRipple, Flight, FlightPose, TrailDot};
pub use ink::{CompanionState, InkBoard, InkItem, DEFAULT_TTL_MS, MAX_ITEMS};
pub use motion::{OrbAnimator, OrbFrame, Rgb};
pub use widgets::{orb_center, Glyph, Placement, StatusPill, Tone};
