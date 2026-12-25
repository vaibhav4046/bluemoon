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
        self.note(format!("press {}", c.name))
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
        false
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
