//! Windfall overlay: the click-through Direct2D layer - teach-mode ink, the
//! status pill and the safety confirmation modal.

pub mod ink;

#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub use overlay::Overlay;

pub use ink::{CompanionState, InkBoard, InkItem, DEFAULT_TTL_MS, MAX_ITEMS};
