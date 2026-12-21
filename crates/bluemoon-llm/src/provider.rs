//! The provider contract: plain-text streaming over one trait.

use futures_util::Stream;
use std::pin::Pin;

/// One message in the conversation sent to a model.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

/// A JPEG frame attached to the request.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageAttachment {
    pub jpeg: Vec<u8>,
}

impl ImageAttachment {
    pub fn new(jpeg: Vec<u8>) -> Self {
        Self { jpeg }
    }

    pub fn base64(&self) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(&self.jpeg)
    }
}

/// One model call.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatRequest {
    pub messages: Vec<Message>,
    pub images: Vec<ImageAttachment>,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ProviderError {
    #[error("no API key: set {0}")]
    KeyMissing(String),
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("transport error: {0}")]
    Transport(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("no provider configured for {0:?}")]
    UnknownProvider(String),
}

/// A boxed item stream.
pub type ItemStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// Anything that can answer a [`ChatRequest`] with a stream of text deltas.
///
/// Implementations must yield deltas as they arrive - the brain parses
/// command lines mid-stream - and never buffer the whole reply.
pub trait ModelProvider: Send + Sync {
    /// `provider:model`, for logs and the UI.
    fn name(&self) -> &str;

    fn supports_images(&self) -> bool {
        true
    }

    fn stream<'a>(&'a self, request: ChatRequest) -> ItemStream<'a, Result<String, ProviderError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_base64_is_standard_alphabet() {
        let img = ImageAttachment::new(vec![0xFF, 0xD8, 0xFF]);
        assert_eq!(img.base64(), "/9j/");
    }
}
