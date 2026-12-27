//! Work in ordinary programs and folders: file steps, dialogs, windows that
//! draw their own content, and programs that open late.

use super::*;
use bluemoon_core::types::Rect;
use parking_lot::Mutex;

struct Script(Mutex<Vec<&'static str>>, Mutex<Vec<String>>);

impl ModelProvider for Script {
    fn name(&self) -> &str {
        "script"
    }
    fn stream<'a>(
        &'a self,
        request: bluemoon_llm::ChatRequest,
    ) -> bluemoon_llm::provider::ItemStream<'a, Result<String, bluemoon_llm::ProviderError>> {
        let prompt = request.messages.last().map(|m| m.content.clone());
        self.1.lock().push(prompt.unwrap_or_default());
        let mut left = self.0.lock();
        let reply = if left.is_empty() {
            "look"
        } else {
            left.remove(0)
        };
        Box::pin(futures_util::stream::once(
            async move { Ok(reply.to_string()) },
        ))
    }
}

fn control(id: u32, role: &str, name: &str) -> UiaElement {
    UiaElement {
        id,
        role: role.into(),
        name: name.into(),
        value: None,
        automation_id: String::new(),
        ancestor: None,
        dialog: None,
        rect: Rect::new(10, 10 * id as i32, 80, 8),
        enabled: true,
        is_password: false,
        patterns: Vec::new(),
        runtime_id: vec![id as i32],
    }
}

