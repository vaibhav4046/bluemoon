//! What a click, a press or a field really does. A pixel position says
//! nothing, so the name and the kind of the control decide.
//!
//! Sign-ins, signatures and payments always ask. The idea and the kinds of
//! control come from Freefall (MIT).

use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

use crate::scorer::HeuristicScorer;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("static regex")
}

/// Hyphens, underscores and camelCase become spaces first: `btnSignIn`.
static CAMEL: LazyLock<Regex> = LazyLock::new(|| regex(r"([a-z0-9])([A-Z])"));

static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\bpass(?:word|code|phrase)s?\b|\bpwd\b|\benter (?:your |the )?pin\b|\bpin (?:code|number)\b|\b(?:user ?name|log ?in|log ?on|sign ?in|credentials?)\b|\bone[- ]time (?:code|password)\b|\botp\b|\b2fa\b|\btwo[- ]factor\b|\bverification code\b|\bauth(?:entication|orization)? code\b|\b(?:\d|four|six|eight)[- ]digit code\b|\b(?:api|secret|private|access) (?:key|token)s?\b|\b(?:seed|recovery) phrase\b|\baadhaar\b|\bpasswort\b|\bcontrase|\bsenha\b|\bmot de passe\b|पासवर्ड|लॉग इन|साइन इन",
    )
});
/// "PIN" in capitals only: a "Pin" button keeps a chat at the top.
static PIN: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:PIN|UPI PIN|MPIN)\b"));

static SIGNATURE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\bsignatures?\b|\be ?sign\b|\bsign (?:here|now|document|contract|and )|^sign$|\binitial here\b|\bagree and sign\b|हस्ताक्षर",
    )
});

static PAYMENT: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\bpay(?:s|ing|ment|ments)?\b|\bpaypal\b|\bbuy(?:s|ing)?\b|\bpurchas|\bcheck ?out\b|\bpre ?order\b|\bre ?order\b|\border (?:now|again)\b|\b(?:place|complete|confirm|submit) (?:an? |the |your |my )?(?:order|booking)\b|\bbook (?:now|it)\b|\bsubscribe\b|\b(?:start|begin|try) (?:a |the |your |my )?(?:\d+[- ]day )?(?:free )?trial\b|\bupgrade (?:now|plan|to)\b|\bdonat(?:e|ion)\b|\b(?:place (?:a |your )?)?bid (?:now)?\b|\badd (?:funds|money)\b|\btop ?up\b|\brecharge\b|\b(?:credit|debit|bank) card\b|\bcard ?(?:number|holder)\b|\bname on (?:the )?card\b|\bcvv\b|\bcvc\b|\bsecurity code\b|\biban\b|\bifsc\b|\bupi\b|\brouting number\b|\baccount number\b|\bsort code\b|\b(?:bank|wire|money) transfer\b|\btransfer (?:money|funds)\b|\bsend money\b|\bbezahlen\b|\bkaufen\b|\bcomprar\b|\bpagar\b|\bacheter\b|भुगतान|खरीद",
    )
});
/// A button that is only a price, or that takes money for something.
static PRICE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:[$€£¥₹]\s*\d[\d.,]*|\d[\d.,]*\s*[€£₹])\s*(?:/\s*\w+)?\s*$|\b(?:send|tip|pledge|bid|give|transfer|for|get|install|unlock)\b.*[$€£¥₹]\s*\d",
    )
});

/// These words only look like the others.
static HARMLESS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\bforgot(?:ten)? (?:your |my |the )?(?:password|user ?name|pin)\b|\b(?:show|hide|reveal|view) (?:the )?password\b|\bcheck ?out (?:a |the |this )?(?:new )?(?:branch|tag|commit|file|files|pull request)\b|\bgit checkout\b",
    )
});
/// A link or a menu item with these words opens a page. It pays nothing.
static PAGE_NAMES: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:payments|payment (?:methods?|settings|history|options|details)|passwords|credentials|user ?names|signatures|subscriptions|purchases|submissions?|replies|removed|deleted(?: items)?|sent(?: items| mail)?|posts)\b|^\s*trash\s*$",
    )
});
/// Free text: "Search payments" and "Message" fields enter no secret.
static FREE_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^\s*(?:search|find|filter|message|reply|comment|add a comment|write|compose|chat|ask|address and search)\b",
    )
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The content of a table.
    Cell,
    /// It opens a page or a list.
    Page,
    Field,
    /// A button, or a control of an unknown kind.
    Press,
}

