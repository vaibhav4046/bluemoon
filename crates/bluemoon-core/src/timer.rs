//! Timers and reminders that fire while the process runs.
//!
//! A timer is one sleeping thread plus a callback. That is enough for the
//! handful of reminders a person sets, needs no async runtime, and keeps the
//! scheduler testable with a plain channel. Timers do not survive the
//! process: in the tray/daemon they outlive the conversation, in a one-shot
//! `bluemoon run` they stop when the run ends.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Parse `90s`, `5m`, `1h30m`, `1.5m`, `250ms`, `2 min` into milliseconds.
///
/// A bare number is rejected on purpose: `timer 5` is ambiguous, and a wrong
/// unit can mean a five-second nap instead of a five-minute reminder.
pub fn parse_duration(text: &str) -> Result<u64, String> {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return Err("empty duration".into());
    }
    let mut total = 0f64;
    let mut num = String::new();
    let mut unit = String::new();
    let mut parts = 0u32;
    for ch in t.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            if !unit.is_empty() {
                total += part_value(&num, &unit)?;
                num.clear();
                unit.clear();
                parts += 1;
            }
            num.push(ch);
        } else if ch.is_ascii_alphabetic() {
            unit.push(ch);
        } else if ch.is_whitespace() {
            continue;
        } else {
            return Err(format!("{ch:?} is not part of a duration"));
        }
    }
    if !num.is_empty() || !unit.is_empty() {
        total += part_value(&num, &unit)?;
        parts += 1;
    }
    if parts == 0 || total <= 0.0 {
        return Err(format!("{text:?} is not a positive duration"));
    }
    if total > 7.0 * 86_400_000.0 {
        return Err("durations longer than a week are not supported".into());
    }
    Ok(total.round() as u64)
}

fn part_value(num: &str, unit: &str) -> Result<f64, String> {
    if num.is_empty() {
        return Err(format!("missing number before {unit:?}"));
    }
    let n: f64 = num
        .parse()
        .map_err(|_| format!("{num:?} is not a number"))?;
    if n < 0.0 {
        return Err("negative duration".into());
    }
    let scale = match unit {
        "ms" | "msec" | "millis" | "milliseconds" => 1.0,
        "s" | "sec" | "secs" | "second" | "seconds" => 1_000.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_000.0,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000.0,
        "d" | "day" | "days" => 86_400_000.0,
        other => return Err(format!("unknown duration unit {other:?}")),
    };
    Ok(n * scale)
}

/// Human form for logs: `1h 30m`, `5m`, `12s`, `250ms`.
pub fn describe_duration(ms: u64) -> String {
    let h = ms / 3_600_000;
    let m = (ms % 3_600_000) / 60_000;
    let s = (ms % 60_000) / 1_000;
    let rest = ms % 1_000;
    let mut out = String::new();
    if h > 0 {
        out.push_str(&format!("{h}h "));
    }
    if m > 0 {
        out.push_str(&format!("{m}m "));
    }
    if s > 0 {
        out.push_str(&format!("{s}s "));
    }
    if rest > 0 && h == 0 && m == 0 {
        out.push_str(&format!("{rest}ms "));
    }
    out.trim().to_string()
}

/// Schedules reminders; cheap to clone and share across threads.
#[derive(Clone, Default)]
pub struct TimerBoard {
    inner: Arc<BoardInner>,
}

#[derive(Default)]
struct BoardInner {
    next_id: AtomicU64,
}

impl TimerBoard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fire `on_fire(label)` after `delay`. Returns the timer id.
    ///
    /// The callback runs on the timer's own thread, never on the caller's.
    pub fn schedule<F>(&self, delay: Duration, label: impl Into<String>, on_fire: F) -> u64
    where
        F: FnOnce(&str) + Send + 'static,
    {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let label = label.into();
        let spawned = std::thread::Builder::new()
            .name(format!("bluemoon-timer-{id}"))
            .spawn(move || {
                std::thread::sleep(delay);
                on_fire(&label);
            });
        if spawned.is_err() {
            // No thread available: fire nothing rather than block the caller.
            return 0;
        }
        id
    }

    /// How many timers were scheduled so far (including fired ones).
    pub fn scheduled(&self) -> u64 {
        self.inner.next_id.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn parses_common_durations() {
        for (text, ms) in [
            ("5m", 300_000),
            ("90s", 90_000),
            ("1h30m", 5_400_000),
            ("1.5m", 90_000),
            ("250ms", 250),
            ("2 min", 120_000),
            ("1 hour 2 minutes 3 seconds", 3_723_000),
            ("45", 0),
        ] {
            if text == "45" {
                assert!(parse_duration(text).is_err(), "bare numbers are rejected");
            } else {
                assert_eq!(parse_duration(text), Ok(ms), "{text}");
            }
        }
    }

    #[test]
    fn rejects_bad_durations() {
        for text in ["", "abc", "5x", "m", "5 minutes garbage"] {
            assert!(parse_duration(text).is_err(), "{text:?} should be rejected");
        }
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("8d").is_err());
    }

    #[test]
    fn describes_durations() {
        assert_eq!(describe_duration(300_000), "5m");
        assert_eq!(describe_duration(5_400_000), "1h 30m");
        assert_eq!(describe_duration(12_500), "12s 500ms");
        assert_eq!(describe_duration(250), "250ms");
    }

    #[test]
    fn timer_fires_after_the_delay() {
        let board = TimerBoard::new();
        let (tx, rx) = mpsc::channel();
        let id = board.schedule(Duration::from_millis(30), "tea", move |label| {
            tx.send(label.to_string()).unwrap();
        });
        assert!(id > 0);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "tea");
        assert_eq!(board.scheduled(), 1);
    }

    #[test]
    fn timers_run_independently() {
        let board = TimerBoard::new();
        let (tx, rx) = mpsc::channel();
        for (delay, label) in [(20u64, "fast"), (80, "slow")] {
            let tx = tx.clone();
            board.schedule(Duration::from_millis(delay), label, move |l| {
                tx.send(l.to_string()).unwrap();
            });
        }
        drop(tx);
        let mut got = vec![
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        ];
        got.sort();
        assert_eq!(got, vec!["fast".to_string(), "slow".to_string()]);
    }
}
