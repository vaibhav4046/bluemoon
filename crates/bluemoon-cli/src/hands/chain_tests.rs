//! One answer that goes on over more than one window, and lines that run while
//! the rest of the answer still arrives.

use super::*;
use bluemoon_core::types::Rect;
use bluemoon_llm::provider::ItemStream;
use bluemoon_llm::{ChatRequest, ProviderError};
use futures_util::StreamExt;
use parking_lot::Mutex;

type Control = (&'static str, &'static str);
type Log = Arc<Mutex<Vec<String>>>;

/// Pages by title. A press on a link goes to the page that `ways` names.
struct Site {
    at: &'static str,
    pages: Vec<(&'static str, Vec<Control>)>,
    ways: Vec<(&'static str, &'static str)>,
    /// Waits until the next page shows. Until then the old one stays.
    slow: usize,
    next: Option<&'static str>,
    log: Log,
    agrees: bool,
    /// The person adds words during the first press.
    speak: Option<std::sync::mpsc::Sender<String>>,
}

impl Site {
    fn new() -> Self {
        Self {
            at: "Start",
            pages: vec![
                (
                    "Start",
                    vec![("Hyperlink", "Fern"), ("Button", "Save"), ("Text", "x")],
                ),
                (
                    "Fern - Wiki",
                    vec![
                        ("Hyperlink", "All photos"),
                        ("Hyperlink", "Twin"),
                        ("Hyperlink", "Twin"),
                        ("Button", "Send"),
                        ("Button", "Buy now"),
                        ("Button", "Delete"),
                        ("Edit", "Name"),
                    ],
                ),
                (
                    "Photo album",
                    vec![("Text", "a"), ("Text", "b"), ("Button", "Compare")],
                ),
            ],
            ways: vec![("Fern", "Fern - Wiki"), ("All photos", "Photo album")],
            slow: 0,
            next: None,
            log: Log::default(),
            agrees: true,
            speak: None,
        }
    }

    fn did(&self) -> Vec<String> {
        self.log.lock().clone()
    }