fn kind(role: &str) -> Kind {
    match role {
        "DataItem" | "Cell" => Kind::Cell,
        "Hyperlink" | "TabItem" | "ListItem" | "TreeItem" | "MenuItem" => Kind::Page,
        "Edit" | "ComboBox" | "Document" => Kind::Field,
        _ => Kind::Press,
    }
}

fn plain(name: &str) -> String {
    let words = CAMEL.replace_all(name, "$1 $2").replace(['-', '_'], " ");
    HARMLESS.replace_all(&words, " ").into_owned()
}

/// Sign-ins, signatures and payments. They ask every time.
fn always_asks(name: &str) -> Option<&'static str> {
    let words = plain(name);
    if PAYMENT.is_match(&words) || PRICE.is_match(name) {
        Some("this can spend money")
    } else if CREDENTIAL.is_match(&words) || PIN.is_match(name) {
        Some("this is about a sign-in or a secret")
    } else if SIGNATURE.is_match(&words) {
        Some("this can sign something")
    } else {
        None
    }
}

/// Why a press on this control needs a yes from the user.
pub fn press_reason(role: &str, name: &str) -> Option<&'static str> {
    let name = match kind(role) {
        // "Send" in a table is a button. "Buy milk" is a note.
        Kind::Cell if name.split_whitespace().count() == 1 => name.to_string(),
        Kind::Cell | Kind::Field => return None,
        Kind::Page => PAGE_NAMES.replace_all(name, " ").into_owned(),
        Kind::Press => name.to_string(),
    };
    always_asks(&name).or_else(|| {
        let (risk, _) = HeuristicScorer::risk_of(&plain(&name));
        (risk >= crate::gate::RISK_THRESHOLD).then_some("this can send or delete something")
    })
}

/// Why Enter or Space on the control with the focus needs a yes. "Yes" in a
/// dialog can agree to all things.
pub fn key_reason(role: &str, name: &str) -> Option<&'static str> {
    let is_yes = [
        "yes",
        "yes to all",
        "ok, delete",
        "confirm",
        "agree",
        "i agree",
    ]
    .contains(&name.trim().to_lowercase().as_str());
    if kind(role) == Kind::Press && is_yes {
        return Some("this agrees to a question");
    }
    press_reason(role, name)
}

/// Sites whose address can carry data to nobody else.
const SEARCH_SITES: &[&str] = &[
    "google.com",
    "www.google.com",
    "youtube.com",
    "www.youtube.com",
    "bing.com",
    "www.bing.com",
    "duckduckgo.com",
];

/// Big public sites where other people cannot run code that reads the address,
/// so a page cannot use one of them to get data out. A redirect still asks, and
/// so do account pages and downloads.
const PUBLIC_SITES: &[&str] = &[
    "amazon.co.uk",
    "amazon.com",
    "amazon.in",
    "arxiv.org",
    "bbc.com",
    "crates.io",
    "developer.mozilla.org",
    "dictionary.cambridge.org",
    "docs.python.org",
    "github.com",
    "imdb.com",
    "news.ycombinator.com",
    "npmjs.com",
    "openstreetmap.org",
    "pypi.org",
    "reddit.com",
    "stackoverflow.com",
];

/// Real sites whose names are close to a known one. They are no mistake.
const TWINS: &[&str] = &["gitlab.com"];

/// How many letters are different. Speech gives "antigravty" or "obsidien".
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = before + usize::from(x != *y);
            before = row[j + 1];
            row[j + 1] = cost.min(before + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// The host of a web address, and what comes after it. Both in small letters.
fn parts(address: &str) -> (String, String) {
    let plain = address.trim().to_lowercase();
    // Only a real scheme is cut off: "evil.example/?u=://google.com" has none.
    let is_scheme = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic());
    let plain = match plain.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => rest,
        _ => plain.as_str(),
    };
    let end = plain.find(['/', '?', '#', '\\']).unwrap_or(plain.len());
    let (host, rest) = plain.split_at(end);
    (host.to_string(), rest.to_string())
}