/// A row of windows. Each press on "OK" shows the next one.
struct Programs {
    windows: Vec<(&'static str, Vec<UiaElement>)>,
    at: usize,
    app: &'static str,
    focus: (&'static str, &'static str),
    folder: Option<PathBuf>,
    /// Looks until the window of the opened program is there.
    late: usize,
    did: Vec<String>,
    /// The person takes the mouse during the press on this button.
    grabs: Option<(&'static str, Arc<AtomicBool>)>,
    agrees: bool,
}

impl Programs {
    fn new(windows: Vec<(&'static str, Vec<UiaElement>)>) -> Self {
        Self {
            windows,
            at: 0,
            app: "mspaint.exe",
            focus: ("Pane", "Drawing"),
            folder: None,
            late: 0,
            did: Vec::new(),
            grabs: None,
            agrees: false,
        }
    }

    fn note(&mut self, what: String) -> Result<(), String> {
        self.did.push(what);
        Ok(())
    }
}

impl Window for Programs {
    fn title(&self) -> String {
        self.windows[self.at].0.into()
    }
    fn handle(&self) -> isize {
        self.at as isize
    }
    fn app(&self) -> String {
        self.app.into()
    }
    fn folder(&mut self) -> Option<PathBuf> {
        self.folder.clone()
    }
    fn focused(&mut self) -> Option<(String, String)> {
        Some((self.focus.0.into(), self.focus.1.into()))
    }
    fn read(&mut self) -> Result<Vec<UiaElement>, String> {
        Ok(self.windows[self.at].1.clone())
    }
    fn set(&mut self, c: &UiaElement, text: &str) -> Result<(), String> {
        for old in self.windows[self.at].1.iter_mut().filter(|o| o.id == c.id) {
            old.value = Some(text.into());
        }
        self.note(format!("set {text}"))
    }
    fn type_over(&mut self, c: &UiaElement, text: &str) -> Result<(), String> {
        for old in self.windows[self.at].1.iter_mut() {
            if old.name == c.name {
                old.value = Some(text.into());
            }
        }
        self.note(format!("type {text}"))
    }
    fn press(&mut self, c: &UiaElement) -> Result<(), String> {
        if c.name == "OK" {
            self.at = (self.at + 1).min(self.windows.len() - 1);
        }
        self.note(format!("press {}", c.name))?;
        if let Some((_, stop)) = self.grabs.take_if(|(name, _)| *name == c.name) {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            return Err(STOPPED.into());
        }
        Ok(())
    }
    fn key(&mut self, chord: &str) -> Result<(), String> {
        self.note(format!("key {chord}"))
    }
    fn scroll(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn open(&mut self, name: &str) -> Result<(), String> {
        self.note(format!("open {name}"))
    }
    fn is_opening(&mut self) -> bool {
        if self.late > 0 {
            self.late -= 1;
            return true;
        }
        if self.did.last().is_some_and(|d| d.starts_with("open")) {
            self.at = self.windows.len() - 1;
        }
        false
    }
    fn confirm(&mut self, what: &str) -> bool {
        self.did.push(format!("asked: {what}"));
        self.agrees
    }
    fn settle(&mut self) {}
}

fn go(window: &mut dyn Window, task: &str, replies: &[&'static str]) -> (Outcome, Vec<String>) {
    let script = Arc::new(Script(Mutex::new(replies.to_vec()), Mutex::default()));
    let models: Vec<Arc<dyn ModelProvider>> = vec![script.clone()];
    let (_tx, rx) = std::sync::mpsc::channel();
    let stop = AtomicBool::new(false);
    let work = run(&models, window, task, &stop, &rx);
    let outcome = tokio::runtime::Runtime::new().unwrap().block_on(work);
    let prompts = script.1.lock().clone();
    (outcome, prompts)
}

fn files_window(folder: &std::path::Path) -> Programs {
    let items = vec![
        control(1, "ListItem", "a"),
        control(2, "ListItem", "b"),
        control(3, "Button", "New"),
    ];
    let mut window = Programs::new(vec![("Work - File Explorer", items)]);
    window.folder = Some(folder.to_path_buf());
    window.app = "explorer.exe";
    window
}

#[test]
fn a_file_step_is_checked_by_code_so_done_comes_in_the_same_answer() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "one").unwrap();
    let mut window = files_window(dir.path());
    let reply = "folder \"Old\"\nwrite \"new.csv\" \"x,1\\ny,2\"\ndone \"Both are made\"";
    let (outcome, prompts) = go(&mut window, "make a folder and a file", &[reply]);
    assert_eq!(outcome, Outcome::Done("Both are made".into()));
    assert!(dir.path().join("Old").is_dir());
    assert!(
        prompts[0].contains("\"a.txt\""),
        "the model sees the true names: {}",
        prompts[0]
    );
    assert!(window.did.is_empty(), "no click: {:?}", window.did);
}

#[test]
fn a_file_step_that_fails_stops_the_lines_after_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "one").unwrap();
    let mut window = files_window(dir.path());
    let first = "write \"a.txt\" \"lost\"\nfolder \"Old\"\ndone \"ok\"";
    let (_, prompts) = go(&mut window, "make a folder", &[first, "done \"no\""]);
    assert!(prompts[1].contains("nothing is replaced"), "{}", prompts[1]);
    assert!(!dir.path().join("Old").exists());
    let kept = std::fs::read_to_string(dir.path().join("a.txt")).unwrap();
    assert_eq!(kept, "one");

    // In another window there is no folder, so nothing can happen.
    let mut other = Programs::new(vec![(
        "Notes",
        vec![
            control(1, "Edit", "Text"),
            control(2, "Button", "a"),
            control(3, "Button", "b"),
        ],
    )]);
    let (_, prompts) = go(
        &mut other,
        "make a folder",
        &["folder \"Old\"", "done \"\""],
    );
    assert!(prompts[1].contains("only while a folder"), "{}", prompts[1]);
}

#[test]
fn the_model_reads_a_file_before_it_can_say_done() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("prices.csv"), "tea,5").unwrap();
    let mut window = files_window(dir.path());
    let replies = ["read \"prices\"\ndone \"guess\"", "done \"Tea costs 5\""];
    let (outcome, prompts) = go(&mut window, "what is in the prices file", &replies);
    assert_eq!(outcome, Outcome::Done("Tea costs 5".into()));
    assert!(prompts[1].contains("tea,5"), "{}", prompts[1]);
}

