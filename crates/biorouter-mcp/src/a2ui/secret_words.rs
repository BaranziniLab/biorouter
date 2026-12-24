//! What no question asks for. The Rust twin of `ui/desktop/src/a2ui/secretWords.ts`.
//!
//! Two rules read the words, and what either refuses is not drawn:
//!
//! - The words of [`crate::protected_fields`], the ones the Biorouter Browser and Biorouter Copilot
//!   go by. A form has only its labels to go by, so they are read more strictly than a page's: a
//!   label that mentions a password at all is refused unless it plainly asks about something else.
//! - The list of words that decided before there was that rule, `neverAsked` in the catalog. It has
//!   no exceptions, so "Password policy" and "Pin site infection" are refused too. The refusal names
//!   the question, and the model can word it differently or ask the rest.
use super::CATALOG;
use crate::protected_fields::{drawn_asks_for_secret, protected_identifier};
use serde_json::Value;
use std::sync::LazyLock;

struct NeverAsked {
    parts: Vec<&'static str>,
    words: Vec<&'static str>,
}

static NEVER_ASKED: LazyLock<NeverAsked> = LazyLock::new(|| {
    let list = |key: &str| -> Vec<&'static str> {
        let list = CATALOG["neverAsked"][key].as_array().expect("a list");
        list.iter().filter_map(Value::as_str).collect()
    };
    NeverAsked {
        parts: list("labelParts"),
        words: list("labelWords"),
    }
});

/// The list refuses these words: a part anywhere, spaces and marks left out, or a whole word.
fn is_listed(text: &str) -> bool {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let joined = words.concat();
    NEVER_ASKED.parts.iter().any(|part| joined.contains(part))
        || NEVER_ASKED.words.iter().any(|word| words.contains(word))
}

/// The words a person reads ask for a password, a code, a card value, a key or an identity number.
pub(super) fn label_asks_for_secret(label: &str) -> bool {
    is_listed(label) || drawn_asks_for_secret(label)
}

/// The name a program gives a field says so: a strong word, or one the list refuses.
pub(super) fn name_asks_for_secret(name: &str) -> bool {
    is_listed(name) || protected_identifier(name).is_some()
}

/// A form Biorouter draws is never weaker than before it had a rule of words, when a list refused a
/// label. Whatever that list refuses is refused, with no exceptions. The list is written out here a
/// second time, on purpose: this is what was decided, and the code is held to it.
/// `secretWords.test.ts` has the same test.
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const PARTS: &str = "password passwd passphrase passcode apikey privatekey secretkey sshkey \
         accesstoken refreshtoken apitoken authtoken bearertoken clientsecret credential \
         seedphrase recoveryphrase recoverycode verificationcode securitycode onetimecode \
         cardnumber socialsecurity bankaccount accountnumber routingnumber";
    const WORDS: &str = "secret pin ssn cvv otp pw pwd mfa 2fa totp";

    fn was_refused(label: &str) -> bool {
        let label = label.to_lowercase();
        let words: Vec<&str> = label.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        let joined = words.concat();
        PARTS.split(' ').any(|part| joined.contains(part))
            || WORDS.split(' ').any(|word| words.contains(&word))
    }

    /// Words of the lists with what may stand before and after them.
    fn generated() -> Vec<String> {
        let more = [
            "API key",
            "private key",
            "SSH key",
            "access token",
            "seed phrase",
            "recovery code",
            "verification code",
            "security code",
            "one-time code",
            "card number",
            "bank account",
            "Account number",
            "PIN",
            "Pin",
            "Password",
            "pass word",
            "credentials",
            "myPassword",
        ];
        let before = [
            "",
            "New ",
            "Your ",
            "Enter ",
            "Study ",
            "Type of ",
            "Number of ",
            "Date of last ",
            "Do you share your ",
            "How often do participants change a ",
            "Please add the ",
            "Patient ",
            "Participant debit ",
            "Staff ",
            "Number of the ",
            "What is the ",
            "When was a ",
        ];
        let after = [
            "",
            " policy",
            " type",
            " types",
            " site",
            " score",
            " used here",
            " to type",
            "s",
            " entry",
            " for REDCap",
            " was changed",
        ];
        let notes = [
            "",
            "?",
            " (type here)",
            " - type it again",
            " — send",
            ": paste it",
            " (Y/N)",
            " (mm)",
            " (add below)",
            ", please",
            " 2",
            " (required)",
            "\npaste",
            " [optional]",
            " and expiry date",
            " for the clinic visit",
        ];
        let entries = PARTS.split(' ').chain(WORDS.split(' ')).chain(more);
        let mut all = Vec::new();
        for entry in entries {
            for before in before {
                for after in after {
                    all.extend(notes.map(|note| format!("{before}{entry}{after}{note}")));
                }
            }
        }
        all
    }

    /// Every text of a table: the labels, the names and the questions in it.
    fn texts(value: &Value, all: &mut BTreeSet<String>) {
        match value {
            Value::String(text) => drop(all.insert(text.clone())),
            Value::Array(items) => items.iter().for_each(|item| texts(item, all)),
            Value::Object(fields) => fields.values().for_each(|item| texts(item, all)),
            _ => {}
        }
    }

    #[test]
    fn a_drawn_form_refuses_what_the_list_refused() {
        assert_eq!(NEVER_ASKED.parts.join(" "), PARTS);
        assert_eq!(NEVER_ASKED.words.join(" "), WORDS);
        let mut labels: BTreeSet<String> = generated().into_iter().collect();
        for table in [
            include_str!("../protected_fields/cases.json"),
            include_str!("../protected_fields/corpus.json"),
        ] {
            texts(&serde_json::from_str(table).unwrap(), &mut labels);
        }
        // The one way in reads a line break as a space.
        let mut listed: BTreeSet<String> = labels.iter().map(|it| it.replace('\n', " ")).collect();
        listed.retain(|label| was_refused(label));
        assert!(listed.len() > 100_000, "{}", listed.len());
        listed.retain(|label| !label_asks_for_secret(label));
        assert_eq!(listed, BTreeSet::new());
        // As the name of a field too.
        let named = |label: &String| {
            label
                .trim()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
        };
        let mut names: BTreeSet<String> = labels.iter().map(named).collect();
        names.retain(|name| was_refused(name));
        assert!(names.len() > 100_000, "{}", names.len());
        names.retain(|name| !name_asks_for_secret(name));
        assert_eq!(names, BTreeSet::new());
    }

    #[test]
    fn a_name_of_a_field_is_refused_as_a_label_is() {
        for name in [
            "pin",
            "user_pin",
            "mfa",
            "pwd",
            "ssn",
            "type_your_pin",
            "userPassword",
            "apiKeyName",
            "pin_type",
        ] {
            assert!(name_asks_for_secret(name), "{name}");
        }
        for name in ["quality", "site_code", "token_score", "secretion"] {
            assert!(!name_asks_for_secret(name), "{name}");
        }
    }
}
