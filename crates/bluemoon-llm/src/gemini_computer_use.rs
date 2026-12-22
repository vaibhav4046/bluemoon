//! Google Gemini Computer Use provider (`streamGenerateContent` SSE).
//!
//! Calls a Gemini computer-use model with the native `computerUse` tool enabled
//! for `ENVIRONMENT_DESKTOP`, maps its 0-999 normalized grid coordinates into
//! screenshot pixel space, enforces Gemini safety decisions fail-closed, and
//! emits Blue Moon DSL command lines.

use crate::gemini;
use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError};
use futures_util::stream;
use serde_json::{json, Value};
use tokio::sync::mpsc;

pub const GRID_SIZE: f64 = 1000.0;
pub const DEFAULT_SCROLL_MAGNITUDE: f64 = 300.0;
pub const MAX_TYPE_CHARS: usize = 400;

/// Encode text as a safe single-line double-quoted Blue Moon DSL argument.
pub fn quote_arg(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let escaped = normalized
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t");
    format!("\"{escaped}\"")
}

pub fn format_say(text: &str) -> String {
    let cleaned: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "say {}",
        quote_arg(if cleaned.is_empty() {
            "action noted"
        } else {
            &cleaned
        })
    )
}

/// Map a normalized 0..999 coordinate to `[0, size - 1]` screenshot pixels.
pub fn denormalize_coord(value: f64, size: u32) -> Result<i32, String> {
    if size == 0 {
        return Err("screenshot dimension must be positive".into());
    }
    if !value.is_finite() {
        return Err(format!("invalid coordinate: {value}"));
    }
    let clamped = value.clamp(0.0, GRID_SIZE - 1.0);
    let px = ((clamped / GRID_SIZE) * f64::from(size)) as i32;
    Ok(px.clamp(0, size as i32 - 1))
}

pub fn denormalize_magnitude(value: f64, axis_size: u32) -> Result<i32, String> {
    if axis_size == 0 {
        return Err("axis dimension must be positive".into());
    }
    if !value.is_finite() {
        return Err(format!("invalid scroll magnitude: {value}"));
    }
    let clamped = value.abs().clamp(0.0, GRID_SIZE);
    Ok((((clamped / GRID_SIZE) * f64::from(axis_size)).round() as i32).max(1))
}

/// Normalize Gemini X11/Playwright/W3C key names into Blue Moon canonical keys.
pub fn normalize_gemini_key(raw: &str) -> Option<String> {
    if raw == " " {
        return Some("space".into());
    }
    let tok = raw.trim().to_ascii_lowercase();
    if tok.is_empty() {
        return None;
    }
    let mapped = match tok.as_str() {
        "control_l" | "ctrl_l" | "control" => "ctrl",
        "control_r" | "ctrl_r" => "rightctrl",
        "shift_l" => "shift",
        "shift_r" => "rightshift",
        "alt_l" | "option_l" | "option" => "alt",
        "alt_r" | "option_r" => "rightalt",
        "super_l" | "meta_l" | "command_l" | "cmd" => "win",
        "super_r" | "meta_r" | "command_r" => "rightwin",
        "caps_lock" => "capslock",
        "arrow_left" => "left",
        "arrow_right" => "right",
        "arrow_up" => "up",
        "arrow_down" => "down",
        "kp_enter" | "linefeed" | "enter" => "return",
        "prior" => "pageup",
        "next" => "pagedown",
        // X11/Playwright `Delete` is forward delete; `BackSpace` is Windows backspace.
        "delete" => "del",
        "backspace" => "backspace",
        "escape" => "esc",
        other => other,
    };
    Some(mapped.to_string())
}

fn extract_xy(args: &Value, width: u32, height: u32, xk: &str, yk: &str) -> Option<(i32, i32)> {
    let x = args.get(xk)?.as_f64()?;
    let y = args.get(yk)?.as_f64()?;
    let px = denormalize_coord(x, width).ok()?;
    let py = denormalize_coord(y, height).ok()?;
    Some((px, py))
}

