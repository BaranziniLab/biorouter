//! Which field names ask for something only the person enters: a password, a one time code, a
//! payment card value or an API key.
//!
//! The words are data, `words.json`, and this is the Rust half of `protectedWordRule` in
//! `ui/desktop/src/browser/agent/protectedField.ts`. Both must pass `cases.json`. The Biorouter
//! Browser reads a whole page and has better evidence than a name; Biorouter Copilot
//! ([`crate::computer_use`]) and the forms Biorouter draws ([`crate::a2ui`]) have the name.
//!
//! A name counts in two weights. A strong word ("Password", "Verification code") counts wherever
//! the name asks for it. A weak one ("PIN", "Token") counts only when it is the whole name, so
//! "Pin site infection" and "Token economy score" are ordinary. A name that only talks about the
//! thing ("Password policy", "How often do you change your password?") is ordinary too.
//!
//! A form Biorouter draws has nothing but its label to go by, and no person sees a page around it.
//! There [`form_asks_for_secret`] reads any mention of one of these things as asking for it, unless
//! the label plainly asks about something else.
use rmcp::model::{CallToolResult, Content};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::LazyLock;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// How every refusal about a protected field begins, in the Biorouter Browser and in Biorouter
/// Copilot. The loop guards know a refusal by these words (it is an answer about one field, not a
/// failure of the tool or of the model's plan), so a page or an app must never be able to start a
/// reply with them.
pub const REPLY: &str = "Protected field, left for the person:";

/// A refusal as a tool result. Its kind is stated here, so the words of a label never decide it.
pub fn refusal(content: Vec<Content>) -> CallToolResult {
    let mut result = CallToolResult::error(content);
    result.structured_content = Some(serde_json::json!({
        "error": { "kind": "permission_denied", "retryable": false }
    }));
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Password,
    Code,
    Card,
    Key,
}

impl Kind {
    /// What a listing calls the field in place of its value.
    pub fn field(self) -> &'static str {
        match self {
            Self::Password => "password field",
            Self::Code => "PIN or code field",
            Self::Card => "payment card field",
            Self::Key => "API key field",
        }
    }

    /// Why a refusal says the field is protected.
    pub fn because(self) -> &'static str {
        match self {
            Self::Password => "its name asks for a password",
            Self::Code => "its name asks for a PIN or code",
            Self::Card => "its name asks for payment card details",
            Self::Key => "its name asks for an API key or token",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Strong(Kind),
    Weak(Kind),
    /// "Code" and nothing else, which only a page that says it sent one can settle.
    BareCode,
    /// It names one of these things as a topic: "Password policy", "Study card number".
    Topic,
}

/// The kind of protected field this name asks for, or `None` for an ordinary field.
pub fn protected_name(text: &str) -> Option<Kind> {
    match label(text) {
        Some(Verdict::Strong(kind) | Verdict::Weak(kind)) => Some(kind),
        _ => None,
    }
}

/// The same question for the name a program gives a field: `userPassword`, `api_key`. Only a
/// strong word counts: a variable called `pin` has a label beside it that says which pin.
pub fn protected_identifier(text: &str) -> Option<Kind> {
    match identifier(text) {
        Some(Verdict::Strong(kind)) => Some(kind),
        _ => None,
    }
}

/// Whether a label of a form Biorouter draws asks for one of these things, or may do so.
pub fn form_asks_for_secret(text: &str) -> bool {
    matches!(label(text), Some(Verdict::Strong(_) | Verdict::Weak(_))) || RULE.form(text)
}

/// Whether these are the words of a control that shows or hides a password, and nothing more.
pub fn is_reveal(text: &str) -> bool {
    RULE.reveal.contains(&tokens(text))
}

/// Whether this name is an abbreviation a clinic uses for something else too: "PWd" is a wall of
/// the heart, "CVC" a line and "MFA" a scan. A window has to show one more sign ([`Signs`]) before
/// its box is one of these things.
pub fn needs_sign(text: &str) -> bool {
    RULE.whole(text, &RULE.needs_sign)
}

