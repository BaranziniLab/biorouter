//! What kind of form a box stands in, and what the box asks for there. The Rust twin of `formOf`
//! and `asks` in `ui/desktop/src/browser/agent/protectedWords.ts`; `cases.json` holds both to it.
//!
//! Words alone do not settle a box called "Kodo" or "MFA". In a form that signs a person in, checks
//! a code or takes a payment, every box is protected unless it is plainly something else. Every
//! other form holds data, and a box of it is protected only when its own name asks for a secret.
//! Biorouter Copilot also leaves a box to its own name beside the password box that a desktop app
//! reports ([`is_ordinary`]).
use super::{
    description, find, folded, identifier_words, is_reveal, label, plain, sentences, split, tokens,
    Kind, Phrase, Phrases, Set, Table, Verdict, RULE,
};
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

/// One box a person types into, by what the window says about it.
#[derive(Clone, Debug, Default)]
pub struct FormBox {
    /// Every name a person reads for it, best first.
    pub labels: Vec<String>,
    /// It hides what is typed in it, now or earlier.
    pub password: bool,
    /// It is marked as part of a card.
    pub card: bool,
    /// Its type says that it holds a user name or an email address.
    pub who: bool,
    /// Its type says that it holds something else: a search, a number.
    pub other: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FormFacts {
    pub boxes: Vec<FormBox>,
    pub buttons: Vec<String>,
    /// Headings, and the name of the window or dialog.
    pub headings: Vec<String>,
    /// The lines right above the form.
    pub above: String,
    /// The sentences of the form, without the labels of its boxes.
    pub text: String,
    /// It is a whole window, where nothing says which boxes belong together: many boxes, or a
    /// **Save** that keeps a document, do not make a sign-in form of one password box and the box
    /// beside it.
    pub window: bool,
}

/// The three forms where every box is protected unless it is plainly something else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKind {
    /// It signs a person in or up, or changes a password.
    Account,
    /// It checks a one time code.
    Verify,
    /// It takes a payment.
    Payment,
}