/// Convert one Gemini `computerUse` function call into Blue Moon DSL lines.
pub fn action_to_lines(
    name: &str,
    args: &Value,
    width: u32,
    height: u32,
    require_confirmation_blocks: bool,
) -> Vec<String> {
    let action = name.trim().to_ascii_lowercase();
    if let Some(safety) = args.get("safety_decision").and_then(Value::as_object) {
        let dec = safety
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let exp = safety
            .get("explanation")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if dec == "blocked" {
            let msg = if exp.is_empty() {
                format!("Blocked action {action}")
            } else {
                format!("Blocked action {action}: {exp}")
            };
            return vec![format_say(&msg)];
        }
        if dec == "require_confirmation" && require_confirmation_blocks {
            let msg = if exp.is_empty() {
                format!("Confirmation required for {action}")
            } else {
                format!("Confirmation required for {action}: {exp}")
            };
            return vec![format_say(&msg)];
        }
    }

    match action.as_str() {
        "click" | "click_at" => match extract_xy(args, width, height, "x", "y") {
            Some((x, y)) => vec![format!("click {x} {y}")],
            None => vec![format_say(&format!(
                "Unsupported Gemini action {action}: missing x/y"
            ))],
        },
        "double_click" => match extract_xy(args, width, height, "x", "y") {
            Some((x, y)) => vec![format!("double {x} {y}")],
            None => vec![format_say(&format!(
                "Unsupported Gemini action {action}: missing x/y"
            ))],
        },
        "triple_click" => match extract_xy(args, width, height, "x", "y") {
            Some((x, y)) => vec![format!("click {x} {y} left x3")],
            None => vec![format_say(&format!(
                "Unsupported Gemini action {action}: missing x/y"
            ))],
        },
        "right_click" => match extract_xy(args, width, height, "x", "y") {
            Some((x, y)) => vec![format!("click {x} {y} right")],
            None => vec![format_say(&format!(
                "Unsupported Gemini action {action}: missing x/y"
            ))],
        },
        "middle_click" => match extract_xy(args, width, height, "x", "y") {
            Some((x, y)) => vec![format!("click {x} {y} middle")],
            None => vec![format_say(&format!(
                "Unsupported Gemini action {action}: missing x/y"
            ))],
        },
        "move" | "hover_at" => match extract_xy(args, width, height, "x", "y") {
            Some((x, y)) => vec![format!("move {x} {y}")],
            None => vec![format_say(&format!(
                "Unsupported Gemini action {action}: missing x/y"
            ))],
        },
        "drag_and_drop" => {
            let start = extract_xy(args, width, height, "start_x", "start_y")
                .or_else(|| extract_xy(args, width, height, "x", "y"));
            let end = extract_xy(args, width, height, "end_x", "end_y")
                .or_else(|| extract_xy(args, width, height, "destination_x", "destination_y"));
            match (start, end) {
                (Some((sx, sy)), Some((ex, ey))) => vec![format!("drag {sx} {sy} {ex} {ey}")],
                _ => vec![format_say(
                    "Unsupported Gemini action drag_and_drop: missing coordinates",
                )],
            }
        }
        "scroll" | "scroll_at" | "scroll_document" => {
            let (x, y) = extract_xy(args, width, height, "x", "y").unwrap_or((
                denormalize_coord(500.0, width).unwrap_or(0),
                denormalize_coord(500.0, height).unwrap_or(0),
            ));
            let dir = args
                .get("direction")
                .and_then(Value::as_str)
                .unwrap_or("down")
                .trim()
                .to_ascii_lowercase();
            let mag = args
                .get("magnitude_in_pixels")
                .or_else(|| args.get("magnitude"))
                .and_then(Value::as_f64)
                .unwrap_or(DEFAULT_SCROLL_MAGNITUDE);
            let (dx, dy) = match dir.as_str() {
                "down" => (0, denormalize_magnitude(mag, height).unwrap_or(120)),
                "up" => (0, -denormalize_magnitude(mag, height).unwrap_or(120)),
                "right" => (denormalize_magnitude(mag, width).unwrap_or(120), 0),
                "left" => (-denormalize_magnitude(mag, width).unwrap_or(120), 0),
                other => return vec![format_say(&format!("Unsupported scroll direction {other}"))],
            };
            vec![format!("scroll {x} {y} {dx} {dy}")]
        }
        "type" | "type_text_at" => {
            let mut out = Vec::new();
            if args.get("x").is_some() && args.get("y").is_some() {
                match extract_xy(args, width, height, "x", "y") {
                    Some((x, y)) => out.push(format!("click {x} {y}")),
                    None => return vec![format_say("Unsupported Gemini action type: invalid x/y")],
                }
            }
            if args.get("clear_before_typing").and_then(Value::as_bool) == Some(true) {
                out.push("press ctrl+a".into());
                out.push("press backspace".into());
            }
            if let Some(text) = args.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    let chars: Vec<char> = text.chars().collect();
                    for chunk in chars.chunks(MAX_TYPE_CHARS) {
                        let s: String = chunk.iter().collect();
                        out.push(format!("type {}", quote_arg(&s)));
                    }
                }
            }
            if args.get("press_enter").and_then(Value::as_bool) == Some(true) {
                out.push("press return".into());
            }
            if out.is_empty() {
                vec![format_say("Unsupported Gemini action type: empty text")]
            } else {
                out
            }
        }
        "press_key" => match args
            .get("key")
            .and_then(Value::as_str)
            .and_then(normalize_gemini_key)
        {
            Some(k) => vec![format!("press {k}")],
            None => vec![format_say(
                "Unsupported Gemini action press_key: unknown key",
            )],
        },
        "hotkey" | "key_combination" => {
            let parts: Vec<String> = match args.get("keys") {
                Some(Value::String(s)) => s
                    .split('+')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
                    .collect(),
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
                _ => Vec::new(),
            };
            if parts.is_empty() {
                return vec![format_say("Unsupported Gemini hotkey: missing keys")];
            }
            let mut norm = Vec::with_capacity(parts.len());
            for p in &parts {
                match normalize_gemini_key(p) {
                    Some(k) => norm.push(k),
                    None => return vec![format_say(&format!("Unsupported Gemini key {p}"))],
                }
            }
            vec![format!("press {}", norm.join("+"))]
        }
        "key_down" => match args
            .get("key")
            .and_then(Value::as_str)
            .and_then(normalize_gemini_key)
        {
            Some(k) => vec![format!("hold {k}")],
            None => vec![format_say(
                "Unsupported Gemini action key_down: unknown key",
            )],
        },
        "key_up" => match args
            .get("key")
            .and_then(Value::as_str)
            .and_then(normalize_gemini_key)
        {
            Some(k) => vec![format!("release {k}")],
            None => vec![format_say("Unsupported Gemini action key_up: unknown key")],
        },
        "wait_5_seconds" => vec!["wait 5000".into()],
        other => vec![format_say(&format!("Unsupported Gemini action {other}"))],
    }
}

