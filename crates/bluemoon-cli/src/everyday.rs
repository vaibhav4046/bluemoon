//! What people do with a PC each day: sound, light, windows, tabs, media, power
//! and small questions. Each order runs at once, with no model. The rules look at
//! the words, not at one exact sentence, because nobody says it the same way.

use std::time::Duration;

use crate::words::key;

#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// Keys for the window in front, one after the other.
    Keys(Vec<String>),
    /// A page of the Windows settings, or another thing that Windows opens.
    Open(&'static str),
    /// Part of the full volume, 0 to 100.
    Volume(u32),
    /// Steps of the volume keys. Below zero is quieter.
    Louder(i32),
    Brightness(u32),
    Brighter(i32),
    Bluetooth(bool),
    Wifi(bool),
    DarkMode(bool),
    FullScreen,
    /// Seconds in the video or song. Below zero is back.
    Seek(i64),
    /// Look for a word on the page.
    FindText(String),
    Lock,
    /// These need a yes.
    Sleep,
    ShutDown,
    Restart,
    EmptyBin,
    CloseAllTabs,
    Time,
    Date,
    Battery,
    /// The free space of a drive, or of all.
    Space(Option<char>),
    /// After this time, say these words.
    Timer(Duration, String),
    /// At this local hour and minute, say these words.
    Alarm(u32, u32, String),
}

impl Job {
    /// True when more words cannot change it. "Volume to 5" can become "50".
    pub fn is_complete(&self) -> bool {
        match self {
            // "Save this, as report" and "print this, but only page two".
            Self::Keys(chords) => !chords.iter().any(|c| {
                [
                    "control+s",
                    "control+p",
                    "control+x",
                    "control+v",
                    "control+a",
                ]
                .contains(&c.as_str())
            }),
            Self::Louder(_) | Self::Brighter(_) | Self::Open(_) | Self::FullScreen => true,
            Self::Time | Self::Date | Self::Battery | Self::DarkMode(_) => true,
            _ => false,
        }
    }
}

/// Words that change nothing in an order.
const FREE: &[&str] = &[
    "the", "my", "this", "that", "it", "a", "an", "please", "now", "me", "for", "just", "of",
    "again", "here", "there", "maybe", "actually", "like", "whole", "thing", "hundred",
];

struct Said<'a>(Vec<&'a str>);

impl Said<'_> {
    /// One word of each group is there, and no word is outside of the groups,
    /// `more` and the free words.
    fn is(&self, groups: &[&[&str]], more: &[&str]) -> bool {
        groups.iter().all(|g| self.0.iter().any(|w| g.contains(w)))
            && self.0.iter().all(|w| {
                FREE.contains(w) || more.contains(w) || groups.iter().any(|g| g.contains(w))
            })
    }

    fn has(&self, words: &[&str]) -> bool {
        self.0.iter().any(|w| words.contains(w))
    }

    fn number(&self) -> Option<u32> {
        number(&self.0)
    }

    /// The same words without the numbers.
    fn no_numbers(&self) -> Self
    where
        Self: Sized,
    {
        Said(
            self.0
                .iter()
                .copied()
                .filter(|w| number(&[w]).is_none())
                .collect(),
        )
    }
}

/// The first number in the words: "50", "fifty" or "twenty five".
fn number(words: &[&str]) -> Option<u32> {
    let one = |w: &str| {
        w.parse::<u32>()
            .ok()
            .or_else(|| crate::math::small_number(w).map(|n| n as u32))
    };
    let at = words.iter().position(|w| one(w).is_some())?;
    let first = one(words[at])?;
    if words.get(at + 1) == Some(&"hundred") {
        // A wrong ear can give a huge number. It must not stop the program.
        return Some(first.saturating_mul(100));
    }
    let next = words.get(at + 1).and_then(|w| one(w));
    Some(match next {
        Some(n) if (20..=90).contains(&first) && first % 10 == 0 && (1..10).contains(&n) => {
            first + n
        }
        _ => first,
    })
}

fn keys(chords: &[&str]) -> Option<Job> {
    Some(Job::Keys(chords.iter().map(|c| c.to_string()).collect()))
}

/// How much more: "a bit", "a lot", or the usual step.
fn amount(said: &Said) -> i32 {
    if said.has(&["bit", "little", "slightly"]) {
        2
    } else if said.has(&["lot", "much", "way"]) {
        10
    } else {
        5
    }
}