impl FormKind {
    /// What a box of it holds when nothing says so.
    pub fn holds(self) -> Kind {
        match self {
            Self::Account => Kind::Password,
            Self::Verify => Kind::Code,
            Self::Payment => Kind::Card,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormVerdict {
    /// `None` for a data form.
    pub kind: Option<FormKind>,
    /// It has something of an account, so "PW" and "MFA" are not measurements.
    pub signs: bool,
    /// It says that a code was sent, or its button checks one: "Code" is that code.
    pub sent: bool,
    /// It takes a payment, however many other questions it has.
    pub pays: bool,
    /// It has a box for the number or the code of a card.
    pub card: bool,
}

/// A box, with everything else the window says about it.
#[derive(Clone, Debug, Default)]
pub struct AskedBox {
    pub form: FormBox,
    /// The line under or beside it.
    pub description: String,
    /// A postal code, which is a "PIN code" in some countries.
    pub postal: bool,
    /// It takes several lines: never a password, a code or a card number without a label.
    pub lines: bool,
    /// It is chosen from a list: only the expiry of a card.
    pub picked: bool,
}

/// Why a box is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// Its words.
    Says,
    /// The expiry, the code or the holder of the card asked for beside it.
    BesideCard,
    /// The kind of form it stands in.
    Form(FormKind),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lists {
    needs_sign: Table<Phrases>,
    repeats: Phrases,
    expiry: Phrases,
    pay_now: Phrases,
    pay_amount: Phrases,
    order: Phrases,
    amount: Phrases,
    owed: Phrases,
    card_said: Phrases,
    pay_title: Phrases,
    card_expiry: Phrases,
    card_holder: Phrases,
    card_code: Phrases,
    proves: Phrases,
    card_rest: Phrases,
    card_rest_whole: Phrases,
    card_number_whole: Phrases,
    card_box: Phrases,
    card_ward: Set,
    identity: Phrases,
    sign_in: Phrases,
    sign_up: Phrases,
    sign_in_after: Set,
    sign_in_id: Phrases,
    registration: Set,
    articles: Set,
    account_thing: Set,
    saves: Set,
    signature: Set,
    signs_on: Set,
    set_password: Phrases,
    sets_pin: Set,
    verifying: Phrases,
    verify_whole: Phrases,
    verify_tail: Set,
    code_ask: Set,
    code_from: Set,
    code_from_with: Set,
    check_yours: Phrases,
    tells_note: Set,
    rules_to: Set,
    rules_rest: Set,
    purpose: Set,
    name_links: Set,
    delivered_apart: Phrases,
    neutral: Set,
    place: Set,
    elsewhere: Set,
    elsewhere_with: Set,
    elsewhere_not: Set,
    box_other: Set,
}

static LISTS: LazyLock<Lists> = LazyLock::new(|| {
    serde_json::from_str(include_str!("words.json")).expect("words.json is valid")
});

/// Whether this name is an abbreviation a clinic uses for something else too: "PWd" is a wall of
/// the heart, "CVC" a line and "MFA" a scan. Only the form around a box says which.
pub fn needs_sign(text: &str) -> bool {
    Kind::ALL
        .into_iter()
        .any(|kind| RULE.whole(text, LISTS.needs_sign.of(kind)))
}

/// Whether the name settles by itself what a box holds, in any form.
pub fn is_settled(text: &str) -> bool {
    let asks = label(text).and_then(Verdict::asks).is_some();
    asks && !needs_sign(text) || !asks && is_elsewhere(text)
}

/// Whether a box has a name, and the name asks for none of these things: "Service name", "Password
/// policy", "Project code", "Type". A text that names nothing ("*", "Type here", "Again") does not,
/// and neither does one that only the form around the box can settle: "PW", "Code", "Enter the code
/// for your account".
pub fn is_ordinary(text: &str) -> bool {
    // Some apps hand a box the name it has in the program: `txtPassword`.
    let in_program = !text.trim().contains(char::is_whitespace);
    let asks = !matches!(label(text), None | Some(Verdict::Topic))
        || in_program && super::protected_identifier(text).is_some();
    let nothing = is_quiet(text) && !names_thing(text) || super::is_nameless(text);
    !(asks || nothing || is_repeat(text) || is_the_code(text) || needs_sign(text))
}

/// Whether a text that says little is still a name: "Account", "Type", "App", "Number 2". "Enter
/// the number" and "Type here" only tell a person what to do, and "Number from the app" where to
/// look.
fn names_thing(text: &str) -> bool {
    let all = tokens(text);
    // "Type" is read as a kind of thing only at the end of a name ([`super::folded`]).
    let after_name = tokens(&format!("value {text}"));
    let mut said = all.iter().skip_while(|word| RULE.tells_note.has(word));
    let told = said.next().is_some_and(|word| RULE.ask.has(word)) && said.next().is_some();
    let elsewhere = all.iter().any(|word| word == "from") && LISTS.code_from.any(&all);
    let thing = |word: &String| !RULE.empty_word(word) && word.chars().any(|c| c != 'x');
    LISTS.account_thing.any(&all)
        || after_name.iter().any(|word| word == "type")
        || matches!(all.as_slice(), [one] if one == "input" || one == "to")
        || !told && !elsewhere && all.iter().any(thing)
}

/// It only says that it is the same thing again: "Confirm", "Please re-type", "Verify".
fn is_repeat(text: &str) -> bool {
    let mut all = tokens(text);
    all.retain(|word| !RULE.tells_note.has(word));
    let verify = is_neutral(text) && !LISTS.account_thing.any(&all);
    RULE.whole(&all.join(" "), &LISTS.repeats) || verify && all.iter().any(|word| word == "verify")
}

/// It may be the code that was sent: "Code", "E-mail code", "Code via email (6 digits)", "Date and
/// recovery code". In "Project code" and "Code page" the word beside "code" says that it is not.
fn is_the_code(text: &str) -> bool {
    let is_code = |word: &String| RULE.bare_code.has(word);
    let all = tokens(text);
    let mut known = RULE.weak.of(Kind::Code).0.iter();
    if known.any(|phrase| phrase.iter().any(is_code) && find(&all, phrase, 0).is_some()) {
        return true;
    }
    // What stands behind a mark is a note, as in "Code - check your email".
    let text = folded(text);
    let mut parts = super::parts(&text)
        .into_iter()
        .map(|(_, part)| tokens(part));
    let all = parts.find(|part| !part.is_empty()).unwrap_or_default();
    // The "type" of "Code type" and "Type of code" is a kind of thing.
    let small =
        |word: &String| word != "type" && (RULE.empty_word(word) || LISTS.code_ask.has(word));
    // "Code group 1 of 4", but not "Code block".
    let numbered = all.iter().any(|word| super::is_number(word));
    let note = |word: &String| {
        small(word)
            || RULE.not.has(word)
            || numbered && LISTS.place.has(word)
            || LISTS.name_links.has(word)
            || LISTS.code_from_with.has(word)
            || LISTS.purpose.has(word)
            || RULE.asked_after.has(word)
            || RULE.note_rest.has(word)
    };
    let Some(i) = all.iter().position(is_code) else {
        return false;
    };
    // "Code reçu" is how "Code reçu par SMS" begins.
    let mut known = RULE.strong.of(Kind::Code).0.iter();
    let begun = known.any(|phrase| phrase.starts_with(&all[i..]));
    let before = all[..i].iter().rev().find(|word| !small(word));
    before.is_none_or(|word| LISTS.code_from.has(word))
        // Other languages put what kind of code it is after the word: "Código recebido".
        && (all[i] != "code" || begun || all.get(i + 1).is_none_or(note))
}

/// The first line of a label without what it says in brackets.
fn first_line(text: &str) -> Phrase {
    static ASIDE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[(\[（].*?[)\]）]").expect("a pattern"));
    let line = text.split('\n').next().unwrap_or_default();
    tokens(&ASIDE.replace_all(line, " "))
}

/// It names a secret, so an email or a phone in it is only where that comes from: "Email PIN",
/// "Code from your email". Not "Email (we send a code)" or "Email to reset the password", which
/// name an email and say what it is for.
fn names_secret(text: &str) -> bool {
    // "Password recovery email" names an email: the last word of a name is the thing.
    static THING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:.* )?(?:e ?mail(?: address)?|user ?name)$").expect("a pattern")
    });
    let all = first_line(text);
    let end = all.iter().skip(1).position(|word| LISTS.purpose.has(word));
    let head = &all[..end.map_or(all.len(), |end| end + 1)];
    let said = head.join(" ");
    let links =
        |word: &String| word != "e" && (RULE.filler.has(word) || LISTS.name_links.has(word));
    if THING.is_match(&said) && !head[..head.len() - 1].iter().any(links) {
        return false;
    }
    label(&said).is_some()
        || head.iter().enumerate().any(|(i, word)| {
            word != "security" && (LISTS.elsewhere_not.has(word) || RULE.asked.has(word))
                || RULE.bare_code.has(word) && !RULE.other_code(head, i)
        })
}

