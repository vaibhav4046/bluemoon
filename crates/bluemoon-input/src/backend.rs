//! The Windows actuator: SendInput with Blue Moon's own event tag.
//!
//! Every injected event carries [`OUR_TAG`](crate::OUR_TAG) in `dwExtraInfo`
//! so the low-level hooks can tell the agent's input from the user's - that is
//! what makes "the user touched the mouse" reliable.

use crate::bezier::{sample_path, CursorProfile};
use crate::plan::{Held, InputOp};
use bluemoon_core::clipboard::{ClipboardBackend, SystemClipboard};
use bluemoon_core::coord::VirtualDesktop;
use bluemoon_core::types::MouseButton;

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};

use parking_lot::Mutex;

/// Absolute-coordinate normalization over the virtual desktop: 0..65535.
/// Pure, so it is unit-tested.
pub fn normalize_absolute(value: f64, origin: i32, span: i32) -> i32 {
    if span <= 1 {
        return 0;
    }
    let v = ((value - f64::from(origin)) * 65535.0 / f64::from(span - 1)).round();
    v.clamp(0.0, 65535.0) as i32
}

/// A Windows SendInput actuator with cursor animation and hold tracking.
pub struct DriveBackend {
    pub profile: CursorProfile,
    held: Mutex<Held>,
}

impl DriveBackend {
    pub fn new(profile: CursorProfile) -> Self {
        Self {
            profile,
            held: Mutex::new(Held::new()),
        }
    }

    /// Plan one command against the CURRENT held state (the plan updates it).
    pub fn plan_command(
        &self,
        cmd: &bluemoon_core::dsl::Command,
    ) -> Result<Vec<InputOp>, crate::plan::PlanError> {
        let mut held = self.held.lock();
        let mut pointer = current_pointer();
        crate::plan::plan(cmd, &mut held, &mut pointer)
    }

    /// What is held right now.
    pub fn held_names(&self) -> Vec<String> {
        self.held.lock().names()
    }

    /// Perform planned operations.
    pub fn execute(&self, ops: &[InputOp]) -> Result<(), String> {
        let mut rest = ops;
        while let Some((op, tail)) = rest.split_first() {
            let text: String = rest
                .iter()
                .map_while(|o| match o {
                    InputOp::Unicode(c) => Some(*c),
                    _ => None,
                })
                .collect();
            // A whole shortcut goes in one call, so no other key comes between.
            let keys: Vec<INPUT> = rest
                .iter()
                .map_while(|o| match o {
                    InputOp::KeyDown { key } => key_event(key, false).ok(),
                    InputOp::KeyUp { key } => key_event(key, true).ok(),
                    _ => None,
                })
                .collect();
            if keys.len() > 1 {
                send(&keys)?;
                rest = &rest[keys.len()..];
                continue;
            }
            let count = text.chars().count();
            // Keys arrive in order and leave the clipboard alone. Notepad is the
            // exception: see `needs_paste`.
            if count > 1 && needs_paste(&front_class()) && paste(&text).is_ok() {
                rest = &rest[count..];
            } else {
                self.execute_one(op)?;
                rest = tail;
            }
        }
        Ok(())
    }

    fn execute_one(&self, op: &InputOp) -> Result<(), String> {
        match op {
            InputOp::Move { x, y } => self.move_to(*x, *y),
            InputOp::MouseDown { button } => send_mouse(button_flags(*button, true), 0),
            InputOp::MouseUp { button } => send_mouse(button_flags(*button, false), 0),
            // Positive dy scrolls down; Windows wheel is positive up.
            InputOp::Wheel { dx, dy } => {
                if *dy != 0 {
                    send_mouse(MOUSEEVENTF_WHEEL, wheel_units(-dy))?;
                }
                if *dx != 0 {
                    send_mouse(MOUSEEVENTF_HWHEEL, wheel_units(*dx))?;
                }
                Ok(())
            }
            InputOp::KeyDown { key } => send_key(key, false),
            InputOp::KeyUp { key } => send_key(key, true),
            InputOp::Unicode(ch) => {
                let mut buf = [0u16; 2];
                for unit in ch.encode_utf16(&mut buf) {
                    send_unicode(*unit)?;
                }
                Ok(())
            }
            InputOp::Sleep { ms } => {
                std::thread::sleep(std::time::Duration::from_millis((*ms).min(10_000)));
                Ok(())
            }
        }
    }

    /// Let go of everything the agent holds. Returns what was released.
    pub fn release_all(&self) -> Result<Vec<String>, String> {
        let mut held = self.held.lock();
        let names = held.names();
        let ops = held.release_all_ops();
        drop(held);
        self.execute(&ops)?;
        Ok(names)
    }

    /// Animate the pointer to `(x, y)` according to the profile.
    fn move_to(&self, x: f64, y: f64) -> Result<(), String> {
        let vd = VirtualDesktop::current();
        let (sx, sy) = current_pointer().unwrap_or((0.0, 0.0));
        let dist = ((x - sx).powi(2) + (y - sy).powi(2)).sqrt();
        let steps = self.profile.steps(dist);
        let path = sample_path(sx, sy, x, y, steps);
        for (px, py) in path {
            let ax = normalize_absolute(px, vd.origin.x, vd.width);
            let ay = normalize_absolute(py, vd.origin.y, vd.height);
            send_mouse_raw(ax, ay)?;
            if steps > 0 {
                std::thread::sleep(std::time::Duration::from_millis(if steps > 8 {
                    6
                } else {
                    10
                }));
            }
        }
        Ok(())
    }
}

