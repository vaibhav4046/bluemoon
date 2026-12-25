//! How all voice rules compare words.

pub use bluemoon_safety::target::distance;

/// Lowercase letters and digits only, with one space between two words. The
/// recognizer adds commas and capitals, and writes "where's" or "wheres".
pub fn key(text: &str) -> String {
    text.to_lowercase()
        .replace(['\'', '\u{2019}'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// One style for each message that the user sees: no internal prefix, a capital
/// letter first, a full stop last.
pub fn message(text: &str) -> String {
    let mut text = text.trim();
    for prefix in ["error:", "refused:"] {
        text = text.strip_prefix(prefix).unwrap_or(text).trim();
    }
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let end = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{}{}{end}", first.to_uppercase(), chars.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_and_apostrophes_do_not_matter() {
        assert_eq!(key("Where's  the SAVE button?"), "wheres the save button");
        assert_eq!(key("Where\u{2019}s it"), "wheres it");
    }

    #[test]
    fn each_message_has_one_style() {
        assert_eq!(
            message("error: no application named \"x\""),
            "No application named \"x\"."
        );
        assert_eq!(
            message("Too late. Say it again."),
            "Too late. Say it again."
        );
        assert_eq!(message(" "), "");
    }
}