/// It speaks of a user name or an email address, be it in "Email PIN".
fn mentions_who(text: &str) -> bool {
    static WORDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:user ?name\b|e-?mail)").expect("a pattern"));
    RULE.whole(text, &LISTS.identity) || WORDS.is_match(text)
}

/// The name is a user name or an email address.
pub fn is_identity(text: &str) -> bool {
    RULE.whole(text, &LISTS.identity) || mentions_who(text) && !names_secret(text)
}

/// It only says what to choose: "Min. 12 chars", "Leave blank to keep current".
pub(super) fn is_rules(text: &str) -> bool {
    let all = tokens(text);
    let rule = |word: &String| LISTS.rules_to.has(word) || super::is_number(word);
    all.len() > 1
        && rule(&all[0])
        && all[1..]
            .iter()
            .all(|word| rule(word) || LISTS.rules_rest.has(word))
}

fn is_neutral(text: &str) -> bool {
    let all = RULE.meaning(&tokens(text));
    all.iter().all(|word| LISTS.neutral.has(word))
}

/// It says nothing of its own: "", "Enter the code", "123456", "Digits group 1 of 4".
fn is_quiet(text: &str) -> bool {
    if is_neutral(text)
        || is_rules(text)
        || !text
            .chars()
            .any(|c| c.is_alphabetic() && !matches!(c, 'x' | 'X'))
    {
        return true;
    }
    let all = tokens(text);
    let place = |word: &String| LISTS.place.has(word) || LISTS.neutral.has(word);
    all.iter().any(|word| super::is_number(word)) && RULE.meaning(&all).iter().all(place)
}

fn is_card_number(text: &str) -> bool {
    static DIGITS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*[0-9x•*]{4}(?:[\s-]?[0-9x•*]{4}){3}\s*$").expect("a pattern")
    });
    RULE.whole(text, &LISTS.card_number_whole)
        || RULE.whole(text, &LISTS.card_box)
        || DIGITS.is_match(text)
}

/// The expiry, the code or the holder of a card; in a payment form also "Month" and "Code".
fn is_card_rest(text: &str, pays: bool) -> bool {
    let list = &LISTS.card_rest;
    RULE.whole(text, list)
        || pays
            && (RULE.whole(text, &LISTS.card_rest_whole)
                || list.within(&tokens(text))
                || list.within(&identifier_words(text)))
}

/// It is plainly something else: a name, an address, a phone number, an amount, a date.
fn is_elsewhere(text: &str) -> bool {
    let lists = &*LISTS;
    if is_identity(text)
        || RULE.whole(text, &lists.expiry)
        // "Phone number to receive a verification code", not "Code sent to your phone number".
        || RULE.contact.within(&tokens(text)) && !names_secret(text)
    {
        return true;
    }
    let all = RULE.meaning(&first_line(text));
    let not = |word: &String| lists.elsewhere_not.has(word) || RULE.asked.has(word);
    // "Recovery code for this month" and "Date and recovery code" ask for the code.
    let mut weak = RULE.weak.every();
    let code = weak.any(|(_, phrase)| {
        let phrase = RULE.meaning(phrase);
        find(&all, &phrase, 0).is_some()
    });
    if code || label(text).is_some() || all.iter().any(not) {
        return false;
    }
    let sure = |word: &String| RULE.code_other.has(word) || lists.box_other.has(word);
    let words = |word: &String| sure(word) || lists.elsewhere.has(word);
    all.iter().any(sure)
        || all.iter().any(words)
            && all
                .iter()
                .all(|word| words(word) || lists.elsewhere_with.has(word))
}

/// A heading or button that begins with one of `list`: "Log in to the study", never "Login audit".
/// `opens` is handed what stands after the phrase, and the phrase.
fn begins(text: &str, list: &Phrases, opens: impl Fn(&[String], &Phrase) -> bool) -> bool {
    let said = tokens(text);
    let mut list = list.0.iter();
    list.any(|phrase| said.starts_with(phrase) && opens(&said[phrase.len()..], phrase))
}