const MORE: &[&str] = &[
    "turn", "make", "put", "set", "bit", "little", "slightly", "lot", "much", "way", "more", "to",
    "be", "is", "level", "and", "music", "video", "computer", "too",
];
const UP: &[&str] = &["up", "louder", "higher", "increase", "raise"];
const DOWN: &[&str] = &["down", "quieter", "lower", "decrease", "reduce", "softer"];

fn sound(said: &Said) -> Option<Job> {
    const SOUND: &[&str] = &["volume", "sound", "audio"];
    let plain = said.no_numbers();
    if let Some(n) = said.number() {
        let more = [
            "set", "put", "make", "turn", "to", "at", "percent", "level", "up", "down",
        ];
        return (plain.is(&[SOUND], &more) && n <= 100).then_some(Job::Volume(n));
    }
    if said.is(&[SOUND, &["full", "max", "maximum"]], MORE) {
        return Some(Job::Volume(100));
    }
    let by = amount(said);
    if said.is(&[SOUND, UP], MORE)
        || said.is(&[&["louder"]], MORE)
        || said.is(&[&["quiet"], &["too"]], MORE)
    {
        return Some(Job::Louder(by));
    }
    if said.is(&[SOUND, DOWN], MORE)
        || said.is(&[&["quieter", "softer"]], MORE)
        || said.is(&[&["loud"], &["too"]], MORE)
    {
        return Some(Job::Louder(-by));
    }
    None
}

fn light(said: &Said) -> Option<Job> {
    const LIGHT: &[&str] = &["brightness"];
    const SCREEN: &[&str] = &["screen", "display", "monitor", "brightness"];
    let more = [MORE, &["percent", "at"]].concat();
    if let Some(n) = said.number() {
        let is_light = said
            .no_numbers()
            .is(&[LIGHT], &[&more[..], SCREEN, UP, DOWN].concat());
        return (is_light && n <= 100).then_some(Job::Brightness(n));
    }
    if said.is(&[LIGHT, &["full", "max", "maximum"]], &more) {
        return Some(Job::Brightness(100));
    }
    let by = amount(said) * 4;
    if said.is(&[LIGHT, UP], &more) || said.is(&[SCREEN, &["brighter"]], &more) {
        return Some(Job::Brighter(by));
    }
    if said.is(
        &[&["too", "very"], &["bright"]],
        &[SCREEN, &["this", "is", "way"]].concat(),
    ) {
        return Some(Job::Brighter(-20));
    }
    if said.is(
        &[&["too", "very"], &["dark", "dim"], SCREEN],
        &["this", "is", "way"],
    ) {
        return Some(Job::Brighter(20));
    }
    let dark = ["dimmer", "darker", "dim"];
    if said.is(&[LIGHT, DOWN], &more) || said.is(&[SCREEN, &dark], &more) {
        return Some(Job::Brighter(-by));
    }
    None
}

/// On, off, or neither.
fn switch(said: &Said) -> Option<bool> {
    if said.has(&["off", "disable", "disconnect", "stop"]) {
        Some(false)
    } else if said.has(&["on", "enable", "connect", "activate", "start"]) {
        Some(true)
    } else {
        None
    }
}

fn switches(said: &Said) -> Option<Job> {
    const VERBS: &[&str] = &[
        "turn",
        "switch",
        "put",
        "on",
        "off",
        "enable",
        "disable",
        "activate",
        "connect",
        "disconnect",
        "start",
        "stop",
        "to",
        "from",
        "go",
        "use",
        "change",
        "set",
        "make",
        "computer",
        "windows",
        "everything",
        "mode",
        "theme",
        "open",
        "show",
        "get",
        "going",
    ];
    // "Get the wifi going" means on.
    let switched = |s: &Said| switch(s).or_else(|| s.has(&["going"]).then_some(true));
    if said.is(&[&["everything"], &["dark"]], VERBS) {
        return Some(Job::DarkMode(true));
    }
    if said.is(&[&["bluetooth"]], VERBS) {
        return switched(said).map(Job::Bluetooth);
    }
    if said.is(&[&["wifi"]], VERBS) {
        return switched(said).map(Job::Wifi);
    }
    if said.is(&[&["dark"], &["mode", "theme"]], VERBS) {
        return Some(Job::DarkMode(switch(said) != Some(false)));
    }
    if said.is(&[&["light"], &["mode", "theme"]], VERBS) {
        return Some(Job::DarkMode(switch(said) == Some(false)));
    }
    if said.is(&[&["airplane", "flight"], &["mode"]], VERBS) {
        return Some(Job::Open("ms-settings:network-airplanemode"));
    }
    if said.is(&[&["night"], &["light", "mode"]], VERBS) {
        return Some(Job::Open("ms-settings:nightlight"));
    }
    None
}

