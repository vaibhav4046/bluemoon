//! A check for robots is for the person. The task that runs waits, with all its
//! history, until the check is gone. It never touches the check.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bluemoon_overlay::CompanionState;
use bluemoon_uia::UiaElement;

use super::{chain, has_page, Window, FEWEST_CONTROLS, STOPPED};

/// What the island says while the task waits.
pub(crate) const DO_CHECK: &str = "Do the robot check. I will wait.";
/// What Blue Moon says when nobody did the check.
pub(crate) const CHECK_TIMED_OUT: &str = "Robot check not done. I stopped.";
/// The person gets this long.
pub(crate) const CHECK_WAIT: Duration = Duration::from_secs(180);
/// A stop is seen this quickly. Ten of these pass between two looks.
const NAP: Duration = Duration::from_millis(100);

fn is_check(title: &str, controls: &[UiaElement]) -> bool {
    let seen = controls
        .iter()
        .map(|c| (c.role.as_str(), c.name.as_str(), c.value.as_deref()));
    bluemoon_safety::target::is_human_check(title, seen)
}

/// Read the window. When it asks for a check, wait here for the person, and
/// give the controls of the window after it.
pub(super) fn read_window(
    window: &mut dyn Window,
    stop: &AtomicBool,
) -> Result<Vec<UiaElement>, String> {
    let controls = window.read()?;
    if !is_check(&window.title(), &controls) {
        return Ok(controls);
    }
    wait_for_person(window, stop)
}

fn wait_for_person(window: &mut dyn Window, stop: &AtomicBool) -> Result<Vec<UiaElement>, String> {
    window.hand_over(true);
    window.show(CompanionState::Waiting, DO_CHECK);
    let found = {
        // The mouse and keys are for the check now. Esc twice still stops.
        let _hands = crate::guard::the_persons_turn();
        look_until_gone(window, stop)
    };
    window.hand_over(false);
    if found.is_ok() {
        window.show(CompanionState::Working, "Check done. Going on");
    }
    found
}

/// One look each second. Two looks in a row without the check: a page that is
/// on its way has no controls for a moment.
fn look_until_gone(window: &mut dyn Window, stop: &AtomicBool) -> Result<Vec<UiaElement>, String> {
    let began = window.now();
    let mut was_gone = false;
    loop {
        for _ in 0..10 {
            if stop.load(Ordering::SeqCst) {
                return Err(STOPPED.into());
            }
            window.nap(NAP);
        }
        // The read fails while another window is in front: then wait on.
        let read = window.read().ok();
        let title = window.title();
        let gone = read.filter(|controls| {
            controls.len() >= FEWEST_CONTROLS
                && !is_check(&title, controls)
                && has_page(&title, controls)
                && !chain::is_loading(&title)
        });
        match gone {
            Some(controls) if was_gone => return Ok(controls),
            other => was_gone = other.is_some(),
        }
        if window.now().duration_since(began) >= CHECK_WAIT {
            return Err(CHECK_TIMED_OUT.into());
        }
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
