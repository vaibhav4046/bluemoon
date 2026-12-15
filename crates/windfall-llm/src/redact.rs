//! Key scrubbing for provider errors: a key echoed back in an HTTP error body
//! must never reach a log or the UI.

use regex::Regex;
use std::sync::LazyLock;

/// Token shapes that are secrets whatever their source.
static SHAPES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        (?:sk-ant-|sk-proj-|sk-|gsk_|xai-|hf_|ghp_|gho_|ghs_|github_pat_)[A-Za-z0-9_-]{8,}
        |AIza[0-9A-Za-z_-]{20,}
        |eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}
        ",
    )
    .expect("static regex")
});

/// Replace token-shaped secrets and any explicitly known key value.
pub fn scrub(text: &str) -> String {
    let mut out = SHAPES.replace_all(text, "[redacted]").into_owned();
    // Also scrub any environment key we can see, in case its shape is custom.
    for (name, value) in std::env::vars() {
        let looks_key =
            name.ends_with("_API_KEY") || name.ends_with("_KEY") || name.ends_with("_TOKEN");
        if looks_key && value.len() >= 8 && out.contains(&value) {
            out = out.replace(&value, "[redacted]");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_common_token_shapes() {
        let s = scrub("error: invalid key sk-abc123def456ghi and gsk_xyz789abc123");
        assert!(!s.contains("sk-abc123"));
        assert!(!s.contains("gsk_xyz"));
        assert!(s.contains("[redacted]"));
        assert!(s.contains("error:"));
    }

    #[test]
    fn leaves_ordinary_text() {
        assert_eq!(scrub("429 rate limited, retry"), "429 rate limited, retry");
    }
}