/// "Open the sound settings".
fn settings(said: &Said) -> Option<Job> {
    const PAGES: &[(&[&str], &str)] = &[
        (&["wifi", "internet"], "ms-settings:network-wifi"),
        (&["network"], "ms-settings:network"),
        (&["bluetooth"], "ms-settings:bluetooth"),
        (
            &["display", "screen", "monitor", "resolution", "brightness"],
            "ms-settings:display",
        ),
        (
            &["sound", "audio", "volume", "microphone", "speaker"],
            "ms-settings:sound",
        ),
        (&["battery", "power"], "ms-settings:powersleep"),
        (&["storage", "disk"], "ms-settings:storagesense"),
        (
            &["notification", "notifications"],
            "ms-settings:notifications",
        ),
        (&["apps", "app", "programs"], "ms-settings:appsfeatures"),
        (&["update", "updates"], "ms-settings:windowsupdate"),
        (&["privacy"], "ms-settings:privacy"),
        (&["keyboard", "typing"], "ms-settings:typing"),
        (&["mouse"], "ms-settings:mousetouchpad"),
        (&["touchpad"], "ms-settings:devices-touchpad"),
        (&["language", "region"], "ms-settings:regionlanguage"),
        (&["time", "date", "clock"], "ms-settings:dateandtime"),
        (
            &["wallpaper", "background"],
            "ms-settings:personalization-background",
        ),
        (
            &["theme", "themes", "color", "colors"],
            "ms-settings:themes",
        ),
        (&["taskbar"], "ms-settings:taskbar"),
        (&["accessibility"], "ms-settings:easeofaccess"),
        (&["printer", "printers"], "ms-settings:printers"),
        (&["account", "accounts"], "ms-settings:accounts"),
        (&["vpn"], "ms-settings:network-vpn"),
        (&["hotspot"], "ms-settings:network-mobilehotspot"),
    ];
    let verbs = [
        "open", "show", "go", "to", "windows", "and", "change", "check", "up",
    ];
    PAGES
        .iter()
        .find(|(names, _)| said.is(&[names, &["settings", "setting"]], &verbs))
        .map(|(_, page)| Job::Open(page))
}

fn windows_and_tabs(said: &Said) -> Option<Job> {
    const WINDOW: &[&str] = &["window", "windows"];
    let go = [
        "go", "to", "switch", "show", "back", "open", "take", "change",
    ];
    if said.is(
        &[&["switch", "change"], WINDOW],
        &["to", "last", "previous", "other", "back"],
    ) || said.is(&[&["last", "previous", "other"], WINDOW], &go)
    {
        return keys(&["alt+tab"]);
    }
    if said.is(
        &[&["show", "see", "view"], &["all", "open"], WINDOW],
        &["what", "is"],
    ) || said.is(&[&["task"], &["view"]], &go)
    {
        return keys(&["win+tab"]);
    }
    let all = ["everything", "all"];
    if said.is(
        &[&["minimize", "minimise", "hide"], &all],
        &["windows", "window"],
    ) {
        return keys(&["win+d"]);
    }
    if said.is(&[&["start"], &["menu"]], &["open", "show"]) {
        return keys(&["control+escape"]);
    }
    let watch = [
        "make", "go", "put", "in", "on", "to", "so", "i", "can", "see", "window", "video", "movie",
        "page", "tab", "enter", "into", "mode", "be",
    ];
    if (said.is(&[&["full"], &["screen"]], &watch) || said.is(&[&["fullscreen"]], &watch))
        && !said.has(&["exit", "leave"])
        && said.0.len() > 2
    {
        return Some(Job::FullScreen);
    }
    const TAB: &[&str] = &["tab", "tabs"];
    if said.is(&[&["next"], TAB], &go) {
        return keys(&["control+tab"]);
    }
    if said.is(&[&["previous"], TAB], &go) {
        return keys(&["control+shift+tab"]);
    }
    if said.is(&[&["first"], TAB], &go) {
        return keys(&["control+1"]);
    }
    if said.is(&[&["last"], TAB], &["go", "to", "switch"]) {
        return keys(&["control+9"]);
    }
    if let Some(n @ 1..=8) = said.number() {
        if said
            .no_numbers()
            .is(&[TAB], &["go", "to", "switch", "number", "open"])
        {
            return keys(&[&format!("control+{n}")]);
        }
    }
    if said.is(&[&["reopen", "restore"], TAB], &["last", "closed", "i"])
        || said.is(&[&["closed"], TAB, &["open"]], &["last", "i"])
    {
        return keys(&["control+shift+t"]);
    }
    if said.is(&[&["duplicate"], TAB], &[]) {
        return keys(&["alt+d", "alt+enter"]);
    }
    if said.is(&[&["close"], &["all"], TAB], &["open", "browser"]) {
        return Some(Job::CloseAllTabs);
    }
    if said.is(
        &[&["private", "incognito"]],
        &["open", "new", "window", "tab", "go", "browser"],
    ) {
        return keys(&["control+shift+n"]);
    }
    if said.is(&[&["new"], WINDOW, &["open"]], &["browser"]) {
        return keys(&["control+n"]);
    }
    None
}

