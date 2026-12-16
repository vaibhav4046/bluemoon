//! Windfall's universal bring-your-own-model router.
//!
//! Every model role in Windfall goes through one trait, [`provider::ModelProvider`],
//! and one string: `provider:model`. Cloud APIs, OpenAI-compatible servers
//! (Ollama, LM Studio, vLLM, llama.cpp) and the offline mock are the same
//! shape, so swapping one for another is a config line, not a code change.

pub mod anthropic;
pub mod gemini;
pub mod http;
pub mod live;
pub mod mock;
pub mod openai_compat;
pub mod provider;
pub mod redact;
pub mod registry;
pub mod sse;

pub use provider::{ChatRequest, ImageAttachment, Message, ModelProvider, ProviderError, Role};
pub use registry::resolve;
