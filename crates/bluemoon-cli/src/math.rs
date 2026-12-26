//! "What is 48 times 17?" A model can press the wrong keys of a calculator.
//! This is exact, needs no model, and answers at once.

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Number(f64),
    Plus,
    Minus,
    Times,
    Over,
    /// "15 percent of 240"
    PercentOf,
    Percent,
    Squared,
}

/// Words that start a question about numbers.
const ASKS: &[&str] = &[
    "what is",
    "what's",
    "whats",
    "how much is",
    "calculate",
    "compute",
    "work out",
    "workout",
];

pub(crate) fn small_number(word: &str) -> Option<f64> {
    const WORDS: &[&str] = &[
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: &[&str] = &[
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    if let Some(n) = WORDS.iter().position(|w| *w == word) {
        return Some(n as f64);
    }
    if let Some(n) = TENS.iter().position(|w| *w == word) {
        return Some((n as f64 + 2.0) * 10.0);
    }
    word.split_once('-')
        .and_then(|(tens, one)| Some(small_number(tens)? + small_number(one)?))
}

fn digits(word: &str) -> Option<f64> {
    let plain = word.replace(',', "");
    let is_number = plain.starts_with(|c: char| c.is_ascii_digit())
        && plain.chars().all(|c| c.is_ascii_digit() || c == '.');
    is_number.then(|| plain.parse().ok()).flatten()
}

/// Read a number in digits or in words, and say how many words it took.
fn number(words: &[&str]) -> Option<(f64, usize)> {
    let first = *words.first()?;
    if let Some(n) = digits(first) {
        let scale = match words.get(1).copied() {
            Some("thousand") => 1_000.0,
            Some("million") => 1_000_000.0,
            _ => return Some((n, 1)),
        };
        return Some((n * scale, 2));
    }
    let (mut total, mut part, mut used) = (0.0, small_number(first)?, 1);
    while let Some(word) = words.get(used).copied() {
        match word {
            "hundred" => part *= 100.0,
            "thousand" => (total, part) = (total + part * 1_000.0, 0.0),
            "million" => (total, part) = (total + part * 1_000_000.0, 0.0),
            // "four hundred and two"
            "and"
                if words
                    .get(used + 1)
                    .is_some_and(|w| small_number(w).is_some()) => {}
            _ => match small_number(word) {
                Some(n) if part % 100.0 == 0.0 || (part % 10.0 == 0.0 && n < 10.0) => part += n,
                _ => break,
            },
        }
        used += 1;
    }
    Some((total + part, used))
}

/// "6x7" and "6 x 7" mean times. The "x" in "six" is a letter.
fn lone_x(text: &str) -> String {
    let letters: Vec<char> = text.chars().collect();
    let fits = |c: Option<&char>| c.is_none_or(|c| c.is_ascii_digit() || c.is_whitespace());
    let mut out = String::new();
    for (i, c) in letters.iter().enumerate() {
        let before = i.checked_sub(1).and_then(|i| letters.get(i));
        if *c == 'x' && fits(before) && fits(letters.get(i + 1)) {
            out.push_str(" times ");
        } else {
            out.push(*c);
        }
    }
    out
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let spaced = lone_x(text)
        .replace(['*', '×'], " times ")
        .replace(['/', '÷'], " over ")
        .replace('+', " plus ")
        .replace('%', " percent ")
        .replace(" - ", " minus ")
        .replace('=', " ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let next = words.get(at + 1).copied().unwrap_or_default();
        let (token, used) = match (words[at], next) {
            ("plus", _) => (Token::Plus, 1),
            ("minus", _) => (Token::Minus, 1),
            ("times", _) => (Token::Times, 1),
            ("multiplied" | "divided", "by") => {
                let is_times = words[at] == "multiplied";
                (if is_times { Token::Times } else { Token::Over }, 2)
            }
            ("over", _) => (Token::Over, 1),
            ("percent", "of") => (Token::PercentOf, 2),
            ("percent", _) => (Token::Percent, 1),
            ("squared", _) => (Token::Squared, 1),
            _ => {
                let (n, used) = number(&words[at..])?;
                (Token::Number(n), used)
            }
        };
        out.push(token);
        at += used;
    }
    Some(out)
}

/// Times and over come before plus and minus. "200 plus 10 percent" adds a
/// tenth of 200.
fn value(tokens: &[Token]) -> Option<f64> {
    let mut items = tokens.iter().copied().peekable();
    // A number, what follows it, and whether it stands alone with "percent".
    let mut take = || -> Option<(f64, Option<Token>, bool)> {
        let Token::Number(mut n) = items.next()? else {
            return None;
        };
        let mut is_percent = false;
        loop {
            match items.next() {
                Some(Token::Squared) => n *= n,
                Some(Token::Percent) => {
                    n /= 100.0;
                    is_percent = true;
                }
                other => return Some((n, other, is_percent)),
            }
        }
    };
    let (mut sum, mut sign) = (0.0, 1.0);
    // "50 percent plus 50 percent" adds two halves.
    let (mut product, mut then, starts_with_percent) = take()?;
    while let Some(operator) = then {
        let (n, next, is_percent) = take()?;
        match operator {
            Token::Times => product *= n,
            Token::Over if n == 0.0 => return None,
            Token::Over => product /= n,
            Token::PercentOf => product = product / 100.0 * n,
            Token::Plus | Token::Minus => {
                sum += sign * product;
                sign = if operator == Token::Plus { 1.0 } else { -1.0 };
                let ends = matches!(next, None | Some(Token::Plus | Token::Minus));
                let of_sum = is_percent && ends && !starts_with_percent;
                product = if of_sum { sum * n } else { n };
            }
            _ => return None,
        }
        then = next;
    }
    Some(sum + sign * product)
}

fn show(n: f64) -> String {
    let rounded = format!("{:.6}", n.abs());
    let (whole, part) = rounded.split_once('.').unwrap_or((&rounded, ""));
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let part = part.trim_end_matches('0');
    let point = if part.is_empty() { "" } else { "." };
    let sign = if n < 0.0 { "-" } else { "" };
    format!("{sign}{grouped}{point}{part}")
}

/// The answer to a calculation. `None` when the words are something else.
pub fn answer(spoken: &str) -> Option<String> {
    let said = spoken.trim().to_lowercase();
    let said = said.trim_end_matches(['.', '?', '!']);
    let said = said.strip_prefix("please ").unwrap_or(said);
    let rest = ASKS
        .iter()
        .find_map(|a| said.strip_prefix(a))
        .unwrap_or(said);
    let rest = rest.trim().trim_end_matches(" in the calculator");
    let tokens = tokens(rest)?;
    // One number alone is no question.
    (tokens.len() >= 2)
        .then(|| value(&tokens))
        .flatten()
        .filter(|n| n.is_finite() && n.abs() < 1e15)
        .map(show)
}

/// True for words that ask about numbers, also when there is no answer.
pub fn is_question(spoken: &str) -> bool {
    let said = spoken.trim().to_lowercase();
    ASKS.iter().any(|a| said.starts_with(a))
}

/// The words for the last result inside "type ...".
pub fn means_answer(words: &str) -> bool {
    ["the answer", "the result", "that number"].contains(&words)
}

/// "type the answer" writes the last result.
pub fn wants_answer(words: &str) -> bool {
    [
        "type the answer",
        "type the result",
        "write the answer",
        "write the result",
        "type that number",
        "paste the answer",
    ]
    .contains(&words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculations_are_exact() {
        for (said, right) in [
            ("Work out 48 times 17.", "816"),
            ("workout 48 x 17", "816"),
            ("What is 2 plus 3 times 4?", "14"),
            ("what is 1,250 divided by 8", "156.25"),
            ("How much is 15 percent of 240?", "36"),
            ("calculate twenty-five squared", "625"),
            ("four hundred and two minus ninety nine", "303"),
            ("what is 3 thousand times 4", "12,000"),
            ("10 minus 12", "-2"),
            ("10% of 50", "5"),
            ("What is six times seven?", "42"),
            ("6x7", "42"),
            ("what is 200 plus 10 percent", "220"),
            ("200 minus 10 percent", "180"),
            ("50 times 10 percent", "5"),
            ("what is 50 percent plus 50 percent", "1"),
        ] {
            assert_eq!(answer(said).as_deref(), Some(right), "{said}");
        }
    }

    #[test]
    fn other_words_are_no_calculation() {
        for said in [
            "what is rust",
            "48",
            "open 2 windows",
            "what is 5 divided by 0",
            "three times a day",
            "times",
            "",
            "click 5",
        ] {
            assert_eq!(answer(said), None, "{said}");
        }
    }
}