fn media(said: &Said) -> Option<Job> {
    const SONG: &[&str] = &["song", "track", "video", "music", "one"];
    let more = ["go", "to", "play", "skip", "some"];
    if said.is(
        &[&["play", "resume", "continue"], &["music"]],
        &["some", "playing"],
    ) {
        return keys(&["playpause"]);
    }
    if said.is(
        &[&["start", "begin"], &["presentation", "slideshow"]],
        &["slide", "show"],
    ) {
        return keys(&["f5"]);
    }
    if said.is(&[&["next", "skip"], SONG], &more) {
        return keys(&["nexttrack"]);
    }
    if said.is(
        &[&["previous", "last"], &["song", "track"]],
        &["go", "back", "to", "play"],
    ) {
        return keys(&["prevtrack"]);
    }
    let units = ["second", "seconds", "minute", "minutes"];
    let ahead = ["skip", "forward", "ahead", "fast"];
    let back = ["rewind", "back"];
    let glue = ["go", "jump", "by", "video", "song", "and", "movie", "music"];
    let plain = said.no_numbers();
    let time = i64::from(said.number().unwrap_or(10))
        * if said.has(&["minute", "minutes"]) {
            60
        } else {
            1
        };
    let has_time = said.has(&units);
    let is_back = plain.is(&[&back], &[&units[..], &glue].concat());
    if is_back && (has_time || said.has(&["rewind"])) {
        return Some(Job::Seek(-time));
    }
    let is_ahead = plain.is(&[&ahead], &[&units[..], &glue].concat());
    (is_ahead && (has_time || said.has(&["fast"]))).then_some(Job::Seek(time))
}

fn text(said: &Said, whole: &str) -> Option<Job> {
    const WHAT: &[&str] = &[
        "file",
        "document",
        "page",
        "text",
        "work",
        "changes",
        "everything",
    ];
    for (verbs, more, chord) in [
        (&["undo"][..], &["last", "change"][..], "control+z"),
        (&["redo"], &["last", "change"], "control+y"),
        (&["cut"], &["text"], "control+x"),
        (&["paste"], &["in", "text"], "control+v"),
        (&["save"], WHAT, "control+s"),
        (&["print"], WHAT, "control+p"),
    ] {
        if said.is(&[verbs], more) {
            return keys(&[chord]);
        }
    }
    if said.is(
        &[&["select", "highlight"], &["everything", "all"]],
        &["text", "on", "page"],
    ) {
        return keys(&["control+a"]);
    }
    if said.is(
        &[&["text", "letters", "font"], &["bigger", "larger"]],
        &["make"],
    ) {
        return keys(&["control+="]);
    }
    if said.is(&[&["text", "letters", "font"], &["smaller"]], &["make"]) {
        return keys(&["control+-"]);
    }
    // "find the word budget on this page"
    let rest = whole
        .strip_prefix("find ")
        .or_else(|| whole.strip_prefix("search for "))?;
    let what = [
        "on this page",
        "on the page",
        "in this page",
        "in this document",
        "in this file",
    ]
    .iter()
    .find_map(|end| rest.strip_suffix(end))?
    .trim();
    let what = what.strip_prefix("the word ").unwrap_or(what);
    (!what.is_empty()).then(|| Job::FindText(what.to_string()))
}

fn power(said: &Said) -> Option<Job> {
    const PC: &[&str] = &["computer", "pc", "laptop", "windows", "machine", "system"];
    if said.is(
        &[
            &["lock"],
            &[
                "computer", "pc", "laptop", "screen", "windows", "machine", "system",
            ],
        ],
        &[],
    ) {
        return Some(Job::Lock);
    }
    if said.is(
        &[&["sleep"], PC],
        &["put", "to", "go", "into", "mode", "in"],
    ) {
        return Some(Job::Sleep);
    }
    if said.is(&[&["restart", "reboot"], PC], &[]) {
        return Some(Job::Restart);
    }
    let off = said.is(&[&["shut", "shutdown"], PC], &["down", "off"])
        || said.is(&[&["turn", "switch", "power"], &["off"], PC], &[]);
    if off {
        return Some(Job::ShutDown);
    }
    let bin = said.is(
        &[&["empty", "clear"], &["bin", "trash"]],
        &["recycle", "out"],
    );
    bin.then_some(Job::EmptyBin)
}