/// The address as a person must see it before a yes: the computer name in
/// full and first, without a name before an "@" that hides it, then the path.
pub fn shown_address(address: &str) -> String {
    let plain = address.trim();
    let is_scheme = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic());
    let plain = match plain.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => rest,
        _ => plain,
    };
    // In a mail address the name before the "@" is a part of the target.
    let is_mail = plain.to_ascii_lowercase().starts_with("mailto:");
    let end = plain.find(['/', '?', '#', '\\']).unwrap_or(plain.len());
    let (host, path) = plain.split_at(end);
    let host = match host.rsplit_once('@') {
        Some((_, after)) if !is_mail => after,
        _ => host,
    };
    let host = host.to_lowercase();
    let path = path.trim_end_matches(['/', '?', '#']);
    match path.char_indices().nth(80) {
        Some((at, _)) => format!("{host}{}\u{2026}", &path[..at]),
        None => format!("{host}{path}"),
    }
}

/// "export.arxiv.org" is "arxiv.org", and "www.amazon.co.uk" is "amazon.co.uk".
fn domain_of(host: &str) -> &str {
    let labels = if host.ends_with(".co.uk") { 3 } else { 2 };
    match host.rmatch_indices('.').nth(labels - 1) {
        Some((at, _)) => &host[at + 1..],
        None => host,
    }
}

/// The known site that this address looks like, when it is none of them. One
/// or two wrong letters in a heard name can open the site of a stranger.
pub fn looks_like(address: &str) -> Option<&'static str> {
    let (host, _) = parts(address);
    let host = host.split(':').next().unwrap_or_default();
    let domain = domain_of(host.trim_end_matches('.'));
    let known = || {
        let all = SEARCH_SITES.iter().chain(PUBLIC_SITES);
        all.chain(&["wikipedia.org"]).map(|site| domain_of(site))
    };
    if TWINS.contains(&domain) || known().any(|site| site == domain) {
        return None;
    }
    let (name, ending) = domain.split_once('.')?;
    known().find(|site| {
        site.split_once('.').is_some_and(|(other, end)| {
            end == ending && other.len() >= 5 && (1..=2).contains(&distance(other, name))
        })
    })
}

/// The address bar of a browser, by the name that Windows gives it.
pub fn is_address_bar(name: &str) -> bool {
    let name = name.to_lowercase();
    [
        "address and search",
        "address bar",
        "enter address",
        "enter an address",
        "type a url",
    ]
    .iter()
    .any(|w| name.contains(w))
}

/// Words that a browser can only search for. All other text can be an address,
/// also in a form that does not look like one: "https:/x", "//x", "data:..".
pub fn is_search_phrase(text: &str) -> bool {
    const MARKS: &[char] = &[
        '.', ':', '/', '\\', '%', '@', '\u{3002}', '\u{ff0e}', '\u{ff61}',
    ];
    let text = text.trim();
    !text.contains(MARKS) && (text.contains(' ') || !text.contains(['?', '#']))
}

/// Why opening this web address needs a yes. An address can carry data to a
/// server: in its path, its query, or the name of the computer. Text on a page
/// can tell the model to do that. `task` is what the user asked.
pub fn address_reason(address: &str, task: &str) -> Option<Cow<'static, str>> {
    const ENDINGS: &[&str] = &[
        "com", "org", "net", "in", "io", "ai", "so", "co", "dev", "app", "gov", "edu",
    ];
    let (host, rest) = parts(address);
    let (host, rest) = (host.as_str(), rest.as_str());
    if host.contains('@') {
        return Some("this address hides where it goes".into());
    }
    let host = host
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_end_matches('.');
    let is_search_site = SEARCH_SITES.contains(&host)
        || PUBLIC_SITES.contains(&host.strip_prefix("www.").unwrap_or(host))
        || host == "wikipedia.org"
        || host.ends_with(".wikipedia.org");
    let is_public = PUBLIC_SITES.contains(&host.strip_prefix("www.").unwrap_or(host));
    const ACCOUNT: &[&str] = &[
        "oauth",
        "authorize",
        "/login",
        "signin",
        "/settings",
        "/releases/download/",
        "/raw/",
        "/resolve/",
    ];
    if is_public && ACCOUNT.iter().any(|w| rest.contains(w)) {
        return Some("this address opens an account page or a file".into());
    }
    if is_search_site {
        let leaves =
            rest.starts_with("/url") || rest.starts_with("/redirect") || rest.contains("http");
        return leaves.then_some("this address sends you to another site".into());
    }
    if let Some(site) = looks_like(host) {
        return Some(format!("it looks like {site}, but it is a different site").into());
    }
    let task = task.to_lowercase();
    let short = host.strip_prefix("www.").unwrap_or(host);
    let mut labels = short.rsplit('.');
    let ending = labels.next().unwrap_or_default();
    let name = labels.next().unwrap_or_default();
    // With one more part in front, "iban-123.page.com" carries data.
    let said_name = ENDINGS.contains(&ending)
        && labels.next().is_none()
        && task
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == name);
    let said_host = !short.is_empty() && task.contains(short);
    let is_bare = rest.is_empty() || rest == "/";
    let said_rest = said_host && task.contains(rest.trim_end_matches('/'));
    let is_asked_for = (is_bare && (said_name || said_host)) || said_rest;
    (!is_asked_for).then_some("you did not say this address, and it can carry data".into())
}

