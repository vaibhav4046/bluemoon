//! Blue Moon CLI library: the brain loop, prompt builder, executor, doctor and
//! bench, exposed so integration tests and the binary share one implementation.

pub mod apps;
pub mod bench;
pub mod brain;
pub mod captions;
pub mod compose;
pub mod desktop;
pub mod doctor;
pub mod edit;
pub mod executor;
pub mod flow;
pub mod intent;
pub mod memory;
pub mod phrases;
pub mod prompt;
pub mod resolve;
pub mod session;
pub mod start;
pub mod tray;
pub mod voice_ui;
pub mod words;
