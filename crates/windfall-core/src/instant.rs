//! Instant commands: deterministic phrases that never call a model.
//!
//! Matched before the planner runs, then dispatched through the exact same
//! safety gate and mode as any model-written line. All matching is pure and
//! sub-millisecond.

use serde_json::Value;

/// Notches per "scroll down" step, in pixels.
pub const NOTCH_PX: i32 = 120;
/// How long `again` may replay a scroll.
pub const REPEAT_WINDOW_MS: u64 = 15_000;

/// What a instant phrase needs to know about the screen.
#[derive(Debug, Clone, Copy, Default)]
pub struct InstantCtx {
    /// Frame size in pixels, when a screenshot exists.
    pub frame: Option<(u32, u32)>,
    /// Pointer position in frame pixels, when known.
    pub pointer: Option<(f64, f64)>,
    /// `windows`, `macos` or `linux`.
    pub platform: &'static str,
}

/// Remembers the last scroll so `again` can replay it.
#[derive(Debug, Default)]
pub struct InstantState {
    last_scroll: Option<(u64, Vec<String>)>,
}

/// Clean politeness so "please scroll down" still matches.
fn clean(text: &str) -> String {
    let mut t = text.trim().to_ascii_lowercase().replace(['’'], "'");
    for prefix in ["please ", "hey windfall ", "windfall ", "can you ", "could you ", "would you "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            t = rest.to_string();
        }
    }
    if let Some(rest) = t.strip_suffix(" please") {
        t = rest.to_string();
    }
    t.trim_end_matches(['.', '!']).trim().to_string()
}

fn anchor(ctx: &InstantCtx) -> Option<(f64, f64)> {
    if let Some(p) = ctx.pointer {
        return Some(p);
    }
    ctx.frame.map(|(w, h)| (f64::from(w) / 2.0, f64::from(h) / 2.0))
}

fn scroll_lines(ctx: &InstantCtx, dy: i32) -> Option<Vec<String>> {
    let (x, y) = anchor(ctx)?;
    Some(vec![format!("scroll {:.0} {:.0} 0 {dy}", x, y)])
}

fn shortcut(ctx: &InstantCtx) -> &'static str {
    if ctx.platform == "macos" {
        "cmd"
    } else {
        "control"
    }
}

