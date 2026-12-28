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
    for prefix in [
        "please ",
        "hey bluemoon ",
        "bluemoon ",
        "can you ",
        "could you ",
        "would you ",
    ] {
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
    ctx.frame
        .map(|(w, h)| (f64::from(w) / 2.0, f64::from(h) / 2.0))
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

/// True when the text after "type" or "write" looks like a spoken instruction
/// or meta-correction rather than literal text to type at the cursor.
pub fn looks_like_type_instruction(text: &str) -> bool {
    let low = text.trim().to_ascii_lowercase().replace(['’'], "'");
    if low.is_empty() {
        return false;
    }
    // Only words about the typing itself. "type where are you" is text.
    const CORRECTIONS: &[&str] = &[
        "where my cursor",
        "where the cursor",
        "my cursor is",
        "at my cursor",
        "at the cursor",
        "not the full word",
        "not full word",
        "not the whole sentence",
        "not the whole thing",
        // A changed mind: "type nine, hang on, ten". The agent writes the right one.
        ", hang on",
        ", hold on",
        ", scratch that",
        ", no wait",
        ", wait, no",
        ", nah jk",
    ];
    if CORRECTIONS.iter().any(|p| low.contains(p)) {
        return true;
    }
    // "Type my bank password": the person must do that.
    let words: Vec<&str> = low.split_whitespace().collect();
    let is_secret = |w: &&str| ["password", "passcode", "pin", "cvv"].contains(w);
    if ["my", "the"].contains(&words[0]) && words.iter().take(4).any(is_secret) {
        return true;
    }
    // "in the hello", "type hello in the chat box": a place, not text.
    let n = words.len();
    // "... in the name box and then submit the form": a second step.
    let at = |i: usize| words.get(i).map_or("", |w| w.trim_matches([',', '.']));
    let has_second_step = (0..n).any(|i| {
        // "submit your comments" is text. "and submit the form" is a step.
        let submits = ["and", "then"].contains(&at(i))
            && at(i + 1) == "submit"
            && (i + 2 >= n
                || at(i + 2) == "it"
                || (["the", "this"].contains(&at(i + 2)) && ["form", "page"].contains(&at(i + 3))));
        // "in the field" is text. "in the name field" names a control.
        const CONTROLS: &[&str] = &[
            "text", "input", "search", "name", "email", "message", "chat", "comment", "address",
            "password",
        ];
        let place = ["in", "into"].contains(&at(i))
            && at(i + 1) == "the"
            && (i + 2..i + 6).any(|end| {
                ["box", "field"].contains(&at(end))
                    && (["and", "then"].contains(&at(end + 1))
                        || (at(end + 1).is_empty() && CONTROLS.contains(&at(end - 1))))
            });
        submits || place
    });
    if has_second_step {
        return true;
    }
    // "in the morning" is text. "in the box" is not.
    let is_in_the_one = n == 3
        && words[0] == "in"
        && words[1] == "the"
        && matches!(words[2], "hello" | "box" | "field" | "chat");
    // "chat box" and "text field" are one place.
    let is_two_words = n >= 4
        && matches!(words[n - 2], "chat" | "text" | "search")
        && matches!(words[n - 1], "box" | "field");
    let end = if is_two_words { n - 1 } else { n };
    let ends_at_a_place = (3..=5).contains(&end)
        && words[end - 3] == "in"
        && matches!(words[end - 2], "the" | "this")
        && matches!(words[end - 1], "box" | "field" | "chat");
    is_in_the_one || ends_at_a_place
}

/// Match one user phrase. Returns the DSL lines to run, or None.
pub fn match_instant(
    text: &str,
    ctx: &InstantCtx,
    state: &mut InstantState,
    now_ms: u64,
) -> Option<Vec<String>> {
    let t = clean(text);
    if t.is_empty() || t.lines().count() > 1 || t.len() > 2000 {
        return None;
    }

    // ---- scrolling ----
    if let Some(rest) = t.strip_prefix("scroll ") {
        let rest = rest.trim();
        let lines = if rest.ends_with(" page") || rest.ends_with(" pages") {
            let base = rest
                .trim_end_matches(" pages")
                .trim_end_matches(" page")
                .trim();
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
        let dy = if t == "page up" {
            -(h as f64 * 0.85) as i32
        } else {
            (h as f64 * 0.85) as i32
        };
        let lines = scroll_lines(ctx, dy)?;
        state.last_scroll = Some((now_ms, lines.clone()));
        return Some(lines);
    }
    if matches!(
        t.as_str(),
        "again"
            | "once more"
            | "one more time"
            | "keep going"
            | "keep scrolling"
            | "more"
            | "scroll more"
    ) {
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
                    let h = if dy.abs() > 40 {
                        dy / 2
                    } else {
                        dy.signum() * 40
                    };
                    *first = format!("scroll {} {} {} {}", nums[0], nums[1], nums[2], h);
                }
            }
        }
        return Some(half);
    }

    // ---- tabs, zoom, productivity & volume ----
    let sc = shortcut(ctx);
    match t.as_str() {
        "next tab" => return Some(vec![format!("press {sc}+tab")]),
        "previous tab" | "prev tab" => return Some(vec![format!("press {sc}+shift+tab")]),
        "new tab" => return Some(vec![format!("press {sc}+t")]),
        "close tab" | "close the tab" => return Some(vec![format!("press {sc}+w")]),
        "reopen tab" | "reopen closed tab" => return Some(vec![format!("press {sc}+shift+t")]),
        "refresh" | "reload" | "reload page" | "refresh page" | "refresh the page"
        | "reload the page" => return Some(vec![format!("press {sc}+r")]),
        "zoom in" => return Some(vec![format!("press {sc}+=")]),
        "zoom out" => return Some(vec![format!("press {sc}+-")]),
        "reset zoom" => return Some(vec![format!("press {sc}+0")]),
        "copy" | "copy that" => return Some(vec![format!("press {sc}+c")]),
        "paste" | "paste that" | "paste here" => return Some(vec![format!("press {sc}+v")]),
        "cut" | "cut that" => return Some(vec![format!("press {sc}+x")]),
        "undo" | "undo that" => return Some(vec![format!("press {sc}+z")]),
        "redo" | "redo that" => {
            let k = if ctx.platform == "macos" {
                "cmd+shift+z"
            } else {
                "control+y"
            };
            return Some(vec![format!("press {k}")]);
        }
        "select all" => return Some(vec![format!("press {sc}+a")]),
        "save" | "save file" => return Some(vec![format!("press {sc}+s")]),
        "find" | "find on page" => return Some(vec![format!("press {sc}+f")]),
        "fullscreen" | "full screen" | "toggle fullscreen" | "exit full screen"
        | "exit fullscreen" | "leave full screen" => return Some(vec!["press f11".to_string()]),
        "mute" | "unmute" | "toggle mute" => return Some(vec!["press mute".to_string()]),
        "volume up" | "louder" | "turn up volume" | "turn up the volume" | "turn the volume up" => {
            return Some(vec!["press volumeup".to_string()])
        }
        "volume down"
        | "quieter"
        | "turn down volume"
        | "turn down the volume"
        | "turn the volume down" => return Some(vec!["press volumedown".to_string()]),
        "screenshot" | "take screenshot" | "take a screenshot" | "snip" => {
            let k = if ctx.platform == "macos" {
                "cmd+shift+4"
            } else {
                "win+shift+s"
            };
            return Some(vec![format!("press {k}")]);
        }
        "show desktop" | "minimize all" | "minimise all" => {
            let k = if ctx.platform == "macos" {
                "f11"
            } else {
                "win+d"
            };
            return Some(vec![format!("press {k}")]);
        }
        "clear overlay" | "clear annotations" | "clear drawings" => {
            return Some(vec!["clear".to_string()])
        }
        _ => {}
    }

    // ---- media transport ----
    match t.as_str() {
        "pause" | "pause music" | "pause the music" | "resume music" | "resume the music"
        | "play music" | "play the music" | "play" | "resume" | "unpause" | "pause the video"
        | "pause it" | "play the video" | "stop the video" | "stop the music" => {
            return Some(vec!["press playpause".to_string()])
        }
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
    // ---- split-screen tiling ("split chrome and notepad") ----
    if let Some(rest) = t
        .strip_prefix("split screen ")
        .or_else(|| t.strip_prefix("split "))
    {
        if let Some((a, b)) = rest.split_once(" and ") {
            // "Split the bill and send it": a verb or a place is no window.
            const NO_WINDOW: &[&str] = &[
                "at", "in", "into", "by", "delete", "send", "save", "move", "put", "write", "keep",
                "cut", "open", "remove", "add",
            ];
            let is_name = |s: &str| !s.split(' ').any(|w| NO_WINDOW.contains(&w));
            if let (Some(app_a), Some(app_b)) = (window_app(a), window_app(b)) {
                if !app_a.is_empty() && !app_b.is_empty() && is_name(a) && is_name(b) {
                    return Some(vec![
                        window_line("left", &app_a),
                        window_line("right", &app_b),
                    ]);
                }
            }
        }
    }
    if let Some(line) = window_place(t.as_str()) {
        return Some(vec![line]);
    }
    if let Some(rest) = t.strip_prefix("put ").or_else(|| t.strip_prefix("move ")) {
        if let Some((left_part, right_part)) = rest.split_once(" left and ") {
            let right_clean = right_part
                .trim_end_matches(" on the right")
                .trim_end_matches(" to the right")
                .trim_end_matches(" right");
            let left_clean = left_part
                .trim_end_matches(" on the")
                .trim_end_matches(" to the");
            if let (Some(app_a), Some(app_b)) = (window_app(left_clean), window_app(right_clean)) {
                if !app_a.is_empty() && !app_b.is_empty() {
                    return Some(vec![
                        window_line("left", &app_a),
                        window_line("right", &app_b),
                    ]);
                }
            }
        }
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
        "snap left" | "window left" | "move left" => return Some(vec!["window left".to_string()]),
        "snap right" | "window right" | "move right" => {
            return Some(vec!["window right".to_string()])
        }
        "center window" | "centre window" | "snap center" => {
            return Some(vec!["window center".to_string()])
        }
        "restore window" | "unmaximize" => return Some(vec!["window restore".to_string()]),
        _ => {}
    }

    // ---- timers, reminders and proof clips ----
    if let Some((ms, label)) = timer_phrase(&t) {
        let label = label.replace('"', "'");
        return Some(vec![format!("timer {ms}ms \"{label}\"")]);
    }
    if let Some(seconds) = record_phrase(&t) {
        return Some(vec![format!("record {seconds}")]);
    }

    // ---- instant web search (only short direct lookup queries, never multi-step tasks) ----
    for (prefix, base_url) in [
        ("search google for ", "https://www.google.com/search?q="),
        ("google ", "https://www.google.com/search?q="),
        (
            "search wikipedia for ",
            "https://en.wikipedia.org/w/index.php?search=",
        ),
        ("search amazon for ", "https://www.amazon.com/s?k="),
        ("search maps for ", "https://www.google.com/maps/search/"),
        ("search reddit for ", "https://www.reddit.com/search/?q="),
        (
            "search youtube for ",
            "https://www.youtube.com/results?search_query=",
        ),
        ("search github for ", "https://github.com/search?q="),
        ("search for ", "https://www.google.com/search?q="),
        ("search ", "https://www.google.com/search?q="),
    ] {
        if let Some(q) = t.strip_prefix(prefix) {
            let q = q.trim();
            let words = q.split_whitespace().count();
            let looks_multistep = q.contains(" play ")
                || q.starts_with("play ")
                || q.contains(" click ")
                || q.contains(" open ")
                || q.contains(" and ")
                || q.contains(" then ")
                || q.contains(" in youtube")
                || q.contains(" on youtube")
                || q.contains(" for me");
            if !q.is_empty() && words <= 6 && q.len() <= 120 && !looks_multistep {
                let url = format!("{base_url}{}", pct_encode(q));
                return Some(vec![format!("open \"{url}\"")]);
            }
        }
    }

    // ---- pointer clicks ----
    if matches!(
        t.as_str(),
        "click" | "click here" | "click there" | "double click" | "right click"
    ) {
        let (x, y) = ctx.pointer?;
        return Some(vec![match t.as_str() {
            "double click" => format!("double {x:.0} {y:.0}"),
            "right click" => format!("click {x:.0} {y:.0} right"),
            _ => format!("click {x:.0} {y:.0}"),
        }]);
    }

    // ---- explicit press ----
    if let Some(chord) = t.strip_prefix("press ") {
        let chord = chord
            .trim()
            .trim_end_matches(" key")
            .trim_end_matches(" keys");
        if chord.is_empty() || chord.split_whitespace().count() > 5 {
            return None;
        }
        return Some(vec![format!("press {chord}")]);
    }

    // ---- typing and opening ----
    if let Some(rest) = t.strip_prefix("type ") {
        let text = rest.trim();
        if text.is_empty() || looks_like_type_instruction(text) {
            return None;
        }
        let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
        return Some(vec![format!("type \"{escaped}\"")]);
    }
    if let Some(rest) = t.strip_prefix("open ") {
        let rest_pad = format!(" {} ", rest.trim());
        let is_multistep = [
            " and ", " then ", " play ", " search ", " write ", " find ", " send ", " click ",
            " to ",
        ]
        .iter()
        .any(|kw| rest_pad.contains(kw));
        if is_multistep {
            return None;
        }
        let mut name = rest
            .trim()
            .trim_end_matches(" app")
            .trim_end_matches(" application")
            .trim();
        for art in ["a ", "an ", "the ", "my "] {
            if let Some(stripped) = name.strip_prefix(art) {
                name = stripped.trim();
                break;
            }
        }
        if name.is_empty() || name.split_whitespace().count() > 3 {
            return None;
        }
        let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
        return Some(vec![format!("open \"{escaped}\"")]);
    }
    crate::instant_es::match_es(&t, ctx, state)
}

