//! Local credential-less model broker (`127.0.0.1:8090/v1`).
//!
//! Isolated workers and MCP clients call logical aliases (`bluemoon/fast`,
//! `bluemoon/plan`, `bluemoon/decide`, `bluemoon/vision`) using a scoped
//! session bearer token. Real provider API keys stay solely inside the broker
//! and are never returned in responses or written to audit logs.

use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use bluemoon_core::trace::redact;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// Constant-time byte comparison to prevent token timing side channels.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Reject non-loopback bind addresses for the credential broker.
pub fn is_loopback_bind(addr: &str) -> bool {
    let host = if let Some(rest) = addr.trim().strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        addr.trim().split(':').next().unwrap_or_default()
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Logical alias -> concrete upstream target.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AliasTarget {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub est_usd_per_call: f64,
}

/// Redacted audit row kept in memory (and optionally flushed to JSONL).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditRow {
    pub task_id: String,
    pub alias: String,
    pub status: u16,
    pub est_usd: f64,
    pub note: String,
}

pub struct BrokerState {
    pub token: String,
    pub max_usd_per_task: f64,
    pub aliases: HashMap<String, AliasTarget>,
    keys: HashMap<String, String>,
    spend_by_task: Mutex<HashMap<String, f64>>,
    audit: Mutex<Vec<AuditRow>>,
}

impl BrokerState {
    pub fn new(
        token: impl Into<String>,
        max_usd_per_task: f64,
        aliases: HashMap<String, AliasTarget>,
        keys: HashMap<String, String>,
    ) -> Self {
        Self {
            token: token.into(),
            max_usd_per_task: max_usd_per_task.max(0.0),
            aliases,
            keys,
            spend_by_task: Mutex::new(HashMap::new()),
            audit: Mutex::new(Vec::new()),
        }
    }

    pub fn default_aliases(planner_model: &str, base_url: &str) -> HashMap<String, AliasTarget> {
        let mut map = HashMap::new();
        for (alias, est) in [
            ("bluemoon/fast", 0.0005),
            ("bluemoon/plan", 0.0020),
            ("bluemoon/decide", 0.0003),
            ("bluemoon/vision", 0.0030),
        ] {
            map.insert(
                alias.to_string(),
                AliasTarget {
                    provider: "default".into(),
                    model: planner_model.to_string(),
                    base_url: base_url.to_string(),
                    est_usd_per_call: est,
                },
            );
        }
        map
    }

    pub fn audit_log(&self) -> Vec<AuditRow> {
        self.audit.lock().clone()
    }

    pub fn task_spend(&self, task_id: &str) -> f64 {
        self.spend_by_task
            .lock()
            .get(task_id)
            .copied()
            .unwrap_or(0.0)
    }

    fn record_audit(&self, task_id: &str, alias: &str, status: u16, est_usd: f64, note: &str) {
        self.audit.lock().push(AuditRow {
            task_id: task_id.to_string(),
            alias: alias.to_string(),
            status,
            est_usd,
            note: redact(note),
        });
    }
}

fn check_auth(headers: &HeaderMap, expected: &str) -> Result<(), Response> {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let token = raw.strip_prefix("Bearer ").unwrap_or_default();
    if !expected.is_empty() && ct_eq(token, expected) {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Unauthorized." })),
        )
            .into_response())
    }
}

pub fn router(state: Arc<BrokerState>) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat_completions))
        .with_state(state)
}

async fn health() -> Json<Value> {
    Json(json!({ "ok": true, "service": "bluemoon-broker" }))
}

async fn models(State(s): State<Arc<BrokerState>>, headers: HeaderMap) -> Response {
    if let Err(deny) = check_auth(&headers, &s.token) {
        return deny;
    }
    let mut ids: Vec<&str> = s.aliases.keys().map(String::as_str).collect();
    ids.sort_unstable();
    let data: Vec<Value> = ids
        .into_iter()
        .map(|id| json!({ "id": id, "object": "model" }))
        .collect();
    Json(json!({ "object": "list", "data": data })).into_response()
}

