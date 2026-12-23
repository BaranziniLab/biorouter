//! Which field names ask for something only the person enters: a password, a one time code, a
//! payment card value or an API key.
//!
//! The words are data, `words.json`, and this is the Rust twin of `protectedWordRule` in
//! `ui/desktop/src/browser/agent/protectedWords.ts`: names here, kinds of form in [`forms`]. Both
//! must pass `cases.json` and `corpus.json`. The Biorouter Browser reads a page and Biorouter
//! Copilot ([`crate::computer_use`]) a window; the forms Biorouter draws ([`crate::a2ui`]) have
//! only a name.
//!
//! A name counts in two weights. A strong word ("Password", "Verification code") counts wherever
//! the name asks for it. A weak one ("PIN", "Token") counts only when it is the whole name, so
//! "Pin site infection" and "Token economy score" are ordinary. A name that only talks about the
//! thing ("Password policy", "How often do you change your password?") is ordinary too.
//!
//! A line of a page or a window may have nothing around it to go by. There [`form_asks_for_secret`]
//! reads any mention of one of these things as asking for it, unless the line plainly asks about
//! something else. A form Biorouter draws has only its labels, and no person sees a page around it,
//! so [`drawn_asks_for_secret`] refuses a question about habits as well. The list of words such a
//! form never asks for is beside the forms, in `a2ui/secret_words.rs`.
use regex::Regex;
use rmcp::model::{CallToolResult, Content};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

pub mod forms;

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
    const ALL: [Kind; 4] = [Self::Password, Self::Code, Self::Card, Self::Key];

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

impl Verdict {
    /// What the name asks for, by a strong or a weak word.
    fn asks(self) -> Option<Kind> {
        match self {
            Self::Strong(kind) | Self::Weak(kind) => Some(kind),
            Self::BareCode | Self::Topic => None,
        }
    }
}

/// The kind of protected field this name asks for, or `None` for an ordinary field.
pub fn protected_name(text: &str) -> Option<Kind> {
    label(text)?.asks()
}

/// The same question for the name a program gives a field: `userPassword`, `api_key`. Only a
/// strong word counts: a variable called `pin` has a label beside it that says which pin.
pub fn protected_identifier(text: &str) -> Option<Kind> {
    match identifier(text) {
        Some(Verdict::Strong(kind)) => Some(kind),
        _ => None,
    }
}

/// Whether a line with nothing around it asks for one of these things, or may do so. "How often do
/// you change your password?" does not.
pub fn form_asks_for_secret(text: &str) -> bool {
    protected_name(text).is_some() || RULE.form(text, false)
}

/// The same for a label of a form Biorouter draws, where a question about habits counts too.
pub fn drawn_asks_for_secret(text: &str) -> bool {
    protected_name(text).is_some() || RULE.form(text, true)
}

/// Whether this is the plain name of a thing, "Password policy": at most eight words, no question,
/// with its mark or without it, and no word that speaks to the person or tells them to do something.
pub fn is_plain_name(text: &str) -> bool {
    // Past what is read, there may be anything.
    if text.encode_utf16().count() > MAX_CHARS {
        return false;
    }
    let text = written(text);
    let all = split(&lower(&text));
    if text.contains(['?', '¿', '؟', '‽', '⸮']) || all.is_empty() || all.len() > 8 {
        return false;
    }
    // "What is the password policy", "When password was reset": a question without its mark.
    let form = &RULE.form;
    let asks = |said: &Phrase| form.question_abroad.starts(said);
    if form.asks.any(&all) || sentences(&text).iter().any(asks) {
        return false;
    }
    // The name itself ends where a note in brackets or after a dash begins.
    let (mut named, mut last) = (false, Phrase::new());
    for (mark, part) in parts(&text) {
        if named && NOTE.is_match(mark) {
            break;
        }
        let its = split(&lower(part));
        named |= its.iter().any(|word| !RULE.empty_word(word));
        if its.iter().any(|word| !is_number(word)) {
            last = its;
        }
    }
    // "PIN type": a kind of thing, at the end of the name and nowhere else.
    let is_type = |word: &String| word == "type" || word == "types";
    let ends = |&i: &usize| is_type(&last[i]) && RULE.ends_name(&last, i);
    let kinds = (0..last.len()).filter(ends).count();
    all.iter().filter(|word| is_type(word)).count() == kinds
        && !all
            .iter()
            .any(|word| form.person.has(word) || RULE.tells(word) && !is_type(word))
}

/// Whether each of `things` the name holds is something else by the words right beside it: "Password
/// policy", "Study card number". A word further off does not make it so.
pub fn is_another_thing(text: &str, things: &[&str]) -> bool {
    // A mark parts two things as "and" does: "Date, PIN". "Y/N" and "cm/s" stay as they are.
    static MARKS: LazyLock<[(Regex, &str); 3]> = LazyLock::new(|| {
        [
            (r"[)\]}]", " "),
            (r"[^\p{L}\p{N}\s'’/_-]|\n|\s-+|-+\s", " and "),
            (r"/(\s*\p{L}{3})", " and $1"),
        ]
        .map(|(mark, said)| (Regex::new(mark).expect("a pattern"), said))
    });
    let mut text = written(text);
    for (mark, said) in &*MARKS {
        text = mark.replace_all(&text, *said).into_owned();
    }
    let words = split(&lower(&text));
    let named = |word: &String| word != "and";
    let first = words.iter().position(named).unwrap_or(0);
    let last = words.iter().rposition(named).map_or(0, |i| i + 1);
    let all = &words[first..last];
    let mut things: Vec<Phrase> = things.iter().map(|thing| as_written(thing)).collect();
    things.sort_by_key(|thing| std::cmp::Reverse(thing.len()));
    let is_thing = |thing: &Phrase, start: usize| {
        all[start..].starts_with(thing)
            || all.get(start..start + thing.len()).is_some_and(|said| {
                said.split_last().zip(thing.split_last()).is_some_and(
                    |((many, said), (one, thing))| {
                        said == thing && many.strip_suffix('s') == Some(one)
                    },
                )
            })
    };
    let mut i = 0;
    while i < all.len() {
        match things.iter().find(|thing| is_thing(thing, i)) {
            Some(thing) if RULE.is_one_other(all, i, i + thing.len()) => i += thing.len(),
            None if !RULE.form.own.secret.has(&all[i]) => i += 1,
            _ => return false,
        }
    }
    true
}