/// What stands after the articles is an account, or nothing: "a new account", never "a sample".
fn of_account(after: &[String], _: &Phrase) -> bool {
    let small = |word: &&String| LISTS.articles.has(word) || LISTS.sign_in_after.has(word);
    let mut after = after.iter().skip_while(small);
    after
        .next()
        .is_none_or(|word| LISTS.account_thing.has(word))
}

fn any_after(after: &[String], _: &Phrase) -> bool {
    let mut after = after.iter();
    after
        .next()
        .is_none_or(|word| LISTS.sign_in_after.has(word))
}

/// "Reset password", "Change PIN", "Your new PIN", "Set pin code". A PIN is one in capitals or with
/// "code" after it, and any word that sets one will do, wherever it stands. A pin that is neither is
/// in a bone or on a map.
fn sets_secret(text: &str) -> bool {
    let (written, all) = (split(&folded(text)), tokens(text));
    let capitals = |i: usize| matches!(written.get(i).map(String::as_str), Some("PIN" | "PINs"));
    let code = |i: usize| all[i] == "pin" && all.get(i + 1).is_some_and(|word| word == "code");
    LISTS.sets_pin.any(&all) && (0..all.len()).any(|i| capitals(i) || code(i))
        || begins(text, &LISTS.set_password, |after, phrase| {
            let pin = phrase.iter().position(|word| word == "pin");
            any_after(after, phrase)
                && (pin.is_none_or(capitals) || phrase.iter().any(|word| word == "code"))
        })
}

/// "Log in to the study", "Create an account for the study"; not "Sign in for your visit".
fn to_enter(after: &[String], phrase: &Phrase) -> bool {
    let account = phrase.len() > 1 && LISTS.account_thing.any(phrase);
    of_account(after, phrase)
        || any_after(after, phrase)
            && !LISTS.articles.has(&after[0])
            && (after[0] != "for" || account)
}

/// "Register a sample", "Sample registration": what it takes in is no person.
fn registers_other(text: &str) -> bool {
    let lists = &*LISTS;
    let said = tokens(text);
    let other = |word: &String| !lists.articles.has(word) && !lists.account_thing.has(word);
    let noun = said.iter().position(|word| lists.registration.has(word));
    noun.is_some_and(|i| i > 0 && other(&said[i - 1]))
        || begins(text, &lists.sign_up, |after, phrase| {
            !of_account(after, phrase)
                && (LISTS.articles.has(&after[0]) || !LISTS.sign_in_after.has(&after[0]))
        })
}

/// The record is signed, not the person signed in: "Password to sign this form".
fn is_signature(text: &str) -> bool {
    let said = tokens(text);
    said.iter().enumerate().any(|(i, word)| {
        let next = said.get(i + 1);
        LISTS.signature.has(word)
            || word == "sign" && next.is_none_or(|next| !LISTS.signs_on.has(next))
    })
}

/// The sentence is one of these requests and nothing more: "Verify your email address to continue".
fn requests(all: &[String], list: &Phrases) -> bool {
    let start = all.iter().position(|word| !LISTS.tells_note.has(word));
    let said = &all[start.unwrap_or(all.len())..];
    list.0.iter().any(|phrase| {
        said.starts_with(phrase)
            && said[phrase.len()..]
                .iter()
                .all(|word| LISTS.verify_tail.has(word) || RULE.empty_word(word))
    })
}

/// How much of the code a sentence asks for it says.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    /// Nothing more than that: "Enter the 6-digit code to continue", "Use a backup code".
    Alone,
    /// Where a person reads it, on something of theirs: "Enter the code shown on your phone".
    Read,
}

/// The sentence asks for a code. "Enter the code of the ward" and "Enter the code shown on the kit"
/// ask for another one.
fn requests_code(all: &[String]) -> Option<Request> {
    let lists = &*LISTS;
    let start = all.iter().position(|word| !lists.tells_note.has(word))?;
    if !lists.code_ask.has(&all[start]) {
        return None;
    }
    let mut i = start + 1;
    while i < all.len()
        && (RULE.empty_word(&all[i])
            || all[i] == "one" && all.get(i + 1).is_some_and(|next| next == "of"))
    {
        i += 1;
    }
    let names = RULE.weak.of(Kind::Code).0.iter();
    let names = names.filter(|phrase| all[i..].starts_with(phrase));
    let long = names.map(|phrase| phrase.len()).max().unwrap_or_default();
    // "Enter the codes" is about a codebook.
    if long == 0
        && all
            .get(i)
            .is_none_or(|word| !RULE.bare_code.has(word) || word == "codes")
    {
        return None;
    }
    let rest = &all[i + long.max(1)..];
    let ends = |word: &String| lists.verify_tail.has(word) || RULE.empty_word(word);
    let from = rest.iter().position(|word| lists.code_from.has(word));
    if from.is_some_and(|from| {
        let with = |word: &String| lists.code_from_with.has(word) || RULE.empty_word(word);
        let after = |word: &String| lists.code_from.has(word) || ends(word);
        from > 0 && rest[..from].iter().all(with) && rest[from + 1..].iter().all(after)
    }) {
        return Some(Request::Read);
    }
    // "Use the code", "Enter a code" and "Enter the 3-digit code" are said of any code.
    let few = |word: &String| matches!(word.as_str(), "a" | "an" | "0" | "1" | "2" | "3");
    let any = all[start] == "use" && long < 2 || long == 0 && all[start + 1..i].iter().any(few);
    (!any && rest.iter().all(ends)).then_some(Request::Alone)
}