/// What the words of a window say about its boxes, for the names that need a sign.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signs {
    /// A user name, or a button that signs a person in.
    account: bool,
    /// A card number or a CVV.
    card: bool,
    /// A card's code, its expiry, a payment. "CVC" and an expiry date are also on the box of a
    /// catheter, so it takes two of these.
    card_code: bool,
    expiry: bool,
    paying: bool,
}

impl Signs {
    /// Count one text of the window. `button` is the name of something to press.
    pub fn read(&mut self, text: &str, button: bool) {
        let rule = &*RULE;
        match label(text) {
            Some(Verdict::Strong(Kind::Card)) => self.card = true,
            Some(Verdict::Weak(Kind::Card)) => self.card_code = true,
            _ => {}
        }
        let mail = ["mail", "courriel", "correo"];
        self.account |= rule.whole(text, &rule.identity)
            && !mail.iter().any(|word| plain(text).contains(word))
            || button && (rule.whole(text, &rule.sign_in) || rule.whole(text, &rule.proves));
        self.expiry |= rule.whole(text, &rule.expiry);
        self.paying |= has(&tokens(text), &rule.paying);
    }

    /// A box of the window that hides what is typed in it.
    pub fn password_box(&mut self) {
        self.account = true;
    }

    /// Whether a box called by an abbreviation for `kind` means it in this window.
    pub fn show(&self, kind: Kind) -> bool {
        match kind {
            Kind::Card => {
                self.card
                    || self.card_code && self.expiry
                    || (self.card_code || self.expiry) && self.paying
            }
            _ => self.account,
        }
    }
}

type Phrase = Vec<String>;
type ByKind<T> = [(Kind, T); 4];

#[derive(Default, Deserialize)]
#[serde(default)]
struct Table {
    password: Vec<String>,
    code: Vec<String>,
    card: Vec<String>,
    key: Vec<String>,
}

/// The lists of several tables together, each read by `read`.
fn by_kind<T>(tables: &[&Table], read: impl Fn(&[String]) -> T) -> ByKind<T> {
    let all = |list: fn(&Table) -> &Vec<String>| {
        let words: Vec<String> = tables
            .iter()
            .flat_map(|table| list(table))
            .cloned()
            .collect();
        read(&words)
    };
    [
        (Kind::Password, all(|table| &table.password)),
        (Kind::Code, all(|table| &table.code)),
        (Kind::Card, all(|table| &table.card)),
        (Kind::Key, all(|table| &table.key)),
    ]
}

/// The lists of `words.json` a name needs. The rest are for the page rule.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Words {
    strong: Table,
    label_only: Table,
    asked: Vec<String>,
    asked_other: Vec<String>,
    asked_after: Vec<String>,
    weak: Table,
    unspaced: Table,
    unspaced_whole: Table,
    unspaced_topic: Vec<String>,
    card_number: Vec<String>,
    card_pay: Vec<String>,
    hint: Vec<String>,
    topic_after: Vec<String>,
    topic_before: Vec<String>,
    topic_said: Vec<String>,
    needs_sign: Table,
    identity: Vec<String>,
    sign_in: Vec<String>,
    proves: Vec<String>,
    expiry: Vec<String>,
    paying: Vec<String>,
    question: Vec<String>,
    ask: Vec<String>,
    ask_below: Vec<String>,
    ask_below_what: Vec<String>,
    not: Vec<String>,
    filler: Vec<String>,
    bare_code: Vec<String>,
    code_other: Vec<String>,
    sent: Vec<String>,
    sent_to: Vec<String>,
    delivered: Vec<String>,
    contact: Vec<String>,
    reveal: Vec<String>,
    name_tail: Vec<String>,
    name_filler: Vec<String>,
    name_channel: Vec<String>,
    name_ends: Table,
    name_whole: Table,
    name_weak: Table,
    form: FormWords,
}

