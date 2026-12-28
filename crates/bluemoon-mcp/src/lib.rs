//! The MCP surface: JSON-RPC 2.0 messages in, tool results out.
//!
//! Blue Moon exposes itself to other agents (Claude Code, Codex, Cursor) as an
//! MCP server. The protocol plumbing is here; the desktop power behind the
//! tools is a [`DesktopControl`] trait implemented by the binary that owns
//! capture, UIA, input and the brain.

use serde_json::{json, Value};
use std::sync::Arc;
use thiserror::Error;

pub mod accounts;
pub mod dashboard;
pub mod http;
pub mod stdio;

/// The MCP protocol version Blue Moon speaks.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
/// Name reported in `initialize`.
pub const SERVER_NAME: &str = "bluemoon";

#[derive(Debug, Error)]
pub enum McpError {
    #[error("I/O: {0}")]
    Io(String),
    #[error("bad JSON: {0}")]
    Json(String),
    #[error("desktop control failed: {0}")]
    Control(String),
}

/// One observation of the desktop.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Observation {
    /// Base64 JPEG of the newest frame, if any.
    pub jpeg_b64: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub label: String,
    pub mode: String,
    pub elements: Vec<String>,
}

/// State of a background task.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TaskState {
    pub id: u64,
    pub status: String,
    pub summary: String,
}

/// A bounded yes/no/choice/score question, same shape as the decider's.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct DecisionQuestion {
    pub name: String,
    /// `predicate`, `choice` or `score`.
    #[serde(default)]
    pub kind: Option<String>,
    pub instructions: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub levels: Option<u32>,
}

/// The answer to one question.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DecisionAnswer {
    pub name: String,
    pub probability: Option<f64>,
    pub choice: Option<String>,
    pub score: Option<f64>,
}

/// What the tools may do to the desktop. Implemented by the binary.
pub trait DesktopControl: Send + Sync {
    fn observe(&self) -> Result<Observation, String>;
    /// The controls of the window in front, without a picture of the screen.
    fn controls(&self) -> Result<Vec<String>, String> {
        Ok(self.observe()?.elements)
    }
    /// Command lines whose positions are pixels of the picture that `observe`
    /// gave last.
    fn act_on_picture(&self, lines: &[String]) -> Result<Vec<String>, String> {
        self.act(lines)
    }
    fn run_task(
        &self,
        text: &str,
        mode: Option<String>,
        provider: Option<String>,
    ) -> Result<u64, String>;
    fn task_status(&self, id: u64) -> Result<TaskState, String>;
    fn tasks(&self) -> Result<Vec<TaskState>, String>;
    fn act(&self, lines: &[String]) -> Result<Vec<String>, String>;
    fn stop(&self) -> Result<(), String>;
    fn set_mode(&self, mode: &str) -> Result<String, String>;
    fn current_mode_str(&self) -> String {
        self.observe()
            .map(|o| o.mode)
            .unwrap_or_else(|_| "dry-run".into())
    }
    fn start_live(&self, _prompt: Option<&str>, _mode: Option<String>) -> Result<String, String> {
        Err("live mode is not available in this host".into())
    }
    fn stop_live(&self) -> Result<(), String> {
        Ok(())
    }
    fn live_active(&self) -> bool {
        false
    }
    fn steer(&self, _message: &str) -> Result<String, String> {
        Err("no active task or live session to steer".into())
    }
    fn private_app(&self) -> Option<String> {
        None
    }
    fn chat_history(&self) -> Vec<serde_json::Value> {
        Vec::new()
    }
    fn clear_chat(&self) {}
    /// Voice dictation: "off", "handsfree" or "hold".
    fn dictation(&self) -> String {
        "off".into()
    }
    fn set_dictation(self: Arc<Self>, _mode: &str) -> Result<String, String> {
        Err("dictation is not available in this host".into())
    }
    fn set_private_app(&self, _app: Option<String>) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn running_apps(&self) -> Vec<String> {
        Vec::new()
    }
    fn current_planner(&self) -> Option<String> {
        None
    }
    fn set_planner(&self, _spec: &str) -> Result<String, String> {
        Err("planner switching is not available in this host".into())
    }
    fn subscribe_events(&self) -> Option<tokio::sync::broadcast::Receiver<Value>> {
        None
    }
    fn decide(&self, questions: &[DecisionQuestion]) -> Result<Vec<DecisionAnswer>, String>;
    fn diagnose(&self) -> Result<Value, String> {
        Err("diagnostics are not available in this host".into())
    }
    fn replay(&self, _run_id: Option<&str>) -> Result<Value, String> {
        Err("replay is not available in this host".into())
    }
    fn point(&self, _instruction: &str) -> Result<String, String> {
        Err("pointer lane is not available in this host".into())
    }
    fn cdp(&self, _action: &str, _args: &Value) -> Result<Value, String> {
        Err("CDP is disabled; set [browser] cdp_enabled = true".into())
    }
}

