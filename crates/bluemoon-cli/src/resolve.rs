//! Resolve a spoken Live target (`"the search field"`, `"second result"`, `@"Submit"`)
//! to an exact desktop coordinate.
//!
//! Order, cheapest first (mirrors Freefall's `live/resolve.py`):
//! 1. Fuzzy match + Windows UIA role + ordinal selection over live UIA elements (~0 ms).
//! 2. `Decider` choice question over up to 40 reading-order UIA elements.
//! 3. Vision `ModelProvider` grounder (`model.grounder` / `gemini-computer-use:`) on the newest frame.

use bluemoon_core::dsl::{parse_command, Command};
use bluemoon_llm::decide::{Decider, Question};
use bluemoon_llm::provider::{ChatRequest, ImageAttachment, Message, ModelProvider, Role};
use bluemoon_uia::tree::UiaElement;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub x: i32,
    pub y: i32,
    pub label: String,
    pub via: String,
    pub ms: f64,
    pub score: f64,
    pub role: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolverStats {
    pub uia: u64,
    pub uia_choice: u64,
    pub grounder: u64,
    pub miss: u64,
}

fn words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
                w[..w.len() - 1].to_string()
            } else {
                w.to_string()
            }
        })
        .collect()
}

fn is_stop_word(w: &str) -> bool {
    matches!(
        w,
        "the"
            | "a"
            | "an"
            | "on"
            | "in"
            | "of"
            | "to"
            | "at"
            | "for"
            | "please"
            | "that"
            | "this"
            | "it"
            | "one"
            | "item"
            | "element"
            | "named"
            | "called"
            | "labeled"
            | "with"
            | "list"
            | "page"
            | "screen"
            | "window"
            | "click"
            | "open"
            | "press"
            | "tap"
    )
}

fn ordinal_of(w: &str) -> Option<i32> {
    match w {
        "first" | "1st" => Some(1),
        "second" | "2nd" => Some(2),
        "third" | "3rd" => Some(3),
        "fourth" | "4th" => Some(4),
        "fifth" | "5th" => Some(5),
        "sixth" | "6th" => Some(6),
        "seventh" | "7th" => Some(7),
        "eighth" | "8th" => Some(8),
        "ninth" | "9th" => Some(9),
        "tenth" | "10th" => Some(10),
        "last" => Some(-1),
        _ => None,
    }
}

fn role_matches(role_word: &str, uia_role: &str) -> bool {
    match role_word {
        "field" | "box" | "input" | "textbox" | "searchbox" | "bar" => {
            matches!(uia_role, "Edit" | "Document" | "ComboBox" | "SearchBox")
        }
        "button" => matches!(uia_role, "Button" | "SplitButton" | "MenuItem"),
        "link" => uia_role == "Hyperlink",
        "checkbox" => uia_role == "CheckBox",
        "tab" => matches!(uia_role, "TabItem" | "RadioButton"),
        "menu" => matches!(uia_role, "MenuItem" | "Menu"),
        _ => false,
    }
}

fn describe_el(e: &UiaElement) -> String {
    let label = if !e.name.trim().is_empty() {
        e.name.trim()
    } else if !e.automation_id.trim().is_empty() {
        e.automation_id.trim()
    } else {
        e.value.as_deref().unwrap_or("")
    };
    format!("{} {:?}", e.role, label).trim().to_string()
}