/// The stricter reading of a form Biorouter draws.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FormWords {
    holds: Table,
    measured: Vec<String>,
    measures: Vec<String>,
    allow: Vec<String>,
    question: Vec<String>,
    receive: Vec<String>,
    whole: Table,
    credential: Vec<String>,
    credential_degree: Vec<String>,
    credential_login: Vec<String>,
    account: Vec<String>,
    account_other: Vec<String>,
    account_bank: Vec<String>,
}

struct Rule {
    /// What a label asks for, and what the end of an identifier says.
    strong: ByKind<Vec<Phrase>>,
    strong_names: ByKind<Vec<Phrase>>,
    asked: HashSet<String>,
    asked_other: Vec<Phrase>,
    asked_after: HashSet<String>,
    weak: ByKind<Vec<Phrase>>,
    unspaced: ByKind<Vec<String>>,
    unspaced_whole: ByKind<Vec<String>>,
    unspaced_topic: Vec<String>,
    card_number: Vec<Phrase>,
    card_pay: HashSet<String>,
    hint: HashSet<String>,
    topic_after: HashSet<String>,
    topic_before: Vec<Phrase>,
    topic_said: Vec<Phrase>,
    needs_sign: Vec<Phrase>,
    identity: Vec<Phrase>,
    sign_in: Vec<Phrase>,
    proves: Vec<Phrase>,
    expiry: Vec<Phrase>,
    paying: Vec<Phrase>,
    question: Vec<Phrase>,
    ask: HashSet<String>,
    ask_below: Vec<Phrase>,
    ask_below_what: Vec<Phrase>,
    not: HashSet<String>,
    filler: HashSet<String>,
    bare_code: HashSet<String>,
    code_other: HashSet<String>,
    sent: Vec<Phrase>,
    sent_to: HashSet<String>,
    delivered: Vec<Phrase>,
    contact: Vec<Phrase>,
    reveal: Vec<Phrase>,
    name_tail: HashSet<String>,
    name_filler: HashSet<String>,
    name_channel: HashSet<String>,
    name_whole: ByKind<Vec<Phrase>>,
    name_weak: ByKind<Vec<Phrase>>,
    form: FormRule,
}

struct FormRule {
    holds: Vec<Phrase>,
    measured: Vec<Phrase>,
    measures: HashSet<String>,
    allow: Vec<Phrase>,
    question: Vec<Phrase>,
    receive: Vec<Phrase>,
    whole: Vec<Phrase>,
    credential: Vec<Phrase>,
    credential_degree: HashSet<String>,
    credential_login: HashSet<String>,
    account: Vec<Phrase>,
    account_other: HashSet<String>,
    account_bank: HashSet<String>,
}