/// All the words of a name a program gives: `pinSite2` is "pin site 2". None of a very long one.
pub fn name_words(text: &str) -> String {
    if text.encode_utf16().count() > MAX_NAME {
        return String::new();
    }
    let apart = |word: String| {
        let letters = word.trim_end_matches(char::is_numeric);
        match word.strip_prefix(letters) {
            Some(number) if !letters.is_empty() && letters.chars().all(char::is_alphabetic) => {
                format!("{letters} {number}").trim_end().to_string()
            }
            _ => word,
        }
    };
    let words: Vec<String> = camel_words(text).into_iter().map(apart).collect();
    words.join(" ")
}

/// Whether this stands beside a box and is no name of it: "*", "(required)", "At least 8
/// characters", "Find it under Settings."
pub fn is_nameless(text: &str) -> bool {
    RULE.nameless(text)
}

/// Whether these are the words of a control that shows or hides a password, and nothing more.
pub fn is_reveal(text: &str) -> bool {
    RULE.reveal.0.contains(&tokens(text))
}

/// Whether they name the password: "Show password", never "Show" alone.
pub fn reveals_password(text: &str) -> bool {
    let all = tokens(text);
    is_reveal(text) && RULE.strong_in(&all, false).hit == Some(Kind::Password)
}

/// The words of one phrase.
type Phrase = Vec<String>;

/// A list of `words.json`, read as phrases.
#[derive(Default, Deserialize)]
#[serde(from = "Vec<String>")]
struct Phrases(Vec<Phrase>);

impl From<Vec<String>> for Phrases {
    fn from(list: Vec<String>) -> Self {
        let phrases = list.iter().map(|text| as_written(text));
        Self(phrases.filter(|phrase| !phrase.is_empty()).collect())
    }
}

impl Phrases {
    /// One of them stands somewhere in `all`.
    fn within(&self, all: &[String]) -> bool {
        self.0.iter().any(|phrase| find(all, phrase, 0).is_some())
    }

    /// `all` begins with one of them.
    fn starts(&self, all: &[String]) -> bool {
        self.0.iter().any(|phrase| all.starts_with(phrase))
    }
}

/// A list of `words.json`, read as single words.
#[derive(Default, Deserialize)]
#[serde(from = "Vec<String>")]
struct Set(HashSet<String>);

impl From<Vec<String>> for Set {
    fn from(list: Vec<String>) -> Self {
        Self(list.iter().map(|text| as_written(text).join(" ")).collect())
    }
}

impl Set {
    fn has(&self, word: &str) -> bool {
        self.0.contains(word)
    }

    fn any(&self, all: &[String]) -> bool {
        all.iter().any(|word| self.has(word))
    }
}

/// A list for a script written without spaces between words.
#[derive(Default, Deserialize)]
#[serde(from = "Vec<String>")]
struct Squashed(Vec<String>);

impl From<Vec<String>> for Squashed {
    fn from(list: Vec<String>) -> Self {
        let squashed = |text: &String| lower(&written(text)).split_whitespace().collect();
        Self(list.iter().map(squashed).collect())
    }
}

/// A list for each kind of field.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Table<T> {
    password: T,
    code: T,
    card: T,
    key: T,
}

impl<T> Table<T> {
    fn of(&self, kind: Kind) -> &T {
        match kind {
            Kind::Password => &self.password,
            Kind::Code => &self.code,
            Kind::Card => &self.card,
            Kind::Key => &self.key,
        }
    }
}

impl Table<Phrases> {
    fn every(&self) -> impl Iterator<Item = (Kind, &Phrase)> {
        let of = move |kind| self.of(kind).0.iter().map(move |phrase| (kind, phrase));
        Kind::ALL.into_iter().flat_map(of)
    }
}

/// "Employee PIN", "Slack token": a word, and the words before it that make it a secret.
#[derive(Default, Deserialize)]
struct Headed {
    heads: Set,
    after: Set,
}

/// The lists of `words.json`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule {
    strong: Table<Phrases>,
    label_only: Table<Phrases>,
    asked: Set,
    asked_other: Phrases,
    asked_after: Set,
    services: Phrases,
    token_other: Set,
    headed: Table<Headed>,
    weak: Table<Phrases>,
    unspaced: Table<Squashed>,
    unspaced_whole: Table<Squashed>,
    unspaced_topic: Squashed,
    card_number: Phrases,
    card_pay: Set,
    card_study: Set,
    hint: Set,
    topic_after: Set,
    topic_before: Phrases,
    topic_said: Phrases,
    record_before: Phrases,
    record_after: Set,
    record_sure: Set,
    note: Phrases,
    note_rest: Set,
    record_answer: Phrases,
    question: Phrases,
    asks_what: Phrases,
    hand_ask: Phrases,
    hand_verb: Set,
    hand_to: Set,
    hand_have: Phrases,
    hand_with: Phrases,
    hand_what: Phrases,
    hand_not: Set,
    hand_of: Set,
    hand_part: Set,
    hand_about: Set,
    hand_by: Set,
    hand_other: Set,
    pin_other: Set,
    secret_other: Set,
    articles: Set,
    nameless: Phrases,
    ask: Set,
    ask_below: Phrases,
    ask_below_what: Phrases,
    not: Set,
    filler: Set,
    bare_code: Set,
    code_other: Set,
    sent: Phrases,
    sent_to: Set,
    proof: Phrases,
    proof_of: Set,
    delivered: Phrases,
    contact: Phrases,
    tells_note: Set,
    tells_to: Set,
    type_after: Set,
    code_ask: Set,
    saves: Set,
    reveal: Phrases,
    name_tail: Set,
    name_filler: Set,
    name_channel: Set,
    name_ends: Table<Phrases>,
    name_whole: Table<Phrases>,
    name_weak: Table<Phrases>,
    form: Drawn,
    /// "apikey", "passphrase": a phrase of several words written as one.
    #[serde(skip)]
    joined: HashMap<String, Kind>,
}

/// The stricter reading of a line with nothing around it, and of a form Biorouter draws.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Drawn {
    holds: Table<Phrases>,
    holds_drawn: Phrases,
    measured: Phrases,
    measures: Set,
    allow: Phrases,
    question: Phrases,
    counted: Phrases,
    question_abroad: Phrases,
    receive: Phrases,
    whole: Table<Phrases>,
    credential: Set,
    credential_degree: Set,
    credential_login: Set,
    account: Phrases,
    account_other: Set,
    account_bank: Set,
    pin_clinic: Set,
    token_after: Set,
    person: Set,
    act: Set,
    asks: Set,
    own: Own,
}

/// What a card, an account and credentials are of when they are no payment and no login: "Study
/// card number", "Patient account number", "Nurse credentials".
#[derive(Deserialize)]
struct Own {
    card: Set,
    account: Set,
    credential: Set,
    degree: Set,
    note: Set,
    pays: Set,
    secret: Set,
}