#[test]
fn a_file_gets_a_new_text_only_when_it_was_read_and_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("prices.csv");
    std::fs::write(&file, "tea,9\nmilk,2").unwrap();
    let write = "write \"prices.csv\" \"milk,2\\ntea,9\"";
    let read = "read \"prices.csv\"";
    let blind: &'static str = Box::leak(format!("{read}\n{write}").into_boxed_str());
    for (task, answers, why) in [
        ("sort the prices file", vec![write], "First: read"),
        // The model did not see the text when it wrote this answer.
        ("sort the prices file", vec![blind], "First: read"),
        ("show the prices", vec![read, write], "did not ask"),
    ] {
        let mut window = files_window(dir.path());
        let answers = [answers, vec!["done \"\""]].concat();
        let (_, prompts) = go(&mut window, task, &answers);
        let last = prompts.last().unwrap();
        assert!(last.contains(why), "{task}: {last}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "tea,9\nmilk,2");
    }
}

#[test]
fn an_ok_button_of_the_next_dialog_is_not_a_repeat() {
    let dialog = || {
        vec![
            control(1, "Text", "Choose"),
            control(2, "Button", "Help"),
            control(3, "Button", "OK"),
        ]
    };
    let mut window = Programs::new(vec![
        ("Import", dialog()),
        ("Sort", dialog()),
        ("Table", dialog()),
    ]);
    let replies = ["press #3", "press #3", "done \"ok\""];
    go(&mut window, "sort the table", &replies);
    assert_eq!(window.did, ["press OK", "press OK"]);
}

#[test]
fn a_task_with_many_dialogs_is_not_cut_off() {
    let steps: Vec<(&'static str, Vec<UiaElement>)> = (0..16)
        .map(|n| {
            let title: &'static str = Box::leak(format!("Step {n}").into_boxed_str());
            let list = vec![
                control(1, "Text", title),
                control(2, "Button", "Help"),
                control(3, "Button", "OK"),
            ];
            (title, list)
        })
        .collect();
    let mut window = Programs::new(steps);
    let mut replies = vec!["press #3"; 15];
    replies.push("done \"ok\"");
    let (outcome, _) = go(&mut window, "finish the setup", &replies);
    assert_eq!(outcome, Outcome::Done("ok".into()));
}

fn frame() -> Vec<UiaElement> {
    vec![
        control(1, "TitleBar", "Scene"),
        control(2, "Button", "Minimize"),
        control(3, "Button", "Maximize"),
        control(4, "Button", "Close"),
    ]
}

#[test]
fn a_program_that_draws_itself_needs_eyes_until_something_changed() {
    let start = vec![
        control(1, "Edit", "Search"),
        control(2, "Button", "New"),
        control(3, "Button", "a"),
    ];
    let mut window = Programs::new(vec![("Desktop", start.clone()), ("Scene", frame())]);
    window.late = 3;
    let (outcome, prompts) = go(&mut window, "draw a circle", &["open \"Scene\""]);
    assert!(matches!(outcome, Outcome::NeedsEyes(_)), "{outcome:?}");
    assert_eq!(
        (window.late, prompts.len()),
        (0, 1),
        "it waits, then it looks"
    );

    let mut window = Programs::new(vec![("Desktop", start), ("Scene", frame())]);
    let replies = ["set #1 \"x\"", "open \"Scene\"", "done \"\""];
    let (outcome, _) = go(&mut window, "draw a circle", &replies);
    assert!(!matches!(outcome, Outcome::NeedsEyes(_)), "{outcome:?}");
}

#[test]
fn a_small_question_is_not_a_drawing() {
    let mut question = frame();
    question.push(control(5, "Button", "OK"));
    assert!(draws_itself(&frame()) && !draws_itself(&question));
}

#[test]
fn single_letters_are_commands_only_in_a_drawing() {
    let mut window = Programs::new(vec![("Scene", frame())]);
    for chord in ["g", "shift+a", "x", "6", "period", "-"] {
        assert!(is_drawing_key(chord, &mut window), "{chord}");
        assert!(!sends_or_destroys(chord, &mut window), "{chord}");
    }
    for chord in [
        "alt+a",
        "win",
        "shift+delete",
        "ctrl+shift+a",
        "f1",
        "space",
    ] {
        assert!(!is_drawing_key(chord, &mut window), "{chord}");
    }
    let asks = |change: &dyn Fn(&mut Programs)| {
        let mut window = Programs::new(vec![("Scene", frame())]);
        change(&mut window);
        assert!(sends_or_destroys("shift+a", &mut window));
    };
    for role in ["Edit", "Document", "ListItem", "Button", "Tree"] {
        asks(&|w| w.focus = (role, ""));
    }
    for app in [
        "chrome.exe",
        "windowsterminal.exe",
        "outlook.exe",
        "cmd.exe",
        "virtualboxvm.exe",
        "vmware.exe",
        "mstsc.exe",
        "unknown viewer.exe",
        "",
    ] {
        asks(&|w| w.app = app);
    }
    for title in ["Inbox - Mail", "Page - Google Chrome", "Windows PowerShell"] {
        asks(&|w| w.windows[0].0 = title);
    }
    asks(&|w| w.windows[0].1.push(control(9, "Button", "Yes")));
}

#[test]
fn a_file_that_runs_asks_before_it_opens() {
    let asked = |app: &'static str, name: &str| {
        let list = vec![
            control(1, "ListItem", name),
            control(2, "Button", "a"),
            control(3, "Button", "b"),
        ];
        let mut window = Programs::new(vec![("Work", list)]);
        window.app = app;
        go(&mut window, "open it", &["dbl #1", "done \"\""]);
        window.did.iter().any(|d| d.starts_with("asked"))
    };
    for name in ["photo.scr", "run.com", "tool.py"] {
        assert!(asked("explorer.exe", name), "{name}");
    }
    assert!(!asked("explorer.exe", "photo.png"));
    // A bookmark with an address is no program.
    assert!(!asked("chrome.exe", "github.com"));
}

