//! Acts while the user still speaks: "open Chrome, go to YouTube and search
//! for lofi". A part of the sentence is complete when the next part starts.

use crate::phrases::{close_target, open_many, route_in, Action};
use crate::words::key;

/// These take all words after them, also "and": "type salt and pepper".
const TAKES_THE_REST: &[&str] = &[
    "type",
    "write",
    "bullet point",
    "say",
    "ask",
    "search",
    "google",
    "translate",
    "rename",
    "remember",
    "when i say",
    "i meant",
    "no i meant",
    "save this as",
    "new folder",
    "make a",
    "create a",
    "show me how",
    "teach me",
    "how do i",
];
/// Sites with their own search, when they were opened just before.
const SITES: &[&str] = &["youtube", "github", "wikipedia", "amazon", "maps", "reddit"];

/// The parts of a sentence that are commands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Parts {
    /// Complete: another part comes after them.
    pub done: Vec<String>,
    /// The last part. More words can still come.
    pub last: String,
}

fn takes_the_rest(part: &str) -> bool {
    let said = key(&crate::edit::plain(part));
    let said = without_fillers(&said);
    TAKES_THE_REST
        .iter()
        .any(|w| said == *w || said.starts_with(&format!("{w} ")))
}

/// "please type" and "can you write" start with words that say nothing.
fn without_fillers(said: &str) -> &str {
    const FILLERS: &[&str] = &[
        "please ",
        "now ",
        "okay ",
        "ok ",
        "can you ",
        "could you ",
        "go and ",
        "go ",
    ];
    let mut said = said;
    while let Some(rest) = FILLERS.iter().find_map(|f| said.strip_prefix(f)) {
        said = rest;
    }
    said
}

/// "open the budget chat": no application has that name, so it is a thing in
/// the window or a website. The agent finds it.
pub fn is_on_the_page(part: &str) -> bool {
    if crate::local::parse(part).is_some() || crate::everyday::parse(part).is_some() {
        return false;
    }
    if crate::edit::keys(part).is_some() || crate::edit::tabs(part).is_some() {
        return false;
    }
    let said = key(&crate::edit::plain(part));
    // "go " is a filler word, but not in "go to".
    let said = if said.starts_with("go to ") {
        said.as_str()
    } else {
        without_fillers(&said)
    };
    // "Go to Hacker News": two or more words that no program has are a website.
    // Alone it fails, so it stays with the words that come after it.
    let is_long_name = opens(said).is_some_and(|name| name.split(' ').count() >= 2);
    if !said.starts_with("open the ") && !is_long_name {
        return false;
    }
    opens(said).is_some_and(|name| {
        let (name, _) = crate::apps::want(&name);
        !crate::apps::is_known(name, crate::apps::installed())
    })
}

/// True for words that a rule can do now, with no model.
pub fn is_command(part: &str) -> bool {
    if is_on_the_page(part) {
        return false;
    }
    !matches!(route_in(part, true, true), Action::Ignore)
}

/// Split at "and", "then" and commas, but only after a part that is a command.
/// So "split Chrome and Notepad" stays one part.
pub fn split(text: &str) -> Parts {
    let mut parts = Parts::default();
    // "Go to D drive and play Inception" is one order about one file.
    if matches!(
        crate::local::parse(text),
        Some(crate::local::Local::File { .. })
    ) {
        parts.last = plain_end(text);
        return parts;
    }
    let mut part: Vec<&str> = Vec::new();
    for word in text.split_whitespace() {
        let said = part.join(" ");
        let joins = ["and", "then"].contains(&key(word).as_str());
        let after_comma = part.last().is_some_and(|w| w.ends_with([',', '.', ';']));
        if (joins || after_comma) && !takes_the_rest(&said) && is_command(&said) {
            parts.done.push(plain_end(&said));
            part.clear();
        }
        // "and then open": the joining words belong to no part.
        if joins && part.is_empty() {
            continue;
        }
        part.push(word);
    }
    parts.last = plain_end(&part.join(" "));
    // "open Chrome and Notepad": the second name has no verb.
    let verbless = |last: &str, before: &str| {
        let both = format!("{} and {last}", key(before));
        (key(before).starts_with("open ") && open_many(&both).is_some())
            .then(|| format!("open {last}"))
    };
    if let Some(open) = parts
        .done
        .last()
        .filter(|_| !parts.last.is_empty() && !is_command(&parts.last))
        .and_then(|before| verbless(&parts.last, before))
    {
        parts.last = open;
    }
    parts
}

fn plain_end(part: &str) -> String {
    part.trim_end_matches([',', '.', ';', ' ']).to_string()
}

/// True when the words hold a web address such as "github.com". The recognizer
/// often hears an address wrong.
pub fn names_an_address(words: &str) -> bool {
    words.split_whitespace().any(|word| {
        word.trim_end_matches(['.', ',', '?', '!'])
            .rsplit_once('.')
            .is_some_and(|(name, end)| {
                !name.is_empty() && end.len() >= 2 && end.chars().all(|c| c.is_ascii_alphabetic())
            })
    })
}