/// The text around a box says that a code was sent, or where one is shown.
fn code_was_sent(text: &str) -> bool {
    let all = sentences(text);
    // "Enter the 6 digits we sent" has no word for code.
    let code = |i: Option<usize>| {
        i.and_then(|i| all.get(i)).is_some_and(|sentence| {
            RULE.code_at(sentence).is_some()
                || sentence
                    .iter()
                    .any(|word| word == "digit" || word == "digits")
        })
    };
    all.iter().enumerate().any(|(i, sentence)| {
        let yours = &LISTS.check_yours;
        RULE.strong_in(sentence, false).hit == Some(Kind::Code)
            || requests_code(sentence) == Some(Request::Read)
            || RULE.code_at(sentence).is_some()
                && (RULE.arrives(sentence) || yours.within(sentence))
            || code(Some(i)) && RULE.delivered.within(sentence)
            // "Check your phone is charged" is no message, "Check your phone" beside a code is one.
            || (LISTS.delivered_apart.within(sentence) || requests(sentence, yours))
                && (code(i.checked_sub(1)) || code(Some(i + 1)))
    })
}

/// The text asks a person to show who they are.
fn verifies(text: &str) -> bool {
    sentences(text).iter().any(|all| {
        requests_code(all).is_some()
            || requests(all, &LISTS.verify_whole)
            || LISTS.verifying.0.iter().any(|phrase| {
                // "Do you use an authenticator app?", "No two-factor authentication is needed."
                find(all, phrase, 0)
                    .is_some_and(|i| i == 0 || !RULE.is_question(all) && !RULE.not.any(&all[..i]))
            })
    })
}

/// "Donate $20", "Place order (12 €)".
fn is_priced(text: &str) -> bool {
    static PRICE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[$€£¥₹₩₺₽]\s?[0-9]|[0-9]\s?[$€£¥₹₩₺₽]").expect("a pattern"));
    PRICE.is_match(text)
}

