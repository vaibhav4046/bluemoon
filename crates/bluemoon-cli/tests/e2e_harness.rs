//! End-to-end: a real HTTP SSE model server + the brain through the real
//! OpenAI-compatible adapter. No in-process mock provider - the bytes travel
//! over a loopback socket exactly like a cloud call.

use bluemoon_cli::brain::{Brain, BrainConfig, DenyAll, NoFrames, RunStatus};
use bluemoon_cli::executor::Executor;
use bluemoon_core::Mode;
use bluemoon_llm::openai_compat::OpenAiCompat;
use bluemoon_safety::gate::Gate;
use bluemoon_safety::scorer::HeuristicScorer;
use std::sync::Arc;

/// Serve one SSE completion on 127.0.0.1 and return the base URL.
async fn mock_llm_server(
    reply_lines: &'static [&'static str],
    requests: Arc<std::sync::atomic::AtomicUsize>,
) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let requests = requests.clone();
            tokio::spawn(async move {
                // Read the request head (we do not need the body contents).
                let mut buf = vec![0u8; 64 * 1024];
                let mut head = Vec::new();
                loop {
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    head.extend_from_slice(&buf[..n]);
                    if head.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let n_req = requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // The first request gets the plan, later turns get done.
                let lines: &[&str] = if n_req == 0 {
                    reply_lines
                } else {
                    &["done \"http loop finished\""]
                };
                let mut body = String::new();
                for line in lines {
                    let delta =
                        serde_json::json!({"choices":[{"delta":{"content": format!("{line}\n")}}]});
                    body.push_str(&format!("data: {delta}\n\n"));
                }
                body.push_str("data: [DONE]\n\n");
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    format!("http://{addr}/v1")
}

#[tokio::test]
async fn brain_talks_to_a_real_sse_server() {
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let base = mock_llm_server(&["click 100 200", "type \"hello\""], requests.clone()).await;

    let provider = OpenAiCompat::new("mock-http:model-x", base, None, Vec::new(), 30);
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::DryRun),
        Box::new(NoFrames),
        None,
        BrainConfig::default(),
        Box::new(DenyAll),
    );
    let result = brain.run("do something").await;
    assert_eq!(result.status, RunStatus::Done, "{result:?}");
    assert_eq!(result.summary, "http loop finished");
    assert_eq!(result.turns, 2);
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn http_errors_are_reported_not_swallowed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 8192];
        let _ = socket.read(&mut buf).await;
        let body = "{\"error\":{\"message\":\"bad key\"}}";
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = socket.write_all(response.as_bytes()).await;
    });
    let provider = OpenAiCompat::new(
        "mock-http:model-x",
        format!("http://{addr}/v1"),
        None,
        Vec::new(),
        30,
    );
    let mut brain = Brain::new(
        Arc::new(provider),
        Gate::new(Default::default()),
        Some(Arc::new(HeuristicScorer)),
        Executor::new(Mode::DryRun),
        Box::new(NoFrames),
        None,
        BrainConfig::default(),
        Box::new(DenyAll),
    );
    let result = brain.run("x").await;
    assert_eq!(result.status, RunStatus::Error);
    assert!(result.error.unwrap().contains("401"));
}
