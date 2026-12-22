//! What a click, a press or a field really does. A pixel position says
//! nothing, so the name and the kind of the control decide.
//!
//! Sign-ins, signatures and payments always ask. The idea and the kinds of
//! control come from Freefall (MIT).

use regex::Regex;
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

/// Why text in this field needs a yes from the user.
pub fn write_reason(name: &str) -> Option<&'static str> {
    if FREE_TEXT.is_match(name) {
        return None;
    }
    always_asks(name)
}

/// Does Enter send something in this window? True when a button there sends.
pub fn enter_can_send<'a>(controls: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    static SENDS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?i)^\s*(?:send|submit|post|publish|reply|tweet|pay|buy|place order|order now|confirm)\b",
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
        assert!(press_reason("MenuItem", "Move to Trash").is_some());
        assert!(press_reason("Hyperlink", "Post").is_some());
        assert!(press_reason("DataItem", "Delete").is_some());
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
    fn enter_asks_only_where_a_button_sends() {
        assert!(enter_can_send(
            [("Button", "Send (Ctrl+Enter)")].into_iter()
        ));
        assert!(!enter_can_send(
            [("Button", "Search"), ("Text", "Send")].into_iter()
        ));
    }
}
