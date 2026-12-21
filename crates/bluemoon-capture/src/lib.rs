//! Blue Moon capture: Windows Graphics Capture with change gating, privacy
//! masking and a GDI fallback.

pub mod display;
pub mod record;
pub mod session;

#[cfg(windows)]
pub mod gdi;
#[cfg(windows)]
pub mod wgc;

pub use session::{CaptureError, CaptureOptions, CaptureSession, CapturedFrame};
