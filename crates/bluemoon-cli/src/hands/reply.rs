//! Reads the answer of the model line by line while it still arrives, so the
//! first line can run before the last one is written.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bluemoon_llm::provider::ItemStream;
use bluemoon_llm::{ChatRequest, Message, ModelProvider, ProviderError, Role};
use futures_util::StreamExt;

use super::{is_unclosed, parse_line, Act, ANSWER_LIMIT, INSTRUCTIONS, MAX_TOKENS};

/// The next thing in an answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Part {
    Line(Act),
    /// A line with a text that never ends. Nothing after it may run.
    Unclosed,
    End,
    /// The model failed or was too slow. The last line can be cut, so it is
    /// not used.
    Broken,
}

pub(super) struct Reply<'a> {
    stream: ItemStream<'a, Result<String, ProviderError>>,
    model: &'a str,
    /// The start of a line that did not end yet.
    open_line: String,
    ahead: VecDeque<Part>,
    /// The first words, for the log.
    start: String,
    /// Only the time that the model needed, without the steps in between.
    pub(super) waited: Duration,
    is_over: bool,
}

impl<'a> Reply<'a> {
    fn new(model: &'a dyn ModelProvider, prompt: String) -> Self {
        let message = |role, content| Message { role, content };
        Self {
            stream: model.stream(ChatRequest {
                messages: vec![
                    message(Role::System, INSTRUCTIONS.into()),
                    message(Role::User, prompt),
                ],
                images: Vec::new(),
                max_tokens: MAX_TOKENS,
            }),
            model: model.name(),
            open_line: String::new(),
            ahead: VecDeque::new(),
            start: String::new(),
            waited: Duration::ZERO,
            is_over: false,
        }
    }

    fn take(&mut self, line: &str) {
        if is_unclosed(line) {
            self.ahead.push_back(Part::Unclosed);
        } else if let Some(act) = parse_line(line) {
            self.ahead.push_back(Part::Line(act));
        }
    }

    pub(super) async fn next(&mut self) -> Part {
        loop {
            if let Some(part) = self.ahead.pop_front() {
                return part;
            }
            if self.is_over {
                return Part::End;
            }
            let began = Instant::now();
            let left = ANSWER_LIMIT.saturating_sub(self.waited);
            let got = tokio::time::timeout(left, self.stream.next()).await;
            self.waited += began.elapsed();
            match got {
                Ok(Some(Ok(text))) => {
                    let room = 160usize.saturating_sub(self.start.chars().count());
                    self.start.extend(text.chars().take(room));
                    self.open_line.push_str(&text);
                    while let Some(end) = self.open_line.find('\n') {
                        let line: String = self.open_line.drain(..=end).collect();
                        self.take(&line);
                    }
                }
                Ok(None) => {
                    self.is_over = true;
                    let last = std::mem::take(&mut self.open_line);
                    self.take(&last);
                }
                Ok(Some(Err(e))) => {
                    eprintln!("        the model failed, {}: {e}", self.model);
                    self.is_over = true;
                    return Part::Broken;
                }
                Err(_) => {
                    eprintln!(
                        "        no answer in {} s from {}",
                        ANSWER_LIMIT.as_secs(),
                        self.model
                    );
                    self.is_over = true;
                    return Part::Broken;
                }
            }
        }
    }

    /// Wait for all of the answer. False when it broke.
    async fn read_all(&mut self) -> bool {
        let mut all = VecDeque::new();
        loop {
            match self.next().await {
                Part::End => break,
                Part::Broken => return false,
                part => all.push_back(part),
            }
        }
        self.ahead = all;
        true
    }

    /// True when a line that is here already does a step.
    pub(super) fn has_work_ahead(&self) -> bool {
        self.ahead
            .iter()
            .any(|p| matches!(p, Part::Line(act) if act.is_work()))
    }
}

/// Ask until an answer has a first command. After that line ran, the question
/// is never asked again: the same steps would run two times.
pub(super) async fn ask<'a>(
    models: &'a [Arc<dyn ModelProvider>],
    prompt: &str,
) -> Option<Reply<'a>> {
    // Added after an answer with no command: a weak model then answers well.
    const REMINDER: &str = "\n\nYour last answer had no command. Answer with command lines only.";
    for model in models {
        // A failed or slow answer costs time, so it gets two tries. An answer
        // with no command comes fast, so it gets three.
        let (mut slow, mut note) = (0, "");
        for _ in 0..3 {
            let mut reply = Reply::new(model.as_ref(), format!("{prompt}{note}"));
            let first = match reply.next().await {
                // What comes after it can change what "done" means.
                Part::Line(act) if !act.is_work() && !reply.read_all().await => Part::Broken,
                part => part,
            };
            match first {
                Part::End => {
                    eprintln!("        no command in the answer: {:?}", reply.start);
                    note = REMINDER;
                    continue;
                }
                Part::Broken => {}
                part => {
                    reply.ahead.push_front(part);
                    return Some(reply);
                }
            }
            slow += 1;
            if slow == 2 {
                break;
            }
        }
    }
    None
}