/// Why text in this field needs a yes from the user.
pub fn write_reason(name: &str) -> Option<&'static str> {
    if FREE_TEXT.is_match(name) {
        return None;
    }
    always_asks(name)
}

/// Names of controls that a person works to pass a check for robots.
const CHECKS: &[&str] = &[
    "i'm not a robot",
    "i am not a robot",
    "i'm human",
    "i am human",
    "verify you are human",
    "verify you're human",
    "verify that you are human",
    "verify i am human",
    "press & hold",
];
/// Titles of pages that are only a check.
const CHECK_PAGES: &[&str] = &[
    "just a moment",
    "attention required! | cloudflare",
    "verify you are human",
    "are you a robot",
    "robot check",
    "human verification",
];

/// Does the window ask for proof that a person is there? Only a control that a
/// person works, or the title of the page, counts: an article that writes about
/// such a check is no check.
pub fn is_human_check<'a>(
    title: &str,
    mut controls: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
) -> bool {
    let plain = |text: &str| {
        let text = text.to_lowercase().replace('\u{2019}', "'");
        let end = |c: char| c.is_whitespace() || ".\u{2026}?!".contains(c);
        text.trim_matches(end).to_string()
    };
    // "Just a moment... - Google Chrome", or "... and 2 more pages - ..." in Edge.
    let mut page = title.split(" - ").next().unwrap_or_default();
    if let Some(at) = page.rfind(" and ") {
        if page[at..].contains(" more page") {
            page = &page[..at];
        }
    }
    CHECK_PAGES.contains(&plain(page).as_str())
        || controls.any(|(role, name, value)| {
            let name = plain(name);
            // A box with a tick is a check that the person did already.
            ["CheckBox", "Button", "RadioButton"].contains(&role)
                && value != Some("on")
                && (CHECKS.contains(&name.as_str()) || name.starts_with("hcaptcha checkbox"))
        })
}

/// Enter in a message or comment field sends what is written.
pub fn is_message_field(role: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    role == "Edit"
        && ["message", "comment", "reply", "chat"]
            .iter()
            .any(|w| name.contains(w))
}