/// All tool definitions, in MCP `tools/list` shape.
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "bluemoon_observe",
                        "description": "Look at the desktop: the newest screen frame (base64 JPEG), its size, the current mode and the accessibility elements of the window in front. With picture false: only the elements, and much faster.",
            "inputSchema": { "type": "object", "properties": { "picture": { "type": "boolean" } }, "additionalProperties": false }
        },
        {
            "name": "bluemoon_run_task",
            "description": "Start a task on the Windows desktop in the background and return its id. Poll with bluemoon_task_status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "What to do, in plain words." },
                    "mode": { "type": "string", "enum": ["dry-run", "background", "drive", "guide"], "description": "How the agent may act (default dry-run)." },
                    "provider": { "type": "string", "description": "Optional provider:model override for this task." }
                },
                "required": ["text"],
                "additionalProperties": false
            }
        },
        {
            "name": "bluemoon_task_status",
            "description": "Follow one task started with bluemoon_run_task.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer", "minimum": 1 } },
                "required": ["id"],
                "additionalProperties": false
            }
        },
        {
            "name": "bluemoon_tasks",
            "description": "List the tasks this session knows about.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "bluemoon_act",
            "description": "Run command lines in order through the safety gate in the current mode (dry-run by default). Lines use screenshot-pixel coordinates: click 100 200, type \"hi\", press ctrl+s, scroll 10 20 0 -3.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 12 }
                },
                "required": ["lines"],
                "additionalProperties": false
            }
        },
        {
            "name": "bluemoon_decide",
            "description": "Pick one option (kind choice) or rate the risk (kind score) for a question, with offline rules. It does not look at the screen and it does not answer yes or no: use bluemoon_observe for that.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "kind": { "type": "string", "enum": ["choice", "score"] },
                                "instructions": { "type": "string" },
                                "options": { "type": "array", "items": { "type": "string" } },
                                "levels": { "type": "integer", "minimum": 2, "maximum": 10 }
                            },
                            "required": ["name", "instructions"]
                        }
                    }
                },
                "required": ["questions"],
                "additionalProperties": false
            }
        },
        {
            "name": "bluemoon_stop",
            "description": "Stop the current task and cancel pending commands.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "bluemoon_set_mode",
            "description": "Switch mode while idle: dry-run, background, drive or guide.",
            "inputSchema": {
                "type": "object",
                "properties": { "mode": { "type": "string", "enum": ["dry-run", "background", "drive", "guide"] } },
                "required": ["mode"],
                "additionalProperties": false
            }
        },
        {
            "name": "bluemoon_point",
            "description": "Ask the pointer lane to locate a visual target by short description.",
            "inputSchema": {
                "type": "object",
                "properties": { "instruction": { "type": "string" } },
                "required": ["instruction"],
                "additionalProperties": false
            }
        },
        {
            "name": "bluemoon_diagnose",
            "description": "Return sanitized readiness and diagnostic JSON (no secrets or dictated text).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "bluemoon_replay",
            "description": "Return the 6-clock summary for a run id (read-only).",
            "inputSchema": {
                "type": "object",
                "properties": { "run_id": { "type": "string" } },
                "additionalProperties": false
            }
        },
        {
            "name": "bluemoon_cdp",
            "description": "Opt-in loopback Browser CDP fast lane (targets, snapshot, navigate, scroll, extract_text) when [browser] cdp_enabled = true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["targets", "snapshot", "navigate", "scroll", "extract_text"] },
                    "url": { "type": "string" },
                    "dy": { "type": "integer" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }
    ])
}

