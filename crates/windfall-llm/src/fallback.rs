//! Ordered fallback chain across multiple [`ModelProvider`]s.
//!
//! Calls the primary provider first. If it returns an error before emitting any
//! text chunk, transparently retries the next fallback provider in order. Once a
//! provider has emitted at least one text chunk, subsequent errors are forwarded
//! honestly so half-formed command streams are never spliced together.

use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError};
use futures_util::StreamExt;
use tokio::sync::mpsc;

pub struct FallbackProvider {
    providers: Vec<Box<dyn ModelProvider>>,
}

impl FallbackProvider {
    pub fn new(providers: Vec<Box<dyn ModelProvider>>) -> Self {
        assert!(
            !providers.is_empty(),
            "FallbackProvider needs at least one provider"
        );
        Self { providers }
    }
}

impl ModelProvider for FallbackProvider {
    fn name(&self) -> &str {
        self.providers[0].name()
    }

    fn supports_images(&self) -> bool {
        self.providers[0].supports_images()
    }

    fn stream<'a>(&'a self, request: ChatRequest) -> ItemStream<'a, Result<String, ProviderError>> {
        let (tx, rx) = mpsc::channel::<Result<String, ProviderError>>(64);
        Box::pin(async_stream_with_failover(self, request, tx, rx))
    }
}

fn async_stream_with_failover<'a>(
    chain: &'a FallbackProvider,
    request: ChatRequest,
    tx: mpsc::Sender<Result<String, ProviderError>>,
    rx: mpsc::Receiver<Result<String, ProviderError>>,
) -> impl futures_util::Stream<Item = Result<String, ProviderError>> + Send + 'a {
    let total = chain.providers.len();
    let f = async move {
        for (idx, provider) in chain.providers.iter().enumerate() {
            let mut emitted = false;
            let mut s = provider.stream(request.clone());
            let mut failed_cleanly = false;
            while let Some(item) = s.next().await {
                match item {
                    Ok(chunk) => {
                        if !chunk.is_empty() {
                            emitted = true;
                        }
                        if tx.send(Ok(chunk)).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        if !emitted && idx + 1 < total {
                            tracing::warn!(
                                "provider {} failed cleanly before output ({e}); falling back to {}",
                                provider.name(),
                                chain.providers[idx + 1].name()
                            );
                            failed_cleanly = true;
                            break;
                        }
                        let _ = tx.send(Err(e)).await;
                        return;
                    }
                }
            }
            if !failed_cleanly {
                return;
            }
        }
    };
    let rx_stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    // Drive the failover producer inline as the consumer polls the stream.
    futures_util::stream::select(
        futures_util::stream::once(f).filter_map(|_| futures_util::future::ready(None)),
        rx_stream,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{MockProvider, MockStep};
    use futures_util::StreamExt;

    #[tokio::test]
    async fn fails_over_when_primary_errors_before_output() {
        let primary = Box::new(MockProvider::new(
            "primary:bad",
            vec![MockStep::Error("503 overloaded".into())],
        ));
        let backup = Box::new(MockProvider::new(
            "backup:good",
            vec![MockStep::Text("done \"recovered\"".into())],
        ));
        let chain = FallbackProvider::new(vec![primary, backup]);
        assert_eq!(chain.name(), "primary:bad");
        let items: Vec<_> = chain.stream(ChatRequest::default()).collect().await;
        assert_eq!(items, vec![Ok("done \"recovered\"".to_string())]);
    }

    #[tokio::test]
    async fn does_not_splice_after_partial_output() {
        let primary = Box::new(MockProvider::new(
            "primary:partial",
            vec![
                MockStep::Text("click 10 20\n".into()),
                MockStep::Error("stream cut".into()),
            ],
        ));
        let backup = Box::new(MockProvider::new(
            "backup:unused",
            vec![MockStep::Text("done \"should not run\"".into())],
        ));
        let chain = FallbackProvider::new(vec![primary, backup]);
        let items: Vec<_> = chain.stream(ChatRequest::default()).collect().await;
        assert_eq!(
            items,
            vec![
                Ok("click 10 20\n".to_string()),
                Err(ProviderError::Protocol("stream cut".into())),
            ]
        );
    }
}
