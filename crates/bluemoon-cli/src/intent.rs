//! A sentence that no rule knows: a fast model says which command it means.
//!
//! The harness does the hard part, so a small model is enough. The model can
//! only choose words that the rules already accept. A wrong reply gets one more
//! try. A slow model gets a rival. A sentence that worked is remembered, and
//! then needs no model. No reply can send or confirm.

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_llm::{ChatRequest, Message, ModelProvider, Role};
use futures_util::StreamExt;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// A slower answer is of no use in a voice loop.
const LIMIT: Duration = Duration::from_secs(4);
/// After this time a second model starts on the same sentence.
const RIVAL_AFTER: Duration = Duration::from_millis(900);
/// Remembered sentences. The file stays small.
const MAX_LEARNED: usize = 500;

const INSTRUCTIONS: &str = "You turn one spoken sentence into one computer command for Windows.\n\
Reply with one command from this list and nothing else. No quotes, no explanation. \
The words in brackets are hints, not part of the command.\n\
open <app>\nswitch to <app>\nclose <app>\nclose window\nclose tab\nnew tab\nnext tab\n\
previous tab\nreopen tab (a tab was closed by mistake)\nrefresh (load the page again)\n\
go back (the page before)\ngo forward\nscroll up\nscroll down (see more below)\n\
zoom in (text is too small)\nzoom out (text is too big)\nreset zoom\n\
volume up (too quiet)\nvolume down (too loud)\nmute (no sound at all)\n\
pause (stop or start music or a video)\nnext track (skip this song)\nprevious track\n\
minimize\nmaximize (this window as big as possible)\nsnap left\nsnap right\n\
show desktop (hide all windows)\ntake a screenshot\nfullscreen\nsearch for <words>\n\
click <name of a button or link>\nshow numbers\nselect all\ncopy\npaste\nundo\nredo\nsave\n\
go to the end\ndelete word\ndictation mode\nopen <app> and type <words>\n\
TASK = the sentence asks the computer for work that needs more than one of these commands, \
or that no command does.\n\
NONE = the sentence does not ask the computer for anything. People talk to each other.\n\
Examples:\n\
I would like another tab -> new tab\n\
it is a bit too loud -> volume down\n\
make the text bigger -> zoom in\n\
get rid of this window -> close window\n\
bring up my browser -> open browser\n\
look up cheap flights -> search for cheap flights\n\
find my invoice and rename it -> TASK\n\
I think lunch was great -> NONE";

/// What a sentence means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Meaning {
    /// A command that the rules accept.
    Command(String),
    /// Work for the screen agent.
    Task,
    /// Not for the computer.
    Nothing,
}

/// The models for this job: the planner, then the first fallback as a rival.
pub fn providers(cfg: &BlueMoonConfig) -> Vec<Arc<dyn ModelProvider>> {
    let planner = cfg.model.planner.trim();
    let rival = cfg
        .model
        .fallback_models
        .iter()
        .map(|m| m.trim())
        .find(|m| !m.is_empty() && *m != planner);
    std::iter::once(planner)
        .chain(rival)
        .filter_map(|spec| {
            bluemoon_llm::resolve(spec, cfg)
                .map_err(|e| eprintln!("free wording cannot use {spec}: {e}"))
                .ok()
                .map(Arc::from)
        })
        .collect()
}