fn questions(said: &Said, drives: &[char]) -> Option<Job> {
    let ask = [
        "what", "whats", "is", "tell", "show", "do", "you", "know", "s", "current", "right",
        "todays", "today", "i", "have", "are", "we",
    ];
    if said.is(&[&["time"], &["what", "whats", "tell", "show"]], &ask) {
        return Some(Job::Time);
    }
    if said.is(
        &[
            &["date", "day"],
            &["what", "whats", "tell", "show", "which"],
        ],
        &ask,
    ) {
        return Some(Job::Date);
    }
    let left = [
        "how",
        "much",
        "left",
        "level",
        "percentage",
        "percent",
        "charge",
        "remaining",
        "status",
        "full",
        "check",
        "does",
        "has",
        "got",
        "in",
        "on",
        "laptop",
        "computer",
        "at",
    ];
    let all = [&ask[..], &left].concat();
    if said.is(&[&["battery"]], &all) {
        return Some(Job::Battery);
    }
    let disk = [
        &all[..],
        &[
            "free",
            "big",
            "available",
            "drive",
            "disk",
            "there",
            "pc",
            "storage",
        ],
    ]
    .concat();
    let is_letter = |w: &str| w.len() == 1 && w != "i" && w != "a" && w != "s";
    let letter = said
        .0
        .iter()
        .find(|w| is_letter(w) && said.has(&["drive", "disk"]))
        .and_then(|w| w.chars().next())
        .map(|c| c.to_ascii_uppercase())
        .filter(|c| drives.contains(c));
    let plain = Said(said.0.iter().copied().filter(|w| !is_letter(w)).collect());
    let asks_space = plain.is(&[&["space", "storage"]], &disk)
        || (letter.is_some() && plain.is(&[&["big", "full"], &["drive", "disk"]], &disk));
    (asks_space && said.has(&["how", "much", "what", "whats", "check", "show"]))
        .then_some(Job::Space(letter))
}

/// "7", "7 30", "7:30 pm", as hour and minute.
fn clock(words: &[&str]) -> Option<(u32, u32, usize)> {
    if let Some(found) = clock_by_parts(words) {
        return Some(found);
    }
    let hour: u32 = number(&words[..1])?;
    let mut used = 1;
    let mut minute = 0;
    if let Some(m) = words.get(1).and_then(|w| w.parse::<u32>().ok()) {
        minute = m;
        used = 2;
    } else if let Some(m) = words.get(1).and_then(|w| number(&[w])) {
        // "seven thirty five". Below ten is no minute: "at seven one more time".
        let both = words.get(1..3).and_then(number).unwrap_or(m);
        if both >= 10 {
            minute = both;
            used = if both == m { 2 } else { 3 };
        }
    }
    let is_pm = |w: &str| ["pm", "p"].contains(&w);
    let is_am = |w: &str| ["am", "a"].contains(&w);
    let mut hour = hour;
    match words.get(used) {
        Some(w) if is_pm(w) => {
            hour = if hour < 12 { hour + 12 } else { hour };
            used += 1;
        }
        Some(w) if is_am(w) => {
            hour %= 12;
            used += 1;
        }
        _ => {}
    }
    // "p.m." is heard as two letters.
    if words.get(used) == Some(&"m") {
        used += 1;
    }
    (hour, used) = part_of_day(words, hour, used);
    (hour < 24 && minute < 60).then_some((hour, minute, used))
}

/// "... in the evening" after an hour.
fn part_of_day(words: &[&str], hour: u32, used: usize) -> (u32, usize) {
    match words.get(used..used + 3) {
        Some(["in", "the", "morning"]) => (hour, used + 3),
        Some(["in", "the", "afternoon" | "evening"]) if hour < 12 => (hour + 12, used + 3),
        _ => (hour, used),
    }
}

/// "Half past six", "a quarter to seven" and "ten to six".
fn clock_by_parts(words: &[&str]) -> Option<(u32, u32, usize)> {
    let skip = usize::from(words.first() == Some(&"a"));
    let part = match *words.get(skip)? {
        "half" => 30,
        "quarter" => 15,
        w => number(&[w]).filter(|n| [5, 10, 20, 25].contains(n))?,
    };
    let is_to = match *words.get(skip + 1)? {
        "past" => false,
        "to" => true,
        _ => return None,
    };
    let hour = number(words.get(skip + 2..skip + 3)?).filter(|h| (1..=12).contains(h))?;
    let (hour, used) = part_of_day(words, hour, skip + 3);
    Some(if is_to {
        ((hour + 23) % 24, 60 - part, used)
    } else {
        (hour, part, used)
    })
}