static RULE: LazyLock<Rule> = LazyLock::new(|| {
    let words: Words =
        serde_json::from_str(include_str!("words.json")).expect("words.json is valid");
    let phrases = |list: &[String]| -> Vec<Phrase> {
        list.iter()
            .map(|text| tokens(text))
            .filter(|phrase| !phrase.is_empty())
            .collect()
    };
    let set = |list: &[String]| -> HashSet<String> {
        list.iter().map(|text| tokens(text).join(" ")).collect()
    };
    let squashed =
        |list: &[String]| -> Vec<String> { list.iter().map(|text| squash(text)).collect() };
    let every = |tables: &[&Table]| -> Vec<Phrase> {
        let [password, code, card, key] = by_kind(tables, phrases).map(|(_, list)| list);
        [password, code, card, key].concat()
    };
    let form = &words.form;
    Rule {
        strong: by_kind(&[&words.strong, &words.label_only], phrases),
        strong_names: by_kind(&[&words.strong, &words.name_ends], phrases),
        asked: set(&words.asked),
        asked_other: phrases(&words.asked_other),
        asked_after: set(&words.asked_after),
        weak: by_kind(&[&words.weak], phrases),
        unspaced: by_kind(&[&words.unspaced], squashed),
        unspaced_whole: by_kind(&[&words.unspaced_whole], squashed),
        unspaced_topic: squashed(&words.unspaced_topic),
        card_number: phrases(&words.card_number),
        card_pay: set(&words.card_pay),
        hint: set(&words.hint),
        topic_after: set(&words.topic_after),
        topic_before: phrases(&words.topic_before),
        topic_said: phrases(&words.topic_said),
        needs_sign: every(&[&words.needs_sign]),
        identity: phrases(&words.identity),
        sign_in: phrases(&words.sign_in),
        proves: phrases(&words.proves),
        expiry: phrases(&words.expiry),
        paying: phrases(&words.paying),
        question: phrases(&words.question),
        ask: set(&words.ask),
        ask_below: phrases(&words.ask_below),
        ask_below_what: phrases(&words.ask_below_what),
        not: set(&words.not),
        filler: set(&words.filler),
        bare_code: set(&words.bare_code),
        code_other: set(&words.code_other),
        sent: phrases(&words.sent),
        sent_to: set(&words.sent_to),
        delivered: phrases(&words.delivered),
        contact: phrases(&words.contact),
        reveal: phrases(&words.reveal),
        name_tail: set(&words.name_tail),
        name_filler: set(&words.name_filler),
        name_channel: set(&words.name_channel),
        name_whole: by_kind(&[&words.name_whole], phrases),
        name_weak: by_kind(&[&words.weak, &words.name_weak], phrases),
        form: FormRule {
            holds: every(&[&words.strong, &words.label_only, &form.holds]),
            measured: phrases(&form.measured),
            measures: set(&form.measures),
            allow: phrases(&[form.allow.clone(), words.asked_other.clone()].concat()),
            question: phrases(&form.question),
            receive: phrases(&form.receive),
            whole: every(&[&form.whole]),
            credential: phrases(&form.credential),
            credential_degree: set(&form.credential_degree),
            credential_login: set(&form.credential_login),
            account: phrases(&form.account),
            account_other: set(&form.account_other),
            account_bank: set(&form.account_bank),
        },
    }
});

/// How much of a name is read.
const MAX_CHARS: usize = 600;

/// Lower case, without accents, compatibility forms folded, one form of sigma, and `#` read as
/// "number".
fn plain(text: &str) -> String {
    text.chars()
        .take(MAX_CHARS)
        .collect::<String>()
        .replace('#', " number ")
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .map(|c| if c == '\u{03c2}' { '\u{03c3}' } else { c })
        .collect()
}