/// Match one user phrase. Returns the DSL lines to run, or None.
pub fn match_instant(text: &str, ctx: &InstantCtx, state: &mut InstantState, now_ms: u64) -> Option<Vec<String>> {
    let t = clean(text);
    if t.is_empty() || t.lines().count() > 1 || t.len() > 2000 {
        return None;
    }

    // ---- scrolling ----
    if let Some(rest) = t.strip_prefix("scroll ") {
        let rest = rest.trim();
        let lines = if rest.ends_with(" page") || rest.ends_with(" pages") {
            let base = rest.trim_end_matches(" pages").trim_end_matches(" page").trim();
            let (dir, num) = if let Some(r) = base.strip_prefix("up ") {
                (-1.0, r)
            } else if let Some(r) = base.strip_prefix("down ") {
                (1.0, r)
            } else {
                (1.0, base)
            };
            let pages: f64 = num.trim().parse::<f64>().unwrap_or(1.0).clamp(0.5, 10.0);
            let (_, h) = ctx.frame?;
            scroll_lines(ctx, (dir * pages * f64::from(h) * 0.85) as i32)?
        } else if rest == "up" || rest == "down" {
            let dir = if rest == "up" { -1 } else { 1 };
            scroll_lines(ctx, dir * 3 * NOTCH_PX)?
        } else if let Some(n) = rest.strip_prefix("down ") {
            scroll_lines(ctx, parse_notches(n)? * NOTCH_PX)?
        } else {
            let n = rest.strip_prefix("up ")?;
            scroll_lines(ctx, -parse_notches(n)? * NOTCH_PX)?
        };
        state.last_scroll = Some((now_ms, lines.clone()));
        return Some(lines);
    }
    if t == "page up" || t == "page down" {
        let (_, h) = ctx.frame?;
        let dy = if t == "page up" { -(h as f64 * 0.85) as i32 } else { (h as f64 * 0.85) as i32 };
        let lines = scroll_lines(ctx, dy)?;
        state.last_scroll = Some((now_ms, lines.clone()));
        return Some(lines);
    }
    if matches!(t.as_str(), "again" | "once more" | "one more time" | "keep going" | "keep scrolling" | "more" | "scroll more") {
        let (at, lines) = state.last_scroll.as_ref()?;
        if now_ms.saturating_sub(*at) > REPEAT_WINDOW_MS {
            return None;
        }
        return Some(lines.clone());
    }
    if matches!(t.as_str(), "a little more" | "a bit more") {
        let (at, lines) = state.last_scroll.as_ref()?;
        if now_ms.saturating_sub(*at) > REPEAT_WINDOW_MS {
            return None;
        }
        // Half the last scroll, same direction.
        let mut half = lines.clone();
        if let Some(first) = half.first_mut() {
            if let Some(parts) = first.strip_prefix("scroll ") {
                let nums: Vec<&str> = parts.split_whitespace().collect();
                if nums.len() == 4 {
                    let dy: i32 = nums[3].parse().unwrap_or(0);
                    let h = if dy.abs() > 40 { dy / 2 } else { dy.signum() * 40 };
                    *first = format!("scroll {} {} {} {}", nums[0], nums[1], nums[2], h);
                }
            }
        }
        return Some(half);
    }

    // ---- tabs and zoom ----
    match t.as_str() {
        "next tab" => return Some(vec![format!("press {}+tab", shortcut(ctx))]),
        "previous tab" | "prev tab" => return Some(vec![format!("press {}+shift+tab", shortcut(ctx))]),
        "zoom in" => return Some(vec![format!("press {}+=", shortcut(ctx))]),
        "zoom out" => return Some(vec![format!("press {}+-", shortcut(ctx))]),
        _ => {}
    }

    // ---- media transport ----
    match t.as_str() {
        "pause" | "pause music" | "pause the music" | "resume music" | "resume the music"
        | "play music" | "play the music" => return Some(vec!["press playpause".to_string()]),
        "next song" | "next track" | "skip song" | "skip track" => {
            return Some(vec!["press nexttrack".to_string()])
        }
        "previous song" | "previous track" | "last song" => {
            return Some(vec!["press prevtrack".to_string()])
        }
        _ => {}
    }

    // ---- windows ----
    for (verb, action) in [
        ("switch to ", "switch"),
        ("focus ", "switch"),
        ("maximize ", "maximize"),
        ("maximise ", "maximize"),
        ("minimize ", "minimize"),
        ("minimise ", "minimize"),
    ] {
        if let Some(rest) = t.strip_prefix(verb) {
            if let Some(app) = window_app(rest) {
                return Some(vec![window_line(action, &app)]);
            }
        }
    }
    if let Some(rest) = t.strip_prefix("put ").or_else(|| t.strip_prefix("move ")) {
        for (side, suffixes) in [
            ("left", [" on the left", " to the left"]),
            ("right", [" on the right", " to the right"]),
        ] {
            for suffix in suffixes {
                if let Some(name) = rest.strip_suffix(suffix) {
                    if let Some(app) = window_app(name) {
                        return Some(vec![window_line(side, &app)]);
                    }
                }
            }
        }
    }
    match t.as_str() {
        "maximize" | "maximise" => return Some(vec!["window maximize".to_string()]),
        "minimize" | "minimise" => return Some(vec!["window minimize".to_string()]),
        _ => {}
    }

    // ---- pointer clicks ----
    if matches!(t.as_str(), "click" | "click here" | "click there" | "double click" | "right click") {
        let (x, y) = ctx.pointer?;
        return Some(vec![match t.as_str() {
            "double click" => format!("double {x:.0} {y:.0}"),
            "right click" => format!("click {x:.0} {y:.0} right"),
            _ => format!("click {x:.0} {y:.0}"),
        }]);
    }

    // ---- explicit press ----
    if let Some(chord) = t.strip_prefix("press ") {
        let chord = chord.trim().trim_end_matches(" key").trim_end_matches(" keys");
        if chord.is_empty() || chord.split_whitespace().count() > 5 {
            return None;
        }
        return Some(vec![format!("press {chord}")]);
    }

    // ---- typing and opening ----
    if let Some(rest) = t.strip_prefix("type ") {
        let text = rest.trim();
        if text.is_empty() {
            return None;
        }
        let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
        return Some(vec![format!("type \"{escaped}\"")]);
    }
    if let Some(rest) = t.strip_prefix("open ") {
        let mut name = rest.trim().trim_end_matches(" app").trim_end_matches(" application").trim();
        for art in ["a ", "an ", "the ", "my "] {
            if let Some(stripped) = name.strip_prefix(art) {
                name = stripped.trim();
                break;
            }
        }
        if name.is_empty() || name.split_whitespace().count() > 4 {
            return None;
        }
        return Some(vec![format!("open \"{name}\"")]);
    }
    None
}