fn score_element(content_words: &[String], role_words: &[String], e: &UiaElement) -> f64 {
    if e.rect.width <= 0 || e.rect.height <= 0 {
        return 0.0;
    }
    let combined = format!(
        "{} {} {} {}",
        e.name,
        e.automation_id,
        e.value.as_deref().unwrap_or(""),
        e.ancestor.as_deref().unwrap_or("")
    );
    let cw: HashSet<String> = words(&combined).into_iter().collect();
    let mut s = if content_words.is_empty() {
        if role_words.is_empty() {
            0.0
        } else {
            0.6
        }
    } else {
        let hits = content_words
            .iter()
            .filter(|w| {
                cw.contains(*w)
                    || cw.iter().any(|x| {
                        x.len() > 2 && (x.starts_with(w.as_str()) || w.starts_with(x.as_str()))
                    })
            })
            .count();
        hits as f64 / content_words.len() as f64
    };
    if !role_words.is_empty() {
        if role_words.iter().any(|rw| role_matches(rw, &e.role)) {
            s += 0.3;
        } else {
            s *= 0.5;
        }
    }
    if e.role == "Text" {
        s *= 0.8;
    } else if !bluemoon_uia::tree::is_actionable(&e.role) {
        s *= 0.6;
    }
    s.min(1.0)
}

/// Tier-1 Windows UIA fuzzy + role + ordinal matcher.
pub fn match_uia<'a>(
    target: &str,
    elements: &'a [UiaElement],
    threshold: f64,
) -> Option<(&'a UiaElement, f64)> {
    let toks = words(target);
    if toks.is_empty() || elements.is_empty() {
        return None;
    }
    let ordinal = toks.iter().find_map(|t| ordinal_of(t));
    let mut role_words = Vec::new();
    let mut content = Vec::new();
    for t in toks {
        if matches!(
            t.as_str(),
            "field"
                | "box"
                | "input"
                | "textbox"
                | "searchbox"
                | "bar"
                | "button"
                | "link"
                | "checkbox"
                | "tab"
                | "menu"
        ) {
            role_words.push(t);
        } else if !is_stop_word(&t) && ordinal_of(&t).is_none() {
            content.push(t);
        }
    }
    let mut scored: Vec<(f64, &UiaElement)> = elements
        .iter()
        .map(|e| (score_element(&content, &role_words, e), e))
        .filter(|(s, _)| *s > 0.0)
        .collect();
    if scored.is_empty() {
        return None;
    }
    let best = scored.iter().map(|(s, _)| *s).fold(0.0f64, f64::max);
    if best < threshold {
        return None;
    }
    if ordinal.is_none() {
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.rect.y.cmp(&b.1.rect.y))
        });
        return Some((scored[0].1, scored[0].0));
    }
    let ord = ordinal.unwrap();
    let mut group: Vec<&UiaElement> = scored
        .into_iter()
        .filter(|(s, _)| *s >= best - 0.15)
        .map(|(_, e)| e)
        .collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for e in &group {
        *counts.entry(e.role.as_str()).or_insert(0) += 1;
    }
    let chosen_role = counts
        .into_iter()
        .max_by_key(|(role, count)| (*count, *role != "Text"))
        .map(|(r, _)| r)
        .unwrap_or("");
    group.retain(|e| e.role == chosen_role);
    group.sort_by_key(|e| (e.rect.y / 8, e.rect.x));
    if group.is_empty() {
        return None;
    }
    let idx = if ord < 0 {
        group.len() - 1
    } else {
        (ord as usize).saturating_sub(1)
    };
    group.get(idx).map(|e| (*e, best))
}