static RULE: LazyLock<Rule> = LazyLock::new(|| {
    let mut rule: Rule =
        serde_json::from_str(include_str!("words.json")).expect("words.json is valid");
    let joined = rule.strong.every().chain(rule.label_only.every());
    rule.joined = joined
        .filter(|(_, phrase)| phrase.len() > 1)
        .map(|(kind, phrase)| (phrase.concat(), kind))
        .collect();
    rule
});

/// How much of a name is read.
const MAX_CHARS: usize = 1200;

/// Without accents, compatibility forms folded, and `#` read as "number".
fn written(text: &str) -> String {
    text.chars()
        .take(MAX_CHARS)
        .collect::<String>()
        .replace('#', " number ")
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}

/// In lower case, with one form of sigma.
fn lower(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == '\u{03c2}' { '\u{03c3}' } else { c })
        .collect()
}

/// A mark that begins a note after a name: a bracket or a dash.
static NOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[{\p{Pd}]").expect("a pattern"));

/// The parts of a text, each with the mark before it: a bracket, a comma, a dash beside a space.
fn parts(text: &str) -> Vec<(&str, &str)> {
    static MARK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}\s'’_-]|\n|\s-+|-+\s").expect("a pattern"));
    let marks = std::iter::once("").chain(MARK.find_iter(text).map(|mark| mark.as_str()));
    marks.zip(MARK.split(text)).collect()
}

/// "Type" is a kind of thing at the end of a name ("PIN type", "Token type 2") and before "of".
/// Anywhere else, and in brackets after a name, it tells a person what to do: "Password (type
/// here)", "API key - type it here", "PIN (please type)". There it is read as "enter".
fn folded(text: &str) -> String {
    let text = written(text);
    if !text.to_ascii_lowercase().contains("type") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let (mut named, mut aside) = (false, false);
    for (mark, part) in parts(&text) {
        if mark.contains(['(', '[', '{']) {
            aside = named;
        } else if mark.contains([')', ']', '}']) {
            aside = false;
        }
        out.push_str(mark);
        let words = split(part);
        let all: Phrase = words.iter().map(|word| lower(word)).collect();
        named |= all.iter().any(|word| !RULE.empty_word(word));
        let mut rest = part;
        for (i, word) in words.iter().enumerate() {
            let Some((before, after)) = rest.split_once(word.as_str()) else {
                break;
            };
            let of = all.get(i + 1).is_some_and(|word| word == "of");
            let told = all[i] == "type" && !of && (aside || !RULE.ends_name(&all, i));
            out.push_str(before);
            out.push_str(if told { "enter" } else { word });
            rest = after;
        }
        out.push_str(rest);
    }
    out
}

fn plain(text: &str) -> String {
    lower(&folded(text))
}