/// "One hour and thirty minutes", "an hour and a half" and "half an hour": the
/// seconds, and where the words after the time start.
fn long_time(words: &[&str]) -> Option<(u64, usize)> {
    let hour = words
        .iter()
        .position(|w| w.trim_end_matches('s') == "hour")?;
    let count = match words[hour.checked_sub(1)?] {
        "an" | "a" if hour >= 2 && words[hour - 2] == "half" => return Some((1800, hour + 1)),
        "an" | "a" => 1,
        _ => number(&words[hour.saturating_sub(2)..hour])?,
    };
    let hours = u64::from(count) * 3600;
    if words.get(hour + 1..hour + 4) == Some(&["and", "a", "half"]) {
        return Some((hours + 1800, hour + 4));
    }
    let from = hour + 1 + usize::from(words.get(hour + 1) == Some(&"and"));
    let minute = (from + 1..=from + 2).find(|at| {
        words
            .get(*at)
            .is_some_and(|w| w.trim_end_matches('s') == "minute")
    })?;
    let minutes = number(&words[from..minute])?;
    Some((hours + u64::from(minutes) * 60, minute + 1))
}

fn timers(whole: &str) -> Option<Job> {
    let words: Vec<&str> = whole.split(' ').collect();
    let has = |w: &str| words.contains(&w);
    let is_ours = has("timer")
        || has("alarm")
        || whole.starts_with("remind me")
        || whole.starts_with("wake me ")
        || whole.starts_with("get me up ");
    // "Stop the 10 minute timer" is no new timer.
    let is_other = [
        "stop", "cancel", "delete", "remove", "end", "how", "show", "when", "what",
    ]
    .iter()
    .any(|w| words.iter().take(2).any(|has| has == w));
    if !is_ours || is_other {
        return None;
    }
    // What to say at the end: "... to call Mom".
    let note = |from: usize| {
        let rest = words.get(from..).unwrap_or_default();
        let rest = rest.strip_prefix(&["to"]).unwrap_or(rest);
        rest.join(" ")
    };
    if let Some((seconds, end)) = long_time(&words) {
        let mut said = note(end);
        if said.is_empty() && whole.starts_with("remind me to ") {
            let end = words.iter().rposition(|w| *w == "in").unwrap_or(3);
            said = words[3..end.max(3)].join(" ");
        }
        // "Set a timer for half an hour" has the word "timer" at the end or before.
        let said = if said == "timer" { String::new() } else { said };
        return Some(Job::Timer(Duration::from_secs(seconds), said));
    }
    let before = |unit: &str| words.iter().position(|w| w.trim_end_matches('s') == unit);
    for (unit, seconds) in [("second", 1), ("minute", 60), ("hour", 3600)] {
        if let Some(at) = before(unit) {
            let count = match words[at.checked_sub(1)?] {
                "an" | "a" => 1,
                _ => number(&words[at.saturating_sub(2)..at])?,
            };
            let time = Duration::from_secs(u64::from(count) * seconds);
            let said = note(at + 1);
            // "remind me to call Mom in ten minutes"
            let said = if said.is_empty() && whole.starts_with("remind me to ") {
                let end = words.iter().rposition(|w| *w == "in").unwrap_or(at);
                words[3..end.max(3)].join(" ")
            } else {
                said
            };
            return (!time.is_zero()).then_some(Job::Timer(time, said));
        }
    }
    let at = words
        .iter()
        .rposition(|w| ["at", "for"].contains(w))
        .filter(|at| at + 1 < words.len())?;
    let (mut hour, mut minute, used) = clock(&words[at + 1..])?;
    let mut said = note(at + 1 + used);
    // "Wake me at six, no, make it half past five": the last time counts.
    if let Some((_, better)) = said.rsplit_once("make it ") {
        let better: Vec<&str> = better.split(' ').collect();
        (hour, minute, _) = clock(&better)?;
        said = String::new();
    }
    if said.is_empty() && whole.starts_with("remind me to ") {
        said = words[3..at.max(3)].join(" ");
    }
    Some(Job::Alarm(hour, minute, said))
}

