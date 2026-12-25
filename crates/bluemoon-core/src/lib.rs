//! Blue Moon core: shared types, the streaming action DSL, coordinate math,
//! configuration, protocol events and the local trace store.
//!
//! This crate is OS-neutral: everything Windows-specific lives behind
//! `cfg(windows)` or in the dedicated backend crates.

/// Every click and key that Blue Moon sends carries this tag in `dwExtraInfo`.
pub const OUR_TAG: usize = 0x05C7_D1FE;

pub mod clipboard;
pub mod config;
pub mod connect;
pub mod coord;
pub mod dsl;
pub mod frame;
pub mod hardware;
pub mod instant;
pub mod instant_es;
pub mod notes;
pub mod protocol;
pub mod secrets;
pub mod timer;
pub mod trace;
pub mod types;
pub mod winlist;

pub use types::Mode;
