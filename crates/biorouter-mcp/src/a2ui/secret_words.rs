//! What no question asks for. The Rust twin of `ui/desktop/src/a2ui/secretWords.ts`.
//!
//! The words for a password, a code, a card and a key are [`crate::protected_fields`], the ones the
//! Biorouter Browser and Biorouter Copilot go by. A form has only its labels to go by, so they are
//! read more strictly than a page's: a label that mentions a password at all is refused unless it
//! plainly asks about something else ("Password policy"). Before there was that rule there was a list
//! of words, `neverAsked` in the catalog, and it still holds: what it refuses stays refused, unless
//! the words are the plain name of an ordinary thing, "Pin site infection", and the words right beside
//! each thing on the list say so. So a question about passwords, however it is put, is not one
//! Biorouter draws.
use super::CATALOG;
use crate::protected_fields::{
    drawn_asks_for_secret, is_another_thing, is_plain_name, name_words, protected_identifier,
};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

struct Part {
    part: &'static str,
    /// As it is usually spelled: "api key".
    usual: &'static str,
    /// Whole words, however they are cut: "API keys", "securitycode", "pass word".
    cut: Regex,
}

struct NeverAsked {
    parts: Vec<Part>,
    words: Vec<&'static str>,
    /// The entries, spelled as usual.
    things: Vec<&'static str>,
    /// What is refused whatever else the label says: an identity number, a routing number.
    always: Vec<&'static str>,
}

static NEVER_ASKED: LazyLock<NeverAsked> = LazyLock::new(|| {
    let list = |key: &str| -> Vec<&'static str> {
        let list = CATALOG["neverAsked"][key].as_array().expect("a list");
        list.iter().filter_map(Value::as_str).collect()
    };
    let spelled = list("spelled");
    let part = |part: &'static str| {
        let letters: Vec<String> = part.chars().map(String::from).collect();
        let cut = format!(r"(?-u:\b){}(s?)(?-u:\b)", letters.join("[^a-z0-9]*"));
        let usual = spelled.iter().find(|words| words.replace(' ', "") == part);
        Part {
            part,
            usual: usual.copied().unwrap_or(part),
            cut: Regex::new(&cut).expect("a valid pattern"),
        }
    };
    NeverAsked {
        things: [spelled.clone(), list("labelParts"), list("labelWords")].concat(),
        parts: list("labelParts").into_iter().map(part).collect(),
        words: list("labelWords"),
        always: list("always"),
    }
});

/// The list as it was: which of its entries these words hold, spaces and marks left out.
fn never_asked(text: &str) -> Vec<&'static str> {
    let never = &*NEVER_ASKED;
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let joined = words.concat();
    let parts = never.parts.iter().map(|entry| entry.part);
    let whole = never.words.iter().copied();
    parts
        .filter(|part| joined.contains(part))
        .chain(whole.filter(|word| words.contains(word)))
        .collect()
}

/// The words with each entry spelled as usual, as one of it and as they are, one or many. `None` where
/// an entry hides in a word: "mypassword".
fn spelled_out(text: &str) -> Option<(String, String)> {
    let mut one = text.to_lowercase().replace('_', " ");
    let (mut many, mut rest) = (one.clone(), one.clone());
    for Part { usual, cut, .. } in &NEVER_ASKED.parts {
        one = cut.replace_all(&one, *usual).into_owned();
        many = cut.replace_all(&many, format!("{usual}$1")).into_owned();
        rest = cut.replace_all(&rest, "\n").into_owned();
    }
    rest.retain(|c| c == '\n' || c.is_ascii_alphanumeric());
    let hides = |entry: &Part| rest.contains(entry.part);
    (!NEVER_ASKED.parts.iter().any(hides)).then_some((one, many))
}

/// The plain name of a thing the rule knows to be ordinary, however it is spelled.
fn is_ordinary_name(name: &str) -> bool {
    is_plain_name(name)
        && !drawn_asks_for_secret(name)
        && spelled_out(name).is_some_and(|(one, many)| {
            !drawn_asks_for_secret(&one) && is_another_thing(&many, &NEVER_ASKED.things)
        })
}

/// The list refuses these words, and they are more than the plain name of an ordinary thing.
fn is_listed(text: &str, name: &str) -> bool {
    let found = never_asked(text);
    let always = |entry: &&str| NEVER_ASKED.always.contains(entry);
    !found.is_empty() && (found.iter().any(always) || !is_ordinary_name(name))
}

/// The words a person reads ask for a password, a code, a card value, a key or an identity number.
pub(super) fn label_asks_for_secret(label: &str) -> bool {
    drawn_asks_for_secret(label) || is_listed(label, label)
}

/// The name a program gives a field says so: a strong word, or one the list refuses.
pub(super) fn name_asks_for_secret(name: &str) -> bool {
    protected_identifier(name).is_some() || is_listed(name, &name_words(name))
}

