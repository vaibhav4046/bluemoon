//! Shows each state of the island, one after the other, for a visual check.
//! `cargo run -p bluemoon-overlay --example island`
//! Set `BLUEMOON_SHOW_IN_CAPTURE=1` to take screenshots.

#[cfg(windows)]
fn main() -> Result<(), String> {
    use bluemoon_overlay::{CompanionState as State, ModalRequest, Overlay};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const SHOW: Duration = Duration::from_millis(2500);
    const LONG: &str = "Open the sales report from last month, copy the total of each \
        region into a new sheet, sort the rows from high to low, and then save the \
        file in the Documents folder with the name summary";

    bluemoon_core::coord::init_dpi_awareness();
    let overlay = Overlay::start()?;
    // The stop square shows only when a stop flag is set.
    overlay.set_stop_flag(Arc::new(AtomicBool::new(false)));
    let start = Instant::now();
    let mark = |name: &str| println!("STATE {name} {}", start.elapsed().as_millis());

    for (name, state, text) in [
        ("idle", State::Idle, ""),
        ("listening", State::Listening, ""),
        (
            "live-words",
            State::Listening,
            "open Notepad and type hello",
        ),
        ("thinking", State::Thinking, ""),
        ("working", State::Working, "Opening Notepad"),
        ("done", State::Done, "Notepad is open"),
        ("error", State::Error, "No microphone. Connect one."),
        ("stopped", State::Paused, "Stopped"),
        ("long-text", State::Working, LONG),
    ] {
        mark(name);
        overlay.set_pill(state, text);
        overlay.set_caption(if name == "long-text" { LONG } else { "" });
        std::thread::sleep(SHOW);
    }

    overlay.set_caption("");
    overlay.set_pill(State::Paused, "");
    mark("confirm");
    overlay.ask_modal(
        ModalRequest::new("Delete the folder build", "You cannot undo this."),
        SHOW,
    );
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