/// Call a vision grounding model for one pixel or 0..1000 normalized point.
pub async fn ground_with_provider(
    provider: &dyn ModelProvider,
    target: &str,
    frame_jpeg: Vec<u8>,
    width: u32,
    height: u32,
) -> Option<(i32, i32)> {
    let uses_norm1000 = provider.name().starts_with("gemini:")
        || provider.name().starts_with("gemini-live:")
        || provider.name().starts_with("openrouter:google/");
    let unit_hint = if uses_norm1000 {
        "on a 0-1000 grid (0 0 top-left, 1000 1000 bottom-right)".to_string()
    } else {
        format!("in screenshot pixels (frame is {width}x{height})")
    };
    let req = ChatRequest {
        messages: vec![
            Message {
                role: Role::System,
                content: "You are a GUI grounding model. Output one Blue Moon DSL line only.".into(),
            },
            Message {
                role: Role::User,
                content: format!(
                    "Click the center of: {target}.\nReply with exactly one line `click X Y` {unit_hint}, or `say \"not found\"` if hidden."
                ),
            },
        ],
        images: vec![ImageAttachment::new(frame_jpeg)],
        max_tokens: 160,
    };
    let mut stream = provider.stream(req);
    let mut raw = String::new();
    while let Some(item) = stream.next().await {
        match item {
            Ok(delta) => raw.push_str(&delta),
            Err(_) => return None,
        }
    }
    for line in raw.lines() {
        if let Ok(Command::Click { x, y, .. } | Command::Double { x, y } | Command::Move { x, y }) =
            parse_command(line)
        {
            if uses_norm1000 && x <= 1000.0 && y <= 1000.0 {
                let px = ((x / 1000.0) * f64::from(width.max(1)))
                    .round()
                    .clamp(0.0, f64::from(width.saturating_sub(1))) as i32;
                let py = ((y / 1000.0) * f64::from(height.max(1)))
                    .round()
                    .clamp(0.0, f64::from(height.saturating_sub(1)))
                    as i32;
                return Some((px, py));
            }
            return Some((x.round() as i32, y.round() as i32));
        }
    }
    None
}

/// Unified 3-tier Live target resolver (UIA fuzzy -> Decider choice -> Vision grounder).
pub struct Resolver {
    pub decider: Option<Arc<dyn Decider>>,
    pub grounder: Option<Arc<dyn ModelProvider>>,
    pub stats: ResolverStats,
    pub max_choices: usize,
}

impl Resolver {
    pub fn new(
        decider: Option<Arc<dyn Decider>>,
        grounder: Option<Arc<dyn ModelProvider>>,
    ) -> Self {
        Self {
            decider,
            grounder,
            stats: ResolverStats::default(),
            max_choices: 40,
        }
    }