/// What kind of form it is, by its boxes, its buttons and the words around them.
pub fn form_of(facts: &FormFacts) -> FormVerdict {
    let (rule, lists) = (&*RULE, &*LISTS);
    let (buttons, headings) = (&facts.buttons, &facts.headings);
    let typed: Vec<&FormBox> = facts.boxes.iter().filter(|form| !form.other).collect();
    let quiet = |form: &FormBox| form.labels.iter().all(|said| is_quiet(said));
    // Boxes without a name of their own, one after the other, are parts of one question.
    let questions = typed
        .iter()
        .enumerate()
        .filter(|(i, form)| *i == 0 || !quiet(form))
        .count();
    let verdicts: Vec<Vec<Verdict>> = typed
        .iter()
        .map(|form| form.labels.iter().filter_map(|said| label(said)).collect())
        .collect();
    let any_label =
        |test: &dyn Fn(&str) -> bool| typed.iter().any(|form| form.labels.iter().any(|s| test(s)));
    let has_label = |list: &Phrases| any_label(&|said| rule.whole(said, list));
    let asks_card = |wanted: Verdict| verdicts.iter().any(|all| all.contains(&wanted));
    // Questions of a study: neither a secret nor one of the things every form asks for.
    let unknown = typed.iter().zip(&verdicts).filter(|(form, verdicts)| {
        let known = form.password || form.card || form.who || quiet(form);
        !known
            && verdicts.iter().all(|it| *it == Verdict::Topic)
            && !form
                .labels
                .iter()
                .any(|said| is_elsewhere(said) || is_card_number(said))
    });
    let unknown = unknown.count();
    let few = unknown <= 3;
    let pressed = |list: &Phrases| buttons.iter().any(|said| rule.whole(said, list));
    let first = |said: &String| tokens(said).first().cloned().unwrap_or_default();
    let keeps = buttons.iter().any(|said| lists.saves.has(&first(said)));
    let around = [headings.join("\n").as_str(), &facts.above, &facts.text].join("\n");

    // A masked box is a password unless its name asks for something else, as "Maiden name" does.
    let (mut named, mut unnamed) = (0, 0);
    for (form, verdicts) in typed
        .iter()
        .zip(&verdicts)
        .filter(|(form, _)| form.password)
    {
        let other = |said: &String| {
            let words = |word: &String| {
                rule.code_other.has(word) || lists.box_other.has(word) || lists.elsewhere.has(word)
            };
            tokens(said).iter().any(words)
        };
        if quiet(form)
            || form.labels.iter().any(|said| mentions_who(said))
            || verdicts.iter().any(|it| it.asks().is_some())
        {
            named += 1;
        } else if !form.labels.iter().any(other) {
            unnamed += 1;
        }
    }
    let secrets = named + unnamed;
    // "Login" on a password box is what it signs in to, not who.
    let someone = typed.iter().any(|form| {
        !form.password && (form.who || form.labels.iter().any(|said| is_identity(said)))
    });
    let sets = buttons.iter().chain(headings).any(|said| sets_secret(said));
    let other = secrets == 0 && headings.iter().any(|said| registers_other(said));
    let presses = pressed(&lists.sign_in) || !other && pressed(&lists.sign_up);
    let opens = headings.iter().any(|said| {
        begins(said, &lists.sign_in, to_enter)
            // "Register" alone, over a Save button, is a register of samples.
            || begins(said, &lists.sign_up, of_account)
                && !(keeps && named == 0 && rule.whole(said, &lists.sign_up))
    });
    let acts = presses || sets || typed.len() <= 12 && opens;
    let masked = typed.iter().filter(|form| form.password);
    let signs = !presses
        && !sets
        && masked
            .flat_map(|form| &form.labels)
            .chain(buttons)
            .chain([&around])
            .any(|said| is_signature(said));
    let kept = |said: &String| facts.window && lists.saves.has(&first(said));
    let sends = buttons.iter().any(|said| !(is_reveal(said) || kept(said)));
    // However many questions it asks: a password box with a user name, another one, or an action.
    let together = !facts.window || typed.len() <= 12 && !keeps;
    let signs_in =
        named > 0 && !signs && (presses || sets || (someone || secrets > 1 || opens) && together);
    // One password box is enough in a short form that sends it, unless it signs the record.
    let password = secrets > 0
        && (someone || acts || secrets > 1 || sends)
        && if signs {
            unknown <= 1 && !keeps
        } else {
            named > 0 || acts || !keeps
        };
    let account = signs_in
        || few
            && (password
                || someone && acts
                || sets && questions <= 4
                // "Customer number", beside a Log on button.
                || pressed(&lists.sign_in) && (questions == 1 || has_label(&lists.sign_in_id))
                // "Enter your user name and password to sign."
                || someone
                    && questions <= 3
                    && sentences(&around).iter().any(|all| {
                        rule.ask.any(&all[..all.len().min(2)])
                            && rule.strong_in(all, false).hit == Some(Kind::Password)
                    }));

    let was_sent = code_was_sent(&around);
    let sent = questions <= 3 && pressed(&lists.proves) || was_sent;
    let verify = questions <= 3 && typed.len() <= 12 && (was_sent || verifies(&around));

    let number = typed.iter().any(|form| form.card) || asks_card(Verdict::Strong(Kind::Card));
    let code = asks_card(Verdict::Weak(Kind::Card));
    let security = has_label(&lists.card_code);
    // The holder of an insurance card pays nothing.
    let labels = typed.iter().flat_map(|form| &form.labels);
    let studied = labels
        .clone()
        .chain([&around])
        .any(|said| rule.card_study.any(&tokens(said)));
    let valid = !studied && has_label(&lists.card_expiry);
    let holder = !studied && has_label(&lists.card_holder);
    let expires = valid || has_label(&lists.expiry);
    // "Pay", "Pay $20", never "Pay grade".
    let starts = |list: &Phrases| {
        buttons.iter().any(|said| {
            let all = tokens(said);
            list.0.iter().any(|phrase| {
                all.starts_with(phrase)
                    && all[phrase.len()..].iter().all(|word| rule.empty_word(word))
            })
        })
    };
    let pays = starts(&lists.pay_now);
    let gives = starts(&lists.pay_amount);
    let mut said = headings.iter().chain([&facts.above]).chain(buttons);
    let card = said.any(|said| lists.card_said.within(&tokens(said)))
        || headings
            .iter()
            .any(|said| rule.whole(said, &lists.pay_title))
        || !studied && has_label(&lists.card_box);
    // A ward orders tests and checks out samples: these buttons pay only beside money or a card.
    let buys = starts(&lists.order) || gives;
    let costs =
        card || lists.owed.within(&tokens(&around)) || buttons.iter().any(|said| is_priced(said));
    let only_card = typed.iter().all(|form| {
        form.labels
            .iter()
            .any(|said| is_card_number(said) || is_card_rest(said, true) || needs_sign(said))
    });
    // "CVC" and an expiry date are also about a catheter and its box. The expiry of a card is
    // written "MM / YY", and every other box of its form is known.
    static SHORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[^\p{L}])mm\P{L}{0,3}yy(?:$|[^\p{L}\p{N}])").expect("a pattern")
    });
    let mut near = labels.clone().chain(headings).chain([&facts.above]);
    let ward = near.any(|said| lists.card_ward.any(&tokens(said)));
    let short = labels.clone().any(|said| SHORT.is_match(said));
    let priced = buys || is_priced(&around) || buttons.iter().any(|said| is_priced(said));
    let checked = code && expires && (priced || !ward && (short || only_card || unknown == 0));
    let parts = [number, code || security, expires, holder];
    let parts = parts.into_iter().filter(|part| *part).count();
    let payment = number
        || pays
        || security
        || valid
        || checked
        || code && card
        || expires && (card || holder)
        || buys && costs
        || gives && has_label(&lists.amount);
    let paid = pays && parts > 0
        || parts > 1 && (number || security || card || checked) && typed.len() <= 12 && !keeps;
    let mail = ["mail", "courriel", "correo"];
    let name = typed.iter().any(|form| {
        form.labels.iter().any(|said| is_identity(said))
            && !form
                .labels
                .iter()
                .any(|said| mail.iter().any(|word| plain(said).contains(word)))
    });
    let kind = [
        (paid || few && payment, FormKind::Payment),
        (account, FormKind::Account),
        (few && verify, FormKind::Verify),
    ]
    .into_iter()
    .find_map(|(is, kind)| is.then_some(kind));
    FormVerdict {
        kind,
        signs: kind == Some(FormKind::Account)
            || few && (acts || secrets > 0 && !signs || name || sent || verify),
        sent,
        pays: payment,
        card: number || payment && (code || any_label(&is_card_number)),
    }
}

