//! Windfall overlay: the click-through Direct2D layer - teach-mode ink, the
//! status pill and the safety confirmation modal.

pub mod ink;
pub mod motion;
pub mod widgets;

#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub use overlay::Overlay;

pub use ink::{CompanionState, InkBoard, InkItem, DEFAULT_TTL_MS, MAX_ITEMS};
pub use motion::{OrbAnimator, OrbFrame, Rgb};
pub use widgets::{
    center_of, hit_modal, modal_layout, orb_center, ModalHit, ModalLayout, ModalRequest,
    StatusPill,
};