async fn chat_completions(
    State(s): State<Arc<BrokerState>>,
    headers: HeaderMap,
    Json(mut body): Json<Value>,
) -> Response {
    if let Err(deny) = check_auth(&headers, &s.token) {
        return deny;
    }
    let alias = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let task_id = headers
        .get("x-bluemoon-task")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("default")
        .to_string();
    let Some(target) = s.aliases.get(&alias).cloned() else {
        s.record_audit(&task_id, &alias, 404, 0.0, "unknown alias");
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Unknown model alias." })),
        )
            .into_response();
    };
    {
        let mut spend = s.spend_by_task.lock();
        // All tasks share the limit. The caller chooses the task name.
        let used: f64 = spend.values().sum();
        if s.max_usd_per_task > 0.0 && used + target.est_usd_per_call > s.max_usd_per_task {
            drop(spend);
            s.record_audit(&task_id, &alias, 429, 0.0, "task budget reached");
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "Task USD budget limit reached." })),
            )
                .into_response();
        }
        *spend.entry(task_id.clone()).or_insert(0.0) += target.est_usd_per_call;
    }

    // Rewrite model alias to real upstream model name and attach secret key
    // solely inside the broker.
    if let Some(obj) = body.as_object_mut() {
        obj.insert("model".into(), Value::String(target.model.clone()));
    }
    let key = s.keys.get(&target.provider).cloned().unwrap_or_default();
    let url = format!("{}/chat/completions", target.base_url.trim_end_matches('/'));
    let client = reqwest::Client::new();
    let mut req = client.post(&url).json(&body);
    if !key.is_empty() {
        req = req.bearer_auth(&key);
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            let code = StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let text = resp.text().await.unwrap_or_default();
            let safe_text = if !key.is_empty() {
                text.replace(&key, "[redacted]")
            } else {
                text
            };
            s.record_audit(
                &task_id,
                &alias,
                code.as_u16(),
                target.est_usd_per_call,
                "forwarded",
            );
            (
                code,
                [(header::CONTENT_TYPE, "application/json")],
                safe_text,
            )
                .into_response()
        }
        Err(e) => {
            let safe = redact(&e.to_string());
            s.record_audit(&task_id, &alias, 502, target.est_usd_per_call, &safe);
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "Upstream provider did not answer." })),
            )
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[test]
    fn validates_loopback_and_constant_time_token() {
        assert!(is_loopback_bind("127.0.0.1:8090"));
        assert!(is_loopback_bind("localhost:8090"));
        assert!(is_loopback_bind("[::1]:8090"));
        assert!(!is_loopback_bind("0.0.0.0:8090"));
        assert!(!is_loopback_bind("192.168.1.2:8090"));
        assert!(ct_eq("abc123", "abc123"));
        assert!(!ct_eq("abc123", "abc124"));
        assert!(!ct_eq("abc", "abcd"));
    }

    #[tokio::test]
    async fn enforces_auth_budget_and_redacts_keys() {
        let mut keys = HashMap::new();
        keys.insert("default".into(), "sk-super-secret-value".into());
        let aliases = BrokerState::default_aliases("mock", "http://127.0.0.1:9");
        let state = Arc::new(BrokerState::new("tok-1", 0.001, aliases, keys));
        let app = router(state.clone());

        // Missing token -> 401
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v1/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Authorized models call returns aliases only, never keys
        let ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v1/models")
                    .header("authorization", "Bearer tok-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(ok.into_body(), 4096).await.unwrap();
        let body = String::from_utf8_lossy(&bytes);
        assert!(body.contains("bluemoon/fast"));
        assert!(!body.contains("sk-super-secret-value"));

        // Budget exceeded on 3rd call (0.0005 * 3 > 0.001)
        let call = |task: &'static str| {
            let a = app.clone();
            async move {
                a.oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/chat/completions")
                        .header("authorization", "Bearer tok-1")
                        .header("x-bluemoon-task", task)
                        .header("content-type", "application/json")
                        .body(Body::from(r#"{"model":"bluemoon/fast","messages":[]}"#))
                        .unwrap(),
                )
                .await
                .unwrap()
            }
        };
        let _ = call("t0").await;
        let _ = call("t1").await;
        let over = call("t1").await;
        assert_eq!(over.status(), StatusCode::TOO_MANY_REQUESTS);
        let renamed = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/chat/completions")
                    .header("authorization", "Bearer tok-1")
                    .header("x-bluemoon-task", "a-new-name")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"bluemoon/fast","messages":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(renamed.status(), StatusCode::TOO_MANY_REQUESTS);
        // A task keeps its own amount, not the total.
        assert!((state.task_spend("t1") - 0.0005).abs() < 1e-9);
        let audit_json = serde_json::to_string(&state.audit_log()).unwrap();
        assert!(!audit_json.contains("sk-super-secret-value"));
    }
}
