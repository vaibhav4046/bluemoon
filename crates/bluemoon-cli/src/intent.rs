//! A sentence that no rule knows: a fast model says which command it means.
//!
//! The harness does the hard part, so a small model is enough. The model can
//! only choose words that the rules already accept. A wrong reply gets one more
//! try. A slow model gets a rival. A sentence that worked is remembered, and
//! then needs no model. No reply can send or confirm.

use bluemoon_core::config::BlueMoonConfig;
use bluemoon_llm::{ChatRequest, Message, ModelProvider, Role};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;

/// A slower answer is of no use in a voice loop.
const LIMIT: Duration = Duration::from_secs(4);
/// The live check judges the choice, so it waits longer and counts slow answers.
const WAIT: Duration = if cfg!(test) {
    Duration::from_secs(25)
} else {
    LIMIT
};
/// Room for a model that thinks before it answers.
pub(crate) const ANSWER_TOKENS: u32 = 200;
/// After this time a second model starts on the same sentence.
const RIVAL_AFTER: Duration = Duration::from_millis(900);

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
show desktop (hide all windows)\ntake a screenshot\nfullscreen\n\
search for <words> (only when the sentence asks to search, not to open a result or a page)\n\
type <words> (ONLY the exact text to type at the cursor; strip instructions like \"where my cursor is\", \"just\", \"not the full words\")\n\
click <name of a button or link>\nshow numbers\nselect all\ncopy\npaste\nundo\nredo\nsave\n\
go to the end\ndelete word\ndictation mode\nopen <app> and type <words>\n\
When Visible controls are listed and the user asks to open or go to one of them, reply click <exact control name>.\n\
TASK = the sentence asks the computer for work that needs more than one of these commands, \
or that no command does. When no command does exactly what was asked, reply TASK. \
Never reply with a command that is only near it.\n\
NONE = the sentence does not ask the computer for anything. People talk to each other.\n\
Examples:\n\
I would like another tab -> new tab\n\
it is a bit too loud -> volume down\n\
make the text bigger -> zoom in\n\
get rid of this window -> close window\n\
bring up my browser -> open browser\n\
look up cheap flights -> search for cheap flights\n\
Cursor is there, just type hello -> type hello\n\
just type in the hello, where my cursor is there, just the hello, not the full words -> type hello\n\
All right, and go to new conversation -> click New conversation\n\
find my invoice and rename it -> TASK\n\
remove this folder -> TASK\n\
get Firefox on this PC -> TASK\n\
put on some jazz -> TASK\n\
write an answer to this message -> TASK\n\
text Ravi that I am at the door -> TASK\n\
make this word blue -> TASK\n\
explain this page to me -> TASK\n\
open the documentation for the Python print function -> TASK\n\
look up the word serendipity in the Cambridge dictionary -> TASK\n\
I think lunch was great -> NONE";

/// Live desktop and conversation context passed to the intent model.
#[derive(Debug, Clone, Default)]
pub struct IntentContext {
    pub window_title: Option<String>,
    pub window_exe: Option<String>,
    pub visible_controls: Vec<String>,
    pub recent_turns: Vec<String>,
}

/// Format the user prompt with optional window, visible control, and turn context.
pub fn format_user_prompt(sentence: &str, ctx: &IntentContext) -> String {
    let mut sections: Vec<String> = Vec::new();
    let title = ctx.window_title.as_deref().unwrap_or("").trim();
    let exe = ctx.window_exe.as_deref().unwrap_or("").trim();
    if !title.is_empty() || !exe.is_empty() {
        let win = match (title.is_empty(), exe.is_empty()) {
            (false, false) => format!("{title} ({exe})"),
            (false, true) => title.to_string(),
            (true, false) => exe.to_string(),
            (true, true) => unreachable!(),
        };
        sections.push(format!("Active window: {win}"));
    }
    if !ctx.visible_controls.is_empty() {
        let controls: Vec<&str> = ctx
            .visible_controls
            .iter()
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
            .take(30)
            .collect();
        if !controls.is_empty() {
            sections.push(format!("Visible controls: {}", controls.join(", ")));
        }
    }
    if !ctx.recent_turns.is_empty() {
        let turns: Vec<String> = ctx
            .recent_turns
            .iter()
            .rev()
            .take(4)
            .rev()
            .map(|t| format!("- {t}"))
            .collect();
        sections.push(format!("Recent turns:\n{}", turns.join("\n")));
    }
    if sections.is_empty() {
        sentence.to_string()
    } else {
        sections.push(format!("Spoken sentence: {sentence}"));
        sections.join("\n")
    }
}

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

/// The models for this job: the one for meaning if there is one, else the
/// planner. Then a rival: the planner, or the first fallback.
pub fn providers(cfg: &BlueMoonConfig) -> Vec<Arc<dyn ModelProvider>> {
    let planner = cfg.model.planner.trim();
    let intent = cfg.model.intent.trim();
    let first = if intent.is_empty() { planner } else { intent };
    let rival = std::iter::once(planner)
        .chain(cfg.model.fallback_models.iter().map(|m| m.trim()))
        .find(|m| !m.is_empty() && *m != first);
    std::iter::once(first)
        .chain(rival)
        .filter_map(|spec| {
            bluemoon_llm::resolve(spec, cfg)
                .map_err(|e| eprintln!("free wording cannot use {spec}: {e}"))
                .ok()
                .map(Arc::from)
        })
        .collect()
}

/// A small model answers with a near command when none fits: "delete this file"
/// became "close window". These words ask for one certain thing, so a command
/// without the word is not it.
fn is_only_near(sentence: &str, command: &str) -> bool {
    const CERTAIN: &[&str] = &[
        "delete",
        "remove",
        "erase",
        "install",
        "uninstall",
        "download",
        "attach",
        "reply",
        "message",
        "rename",
        "zip",
        "unzip",
        "extract",
        "summarize",
        "translate",
        "photo",
        "bold",
        "italic",
        "share",
        "bright",
        "copy",
        // Words that change what is asked: "mute it, don't leave it", "print two
        // copies", "lower it where she talks", "without saving".
        "copies",
        "without",
        "saving",
        "where",
        "leave",
        "check",
        "nobody",
        "everyone",
        "send",
        "meeting",
    ];
    const ANY_MUSIC: &[&str] = &[
        "play", "the", "this", "that", "it", "music", "video", "song", "again", "now", "please",
        "some", "my", "on",
    ];
    let low = sentence.to_lowercase();
    let words: Vec<&str> = low
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let command = command.to_lowercase();
    // The words to type repeat the sentence, so they prove nothing.
    let does = match command.split_once("type ") {
        Some((before, _)) if !words.contains(&"type") => before,
        _ => &command,
    };
    // "Play some relaxing music" is not the play key, "save it as report" not Ctrl+S.
    let is_certain_music = command == "pause"
        && words.first() == Some(&"play")
        && words.iter().any(|w| !ANY_MUSIC.contains(w));
    let has_a_name = command.starts_with("save") && words.contains(&"as");
    is_certain_music
        || has_a_name
        || words
            .iter()
            .any(|w| CERTAIN.contains(w) && !does.contains(w))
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

pub(crate) async fn complete(
    model: &dyn ModelProvider,
    messages: Vec<Message>,
    max_tokens: u32,
) -> Option<String> {
    let mut stream = model.stream(ChatRequest {
        messages,
        images: Vec::new(),
        max_tokens,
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
    user_prompt: &str,
    known: &(dyn Fn(&str) -> bool + Sync),
) -> Option<Meaning> {
    let message = |role, content: String| Message { role, content };
    let mut messages = vec![
        message(Role::System, INSTRUCTIONS.into()),
        message(Role::User, user_prompt.into()),
    ];
    let first = complete(model, messages.clone(), ANSWER_TOKENS).await?;
    if let Some(meaning) = read(&first, known) {
        return Some(meaning);
    }
    messages.push(message(Role::Assistant, first));
    messages.push(message(
        Role::User,
        "That is not in the list. Reply with one command from the list, or TASK, or NONE.".into(),
    ));
    read(&complete(model, messages, ANSWER_TOKENS).await?, known)
}

/// Ask the models with live window/control/turn context.
pub async fn meaning_of_with_context(
    models: &[Arc<dyn ModelProvider>],
    sentence: &str,
    ctx: &IntentContext,
    known: &(dyn Fn(&str) -> bool + Sync),
) -> Option<Meaning> {
    let first = models.first()?;
    let user_prompt = format_user_prompt(sentence, ctx);
    let race = async {
        let main = ask(first.as_ref(), &user_prompt, known);
        let Some(rival) = models.get(1) else {
            return main.await;
        };
        let main = std::pin::pin!(main);
        let second = std::pin::pin!(async {
            tokio::time::sleep(RIVAL_AFTER).await;
            ask(rival.as_ref(), &user_prompt, known).await
        });
        // The first usable answer wins. A failure waits for the other model.
        match futures_util::future::select(main, second).await {
            futures_util::future::Either::Left((Some(m), _))
            | futures_util::future::Either::Right((Some(m), _)) => Some(m),
            futures_util::future::Either::Left((None, other)) => other.await,
            futures_util::future::Either::Right((None, other)) => other.await,
        }
    };
    match tokio::time::timeout(WAIT, race).await.ok()? {
        Some(Meaning::Command(command)) if is_only_near(sentence, &command) => Some(Meaning::Task),
        meant => meant,
    }
}

/// A model on this PC needs time to load, and its first answer is slow. Ask it
/// one thing at start, so that the first words of the person do not wait.
pub async fn warm_up(model: Arc<dyn ModelProvider>) {
    let models = [model];
    for _ in 0..24 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if meaning_of(&models, "open the calculator", &|_| true)
            .await
            .is_some()
        {
            return;
        }
    }
}

/// Ask the models. `None` on a timeout or when no reply is usable.
pub async fn meaning_of(
    models: &[Arc<dyn ModelProvider>],
    sentence: &str,
    known: &(dyn Fn(&str) -> bool + Sync),
) -> Option<Meaning> {
    meaning_of_with_context(models, sentence, &IntentContext::default(), known).await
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
        assert_eq!(
            read("type hello", &known),
            Some(Meaning::Command("type hello".into()))
        );
        assert_eq!(
            read("click New conversation", &known),
            Some(Meaning::Command("click New conversation".into()))
        );
    }

    #[test]
    fn context_prompt_includes_window_controls_and_turns() {
        let ctx = IntentContext {
            window_title: Some("Antigravity".into()),
            window_exe: Some("antigravity.exe".into()),
            visible_controls: vec!["New conversation".into(), "Automations".into()],
            recent_turns: vec!["User: open antigravity -> open antigravity".into()],
        };
        let prompt = format_user_prompt("go to new conversation", &ctx);
        assert!(prompt.contains("Active window: Antigravity (antigravity.exe)"));
        assert!(prompt.contains("Visible controls: New conversation, Automations"));
        assert!(prompt.contains("Recent turns:"));
        assert!(prompt.contains("Spoken sentence: go to new conversation"));
        assert_eq!(
            format_user_prompt("mute", &IntentContext::default()),
            "mute"
        );
    }

    #[test]
    fn a_near_command_is_not_the_order() {
        for (said, command) in [
            ("delete this file", "close window"),
            ("Install VLC.", "open VLC"),
            ("this is too bright", "volume down"),
            ("take a photo", "take a screenshot"),
            (
                "message Mom that I am late",
                "open WhatsApp and type message Mom",
            ),
            ("play some relaxing music", "pause"),
            ("save it as report", "save"),
            (
                "message Mom that I am late",
                "open WhatsApp and type I am late",
            ),
        ] {
            assert!(is_only_near(said, command), "{said}");
        }
        for (said, command) in [
            ("delete the last word", "delete word"),
            ("copy that for me", "copy"),
            ("play the video", "pause"),
            ("save this", "save"),
            ("type send me the file", "type send me the file"),
            ("open my messages", "click Messages"),
            ("it is a bit too loud", "volume down"),
        ] {
            assert!(!is_only_near(said, command), "{said}");
        }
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

    /// What the model makes of each line of a file, for a look by a person:
    /// `BM_SAID=file cargo test -- --ignored --nocapture meaning_table`.
    #[tokio::test]
    #[ignore]
    async fn meaning_table() {
        let Ok(file) = std::env::var("BM_SAID") else {
            return;
        };
        let model = bluemoon_llm::claude_code::ClaudeCode::new("haiku").unwrap();
        let models: Vec<Arc<dyn ModelProvider>> = vec![Arc::new(model)];
        for said in std::fs::read_to_string(file).unwrap().lines() {
            let began = std::time::Instant::now();
            let meant = meaning_of(&models, said, &known).await;
            println!("{said}\t{meant:?}\t{} ms", began.elapsed().as_millis());
        }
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
            (
                "capture what is on my display",
                &["take a screenshot", "screenshot"],
            ),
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
            (
                "pull up the Unreal Engine documentation",
                &["TASK", "search for *"],
            ),
            ("come back to Gmail and draft a reply", &["TASK"]),
            ("make each paragraph its own font", &["TASK"]),
            ("change the subject line for that email", &["TASK"]),
            ("play some relaxing music", &["TASK"]),
            ("put on some Arijit Singh", &["TASK"]),
            ("I want to watch a movie", &["TASK", "NONE", "open netflix"]),
            ("my screen is too small", &["zoom in", "NONE", "maximize"]),
            ("I can't hear anything", &["volume up"]),
            ("what does this error mean", &["TASK"]),
            ("read this to me", &["TASK"]),
            ("summarize this page", &["TASK"]),
            ("reply to this email", &["TASK"]),
            ("check my email", &["TASK", "open *"]),
            ("message Mom on WhatsApp that I will be late", &["TASK"]),
            ("book a cab", &["TASK"]),
            ("delete this file", &["TASK"]),
            ("extract this zip", &["TASK"]),
            ("take a photo", &["TASK", "open camera"]),
            ("save it as report", &["TASK"]),
            ("make this bold", &["TASK"]),
            ("make it red", &["TASK"]),
            ("mute myself in the meeting", &["TASK", "click mute*"]),
            ("share my screen", &["TASK", "click share*"]),
            ("turn on subtitles", &["TASK", "click *"]),
            ("like this video", &["TASK", "click like*"]),
            ("open the first result", &["TASK", "click *"]),
            ("add this to my cart", &["TASK", "click add to cart*"]),
            ("fill in this form", &["TASK"]),
            ("download this image", &["TASK"]),
            ("clear my browser history", &["TASK"]),
            ("update my apps", &["TASK"]),
            ("install VLC", &["TASK"]),
            ("stop the program", &["TASK", "close *"]),
            ("so how's it going", &["NONE"]),
            ("thanks", &["NONE"]),
            ("yeah I told him that yesterday", &["NONE"]),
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
                let late = answers.iter().filter(|a| a.1 > LIMIT.as_millis()).count();
                let mut ms: Vec<u128> = answers.iter().map(|a| a.1).collect();
                ms.sort_unstable();
                let wrong: Vec<String> = answers
                    .iter()
                    .filter(|a| !a.0)
                    .map(|a| format!("\n      {:?} -> {}", a.2, a.3))
                    .collect();
                format!(
                    "{right:>2}/{} right, {late} too late, median {:>4} ms, slowest {:>4} ms  {spec}{}",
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