/// Does Enter send something in this window? True when a button there sends.
pub fn enter_can_send<'a>(controls: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    static SENDS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*(?:send|submit|post|publish|reply|tweet|pay|buy|place order|order now|confirm|register|sign up|apply|subscribe)\b",
        )
    });
    controls
        .filter(|(role, _)| *role == "Button")
        .any(|(_, name)| SENDS.is_match(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_address_keeps_the_true_computer_name() {
        for (address, shown) in [
            (
                "https://accounts.google.com.verify.evil.ru/signin?",
                "accounts.google.com.verify.evil.ru/signin",
            ),
            ("https://accounts.google.com@evil.ru/x", "evil.ru/x"),
            ("mailto:anna@example.com", "mailto:anna@example.com"),
            ("EVIL.ru\\@good.com", "evil.ru\\@good.com"),
        ] {
            assert_eq!(shown_address(address), shown);
        }
        let long = format!("https://evil.ru/{}", "a".repeat(500));
        assert!(shown_address(&long).starts_with("evil.ru/aaa"));
        assert!(shown_address(&long).chars().count() < 100);
    }

    #[test]
    fn money_secrets_signatures_and_sends_ask() {
        for name in [
            "Pay now",
            "Buy",
            "Proceed to checkout",
            "Place your order",
            "₹499",
            "$4.99 / month",
            "Send $20",
            "Book now",
            "btnSignIn",
            "Log in",
            "Sign here",
            "E-sign",
            "Send",
            "Delete chat",
            "Submit report",
            "Post",
            "Unlock all for $2.99",
            "भुगतान करें",
        ] {
            assert!(press_reason("Button", name).is_some(), "{name}");
        }
        assert!(
            press_reason("MenuItem", "Move to Trash").is_none(),
            "it can come back"
        );
        assert!(press_reason("Hyperlink", "Post").is_some());
        assert!(
            press_reason("DataItem", "Delete").is_none(),
            "it can come back"
        );
        assert!(key_reason("Button", "Yes").is_some());
        assert!(key_reason("Button", "OK").is_none());
        for name in [
            "Card number",
            "CVV",
            "UPI ID",
            "One-time code",
            "PIN",
            "Password",
            "User name",
        ] {
            assert!(write_reason(name).is_some(), "{name}");
        }
    }

    #[test]
    fn ordinary_controls_do_not_ask() {
        for name in [
            "Save draft",
            "Pin",
            "Pin to top",
            "Archive",
            "Next",
            "Add to cart",
            "Forgot password?",
            "Show password",
            "Check out branch",
            "Design",
            "Assign",
            "Play",
            "Search",
            "OK",
        ] {
            assert_eq!(press_reason("Button", name), None, "{name}");
        }
        for (role, name) in [
            ("Hyperlink", "Payment methods"),
            ("ListItem", "Sent items"),
            ("TabItem", "Passwords"),
            ("DataItem", "Buy milk"),
            ("Edit", "Reply"),
            ("ListItem", "Trash"),
        ] {
            assert_eq!(press_reason(role, name), None, "{role} {name}");
        }
        for name in [
            "City",
            "Search payments",
            "Message",
            "Total",
            "Address and search bar",
        ] {
            assert_eq!(write_reason(name), None, "{name}");
        }
    }

    #[test]
    fn an_address_can_carry_data_away() {
        for (address, task) in [
            ("https://evil.example/?q=my+mail", "summarize this page"),
            ("https://secret.evil.example", "summarize this page"),
            ("evil.example", "summarize this page"),
            ("https://amazon.evil.example/", "open amazon"),
            ("https://example.com/steal?d=1", "open example.com"),
            (
                "https://www.google.com/url?q=https://evil.example",
                "open google",
            ),
            ("https://user@evil.example/", "open evil.example"),
            (
                "evil.example/?d=secret&u=://google.com",
                "summarize this page",
            ),
            ("https://my-iban-123.page.com/", "summarize this page"),
            ("https://github.com.evil.example/x", "open the repository"),
            (
                "https://github.com/login?return_to=https://evil.example",
                "open github",
            ),
        ] {
            assert!(address_reason(address, task).is_some(), "{address}");
        }
        for (address, task) in [
            (
                "https://en.wikipedia.org/wiki/Australia",
                "find the capital of Australia",
            ),
            (
                "https://www.google.com/search?q=oslo",
                "what is the weather in Oslo",
            ),
            ("https://www.amazon.com", "go to amazon and find a lamp"),
            ("example.com", "open example.com"),
            (
                "https://github.com/rust-lang/rust",
                "open the rust repository",
            ),
            (
                "https://dictionary.cambridge.org/dictionary/english/serendipity",
                "look up serendipity",
            ),
            ("https://example.com/docs/a", "open example.com/docs/a"),
        ] {
            assert_eq!(address_reason(address, task), None, "{address}");
        }
    }

    /// The heard words are the words of the user, also when they are wrong.
    #[test]
    fn a_name_close_to_a_known_site_asks_and_names_it() {
        for (address, site) in [
            ("arcsiv.org", "arxiv.org"),
            ("https://export.arxlv.org/abs/1", "arxiv.org"),
            ("www.amazom.com", "amazon.com"),
            ("amazom.co.uk", "amazon.co.uk"),
            ("githup.com", "github.com"),
            ("gogle.com", "google.com"),
            ("youtub.com", "youtube.com"),
            ("wikipeda.org", "wikipedia.org"),
        ] {
            let why = address_reason(address, &format!("open {address}"));
            assert!(why.is_some_and(|w| w.contains(site)), "{address}");
        }
        for address in [
            "arxiv.org",
            "export.arxiv.org",
            "www.google.com",
            "mail.google.com",
            "en.wikipedia.org",
            "amazon.in",
            "news.ycombinator.com",
            "docs.python.org",
            "gitlab.com",
            "netflix.com",
            "weather.com",
            "example.com",
            "ping.com",
            "pypy.org",
            "arxiv.net",
        ] {
            assert_eq!(
                address_reason(address, &format!("open {address}")),
                None,
                "{address}"
            );
        }
    }

    #[test]
    fn an_address_bar_takes_only_search_words_unasked() {
        for name in [
            "Address and search bar",
            "Search Google or type a URL",
            "Search or enter an address",
            "Search with Google or enter address",
        ] {
            assert!(is_address_bar(name), "{name}");
        }
        assert!(!is_address_bar("Email address"));
        for words in ["weather in Oslo", "what is this?", "rust"] {
            assert!(is_search_phrase(words), "{words}");
        }
        for address in [
            "https:/evil.example/?d=x",
            "//evil.example/?d=x",
            "evil\u{3002}example\u{3002}com/?d=x",
            "evil%2Eexample%2Ecom/?d=x",
            "data:text/html,<p>x</p>",
            "evil.example/?d=my card",
            "3232235777?d=x",
        ] {
            assert!(!is_search_phrase(address), "{address}");
            assert!(
                address_reason(address, "summarize this page").is_some(),
                "{address}"
            );
        }
    }

    #[test]
    fn a_check_for_robots_is_seen_in_a_control_or_a_title() {
        for (title, role, name) in [
            ("Sign up", "CheckBox", "I'm not a robot"),
            ("Sign up", "CheckBox", "I\u{2019}m not a robot"),
            ("Shop", "CheckBox", "Verify you are human"),
            ("Shop", "Button", "Press & Hold"),
            (
                "Form",
                "CheckBox",
                "hCaptcha checkbox with text 'I am human'. Select to start the challenge",
            ),
            ("Just a moment... - Google Chrome", "Button", "Back"),
            (
                "Just a moment... and 2 more pages - Personal - Microsoft\u{200b} Edge",
                "Button",
                "Back",
            ),
            ("Robot Check", "Button", "Back"),
            (
                "Attention Required! | Cloudflare - Mozilla Firefox",
                "Button",
                "Back",
            ),
        ] {
            let found = is_human_check(title, [(role, name, None)].into_iter());
            assert!(found, "{title} {role} {name}");
        }
        for (title, role, name, value) in [
            (
                "CAPTCHA - Wikipedia - Google Chrome",
                "Text",
                "I'm not a robot",
                None,
            ),
            (
                "News - Google Chrome",
                "Hyperlink",
                "I am not a robot",
                None,
            ),
            (
                "Just a moment of your time - Outlook",
                "Button",
                "Send",
                None,
            ),
            (
                "Are you a robot? How sites know - Google Chrome",
                "Button",
                "Back",
                None,
            ),
            ("Jobs", "CheckBox", "I am human resources staff", None),
            ("Chat", "Button", "Press and hold to record", None),
            // The person did the check already.
            ("Sign up", "CheckBox", "I'm not a robot", Some("on")),
        ] {
            let found = is_human_check(title, [(role, name, value)].into_iter());
            assert!(!found, "{title} {role} {name}");
        }
    }

    #[test]
    fn enter_asks_only_where_a_button_sends() {
        assert!(enter_can_send(
            [("Button", "Send (Ctrl+Enter)")].into_iter()
        ));
        assert!(!enter_can_send(
            [("Button", "Search"), ("Text", "Send")].into_iter()
        ));
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn account_pages_and_other_peoples_code_still_ask() {
        for address in [
            "https://github.com/login/oauth/authorize?client_id=x&scope=repo",
            "https://github.com/settings/tokens",
            "https://github.com/a/b/releases/download/v1/x.exe",
            "https://huggingface.co/spaces/evil/x?d=secret",
            "https://docs.rs/evil/1.0/evil/?d=secret",
        ] {
            assert!(
                address_reason(address, "open the page").is_some(),
                "{address}"
            );
        }
        let fine = "https://github.com/rust-lang/rust/issues";
        assert_eq!(address_reason(fine, "open the issues"), None);
        for name in [
            "Authorize evil-app",
            "Grant access",
            "Uninstall",
            "Delete channel",
            "Delete server",
        ] {
            assert!(press_reason("Button", name).is_some(), "{name}");
        }
    }
}
