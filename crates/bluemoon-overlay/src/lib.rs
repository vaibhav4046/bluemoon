//! Blue Moon overlay: the click-through Direct2D layer - teach-mode ink, the
//! status pill and the safety confirmation modal.

pub mod flight;
pub mod ink;
pub mod monitors;
#[cfg(windows)]
mod moon_dots;
pub mod motion;
pub mod tokens;
pub mod widgets;

#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub use overlay::Overlay;

pub use flight::{ClickRipple, Flight, FlightPose, SpeechBubble, TrailDot};
pub use ink::{CompanionState, InkBoard, InkItem, DEFAULT_TTL_MS, MAX_ITEMS};
pub use motion::{OrbAnimator, OrbFrame, Rgb};
pub use widgets::{
    center_of, fit_tail, hit_modal, modal_layout, orb_center, Glyph, ModalHit, ModalLayout,
    ModalRequest, Placement, StatusPill,
};