fn tokens(text: &str) -> Phrase {
    plain(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn squash(text: &str) -> String {
    plain(text).chars().filter(|c| !c.is_whitespace()).collect()
}

fn sentences(text: &str) -> Vec<Phrase> {
    text.chars()
        .take(MAX_CHARS)
        .collect::<String>()
        .split(['.', '!', '?', ';', ':', '\n', '。', '！', '？', '；', '：'])
        .map(tokens)
        .filter(|all| !all.is_empty())
        .collect()
}

fn find(all: &[String], phrase: &[String], from: usize) -> Option<usize> {
    (from..=all.len().checked_sub(phrase.len())?).find(|&i| all[i..].starts_with(phrase))
}

/// Every place `phrase` stands in `all`.
fn places<'a>(all: &'a [String], phrase: &'a [String]) -> impl Iterator<Item = usize> + 'a {
    let mut next = 0;
    std::iter::from_fn(move || {
        let at = find(all, phrase, next)?;
        next = at + 1;
        Some(at)
    })
}

fn has(all: &[String], list: &[Phrase]) -> bool {
    list.iter().any(|phrase| find(all, phrase, 0).is_some())
}

fn any(all: &[String], list: &HashSet<String>) -> bool {
    all.iter().any(|word| list.contains(word))
}

fn is_number(word: &str) -> bool {
    word.chars().all(char::is_numeric)
}

/// How a phrase is talked about instead of asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Talk {
    /// A thing of its own: "Password policy".
    About,
    /// Only in a question, as forgotten or with a "not", which a request beside it undoes.
    Said,
}

/// The strong words of one sentence.
#[derive(Default)]
struct Strong {
    hit: Option<Kind>,
    about: bool,
    said: Option<Kind>,
}

impl Rule {
    fn empty_word(&self, word: &str) -> bool {
        self.filler.contains(word) || is_number(word)
    }

    /// The words that carry meaning: not "Enter your", not a number.
    fn meaning(&self, all: &[String]) -> Phrase {
        all.iter()
            .filter(|word| !self.empty_word(word))
            .cloned()
            .collect()
    }

    /// Only filler between a word that asks ("Enter") and position `end`.
    fn asked_for(&self, all: &[String], end: usize) -> bool {
        for word in all[..end].iter().rev() {
            if self.ask.contains(word) {
                return true;
            }
            if !self.empty_word(word) {
                return false;
            }
        }
        false
    }

    fn is_question(&self, all: &[String]) -> bool {
        all.len() > 2 && self.question.iter().any(|phrase| all.starts_with(phrase))
    }

    /// "Type it here", "enter a new one": it asks for what the sentence before only talked about.
    fn asks_below(&self, text: &str) -> bool {
        sentences(text).iter().any(|all| {
            self.ask_below.iter().any(|phrase| {
                places(all, phrase).any(|i| {
                    // "Do not paste it here", "don't".
                    !any(&all[i.saturating_sub(2)..i], &self.not)
                        && self
                            .ask_below_what
                            .iter()
                            .any(|what| all[i + phrase.len()..].starts_with(what))
                })
            })
        })
    }

    /// The word before position `i` names a code of its own: "kit code", "site code".
    fn other_code(&self, all: &[String], i: usize) -> bool {
        i > 0 && self.code_other.contains(&all[i - 1])
    }

    /// "Password policy", and "Kit code sent to the site", which has a code of its own.
    fn is_other(&self, all: &[String], start: usize, end: usize) -> bool {
        all.get(end)
            .is_some_and(|word| self.topic_after.contains(word))
            || (self.bare_code.contains(&all[start]) && self.other_code(all, start))
    }

    fn talk_of(&self, all: &[String], start: usize, end: usize) -> Option<Talk> {
        if self.is_other(all, start, end) {
            return Some(Talk::About);
        }
        let before = &all[..start];
        if any(before, &self.not) {
            return Some(Talk::Said);
        }
        if self.asked_for(all, start) {
            return None;
        }
        if self.is_question(all) || has(before, &self.topic_said) {
            return Some(Talk::Said);
        }
        has(before, &self.topic_before).then_some(Talk::About)
    }

    /// A name in a script written without spaces between words.
    fn unspaced(&self, text: &str) -> Option<Verdict> {
        let all = squash(text);
        if !all.chars().any(|c| c >= '\u{0250}') {
            return None;
        }
        let bare: String = all.chars().filter(|c| c.is_alphanumeric()).collect();
        for ((kind, parts), (_, whole)) in self.unspaced.iter().zip(&self.unspaced_whole) {
            if parts.iter().any(|word| all.contains(word)) {
                let topic = self.unspaced_topic.iter().any(|word| all.contains(word));
                return Some(if topic {
                    Verdict::Topic
                } else {
                    Verdict::Strong(*kind)
                });
            }
            if whole.contains(&bare) {
                return Some(Verdict::Weak(*kind));
            }
        }
        None
    }

    fn strong_in(&self, all: &[String]) -> Strong {
        let mut out = Strong::default();
        // Whether the words at `start` ask for the thing.
        let wants = |out: &mut Strong, kind: Kind, start: usize, end: usize| -> bool {
            match self.talk_of(all, start, end) {
                Some(Talk::About) => out.about = true,
                Some(Talk::Said) => out.said = out.said.or(Some(kind)),
                None => out.hit = Some(kind),
            }
            out.hit.is_some()
        };
        for (kind, list) in &self.strong {
            for phrase in list {
                for i in places(all, phrase) {
                    if wants(&mut out, *kind, i, i + phrase.len()) {
                        return out;
                    }
                }
            }
        }
        for phrase in &self.card_number {
            let Some(i) = find(all, phrase, 0) else {
                continue;
            };
            let end = i + phrase.len();
            let mut rest = self.meaning(&all[end..]);
            rest.retain(|word| !self.hint.contains(word) && word != "card");
            rest.extend(self.meaning(&all[..i]));
            if !rest.is_empty() && !any(&rest, &self.card_pay) {
                out.about = true;
            } else if wants(&mut out, Kind::Card, i, end) {
                return out;
            }
        }
        // "OTP" and "MFA" are other things too: they count where the words ask for one.
        for (i, word) in all.iter().enumerate() {
            if !self.asked.contains(word) {
                continue;
            }
            let yours = i > 0 && matches!(all[i - 1].as_str(), "your" | "my");
            let last = all
                .get(i + 1)
                .is_none_or(|next| self.asked_after.contains(next));
            if (yours || self.asked_for(all, i)) && last && wants(&mut out, Kind::Code, i, i + 1) {
                return out;
            }
        }
        out
    }

    /// "The code we emailed you": a code that reached the person, and nobody else's.
    fn label_arrives(&self, all: &[String]) -> bool {
        let code =
            (0..all.len()).find(|&i| self.bare_code.contains(&all[i]) && !self.other_code(all, i));
        let Some(i) = code else {
            return false;
        };
        let arrives =
            has(all, &self.delivered) || (has(all, &self.sent) && any(all, &self.sent_to));
        let before = &all[..i];
        arrives
            && !any(before, &self.not)
            && !has(before, &self.contact)
            && (self.asked_for(all, i) || !self.is_question(all))
    }

    /// The words are one of `list` and nothing more, but for "Enter your" and "(no spaces)".
    fn whole(&self, text: &str, list: &[Phrase]) -> bool {
        let all = tokens(text);
        let rest = self.meaning(&all);
        let short: Phrase = rest
            .iter()
            .filter(|word| !self.hint.contains(*word))
            .cloned()
            .collect();
        list.iter()
            .any(|phrase| [&all, &rest, &short].contains(&phrase))
    }

    fn form(&self, text: &str) -> bool {
        let form = &self.form;
        if self.whole(text, &form.whole) {
            return true;
        }
        let every = tokens(text);
        if has(&every, &form.credential)
            && (any(&every, &form.credential_login) || !any(&every, &form.credential_degree))
        {
            return true;
        }
        if has(&every, &form.account)
            && (any(&every, &form.account_bank) || !any(&every, &form.account_other))
        {
            return true;
        }
        sentences(text).iter().any(|all| {
            let habit = form.question.iter().any(|phrase| all.starts_with(phrase));
            if habit && !self.asks_below(text) {
                return false;
            }
            let allowed = has(all, &form.allow);
            form.holds.iter().any(|phrase| {
                places(all, phrase).any(|i| {
                    let before = &all[..i];
                    // "PWd (mm)", "PW thickness".
                    let measure = form.measured.contains(phrase) && any(all, &form.measures);
                    !(allowed
                        || measure
                        || self.is_other(all, i, i + phrase.len())
                        || any(before, &self.not)
                        || has(before, &form.receive))
                })
            })
        })
    }
}

/// What a field's name asks for. `None` for a name that mentions none of these things.
pub fn label(text: &str) -> Option<Verdict> {
    let rule = &*RULE;
    if let Some(verdict) = rule.unspaced(text) {
        return Some(verdict);
    }
    let all = sentences(text);
    let mut about = false;
    let mut said = None;
    for sentence in &all {
        let found = rule.strong_in(sentence);
        if let Some(kind) = found.hit {
            return Some(Verdict::Strong(kind));
        }
        about |= found.about;
        said = said.or(found.said);
    }
    if all.iter().any(|sentence| rule.label_arrives(sentence)) {
        return Some(Verdict::Strong(Kind::Code));
    }
    match said {
        Some(kind) if rule.asks_below(text) => return Some(Verdict::Strong(kind)),
        None if !about => {}
        _ => return Some(Verdict::Topic),
    }
    let rest = rule.meaning(&tokens(text));
    for (kind, list) in &rule.weak {
        // "Enter your clave de acceso": its own "de" is a word without meaning too.
        let same = |phrase: &Phrase| !rest.is_empty() && rest == rule.meaning(phrase);
        if rule.whole(text, list) || list.iter().any(same) {
            return Some(Verdict::Weak(*kind));
        }
    }
    match rest.as_slice() {
        [word] if rule.bare_code.contains(word) => Some(Verdict::BareCode),
        _ => (any(&rest, &rule.asked) || has(&rest, &rule.asked_other)).then_some(Verdict::Topic),
    }
}

/// The words of an identifier: `userPassword2` is "user password".
fn identifier_words(text: &str) -> Phrase {
    let mut spaced = String::new();
    let all: Vec<char> = text.chars().take(200).collect();
    for (i, &c) in all.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| all[i]);
        let after = all.get(i + 1);
        let starts = c.is_uppercase()
            && before.is_some_and(|before| {
                before.is_lowercase()
                    || before.is_numeric()
                    || (before.is_uppercase() && after.is_some_and(|after| after.is_lowercase()))
            });
        if starts {
            spaced.push(' ');
        }
        spaced.push(c);
    }
    tokens(&spaced)
        .into_iter()
        .map(|word| {
            let letters = word.trim_end_matches(char::is_numeric);
            if !letters.is_empty() && letters.chars().all(char::is_alphabetic) {
                letters.to_owned()
            } else {
                word
            }
        })
        .filter(|word| !is_number(word))
        .collect()
}