/// "Sixty, no, forty" and "five no wait ten": the person changed their mind, so
/// only the last number stays.
fn last_thought(order: &str) -> String {
    let mut words: Vec<&str> = order.split(' ').collect();
    while let Some(no) = (1..words.len()).find(|&i| words[i] == "no") {
        let next = no + 1 + usize::from(words.get(no + 1) == Some(&"wait"));
        let is_number = |i: usize| words.get(i).is_some_and(|w| number(&[w]).is_some());
        if !is_number(no - 1) || !is_number(next) {
            break;
        }
        words.drain(no - 1..next);
    }
    words.join(" ")
}

/// Read one order. `None` when it is something else.
pub fn parse_with(said: &str, drives: &[char]) -> Option<Job> {
    let whole = key(&crate::edit::plain(said))
        .replace("wi fi", "wifi")
        .replace("p m", "pm")
        .replace("a m ", "am ");
    let whole = last_thought(whole.trim());
    let whole = whole.as_str();
    if whole.is_empty() || whole.split(' ').count() > 16 {
        return None;
    }
    if let Some(job) = timers(whole) {
        return Some(job);
    }
    let words = Said(whole.split(' ').collect());
    if words.0.first() == Some(&"uninstall") && words.0.len() > 1 {
        return Some(Job::Open("ms-settings:appsfeatures"));
    }
    sound(&words)
        .or_else(|| light(&words))
        .or_else(|| settings(&words))
        .or_else(|| switches(&words))
        .or_else(|| power(&words))
        .or_else(|| windows_and_tabs(&words))
        .or_else(|| media(&words))
        .or_else(|| text(&words, whole))
        .or_else(|| questions(&words, drives))
}

