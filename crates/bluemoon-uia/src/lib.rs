//! Blue Moon UIA: the Windows UI Automation engine - semantic tree extraction,
//! background-mode actuation and hybrid visual/UIA grounding.

pub mod tree;
pub use bluemoon_core::winlist;

#[cfg(windows)]
pub mod engine;
#[cfg(windows)]
pub use engine::{UiaEngine, UiaError};

pub use tree::{
    plan_act, prune, snap_to_element, ActPlan, RawElement, UiaAction, UiaElement, Wanted,
};
