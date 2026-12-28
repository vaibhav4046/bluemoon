//! Blue Moon's universal bring-your-own-model router.
//!
//! Every model role in Blue Moon goes through one trait, [`provider::ModelProvider`],
//! and one string: `provider:model`. Cloud APIs, OpenAI-compatible servers
//! (Ollama, LM Studio, vLLM, llama.cpp) and the offline mock are the same
//! shape, so swapping one for another is a config line, not a code change.

pub mod anthropic;
pub mod catalog;
pub mod chatgpt;
pub mod claude_code;
pub mod decide;
pub mod dexter;
pub mod dexter_gestures;
pub mod dexter_wire;
pub mod fallback;
pub mod gemini;
pub mod gemini_computer_use;
pub mod http;
pub mod live;
pub mod live_gemini;
pub mod live_openai;
pub mod live_qwen;
pub mod memory;
pub mod meter;
pub mod mock;
pub mod openai_compat;
pub mod openai_responses;
pub mod provider;
pub mod redact;
pub mod registry;
pub mod sse;
pub mod websearch;

pub use decide::{Answer, Decider, Question, QuestionKind};
pub use provider::{ChatRequest, ImageAttachment, Message, ModelProvider, ProviderError, Role};
pub use registry::{key_for, resolve, resolve_decider, resolve_live, resolve_with_fallbacks};