/// The JSON-RPC dispatcher: one request in, one response out (or none for
/// notifications).
pub struct Mcp {
    control: Arc<dyn DesktopControl>,
}

impl Mcp {
    pub fn new(control: Arc<dyn DesktopControl>) -> Self {
        Self { control }
    }

    /// Handle one raw JSON-RPC message.
    pub fn handle_message(&self, raw: &str) -> Option<Value> {
        let msg: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                return Some(error_response(
                    Value::Null,
                    -32700,
                    &format!("parse error: {e}"),
                ))
            }
        };
        self.handle(&msg)
    }

    /// Handle one parsed JSON-RPC message.
    pub fn handle(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // Notifications (no id) get no reply.
        let is_notification = id.is_none();
        if is_notification {
            return None;
        }
        let id = id.unwrap_or(Value::Null);
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => Some(ok_response(
                id,
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") }
                }),
            )),
            "ping" => Some(ok_response(id, json!({}))),
            "tools/list" => Some(ok_response(id, json!({ "tools": tool_definitions() }))),
            "tools/call" => Some(self.call_tool(id, &params)),
            other => Some(error_response(
                id,
                -32601,
                &format!("method not found: {other}"),
            )),
        }
    }

    fn call_tool(&self, id: Value, params: &Value) -> Value {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let content = if name == "bluemoon_observe" && args["picture"] == false {
            self.control.controls().map(|elements| {
                let text = json!({ "elements": elements }).to_string();
                json!([{ "type": "text", "text": text }])
            })
        } else if name == "bluemoon_observe" {
            self.seen()
        } else {
            self.dispatch_tool(name, &args)
                .map(|text| json!([{ "type": "text", "text": text }]))
        };
        match content {
            Ok(content) => ok_response(id, json!({ "content": content, "isError": false })),
            Err(e) => ok_response(
                id,
                json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
            ),
        }
    }

    /// The screen: the picture as a picture, so the client can see it, and the
    /// rest as text.
    fn seen(&self) -> Result<Value, String> {
        let mut observation = self.control.observe()?;
        let picture = observation.jpeg_b64.take();
        let text = serde_json::to_string_pretty(&observation).unwrap_or_default();
        let mut content = vec![json!({ "type": "text", "text": text })];
        if let Some(data) = picture {
            content.push(json!({ "type": "image", "data": data, "mimeType": "image/jpeg" }));
        }
        Ok(Value::Array(content))
    }

    fn dispatch_tool(&self, name: &str, args: &Value) -> Result<String, String> {
        let c = &self.control;
        match name {
            "bluemoon_run_task" => {
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or("missing text")?;
                let mode = args.get("mode").and_then(Value::as_str).map(str::to_string);
                let provider = args
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let id = c.run_task(text, mode, provider)?;
                Ok(format!("started task {id}"))
            }
            "bluemoon_task_status" => {
                let id = args.get("id").and_then(Value::as_u64).ok_or("missing id")?;
                let state = c.task_status(id)?;
                Ok(serde_json::to_string_pretty(&state).unwrap_or_default())
            }
            "bluemoon_tasks" => {
                let tasks = c.tasks()?;
                Ok(serde_json::to_string_pretty(&tasks).unwrap_or_default())
            }
            "bluemoon_act" => {
                let lines: Vec<String> = args
                    .get("lines")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if lines.is_empty() || lines.len() > 12 {
                    return Err("lines must have 1..12 entries".into());
                }
                let results = c.act_on_picture(&lines)?;
                Ok(results.join("\n"))
            }
            "bluemoon_decide" => {
                let questions: Vec<DecisionQuestion> = args
                    .get("questions")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("bad questions: {e}"))?
                    .unwrap_or_default();
                let answers = c.decide(&questions)?;
                Ok(serde_json::to_string_pretty(&answers).unwrap_or_default())
            }
            "bluemoon_stop" => {
                c.stop()?;
                Ok("stopped".into())
            }
            "bluemoon_set_mode" => {
                let mode = args
                    .get("mode")
                    .and_then(Value::as_str)
                    .ok_or("missing mode")?;
                Ok(c.set_mode(mode)?)
            }
            "bluemoon_point" => {
                let instruction = args
                    .get("instruction")
                    .and_then(Value::as_str)
                    .ok_or("missing instruction")?;
                c.point(instruction)
            }
            "bluemoon_diagnose" => {
                let report = c.diagnose()?;
                Ok(serde_json::to_string_pretty(&report).unwrap_or_default())
            }
            "bluemoon_replay" => {
                let run_id = args.get("run_id").and_then(Value::as_str);
                let report = c.replay(run_id)?;
                Ok(serde_json::to_string_pretty(&report).unwrap_or_default())
            }
            "bluemoon_cdp" => {
                let action = args
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or("missing action")?;
                let out = c.cdp(action, args)?;
                Ok(serde_json::to_string_pretty(&out).unwrap_or_default())
            }
            other => Err(format!("unknown tool {other}")),
        }
    }
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use parking_lot::Mutex;

    /// A desktop that records calls and answers with fixed values.
    #[derive(Default)]
    pub struct FakeDesktop {
        pub acted: Mutex<Vec<Vec<String>>>,
        pub mode: Mutex<String>,
        pub stopped: Mutex<bool>,
    }

    impl DesktopControl for FakeDesktop {
        fn observe(&self) -> Result<Observation, String> {
            Ok(Observation {
                jpeg_b64: Some("aGk=".into()),
                width: Some(640),
                height: Some(360),
                label: "Idle".into(),
                mode: self.mode.lock().clone(),
                elements: vec!["#1 Button \"Save\" @10,10".into()],
            })
        }
        fn run_task(
            &self,
            _text: &str,
            _mode: Option<String>,
            _provider: Option<String>,
        ) -> Result<u64, String> {
            Ok(7)
        }
        fn task_status(&self, id: u64) -> Result<TaskState, String> {
            Ok(TaskState {
                id,
                status: "done".into(),
                summary: "finished".into(),
            })
        }
        fn tasks(&self) -> Result<Vec<TaskState>, String> {
            Ok(vec![TaskState {
                id: 7,
                status: "done".into(),
                summary: "finished".into(),
            }])
        }
        fn act(&self, lines: &[String]) -> Result<Vec<String>, String> {
            self.acted.lock().push(lines.to_vec());
            Ok(lines.iter().map(|l| format!("{l} -> dry-run")).collect())
        }
        fn stop(&self) -> Result<(), String> {
            *self.stopped.lock() = true;
            Ok(())
        }
        fn set_mode(&self, mode: &str) -> Result<String, String> {
            *self.mode.lock() = mode.to_string();
            Ok(format!("mode is now {mode}"))
        }
        fn decide(&self, questions: &[DecisionQuestion]) -> Result<Vec<DecisionAnswer>, String> {
            Ok(questions
                .iter()
                .map(|q| DecisionAnswer {
                    name: q.name.clone(),
                    probability: Some(0.9),
                    choice: None,
                    score: None,
                })
                .collect())
        }
    }

    fn server() -> (Mcp, Arc<FakeDesktop>) {
        let desktop = Arc::new(FakeDesktop::default());
        (Mcp::new(desktop.clone()), desktop)
    }

    #[test]
    fn initialize_reports_the_server() {
        let (mcp, _) = server();
        let req = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let resp = mcp.handle(&req).unwrap();
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["serverInfo"]["name"], "bluemoon");
        assert_eq!(resp["result"]["protocolVersion"], PROTOCOL_VERSION);
    }

    #[test]
    fn notifications_get_no_reply() {
        let (mcp, _) = server();
        let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        assert!(mcp.handle(&note).is_none());
    }

    #[test]
    fn tools_list_includes_every_tool() {
        let (mcp, _) = server();
        let resp = mcp
            .handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
            .unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for want in [
            "bluemoon_observe",
            "bluemoon_run_task",
            "bluemoon_act",
            "bluemoon_stop",
            "bluemoon_set_mode",
        ] {
            assert!(names.contains(&want), "missing {want}");
        }
    }

    #[test]
    fn observe_without_a_picture_gives_only_the_controls() {
        let (mcp, _) = server();
        let resp = mcp
            .handle(&json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"bluemoon_observe","arguments":{"picture":false}}}))
            .unwrap();
        let content = resp["result"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 1);
        assert!(content[0]["text"].as_str().unwrap().contains("Save"));
    }

    #[test]
    fn observe_gives_a_picture_that_the_client_can_see() {
        let (mcp, _) = server();
        let resp = mcp
            .handle(&json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"bluemoon_observe","arguments":{}}}))
            .unwrap();
        let content = &resp["result"]["content"];
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["data"], "aGk=");
        assert!(!content[0]["text"].as_str().unwrap().contains("aGk="));
    }

    #[test]
    fn act_tool_reaches_the_desktop() {
        let (mcp, desktop) = server();
        let req = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"bluemoon_act","arguments":{"lines":["click 1 2"]}}});
        let resp = mcp.handle(&req).unwrap();
        assert_eq!(resp["result"]["isError"], false);
        assert_eq!(desktop.acted.lock().len(), 1);
    }

    #[test]
    fn act_tool_refuses_empty_and_oversized_batches() {
        let (mcp, _) = server();
        for lines in [json!([]), json!(vec!["click 1 1"; 13])] {
            let req = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"bluemoon_act","arguments":{"lines":lines}}});
            let resp = mcp.handle(&req).unwrap();
            assert_eq!(resp["result"]["isError"], true);
        }
    }

    #[test]
    fn set_mode_tool_changes_the_desktop_mode() {
        let (mcp, desktop) = server();
        let req = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"bluemoon_set_mode","arguments":{"mode":"background"}}});
        let resp = mcp.handle(&req).unwrap();
        assert_eq!(resp["result"]["isError"], false);
        assert_eq!(*desktop.mode.lock(), "background");
    }

    #[test]
    fn stop_tool_stops() {
        let (mcp, desktop) = server();
        let req = json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"bluemoon_stop","arguments":{}}});
        let _ = mcp.handle(&req).unwrap();
        assert!(*desktop.stopped.lock());
    }

    #[test]
    fn unknown_method_is_an_error() {
        let (mcp, _) = server();
        let resp = mcp
            .handle(&json!({"jsonrpc":"2.0","id":7,"method":"nope"}))
            .unwrap();
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[test]
    fn bad_json_is_a_parse_error() {
        let (mcp, _) = server();
        let resp = mcp.handle_message("{not json").unwrap();
        assert_eq!(resp["error"]["code"], -32700);
    }

    #[test]
    fn unknown_tool_is_a_tool_error() {
        let (mcp, _) = server();
        let req = json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"nope","arguments":{}}});
        let resp = mcp.handle(&req).unwrap();
        assert_eq!(resp["result"]["isError"], true);
    }
}
