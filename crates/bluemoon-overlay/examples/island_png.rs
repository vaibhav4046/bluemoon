//! Draw each state of the island into PNG files. Nothing shows on the screen.
//! `cargo run -p bluemoon-overlay --example island_png -- <folder>`

#[cfg(windows)]
fn main() -> Result<(), String> {
    use bluemoon_overlay::overlay::question_line;
    use bluemoon_overlay::{render_png, CompanionState as State, StatusPill};

    const LONG: &str = "Open the sales report from last month, copy the total of each \
        region into a new sheet, sort the rows from high to low, and then save the \
        file in the Documents folder with the name summary.";

    let folder = std::env::args()
        .nth(1)
        .map(std::path::PathBuf::from)
        .ok_or("give a folder for the pictures")?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;

    let pill = |state, heard: &str, detail: &str, hint: &str| {
        let mut pill = StatusPill::new(state, detail);
        (pill.heard, pill.hint, pill.peek) = (heard.into(), hint.into(), true);
        pill
    };
    let stop = "Say \u{201c}stop\u{201d} to end.";
    let still = "Still working, 12 s. Say \u{201c}stop\u{201d} to end.";
    let send = question_line("Press \"Send\"? This sends a message.");
    let address = question_line(
        "Open accounts.google.com.security-check.verify-your-account.evil.ru/signin? \
         It looks like google.com, but it is a different site.",
    );
    let states = [
        ("01-idle", pill(State::Idle, "", "", "")),
        ("02-listening", pill(State::Listening, "", "", "")),
        ("03-thinking", pill(State::Thinking, "", "", "")),
        ("04-working-small", pill(State::Working, "", "", "")),
        (
            "05-heard",
            pill(State::Listening, "Open Notepad and type hello.", "", ""),
        ),
        ("06-heard-long", pill(State::Thinking, LONG, "", "")),
        (
            "07-working",
            pill(
                State::Working,
                "Open Notepad and type hello.",
                "Opening Notepad",
                "",
            ),
        ),
        (
            "08-stall",
            pill(
                State::Working,
                "Find my last invoice.",
                "Pressing Downloads",
                still,
            ),
        ),
        ("09-done", pill(State::Done, "", "Notepad is open", "")),
        (
            "10-error",
            pill(
                State::Error,
                "",
                "No microphone. Connect one, then say \u{201c}start listening\u{201d}.",
                "",
            ),
        ),
        ("11-question", pill(State::Waiting, "", &send, "")),
        (
            "12-question-address",
            pill(State::Waiting, "", &address, ""),
        ),
        (
            "13-robot-check",
            pill(State::Waiting, "", "Do the robot check. I will wait.", stop),
        ),
        ("14-stopped", pill(State::Paused, "", "Stopped", "")),
        (
            "15-not-english",
            pill(
                State::Done,
                "\u{0928}\u{094b}\u{091f}\u{092a}\u{0948}\u{0921} \u{0916}\u{094b}\u{0932}\u{094b}",
                "\u{30e1}\u{30e2}\u{5e33}\u{3092}\u{958b}\u{304d}\u{307e}\u{3057}\u{305f}",
                "",
            ),
        ),
    ];

    // The monitor in pixels and its scale.
    for (name, screen, scale) in [
        ("100", (1920, 1080), 1.0),
        ("150-4k", (3840, 2160), 1.5),
        ("200-4k", (3840, 2160), 2.0),
        ("300-4k", (3840, 2160), 3.0),
    ] {
        for (state, pill) in &states {
            let path = folder.join(format!("{state}@{name}.png"));
            render_png(std::slice::from_ref(pill), scale, screen, &path)?;
        }
        let all: Vec<StatusPill> = states.iter().map(|(_, p)| p.clone()).collect();
        let path = folder.join(format!("all@{name}.png"));
        let (w, h) = render_png(&all, scale, screen, &path)?;
        println!("{} ({w}x{h})", path.display());
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