/// Build the Gemini `computerUse` request body.
pub fn generate_body(req: &ChatRequest) -> Value {
    let mut body = gemini::generate_body(req);
    body["tools"] = json!([{
        "computerUse": {
            "environment": "ENVIRONMENT_DESKTOP"
        }
    }]);
    body
}

/// Extract DSL command lines from a streamed Gemini Computer Use SSE payload.
pub fn extract_lines(data: &str, width: u32, height: u32) -> Option<String> {
    let v: Value = serde_json::from_str(data).ok()?;
    let parts = v["candidates"][0]["content"]["parts"].as_array()?;
    let mut lines = Vec::new();
    for part in parts {
        if part["thought"] == true {
            continue;
        }
        if let Some(fc) = part.get("functionCall") {
            if let Some(name) = fc.get("name").and_then(Value::as_str) {
                let args = fc.get("args").unwrap_or(&Value::Null);
                lines.extend(action_to_lines(name, args, width, height, true));
            }
        } else if let Some(text) = part.get("text").and_then(Value::as_str) {
            if !text.trim().is_empty() {
                lines.push(text.to_string());
            }
        }
    }
    if lines.is_empty() {
        None
    } else {
        let mut out = lines.join("\n");
        if !out.ends_with('\n') {
            out.push('\n');
        }
        Some(out)
    }
}

