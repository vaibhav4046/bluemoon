//! The first read of the window in front starts while the person speaks. A
//! browser makes its list at the first question, and that can take seconds.
//! The result stays on this PC. A task takes it after its own questions.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bluemoon_core::winlist::WindowInfo;
use bluemoon_uia::UiaEngine;

/// A read of a window takes about this long at most.
pub const READ_LIMIT: Duration = Duration::from_secs(3);
/// After this time a page can be different also when nobody touched it.
const FRESH: Duration = Duration::from_secs(10);

/// What must be the same for the read to count: the window, its title, and
/// that nobody moved the mouse or pressed a key.
#[derive(Debug, Clone, PartialEq)]
struct Scene {
    window: isize,
    title: String,
    last_input: u32,
}

impl Scene {
    fn of(front: &WindowInfo) -> Self {
        Self {
            window: front.hwnd,
            title: front.title.clone(),
            last_input: last_input(),
        }
    }
}

struct Ahead {
    began: Instant,
    scene: Scene,
}

static AHEAD: parking_lot::Mutex<Option<Ahead>> = parking_lot::Mutex::new(None);

/// The tick of the last mouse move or key.
fn last_input() -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` has the size that it says.
    let _ = unsafe { GetLastInputInfo(&mut info) };
    info.dwTime
}

/// Start to read this window. The caller made sure that it is not hidden and
/// that the user agreed. It does not wait for the result.
pub fn start(front: &WindowInfo) {
    let engine: Arc<UiaEngine> = match UiaEngine::shared() {
        Ok(engine) => engine,
        Err(e) => return tracing::debug!("no read ahead: {e}"),
    };
    let ahead = Ahead {
        began: Instant::now(),
        scene: Scene::of(front),
    };
    *AHEAD.lock() = Some(ahead);
    engine.read_ahead(front.hwnd, READ_LIMIT);
}

/// When the read of this window began, if it still counts.
pub fn since(front: &WindowInfo) -> Option<Instant> {
    counts(AHEAD.lock().as_ref()?, &Scene::of(front))
}

fn counts(ahead: &Ahead, now: &Scene) -> Option<Instant> {
    (ahead.scene == *now && ahead.began.elapsed() < FRESH).then_some(ahead.began)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_counts_only_for_the_same_scene() {
        let scene = Scene {
            window: 7,
            title: "News".into(),
            last_input: 100,
        };
        let mut ahead = Ahead {
            began: Instant::now(),
            scene: scene.clone(),
        };
        assert_eq!(counts(&ahead, &scene), Some(ahead.began));
        for other in [
            Scene {
                window: 8,
                ..scene.clone()
            },
            Scene {
                title: "Mail".into(),
                ..scene.clone()
            },
            // The person scrolled or typed.
            Scene {
                last_input: 101,
                ..scene.clone()
            },
        ] {
            assert_eq!(counts(&ahead, &other), None);
        }
        if let Some(old) = Instant::now().checked_sub(FRESH) {
            ahead.began = old;
            assert_eq!(counts(&ahead, &scene), None);
        }
    }
}
