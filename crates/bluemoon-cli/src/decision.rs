//! What Blue Moon decides for each sentence of a file, with the real rules and
//! the real meaning model, and with no action on the PC. A test program:
//! `benchmarks/bmb/evals/run.py` writes the sentences and scores the answers.

use std::sync::Arc;
use std::time::Instant;

use bluemoon_llm::ModelProvider;
use futures_util::StreamExt;
use serde_json::{json, Value};

use crate::everyday::Job;
use crate::flow::{is_direct_rule, is_long, is_many_steps};
use crate::intent::{meaning_of, Meaning};
use crate::local::Local;
use crate::phrases::{after_wake, at_pointer, close_target, file_ask, is_guide, open_many};
use crate::phrases::{route_in, Action};
use crate::words::key;

/// The tool and its words.
type Step = (&'static str, String);

fn job_tool(job: &Job) -> &'static str {
    match job {
        Job::Keys(_) | Job::FullScreen => "key",
        Job::Open(_) => "settings",
        Job::Volume(_) | Job::Louder(_) => "sound",
        Job::Brightness(_) | Job::Brighter(_) => "light",
        Job::Bluetooth(_) | Job::Wifi(_) => "radio",
        Job::DarkMode(_) => "dark",
        Job::Seek(_) => "seek",
        Job::FindText(_) => "find",
        Job::Lock => "lock",
        Job::Sleep | Job::ShutDown | Job::Restart => "power",
        Job::EmptyBin => "bin",
        Job::CloseAllTabs => "tabs",
        Job::Time | Job::Date | Job::Battery | Job::Space(_) => "info",
        Job::Timer(..) => "timer",
        Job::Alarm(..) => "alarm",
    }
}

fn instant_tool(line: &str) -> &'static str {
    match line.split(' ').next().unwrap_or_default() {
        "open" if line.contains("search") || line.contains("q=") => "search",
        "open" => "open",
        "press" if line.contains("mute") || line.contains("volume") => "sound",
        "press" | "key" | "window" => "key",
        "type" => "type",
        "scroll" => "scroll",
        "click" | "double" | "right" => "click",
        _ => "other",
    }
}

/// The same order as `Session::apply`. `None`: no rule takes the words.
fn by_rule(task: &str) -> Option<Vec<Step>> {
    let k = key(task);
    let one = |tool, words: String| Some(vec![(tool, words)]);
    if let Some(name) = close_target(&k) {
        return one("close", name);
    }
    if let Some(chords) = crate::edit::keys(task).or_else(|| crate::edit::tabs(task)) {
        return one("key", chords.join(" "));
    }
    if crate::autostart::parse(&k).is_some()
        || crate::update::is_asked(&k)
        || crate::update::is_install_asked(&k)
    {
        return one("self", k);
    }
    if let Some(ask) = crate::captions::parse(&k) {
        let is_start = matches!(ask, crate::captions::Ask::Start(_));
        return one("captions", format!("start={is_start} {k}"));
    }
    if is_guide(&k) {
        return one("guide", k);
    }
    if let Some(ask) = file_ask(task) {
        return one("filework", format!("{ask:?}"));
    }
    if at_pointer(&k) {
        let is_click = ["click", "press", "tap"].iter().any(|w| k.contains(w));
        return one(if is_click { "click" } else { "scroll" }, k);
    }
    if let Some(job) = crate::everyday::parse(task) {
        return one(job_tool(&job), format!("{job:?}"));
    }
    if let Some(local) = crate::local::parse(task) {
        let tool = match &local {
            Local::Place(_) => "place",
            Local::File { .. } => "file",
        };
        return one(tool, format!("{local:?}"));
    }
    if let Some(names) = open_many(task) {
        return one("open", names.join(" + "));
    }
    if let Some(ask) = crate::compose::parse(task) {
        // The text is typed as it is. No model writes it.
        let app = ask.app.map(|app| ("open", app));
        let text = ask.text.map(|text| ("type", text));
        let dictate = ask.dictate.then(|| ("self", "dictate".to_string()));
        return Some(app.into_iter().chain(text).chain(dictate).collect());
    }
    if let Some(command) = crate::voice_ui::parse(task) {
        use crate::voice_ui::UiCommand;
        let tool = match &command {
            UiCommand::Click { .. } | UiCommand::Confirm => "click",
            UiCommand::Point { .. } | UiCommand::Show { .. } => "point",
            _ => "numbers",
        };
        return one(tool, format!("{command:?}"));
    }
    if !is_direct_rule(task) {
        return None;
    }
    let ctx = bluemoon_core::instant::InstantCtx {
        frame: Some((1920, 1080)),
        pointer: Some((500.0, 500.0)),
        platform: "windows",
    };
    let mut state = bluemoon_core::instant::InstantState::default();
    let lines = bluemoon_core::instant::match_instant(&k, &ctx, &mut state, 0)?;
    Some(
        lines
            .into_iter()
            .map(|line| (instant_tool(&line), line))
            .collect(),
    )
}