pub fn parse(said: &str) -> Option<Job> {
    parse_with(said, crate::local::drives())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(said: &str) -> Option<Job> {
        parse_with(said, &['C', 'D'])
    }

    fn chord(c: &str) -> Option<Job> {
        keys(&[c])
    }

    #[test]
    fn daily_orders_need_no_model() {
        use Job::*;
        for (said, want) in [
            ("volume to 50", Volume(50)),
            ("set the volume to 30 percent", Volume(30)),
            ("Set volume to fifty", Volume(50)),
            ("turn the volume up a bit", Louder(2)),
            ("make it louder", Louder(5)),
            ("it is too loud", Louder(-5)),
            ("turn the sound down a lot", Louder(-10)),
            ("brightness up", Brighter(20)),
            ("set the brightness to 50 percent", Brightness(50)),
            ("make the screen brighter", Brighter(20)),
            ("this is too bright", Brighter(-20)),
            ("the screen is too dark", Brighter(20)),
            ("dim the screen a little", Brighter(-8)),
            ("turn on bluetooth", Bluetooth(true)),
            ("turn off Wi-Fi", Wifi(false)),
            ("turn on dark mode", DarkMode(true)),
            ("switch to light mode", DarkMode(false)),
            ("turn off dark mode", DarkMode(false)),
            ("open wifi settings", Open("ms-settings:network-wifi")),
            ("open the sound settings", Open("ms-settings:sound")),
            (
                "turn on airplane mode",
                Open("ms-settings:network-airplanemode"),
            ),
            ("uninstall Zoom", Open("ms-settings:appsfeatures")),
            ("lock the computer", Lock),
            ("put the computer to sleep", Sleep),
            ("shut down the computer", ShutDown),
            ("turn off my PC", ShutDown),
            ("restart the computer", Restart),
            ("empty the recycle bin", EmptyBin),
            ("make this full screen", FullScreen),
            ("make this window full screen so I can see it", FullScreen),
            ("close all tabs", CloseAllTabs),
            ("skip forward ten seconds", Seek(10)),
            ("go back 30 seconds", Seek(-30)),
            ("rewind", Seek(-10)),
            ("skip ahead 2 minutes", Seek(120)),
            (
                "find the word budget on this page",
                FindText("budget".into()),
            ),
            ("what time is it", Time),
            ("what's the time", Time),
            ("what day is it today", Date),
            ("how much battery is left", Battery),
            ("how much space is left on my D drive", Space(Some('D'))),
            ("how big is my D drive", Space(Some('D'))),
            ("how much storage do I have", Space(None)),
            (
                "set a timer for ten minutes",
                Timer(Duration::from_secs(600), String::new()),
            ),
            (
                "remind me in 20 minutes to call Mom",
                Timer(Duration::from_secs(1200), "call mom".into()),
            ),
            (
                "remind me to call Mom in 5 minutes",
                Timer(Duration::from_secs(300), "call mom".into()),
            ),
            ("set an alarm for 7 am", Alarm(7, 0, String::new())),
            (
                "remind me at 5 30 pm to call Mom",
                Alarm(17, 30, "call mom".into()),
            ),
        ] {
            assert_eq!(job(said), Some(want), "{said}");
        }
    }

    #[test]
    fn everyday_words_for_a_known_order() {
        use Job::*;
        for (said, want) in [
            ("get me up at half past seven", Alarm(7, 30, String::new())),
            ("what is the battery at", Battery),
            ("get the wifi going", Wifi(true)),
            ("turn everything dark", DarkMode(true)),
            ("lock the system", Lock),
        ] {
            assert_eq!(job(said), Some(want), "{said}");
        }
        assert_eq!(job("everything went dark in the film"), None);
    }

    #[test]
    fn a_hundred_and_a_changed_mind() {
        assert_eq!(
            job("set the volume to one hundred percent"),
            Some(Job::Volume(100))
        );
        assert_eq!(job("volume seventy, no, thirty"), Some(Job::Volume(30)));
        assert_eq!(job("could be the volume to like twenty"), None);
        for huge in [
            "set the volume to 4000000000 hundred",
            "set a timer for 4294967295 hundred hours and 4294967295 minutes",
            "remind me in 999999999999 minutes to stop",
        ] {
            let _ = job(huge);
        }
        assert_eq!(job("set the volume to like twenty"), Some(Job::Volume(20)));
    }

    #[test]
    fn a_time_in_words_keeps_its_minutes() {
        use Job::{Alarm, Timer};
        let timer = |s, note: &str| Timer(Duration::from_secs(s), note.into());
        for (said, want) in [
            (
                "set an alarm for eight fifteen",
                Alarm(8, 15, String::new()),
            ),
            ("wake me at nine forty five", Alarm(9, 45, String::new())),
            (
                "set an alarm for half past four in the afternoon",
                Alarm(16, 30, String::new()),
            ),
            ("wake me at a quarter to nine", Alarm(8, 45, String::new())),
            ("wake me at twenty to six", Alarm(5, 40, String::new())),
            (
                "remind me at six to feed the cat",
                Alarm(6, 0, "feed the cat".into()),
            ),
            ("set a timer for two hours and ten minutes", timer(7800, "")),
            ("set a timer for an hour and a half", timer(5400, "")),
            (
                "set a timer for ten, no wait, twelve minutes",
                timer(720, ""),
            ),
            (
                "wake me at nine, no, make it half past eight",
                Alarm(8, 30, String::new()),
            ),
            ("set a half an hour timer", timer(1800, "")),
            (
                "remind me in one hour and five minutes to stretch",
                timer(3900, "stretch"),
            ),
            ("remind me in two hours to eat", timer(7200, "eat")),
        ] {
            assert_eq!(job(said), Some(want), "{said}");
        }
    }

    #[test]
    fn keys_for_windows_tabs_media_and_text() {
        for (said, c) in [
            ("switch window", "alt+tab"),
            ("go back to the last window", "alt+tab"),
            ("show me all windows", "win+tab"),
            ("minimize everything", "win+d"),
            ("go to the next tab", "control+tab"),
            ("go to the first tab", "control+1"),
            ("switch to tab 3", "control+3"),
            ("reopen the last tab", "control+shift+t"),
            ("open an incognito window", "control+shift+n"),
            ("open a new window", "control+n"),
            ("play some music", "playpause"),
            ("play the next song", "nexttrack"),
            ("skip this song", "nexttrack"),
            ("undo it", "control+z"),
            ("cut this", "control+x"),
            ("paste it here", "control+v"),
            ("select everything", "control+a"),
            ("save this", "control+s"),
            ("print this page", "control+p"),
            ("make the text bigger", "control+="),
            ("open the start menu", "control+escape"),
        ] {
            assert_eq!(job(said), chord(c), "{said}");
        }
    }

    #[test]
    fn sentences_about_other_things_are_left_alone() {
        for said in [
            "open YouTube",
            "exit full screen",
            "full screen",
            "save it as report",
            "undo the changes in the budget file and send it",
            "write an email to Sam that the sound is too loud in the office",
            "turn off the lights in the kitchen",
            "find flights to Oslo",
            "what is the time in Tokyo",
            "go to sleep",
            "play Inception from D drive",
            "close this window",
            "copy this file to the desktop",
            "the battery of my car is dead",
            "print the report and give it to Sam",
            "open Word",
            "it is too dark",
            "restart the video",
            "stop the 10 minute timer",
            "please cancel the timer for 10 minutes",
            "delete the alarm at 7",
            "save this for later in my notes",
            "turn it off",
        ] {
            assert_eq!(job(said), None, "{said}");
        }
    }
}