/// True when a part can run before the sentence ends: it is easy to undo, and
/// it never sends, confirms or closes. An address waits for the whole
/// sentence, which helps to correct it.
pub fn may_run_early(part: &str) -> bool {
    let said = key(part);
    let sends = said.starts_with("press")
        || said.starts_with("click")
        || said == "confirm"
        || [
            "delete", "close", "send", "submit", "lock", "restart", "shut", "sign", "empty",
        ]
        .iter()
        .any(|w| said.split(' ').any(|s| s == *w));
    // The name of a file is not complete before the sentence ends.
    let names_a_file = matches!(
        crate::local::parse(part),
        Some(crate::local::Local::File { .. })
    );
    let can_change = crate::everyday::parse(part).is_some_and(|job| !job.is_complete());
    !sends
        && !can_change
        && !names_a_file
        && !names_an_address(part)
        && close_target(&said).is_none()
        && matches!(route_in(part, true, true), Action::Command(_))
}

/// "search Google for rust" says where to search.
fn names_a_site(words: &str) -> bool {
    let first = words.split(' ').next().unwrap_or_default();
    SITES.contains(&first) || ["google", "github", "bing", "the"].contains(&first)
}

/// The site in the browser in front, from its title.
pub fn site_in_title(title: &str) -> Option<&'static str> {
    let title = title.to_lowercase();
    // A result page of Google can name a site too: "youtube - Google Search".
    if title.contains("google search") {
        return None;
    }
    SITES.iter().copied().find(|site| {
        title
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == *site)
    })
}

/// "search for lofi" after "open YouTube" means a search on YouTube.
pub fn in_context(part: &str, opened: Option<&str>) -> String {
    let said = key(part);
    let words = said
        .strip_prefix("search for ")
        .or_else(|| said.strip_prefix("search "));
    match (words, opened.filter(|o| SITES.contains(o))) {
        (Some(words), Some(site)) if !names_a_site(words) => {
            format!("search {site} for {words}")
        }
        _ => part.to_string(),
    }
}

/// The application that a part opens.
pub fn opens(part: &str) -> Option<String> {
    let said = key(&crate::edit::plain(part));
    let name = said
        .strip_prefix("open ")
        .or_else(|| said.strip_prefix("go to "))
        .or_else(|| said.strip_prefix("switch to "))?;
    let name = name.strip_prefix("the ").unwrap_or(name);
    Some(crate::apps::want(name).0.to_string())
}

/// What already ran in the sentence in progress.
#[derive(Debug, Default)]
pub struct Progress {
    id: u64,
    /// Parts that ran, as they were heard then.
    pub ran: Vec<String>,
    before: Vec<String>,
}

impl Progress {
    fn enter(&mut self, id: u64) {
        if self.id != id {
            *self = Self {
                id,
                ..Self::default()
            };
        }
    }

    /// The parts that can run now. Two looks at the audio must agree on a part,
    /// or two more words must follow it, because the recognizer can still
    /// change its mind about the newest words.
    pub fn ready(&mut self, id: u64, text: &str) -> Vec<String> {
        self.enter(id);
        let parts = split(text);
        let follows = parts.last.split_whitespace().count();
        let count = parts.done.len();
        let mut out = Vec::new();
        for (n, part) in parts.done.iter().enumerate().skip(self.ran.len()) {
            let agreed = self.before.get(n).is_some_and(|b| key(b) == key(part));
            let is_newest = n + 1 == count;
            if !may_run_early(part) || (is_newest && !agreed && follows < 2) {
                break;
            }
            out.push(part.clone());
        }
        self.ran.extend(out.iter().cloned());
        self.before = parts.done;
        out
    }

