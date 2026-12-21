//! `claude-code:<model>`: use the Claude Code CLI you already signed in to.
//!
//! No API key and no copied token. The CLI runs with no tools, no MCP servers
//! and no customizations, so it only returns text. Every action still goes
//! through the Blue Moon safety gate.

use std::path::PathBuf;
use std::process::Stdio;

use futures_util::stream;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

use crate::provider::{ChatRequest, ItemStream, ModelProvider, ProviderError, Role};

/// The longest wait for the next output line.
const SILENCE_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Find `claude.exe` in trusted install folders only, never the current folder.
pub fn find_claude() -> Option<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let candidates = [
        env("BLUEMOON_CLAUDE_BIN"),
        dirs::home_dir().map(|h| h.join(".local").join("bin").join("claude.exe")),
        env("APPDATA").map(|a| a.join("npm/node_modules/@anthropic-ai/claude-code/bin/claude.exe")),
        env("LOCALAPPDATA").map(|a| a.join("Microsoft/WinGet/Links/claude.exe")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.is_absolute() && p.is_file())
}

/// The one stdin message: all text, then the frames.
fn input_line(request: &ChatRequest) -> String {
    let mut text = String::new();
    for m in &request.messages {
        let label = match m.role {
            Role::System => "Instructions",
            Role::User => "User",
            Role::Assistant => "You replied",
        };
        text.push_str(&format!("{label}:\n{}\n\n", m.content));
    }
    let mut content = vec![json!({"type": "text", "text": text})];
    content.extend(request.images.iter().map(|i| {
        json!({"type": "image", "source": {
            "type": "base64", "media_type": "image/jpeg", "data": i.base64()}})
    }));
    let line = json!({"type": "user", "message": {"role": "user", "content": content}});
    format!("{line}\n")
}

/// One line of CLI output.
#[derive(Debug, PartialEq)]
enum Line {
    Delta(String),
    End,
    Other,
}

/// The text delta or the end mark in one line, or an error that the CLI reports.
fn parse_line(line: &str) -> Result<Line, ProviderError> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Ok(Line::Other);
    };
    if v["type"] == "result" {
        if v["is_error"] == true {
            let message = v["result"].as_str().unwrap_or("Claude Code failed");
            return Err(ProviderError::Protocol(message.to_string()));
        }
        return Ok(Line::End);
    }
    Ok(v["event"]["delta"]["text"]
        .as_str()
        .map_or(Line::Other, |t| Line::Delta(t.to_string())))
}

pub struct ClaudeCode {
    name: String,
    model: String,
    bin: PathBuf,
}

impl ClaudeCode {
    pub fn new(model: &str) -> Result<Self, ProviderError> {
        let bin = find_claude().ok_or_else(|| {
            ProviderError::Protocol(
                "Claude Code is not installed. Install it, then run `claude` one time to sign in."
                    .into(),
            )
        })?;
        Ok(Self {
            name: format!("claude-code:{model}"),
            model: model.to_string(),
            bin,
        })
    }

    async fn spawn(
        &self,
        input: String,
    ) -> std::io::Result<(Child, Lines<BufReader<ChildStdout>>)> {
        let mut command = Command::new(&self.bin);
        command
            .args(["-p", "--model", &self.model])
            .args(["--input-format", "stream-json"])
            .args(["--output-format", "stream-json"])
            .args(["--verbose", "--include-partial-messages"])
            .args([
                "--tools",
                "",
                "--strict-mcp-config",
                "--setting-sources",
                "",
            ])
            .args(["--safe-mode", "--no-session-persistence"])
            .args([
                "--system-prompt",
                "Follow the instructions in the message. Reply with the requested text only.",
            ])
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input.as_bytes()).await?;
        }
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        Ok((child, BufReader::new(stdout).lines()))
    }
}

enum State {
    Start(String),
    Read(Box<(Child, Lines<BufReader<ChildStdout>>)>),
    Done,
}

impl ModelProvider for ClaudeCode {
    fn name(&self) -> &str {
        &self.name
    }

    fn stream<'a>(&'a self, request: ChatRequest) -> ItemStream<'a, Result<String, ProviderError>> {
        let state = State::Start(input_line(&request));
        Box::pin(stream::unfold(state, move |mut state| async move {
            let transport = |e: std::io::Error| ProviderError::Transport(format!("claude: {e}"));
            loop {
                state = match state {
                    State::Start(input) => match self.spawn(input).await {
                        Ok(running) => State::Read(Box::new(running)),
                        Err(e) => return Some((Err(transport(e)), State::Done)),
                    },
                    State::Read(mut running) => {
                        match tokio::time::timeout(SILENCE_LIMIT, running.1.next_line())
                            .await
                            .unwrap_or_else(|_| Err(std::io::Error::other("no reply in 60 s")))
                        {
                            Ok(Some(line)) => match parse_line(&line) {
                                Ok(Line::Delta(text)) => {
                                    return Some((Ok(text), State::Read(running)))
                                }
                                Ok(Line::End) => return None,
                                Ok(Line::Other) => State::Read(running),
                                Err(e) => return Some((Err(e), State::Done)),
                            },
                            // A good run ends with a result line, not with silence.
                            Ok(None) => {
                                let e = std::io::Error::other("the CLI stopped with no result");
                                return Some((Err(transport(e)), State::Done));
                            }
                            Err(e) => return Some((Err(transport(e)), State::Done)),
                        }
                    }
                    State::Done => return None,
                }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{ImageAttachment, Message};

    #[test]
    fn input_carries_text_and_frames() {
        let line = input_line(&ChatRequest {
            messages: vec![Message {
                role: Role::System,
                content: "grammar".into(),
            }],
            images: vec![ImageAttachment::new(vec![0xFF, 0xD8, 0xFF])],
            max_tokens: 10,
        });
        assert_eq!(line.matches('\n').count(), 1);
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["message"]["content"][1]["source"]["data"], "/9j/");
    }

    #[test]
    fn deltas_end_and_errors_are_read() {
        let delta =
            r#"{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"done"}}}"#;
        assert_eq!(parse_line(delta).unwrap(), Line::Delta("done".into()));
        assert_eq!(parse_line("not json").unwrap(), Line::Other);
        assert_eq!(parse_line(r#"{"type":"result"}"#).unwrap(), Line::End);
        assert!(parse_line(r#"{"type":"result","is_error":true,"result":"no login"}"#).is_err());
    }

    /// Needs a signed-in Claude Code CLI: `cargo test -- --ignored claude_live`.
    #[tokio::test]
    #[ignore]
    async fn claude_live() {
        use futures_util::StreamExt;
        let provider = ClaudeCode::new("haiku").unwrap();
        let started = std::time::Instant::now();
        let mut stream = provider.stream(ChatRequest {
            messages: vec![Message {
                role: Role::User,
                content: "Reply with exactly: done \"ok\"".into(),
            }],
            images: Vec::new(),
            max_tokens: 20,
        });
        let mut text = String::new();
        while let Some(part) = stream.next().await {
            if text.is_empty() {
                println!("first token after {} ms", started.elapsed().as_millis());
            }
            text.push_str(&part.unwrap());
        }
        println!("{} ms: {text}", started.elapsed().as_millis());
        assert!(text.contains("ok"), "{text:?}");
    }
}