/// Read a reply. `None` when it breaks the rules, so the model gets another try.
/// `known` is true for words that the voice rules accept.
pub fn read(reply: &str, known: &dyn Fn(&str) -> bool) -> Option<Meaning> {
    // Models that reason aloud put the answer last.
    let reply = reply.rsplit("</think>").next().unwrap_or(reply);
    let line = reply
        .lines()
        .map(|l| l.rsplit("->").next().unwrap_or(l))
        .map(|l| l.trim().trim_matches(['"', '`', '\'', '.', '*', '-', ' ']))
        .find(|l| !l.is_empty())?;
    let line = ["command:", "answer:", "output:"]
        .iter()
        .find_map(|p| line.get(..p.len()).filter(|s| s.eq_ignore_ascii_case(p)))
        .map_or(line, |p| line[p.len()..].trim());
    match line.to_ascii_uppercase().as_str() {
        "TASK" => return Some(Meaning::Task),
        "NONE" => return Some(Meaning::Nothing),
        _ => {}
    }
    let low = line.to_lowercase();
    let sends = low.starts_with("ask ")
        || low.contains("press enter")
        || low.ends_with(" and send")
        || low.ends_with(" and send it")
        || low == "confirm";
    (!sends && line.len() <= 200 && known(line)).then(|| Meaning::Command(line.to_string()))
}

pub(crate) async fn complete(model: &dyn ModelProvider, messages: Vec<Message>) -> Option<String> {
    let mut stream = model.stream(ChatRequest {
        messages,
        images: Vec::new(),
        // Room for a model that thinks before it answers.
        max_tokens: 200,
    });
    let mut text = String::new();
    while let Some(part) = stream.next().await {
        match part {
            Ok(part) => text.push_str(&part),
            Err(e) => {
                eprintln!("free wording, {}: {e}", model.name());
                return None;
            }
        }
    }
    Some(text)
}

/// One model: ask, check, and ask one more time when the reply is not usable.
async fn ask(
    model: &dyn ModelProvider,
    sentence: &str,
    known: &(dyn Fn(&str) -> bool + Sync),
) -> Option<Meaning> {
    let message = |role, content: String| Message { role, content };
    let mut messages = vec![
        message(Role::System, INSTRUCTIONS.into()),
        message(Role::User, sentence.into()),
    ];
    let first = complete(model, messages.clone()).await?;
    if let Some(meaning) = read(&first, known) {
        return Some(meaning);
    }
    messages.push(message(Role::Assistant, first));
    messages.push(message(
        Role::User,
        "That is not in the list. Reply with one command from the list, or TASK, or NONE.".into(),
    ));
    read(&complete(model, messages).await?, known)
}

/// Ask the models. `None` on a timeout or when no reply is usable.
pub async fn meaning_of(
    models: &[Arc<dyn ModelProvider>],
    sentence: &str,
    known: &(dyn Fn(&str) -> bool + Sync),
) -> Option<Meaning> {
    let first = models.first()?;
    let race = async {
        let main = ask(first.as_ref(), sentence, known);
        let Some(rival) = models.get(1) else {
            return main.await;
        };
        let main = std::pin::pin!(main);
        let second = std::pin::pin!(async {
            tokio::time::sleep(RIVAL_AFTER).await;
            ask(rival.as_ref(), sentence, known).await
        });
        // The first usable answer wins. A failure waits for the other model.
        match futures_util::future::select(main, second).await {
            futures_util::future::Either::Left((Some(m), _))
            | futures_util::future::Either::Right((Some(m), _)) => Some(m),
            futures_util::future::Either::Left((None, other)) => other.await,
            futures_util::future::Either::Right((None, other)) => other.await,
        }
    };
    tokio::time::timeout(LIMIT, race).await.ok()?
}

/// Sentences that worked, and their commands. The next time needs no model, and
/// a change of the model does not change the result.
#[derive(Debug, Default)]
pub struct Learned {
    path: Option<PathBuf>,
    phrases: BTreeMap<String, String>,
    last: Option<String>,
}

impl Learned {
    pub fn load() -> Self {
        let path = std::env::var_os("APPDATA")
            .map(|dir| PathBuf::from(dir).join("bluemoon").join("phrases.json"));
        Self::from_file(path)
    }