#[test]
fn a_combo_box_that_keeps_its_old_option_is_not_changed() {
    let with = |mut c: UiaElement, value: &str| {
        c.value = Some(value.into());
        c
    };
    let combo = with(control(1, "ComboBox", "Column"), "item");
    let mut inner = with(control(2, "Edit", "Column"), "item");
    inner.rect = combo.rect;
    let list = vec![combo, inner, control(3, "Button", "Help")];
    let mut window = Programs::new(vec![("Sort", list)]);
    let replies = ["pick #1 \"price\"", "done \"ok\""];
    let (_, prompts) = go(&mut window, "sort by price", &replies);
    assert_eq!(window.did, ["set price", "type price"], "the second way");
    assert!(prompts[1].contains("it shows this now"), "{}", prompts[1]);
}

#[test]
fn the_end_of_a_long_document_is_in_the_text() {
    let long: String = (0..2000).map(|n| format!("line {n}\n")).collect();
    let text = tidy(&long, true);
    assert!(text.starts_with("line 0\n") && text.ends_with("line 1999"));
    assert!(text.contains("not shown") && text.chars().count() < 3600);
    assert!(!tidy(&long, false).contains("line 1999"));
}

/// A page with a text in a link. The text itself does not react.
struct Page {
    title: &'static str,
    controls: Vec<UiaElement>,
    /// The control that holds the text.
    holder: Option<UiaElement>,
    /// What a new read shows after the first one.
    late: Vec<UiaElement>,
    /// The title that the page gets after this many reads.
    late_title: Option<(usize, &'static str)>,
    reads: usize,
    did: Vec<String>,
    /// What a press on a list box shows.
    menu: Vec<UiaElement>,
}

impl Page {
    fn new(controls: Vec<UiaElement>) -> Self {
        Self {
            title: "Results",
            controls,
            holder: None,
            late: Vec::new(),
            late_title: None,
            reads: 0,
            did: Vec::new(),
            menu: Vec::new(),
        }
    }
}

impl Window for Page {
    fn title(&self) -> String {
        self.title.into()
    }
    fn read(&mut self) -> Result<Vec<UiaElement>, String> {
        let now = self.controls.clone();
        self.controls.append(&mut self.late);
        self.reads += 1;
        if let Some((_, title)) = self.late_title.filter(|(n, _)| self.reads > *n) {
            self.title = title;
        }
        Ok(now)
    }
    fn holder(&mut self, _: &UiaElement) -> Option<UiaElement> {
        self.holder.clone()
    }
    fn set(&mut self, _: &UiaElement, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn type_over(&mut self, _: &UiaElement, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn press(&mut self, c: &UiaElement) -> Result<(), String> {
        self.did.push(format!("press {} {}", c.role, c.name));
        // A list opens, and a press on an option puts it in the box.
        if c.role == "ComboBox" {
            self.controls.append(&mut self.menu);
        }
        if c.role == "ListItem" {
            for box_ in self.controls.iter_mut().filter(|b| b.role == "ComboBox") {
                box_.value = Some(c.name.clone());
            }
        }
        Ok(())
    }
    fn key(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn scroll(&mut self, _: bool) -> Result<(), String> {
        self.did.push("scroll".into());
        Ok(())
    }
    fn open(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn confirm(&mut self, what: &str) -> bool {
        self.did.push(format!("asked: {what}"));
        false
    }
    fn settle(&mut self) {}
}

#[test]
fn a_list_that_takes_no_text_is_opened_and_its_option_pressed() {
    let mut number = control(1, "ComboBox", "Number");
    number.value = Some("Open this select menu".into());
    let page_text = control(5, "Text", "Pick your number");
    let mut page = Page::new(vec![number, control(2, "Button", "Send it"), page_text]);
    page.menu = vec![
        control(3, "ListItem", "Three"),
        control(4, "ListItem", "Four"),
    ];
    let replies = ["pick #1 \"3\"", "done \"ok\""];
    let (outcome, prompts) = go(&mut page, "choose 3 as the number", &replies);
    assert_eq!(
        page.did,
        ["press ComboBox Number", "press ListItem Three"],
        "{outcome:?} {prompts:?}"
    );
    assert!(same_option("3", "Three") && same_option("Large", "large"));
    assert!(!same_option("3", "Thirteen") && !same_option("", ""));
    assert!(!same_option("5", "-5"));
}

fn results() -> Vec<UiaElement> {
    vec![
        control(1, "Text", "A quiet film"),
        control(2, "Button", "Help"),
        control(3, "Button", "Menu"),
    ]
}

#[test]
fn a_press_on_a_text_goes_to_the_link_that_holds_it() {
    let mut page = Page::new(results());
    page.holder = Some(control(1, "Hyperlink", "A quiet film, 3 hours"));
    let replies = ["press #1", "press #1", "again #1", "done \"ok\""];
    let (_, prompts) = go(&mut page, "play the film", &replies);
    let press = "press Hyperlink A quiet film, 3 hours";
    assert_eq!(page.did[0], press);
    // A link that opened nothing did not "work", and that is no success.
    assert!(prompts[2].contains("opened no page yet"), "{}", prompts[2]);
    // With no link around it, the text gets the press as before.
    let mut page = Page::new(results());
    go(&mut page, "play the film", &["press #1", "done \"ok\""]);
    assert_eq!(page.did, ["press Text A quiet film"]);
}

#[test]
fn the_question_before_a_risky_press_knows_both_names() {
    for (text, link) in [("Next", "Buy now"), ("Buy now", "Item 3")] {
        let mut list = results();
        list[0].name = text.into();
        let mut page = Page::new(list);
        page.holder = Some(control(1, "Button", link));
        let (outcome, _) = go(&mut page, "go on", &["press #1"]);
        assert!(matches!(outcome, Outcome::Stopped(_)), "{outcome:?}");
        assert_eq!(page.did.len(), 1, "{:?}", page.did);
        assert!(page.did[0].contains("Press \"Buy now\""), "{:?}", page.did);
    }
}

#[test]
fn a_named_control_that_came_late_is_found_in_the_same_turn() {
    let mut page = Page::new(results());
    page.late = vec![control(4, "Button", "Order: newest")];
    let replies = ["press button \"Order: newest\"", "done \"ok\""];
    go(&mut page, "show the newest", &replies);
    assert_eq!(page.did, ["press Button Order: newest"]);
}

#[test]
fn a_proof_that_came_while_the_model_wrote_is_taken() {
    let mut page = Page::new(results());
    let replies = ["press #2", "done \"It is open\" if \"quiet film\""];
    // The fourth read is the look before the second question.
    page.late_title = Some((4, "A quiet film"));
    let (outcome, prompts) = go(&mut page, "open the quiet film help", &replies);
    assert_eq!(outcome, Outcome::Done("It is open".into()));
    assert_eq!(prompts.len(), 2);
    assert!(prompts[1].contains("Window: Results"), "the old title");
}

#[test]
fn a_scroll_that_moves_nothing_is_told_and_a_full_list_too() {
    let mut page = Page::new(results());
    let (_, prompts) = go(&mut page, "sort it", &["scroll up", "done \"ok\""]);
    assert!(
        prompts[1].contains("the top of the window"),
        "{}",
        prompts[1]
    );
    assert!(!prompts[1].contains("more controls than this list"));
    let many = (1..=MAX_CONTROLS as u32).map(|n| control(n, "Button", "x"));
    let mut page = Page::new(many.collect());
    let (_, prompts) = go(&mut page, "sort it", &["done \"ok\""]);
    assert!(prompts[0].contains("more controls than this list"));
}

#[test]
fn a_press_under_a_cookie_panel_points_to_the_button_that_refuses() {
    let refuse = "Reject the use of cookies and other data";
    let mut page = Page::new(vec![
        control(1, "Hyperlink", "First video"),
        control(2, "Button", refuse),
        control(3, "Button", "Accept all"),
    ]);
    let (_, prompts) = go(&mut page, "play it", &["press 1", "done \"ok\""]);
    assert!(!prompts[0].contains("cookie panel"), "{}", prompts[0]);
    assert!(prompts[1].contains("First: press 2"), "{}", prompts[1]);
    // Without a panel nothing is said.
    let mut page = Page::new(vec![
        control(1, "Hyperlink", "First video"),
        control(2, "Button", "Reject offer"),
    ]);
    let (_, prompts) = go(&mut page, "play it", &["press 1", "done \"ok\""]);
    assert!(prompts.iter().all(|p| !p.contains("cookie panel")));
}

#[test]
fn a_cookie_panel_is_refused_at_once_with_no_model() {
    let panel = || {
        vec![
            control(1, "Hyperlink", "First video"),
            control(2, "Button", "Reject all"),
            control(3, "Button", "Accept all"),
        ]
    };
    let mut page = Page::new(panel());
    page.title = "Videos - Google Chrome";
    let (_, prompts) = go(&mut page, "play it", &["press 1", "done \"ok\""]);
    assert_eq!(
        page.did.iter().filter(|p| p.contains("Reject all")).count(),
        1
    );
    assert!(prompts.len() <= 2, "{}", prompts.len());
    // Not in a program, and not when the task is about cookies.
    let mut program = Page::new(panel());
    go(&mut program, "play it", &["done \"ok\""]);
    assert!(program.did.is_empty(), "{:?}", program.did);
    let mut page = Page::new(panel());
    page.title = "Videos - Google Chrome";
    go(&mut page, "accept the cookies", &["done \"ok\""]);
    assert!(page.did.is_empty(), "{:?}", page.did);
}

/// Run a task that the person interrupts, then let it go on.
fn go_twice(window: &mut Programs, name: &'static str, replies: &[&'static str]) -> Vec<String> {
    let stop = Arc::new(AtomicBool::new(false));
    window.grabs = Some((name, stop.clone()));
    window.agrees = true;
    let script = Arc::new(Script(Mutex::new(replies.to_vec()), Mutex::default()));
    let models: Vec<Arc<dyn ModelProvider>> = vec![script.clone()];
    let (_tx, rx) = std::sync::mpsc::channel();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut kept = Kept::default();
    let first = go_on(&models, window, "send it", &mut kept, &stop, &rx);
    assert_eq!(runtime.block_on(first), Outcome::Stopped("Stopped.".into()));
    stop.store(false, std::sync::atomic::Ordering::SeqCst);
    kept.go_on();
    let _ = runtime.block_on(go_on(&models, window, "send it", &mut kept, &stop, &rx));
    let prompts = script.1.lock().clone();
    prompts
}

fn form() -> Programs {
    let items = vec![
        control(1, "Button", "Preview"),
        control(2, "Button", "Submit"),
        control(3, "Button", "Zoom"),
    ];
    Programs::new(vec![("Form", items)])
}

#[test]
fn a_task_that_goes_on_does_no_step_again() {
    // "Submit" can have worked before the person took the mouse.
    let mut window = form();
    let prompts = go_twice(
        &mut window,
        "Submit",
        &[
            "press 1",
            "press 2",
            "press 1\npress 2",
            "done \"ok\"",
            "done \"ok\"",
        ],
    );
    let presses = |name: &str| window.did.iter().filter(|d| *d == name).count();
    assert_eq!(presses("press Preview"), 1, "{:?}", window.did);
    assert_eq!(presses("press Submit"), 1, "{:?}", window.did);
    assert!(prompts[2].contains("wants you to go on"), "{}", prompts[2]);
    assert!(
        prompts[2].contains("not known if it worked"),
        "{}",
        prompts[2]
    );
    assert!(prompts[2].contains("Press(1)"), "{}", prompts[2]);
}

#[test]
fn a_harmless_step_that_was_stopped_can_run_again() {
    let mut window = form();
    go_twice(
        &mut window,
        "Zoom",
        &["press 3", "again 3", "done \"ok\"", "done \"ok\""],
    );
    let zooms = window.did.iter().filter(|d| *d == "press Zoom").count();
    assert_eq!(zooms, 2, "{:?}", window.did);
}

/// Needs a signed-in Claude Code CLI. It puts one small file into the Recycle
/// Bin: `cargo test -- --ignored sort_model_live`.
#[cfg(windows)]
#[test]
#[ignore]
fn sort_model_live() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fruit.csv");
    std::fs::write(
        &file,
        "fruit,weight\r\nfig,40\r\nplum,7\r\npear,120\r\nkiwi,65\r\n",
    )
    .unwrap();
    let mut window = files_window(dir.path());
    let model = bluemoon_llm::claude_code::ClaudeCode::new("haiku").unwrap();
    let models: Vec<Arc<dyn ModelProvider>> = vec![Arc::new(model)];
    let (_tx, rx) = std::sync::mpsc::channel();
    let stop = AtomicBool::new(false);
    let task = "sort the fruit file by weight from high to low and save it";
    let work = run(&models, &mut window, task, &stop, &rx);
    let outcome = tokio::runtime::Runtime::new().unwrap().block_on(work);
    println!("{outcome:?}\n{}", std::fs::read_to_string(&file).unwrap());
}

#[test]
fn a_model_knows_when_a_picture_is_not_possible() {
    let mut page = Page::new(results());
    let (_, prompts) = go(&mut page, "sort it", &["press #2", "done \"ok\""]);
    assert!(!prompts[0].contains("look is not possible"));
    assert!(
        prompts[1].contains("look is not possible"),
        "{}",
        prompts[1]
    );
}

#[test]
fn a_reply_text_keeps_its_own_question() {
    let mut list = results();
    list[0].name = "Reply".into();
    let mut field = control(4, "Edit", "Your answer");
    field.value = Some("I agree".into());
    list.push(field);
    let mut page = Page::new(list);
    page.holder = Some(control(1, "Button", "Reply to Ana"));
    go(&mut page, "answer Ana", &["press #1"]);
    assert!(page.did[0].starts_with("asked"), "{:?}", page.did);
}
