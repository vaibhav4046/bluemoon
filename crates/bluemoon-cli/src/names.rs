//! A name that the ear got wrong. Speech gives "Certy" for the package "serde".
//! The step model knows the names; it only needs to be told which known name
//! sounds like a word of the task. The model decides if it fits.

use crate::apps::sound;

/// Words that show the site, and the best-known names there.
const SITES: &[(&[&str], &str)] = &[
    (
        &["crates", "cargo", "rust"],
        "serde tokio rand regex clap reqwest hyper anyhow thiserror tracing chrono itertools \
         rayon axum actix sqlx diesel tauri bevy syn quote futures bytes",
    ),
    (
        &["npm", "node", "javascript", "typescript"],
        "react vue angular svelte express lodash axios webpack vite rollup esbuild eslint \
         prettier jest mocha chalk commander next nuxt vitest zod",
    ),
    (
        &["pypi", "python", "pip"],
        "numpy pandas requests flask django fastapi pytest scipy matplotlib pillow sqlalchemy \
         pydantic boto3 setuptools torch tensorflow transformers seaborn celery",
    ),
    (
        &["github", "gitlab", "repository"],
        "kubernetes pytorch ansible terraform prometheus grafana nginx redis postgres linux \
         vscode deno bun",
    ),
    (&["arxiv", "archive"], "arXiv"),
    (
        &["hugging", "huggingface"],
        "llama mistral qwen whisper gemma",
    ),
];

/// Words of a task that are never a package name.
const USUAL: &[&str] = &[
    "find",
    "show",
    "open",
    "search",
    "look",
    "list",
    "sort",
    "page",
    "site",
    "file",
    "view",
    "read",
    "play",
    "stop",
    "start",
    "close",
    "save",
    "copy",
    "move",
    "send",
    "with",
    "from",
    "this",
    "that",
    "then",
    "them",
    "what",
    "when",
    "where",
    "which",
    "latest",
    "newest",
    "release",
    "releases",
    "issue",
    "issues",
    "pull",
    "version",
    "versions",
    "docs",
    "package",
    "packages",
    "crate",
    "crates",
    "repository",
    "repo",
    "github",
    "results",
    "image",
    "images",
    "video",
    "videos",
    "star",
    "stars",
    "fork",
    "code",
    "about",
    "into",
    "only",
    "first",
    "next",
    "the",
    "a",
    "an",
    "on",
    "of",
    "and",
    "to",
    "for",
    "in",
    "is",
    "it",
    "its",
    "all",
    "me",
    "my",
];

/// A name stands before one of these words.
const NOUNS: &[&str] = &[
    "repository",
    "repo",
    "crate",
    "package",
    "library",
    "project",
    "framework",
    "module",
];

/// "find Certy on crates.io": a name stands between one of these and "on".
const ASKS: &[&str] = &["find", "open", "search", "for", "get", "show", "install"];

/// The words that stand where a name stands, two together first. Only these can
/// be a name: matched by sound alone, "three" was "tauri" and "back" webpack.
fn names_said(said: &[String]) -> Vec<String> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (at, word) in said.iter().enumerate() {
        if NOUNS.contains(&word.as_str()) {
            spans.push((at.saturating_sub(2), at));
        }
        if word == "called" || word == "named" {
            spans.push((at + 1, at + 3));
        }
        let asks = |back: usize| {
            at.checked_sub(back)
                .is_some_and(|i| ASKS.contains(&said[i].as_str()))
        };
        if word == "on" && (asks(2) || asks(3)) {
            spans.push((at.saturating_sub(2), at));
        }
    }
    let mut out = Vec::new();
    for (from, to) in spans {
        let words: Vec<&String> = said
            .iter()
            .take(to)
            .skip(from)
            .filter(|word| !USUAL.contains(&word.as_str()))
            .collect();
        // "cooper netties" is one name.
        if let [first, second] = words[..] {
            out.push(format!("{first}{second}"));
        }
        out.extend(words.into_iter().cloned());
    }
    out
}

/// One line for the prompt: known names that sound like a word of the task.
/// Empty when the task and the window name none of these sites.
pub fn hint(task: &str, title: &str) -> String {
    let split = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let said = split(task);
    let mut place = split(title);
    place.extend(said.iter().cloned());
    let names_the = |cue: &&str| place.iter().any(|word| word == cue);
    // A repository can hold any of the packages.
    let is_code = ["github", "gitlab", "repository"].iter().any(names_the);
    let known: Vec<&str> = SITES
        .iter()
        .enumerate()
        .filter(|(i, (cues, _))| (is_code && *i < 4) || cues.iter().any(names_the))
        .flat_map(|(_, (_, names))| names.split_whitespace())
        .collect();
    let mut found: Vec<String> = Vec::new();
    for heard in names_said(&said) {
        if heard.len() < 4 || known.iter().any(|name| name.eq_ignore_ascii_case(&heard)) {
            continue;
        }
        let one = heard.strip_suffix('s').unwrap_or(&heard);
        let sounds = [sound(&heard), sound(one)];
        let like = known.iter().find(|name| {
            let target = sound(name);
            target.len() > 1 && sounds.contains(&target)
        });
        if let Some(name) = like {
            found.push(format!("\"{heard}\" can be {name}"));
        }
        if found.len() == 3 {
            break;
        }
    }
    if found.is_empty() {
        String::new()
    } else {
        format!("\nSpeech can get a name wrong: {}.", found.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::hint;

    #[test]
    fn a_name_that_sounds_like_a_known_one_is_offered() {
        for (task, name) in [
            ("find Certy on crates.io and show all its versions", "serde"),
            ("find certies on crates dot io", "serde"),
            (
                "open the releases of the Tokyo repository on GitHub",
                "tokio",
            ),
            (
                "open the num pie package on the Python package index",
                "numpy",
            ),
        ] {
            let line = hint(task, "");
            assert!(line.contains(&format!("can be {name}")), "{task}: {line}");
        }
    }

    #[test]
    fn nothing_is_offered_away_from_a_code_site() {
        assert_eq!(hint("book a flight to Tokyo", "Flights - Edge"), "");
        assert_eq!(hint("sort the results by price", "Amazon - Chrome"), "");
        // Usual words of a task do not become a name, also on a code site.
        assert_eq!(hint("show the site and sort it", "crates.io"), "");
        // A name that is right needs no line.
        assert_eq!(hint("find serde on crates.io", ""), "");
    }

    /// Every test sentence on a GitHub window, where all the names are in play.
    /// Without the rule about where a name stands, 660 of them got a hint.
    #[test]
    fn everyday_sentences_get_no_name() {
        let files = [
            include_str!("../../../benchmarks/bmb/evals/wild-1.txt"),
            include_str!("../../../benchmarks/bmb/evals/wild-2.txt"),
            include_str!("../../../benchmarks/bmb/evals/wild-3.txt"),
            include_str!("../../../benchmarks/bmb/evals/wild-4.txt"),
        ];
        let said: Vec<&str> = files
            .iter()
            .flat_map(|file| file.lines())
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.rsplit_once('~').map(|(_, said)| said.trim()))
            .collect();
        assert!(said.len() > 400, "{}", said.len());
        let hints: Vec<String> = said
            .iter()
            .map(|task| hint(task, "Issues - GitHub - Chrome"))
            .filter(|line| !line.is_empty())
            .collect();
        assert!(hints.len() <= 5, "{} hints: {hints:?}", hints.len());
    }
}