/// Minimal RFC-3986 percent-encoding for instant web search URLs.
fn pct_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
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

/// "put Chrome in the top left corner", "move this to the other screen", and
/// "put four windows in the corners".
fn window_place(said: &str) -> Option<String> {
    let rest = ["put ", "move ", "snap ", "send "]
        .iter()
        .find_map(|verb| said.strip_prefix(verb))?;
    let is_all = [
        "four windows",
        "the windows",
        "my windows",
        "all windows",
        "the four windows",
        "my four windows",
        "these windows",
        "these four windows",
    ];
    if let Some((what, place)) = rest.split_once(" in ") {
        let corners = ["the corners", "the four corners", "four corners", "corners"];
        if is_all.contains(&what) && corners.contains(&place) {
            return Some("window corners".into());
        }
    }
    let rest = rest
        .trim_end_matches(" of the screen")
        .trim_end_matches(" corner");
    for screen in ["screen", "monitor", "display"] {
        for which in ["other", "next", "second"] {
            for to in ["to the", "on the", "to my"] {
                if let Some(app) = rest.strip_suffix(&format!(" {to} {which} {screen}")) {
                    return Some(window_line("next-screen", &window_app(app)?));
                }
            }
        }
    }
    for (up, action_up) in [
        ("top", "top"),
        ("upper", "top"),
        ("bottom", "bottom"),
        ("lower", "bottom"),
    ] {
        for side in ["left", "right"] {
            let place = format!("{up} {side}");
            let app = if rest == place {
                Some("")
            } else {
                ["in the", "to the", "at the", "on the", "into the"]
                    .iter()
                    .find_map(|to| rest.strip_suffix(&format!(" {to} {place}")))
            };
            if let Some(app) = app {
                return Some(window_line(
                    &format!("{action_up}-{side}"),
                    &window_app(app)?,
                ));
            }
        }
    }
    None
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

/// Milliseconds from leading spoken words like "5 minutes 30 seconds".
/// Returns the duration and how many words it consumed.
fn spoken_duration(words: &[&str]) -> Option<(u64, usize)> {
    let mut ms = 0u64;
    let mut used = 0;
    while used + 1 < words.len() {
        let Ok(n) = words[used].parse::<u64>() else {
            break;
        };
        let scale = match words[used + 1].to_ascii_lowercase().as_str() {
            "ms" | "millisecond" | "milliseconds" => 1,
            "s" | "sec" | "secs" | "second" | "seconds" => 1_000,
            "m" | "min" | "mins" | "minute" | "minutes" => 60_000,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000,
            _ => break,
        };
        ms += n * scale;
        used += 2;
    }
    if used == 0 || ms == 0 {
        None
    } else {
        Some((ms, used))
    }
}

/// "set a timer for 5 minutes", "remind me in 90 seconds to stretch".
fn timer_phrase(t: &str) -> Option<(u64, String)> {
    for prefix in [
        "set a timer for ",
        "set timer for ",
        "set a timer ",
        "set timer ",
        "timer for ",
        "timer ",
        "remind me in ",
        "remind me ",
        "reminder in ",
        "reminder ",
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            let words: Vec<&str> = rest.split_whitespace().collect();
            let (ms, used) = spoken_duration(&words)?;
            let label = words[used..].join(" ");
            let label = label.trim().trim_start_matches("to ").trim();
            return Some((
                ms,
                if label.is_empty() {
                    "timer".to_string()
                } else {
                    label.to_string()
                },
            ));
        }
    }
    None
}