    fn tick(&mut self) {
        if self.slow > 0 {
            self.slow -= 1;
        } else if let Some(next) = self.next.take() {
            self.at = next;
        }
    }
}

impl Window for Site {
    fn title(&self) -> String {
        self.at.into()
    }
    fn read(&mut self) -> Result<Vec<UiaElement>, String> {
        let page = self.pages.iter().position(|(title, _)| *title == self.at);
        let page = page.expect("a page");
        let controls = self.pages[page].1.iter().enumerate();
        Ok(controls
            .map(|(at, (role, name))| UiaElement {
                id: at as u32 + 1,
                role: (*role).into(),
                name: (*name).into(),
                automation_id: String::new(),
                value: (*role == "Edit").then(String::new),
                rect: Rect::new(0, at as i32 * 20, 10, 10),
                enabled: true,
                is_password: false,
                patterns: Vec::new(),
                runtime_id: vec![page as i32, at as i32],
                dialog: None,
                ancestor: None,
            })
            .collect())
    }
    fn set(&mut self, c: &UiaElement, text: &str) -> Result<(), String> {
        self.log.lock().push(format!("set {} {text}", c.name));
        Ok(())
    }
    fn type_over(&mut self, _: &UiaElement, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn press(&mut self, c: &UiaElement) -> Result<(), String> {
        if let Some(speak) = self.speak.take() {
            speak.send("no, wait".into()).unwrap();
        }
        self.log.lock().push(format!("press {}", c.name));
        self.next = self
            .ways
            .iter()
            .find(|(from, _)| *from == c.name)
            .map(|(_, to)| *to);
        Ok(())
    }
    fn key(&mut self, chord: &str) -> Result<(), String> {
        self.log.lock().push(format!("key {chord}"));
        Ok(())
    }
    fn scroll(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn open(&mut self, _: &str) -> Result<(), String> {
        self.log.lock().push("open".into());
        self.next = Some("Fern - Wiki");
        Ok(())
    }
    fn confirm(&mut self, what: &str) -> bool {
        self.log.lock().push(format!("ask {what}"));
        self.agrees
    }
    fn wait_for_page(&mut self) {
        self.tick();
    }
    fn settle(&mut self) {
        self.tick();
    }
}

/// Answers in pieces. `!` fails, and each piece notes when it was wanted.
struct Pieces {
    answers: Mutex<Vec<Vec<&'static str>>>,
    prompts: Mutex<Vec<String>>,
    log: Log,
}

impl ModelProvider for Pieces {
    fn name(&self) -> &str {
        "pieces"
    }
    fn stream<'a>(&'a self, request: ChatRequest) -> ItemStream<'a, Result<String, ProviderError>> {
        let prompt = request.messages.last().map(|m| m.content.clone());
        self.prompts.lock().push(prompt.unwrap_or_default());
        let mut left = self.answers.lock();
        let answer = if left.is_empty() {
            vec!["done \"end\""]
        } else {
            left.remove(0)
        };
        let log = self.log.clone();
        let pieces = futures_util::stream::iter(answer.into_iter().enumerate());
        Box::pin(pieces.then(move |(at, piece)| {
            if at > 0 {
                log.lock().push("more".into());
            }
            async move {
                match piece {
                    "!" => Err(ProviderError::Transport("cut".into())),
                    text => Ok(text.to_string()),
                }
            }
        }))
    }
}

fn go(site: &mut Site, task: &str, answers: &[&[&'static str]]) -> (Outcome, Vec<String>) {
    let (_tx, words) = std::sync::mpsc::channel();
    go_with(site, task, answers, &words)
}

fn go_with(
    site: &mut Site,
    task: &str,
    answers: &[&[&'static str]],
    words: &Receiver<String>,
) -> (Outcome, Vec<String>) {
    let model = Arc::new(Pieces {
        answers: Mutex::new(answers.iter().map(|a| a.to_vec()).collect()),
        prompts: Mutex::default(),
        log: site.log.clone(),
    });
    let models: Vec<Arc<dyn ModelProvider>> = vec![model.clone()];
    let outcome = tokio::runtime::Runtime::new().unwrap().block_on(run(
        &models,
        site,
        task,
        &AtomicBool::new(false),
        words,
    ));
    let prompts = model.prompts.lock().clone();
    (outcome, prompts)
}

const TWO_PAGES: &str = "press #1\npress link \"All photos\"\n";

#[test]
fn one_answer_goes_on_in_the_next_window() {
    for slow in [0, 3] {
        let mut site = Site::new();
        site.slow = slow;
        let answer = [TWO_PAGES, "done \"Here are the photos\" if \"album\""];
        let (outcome, prompts) = go(&mut site, "open Fern and its photos", &[&answer]);
        assert_eq!(outcome, Outcome::Done("Here are the photos".into()));
        assert_eq!(prompts.len(), 1, "one turn, slow {slow}");
        let did = site.did();
        assert_eq!(did[did.len() - 2..], ["press All photos", "more"]);
    }
}

#[test]
fn a_name_must_fit_one_safe_control_of_the_new_window() {
    for (line, why) in [
        ("press link \"Twin\"", "more than one"),
        ("press link \"Talk\"", "no such control"),
        ("press button \"All photos\"", "no such control"),
        ("press button \"Send\"", "look at the window first"),
        ("press button \"Buy now\"", "look at the window first"),
        ("dbl button \"Delete\"", "look at the window first"),
        // It is on the old page only.
        ("press button \"Save\"", "no such control"),
    ] {
        let mut site = Site::new();
        let answer = Box::leak(format!("press #1\n{line}\nkey f5\n").into_boxed_str());
        let (_, prompts) = go(&mut site, "open Fern", &[&[answer]]);
        assert_eq!(site.did(), ["press Fern"], "{line}");
        assert!(prompts[1].contains(why), "{line}: {}", prompts[1]);
    }
}

#[test]
fn a_name_waits_for_the_new_window_and_not_for_the_old_one() {
    let mut site = Site::new();
    // The link goes nowhere, and the old page has the named button.
    site.ways.clear();
    let (_, prompts) = go(
        &mut site,
        "open Fern",
        &[&["press #1\npress button \"Save\"\n"]],
    );
    assert_eq!(site.did(), ["press Fern"]);
    assert!(
        prompts[1].contains("the window did not change"),
        "{}",
        prompts[1]
    );
}

#[test]
fn a_field_can_be_set_by_its_name_on_the_new_page() {
    let mut site = Site::new();
    go(
        &mut site,
        "open Fern and write Ada",
        &[&["press #1\nset field \"name\" \"Ada\""]],
    );
    assert_eq!(site.did()[..2], ["press Fern", "set Name Ada"]);
}

#[test]
fn a_false_proof_is_refused_and_a_weak_one_needs_a_look() {
    for (task, line, prompts_wanted, note) in [
        ("open Fern", "done \"ok\" if \"Fern\"", 1, ""),
        (
            "open Fern",
            "done \"ok\" if \"Mars\"",
            2,
            "without \"Mars\"",
        ),
        // A part is open, a question, and too short to prove a thing.
        ("open Fern and its photos", "done \"ok\" if \"Fern\"", 2, ""),
        ("open Fern sorted by date", "done \"ok\" if \"Fern\"", 2, ""),
        ("what is the Fern", "done \"ok\" if \"Fern\"", 2, ""),
        ("open Fern", "done \"\" if \"Fern\"", 2, ""),
        ("open Fern", "done \"ok\" if \"M\"", 2, "not accepted"),
        ("open Fern", "done \"ok\"", 2, ""),
    ] {
        let mut site = Site::new();
        let answer = Box::leak(format!("press #1\n{line}").into_boxed_str());
        let (outcome, prompts) = go(&mut site, task, &[&[answer]]);
        assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
        assert_eq!(prompts.len(), prompts_wanted, "{task}: {line}");
        assert!(prompts[prompts.len() - 1].contains(note), "{line}");
    }
    // The title had it before the step.
    let mut site = Site::new();
    let (_, prompts) = go(
        &mut site,
        "save",
        &[&["press #2\ndone \"ok\" if \"Start\""]],
    );
    assert_eq!(prompts.len(), 2);
}

#[test]
fn new_words_of_the_person_stop_the_rest_of_the_answer() {
    let (speak, words) = std::sync::mpsc::channel();
    let mut site = Site::new();
    site.speak = Some(speak);
    let answer = [TWO_PAGES, "done \"ok\" if \"album\""];
    let (_, prompts) = go_with(&mut site, "open Fern and its photos", &[&answer], &words);
    assert_eq!(site.did(), ["press Fern"]);
    assert!(prompts[1].contains("The user adds: no, wait"));
}

#[test]
fn a_false_proof_does_not_use_up_the_doubt_about_a_failed_step() {
    let mut site = Site::new();
    let answers: [&[&str]; 4] = [
        &["on #2"],
        &["done \"ok\" if \"Mars\""],
        &["done \"ok\""],
        &["done \"ok\""],
    ];
    let (outcome, prompts) = go(&mut site, "save", &answers);
    assert!(prompts[2].contains("does not show \"Mars\""));
    assert!(prompts[3].contains("this did not work: Save"));
    assert_eq!(
        outcome,
        Outcome::Done("ok But this did not work: Save.".into())
    );
}

#[test]
fn a_press_on_the_page_that_is_open_is_skipped() {
    let mut site = Site::new();
    site.pages[1].1.push(("Hyperlink", "Fern"));
    let answer = "open \"Fern\"\npress link \"Fern\"\ndone \"ok\" if \"Fern\"";
    let (outcome, prompts) = go(&mut site, "open Fern", &[&[answer]]);
    assert_eq!(outcome, Outcome::Done("ok".into()));
    assert_eq!((site.did(), prompts.len()), (vec!["open".to_string()], 1));
}

#[test]
fn a_line_runs_before_the_rest_of_the_answer_is_there() {
    let mut site = Site::new();
    go(
        &mut site,
        "save",
        &[&["press #2\nkey ", "f5", "\n", "key tab"]],
    );
    assert_eq!(
        site.did()[..6],
        ["press Save", "more", "more", "key f5", "more", "key tab"]
    );
}

#[test]
fn an_answer_that_breaks_is_not_asked_again_after_a_step() {
    let mut site = Site::new();
    // The last line can be a part of "press #15".
    let (_, prompts) = go(&mut site, "save", &[&["press #2\npress #1", "!"]]);
    assert_eq!(site.did(), ["press Save", "more"]);
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[1].contains("the answer stopped here"),
        "{}",
        prompts[1]
    );
    // Before the first step the same question is asked again.
    let mut site = Site::new();
    let (_, prompts) = go(&mut site, "save", &[&["press #2", "!"], &["press #2"]]);
    assert_eq!(site.did(), ["more", "press Save"]);
    assert_eq!(prompts[0], prompts[1]);
}

#[test]
fn the_rest_of_an_answer_is_not_awaited_after_a_failed_line() {
    let mut site = Site::new();
    go(&mut site, "save", &[&["on #2\n", "key f5\n", "key tab\n"]]);
    assert_eq!(site.did(), Vec::<String>::new());
}

#[test]
fn done_first_waits_for_the_lines_after_it() {
    let mut site = Site::new();
    let (_, prompts) = go(&mut site, "save", &[&["done \"ok\"\n", "press #2"]]);
    assert_eq!(prompts.len(), 3, "the promise did not count");
    assert_eq!(site.did(), ["more"]);
}

#[test]
fn the_title_of_a_page_that_loads_proves_nothing() {
    let mut page = Site::new().read().unwrap();
    page[0].role = "Document".into();
    page[0].rect = Rect::new(0, 0, 100, 500);
    page[0].value = Some("https://wiki.example/Fern".into());
    let shown = |title, opened| super::chain::is_shown("fern", title, &page, opened);
    assert!(!shown("wiki.example/Fern - Google Chrome", true));
    assert!(shown("Fern - Wiki - Google Chrome", true));
    assert!(!shown("Error - Google Chrome", true), "the agent chose it");
    assert!(shown("Error - Google Chrome", false));
}

/// Needs a signed-in Claude Code CLI. It sends made-up pages only, and touches
/// no window: `cargo test -- --ignored model_live`.
#[test]
#[ignore]
fn model_live() {
    let model = bluemoon_llm::claude_code::ClaudeCode::new("haiku").unwrap();
    let models: Vec<Arc<dyn ModelProvider>> = vec![Arc::new(model)];
    for task in [
        "open the Wikipedia page about the Fern",
        "open the Wikipedia page about the Fern and then show its photos",
        "what is a Fern",
        "go to the page about the Fern, then send it to Ada",
    ] {
        std::thread::sleep(Duration::from_secs(4));
        let mut site = Site::new();
        let (_tx, rx) = std::sync::mpsc::channel();
        let stop = AtomicBool::new(false);
        println!("== {task}");
        let began = std::time::Instant::now();
        let work = run(&models, &mut site, task, &stop, &rx);
        let outcome = tokio::runtime::Runtime::new().unwrap().block_on(work);
        println!("{outcome:?} in {:?}: {:?}", began.elapsed(), site.did());
    }
}
