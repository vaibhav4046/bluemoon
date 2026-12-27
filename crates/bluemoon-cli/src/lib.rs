//! Blue Moon CLI library: the brain loop, prompt builder, executor, doctor and
//! bench, exposed so integration tests and the binary share one implementation.

#[cfg(windows)]
pub mod ahead;
pub mod apps;
pub mod autostart;
pub mod bench;
pub mod brain;
pub mod captions;
pub mod compose;
pub mod consent;
#[cfg(test)]
mod decision;
pub mod desktop;
pub mod doctor;
pub mod ear;
pub mod edit;
pub mod everyday;
pub mod executor;
pub mod files;
pub mod flow;
pub mod frames;
pub mod guard;
pub mod hands;
pub mod intent;
pub mod local;
pub mod local_model;
pub mod math;
pub mod memory;
pub mod names;

pub mod phrases;
pub mod pool;
pub mod prompt;
pub mod repair;
pub mod replay;
pub mod resolve;
pub mod risk;
pub mod router;
pub mod session;
pub mod start;
pub mod stream;
pub mod system;
pub mod tidy;
pub mod tray;
pub mod update;
pub mod usage;
pub mod voice_ui;
pub mod words;
