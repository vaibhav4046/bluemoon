//! The dark colors of `crates/bluemoon-mcp/ui/tokens.css`, for the native
//! overlay. A test compares each constant with that file.

pub const BG_SURFACE: &str = "#05070D";
pub const BG_ELEVATED: &str = "#0A0F1C";
pub const BORDER_SUBTLE: &str = "#14213D";
pub const BORDER_STRONG: &str = "#5B78B0";
pub const TEXT_PRIMARY: &str = "#F2F6FF";
pub const TEXT_SECONDARY: &str = "#B7C7E6";
pub const ACCENT_PRIMARY: &str = "#6FA8FF";
pub const ACCENT_INK: &str = "#000814";
pub const STATE_IDLE: &str = "#8FA2C8";
pub const STATE_LISTENING: &str = "#6FA8FF";
pub const STATE_THINKING: &str = "#9CC2FF";
pub const STATE_WORKING: &str = "#5AA2FF";
pub const STATE_PAUSED: &str = "#A9B8DA";
pub const STATE_DANGER: &str = "#FF6B87";
pub const STATE_DONE: &str = "#CFE0FF";
pub const STATE_WAITING: &str = "#FFC857";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_tokens_css() {
        let css = include_str!("../../bluemoon-mcp/ui/tokens.css");
        // The first block is the dark theme.
        let dark = css.split_once(":root {").expect(":root").1;
        let dark = dark.split_once('}').expect("end of :root").0;
        for (name, ours) in [
            ("--bg-surface", BG_SURFACE),
            ("--bg-elevated", BG_ELEVATED),
            ("--border-subtle", BORDER_SUBTLE),
            ("--border-strong", BORDER_STRONG),
            ("--text-primary", TEXT_PRIMARY),
            ("--text-secondary", TEXT_SECONDARY),
            ("--accent-primary", ACCENT_PRIMARY),
            ("--accent-ink", ACCENT_INK),
            ("--state-idle", STATE_IDLE),
            ("--state-listening", STATE_LISTENING),
            ("--state-thinking", STATE_THINKING),
            ("--state-working", STATE_WORKING),
            ("--state-paused", STATE_PAUSED),
            ("--state-danger", STATE_DANGER),
            ("--state-done", STATE_DONE),
            ("--state-waiting", STATE_WAITING),
        ] {
            let theirs = dark
                .lines()
                .find_map(|l| l.trim().strip_prefix(name)?.strip_prefix(':'))
                .and_then(|v| v.split(';').next())
                .map(str::trim);
            assert_eq!(theirs, Some(ours), "{name}");
        }
    }
}
