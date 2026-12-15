//! MCP over streamable HTTP on loopback only, with a bearer token.
//!
//! `POST /mcp` carries one JSON-RPC message and answers with JSON.
//! `GET /health` is unauthenticated and says only "ok".

use crate::{Mcp, McpError};
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(Clone)]
struct AppState {
    mcp: Arc<Mcp>,
    token: String,
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(given) = value.strip_prefix("Bearer ") else {
        return false;
    };
    // Constant-time-ish compare: length first, then every byte.
    let (a, b) = (given.as_bytes(), token.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn handle_post(State(s): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !authorized(&headers, &s.token) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response();
    }
    match s.mcp.handle_message(&body) {
        Some(resp) => match serde_json::to_string(&resp) {
            Ok(text) => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                text,
            )
                .into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        },
        // Notifications have no body to return.
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// Serve MCP over HTTP until the process ends.
pub async fn serve(mcp: Arc<Mcp>, addr: SocketAddr, token: String) -> Result<(), McpError> {
    if !addr.ip().is_loopback() {
        return Err(McpError::Control(format!(
            "refusing to expose MCP on non-loopback address {addr}; the desktop behind it is powerful"
        )));
    }
    let state = AppState { mcp, token };
    let app = Router::new()
        .route("/mcp", post(handle_post))
        .route("/health", get(|| async { "ok" }))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| McpError::Io(format!("bind {addr}: {e}")))?;
    tracing::info!("MCP over HTTP on http://{addr}/mcp");
    axum::serve(listener, app)
        .await
        .map_err(|e| McpError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::FakeDesktop;

    #[test]
    fn bearer_check() {
        let mut h = HeaderMap::new();
        assert!(!authorized(&h, "secret"));
        h.insert(header::AUTHORIZATION, "Bearer wrong".parse().unwrap());
        assert!(!authorized(&h, "secret"));
        h.insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
        assert!(authorized(&h, "secret"));
        h.insert(header::AUTHORIZATION, "Basic secret".parse().unwrap());
        assert!(!authorized(&h, "secret"));
    }

    #[tokio::test]
    async fn refuses_non_loopback() {
        let mcp = Arc::new(Mcp::new(Arc::new(FakeDesktop::default())));
        let err = serve(mcp, "0.0.0.0:0".parse().unwrap(), "t".into())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("non-loopback"));
    }
}