fn split(text: &str) -> Phrase {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn tokens(text: &str) -> Phrase {
    split(&plain(text))
}

/// The words as they stand: of a list, and of a name a program gives.
fn as_written(text: &str) -> Phrase {
    split(&lower(&written(text)))
}

fn squash(text: &str) -> String {
    plain(text).chars().filter(|c| !c.is_whitespace()).collect()
}

fn apart(text: &str) -> Vec<String> {
    let text: String = text.chars().take(MAX_CHARS).collect();
    text.split(['.', '!', '?', ';', ':', '\n', '。', '！', '？', '；', '：'])
        .map(str::to_owned)
        .collect()
}

fn sentences(text: &str) -> Vec<Phrase> {
    let mut all: Vec<Phrase> = apart(text).iter().map(|said| tokens(said)).collect();
    all.retain(|said| !said.is_empty());
    all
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
    handed: bool,
    about: bool,
    said: Option<Kind>,
}

impl Rule {
    fn empty_word(&self, word: &str) -> bool {
        self.filler.has(word) || is_number(word)
    }

    /// The word at `i` ends a name: only a number or a unit comes after it, or "required", and it
    /// is not said to the person, as in "PIN please type".
    fn ends_name(&self, all: &[String], i: usize) -> bool {
        let person = &self.form.person;
        let ends = |(at, word): (usize, &String)| {
            is_number(word)
                || self.type_after.has(word)
                || self.tells_note.has(word) && !person.has(word)
                || word == "number" && all.get(at + 1).is_some_and(|word| is_number(word))
        };
        all[..i].iter().any(|word| !self.empty_word(word))
            && !person.has(&all[i - 1])
            && all[i - 1] != "to"
            && all.iter().enumerate().skip(i + 1).all(ends)
    }

    /// It tells the person to do something: "enter", "share", "save".
    fn tells(&self, word: &str) -> bool {
        let below = |phrase: &Phrase| phrase.len() == 1 && phrase[0] == word;
        let lists = [
            &self.form.act,
            &self.ask,
            &self.tells_to,
            &self.code_ask,
            &self.hand_verb,
            &self.saves,
        ];
        lists.iter().any(|list| list.has(word)) || self.ask_below.0.iter().any(below)
    }

    /// The words that carry meaning: not "Enter your", not a number. A "type" that is left is a
    /// kind of thing ([`folded`]).
    fn meaning(&self, all: &[String]) -> Phrase {
        let mut all = all.to_vec();
        all.retain(|word| !self.empty_word(word) || word == "type");
        all
    }

    /// Only filler between a word that asks ("Enter") and position `end`.
    fn asked_for(&self, all: &[String], end: usize) -> bool {
        let mut before = all[..end].iter().rev();
        before
            .find(|word| self.ask.has(word) || !self.empty_word(word))
            .is_some_and(|word| self.ask.has(word))
    }

    fn is_question(&self, all: &[String]) -> bool {
        all.len() > 2 && self.question.starts(all)
    }

    /// "Do you share your password with anyone?", "Passwords: how many?": about it, not for it.
    fn asks_about(&self, text: &str) -> bool {
        static ONE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^\s*¿?([^.!?;:\n。！？；：]+:)?([^.!?;:\n。！？；：]+)[?？]\s*$")
                .expect("a pattern")
        });
        ONE.captures(text).is_some_and(|said| {
            let all = tokens(&said[2]);
            all.len() > if said.get(1).is_some() { 3 } else { 4 } && !self.asks_what.starts(&all)
        })
    }

    /// "Type it here", "enter a new one": it asks for what the sentence before only talked about.
    fn asks_below(&self, text: &str) -> bool {
        sentences(text).iter().any(|all| {
            self.ask_below.0.iter().any(|phrase| {
                places(all, phrase).any(|i| {
                    // "Do not paste it here", "don't".
                    !self.not.any(&all[i.saturating_sub(2)..i])
                        && self.ask_below_what.starts(&all[i + phrase.len()..])
                })
            })
        })
    }

    /// The word before position `i` names a code of its own: "kit code", "site code".
    fn other_code(&self, all: &[String], i: usize) -> bool {
        i > 0 && self.code_other.has(&all[i - 1])
    }

    /// What is written down is when, how often or whether: "Date password was last changed", "Time
    /// to enter passcode", "Verification code received (Y/N)", "API key rotation date". Any other
    /// word after the phrase, a number among them, and it is a request with a note: "sent to your
    /// phone". So is "Enter your password, date" and "Date and password".
    fn is_recorded(&self, all: &[String], start: usize, end: usize) -> bool {
        let before = &all[..start];
        let first = all.iter().position(|word| !self.filler.has(word));
        let heads = first.is_some_and(|i| i < start && self.record_before.starts(&before[i..]));
        let joins = |i: usize| {
            let next = before.get(i + 1);
            (before[i] == "and" || before[i] == "or")
                && !next.is_some_and(|word| self.record_sure.has(word))
        };
        if heads && !(0..before.len()).any(joins) {
            return true;
        }
        if self.asked_for(all, start) {
            return false;
        }
        let mut after = all[end..].to_vec();
        after.retain(|word| word != "s");
        let answers = |phrase: &Phrase| after.ends_with(phrase);
        self.record_answer.0.iter().any(answers)
            || after.first().is_some_and(|word| word != "and")
                && self.record_sure.any(&after)
                && after.iter().all(|word| {
                    word == "and" || self.record_sure.has(word) || self.record_after.has(word)
                })
    }

    /// "Type of password", "types of access token": which kind, unless the thing is asked for too.
    fn is_kind_of(all: &[String], start: usize) -> bool {
        matches!(&all[..start], [.., kind, of] if of == "of" && (kind == "type" || kind == "types"))
            && !all[start..]
                .iter()
                .any(|word| word == "and" || word == "or")
    }

    /// One thing of a name ([`is_another_thing`]), by the words right beside it.
    fn is_one_other(&self, all: &[String], start: usize, end: usize) -> bool {
        let Own { note, pays, .. } = &self.form.own;
        let thing = all[start..end].join(" ");
        let name = thing.strip_suffix('s').unwrap_or(&thing);
        let (before, after) = (&all[..start], &all[end..]);
        let next = after.first().map_or("", String::as_str);
        let is_last = |list: &Set| before.last().is_some_and(|word| list.has(word));
        let holds = |list: &Set| list.any(before) || list.any(after);
        let is_note = |word: &String| is_number(word) || note.has(word);
        let is_type = next == "type" || next == "types";
        // "Study card number", never "Patient credit card number" or "Card number for the study".
        let is_own = |list: &Set| {
            is_last(list) && after.iter().all(is_note) && !holds(pays) && !holds(&self.card_pay)
        };
        match name {
            "card number" => return is_own(&self.form.own.card),
            "account number" => return is_own(&self.form.own.account),
            "cvv" if holds(pays) || holds(&self.card_pay) => return false,
            _ => {}
        }
        // Nothing but filler, as "a" and "digits in", from one of these words to the thing.
        let named = before.iter().rposition(|word| !self.empty_word(word));
        let from = named.map_or(0, |i| i + 1);
        let follows = |phrase: &[&str]| {
            (0..start).any(|i| {
                i + phrase.len() >= from
                    && all[i..].len() >= phrase.len()
                    && all[i..].iter().zip(phrase).all(|(said, word)| said == word)
            })
        };
        // "Number of API keys" and "Number of digits in PIN", never "Number of the PIN".
        let counted = |word: &String| word == "digits" || word == "characters";
        if (thing != name || before[from..].iter().any(counted)) && follows(&["number", "of"]) {
            return true;
        }
        // "Nurse credentials", "Credentials (MD, RN)", never "Staff credentials for REDCap".
        let own = &self.form.own;
        let of_degree = |word: &String| is_note(word) || self.form.credential_degree.has(word);
        match name {
            "bank account" => return is_type,
            "credential" if before.iter().chain(after).all(of_degree) => {
                return is_last(&own.credential) || is_type || own.degree.any(after);
            }
            _ => {}
        }
        let is_dated = |word: &String| {
            let recorded = [&self.record_sure, &self.record_after];
            self.empty_word(word) || word == "and" || recorded.iter().any(|list| list.has(word))
        };
        // "Password ID" may be the password. "API key ID" is not the key.
        self.is_other(all, start, end) && (next != "id" || name.ends_with("key"))
            || self.is_recorded(&all[start..], 0, end - start)
            // "Date of last PIN", "Date code sent", and not "Date PIN" or "Date of birth PIN".
            || before.len() + after.len() > 1
                && self.is_recorded(all, start, end)
                && before.iter().all(is_dated)
            || name == "pin" && next != "entry" && self.form.pin_clinic.has(next)
            || holds(&self.form.measures) && self.form.measured.0.iter().any(|it| it.concat() == name)
            || self.asked.has(name) && (self.asked_other.within(all) || follows(&["enrolled"]))
            || follows(&["receive"])
            || self.form.allow.0.iter().any(|phrase| {
                places(all, phrase).any(|i| i <= start && end <= i + phrase.len())
            })
    }

    /// "Password policy", and "Kit code sent to the site", which has a code of its own.
    fn is_other(&self, all: &[String], start: usize, end: usize) -> bool {
        all.get(end).is_some_and(|word| self.topic_after.has(word))
            || self.asked_other.starts(&all[start..])
            || (self.bare_code.has(&all[start]) && self.other_code(all, start))
    }

    /// "The secret to a long life", "the best kept secret". "The secret to continue" and "the secret
    /// for the webhook" are a key.
    fn is_secret_of(&self, all: &[String], start: usize, end: usize) -> bool {
        let next = |i: usize| all.get(i).map_or("", String::as_str);
        end - start == 1
            && all[start] == "secret"
            && (start > 0 && self.secret_other.has(&all[start - 1])
                || next(end) == "to"
                    && !matches!(
                        next(end + 1),
                        "continue" | "proceed" | "unlock" | "sign" | "log" | "connect"
                    )
                || next(end) == "for"
                    && !matches!(next(end + 1), "the" | "this" | "your" | "our" | "my"))
    }

    /// Where what is given begins after "the last digits of your" or "a photo of the", which are
    /// given with it, or 0.
    fn part_of(&self, said: &[String]) -> usize {
        let part = |i: &usize| {
            self.hand_part.has(&said[*i])
                && said.get(i + 1).is_some_and(|word| word == "of")
                && said.get(i + 2).is_some_and(|word| self.articles.has(word))
        };
        (0..said.len()).rev().find(part).map_or(0, |i| i + 2)
    }

    /// Another thing is spoken of before the phrase: "your thoughts on", "the color of the".
    fn breaks_off(&self, said: &[String]) -> bool {
        let mut said = said[self.part_of(said)..].iter().skip(1);
        said.any(|word| self.hand_of.has(word))
    }

    /// The phrase after these words is what is given: "me your", "us with the new server". In "your
    /// thoughts on", "the last time you lost your" and "a story about your" it is something else, and
    /// so it is after more words than `most`.
    fn is_object(&self, given: &[String], most: usize) -> bool {
        // "Your user name and your password": each of them is asked for.
        let joins = |i: &usize| {
            matches!(given[*i].as_str(), "and" | "or")
                && given.get(i + 1).is_some_and(|word| self.articles.has(word))
        };
        let and = (0..given.len()).rev().find(joins).map_or(0, |i| i + 1);
        let given = &given[and.max(self.part_of(given))..];
        let to_me = |i: Option<usize>| {
            i.and_then(|i| given.get(i))
                .is_some_and(|word| self.hand_to.has(word))
        };
        let said: Phrase = (0..given.len())
            .filter(|&i| {
                !to_me(Some(i))
                    && !(self.hand_by.has(&given[i])
                        && (to_me(i.checked_sub(1)) || to_me(Some(i + 1))))
            })
            .map(|i| given[i].clone())
            .collect();
        let first = said.iter().position(|word| !self.empty_word(word));
        let names = &said[first.unwrap_or(said.len())..];
        !self.breaks_off(&said)
            // "A story about your", "ways you remember".
            && !names.iter().any(|word| {
                self.articles.has(word) && word != "new" || matches!(word.as_str(), "you" | "they")
            })
            && !self.hand_about.any(names)
            && names.iter().filter(|word| !self.empty_word(word)).count() < most
    }

    /// The words ask the person to hand it over: "Can you share your password with me?", "Can I
    /// have the password so I can sign in?", "If yes, what is the password?". "Could you tell us
    /// how often you change your password?" and "Would you share your password with a friend?" do
    /// not. Neither do "Can you share your thoughts on passwords?" and "What is the secret to a
    /// long life?", which ask for something else.
    fn is_handed_over(&self, all: &[String], start: usize, end: usize) -> bool {
        let mut before = all[..start].to_vec();
        before.retain(|word| word != "please");
        let after = &all[end..];
        // Where the last of these phrases before it ends, or 0.
        let past = |list: &Phrases| {
            let ends = |phrase: &Phrase| {
                let last = places(&before, phrase).last();
                last.map_or(0, |i| i + phrase.len())
            };
            list.0.iter().map(ends).max().unwrap_or(0)
        };
        let plainly = |from: usize| !self.hand_not.any(&before[from..]);
        let (what, have, asks) = (
            past(&self.hand_what),
            past(&self.hand_have),
            past(&self.hand_ask),
        );
        let verbs = || {
            (0..before.len())
                .rev()
                .filter(|&i| self.hand_verb.has(&before[i]))
        };
        let last = verbs().next().map_or(0, |i| i + 1);
        // "Would you mind sharing it?", but not "Can you describe your experience sharing it?".
        let small = |word: &String| word == "mind" || self.empty_word(word);
        let verb = verbs()
            .find(|&i| !before[i].ends_with("ing") || before[asks.min(i)..i].iter().all(small))
            .map_or(0, |i| i + 1);
        let next = after.first().map_or("", String::as_str);
        if self.hand_about.has(next) || self.is_secret_of(all, start, end) {
            return false;
        }
        let gives = |from: usize, most: usize| {
            from > 0 && plainly(from) && self.is_object(&before[from..], most)
        };
        if gives(what, 4) || gives(have, 6) {
            return true;
        }
        let to_me = before.get(verb).is_some_and(|word| self.hand_to.has(word));
        // "with your partner", "tell a stranger".
        let other = after.iter().position(|word| self.hand_other.has(word));
        if other.is_some_and(|i| self.hand_by.any(&after[i.saturating_sub(3)..i]))
            || verb > 0 && !to_me && self.hand_other.any(&before[verb..])
            || !plainly(if asks > 0 && asks < verb { asks } else { verb })
        {
            return false;
        }
        // "Können Sie mir Ihr Passwort nennen?"
        let late = asks > 0 && after.last().is_some_and(|word| self.hand_verb.has(word));
        let asked = if asks > 0 {
            verb > asks
        } else {
            to_me && !self.is_question(all)
        };
        if late || verb > 0 && asked {
            return self.is_object(&before[if verb > 0 { verb } else { asks }..], 6);
        }
        if !self.hand_with.within(all) && next != "please" {
            return false;
        }
        if last > 0 {
            self.is_object(&before[last..], 6)
        } else {
            !self.breaks_off(&before[asks..])
        }
    }

    fn talk_of(&self, all: &[String], start: usize, end: usize) -> Option<Talk> {
        if self.is_other(all, start, end) || Self::is_kind_of(all, start) {
            return Some(Talk::About);
        }
        let before = &all[..start];
        if self.not.any(before) || self.is_recorded(all, start, end) {
            return Some(Talk::Said);
        }
        if self.asked_for(all, start) || self.is_handed_over(all, start, end) {
            return None;
        }
        if self.is_question(all) || self.topic_said.within(before) {
            return Some(Talk::Said);
        }
        self.topic_before.within(before).then_some(Talk::About)
    }

    /// A name in a script written without spaces between words.
    fn unspaced(&self, text: &str) -> Option<Verdict> {
        let all = squash(text);
        if !all.chars().any(|c| c >= '\u{0250}') {
            return None;
        }
        let bare: String = all.chars().filter(|c| c.is_alphanumeric()).collect();
        let within = |list: &Squashed| list.0.iter().any(|word| all.contains(word));
        for kind in Kind::ALL {
            if within(self.unspaced.of(kind)) {
                return Some(if within(&self.unspaced_topic) {
                    Verdict::Topic
                } else {
                    Verdict::Strong(kind)
                });
            }
            if self.unspaced_whole.of(kind).0.contains(&bare) {
                return Some(Verdict::Weak(kind));
            }
        }
        None
    }

    /// The strong words of one sentence. `only_asked` keeps what the sentence itself asks for.
    fn strong_in(&self, all: &[String], only_asked: bool) -> Strong {
        let mut out = Strong::default();
        // Whether the words at `start` ask for the thing.
        let wants = |out: &mut Strong, kind: Kind, start: usize, end: usize| -> bool {
            match self.talk_of(all, start, end) {
                Some(Talk::About) => out.about = true,
                Some(Talk::Said) => out.said = out.said.or(Some(kind)),
                None => {
                    let first = || self.meaning(&all[..start]).is_empty();
                    if !only_asked || self.asked_for(all, start) || first() {
                        out.hit = Some(kind);
                        out.handed = self.is_handed_over(all, start, end);
                    }
                }
            }
            out.hit.is_some()
        };
        for kind in Kind::ALL {
            let lists = [self.strong.of(kind), self.label_only.of(kind)];
            for phrase in lists.into_iter().flat_map(|list| &list.0) {
                for i in places(all, phrase) {
                    if wants(&mut out, kind, i, i + phrase.len()) {
                        return out;
                    }
                }
            }
        }
        for phrase in &self.card_number.0 {
            let Some(i) = find(all, phrase, 0) else {
                continue;
            };
            let end = i + phrase.len();
            let mut rest = self.meaning(&all[end..]);
            rest.retain(|word| !self.hint.has(word) && word != "card");
            rest.extend(self.meaning(&all[..i]));
            let pays =
                rest.is_empty() || self.card_pay.any(&rest) || self.is_handed_over(all, i, end);
            if !pays || self.card_study.any(&rest) {
                out.about = true;
            } else if wants(&mut out, Kind::Card, i, end) {
                return out;
            }
        }
        for (i, word) in all.iter().enumerate() {
            let next = all.get(i + 1);
            if let Some(kind) = self.joined.get(word) {
                if wants(&mut out, *kind, i, i + 1) {
                    return out;
                }
            }
            // "Employee PIN", "Slack token", "DB pass": the word before says whose or what for.
            let ends = next.is_none_or(|next| {
                self.asked_after.has(next) || self.empty_word(next) || next == "for" || next == "on"
            });
            let whose = match i.checked_sub(1).map(|i| all[i].as_str()) {
                Some("s") => i.checked_sub(2).map(|i| all[i].as_str()),
                other => other,
            };
            for kind in Kind::ALL {
                let Headed { heads, after } = self.headed.of(kind);
                let said = ends && heads.has(word) && whose.is_some_and(|word| after.has(word));
                if said && wants(&mut out, kind, i, i + 1) {
                    return out;
                }
            }
            // "OpenAI key", "Hugging Face token": a key alone can be the key of a map.
            let secret = matches!(word.as_str(), "key" | "token" | "secret");
            let service = secret && ends && {
                let before = |phrase: &Phrase| all[..i].ends_with(phrase);
                self.services.0.iter().any(before)
            };
            if service && wants(&mut out, Kind::Key, i, i + 1) {
                return out;
            }
        }
        // "OTP" and "MFA" are other things too: they count where the words ask for one.
        for (i, word) in all.iter().enumerate() {
            let yours = i > 0 && matches!(all[i - 1].as_str(), "your" | "my");
            let last = all.get(i + 1).is_none_or(|next| self.asked_after.has(next));
            let asks = self.asked.has(word) && last && (yours || self.asked_for(all, i));
            if asks && wants(&mut out, Kind::Code, i, i + 1) {
                return out;
            }
        }
        out
    }

    /// The first "code" with no word of its own before it: "the code", never "site code".
    fn code_at(&self, all: &[String]) -> Option<usize> {
        (0..all.len()).find(|&i| {
            self.bare_code.has(&all[i])
                && !self.other_code(all, i)
                // "Code of conduct".
                && !self.asked_other.starts(&all[i..])
        })
    }

    /// The sentence is about something that reached the person: "the code we emailed you".
    fn arrives(&self, all: &[String]) -> bool {
        self.delivered.within(all)
            || self.sent.within(all) && self.sent_to.any(all)
            || self.proof.within(all) && self.proof_of.any(all)
    }

    /// "The code we emailed you": a code that reached the person, and nobody else's.
    fn label_arrives(&self, all: &[String]) -> bool {
        self.code_at(all).is_some_and(|i| {
            let before = &all[..i];
            self.arrives(all)
                && !self.not.any(before)
                && !self.contact.within(before)
                && (self.asked_for(all, i) || !self.is_question(all))
        })
    }

    /// The words are one of `list` and nothing more, but for "Enter your" and "(no spaces)".
    fn whole(&self, text: &str, list: &Phrases) -> bool {
        let all = tokens(text);
        let rest = self.meaning(&all);
        let mut short = rest.clone();
        short.retain(|word| !self.hint.has(word));
        list.0
            .iter()
            .any(|phrase| [&all, &rest, &short].contains(&phrase))
    }

    /// A word before "token" that makes it a thing of a study or a game.
    fn is_token_other(&self, word: &str) -> bool {
        self.token_other.has(word) || self.code_other.has(word) || self.card_study.has(word)
    }

    /// "Zulip token": whose token it is and nothing more, whatever the service. A study has tokens
    /// of its own, "Reward token" and "Participant token".
    fn is_service_token(&self, text: &str) -> bool {
        let mut all = tokens(text);
        all.retain(|word| !self.hint.has(word) && !self.tells_note.has(word));
        let start = all.iter().position(|word| !self.filler.has(word));
        let said = &all[start.unwrap_or(0)..];
        let other = |word: &String| self.empty_word(word) || self.is_token_other(word);
        said.split_last().is_some_and(|(last, whose)| {
            last == "token"
                && (1..5).contains(&whose.len())
                && !self.is_question(said)
                && !whose.iter().any(other)
        })
    }

    /// "Nurse credentials" and "Credentials (MD, RN)" are degrees, "Nurse portal credentials" no.
    fn is_login(&self, all: &[String]) -> bool {
        self.form.credential_login.any(all) || !self.form.credential_degree.any(all)
    }

    /// "Could you share your PIN with me?": a word that counts alone counts where it is asked for.
    fn handed_weak(&self, all: &[String]) -> Option<Kind> {
        let asks = |phrase: &Phrase| {
            let Some(i) = find(all, phrase, 0).filter(|&i| i > 0) else {
                return false;
            };
            let end = i + phrase.len();
            let ends = all.get(end).is_none_or(|next| {
                self.asked_after.has(next)
                    || matches!(
                        next.as_str(),
                        "for" | "on" | "so" | "with" | "please" | "if"
                    )
            });
            let whose = all[i - 1].as_str();
            ends && self.is_handed_over(all, i, end)
                && !matches!(whose, "a" | "an" | "any" | "no" | "of")
                && !self.is_token_other(whose)
                && self.talk_of(all, i, end).is_none()
        };
        let mut words = self.weak.every();
        words.find(|(_, phrase)| asks(phrase)).map(|(kind, _)| kind)
    }

    /// The last word of a name is the thing it asks for: "Caregiver PIN", "REDCap credentials",
    /// "TOTP secret". So is a "PIN for the tablet". A PIN is written in capitals, a pin in a bone
    /// is not, and a study has PINs of its own: "Participant PIN", "PIN for the site".
    fn named_last(&self, text: &str) -> Option<Kind> {
        let note = |word: &String| {
            self.tells_note.has(word)
                || self.hint.has(word)
                || is_number(word)
                || matches!(
                    word.as_str(),
                    "digit" | "digits" | "number" | "code" | "again" | "here" | "below"
                )
        };
        apart(text).iter().find_map(|said| {
            let (written, all) = (split(&folded(said)), tokens(said));
            let last = all.iter().rposition(|word| !note(word))?;
            let asks = |i: usize| self.talk_of(&all, i, i + 1).is_none();
            let is_pin = |i: usize| written[i] == "PIN" && asks(i);
            let for_one = (1..all.len()).any(|i| {
                all[i] == "for"
                    && all.get(i + 1).is_some_and(|word| self.articles.has(word))
                    && i + 2 <= last
                    && is_pin(i - 1)
            });
            if for_one && !self.pin_other.has(&all[last]) {
                return Some(Kind::Code);
            }
            let mut whose = all[..last].iter().rev().peekable();
            whose.next_if(|word| *word == "s");
            let whose = whose.next().filter(|word| !self.empty_word(word))?;
            if is_pin(last) && !self.pin_other.has(whose) {
                return Some(Kind::Code);
            }
            match all[last].as_str() {
                "secret" if !self.secret_other.has(whose) && asks(last) => Some(Kind::Key),
                "credentials" if self.is_login(&all) && asks(last) => Some(Kind::Password),
                _ => None,
            }
        })
    }

    /// What stands beside a box and is no name of it: "*", "(required)", "Min. 8 characters", help.
    fn nameless(&self, text: &str) -> bool {
        let all = tokens(text);
        let mut said = all.clone();
        said.retain(|word| !self.tells_note.has(word));
        let known = |phrase: &Phrase| *phrase == all || *phrase == said;
        said.is_empty()
            || forms::is_rules(text)
            || self.nameless.0.iter().any(known)
            || all.len() > 3
                && text.trim_end().ends_with(['.', '!', '。', '！'])
                && protected_name(text).is_none()
    }

    fn form(&self, text: &str, drawn: bool) -> bool {
        let text = &without_rules(text);
        self.form_of_label(text, drawn)
            || without_note(text).is_some_and(|bare| self.form_of_label(&bare, drawn))
    }

    /// `drawn`: a question Biorouter draws, where one about habits is refused like any other.
    fn form_of_label(&self, text: &str, drawn: bool) -> bool {
        let form = &self.form;
        // "TFA (%)" is a trans fatty acid.
        let whole = |kind| {
            (kind != Kind::Code || !text.contains('%')) && self.whole(text, form.whole.of(kind))
        };
        if Kind::ALL.into_iter().any(whole) {
            return true;
        }
        let every = tokens(text);
        // "Type of credentials", "Credentials type".
        let is_kind = |i: usize| {
            every[i] == "type"
                && (every.get(i + 1).is_some_and(|word| word == "of")
                    || i > 0 && form.credential.has(&every[i - 1]))
        };
        if form.credential.any(&every) && self.is_login(&every) && !(0..every.len()).any(is_kind) {
            return true;
        }
        if form.account.within(&every)
            && (form.account_bank.any(&every) || !form.account_other.any(&every))
        {
            return true;
        }
        let words = [&self.strong, &self.label_only, &form.holds];
        let holds = || words.iter().flat_map(|table| table.every());
        let below = self.asks_below(text);
        let every = sentences(text);
        let abroad = !drawn
            && self.asks_about(text)
            && every.iter().any(|all| form.question_abroad.starts(all));
        every.iter().any(|all| {
            // "How often do you ...", "Do you use ...". Any other question asks for the thing.
            let habit = abroad || !drawn && form.question.starts(all) || form.counted.starts(all);
            let habitual = !below && habit;
            if form.allow.within(all) || self.asked_other.within(all) {
                return false;
            }
            let asks = |phrase: &Phrase, card: bool| {
                places(all, phrase).any(|i| {
                    let before = &all[..i];
                    let next = all.get(i + phrase.len());
                    // "PWd (mm)", "PW thickness".
                    let measure = form.measured.0.contains(phrase) && form.measures.any(all);
                    // "Pin site" is a place on a bone.
                    let pin =
                        phrase[0] == "pin" && next.is_some_and(|word| form.pin_clinic.has(word));
                    // "Token test", "Token given at visit end" and "Reward token"; "Token for the
                    // bot" asks for one.
                    let token = phrase[0] == "token"
                        && (next.is_some_and(|word| !form.token_after.has(word))
                            || before.last().is_some_and(|word| self.is_token_other(word)));
                    let habit = habitual && !self.is_handed_over(all, i, i + phrase.len());
                    !(habit
                        || measure
                        || pin
                        || token
                        || card && self.card_study.any(all)
                        || self.is_other(all, i, i + phrase.len())
                        || Self::is_kind_of(all, i)
                        || !below && self.is_recorded(all, i, i + phrase.len())
                        || self.not.any(before)
                        || form.receive.within(before))
                })
            };
            holds().any(|(_, phrase)| asks(phrase, false))
                || self.card_number.0.iter().any(|phrase| asks(phrase, true))
                || drawn && form.holds_drawn.0.iter().any(|phrase| asks(phrase, false))
        })
    }
}

