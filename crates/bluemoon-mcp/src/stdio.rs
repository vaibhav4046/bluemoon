//! MCP over stdio: newline-delimited JSON-RPC on stdin/stdout.
//!
//! This is the transport every MCP client speaks first (Claude Code:
//! `claude mcp add bluemoon -- bluemoon mcp`). Logs must go to stderr; stdout
//! belongs to the protocol.

use crate::{Mcp, McpError};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Serve MCP on stdio until stdin closes.
pub async fn serve(mcp: Mcp) -> Result<(), McpError> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|e| McpError::Io(e.to_string()))?
    {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = mcp.handle_message(&line) {
            let text = serde_json::to_string(&resp).map_err(|e| McpError::Json(e.to_string()))?;
            out.write_all(text.as_bytes())
                .await
                .map_err(|e| McpError::Io(e.to_string()))?;
            out.write_all(b"\n")
                .await
                .map_err(|e| McpError::Io(e.to_string()))?;
            out.flush().await.map_err(|e| McpError::Io(e.to_string()))?;
        }
    }
    Ok(())
}
