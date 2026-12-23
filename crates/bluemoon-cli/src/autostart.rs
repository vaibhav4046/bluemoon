//! "Start with Windows", off until the user switches it on. It is one value in
//! the `Run` list of this user. No service and no administrator rights.

use std::process::{Command, Stdio};

const LIST: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "BlueMoon";

/// "start with Windows" and "do not start with Windows".
pub fn parse(words: &str) -> Option<bool> {
    const ON: &[&str] = &[
        "start with windows",
        "open with windows",
        "start when windows starts",
        "open at login",
    ];
    const OFF: &[&str] = &[
        "do not start with windows",
        "dont start with windows",
        "stop starting with windows",
        "do not open at login",
    ];
    ON.contains(&words)
        .then_some(true)
        .or_else(|| OFF.contains(&words).then_some(false))
}

/// The line that Windows runs at login. As from the Start menu, the window
/// starts minimized.
fn start_line(program: &str) -> String {
    format!("cmd /c start \"Blue Moon\" /min \"{program}\" start --voice")
}

fn reg(args: &[&str]) -> std::io::Result<bool> {
    let mut command = Command::new("reg");
    command.args(args);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command.status()?.success())
}

pub fn is_on() -> bool {
    reg(&["query", LIST, "/v", NAME]).unwrap_or(false)
}

pub fn set(wanted: bool) -> Result<(), String> {
    let done = if wanted {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let line = start_line(&program.to_string_lossy());
        reg(&["add", LIST, "/v", NAME, "/t", "REG_SZ", "/d", &line, "/f"])
    } else if is_on() {
        reg(&["delete", LIST, "/v", NAME, "/f"])
    } else {
        Ok(true)
    };
    match done {
        Ok(true) => Ok(()),
        Ok(false) => Err("Windows did not accept the change.".into()),
        Err(e) => Err(format!("Windows did not accept the change: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_and_the_start_line() {
        assert_eq!(parse("start with windows"), Some(true));
        assert_eq!(parse("dont start with windows"), Some(false));
        assert_eq!(parse("start windows"), None);
        assert_eq!(
            start_line(r"C:\Program Files\Blue Moon\bluemoon.exe"),
            r#"cmd /c start "Blue Moon" /min "C:\Program Files\Blue Moon\bluemoon.exe" start --voice"#
        );
    }
}
