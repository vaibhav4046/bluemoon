//! Show the island in each state. Use it to record screenshots and videos:
//! `BLUEMOON_SHOW_IN_CAPTURE=1 cargo run -p bluemoon-overlay --example moons`

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use bluemoon_overlay::{CompanionState, Overlay};
    use std::{thread::sleep, time::Duration};

    bluemoon_core::coord::init_dpi_awareness();
    let overlay = Overlay::start()?;
    for (state, text, ms) in [
        (CompanionState::Idle, "", 1200),
        (CompanionState::Listening, "", 1600),
        (CompanionState::Thinking, "", 1200),
        (CompanionState::Working, "Opening Notepad", 3200),
        (CompanionState::Done, "Note saved", 3200),
        (CompanionState::Idle, "", 1200),
    ] {
        println!("{}", state.as_str());
        overlay.set_pill(state, text);
        sleep(Duration::from_millis(ms));
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