fn frame_dimensions(req: &ChatRequest) -> (u32, u32) {
    if let Some(img) = req.images.first() {
        let mut dec = jpeg_decoder::Decoder::new(std::io::Cursor::new(&img.jpeg));
        if dec.read_info().is_ok() {
            if let Some(info) = dec.info() {
                return (u32::from(info.width), u32::from(info.height));
            }
        }
    }
    (1280, 720)
}

/// Google Gemini Computer Use provider.
pub struct GeminiComputerUse {
    name: String,
    base_url: String,
    key: Option<String>,
    client: reqwest::Client,
    timeout_s: u64,
}

impl GeminiComputerUse {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        key: Option<String>,
        timeout_s: u64,
    ) -> Self {
        Self {
            name: name.into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            key,
            client: reqwest::Client::new(),
            timeout_s,
        }
    }
}

impl ModelProvider for GeminiComputerUse {
    fn name(&self) -> &str {
        &self.name
    }

    fn stream<'a>(&'a self, request: ChatRequest) -> ItemStream<'a, Result<String, ProviderError>> {
        let (tx, rx) = mpsc::channel::<Result<String, ProviderError>>(64);
        let model = self
            .name
            .split_once(':')
            .map(|(_, m)| m.to_string())
            .unwrap_or_default();
        let url = format!(
            "{}/models/{}:streamGenerateContent?alt=sse",
            self.base_url, model
        );
        let (width, height) = frame_dimensions(&request);
        let key = self.key.clone();
        let client = self.client.clone();
        let timeout_s = self.timeout_s;
        let body = generate_body(&request);
        tokio::spawn(async move {
            let mut req = client
                .post(&url)
                .json(&body)
                .timeout(std::time::Duration::from_secs(timeout_s.max(1)));
            if let Some(k) = key {
                req = req.header("x-goog-api-key", k);
            }
            let (raw_tx, mut raw_rx) = mpsc::channel::<Result<String, ProviderError>>(64);
            // Pass full JSON payloads through `Some(s.to_string())` and parse with frame size.
            let stream_task = tokio::spawn(crate::http::http_stream(req, raw_tx, |s| {
                Some(s.to_string())
            }));
            while let Some(item) = raw_rx.recv().await {
                match item {
                    Ok(raw) => {
                        if let Some(out) = extract_lines(&raw, width, height) {
                            if tx.send(Ok(out)).await.is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        return;
                    }
                }
            }
            let _ = stream_task.await;
        });
        Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denormalize_clamps_to_frame_bounds() {
        assert_eq!(denormalize_coord(0.0, 1280).unwrap(), 0);
        assert_eq!(denormalize_coord(500.0, 1000).unwrap(), 500);
        assert_eq!(denormalize_coord(1000.0, 1000).unwrap(), 999);
        assert!(denormalize_coord(f64::NAN, 1000).is_err());
    }

    #[test]
    fn action_mapping_covers_mouse_type_keys_and_safety() {
        assert_eq!(
            action_to_lines("click_at", &json!({"x": 500, "y": 250}), 1000, 800, true),
            vec!["click 500 200"]
        );
        assert_eq!(
            action_to_lines(
                "type_text_at",
                &json!({"x": 100, "y": 100, "clear_before_typing": true, "text": "hello", "press_enter": true}),
                1000,
                1000,
                true
            ),
            vec![
                "click 100 100",
                "press ctrl+a",
                "press backspace",
                "type \"hello\"",
                "press return",
            ]
        );
        assert_eq!(
            action_to_lines(
                "key_combination",
                &json!({"keys": ["Control_L", "Delete"]}),
                1000,
                1000,
                true
            ),
            vec!["press ctrl+del"]
        );
        let blocked = action_to_lines(
            "click_at",
            &json!({"x": 10, "y": 10, "safety_decision": {"decision": "blocked", "explanation": "phishing"}}),
            1000,
            1000,
            true,
        );
        assert!(blocked[0].starts_with("say \"Blocked action click_at"));
    }

    #[test]
    fn extract_lines_decodes_function_calls() {
        let payload = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        {"thought": true, "text": "hmm"},
                        {"functionCall": {"name": "click_at", "args": {"x": 250, "y": 500}}}
                    ]
                }
            }]
        })
        .to_string();
        assert_eq!(
            extract_lines(&payload, 800, 600).unwrap(),
            "click 200 300\n"
        );
    }
}