/// "Password (min. 8 characters)" is "Password": what to choose is no topic of its own. And
/// "Password / date" asks for two things, as "Password and date" does.
fn without_rules(text: &str) -> String {
    static JOINED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\s*[,/&+]\s*(date|time)\b").expect("a pattern"));
    let text = JOINED.replace_all(text, " and $1");
    static ASIDE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[(\[（]([^()\[\]（）]*)[)\]）]").expect("a pattern"));
    let aside = |found: &regex::Captures<'_>| {
        if forms::is_rules(&found[1]) {
            " ".to_string()
        } else {
            found[0].to_string()
        }
    };
    ASIDE.replace_all(&text, aside).into_owned()
}

/// "Password (change it after login)", "PIN sent to your phone" and "To continue, enter your PIN"
/// say the name and then something to the person, as "PIN - at least 4 digits" does. A note never
/// makes the name another thing. It is one only when all of it is: "PIN sent (Y/N)" and "Password
/// expires on" are records. Before "enter" the end of it is enough: "Time to sign in: enter".
///
/// Only a name that asks for nothing as a whole is read again without its note: in "Enter the code
/// we sent to your phone" the note is what says which code. `None` when there is no note.
fn without_note(text: &str) -> Option<String> {
    if text.contains(['?', '？']) {
        return None;
    }
    let rule = &*RULE;
    let all = tokens(text);
    let rest = |some: &[String]| {
        let mut some = some.iter();
        some.all(|word| rule.note_rest.has(word) || is_number(word))
    };
    let asked = (1..all.len()).find(|&i| rule.ask.has(&all[i]));
    let start = asked
        .filter(|&i| (0..i).any(|from| rule.note.starts(&all[from..]) && rest(&all[from..i])))
        .unwrap_or(0);
    let first = (start..all.len()).find(|&i| !rule.filler.has(&all[i]))?;
    let end = (first + 1..all.len()).find(|&i| {
        let tail = &all[i..];
        rule.note.starts(tail) && rest(tail) || forms::is_rules(&tail.join(" "))
    });
    if start == 0 && end.is_none() {
        return None;
    }
    // As it is written: "iPad PIN" of "iPad PIN sent to your phone".
    let name = split(&folded(text))[start..end.unwrap_or(all.len())].join(" ");
    // "TFA (%)" stays a measure.
    Some(if text.contains('%') {
        name + " %"
    } else {
        name
    })
}