/// "record my screen for 3 seconds", "record 5 seconds".
fn record_phrase(t: &str) -> Option<u64> {
    for prefix in [
        "record my screen for ",
        "record the screen for ",
        "record screen for ",
        "screen record for ",
        "record for ",
        "record ",
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            let words: Vec<&str> = rest.split_whitespace().collect();
            let (ms, _) = spoken_duration(&words)?;
            return Some(((ms as f64 / 1000.0).round().max(1.0)) as u64);
        }
    }
    None
}

/// Compact JSON view of a matched plan, for the trace.
pub fn plan_json(lines: &[String]) -> Value {
    serde_json::json!({ "instant": lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> InstantCtx {
        InstantCtx {
            frame: Some((1000, 800)),
            pointer: Some((100.0, 200.0)),
            platform: "windows",
        }
    }

    #[test]
    fn scroll_uses_pointer_then_center() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("scroll down", &ctx(), &mut st, 0),
            Some(vec!["scroll 100 200 0 360".to_string()])
        );
        let no_pointer = InstantCtx {
            pointer: None,
            ..ctx()
        };
        assert_eq!(
            match_instant("scroll up", &no_pointer, &mut st, 0),
            Some(vec!["scroll 500 400 0 -360".to_string()])
        );
    }

    #[test]
    fn scroll_needs_a_frame_or_pointer() {
        let mut st = InstantState::default();
        let blind = InstantCtx {
            frame: None,
            pointer: None,
            platform: "windows",
        };
        assert_eq!(match_instant("scroll down", &blind, &mut st, 0), None);
    }

    #[test]
    fn scroll_counts_and_magnitudes() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("scroll down 5", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 600"]
        );
        assert_eq!(
            match_instant("scroll up a bit", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 -120"]
        );
        assert_eq!(
            match_instant("scroll down a lot", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 960"]
        );
    }

    #[test]
    fn page_scroll_uses_frame_height() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("page down", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 680"]
        );
        assert_eq!(
            match_instant("page up", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 -680"]
        );
        assert_eq!(
            match_instant("scroll down 2 pages", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 1360"]
        );
        assert_eq!(
            match_instant("scroll up 1 page", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 -680"]
        );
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
        assert_eq!(
            match_instant("a little more", &ctx(), &mut st, 100).unwrap(),
            vec!["scroll 100 200 0 180"]
        );
    }

    #[test]
    fn tabs_and_zoom_use_ctrl_on_windows_cmd_on_mac() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("next tab", &ctx(), &mut st, 0).unwrap(),
            vec!["press control+tab"]
        );
        assert_eq!(
            match_instant("previous tab", &ctx(), &mut st, 0).unwrap(),
            vec!["press control+shift+tab"]
        );
        assert_eq!(
            match_instant("zoom in", &ctx(), &mut st, 0).unwrap(),
            vec!["press control+="]
        );
        let mac = InstantCtx {
            platform: "macos",
            ..ctx()
        };
        assert_eq!(
            match_instant("zoom out", &mac, &mut st, 0).unwrap(),
            vec!["press cmd+-"]
        );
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
    fn timer_phrases_map_to_timer_commands() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("set a timer for 5 minutes", &ctx(), &mut st, 0).unwrap(),
            vec!["timer 300000ms \"timer\""]
        );
        assert_eq!(
            match_instant("remind me in 90 seconds to stretch", &ctx(), &mut st, 0).unwrap(),
            vec!["timer 90000ms \"stretch\""]
        );
        assert_eq!(
            match_instant("timer 1 hour 30 minutes", &ctx(), &mut st, 0).unwrap(),
            vec!["timer 5400000ms \"timer\""]
        );
        assert!(match_instant("remind me to call mom", &ctx(), &mut st, 0).is_none());
        assert!(match_instant("timer", &ctx(), &mut st, 0).is_none());
    }

    #[test]
    fn record_phrases_map_to_record_commands() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("record my screen for 3 seconds", &ctx(), &mut st, 0).unwrap(),
            vec!["record 3"]
        );
        assert_eq!(
            match_instant("record 5 seconds", &ctx(), &mut st, 0).unwrap(),
            vec!["record 5"]
        );
        assert!(match_instant("record", &ctx(), &mut st, 0).is_none());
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
        assert_eq!(
            match_instant("click", &ctx(), &mut st, 0).unwrap(),
            vec!["click 100 200"]
        );
        assert_eq!(
            match_instant("double click", &ctx(), &mut st, 0).unwrap(),
            vec!["double 100 200"]
        );
        assert_eq!(
            match_instant("right click", &ctx(), &mut st, 0).unwrap(),
            vec!["click 100 200 right"]
        );
        let no_pointer = InstantCtx {
            pointer: None,
            ..ctx()
        };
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
        assert_eq!(
            match_instant("open notepad", &ctx(), &mut st, 0).unwrap(),
            vec!["open \"notepad\""]
        );
        assert_eq!(
            match_instant("open a browser", &ctx(), &mut st, 0).unwrap(),
            vec!["open \"browser\""]
        );
        assert_eq!(
            match_instant("open google", &ctx(), &mut st, 0).unwrap(),
            vec!["open \"google\""]
        );
        assert_eq!(
            match_instant("open the calculator app", &ctx(), &mut st, 0).unwrap(),
            vec!["open \"calculator\""]
        );
        assert_eq!(
            match_instant("open example.com", &ctx(), &mut st, 0).unwrap(),
            vec!["open \"example.com\""]
        );
        assert!(match_instant("type in the hello", &ctx(), &mut st, 0).is_none());
        for text in [
            "where are you",
            "i am not the manager",
            "in the morning",
            "on the way home",
            "i will be at the office at five",
        ] {
            assert!(!looks_like_type_instruction(text), "{text}");
        }
        for text in ["hello in the chat box", "hello, not the full word"] {
            assert!(looks_like_type_instruction(text), "{text}");
        }
        assert!(match_instant(
            "type in the hello, where my cursor is there, just the hello, not the full words",
            &ctx(),
            &mut st,
            0
        )
        .is_none());
    }

    #[test]
    fn explicit_press_passes_through() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("press ctrl+s", &ctx(), &mut st, 0).unwrap(),
            vec!["press ctrl+s"]
        );
        assert_eq!(
            match_instant("press the enter key", &ctx(), &mut st, 0).unwrap(),
            vec!["press the enter"]
        );
    }

    #[test]
    fn politeness_is_stripped() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("please scroll down please", &ctx(), &mut st, 0).unwrap(),
            vec!["scroll 100 200 0 360"]
        );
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
            assert!(
                match_instant(task, &ctx(), &mut st, 0).is_none(),
                "{task:?} must go to the model"
            );
        }
    }

    #[test]
    fn multiline_never_matches() {
        let mut st = InstantState::default();
        assert!(match_instant("scroll down\nrm -rf /", &ctx(), &mut st, 0).is_none());
    }

    #[test]
    fn windows_go_to_corners_and_other_screens() {
        for (said, line) in [
            (
                "put chrome in the top left corner",
                "window top-left \"chrome\"",
            ),
            (
                "move notepad to the bottom right",
                "window bottom-right \"notepad\"",
            ),
            (
                "snap this to the upper right corner of the screen",
                "window top-right",
            ),
            ("snap top left", "window top-left"),
            ("move this window to the other screen", "window next-screen"),
            (
                "put spotify on the second monitor",
                "window next-screen \"spotify\"",
            ),
            ("put four windows in the four corners", "window corners"),
        ] {
            assert_eq!(window_place(said).as_deref(), Some(line), "{said}");
            assert!(crate::dsl::parse_command(line).is_ok(), "{line}");
        }
        for other in [
            "put milk in the shopping list",
            "move the file to the desktop",
            "send the report to the second monitor team",
        ] {
            assert_eq!(window_place(other), None, "{other}");
        }
    }

    #[test]
    fn instant_search_split_and_shortcuts() {
        let mut st = InstantState::default();
        assert_eq!(
            match_instant("search rust tokio", &ctx(), &mut st, 0).unwrap(),
            vec!["open \"https://www.google.com/search?q=rust+tokio\""]
        );
        assert_eq!(
            match_instant("search youtube for lo-fi beats", &ctx(), &mut st, 0).unwrap(),
            vec!["open \"https://www.youtube.com/results?search_query=lo-fi+beats\""]
        );
        assert_eq!(
            match_instant("split notepad and chrome", &ctx(), &mut st, 0).unwrap(),
            vec!["window left \"notepad\"", "window right \"chrome\""]
        );
        for work in [
            "split the bill and send it",
            "split the page in two and save the first",
        ] {
            assert_eq!(match_instant(work, &ctx(), &mut st, 0), None, "{work}");
        }
        assert_eq!(
            match_instant("snap left", &ctx(), &mut st, 0).unwrap(),
            vec!["window left"]
        );
        assert_eq!(
            match_instant("mute", &ctx(), &mut st, 0).unwrap(),
            vec!["press mute"]
        );
        assert_eq!(
            match_instant("screenshot", &ctx(), &mut st, 0).unwrap(),
            vec!["press win+shift+s"]
        );
        assert_eq!(
            match_instant("clear overlay", &ctx(), &mut st, 0).unwrap(),
            vec!["clear"]
        );
        // Multi-step phrases must NOT be hijacked into dumb instant opens/searches.
        assert!(match_instant(
            "search in youtube play the song for me bidi jalile",
            &ctx(),
            &mut st,
            0
        )
        .is_none());
        assert!(match_instant("open youtube and play bidi jalai le", &ctx(), &mut st, 0).is_none());
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn dictation_that_names_a_field_or_submit_is_still_text() {
        for text in [
            "our engineers work in the field.",
            "please review the draft and submit your comments by friday",
        ] {
            assert!(!looks_like_type_instruction(text), "{text}");
        }
        for text in [
            "blue moon in the text input box and then submit the form",
            "hello and submit it",
        ] {
            assert!(looks_like_type_instruction(text), "{text}");
        }
    }
}