/// What a field's identifier says it holds.
fn identifier(text: &str) -> Option<Verdict> {
    let rule = &*RULE;
    let mut all = identifier_words(text);
    while all.len() > 1 && all.last().is_some_and(|word| rule.name_tail.contains(word)) {
        all.pop();
    }
    let last = all.last()?;
    // Where the last words read as this phrase, joined or not: `apikey` and `api_key`.
    let ends_with = |phrase: &Phrase| {
        let want = phrase.concat();
        (0..all.len()).rev().find(|&i| all[i..].concat() == want)
    };
    for (kind, list) in &rule.strong_names {
        if list.iter().any(|phrase| ends_with(phrase).is_some()) {
            return Some(Verdict::Strong(*kind));
        }
    }
    if ["password", "passwd", "passphrase"]
        .iter()
        .any(|word| last.ends_with(word))
    {
        return Some(Verdict::Strong(Kind::Password));
    }
    let without = |all: &[String], drop: &[&HashSet<String>]| -> Phrase {
        all.iter()
            .filter(|word| !drop.iter().any(|list| list.contains(*word)))
            .cloned()
            .collect()
    };
    if let Some(start) = rule.card_number.iter().find_map(ends_with) {
        let mut rest = without(&all[..start], &[&rule.name_filler]);
        rest.retain(|word| word != "cc");
        return Some(if rest.is_empty() || any(&rest, &rule.card_pay) {
            Verdict::Strong(Kind::Card)
        } else {
            Verdict::Topic
        });
    }
    let rest = without(&all, &[&rule.name_filler]).concat();
    let forms = [
        all.concat(),
        rest.clone(),
        without(&all, &[&rule.name_filler, &rule.name_channel]).concat(),
    ];
    for (kind, list) in &rule.name_whole {
        if list.iter().any(|phrase| forms.contains(&phrase.concat())) {
            return Some(Verdict::Strong(*kind));
        }
    }
    for (kind, list) in &rule.name_weak {
        if list.iter().any(|phrase| phrase.concat() == rest) {
            return Some(Verdict::Weak(*kind));
        }
    }
    rule.bare_code.contains(&rest).then_some(Verdict::BareCode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn cases() -> Value {
        serde_json::from_str(include_str!("cases.json")).unwrap()
    }

    /// The table the page rule passes too, so the two halves cannot drift.
    #[test]
    fn every_name_in_the_shared_table_is_judged_as_written() {
        let cases = cases();
        let ordinary = cases["words"]["ordinary"].as_array().unwrap();
        assert!(ordinary.len() > 60);
        for name in ordinary {
            let name = name.as_str().unwrap();
            assert_eq!(protected_name(name), None, "{name}: {:?}", label(name));
        }
        let protected = cases["words"]["protected"].as_array().unwrap();
        assert!(protected.len() > 40);
        for row in protected {
            let name = row["text"].as_str().unwrap();
            let kind = kind(row);
            assert_eq!(
                protected_name(name),
                Some(kind),
                "{name}: {:?}",
                label(name)
            );
        }
    }

    fn kind(row: &Value) -> Kind {
        match row["kind"].as_str().unwrap() {
            "password" => Kind::Password,
            "code" => Kind::Code,
            "card" => Kind::Card,
            "key" => Kind::Key,
            other => panic!("{other}"),
        }
    }

    #[test]
    fn every_identifier_in_the_shared_table_is_judged_as_written() {
        let cases = cases();
        let rows = |key: &str| cases["words"][key].as_array().unwrap().clone();
        for row in rows("protectedNames") {
            let name = row["text"].as_str().unwrap();
            assert_eq!(
                identifier(name),
                Some(Verdict::Strong(kind(&row))),
                "{name}"
            );
        }
        for row in rows("weakNames") {
            let name = row["text"].as_str().unwrap();
            assert_eq!(identifier(name), Some(Verdict::Weak(kind(&row))), "{name}");
            assert_eq!(protected_identifier(name), None);
        }
        for name in rows("ordinaryNames") {
            let name = name.as_str().unwrap();
            assert!(
                matches!(identifier(name), None | Some(Verdict::Topic)),
                "{name}: {:?}",
                identifier(name)
            );
        }
    }

    /// The forms Biorouter draws are read more strictly, by the same two halves.
    #[test]
    fn every_form_label_in_the_shared_table_is_judged_as_written() {
        let cases = cases();
        let rows = |key: &str| cases["words"]["form"][key].as_array().unwrap().clone();
        assert!(rows("ordinary").len() > 20 && rows("protected").len() > 20);
        for (key, wanted) in [("ordinary", false), ("protected", true)] {
            for label in rows(key) {
                let label = label.as_str().unwrap();
                assert_eq!(form_asks_for_secret(label), wanted, "{label}");
            }
        }
        // Whatever a page rule protects by its label, a form never asks for.
        for row in cases["words"]["protected"].as_array().unwrap() {
            let label = row["text"].as_str().unwrap();
            assert!(form_asks_for_secret(label), "{label}");
        }
    }

    #[test]
    fn code_alone_and_a_topic_are_told_apart_from_a_request() {
        assert_eq!(label("Code"), Some(Verdict::BareCode));
        assert_eq!(label("Password policy"), Some(Verdict::Topic));
        assert_eq!(label("Quality"), None);
        assert_eq!(label(""), None);
        assert_eq!(protected_name("Code"), None);
    }

    /// Only the first part of a long name is read, whatever a page or an app puts in one.
    #[test]
    fn a_very_long_name_is_read_in_part() {
        let long = format!("Password {}", "x ".repeat(100_000));
        assert_eq!(protected_name(&long), Some(Kind::Password));
    }
}