    /// The parts that are left when the sentence ends. `None` when the sentence
    /// is one ordinary command, or has a part that no rule knows and nothing ran.
    pub fn rest(&mut self, id: u64, text: &str) -> Option<Vec<String>> {
        self.enter(id);
        let parts = split(text);
        let mut all = parts.done;
        if !parts.last.is_empty() {
            all.push(parts.last);
        }
        if self.ran.is_empty() && (all.len() < 2 || !all.iter().all(|p| is_command(p))) {
            return None;
        }
        // The final text can differ a little. Parts that ran do not run again.
        // A comma that went away joins a part that ran with the next one.
        let joined: Vec<String> = all
            .iter()
            .zip(&self.ran)
            .filter_map(|(now, ran)| {
                let (now, ran) = (key(now), key(ran));
                let more = now.strip_prefix(&format!("{ran} "))?;
                let more = more.strip_prefix("and ").unwrap_or(more);
                is_command(more).then(|| more.to_string())
            })
            .collect();
        let new = all.into_iter().skip(self.ran.len());
        let mut left: Vec<String> = joined.into_iter().chain(new).collect();
        // "close" waits for "confirm", so it comes last.
        left.sort_by_key(|p| close_target(&key(p)).is_some());
        Some(left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_site_wins_over_the_page_in_front() {
        let said = "search google for rust";
        assert_eq!(in_context(said, Some("youtube")), said);
    }

    #[test]
    fn a_thing_in_the_window_is_no_application() {
        let said = "open the budget chat and pin it";
        assert_eq!(all(said), [said]);
        assert!(!is_command("open the budget chat"));
        assert!(is_command("open the YouTube website"));
    }

    #[test]
    fn a_search_stays_on_the_site_in_front() {
        let site = |t| site_in_title(t);
        assert_eq!(site("(3) YouTube - Google Chrome"), Some("youtube"));
        assert_eq!(site("Oslo - Wikipedia - Google Chrome"), Some("wikipedia"));
        assert_eq!(site("youtube - Google Search - Google Chrome"), None);
        assert_eq!(site("New Tab - Google Chrome"), None);
    }

    #[test]
    fn a_polite_sentence_keeps_its_words() {
        assert_eq!(
            all("please type salt and pepper"),
            ["please type salt and pepper"]
        );
        assert_eq!(
            all("can you type mute and wait"),
            ["can you type mute and wait"]
        );
    }

    #[test]
    fn a_website_with_a_long_name_stays_with_its_sentence() {
        let said = "go to Open Food Facts and search for oat milk";
        let parts = split(said);
        assert!(parts.done.is_empty(), "{:?}", parts.done);
        assert_eq!(parts.last, said);
        assert!(!split("open Chrome and search for oat milk").done.is_empty());
    }

    #[test]
    fn a_comma_that_went_away_loses_no_command() {
        let mut p = Progress::default();
        assert_eq!(p.ready(1, "open Chrome, new tab and"), ["open Chrome"]);
        assert_eq!(p.rest(1, "open Chrome new tab").unwrap(), ["new tab"]);
        for part in ["close tab", "send it", "lock the computer"] {
            assert!(!may_run_early(part), "{part}");
        }
    }

    fn all(text: &str) -> Vec<String> {
        let p = split(text);
        p.done.into_iter().chain([p.last]).collect()
    }

    #[test]
    fn a_sentence_splits_into_its_commands() {
        assert_eq!(
            all("Open Chrome, go to YouTube and search for lofi beats."),
            ["Open Chrome", "go to YouTube", "search for lofi beats"]
        );
        assert_eq!(
            all("Mute and then open Notepad then type salt and pepper."),
            ["Mute", "open Notepad", "type salt and pepper"]
        );
        assert_eq!(
            all("open Chrome and Notepad"),
            ["open Chrome", "open Notepad"]
        );
    }

    #[test]
    fn one_command_stays_one() {
        for said in [
            "split chrome and notepad",
            "type bread and butter",
            "search for salt and pepper",
            "new tab",
        ] {
            assert_eq!(all(said), [said]);
        }
    }

    #[test]
    fn a_part_runs_when_the_next_one_starts() {
        let mut p = Progress::default();
        assert!(p.ready(1, "Open Chrome").is_empty());
        assert!(p.ready(1, "Open Chrome and").is_empty());
        assert_eq!(p.ready(1, "Open Chrome and go to"), ["Open Chrome"]);
        // It does not run again.
        assert!(p.ready(1, "Open Chrome and go to YouTube").is_empty());
        assert_eq!(
            p.rest(1, "Open Chrome and go to YouTube."),
            Some(vec!["go to YouTube".into()])
        );
        // A new sentence starts from nothing.
        assert_eq!(p.rest(2, "New tab."), None);
    }

    #[test]
    fn risky_parts_wait_for_the_end() {
        let mut p = Progress::default();
        for said in ["close notepad", "click send", "press enter", "delete line"] {
            assert!(!may_run_early(said), "{said}");
        }
        assert!(p
            .ready(1, "Close Notepad and open the calculator")
            .is_empty());
        assert_eq!(
            p.rest(1, "Close Notepad and open the calculator"),
            Some(vec!["open the calculator".into(), "Close Notepad".into()])
        );
    }

    #[test]
    fn talk_never_becomes_steps() {
        let mut p = Progress::default();
        let talk = "I like tea and my sister likes coffee";
        assert!(p.ready(1, talk).is_empty());
        assert_eq!(p.rest(1, talk), None);
    }

    #[test]
    fn a_search_uses_the_open_site() {
        assert_eq!(
            in_context("search for lofi", Some("youtube")),
            "search youtube for lofi"
        );
        assert_eq!(
            in_context("search for lofi", Some("chrome")),
            "search for lofi"
        );
        assert_eq!(opens("Go to YouTube"), Some("youtube".into()));
        assert_eq!(opens("mute"), None);
    }
}

#[cfg(test)]
mod address_tests {
    use super::may_run_early;

    #[test]
    fn a_heard_address_waits_for_the_whole_sentence() {
        assert!(!may_run_early("go to arcive.org"));
        assert!(!may_run_early("open gethub.com."));
        assert!(may_run_early("open Chrome"));
    }
}