    pub async fn resolve(
        &mut self,
        target: &str,
        elements: &[UiaElement],
        frame: Option<(&[u8], u32, u32)>,
    ) -> Option<Found> {
        let t0 = Instant::now();
        // Tier 1: Direct UIA fuzzy/role/ordinal match (0 ms, no model call).
        if let Some((el, score)) = match_uia(target, elements, 0.5) {
            self.stats.uia += 1;
            let c = el.rect.center();
            return Some(Found {
                x: c.x.round() as i32,
                y: c.y.round() as i32,
                label: describe_el(el),
                via: "uia".into(),
                ms: t0.elapsed().as_secs_f64() * 1000.0,
                score,
                role: el.role.clone(),
            });
        }

        // Tier 2: Bounded Decider choice over numbered UIA candidates.
        if let Some(dec) = &self.decider {
            if !dec.is_local() && !elements.is_empty() {
                let mut usable: Vec<&UiaElement> = elements
                    .iter()
                    .filter(|e| e.rect.width > 0 && e.rect.height > 0)
                    .take(self.max_choices)
                    .collect();
                usable.sort_by_key(|e| (e.rect.y / 8, e.rect.x));
                let mut opts: Vec<String> = usable
                    .iter()
                    .enumerate()
                    .map(|(i, e)| {
                        let base = format!("{}. {}", i + 1, describe_el(e));
                        match &e.value {
                            Some(v) if !v.is_empty() => {
                                let short: String = v.chars().take(40).collect();
                                format!("{base} = {short:?}")
                            }
                            _ => base,
                        }
                    })
                    .collect();
                opts.push("none of these".into());
                let q = Question::choice(
                    "target",
                    opts.clone(),
                    format!("Elements of the app in reading order. Which one matches {target:?}?"),
                );
                let qs = [q];
                if let Ok(Ok(ans)) = tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    dec.decide(&qs, target, &[], None),
                )
                .await
                {
                    if let Some(choice) = ans.first().and_then(|a| a.choice.as_deref()) {
                        if let Some(idx) = opts.iter().position(|o| o == choice) {
                            if let Some(el) = usable.get(idx) {
                                self.stats.uia_choice += 1;
                                let c = el.rect.center();
                                return Some(Found {
                                    x: c.x.round() as i32,
                                    y: c.y.round() as i32,
                                    label: describe_el(el),
                                    via: format!("uia_choice:{}", dec.name()),
                                    ms: t0.elapsed().as_secs_f64() * 1000.0,
                                    score: 0.85,
                                    role: el.role.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }

        // Tier 3: Vision grounder on the newest screenshot frame.
        if let (Some(gr), Some((jpeg, w, h))) = (&self.grounder, frame) {
            if let Some((x, y)) =
                ground_with_provider(gr.as_ref(), target, jpeg.to_vec(), w, h).await
            {
                self.stats.grounder += 1;
                return Some(Found {
                    x,
                    y,
                    label: target.to_string(),
                    via: format!("grounder:{}", gr.name()),
                    ms: t0.elapsed().as_secs_f64() * 1000.0,
                    score: 0.8,
                    role: String::new(),
                });
            }
        }

        self.stats.miss += 1;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluemoon_core::types::Rect;
    use bluemoon_llm::decide::FakeDecider;

    fn el(id: u32, role: &str, name: &str, x: i32, y: i32) -> UiaElement {
        UiaElement {
            id,
            role: role.into(),
            name: name.into(),
            automation_id: String::new(),
            value: None,
            rect: Rect::new(x, y, 80, 24),
            enabled: true,
            is_password: false,
            patterns: vec!["Invoke".into()],
            runtime_id: vec![],
            dialog: None,
            ancestor: None,
        }
    }

    #[tokio::test]
    async fn resolves_uia_ordinals_then_decider_choice_then_grounder() {
        let elements = vec![
            el(1, "Edit", "Search field", 100, 50),
            el(2, "Button", "Result alpha", 100, 120),
            el(3, "Button", "Result beta", 100, 160),
        ];
        let mut r = Resolver::new(None, None);
        let search = r
            .resolve("the search field", &elements, None)
            .await
            .unwrap();
        assert_eq!((search.x, search.y), (140, 62));
        assert_eq!(search.via, "uia");

        let second = r
            .resolve("second result button", &elements, None)
            .await
            .unwrap();
        assert_eq!((second.x, second.y), (140, 172));
        assert_eq!(r.stats.uia, 2);

        // Tier-2 Decider choice when wording doesn't lexically match UIA name.
        let dec = Arc::new(FakeDecider::with_answers(vec![bluemoon_llm::Answer {
            name: "target".into(),
            kind: bluemoon_llm::QuestionKind::Choice(vec!["1. Edit \"Search field\"".into()]),
            probability: None,
            choice: Some("1. Edit \"Search field\"".into()),
            score: None,
            probabilities: None,
            confidence: Some(0.9),
            backend: "fake".into(),
            latency_ms: 1.0,
        }]));
        let mut r2 = Resolver::new(Some(dec), None);
        let chosen = r2.resolve("query box", &elements, None).await.unwrap();
        assert!(chosen.via.starts_with("uia_choice"));
        assert_eq!(r2.stats.uia_choice, 1);

        // Tier-3 vision grounder fallback.
        let mut r3 = Resolver::new(
            None,
            Some(Arc::new(bluemoon_llm::mock::MockProvider::new(
                "mock:grounder",
                vec![bluemoon_llm::mock::MockStep::Text("click 333 444\n".into())],
            ))),
        );
        let grounded = r3
            .resolve(
                "unlabeled icon",
                &elements,
                Some((&[0xFF, 0xD8, 0xFF, 0xD9], 1280, 720)),
            )
            .await
            .unwrap();
        assert_eq!((grounded.x, grounded.y), (333, 444));
        assert!(grounded.via.starts_with("grounder:"));
    }
}