fn current_pointer() -> Option<(f64, f64)> {
    let mut p = POINT::default();
    // SAFETY: GetCursorPos writes into our stack POINT.
    unsafe { GetCursorPos(&mut p).ok()? };
    Some((f64::from(p.x), f64::from(p.y)))
}

fn button_flags(b: MouseButton, down: bool) -> MOUSE_EVENT_FLAGS {
    match (b, down) {
        (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    }
}

fn mouse_input(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: crate::OUR_TAG,
            },
        },
    }
}

fn send_mouse(flags: MOUSE_EVENT_FLAGS, data: u32) -> Result<(), String> {
    send(&[mouse_input(0, 0, data, flags)])
}

fn send_mouse_raw(ax: i32, ay: i32) -> Result<(), String> {
    send(&[mouse_input(
        ax,
        ay,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )])
}

fn key_input(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: crate::OUR_TAG,
            },
        },
    }
}

fn send_key(name: &str, up: bool) -> Result<(), String> {
    send(&[key_event(name, up)?])
}

fn key_event(name: &str, up: bool) -> Result<INPUT, String> {
    let vk = crate::keys::vk(name).ok_or_else(|| format!("unknown key {name:?}"))?;
    // SAFETY: MapVirtualKeyW is a pure mapping call.
    let scan = unsafe { MapVirtualKeyW(u32::from(vk.code), MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if vk.extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    Ok(key_input(VIRTUAL_KEY(vk.code), scan, flags))
}

fn send_unicode(unit: u16) -> Result<(), String> {
    let down = key_input(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE);
    let up = key_input(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
    send(&[down, up])
}

/// One wheel step is 120 units and moves about 120 pixels, so a pixel is a
/// unit. The limit stops a wrong number from a model at 30 steps.
fn wheel_units(pixels: i32) -> u32 {
    pixels.clamp(-3600, 3600) as u32
}

/// Windows 11 Notepad corrupts fast synthetic characters, so it gets a paste.
/// All other windows get keys. A paste in a busy browser can read the clipboard
/// after the old text returns, and then the wrong text arrives.
fn needs_paste(window_class: &str) -> bool {
    window_class == "Notepad"
}

/// The class name of the window in front. Empty when there is none.
fn front_class() -> String {
    let mut name = [0u16; 64];
    // SAFETY: the buffer is valid and the call writes at most its length.
    let len = unsafe { GetClassNameW(GetForegroundWindow(), &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)])
}

/// How long the target gets to read the clipboard before the old text returns.
const PASTE_SETTLE: std::time::Duration = std::time::Duration::from_millis(200);

/// Put text in the focused field through the clipboard.
/// The previous clipboard text returns afterwards.
fn paste(text: &str) -> Result<(), String> {
    let clipboard = SystemClipboard;
    let previous = clipboard.get_text().ok();
    clipboard.set_text(&text.replace("\r\n", "\n").replace('\n', "\r\n"))?;
    // One call: Windows puts no other key between these four, so V never
    // arrives without Ctrl.
    let chord = [
        key_event("control", false)?,
        key_event("v", false)?,
        key_event("v", true)?,
        key_event("control", true)?,
    ];
    if let Err(e) = send(&chord) {
        // No key stays down after a part of the chord.
        let _ = send_key("control", true);
        return Err(e);
    }
    std::thread::sleep(PASTE_SETTLE);
    match previous {
        Some(old) => clipboard.set_text(&old),
        None => Ok(()),
    }
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    // SAFETY: `inputs` is a valid slice of initialized INPUT structs.
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        return Err(format!(
            "SendInput failed ({sent}/{} events); the target window may be elevated (UIPI)",
            inputs.len()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroll_of_360_pixels_is_three_wheel_steps() {
        assert_eq!(wheel_units(360), 3 * 120);
        assert_eq!(wheel_units(-360) as i32, -360);
        assert_eq!(wheel_units(1_000_000), 3600);
    }

    #[test]
    fn only_notepad_gets_a_paste() {
        assert!(needs_paste("Notepad"));
        assert!(!needs_paste("Chrome_WidgetWin_1"));
        assert!(!needs_paste(""));
    }

    #[test]
    fn absolute_normalization_covers_the_span() {
        // Primary monitor origin 0, width 1920: both ends exact, middle near half.
        assert_eq!(normalize_absolute(0.0, 0, 1920), 0);
        assert_eq!(normalize_absolute(1919.0, 0, 1920), 65535);
        let mid = normalize_absolute(960.0, 0, 1920);
        assert!((mid - 32768).abs() <= 64, "mid {mid}");
    }

    #[test]
    fn absolute_normalization_handles_negative_origins() {
        // A monitor left of primary: origin -1920.
        assert_eq!(normalize_absolute(-1920.0, -1920, 1920), 0);
        assert_eq!(normalize_absolute(-1.0, -1920, 1920), 65535);
    }

    #[test]
    fn absolute_normalization_clamps_outside_points() {
        assert_eq!(normalize_absolute(-100.0, 0, 1920), 0);
        assert_eq!(normalize_absolute(5000.0, 0, 1920), 65535);
    }

    #[test]
    fn degenerate_span_is_zero() {
        assert_eq!(normalize_absolute(10.0, 0, 0), 0);
        assert_eq!(normalize_absolute(10.0, 0, 1), 0);
    }
}
