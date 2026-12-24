//! Tier-2 risk scoring: a bounded model question ("is this irreversible and
//! high-risk right now?") behind a trait, plus an offline heuristic.
//!
//! The heuristic mirrors Freefall's local decision fallback (MIT): exact
//! inflections of the risky vocabulary, so "postcard" or "payload" never
//! match "post" or "pay".

use bluemoon_core::dsl::Command;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use thiserror::Error;

use crate::gate::GateContext;

/// The scorer's answer for one command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiskAssessment {
    /// 0.0 (harmless) .. 1.0 (irreversible and dangerous).
    pub risk: f64,
    pub reason: String,
    /// True when the action is irreversible whatever the score.
    pub requires_confirmation: bool,
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum ScorerError {
    #[error("risk scorer timed out")]
    Timeout,
    #[error("risk scorer failed: {0}")]
    Failed(String),
    #[error("risk scorer returned an invalid answer: {0}")]
    Invalid(String),
}

/// A bounded risk judge. Implementations must be fast (the gate allows
/// ~1.2 s by default) and thread-safe.
pub trait RiskScorer: Send + Sync {
    fn score(&self, cmd: &Command, ctx: &GateContext) -> Result<RiskAssessment, ScorerError>;
}

/// Words that mean "this cannot be undone": spelled-out inflections only.
static RISKY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(send(?:s|ing)?|sent|submit(?:s|ting)?|submissions?|publish(?:es|ing)?|post(?:s|ing)?|tweet(?:s|ing)?|(?:delet|remov|clos)\w*\s+(?:my\s+|the\s+|your\s+)?accounts?|delet\w*\s+(?:all|everything|(?:this\s+|the\s+|my\s+)?(?:chats?|conversations?|messages?|posts?|repositor(?:y|ies)|projects?|databases?))|empty\s+(?:the\s+)?(?:recycle bin|trash|bin)|delet\w*\s+forever|eras(?:e|es|ing|ure)|permanently|uninstall(?:s|ing)?|authori[sz](?:e|es|ing)|grant(?:s|ing)?\s+access|delet\w*\s+(?:this\s+|the\s+|my\s+)?(?:channels?|servers?|workspaces?|branch(?:es)?|folders?)|register(?:s|ing)?|sign(?:s|ing)?\s*up|format|drop\s+table|buy(?:s|ing)?|purchas(?:e|es|ing)|pay(?:s|ing)?|payments?|checkout|plac(?:e|es|ing)\s+(?:an?\s+|the\s+|your\s+)?orders?|order\s+now|transfer(?:s|ring)?|wires?|passwords?|passcodes?|passphrases?|credentials?|(?:api|secret|private)\s+keys?|unsubscrib(?:e|es|ing)|sign(?:s|ing)?\s*in|log(?:s|ging)?\s*in|logins?|resend(?:s|ing)?|cancel(?:s|ing|ling)?\s+(?:my\s+|the\s+|your\s+)?(?:subscriptions?|membership|plan|account|order))\b",
    )
    .expect("static regex")
});

/// Softer verbs: a mid-level score.
static MILD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(save|download|install|accept|allow|share|invite|reply|forward|close|quit|delete|remove)\b",
    )
    .expect("static regex")
});

/// The offline fallback: word-based risk, same shape as a model answer.
#[derive(Debug, Default, Clone, Copy)]
pub struct HeuristicScorer;

impl HeuristicScorer {
    /// 0..1 risk for free text.
    pub fn risk_of(text: &str) -> (f64, &'static str) {
        if RISKY.is_match(text) {
            (1.0, "irreversible action (send, delete, pay, credential)")
        } else if MILD.is_match(text) {
            (0.5, "mildly sensitive action")
        } else {
            (0.0, "ordinary action")
        }
    }
}

impl RiskScorer for HeuristicScorer {
    fn score(&self, cmd: &Command, _ctx: &GateContext) -> Result<RiskAssessment, ScorerError> {
        let text = command_text(cmd);
        let (risk, reason) = Self::risk_of(&text);
        Ok(RiskAssessment {
            risk,
            reason: reason.to_string(),
            requires_confirmation: risk >= 1.0,
        })
    }
}

/// The textual part of a command the risk judge looks at.
fn command_text(cmd: &Command) -> String {
    match cmd {
        Command::Type { text } | Command::TypeInto { text, .. } => text.clone(),
        Command::Press { keys } => keys.join("+"),
        Command::Open { target } => target.clone(),
        Command::Done { summary } => summary.clone(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluemoon_core::Mode;

    fn ctx() -> GateContext {
        GateContext {
            platform: "windows".into(),
            mode: Mode::Drive,
            foreground: None,
        }
    }

    #[test]
    fn risky_words_score_top() {
        for text in [
            "send the email",
            "delete the chat",
            "delete everything",
            "pay now",
            "enter the password",
            "checkout",
        ] {
            let (risk, _) = HeuristicScorer::risk_of(text);
            assert_eq!(risk, 1.0, "{text}");
        }
    }

    #[test]
    fn whole_words_only() {
        for text in [
            "postcard from paris",
            "compost the notes",
            "payload delivered",
        ] {
            let (risk, _) = HeuristicScorer::risk_of(text);
            assert!(risk < 0.6, "{text} scored {risk}");
        }
    }

    #[test]
    fn mild_words_mid() {
        let (risk, _) = HeuristicScorer::risk_of("save the document");
        assert_eq!(risk, 0.5);
    }

    #[test]
    fn ordinary_commands_are_safe() {
        let a = HeuristicScorer
            .score(
                &Command::Click {
                    x: 1.0,
                    y: 2.0,
                    button: "left".into(),
                    count: 1,
                },
                &ctx(),
            )
            .unwrap();
        assert_eq!(a.risk, 0.0);
        assert!(!a.requires_confirmation);
    }

    #[test]
    fn typed_send_requires_confirmation() {
        let a = HeuristicScorer
            .score(
                &Command::Type {
                    text: "send it".into(),
                },
                &ctx(),
            )
            .unwrap();
        assert!(a.requires_confirmation);
        assert_eq!(a.risk, 1.0);
    }
}
