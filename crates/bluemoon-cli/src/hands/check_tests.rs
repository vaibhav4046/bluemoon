//! A form with a robot check after "Submit", and a clock that only moves when
//! the agent waits.

use super::super::{run, Outcome};
use super::*;
use bluemoon_core::types::Rect;
use bluemoon_llm::ModelProvider;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;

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

fn control(id: u32, role: &str, name: &str, value: Option<&str>) -> UiaElement {
    UiaElement {
        id,
        role: role.into(),
        name: name.into(),
        value: value.map(str::to_string),
        automation_id: String::new(),
        ancestor: None,
        dialog: None,
        rect: Rect::new(10, 20 * id as i32, 80, 10),
        enabled: true,
        is_password: false,
        patterns: Vec::new(),
        runtime_id: vec![id as i32],
    }
}

struct Page {
    began: Instant,
    clock: Duration,
    /// A press on "Submit" brings the check.
    pressed: Vec<String>,
    check_from: Option<Duration>,
    /// How long the person needs. `None`: the check stays.
    person_needs: Option<Duration>,
    /// Another window is in front until this time.
    away_until: Duration,
    stop_at: Option<Duration>,
    stop: Arc<AtomicBool>,
    hand_overs: u32,
    shown: Vec<(CompanionState, String)>,
}

impl Page {
    fn new(person_needs: Option<u64>) -> Self {
        Self {
            began: Instant::now(),
            clock: Duration::ZERO,
            pressed: Vec::new(),
            check_from: None,
            person_needs: person_needs.map(Duration::from_secs),
            away_until: Duration::ZERO,
            stop_at: None,
            stop: Arc::default(),
            hand_overs: 0,
            shown: Vec::new(),
        }
    }

    fn has_check(&self) -> bool {
        self.check_from.is_some_and(|from| {
            self.person_needs
                .is_none_or(|needs| self.clock < from + needs)
        })
    }
}

impl Window for Page {
    fn title(&self) -> String {
        "Form".into()
    }
    fn read(&mut self) -> Result<Vec<UiaElement>, String> {
        if self.clock < self.away_until {
            return Err(super::super::WINDOW_CHANGED.into());
        }
        // After the check the page is new: the button has another number.
        let id = if self.check_from.is_some() { 7 } else { 1 };
        let mut controls = vec![
            control(id, "Button", "Submit", None),
            control(2, "Edit", "Name", Some("")),
            control(3, "Text", "Fill in the form", None),
        ];
        if self.has_check() {
            controls.push(control(4, "CheckBox", "I'm not a robot", Some("off")));
        }
        Ok(controls)
    }
    fn set(&mut self, _: &UiaElement, _: &str) -> Result<(), String> {
        panic!("wrote on the page");
    }
    fn type_over(&mut self, _: &UiaElement, _: &str) -> Result<(), String> {
        panic!("typed on the page");
    }
    fn press(&mut self, c: &UiaElement) -> Result<(), String> {
        assert!(!self.has_check(), "pressed while the check is there");
        self.pressed.push(c.name.clone());
        self.check_from = Some(self.clock);
        Ok(())
    }
    fn key(&mut self, _: &str) -> Result<(), String> {
        panic!("a key on the page");
    }
    fn scroll(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn open(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn confirm(&mut self, _: &str) -> bool {
        true
    }
    fn settle(&mut self) {}
    fn show(&mut self, state: CompanionState, text: &str) {
        self.shown.push((state, text.into()));
    }
    fn hand_over(&mut self, is_waiting: bool) {
        self.hand_overs += u32::from(!is_waiting);
    }
    fn hand_overs(&self) -> u32 {
        self.hand_overs
    }
    fn now(&mut self) -> Instant {
        self.began + self.clock
    }
    fn nap(&mut self, time: Duration) {
        self.clock += time;
        if self.stop_at.is_some_and(|at| self.clock >= at) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }
}

fn go(page: &mut Page, replies: &[&'static str]) -> (Outcome, Vec<String>) {
    let script = Arc::new(Script(Mutex::new(replies.to_vec()), Mutex::default()));
    let models: Vec<Arc<dyn ModelProvider>> = vec![script.clone()];
    let (_tx, rx) = std::sync::mpsc::channel();
    let stop = page.stop.clone();
    let outcome = tokio::runtime::Runtime::new().unwrap().block_on(run(
        &models,
        page,
        "submit the form",
        &stop,
        &rx,
    ));
    let prompts = script.1.lock().clone();
    (outcome, prompts)
}

#[test]
fn the_same_task_waits_for_the_person_and_goes_on() {
    let mut page = Page::new(Some(20));
    let (outcome, prompts) = go(&mut page, &["press #1", "done sent"]);
    assert_eq!(outcome, Outcome::Done("sent".into()));
    assert_eq!(page.pressed, ["Submit"]);
    assert_eq!(page.hand_overs, 1);
    assert!(page.clock >= Duration::from_secs(20), "{:?}", page.clock);
    assert!(page
        .shown
        .contains(&(CompanionState::Waiting, DO_CHECK.into())));
    // The history stays, and the model hears of the check.
    let last = prompts.last().unwrap();
    assert!(last.contains("Press(1)"), "{last}");
    assert!(last.contains("The person did the robot check"), "{last}");
}

#[test]
fn what_was_pressed_before_the_check_is_not_pressed_again() {
    let mut page = Page::new(Some(5));
    // The new page shows the button with another number and at any place.
    let (outcome, prompts) = go(
        &mut page,
        &["press #1", "press #7", "again #7", "done sent"],
    );
    assert_eq!(page.pressed, ["Submit"]);
    assert!(prompts
        .iter()
        .any(|p| p.contains("pressed before the person took part")));
    assert!(!matches!(outcome, Outcome::NeedsEyes(_)), "{outcome:?}");
}

#[test]
fn a_check_that_stays_ends_the_task_after_three_minutes() {
    let mut page = Page::new(None);
    let (outcome, prompts) = go(&mut page, &["press #1", "press #7"]);
    assert_eq!(outcome, Outcome::Stopped(CHECK_TIMED_OUT.into()));
    assert_eq!(page.pressed, ["Submit"]);
    assert_eq!(prompts.len(), 1);
    assert!(page.clock >= CHECK_WAIT, "{:?}", page.clock);
    assert!(page.clock < CHECK_WAIT + Duration::from_secs(5));
    assert_eq!(page.hand_overs, 1, "the island is free again");
}

#[test]
fn a_stop_ends_the_wait_at_once() {
    let mut page = Page::new(None);
    page.stop_at = Some(Duration::from_millis(2500));
    let (outcome, _) = go(&mut page, &["press #1"]);
    assert_eq!(outcome, Outcome::Stopped("Stopped.".into()));
    assert!(page.clock < Duration::from_secs(3), "{:?}", page.clock);
}

#[test]
fn the_task_goes_on_only_in_its_own_window() {
    let mut page = Page::new(Some(5));
    page.check_from = Some(Duration::ZERO);
    let stop = AtomicBool::new(false);
    // The check is done at 5 s, but another window is in front until 40 s.
    page.away_until = Duration::from_secs(40);
    let found = wait_for_person(&mut page, &stop);
    assert!(found.is_ok_and(|c| !is_check("Form", &c)));
    assert!(page.clock >= Duration::from_secs(40), "{:?}", page.clock);
}
