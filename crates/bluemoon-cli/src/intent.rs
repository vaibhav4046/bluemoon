//! A sentence that no rule knows: a fast model says which command it means.
//!
//! The model can only choose words that the rules already accept. It cannot
//! press a send or confirm that the user did not say.

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_llm::{ChatRequest, Message, ModelProvider, Role};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;

/// A slower answer is of no use in a voice loop.
const LIMIT: Duration = Duration::from_secs(4);

const INSTRUCTIONS: &str = "You change one spoken sentence into one computer command. \
Reply with the command only, on one line. Use one of these forms:\n\
open <app>\nswitch to <app>\nclose <app>\nclose window\nclose tab\nnew tab\nnext tab\nrefresh\ngo back\n\
scroll up\nscroll down\nzoom in\nzoom out\nvolume up\nvolume down\nmute\npause\n\
next track\nminimize\nmaximize\nshow desktop\ntake a screenshot\nsearch for <words>\n\
click <name of a button or link>\nshow numbers\nselect all\ncopy\npaste\nundo\n\
go left\ngo right\ngo to the end\ndelete word\ndictation mode\n\
open <app> and type <words>\n\
Reply TASK when the sentence asks the computer to do something and no form fits.\n\
Reply NONE when the sentence is talk between people.";

/// The model for this job, if one is configured and has a key.
pub fn provider(cfg: &BlueMoonConfig) -> Option<Arc<dyn ModelProvider>> {
    bluemoon_llm::resolve_with_fallbacks(cfg.model.planner.trim(), cfg)
        .map_err(|e| eprintln!("free wording is off: {e}"))
        .ok()
        .map(Arc::from)
}

/// The command in a reply, or `None`. A reply can never send or confirm.
pub fn accept(reply: &str) -> Option<String> {
    let line = reply
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?
        .trim_matches(['"', '`', '.', ' ']);
    let low = line.to_lowercase();
    let sends = low.starts_with("ask ")
        || low.contains("press enter")
        || low.ends_with(" and send")
        || low == "confirm";
    (!low.is_empty() && low != "none" && !sends && line.len() <= 200).then(|| line.to_string())
}

/// Ask the model. `None` on a timeout, an error, or a sentence that is no command.
pub async fn command_for(model: &dyn ModelProvider, sentence: &str) -> Option<String> {
    let request = ChatRequest {
        messages: vec![
            Message {
                role: Role::System,
                content: INSTRUCTIONS.into(),
            },
            Message {
                role: Role::User,
                content: sentence.into(),
            },
        ],
        images: Vec::new(),
        max_tokens: 40,
    };
    let reply = tokio::time::timeout(LIMIT, async {
        let mut stream = model.stream(request);
        let mut text = String::new();
        while let Some(part) = stream.next().await {
            match part {
                Ok(part) => text.push_str(&part),
                Err(e) => {
                    eprintln!("free wording: {e}");
                    return None;
                }
            }
        }
        Some(text)
    })
    .await
    .ok()??;
    accept(&reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_cannot_send_or_confirm() {
        assert_eq!(accept("open Notepad\n"), Some("open Notepad".into()));
        assert_eq!(accept("`new tab`"), Some("new tab".into()));
        for no in ["NONE", "", "confirm", "press enter", "ask ChatGPT hi"] {
            assert_eq!(accept(no), None, "{no}");
        }
    }

    /// Time and answers of the real model: `cargo test -p bluemoon-cli --lib
    /// intent_live -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn intent_live() {
        let cfg = BlueMoonConfig::load().0;
        let model = provider(&cfg).expect("a model");
        for said in [
            "I would like another tab",
            "make the text bigger",
            "can we see the desktop",
            "it is a bit too loud",
            "I think lunch was great",
            "find my latest invoice and rename it",
        ] {
            let started = std::time::Instant::now();
            let got = command_for(model.as_ref(), said).await;
            println!(
                "{:>5} ms  {said:?} -> {got:?}",
                started.elapsed().as_millis()
            );
        }
    }
}
