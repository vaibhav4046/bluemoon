//! Blue Moon input: SendInput drive mode, unicode typing, low-level hooks and
//! human-priority preemption.
//!
//! Layers:
//! - [`plan`]: pure mapping from a DSL [`Command`](bluemoon_core::dsl::Command)
//!   to primitive [`InputOp`]s. Tested on every OS.
//! - [`keys`]: canonical key names to Windows virtual keys. Pure, tested.
//! - [`backend`]: the Windows actuator (SendInput with our event tag).
//! - [`hooks`]: low-level keyboard/mouse hooks on their own thread; they never
//!   swallow input, they only report the user's intent to take over.
//! - [`monitor`]: the shared atomics a session polls between commands.

pub mod bezier;
pub mod keys;
pub mod monitor;
pub mod plan;

/// Marks every injected input event as Blue Moon's own, in `dwExtraInfo`.
pub const OUR_TAG: usize = 0x05C7_D1FE;

#[cfg(windows)]
pub mod backend;
#[cfg(windows)]
pub mod hooks;

pub use monitor::{UserMonitor, UserSignal};
pub use plan::{plan, Held, InputOp, PlanError};