/// What a field's name asks for. `None` for a name that mentions none of these things.
pub fn label(text: &str) -> Option<Verdict> {
    let text = &without_rules(text);
    let found = label_of(text);
    if found.is_some_and(|verdict| verdict.asks().is_some()) {
        return found;
    }
    let named = without_note(text).and_then(|bare| label_of(&bare));
    named.filter(|verdict| verdict.asks().is_some()).or(found)
}

fn label_of(text: &str) -> Option<Verdict> {
    let rule = &*RULE;
    if let Some(verdict) = rule.unspaced(text) {
        return Some(verdict);
    }
    let all = sentences(text);
    let aside = rule.asks_about(text);
    let mut about = false;
    let mut said = None;
    for sentence in &all {
        let found = rule.strong_in(sentence, false);
        match found.hit {
            Some(_) if aside && !found.handed => return Some(Verdict::Topic),
            Some(kind) => return Some(Verdict::Strong(kind)),
            None => {}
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
    let handed = all.iter().find_map(|sentence| rule.handed_weak(sentence));
    if let Some(kind) = handed.or_else(|| rule.named_last(text)) {
        return Some(Verdict::Weak(kind));
    }
    let rest = rule.meaning(&tokens(text));
    for kind in Kind::ALL {
        let list = rule.weak.of(kind);
        // "Enter your clave de acceso": its own "de" is a word without meaning too.
        let same = |phrase: &Phrase| !rest.is_empty() && rest == rule.meaning(phrase);
        if rule.whole(text, list) || list.0.iter().any(same) {
            return Some(Verdict::Weak(kind));
        }
    }
    if rule.is_service_token(text) {
        return Some(Verdict::Weak(Kind::Key));
    }
    match rest.as_slice() {
        [word] if rule.bare_code.has(word) => Some(Verdict::BareCode),
        _ => (rule.asked.any(&rest) || rule.asked_other.within(&rest)).then_some(Verdict::Topic),
    }
}

/// What a line beside a field asks for in so many words: "Enter your password".
fn description(text: &str) -> Option<Kind> {
    sentences(text)
        .iter()
        .find_map(|all| RULE.strong_in(all, true).hit)
}

/// The longest name of a program that is read.
const MAX_NAME: usize = 200;

/// The words of an identifier as they stand: `userPassword2` is "user" and "password2".
fn camel_words(text: &str) -> Phrase {
    let mut spaced = String::new();
    let all: Vec<char> = text.chars().take(MAX_NAME).collect();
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
    as_written(&spaced)
}

/// The words of an identifier: `userPassword2` is "user password".
fn identifier_words(text: &str) -> Phrase {
    camel_words(text)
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
    while all.len() > 1 && all.last().is_some_and(|word| rule.name_tail.has(word)) {
        all.pop();
    }
    let last = all.last()?;
    // Where the last words read as this phrase, joined or not: `apikey` and `api_key`.
    let ends_with = |phrase: &Phrase| {
        let want = phrase.concat();
        (0..all.len()).rev().find(|&i| all[i..].concat() == want)
    };
    let ends = rule.strong.every().chain(rule.name_ends.every());
    for (kind, phrase) in ends {
        if ends_with(phrase).is_some() {
            return Some(Verdict::Strong(kind));
        }
    }
    if ["password", "passwd", "passphrase"]
        .iter()
        .any(|word| last.ends_with(word))
    {
        return Some(Verdict::Strong(Kind::Password));
    }
    let without = |all: &[String], drop: &[&Set]| -> Phrase {
        let kept = all
            .iter()
            .filter(|word| !drop.iter().any(|list| list.has(word)));
        kept.cloned().collect()
    };
    if let Some(start) = rule.card_number.0.iter().find_map(ends_with) {
        let mut rest = without(&all[..start], &[&rule.name_filler]);
        rest.retain(|word| word != "cc");
        return Some(if rest.is_empty() || rule.card_pay.any(&rest) {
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
    for (kind, phrase) in rule.name_whole.every() {
        if forms.contains(&phrase.concat()) {
            return Some(Verdict::Strong(kind));
        }
    }
    for (kind, phrase) in rule.weak.every().chain(rule.name_weak.every()) {
        if phrase.concat() == rest {
            return Some(Verdict::Weak(kind));
        }
    }
    rule.bare_code.has(&rest).then_some(Verdict::BareCode)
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
        for (key, wanted) in [("yes", true), ("no", false)] {
            for text in cases["words"]["nameless"][key].as_array().unwrap() {
                let text = text.as_str().unwrap();
                assert_eq!(is_nameless(text), wanted, "{text}");
            }
        }
    }

    /// A line with nothing around it is read more strictly, and a form Biorouter draws more so, by
    /// the same two halves. What the catalog's list adds to that is `a2ui/secret_words.rs`.
    #[test]
    fn every_form_label_in_the_shared_table_is_judged_as_written() {
        let cases = cases();
        let rows = |key: &str| cases["words"]["form"][key].as_array().unwrap().clone();
        assert!(rows("ordinary").len() > 20 && rows("protected").len() > 20);
        for (key, wanted) in [
            ("ordinary", false),
            ("drawnOnly", false),
            ("protected", true),
        ] {
            for label in rows(key) {
                let label = label.as_str().unwrap();
                assert_eq!(form_asks_for_secret(label), wanted, "{label}");
                if key != "drawnOnly" {
                    assert_eq!(drawn_asks_for_secret(label), wanted, "{label}");
                }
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
