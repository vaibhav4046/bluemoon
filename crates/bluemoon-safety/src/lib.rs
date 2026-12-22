//! Blue Moon safety: a deterministic, non-bypassable two-tier gate.
//!
//! Every command line, from the planner or from an MCP client, passes through
//! [`Gate::assess`] before it reaches the input or UIA backends.
//!
//! - **Tier 1** ([`rules`]) is pure, offline and fast: regex rules over typed
//!   text and shell-like arguments, hotkey policy, and mode policy. It can
//!   [`Verdict::Block`] outright or require [`Verdict::Confirm`].
//! - **Tier 2** ([`scorer`]) asks a bounded model question for a risk score.
//!   It may only *raise* severity, never lower a Tier-1 block, and if it times
//!   out or errors the gate fails **closed** (keeps the Tier-1 verdict, and
//!   treats an unresolved confirm as a deny).

pub mod gate;
pub mod injection;
pub mod rules;
pub mod scorer;
pub mod target;

pub use gate::{Assessment, Gate, GateContext, Verdict};
pub use scorer::{HeuristicScorer, RiskAssessment, RiskScorer, ScorerError};