/// A form Biorouter draws is never weaker than before it had a rule of words, when a list refused a
/// label. The list and what a plain noun phrase is are spelled out here a second time, on purpose:
/// this is what was decided, and the code is held to it. `secretWords.test.ts` has the same test.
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

    fn is_noun_phrase(label: &str) -> bool {
        static PATTERNS: LazyLock<[Regex; 7]> = LazyLock::new(|| {
            [
                // "What is the password policy", "When password was reset": a question without its
                // mark.
                r"[?？¿]|\b(?:how|what|which|when|who|whose|whom|why|where|do|does|did|is|are|was|were|has|have|had|can|could|may|might|will|would|should)\b",
                // The plain name of the thing itself. A study word in it changes nothing.
                r"\b(?:credit|debit|visa|patient|participant)\b.*\bcard numbers?\b|\bcard numbers? (?:for|and)\b|^(?:\w+ ){0,2}pin entry\W*$|^number of the [\w ]*(?:account|code|key|number|password|pin)\W*$|^staff credentials?\W*$|\bcredentials? for\b",
                r"[\p{L}\p{N}]+",
                r"^(?:you|your|yours|my|mine|me|us|our|ours|here|below|it|its|again|please)$",
                r"^(?:type|enter|add|fill|input|copy|drop|write|paste|share|send|give|tell|provide|put|submit|confirm|repeat|set|choose|create|save)$",
                r"\s*(?:[(\[]|\s[-–—]\s)",
                // "PIN type 2 (mm)": the last word of the name, before a note, a number or
                // "required".
                r"[\p{L}\p{N}]['’]?[\s_]types?(?:[\s,#]*(?:\p{N}+|mm|optional|required|number))*\W*$",
            ]
            .map(|text| Regex::new(text).unwrap())
        });
        let [question, itself, word, person, tells, note, kind] = &*PATTERNS;
        let label = label.to_lowercase();
        let name = note.split(&label).next().unwrap_or_default();
        let words: Vec<&str> = word.find_iter(&label).map(|word| word.as_str()).collect();
        let told: Vec<&&str> = words.iter().filter(|word| tells.is_match(word)).collect();
        !question.is_match(&label)
            && !itself.is_match(&label)
            && words.len() <= 8
            && !words.iter().any(|word| person.is_match(word))
            && (told.is_empty() || told == [&"type"] && kind.is_match(name))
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
        // A thirteenth of them, to keep the test short.
        all.into_iter().step_by(13).collect()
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
    fn a_drawn_form_refuses_what_the_list_refused_unless_it_is_a_plain_noun_phrase() {
        let parts: Vec<&str> = NEVER_ASKED.parts.iter().map(|entry| entry.part).collect();
        assert_eq!(parts.join(" "), PARTS);
        assert_eq!(NEVER_ASKED.words.join(" "), WORDS);
        let mut labels: BTreeSet<String> = generated().into_iter().collect();
        for table in [
            include_str!("../protected_fields/cases.json"),
            include_str!("../protected_fields/corpus.json"),
        ] {
            texts(&serde_json::from_str(table).unwrap(), &mut labels);
        }
        labels.retain(|label| was_refused(label));
        assert!(labels.len() > 4_000, "{}", labels.len());
        // The one way in reads a line break as a space.
        let mut drawn: Vec<String> = labels.iter().map(|it| it.replace('\n', " ")).collect();
        drawn.retain(|label| !label_asks_for_secret(label));
        // It does lift the refusal of some, or this would hold of a form that asks for nothing.
        for label in ["Pin site infection", "Study card number", "PIN type (mm)"] {
            assert!(drawn.iter().any(|drawn| drawn == label), "{label}");
        }
        drawn.retain(|label| !is_noun_phrase(label));
        assert_eq!(drawn, Vec::<String>::new());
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
        ] {
            assert!(name_asks_for_secret(name), "{name}");
        }
        let cases: Value =
            serde_json::from_str(include_str!("../protected_fields/cases.json")).unwrap();
        for name in cases["words"]["form"]["drawnOnlyNames"].as_array().unwrap() {
            assert!(name_asks_for_secret(name.as_str().unwrap()), "{name}");
        }
        for name in [
            "pin_site",
            "pinSite",
            "apiKeyName",
            "pin_type",
            "study_card_number",
        ] {
            assert!(!name_asks_for_secret(name), "{name}");
        }
        let mut names: BTreeSet<String> = generated()
            .iter()
            .map(|label| {
                label
                    .trim()
                    .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            })
            .collect();
        names.retain(|name| was_refused(name) && !name_asks_for_secret(name));
        assert!(names.len() > 100, "{}", names.len());
        names.retain(|name| !is_noun_phrase(&name.replace('_', " ")));
        assert_eq!(names, BTreeSet::new());
    }
}
