//! Bearer-authenticated target controllers (NOCA parity):
//! - `:8000` Computer controller (GUI/observe/act metadata)
//! - `:8001` Browser controller (CDP loopback fast lane)
//! - `:8002` Terminal controller (safety-gated shell + scoped FS)
//!
//! All non-loopback binds are refused unless `tls_configured = true`.

use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use bluemoon_term::TermController;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

/// Constant-time token comparison.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    if ab.len() != bb.len() {
        return false;
    }
    ab.iter()
        .zip(bb.iter())
        .fold(0u8, |acc, (&x, &y)| acc | (x ^ y))
        == 0
}

/// Refuse non-loopback binds unless explicit TLS is configured.
pub fn validate_bind(addr: &str, tls_configured: bool) -> Result<(), String> {
    let host = if let Some(rest) = addr.trim().strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        addr.trim().split(':').next().unwrap_or_default()
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !loopback && !tls_configured {
        return Err(format!(
            "refusing non-loopback bind {addr:?} without TLS enabled"
        ));
    }
    Ok(())
}

fn check_auth_and_origin(headers: &HeaderMap, expected_token: &str) -> Result<(), Response> {
    if let Some(origin) = headers.get(header::ORIGIN) {
        let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
        let from = origin.to_str().ok().and_then(|o| o.split_once("://"));
        let ok = matches!(
            (from, host),
            (Some((scheme, from)), Some(host))
                if (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                    && from.eq_ignore_ascii_case(host)
        );
        if !ok {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "Foreign origin refused." })),
            )
                .into_response());
        }
    }
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let tok = raw.strip_prefix("Bearer ").unwrap_or_default();
    if !expected_token.is_empty() && ct_eq(tok, expected_token) {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Unauthorized." })),
        )
            .into_response())
    }
}

pub struct WorkerState {
    pub token: String,
    pub cdp_enabled: bool,
    pub cdp_url: String,
    pub term: TermController,
}

impl WorkerState {
    pub fn new(
        token: impl Into<String>,
        cdp_enabled: bool,
        cdp_url: String,
        term: TermController,
    ) -> Self {
        Self {
            token: token.into(),
            cdp_enabled,
            cdp_url,
            term,
        }
    }
}

/// Computer controller router (`:8000`).
pub fn computer_router(state: Arc<WorkerState>) -> Router {
    Router::new()
        .route("/health", get(health_gui))
        .with_state(state)
}

/// Browser CDP controller router (`:8001`).
pub fn cdp_router(state: Arc<WorkerState>) -> Router {
    Router::new()
        .route("/health", get(health_cdp))
        .route("/targets", get(cdp_targets))
        .with_state(state)
}

/// Terminal controller router (`:8002`).
pub fn term_router(state: Arc<WorkerState>) -> Router {
    Router::new()
        .route("/health", get(health_term))
        .route("/exec", post(term_exec))
        .route("/read", post(term_read))
        .with_state(state)
}

async fn health_gui(State(s): State<Arc<WorkerState>>, headers: HeaderMap) -> Response {
    if let Err(deny) = check_auth_and_origin(&headers, &s.token) {
        return deny;
    }
    Json(json!({ "ok": true, "controller": "computer" })).into_response()
}

async fn health_cdp(State(s): State<Arc<WorkerState>>, headers: HeaderMap) -> Response {
    if let Err(deny) = check_auth_and_origin(&headers, &s.token) {
        return deny;
    }
    Json(json!({ "ok": true, "controller": "cdp", "enabled": s.cdp_enabled })).into_response()
}

async fn cdp_targets(State(s): State<Arc<WorkerState>>, headers: HeaderMap) -> Response {
    if let Err(deny) = check_auth_and_origin(&headers, &s.token) {
        return deny;
    }
    if !s.cdp_enabled {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "CDP controller is disabled." })),
        )
            .into_response();
    }
    match bluemoon_cdp::list_targets(&s.cdp_url).await {
        Ok(targets) => Json(json!({ "targets": targets })).into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn health_term(State(s): State<Arc<WorkerState>>, headers: HeaderMap) -> Response {
    if let Err(deny) = check_auth_and_origin(&headers, &s.token) {
        return deny;
    }
    Json(json!({ "ok": true, "controller": "terminal" })).into_response()
}

async fn term_exec(
    State(s): State<Arc<WorkerState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(deny) = check_auth_and_origin(&headers, &s.token) {
        return deny;
    }
    let cmd = body
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match s.term.run_command(cmd, None) {
        Ok(out) => Json(out).into_response(),
        Err(e) => (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn term_read(
    State(s): State<Arc<WorkerState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Err(deny) = check_auth_and_origin(&headers, &s.token) {
        return deny;
    }
    let path = body.get("path").and_then(Value::as_str).unwrap_or_default();
    match s.term.read_file(&PathBuf::from(path)) {
        Ok(content) => Json(json!({ "content": content })).into_response(),
        Err(e) => (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn refuses_non_loopback_without_tls() {
        assert!(validate_bind("127.0.0.1:8000", false).is_ok());
        assert!(validate_bind("localhost:8001", false).is_ok());
        assert!(validate_bind("0.0.0.0:8002", false).is_err());
        assert!(validate_bind("0.0.0.0:8002", true).is_ok());
    }

    #[tokio::test]
    async fn rejects_missing_token_wrong_token_and_foreign_origin() {
        let state = Arc::new(WorkerState::new(
            "secret-tok",
            false,
            "http://127.0.0.1:9222".into(),
            TermController::new(true, Vec::new()),
        ));
        let app = term_router(state);

        let r1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::UNAUTHORIZED);

        let r2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("authorization", "Bearer wrong")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::UNAUTHORIZED);

        let r3 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("host", "127.0.0.1:8002")
                    .header("origin", "https://evil.example")
                    .header("authorization", "Bearer secret-tok")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::FORBIDDEN);

        let r4 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/exec")
                    .header("authorization", "Bearer secret-tok")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"command":"rm -rf /"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::FORBIDDEN);
    }
}
