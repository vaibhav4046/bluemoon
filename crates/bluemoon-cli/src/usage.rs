//! How much Blue Moon used the models today, and a limit for one day.

use bluemoon_core::hardware::local_day;
use bluemoon_llm::meter::{self, Use};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Day {
    /// Local date as a number: 20261225.
    day: u32,
    calls: u64,
    input: u64,
    output: u64,
}

impl Day {
    fn add(&self, day: u32, new: Use) -> Self {
        let old = if self.day == day {
            self.clone()
        } else {
            Self::default()
        };
        Self {
            day,
            calls: old.calls + new.calls,
            input: old.input + new.input,
            output: old.output + new.output,
        }
    }

    fn tokens(&self) -> u64 {
        self.input + self.output
    }

    fn said(&self) -> String {
        format!(
            "Today: {} model calls, at least {} tokens.",
            with_commas(self.calls),
            with_commas(self.tokens())
        )
    }
}

fn with_commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, c) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn file() -> Option<PathBuf> {
    Some(crate::memory::folder()?.join("usage.json"))
}

/// Add the newest use to the file of today.
fn today() -> Day {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let path = file();
    let old: Day = path
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let now = old.add(local_day(), meter::take());
    if let (Some(path), true) = (path, now != old) {
        let saved = serde_json::to_vec(&now)
            .map_err(|e| e.to_string())
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
        if let Err(e) = saved {
            eprintln!("cannot save the use of today: {e}");
        }
    }
    now
}

/// The answer to "how much did I use today".
pub fn answer(said: &str) -> Option<String> {
    const ASKS: &[&str] = &[
        "usage",
        "show usage",
        "show my usage",
        "show the usage",
        "show me my usage",
        "what is my usage",
        "what's my usage",
        "how much did i use",
        "how much did i use today",
        "how much have i used",
        "how much have i used today",
        "show the cost",
        "how many tokens did i use",
        "how many tokens did i use today",
    ];
    ASKS.contains(&crate::words::key(said).as_str())
        .then(|| today().said())
}

/// The question when the limit of the day is reached. A limit of 0 is no limit.
pub fn over_limit(limit: u64) -> Option<String> {
    let now = today();
    is_over(&now, limit).then(|| {
        format!(
            "You used {} tokens today. Your limit is {}. Go on? Say yes or no.",
            with_commas(now.tokens()),
            with_commas(limit)
        )
    })
}

fn is_over(day: &Day, limit: u64) -> bool {
    limit > 0 && day.tokens() >= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_day_starts_at_zero() {
        let new = Use {
            calls: 1,
            input: 900,
            output: 100,
        };
        let first = Day::default().add(20_261_225, new);
        let second = first.add(20_261_225, new);
        assert_eq!((second.calls, second.tokens()), (2, 2000));
        assert_eq!(second.add(20_261_226, new).tokens(), 1000);
        assert!(is_over(&second, 2000) && !is_over(&second, 2001));
        assert!(!is_over(&second, 0), "0 is no limit");
    }

    #[test]
    fn the_answer_is_short_and_only_for_the_question() {
        let day = Day {
            day: 1,
            calls: 84,
            input: 1_200_000,
            output: 345,
        };
        assert_eq!(
            day.said(),
            "Today: 84 model calls, at least 1,200,345 tokens."
        );
        assert_eq!(answer("open the usage report of the company"), None);
    }
}