/// `None`: the meaning model must look at it.
fn by_route(words: &str) -> Option<Vec<Step>> {
    let one = |tool, words: String| Some(vec![(tool, words)]);
    match route_in(words, true, true) {
        Action::Command(task) => by_rule(&task),
        Action::Type(text) | Action::Bullet(text) => one("type", text),
        Action::Press(chord) => one("key", chord.into()),
        Action::Undo => one("undo", String::new()),
        Action::Stop => one("stop", String::new()),
        Action::Sleep | Action::Wake | Action::Control(_) => one("self", words.into()),
        Action::Ignore => None,
    }
}

fn known(words: &str) -> bool {
    matches!(
        route_in(words, true, true),
        Action::Command(_) | Action::Control(_)
    )
}

async fn decide(
    said: &str,
    has_name: bool,
    models: &[Arc<dyn ModelProvider>],
) -> (Vec<Step>, &'static str) {
    let words = after_wake(said).unwrap_or_else(|| said.to_string());
    if let Some(answer) = crate::math::answer(&words) {
        return (vec![("math", answer)], "rule");
    }
    let words = crate::repair::repair(&words).unwrap_or(words);
    match crate::memory::teach(&words) {
        Some(crate::memory::Teach::Meant(command)) => {
            if let Some(steps) = by_route(&command) {
                return (steps, "rule");
            }
        }
        Some(lesson) => return (vec![("remember", format!("{lesson:?}"))], "rule"),
        None => {}
    }
    if let Some(parts) = crate::stream::Progress::default().rest(1, &words) {
        // A part that no rule takes goes to the agent, after the parts before it.
        let steps = parts
            .iter()
            .flat_map(|p| by_route(p).unwrap_or_else(|| vec![("agent", p.clone())]));
        return (steps.collect(), "rule");
    }
    if let Some(steps) = by_route(&words) {
        return (steps, "rule");
    }
    let agent = || vec![("agent", words.clone())];
    let is_work = is_many_steps(&words) || is_long(&words);
    if crate::compose::is_job(&words)
        || (has_name && is_work && !crate::stream::names_an_address(&words))
    {
        return (agent(), "rule");
    }
    match meaning_of(models, &words, &known).await {
        Some(Meaning::Command(command)) => (
            by_route(&command).unwrap_or_else(|| vec![("agent", command)]),
            "model",
        ),
        Some(Meaning::Nothing) if !has_name => (vec![("none", String::new())], "model"),
        // As in the voice loop: with no name, words that nothing takes stay talk.
        None if !has_name => (vec![("none", String::new())], "no answer"),
        None => (agent(), "no answer"),
        _ => (agent(), "model"),
    }
}

/// `BM_CASES` holds lines of `{"id","say","named"}`. The answers go to `BM_OUT`.
#[tokio::test]
#[ignore = "a tool for benchmarks/bmb/evals"]
async fn decisions() {
    let text = std::fs::read_to_string(std::env::var("BM_CASES").unwrap()).unwrap();
    let cases: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let model = std::env::var("BM_MODEL").unwrap_or_else(|_| "claude-code:haiku".into());
    let cfg = bluemoon_core::config::BlueMoonConfig::default();
    let models: Vec<Arc<dyn ModelProvider>> = if model == "none" {
        Vec::new()
    } else {
        vec![Arc::from(bluemoon_llm::resolve(&model, &cfg).unwrap())]
    };
    let answers: Vec<String> = futures_util::stream::iter(cases.iter().map(|case| {
        let models = &models;
        async move {
            let began = Instant::now();
            let said = case["say"].as_str().unwrap();
            let named = case["named"].as_bool().unwrap_or(true);
            let (steps, by) = decide(said, named, models).await;
            let steps: Vec<Value> = steps
                .iter()
                .map(|(tool, args)| json!({"tool": tool, "args": args}))
                .collect();
            let ms = began.elapsed().as_millis() as u64;
            json!({"id": case["id"], "steps": steps, "by": by, "ms": ms}).to_string()
        }
    }))
    .buffered(std::env::var("BM_JOBS").map_or(6, |n| n.parse().unwrap_or(6)))
    .collect()
    .await;
    std::fs::write(std::env::var("BM_OUT").unwrap(), answers.join("\n")).unwrap();
}