/// The app name in a window phrase, or "" for "this window".
fn window_app(rest: &str) -> Option<String> {
    let mut name = rest
        .trim()
        .trim_end_matches(" window")
        .trim_end_matches(" app")
        .trim();
    for art in ["a ", "an ", "the ", "my "] {
        if let Some(stripped) = name.strip_prefix(art) {
            name = stripped.trim();
            break;
        }
    }
    if matches!(
        name,
        "" | "it" | "this" | "that" | "the" | "a" | "an" | "my"
    ) {
        return Some(String::new());
    }
    if name.is_empty() || name.split_whitespace().count() > 4 {
        return None;
    }
    Some(name.to_string())
}

fn window_line(action: &str, app: &str) -> String {
    if app.is_empty() {
        format!("window {action}")
    } else {
        let escaped = app.replace('\\', "\\\\").replace('"', "\\\"");
        format!("window {action} \"{escaped}\"")
    }
}

fn parse_notches(s: &str) -> Option<i32> {
    let s = s.trim();
    let n: i32 = if s.starts_with("a bit") || s.starts_with("a little") {
        1
    } else if s.starts_with("a lot") {
        8
    } else {
        s.split_whitespace().next()?.parse().ok()?
    };
    Some(n.clamp(1, 30))
}

/// Compact JSON view of a matched plan, for the trace.
pub fn plan_json(lines: &[String]) -> Value {
    serde_json::json!({ "instant": lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> InstantCtx {
        InstantCtx { frame: Some((1000, 800)), pointer: Some((100.0, 200.0)), platform: "windows" }
    }

    #[test]
    fn scroll_uses_pointer_then_center() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("scroll down", &ctx(), &mut st, 0),
            Some(vec!["scroll 100 200 0 360".to_string()])
        );
        let no_pointer = InstantCtx { pointer: None, ..ctx() };
        assert_eq!(
            match_instant("scroll up", &no_pointer, &mut st, 0),
            Some(vec!["scroll 500 400 0 -360".to_string()])
        );
    }

    #[test]
    fn scroll_needs_a_frame_or_pointer() {
        let mut st = InstantState::default();
        let blind = InstantCtx { frame: None, pointer: None, platform: "windows" };
        assert_eq!(match_instant("scroll down", &blind, &mut st, 0), None);
    }

    #[test]
    fn scroll_counts_and_magnitudes() {
        let mut st = InstantState::default();
        assert_eq!(match_instant("scroll down 5", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 600"]);
        assert_eq!(match_instant("scroll up a bit", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 -120"]);
        assert_eq!(match_instant("scroll down a lot", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 960"]);
    }

    #[test]
    fn page_scroll_uses_frame_height() {
        let mut st = InstantState::default();
        assert_eq!(match_instant("page down", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 680"]);
        assert_eq!(match_instant("page up", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 -680"]);
        assert_eq!(match_instant("scroll down 2 pages", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 1360"]);
        assert_eq!(match_instant("scroll up 1 page", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 -680"]);
    }

    #[test]
    fn again_replays_recent_scroll_only() {
        let mut st = InstantState::default();
        assert!(match_instant("again", &ctx(), &mut st, 0).is_none());
        let first = match_instant("scroll down", &ctx(), &mut st, 1000).unwrap();
        assert_eq!(match_instant("again", &ctx(), &mut st, 2000), Some(first));
        assert!(match_instant("again", &ctx(), &mut st, 1000 + REPEAT_WINDOW_MS + 1).is_none());
    }

    #[test]
    fn a_little_more_halves_the_scroll() {
        let mut st = InstantState::default();
        match_instant("scroll down", &ctx(), &mut st, 0);
        assert_eq!(match_instant("a little more", &ctx(), &mut st, 100).unwrap(), vec!["scroll 100 200 0 180"]);
    }

    #[test]
    fn tabs_and_zoom_use_ctrl_on_windows_cmd_on_mac() {
        let mut st = InstantState::default();
        assert_eq!(match_instant("next tab", &ctx(), &mut st, 0).unwrap(), vec!["press control+tab"]);
        assert_eq!(match_instant("previous tab", &ctx(), &mut st, 0).unwrap(), vec!["press control+shift+tab"]);
        assert_eq!(match_instant("zoom in", &ctx(), &mut st, 0).unwrap(), vec!["press control+="]);
        let mac = InstantCtx { platform: "macos", ..ctx() };
        assert_eq!(match_instant("zoom out", &mac, &mut st, 0).unwrap(), vec!["press cmd+-"]);
    }

    #[test]
    fn window_phrases_map_to_window_commands() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("switch to chrome", &ctx(), &mut st, 0).unwrap(),
            vec!["window switch \"chrome\""]
        );
        assert_eq!(
            match_instant("maximize the browser", &ctx(), &mut st, 0).unwrap(),
            vec!["window maximize \"browser\""]
        );
        assert_eq!(
            match_instant("minimize notepad", &ctx(), &mut st, 0).unwrap(),
            vec!["window minimize \"notepad\""]
        );
        assert_eq!(
            match_instant("put notes on the left", &ctx(), &mut st, 0).unwrap(),
            vec!["window left \"notes\""]
        );
        assert_eq!(
            match_instant("move chrome to the right", &ctx(), &mut st, 0).unwrap(),
            vec!["window right \"chrome\""]
        );
        assert_eq!(
            match_instant("maximize", &ctx(), &mut st, 0).unwrap(),
            vec!["window maximize"]
        );
        assert_eq!(
            match_instant("switch to the window", &ctx(), &mut st, 0).unwrap(),
            vec!["window switch"]
        );
    }

    #[test]
    fn media_phrases_map_to_transport_keys() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("pause the music", &ctx(), &mut st, 0).unwrap(),
            vec!["press playpause"]
        );
        assert_eq!(
            match_instant("next track", &ctx(), &mut st, 0).unwrap(),
            vec!["press nexttrack"]
        );
        assert_eq!(
            match_instant("previous song", &ctx(), &mut st, 0).unwrap(),
            vec!["press prevtrack"]
        );
    }

    #[test]
    fn clicks_happen_at_the_pointer() {
        let mut st = InstantState::default();
        assert_eq!(match_instant("click", &ctx(), &mut st, 0).unwrap(), vec!["click 100 200"]);
        assert_eq!(match_instant("double click", &ctx(), &mut st, 0).unwrap(), vec!["double 100 200"]);
        assert_eq!(match_instant("right click", &ctx(), &mut st, 0).unwrap(), vec!["click 100 200 right"]);
        let no_pointer = InstantCtx { pointer: None, ..ctx() };
        assert!(match_instant("click", &no_pointer, &mut st, 0).is_none());
    }

    #[test]
    fn typing_and_opening() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("type hello world", &ctx(), &mut st, 0).unwrap(),
            vec!["type \"hello world\""]
        );
        assert_eq!(
            match_instant("type say \"hi\"", &ctx(), &mut st, 0).unwrap(),
            vec!["type \"say \\\"hi\\\"\""]
        );
        assert_eq!(match_instant("open notepad", &ctx(), &mut st, 0).unwrap(), vec!["open \"notepad\""]);
        assert_eq!(match_instant("open a browser", &ctx(), &mut st, 0).unwrap(), vec!["open \"browser\""]);
        assert_eq!(match_instant("open the calculator app", &ctx(), &mut st, 0).unwrap(), vec!["open \"calculator\""]);
    }

    #[test]
    fn explicit_press_passes_through() {
        let mut st = InstantState::default();
        assert_eq!(match_instant("press ctrl+s", &ctx(), &mut st, 0).unwrap(), vec!["press ctrl+s"]);
        assert_eq!(match_instant("press the enter key", &ctx(), &mut st, 0).unwrap(), vec!["press the enter"]);
    }

    #[test]
    fn politeness_is_stripped() {
        let mut st = InstantState::default();
        assert_eq!(match_instant("please scroll down please", &ctx(), &mut st, 0).unwrap(), vec!["scroll 100 200 0 360"]);
    }

    #[test]
    fn real_tasks_do_not_match() {
        let mut st = InstantState::default();
        for task in [
            "find the invoice from june and forward it to my accountant",
            "summarize this page",
            "open the file and fix the typo",
            "",
        ] {
            assert!(match_instant(task, &ctx(), &mut st, 0).is_none(), "{task:?} must go to the model");
        }
    }

    #[test]
    fn multiline_never_matches() {
        let mut st = InstantState::default();
        assert!(match_instant("scroll down\nrm -rf /", &ctx(), &mut st, 0).is_none());
    }
}