/// What a box asks for, or `None`: by its own words, then by the kind of form it stands in.
pub fn asks(asked: &AskedBox, form: &FormVerdict) -> Option<(Kind, By)> {
    let labels = &asked.form.labels;
    let beside_card = Some((Kind::Card, By::BesideCard));
    if asked.picked {
        let rest = labels.iter().any(|said| is_card_rest(said, true));
        return beside_card.filter(|_| rest && form.card);
    }
    let verdicts: Vec<Option<Verdict>> = labels.iter().map(|said| label(said)).collect();
    let strong = verdicts.iter().flatten().find_map(|verdict| match verdict {
        Verdict::Strong(kind) => Some(*kind),
        _ => None,
    });
    if let Some(kind) = strong.or_else(|| description(&asked.description)) {
        return Some((kind, By::Says));
    }
    let weak = labels.iter().zip(&verdicts).find_map(|(said, verdict)| {
        let kind = verdict.and_then(Verdict::asks)?;
        // "PWd" is a wall of the heart, "CVC" a line and "MFA" a scan until the form says more.
        let sign = if kind == Kind::Card {
            form.pays
        } else {
            form.signs
        };
        (sign || !needs_sign(said)).then_some(kind)
    });
    if let Some(kind) = weak.filter(|_| !asked.postal) {
        return Some((kind, By::Says));
    }
    if form.sent && verdicts.contains(&Some(Verdict::BareCode)) {
        return Some((Kind::Code, By::Says));
    }
    let number = form.pays && labels.iter().any(|said| is_card_number(said));
    let pays = form.kind == Some(FormKind::Payment);
    if number || form.card && labels.iter().any(|said| is_card_rest(said, pays)) {
        return beside_card;
    }
    // "PWd" stays the wall of a heart in the form of a payment.
    let short = pays && labels.iter().any(|said| needs_sign(said));
    if asked.form.other || asked.form.who || asked.lines || short {
        return None;
    }
    let plainly = labels
        .iter()
        .find(|said| !is_quiet(said))
        .is_some_and(|said| is_elsewhere(said));
    let kind = form.kind.filter(|_| !plainly)?;
    Some((kind.holds(), By::Form(kind)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn boxed(labels: Vec<String>) -> FormBox {
        let who = labels.iter().any(|said| is_identity(said));
        FormBox {
            labels,
            who,
            ..FormBox::default()
        }
    }

    fn text(row: &Value, key: &str) -> String {
        row[key].as_str().unwrap_or_default().to_owned()
    }

    fn texts(value: &Value) -> Vec<String> {
        let list = value.as_array().into_iter().flatten();
        list.map(|said| said.as_str().unwrap().to_owned()).collect()
    }

    /// The same rows as the page rule, so the two cannot drift.
    #[test]
    fn every_form_in_the_shared_table_is_judged_as_written() {
        let cases: Value = serde_json::from_str(include_str!("cases.json")).unwrap();
        let rows = cases["forms"].as_array().unwrap();
        assert!(rows.len() > 30);
        for row in rows {
            let boxes = row["boxes"].as_array().unwrap().iter().map(|one| FormBox {
                password: one["password"] == true,
                ..boxed(texts(&one["labels"]))
            });
            let facts = FormFacts {
                boxes: boxes.collect(),
                buttons: texts(&row["buttons"]),
                headings: texts(&row["headings"]),
                above: text(row, "above"),
                text: text(row, "text"),
                window: false,
            };
            let form = form_of(&facts);
            let kind = form.kind.map(|kind| match kind {
                FormKind::Account => "account",
                FormKind::Verify => "verify",
                FormKind::Payment => "payment",
            });
            assert_eq!(kind, row["form"].as_str(), "{row}");
            let target = row["target"].as_u64().unwrap() as usize;
            let asked = AskedBox {
                form: facts.boxes[target].clone(),
                description: text(row, "description"),
                lines: row["lines"] == true,
                ..AskedBox::default()
            };
            let kind = asks(&asked, &form).map(|(kind, _)| match kind {
                Kind::Password => "password",
                Kind::Code => "code",
                Kind::Card => "card",
                Kind::Key => "key",
            });
            assert_eq!(kind, row["kind"].as_str(), "{row}");
        }
    }

    /// What Biorouter Copilot asks of a name beside a password box that the app reports as one.
    #[test]
    fn a_name_is_ordinary_only_when_it_says_so_by_itself() {
        for ordinary in [
            "FixtureInput",
            "Server",
            "Server:",
            "Database",
            "Port",
            "Quality",
            "Password policy",
            "Pin site infection",
            "User name",
            "Network name",
            "Service name",
            "Account",
            "Account:",
            "Account number",
            "User account",
            "Verify your account",
            "txtServer",
            // Short names, which only an order around them makes less than a name.
            "Type",
            "Type:",
            "Type (required)",
            "Field type",
            "Input",
            "App",
            "Number",
            "Number 2",
            "Number of digits",
            "Group 1",
            "From",
            "To",
            // Another code than the one that was sent.
            "ICD code",
            "Country code",
            "Project code",
            "Enter the project code",
            "Code page",
            "Code name",
            "Code type",
            "Type of code",
            "Code block",
            // It is that one, under a name the rule does not know. The docs say so.
            "Duo code",
        ] {
            assert!(is_ordinary(ordinary), "{ordinary}");
        }
        for not in [
            // It asks for one of these things.
            "Password",
            "New password",
            "Employee PIN",
            "Verification code",
            "Card number",
            "API key",
            "Hugging Face token",
            "txtPassword",
            "user_password",
            // Only the form says which code or measure it is.
            "Code",
            "Account code",
            "Login code",
            "Code 1",
            "Code group 1 of 4",
            "6-digit code",
            "PW",
            "CVC",
            "MFA",
            // It says nothing.
            "",
            "*",
            "(required)",
            "Required field",
            "At least 8 characters",
            "You can find it on your profile page.",
            "Enter the code",
            "Enter the code for your account",
            "Code from the app",
            "Code for your account",
            "Enter the code to continue",
            "Use the code",
            "Code via email",
            "Code (see email)",
            "Code see email",
            "Code if asked",
            "Code generated by the app",
            "Code at login",
            "Code reçu",
            "Code without spaces",
            "Code - check your email",
            "E-mail code",
            "Recovery code for this month",
            "Date and recovery code",
            // Something else, which reads like the code that was sent. The docs say so.
            "Code for the project",
            "Code of conduct",
            "Enter the number",
            "Number from the app",
            "Type here",
            "Please type",
            "123456",
            "XXXX-XXXX",
            // It is the same thing again, or the one before.
            "Again",
            "Confirmation",
            "Please re-type",
            "Re-type new",
            "Verify",
            "New one (required)",
            "Old",
        ] {
            assert!(!is_ordinary(not), "{not}");
        }
    }

    /// A label with a word for a code that one of the shared tables protects.
    #[test]
    fn no_name_of_a_protected_code_is_ordinary() {
        let corpus: Value = serde_json::from_str(include_str!("corpus.json")).unwrap();
        let cases: Value = serde_json::from_str(include_str!("cases.json")).unwrap();
        let pages = corpus["secrets"].as_array().unwrap().iter();
        let forms = cases["forms"].as_array().unwrap().iter();
        let forms = forms.filter(|row| !row["kind"].is_null()).map(|row| {
            let target = row["target"].as_u64().unwrap() as usize;
            texts(&row["boxes"][target]["labels"])
        });
        let mut labels: Vec<String> = pages
            .map(|page| texts(&page["labels"]))
            .chain(forms)
            .flatten()
            .collect();
        labels.retain(|said| RULE.bare_code.any(&tokens(said)));
        assert!(labels.len() > 50, "{}", labels.len());
        labels.retain(|said| is_ordinary(said));
        assert_eq!(labels, Vec::<String>::new());
    }

    /// The study questions of `corpus.json`, alone and in forms of up to 40.
    #[test]
    fn every_study_question_is_left_alone() {
        let corpus: Value = serde_json::from_str(include_str!("corpus.json")).unwrap();
        let languages = corpus["questions"].as_object().unwrap();
        let questions: Vec<String> = languages.values().flat_map(texts).collect();
        assert!(questions.len() > 500);
        let mut refused = Vec::new();
        for size in [1, 2, 3, 8, 40] {
            for some in questions.chunks(size) {
                let boxes = some.iter().map(|said| boxed(vec![said.clone()]));
                let facts = FormFacts {
                    boxes: boxes.collect(),
                    buttons: vec!["Save".into()],
                    ..FormFacts::default()
                };
                let form = form_of(&facts);
                for one in facts.boxes {
                    let said = one.labels[0].clone();
                    let asked = AskedBox {
                        form: one,
                        ..AskedBox::default()
                    };
                    if asks(&asked, &form).is_some() {
                        refused.push(format!("{said}, {size} a form"));
                    }
                }
            }
        }
        assert_eq!(refused, Vec::<String>::new());
    }
}