    fn from_file(path: Option<PathBuf>) -> Self {
        let phrases = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            path,
            phrases,
            last: None,
        }
    }

    pub fn get(&self, sentence: &str) -> Option<&str> {
        self.phrases.get(sentence).map(String::as_str)
    }

    pub fn learn(&mut self, sentence: &str, command: &str) {
        if self.phrases.len() >= MAX_LEARNED {
            return;
        }
        self.phrases.insert(sentence.into(), command.into());
        self.last = Some(sentence.into());
        self.save();
    }

    /// "forget that": the last learned sentence was wrong.
    pub fn forget_last(&mut self) -> Option<String> {
        let sentence = self.last.take()?;
        self.phrases.remove(&sentence);
        self.save();
        Some(sentence)
    }

    /// Mark the sentence that ran now, so "forget that" can remove it.
    pub fn used(&mut self, sentence: &str) {
        self.last = Some(sentence.into());
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let written = serde_json::to_string_pretty(&self.phrases)
            .map_err(|e| e.to_string())
            .and_then(|text| std::fs::write(path, text).map_err(|e| e.to_string()));
        if let Err(e) = written {
            eprintln!("cannot save the learned phrases: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(words: &str) -> bool {
        matches!(
            crate::phrases::route_in(words, true, true),
            crate::phrases::Action::Command(_) | crate::phrases::Action::Control(_)
        )
    }

    #[test]
    fn each_model_style_gives_the_same_command() {
        let same = Some(Meaning::Command("new tab".into()));
        for reply in [
            "new tab",
            "`new tab`",
            "Command: new tab",
            "- new tab.",
            "I would like another tab -> new tab",
            "<think>The user wants a tab.</think>\nnew tab",
        ] {
            assert_eq!(read(reply, &known), same, "{reply}");
        }
        assert_eq!(read("task", &known), Some(Meaning::Task));
        assert_eq!(read("NONE.", &known), Some(Meaning::Nothing));
    }

    #[test]
    fn a_reply_cannot_send_confirm_or_invent() {
        for no in [
            "",
            "confirm",
            "press enter",
            "ask ChatGPT hi",
            "open Notepad and type hi and send",
            "format the disk",
            "Sure! I can help with that",
        ] {
            assert_eq!(read(no, &known), None, "{no}");
        }
    }

    /// Replies from a list, one for each call.
    struct Fake(&'static str, u64, parking_lot::Mutex<Vec<&'static str>>);

    impl ModelProvider for Fake {
        fn name(&self) -> &str {
            self.0
        }
        fn stream<'a>(
            &'a self,
            _: ChatRequest,
        ) -> bluemoon_llm::provider::ItemStream<'a, Result<String, bluemoon_llm::ProviderError>>
        {
            Box::pin(futures_util::stream::once(async move {
                tokio::time::sleep(Duration::from_millis(self.1)).await;
                Ok(self.2.lock().remove(0).to_string())
            }))
        }
    }

    fn fake(ms: u64, replies: &[&'static str]) -> Arc<dyn ModelProvider> {
        Arc::new(Fake("fake", ms, parking_lot::Mutex::new(replies.to_vec())))
    }

    #[tokio::test]
    async fn a_wrong_reply_gets_one_more_try() {
        let models = [fake(1, &["Sure, happy to help", "new tab"])];
        let got = meaning_of(&models, "another tab", &known).await;
        assert_eq!(got, Some(Meaning::Command("new tab".into())));
    }

    #[tokio::test]
    async fn a_slow_or_broken_model_loses_to_the_rival() {
        let models = [fake(60_000, &["mute"]), fake(1, &["new tab"])];
        let got = meaning_of(&models, "another tab", &known).await;
        assert_eq!(got, Some(Meaning::Command("new tab".into())));
        let models = [fake(1, &["what", "ever"]), fake(1, &["new tab"])];
        let got = meaning_of(&models, "another tab", &known).await;
        assert_eq!(got, Some(Meaning::Command("new tab".into())));
    }

    #[test]
    fn a_learned_sentence_stays_until_forget_that() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("phrases.json"));
        let mut learned = Learned::from_file(path.clone());
        learned.learn("too loud", "volume down");
        let mut again = Learned::from_file(path.clone());
        assert_eq!(again.get("too loud"), Some("volume down"));
        again.used("too loud");
        assert_eq!(again.forget_last(), Some("too loud".into()));
        assert_eq!(Learned::from_file(path).get("too loud"), None);
    }

    /// The same sentences for many models. None of them is in the instructions.
    /// `BLUEMOON_EVAL=model,model cargo test -p bluemoon-cli --lib
    /// models_live -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn models_live() {
        const CASES: &[(&str, &[&str])] = &[
            ("turn it up a little", &["volume up"]),
            ("my ears hurt, lower it", &["volume down"]),
            ("I need glasses to read this", &["zoom in"]),
            (
                "go to the one before this",
                &["go back", "previous tab", "previous track"],
            ),
            ("try loading this again", &["refresh"]),
            ("bring back the tab I just lost", &["reopen tab"]),
            ("I don't need this tab any more", &["close tab"]),
            ("clear everything off my screen", &["show desktop"]),
            ("make this as big as it goes", &["maximize", "fullscreen"]),
            ("move this over to the right side", &["snap right"]),
            ("skip this one, I am bored of it", &["next track"]),
            ("hold the video there", &["pause"]),
            ("capture what is on my display", &["take a screenshot"]),
            ("get the calculator going", &["open calculator"]),
            ("what comes after this part of the page", &["scroll down"]),
            ("I did not mean to do that", &["undo"]),
            ("what is the tallest mountain in Africa", &["search for *"]),
            (
                "write hello world in notepad",
                &["open notepad and type hello world"],
            ),
            (
                "put all the photos from last week into one folder",
                &["TASK"],
            ),
            ("fill in this form with my address", &["TASK"]),
            ("dinner is almost ready", &["NONE"]),
            ("she said the train was late again", &["NONE"]),
        ];
        let cfg = BlueMoonConfig::load().0;
        let list = std::env::var("BLUEMOON_EVAL").unwrap();
        let runs = list.split(',').map(|spec| {
            let cfg = &cfg;
            async move {
                // "slow+fast" is a model and its rival.
                let models: Vec<Arc<dyn ModelProvider>> = spec
                    .split('+')
                    .map(|one| Arc::from(bluemoon_llm::resolve(one, cfg).unwrap()))
                    .collect();
                let answers = futures_util::stream::iter(CASES.iter().map(|(said, want)| {
                    let models = models.clone();
                    async move {
                        let began = std::time::Instant::now();
                        let got = match meaning_of(&models, said, &known).await {
                            Some(Meaning::Command(c)) => c.to_lowercase(),
                            Some(Meaning::Task) => "TASK".into(),
                            Some(Meaning::Nothing) => "NONE".into(),
                            None => "no answer".into(),
                        };
                        let ok = want.iter().any(|w| match w.strip_suffix('*') {
                            Some(start) => got.starts_with(start),
                            None => got == *w,
                        });
                        (ok, began.elapsed().as_millis(), *said, got)
                    }
                }))
                .buffered(3)
                .collect::<Vec<_>>()
                .await;
                let right = answers.iter().filter(|a| a.0).count();
                let mut ms: Vec<u128> = answers.iter().map(|a| a.1).collect();
                ms.sort_unstable();
                let wrong: Vec<String> = answers
                    .iter()
                    .filter(|a| !a.0)
                    .map(|a| format!("\n      {:?} -> {}", a.2, a.3))
                    .collect();
                format!(
                    "{right:>2}/{} right, median {:>4} ms, slowest {:>4} ms  {spec}{}",
                    answers.len(),
                    ms[ms.len() / 2],
                    ms[ms.len() - 1],
                    wrong.concat()
                )
            }
        });
        for line in futures_util::future::join_all(runs).await {
            println!("{line}");
        }
    }
}
