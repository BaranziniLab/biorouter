//! Local PII / PHI detector — regex + checksum based, **no network, no model**.
//!
//! Tuned for precision on the identifiers that matter for biomedical/clinical
//! text (the BRSDK's primary use): SSN, MRN, dates of birth, phone, email,
//! credit cards (Luhn-validated), and IP addresses, plus a conservative,
//! keyword-anchored person-name pass. The high-noise types (names, addresses)
//! are deliberately conservative so the detector defaults toward *masking real
//! identifiers* rather than flooding ordinary prose with false positives.
//!
//! This is the on-device baseline. The single seam [`PiiDetector::scan`] is
//! where a Presidio-style analyzer or an ONNX NER could later be merged in
//! without touching callers.

use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// A category of detected personal / protected information.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PiiKind {
    Ssn,
    Mrn,
    Dob,
    Phone,
    Email,
    CreditCard,
    IpAddress,
    PersonName,
}

impl PiiKind {
    /// Short uppercase tag used in the `[REDACTED:…]` replacement.
    pub fn tag(self) -> &'static str {
        match self {
            PiiKind::Ssn => "SSN",
            PiiKind::Mrn => "MRN",
            PiiKind::Dob => "DOB",
            PiiKind::Phone => "PHONE",
            PiiKind::Email => "EMAIL",
            PiiKind::CreditCard => "CC",
            PiiKind::IpAddress => "IP",
            PiiKind::PersonName => "NAME",
        }
    }
}

/// A single detected span (byte offsets into the scanned text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiiMatch {
    pub kind: PiiKind,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

// ── compiled patterns (built once) ──

static EMAIL: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\b[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}\b").unwrap());

// SSN only in clearly-formatted form (dashed/spaced) to avoid matching arbitrary
// 9-digit ids. The `regex` crate has no lookahead, so structural validity
// (area not 000/666/900-999, group not 00, serial not 0000) is checked in code
// by `ssn_valid` rather than in the pattern.
//
// Without its label only the dashed form counts, because `287 30 1024` is a row of measurements. A
// study's own numbering can have the same shape: [`numbered_by_a_study`].
static SSN: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b\d{3}-\d{2}-\d{4}\b").unwrap());

// The label is a signal of its own, so nine digits in a row count after it.
static SSN_LABELED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)\b(?:ssn|social security(?: (?:number|no\.?))?)\b["']?\s*(?:is|was)?\s*[:=#]?\s*["']?(\d{9}|\d{3}[- ]\d{2}[- ]\d{4})\b"#,
    )
    .unwrap()
});

// What stands right before a number a study gave out itself. A word for a person is not enough:
// "Subject 123-45-6789" can be a person's own number.
static STUDY_LABEL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)(?:^|[^a-z])(?:(?:accession|specimen|sample)|(?:subject|participant|record|study|site|sample|specimen|screening|accession|enrol?lment)[ _]?(?:id|no\.?|number|code))["']?[ \t]*[:=#]?[ \t]*["']?$"#,
    )
    .unwrap()
});

static SSN_WORD: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\bssn\b|\bsocial security\b").unwrap());

/// The numbers of an SSN's shape that a study gave out: each one follows its label for an id, and
/// the text has another that begins as it does (`record_id: 104-12-0031`, `record_id:
/// 104-12-0032`), which two people's own numbers hardly ever do. One such number alone counts as
/// an SSN whatever stands before it, and so does one on a line that says SSN.
fn numbered_by_a_study(text: &str) -> HashSet<usize> {
    let mut by_site: HashMap<&str, Vec<regex::Match>> = HashMap::new();
    for m in SSN.find_iter(text) {
        let line = [before(text, m.start(), 80), after(text, m.end(), 80)];
        if STUDY_LABEL.is_match(before(text, m.start(), 40))
            && !line.iter().any(|part| SSN_WORD.is_match(part))
        {
            let site = m.as_str().get(..3).unwrap_or_default();
            by_site.entry(site).or_default().push(m);
        }
    }
    by_site
        .into_values()
        .filter(|all| all.iter().any(|m| m.as_str() != all[0].as_str()))
        .flatten()
        .map(|m| m.start())
        .collect()
}

/// The text on the same line after `at`, at most `len` bytes of it.
fn after(text: &str, at: usize, len: usize) -> &str {
    let mut end = text.len().min(at + len);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let tail = text.get(at..end).unwrap_or_default();
    tail.split('\n').next().unwrap_or_default()
}

/// The text on the same line before `at`, at most `len` bytes of it.
fn before(text: &str, at: usize, len: usize) -> &str {
    let mut start = at.saturating_sub(len);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let head = text.get(start..at).unwrap_or_default();
    head.rsplit('\n').next().unwrap_or_default()
}

/// Reject structurally-invalid SSNs (never-issued area/group/serial values).
fn ssn_valid(s: &str) -> bool {
    let digits: Vec<u8> = s
        .bytes()
        .filter(|b| b.is_ascii_digit())
        .map(|b| b - b'0')
        .collect();
    if digits.len() != 9 {
        return false;
    }
    let area = digits[0] as u16 * 100 + digits[1] as u16 * 10 + digits[2] as u16;
    let group = digits[3] * 10 + digits[4];
    let serial = digits[5..9].iter().fold(0u16, |a, &d| a * 10 + d as u16);
    area != 0 && area != 666 && area < 900 && group != 0 && serial != 0
}

// NANP phone numbers, matched on SHAPE rather than on "ten digits somewhere".
//
// ⚠ The separator class must never contain `\s`. It used to be `[-.\s]`, and
// `\s` matches a NEWLINE — so a tool that printed the integers 1..1500 one per
// line handed the model `998\n999\n1000`, a textbook `\d{3} sep \d{3} sep
// \d{4}`, and the whole result was framed as containing PHI. Any numeric tool
// output trips that: line counts, ids, measurements, a CSV column. The cost is
// not the noise — it is that a guardrail which cries wolf on a column of
// integers is one the model learns to discount on a real phone number.
//
// The candidate below is deliberately permissive (every separator optional) and
// [`phone_shape_ok`] does the deciding, the same split SSN/[`ssn_valid`] and
// credit cards/[`luhn_ok`] already use in this file.
const PHONE_SHAPE: &str = r"(?:\+\d{1,3}[-. ]?)?\(?\d{3}\)?[-. ]?\d{3}[-. ]?\d{4}";

static PHONE_CANDIDATE: Lazy<Regex> = Lazy::new(|| Regex::new(PHONE_SHAPE).unwrap());

// A LABEL is itself a phone signal, and it licenses the forms the shape rule
// alone rejects: `Phone: 415 555 0132`, `Tel 4155550132`. Built from the same
// `PHONE_SHAPE` so the two patterns cannot drift apart.
//
// "cell" and "mobile" are deliberately NOT labels here: this detector's primary
// text is biomedical, where "cell counts: 300 400 5000" is ordinary prose and
// would become a reported phone number.
static PHONE_LABELED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(&format!(
        r"(?i)\b(?:tel(?:ephone)?|phone|fax)\b\.?\s{{0,3}}[:#]?\s{{0,3}}({PHONE_SHAPE})"
    ))
    .unwrap()
});

/// Structural plausibility, shared by both phone paths.
///
/// The NANP rules are what most "ten digits in a row" false positives fail:
/// neither the area code nor the exchange may begin with 0 or 1, so `100 200
/// 3000` is not a phone number however it is punctuated. They are applied to
/// the trailing ten digits of a `+CC` number too — only NANP-shaped bodies
/// match `PHONE_SHAPE` at all, so there is no non-NANP number here to mis-judge.
fn phone_digits_plausible(s: &str) -> bool {
    let digits: Vec<u8> = s
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|b| b - b'0')
        .collect();
    let has_plus = s.starts_with('+');
    // E.164 caps a number at 15 digits; NANP is 10, or 11 with the country code.
    if digits.len() < 10 || digits.len() > 15 {
        return false;
    }
    if !has_plus && (digits.len() > 11 || (digits.len() == 11 && digits[0] != 1)) {
        return false;
    }
    let national = &digits[digits.len() - 10..];
    national[0] >= 2 && national[3] >= 2
}

/// A candidate is a phone number only if it *looks* like one.
///
/// Beyond plausibility it must carry a phone SIGNAL — a `+` country code, a
/// parenthesised area code, or `-`/`.` group separators. A bare run of digits,
/// or digit groups separated only by spaces, is an accession number, a
/// measurement or a spreadsheet column far more often than it is a phone
/// number; when it really is one, it is normally labelled, and
/// [`PHONE_LABELED`] catches that.
fn phone_shape_ok(s: &str) -> bool {
    phone_digits_plausible(s)
        && (s.starts_with('+')
            || (s.contains('(') && s.contains(')'))
            || s.contains('-')
            || s.contains('.'))
}

/// True when the span is not carved out of the middle of a longer run of digits
/// (an accession number, a timestamp, a genomic coordinate). Replaces the `\b`
/// the pattern cannot use now that it may begin and end with an optional
/// separator. Byte comparison is UTF-8 safe: a continuation byte is never an
/// ASCII digit.
fn not_inside_a_longer_number(text: &str, start: usize, end: usize) -> bool {
    let b = text.as_bytes();
    (start == 0 || !b[start - 1].is_ascii_digit()) && (end >= b.len() || !b[end].is_ascii_digit())
}

// MRN: keyword-anchored (MRNs have no universal format), capturing the id. The id holds a digit:
// "MRN column" and "MRN is missing" name no patient.
static MRN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)\b(?:MRN|medical record (?:number|no\.?|#))["']?\s*(?:is\b|was\b)?\s*[:#=]?\s*["']?([A-Z0-9]{5,12})\b"#,
    )
    .unwrap()
});

// Date of birth: a date adjacent to a DOB/born keyword, capturing the date.
static DOB: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?i)(?:\bborn|(?:\b|_)(?:dob|d\.o\.b\.?|date[ _]of[ _]birth|birth[ _]?date))\b\\*["']?\s*(?:is\b|was\b|on\b)?\s*[:=\-]?\s*\\*["'(]?(\d{4}-\d{1,2}-\d{1,2}|\d{1,2}[/\-]\d{1,2}[/\-]\d{2,4})\b"#,
    )
    .unwrap()
});

// Digits in groups on one line. A card number is some of them in a row: [`card_at`].
static DIGIT_GROUPS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b\d+(?:[ -]\d+)*\b").unwrap());

// Words that say the number beside them is a card's. "cc" and "exp" alone are a volume and an
// experiment.
static CARD_WORD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)(?:^|[^a-z])(?:cards?|cardholder|visa|master ?card|amex|american express|diners|jcb|maestro|union ?pay|debit|credit|ccn|cc[ _]?(?:number|num|no)|cvv2?|cvc2?|expiry|expires|expiration|exp\.? date|valid thru)(?:$|[^a-z])",
    )
    .unwrap()
});

/// Every card number in `text`, as byte ranges.
fn cards(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for run in DIGIT_GROUPS.find_iter(text) {
        if run.len() < 13 {
            continue;
        }
        let mut groups: Vec<Range<usize>> = Vec::new();
        let mut start = run.start();
        for part in run.as_str().split([' ', '-']) {
            groups.push(start..start + part.len());
            start += part.len() + 1;
        }
        let mut first = 0;
        while first < groups.len() {
            match card_at(text, &groups, first) {
                Some(last) => {
                    found.push(groups[first].start..groups[last].end);
                    first = last + 1;
                }
                None => first += 1,
            }
        }
    }
    found
}

/// The last of the groups from `first` on that make up a card number: a length and a beginning
/// that a card network gives out, a valid Luhn check, and digits together or grouped as people
/// write cards. A row of measurements (`287 301 295 310 302`) is digits and spaces too, and one in
/// ten passes Luhn, so any other grouping needs a word for a card beside it.
fn card_at(text: &str, groups: &[Range<usize>], first: usize) -> Option<usize> {
    let mut digits = String::new();
    let mut found = None;
    for (last, group) in groups.iter().enumerate().skip(first) {
        if digits.len() + group.len() > 19 {
            break;
        }
        digits.push_str(text.get(group.clone()).unwrap_or_default());
        if luhn_ok(&digits) && is_card(text, groups, first, last, &digits) {
            found = Some(last);
        }
    }
    found
}

fn is_card(text: &str, groups: &[Range<usize>], first: usize, last: usize, digits: &str) -> bool {
    let (start, end) = (groups[first].start, groups[last].end);
    let named =
        || CARD_WORD.is_match(before(text, start, 40)) || CARD_WORD.is_match(after(text, end, 40));
    let shown = text.get(start..end).unwrap_or_default();
    let sizes: Vec<usize> = groups[first..=last].iter().map(Range::len).collect();
    let printed = matches!(
        sizes[..],
        [_] | [4, 4, 4, 4] | [4, 6, 4 | 5] | [8, 8] | [4, 4, 4, 2 | 3] | [4, 4, 4, 4, 3]
    ) && !(shown.contains(' ') && shown.contains('-'));
    // One more group of the same size: a longer row of numbers, unless it can be the expiry.
    let more = |beside: Option<&Range<usize>>, size: usize| {
        beside.is_some_and(|group| {
            group.len() == size && !is_expiry(text.get(group.clone()).unwrap_or_default())
        })
    };
    let part_of_something_else = if let [_] = sizes[..] {
        // `accession 4000123412341234`: a long id the study gave out.
        STUDY_LABEL.is_match(before(text, start, 40))
    } else {
        more(groups.get(last + 1), groups[last].len())
            || first
                .checked_sub(1)
                .is_some_and(|i| more(groups.get(i), groups[first].len()))
    };
    if printed && !part_of_something_else && issued(digits) {
        return true;
    }
    matches!(digits.as_bytes().first(), Some(b'2'..=b'6' | b'8')) && named()
}

/// `1228`: a month and a year a card can run out in.
fn is_expiry(group: &str) -> bool {
    group.len() == 4
        && group
            .parse::<u32>()
            .is_ok_and(|n| (1..=12).contains(&(n / 100)) && (20..=49).contains(&(n % 100)))
}

/// The beginning and the length are ones a card network gives out.
fn issued(digits: &str) -> bool {
    let first = |n: usize| {
        digits
            .get(..n)
            .and_then(|d| d.parse::<u32>().ok())
            .unwrap_or(0)
    };
    match digits.len() {
        13 => first(1) == 4,
        14 => matches!(first(2), 36 | 38 | 39) || matches!(first(3), 300..=305),
        15 => matches!(first(2), 34 | 37),
        16..=19 => {
            first(1) == 4
                || matches!(first(2), 62 | 65)
                || matches!(first(3), 644..=649)
                || matches!(first(4), 6011 | 3528..=3589)
                // Maestro.
                || matches!(first(4), 5018 | 5020 | 5038 | 5893 | 6304 | 6759 | 6761..=6763)
                || digits.len() == 16
                    && (matches!(first(2), 51..=55) || matches!(first(4), 2221..=2720))
        }
        _ => false,
    }
}

static IPV4: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b").unwrap()
});

// Four numbers with dots after these words are a version or a place in a document.
static NUMBERED: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)(?:\b(?:version|ver|v|release|build|firmware|section|sections|sec|chapter|appendix|clause|item|step)\b\.?[:#]?[ \t]*|§[ \t]*)$",
    )
    .unwrap()
});

// After "patient" or "name": the words of a questionnaire, a form or a measurement, not a person.
static NOT_A_PERSON: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"\b(?:Health|Questionnaires?|Global|Impressions?|Reported|Outcomes?|Activity|Scales?|Index|Scores?|Inventory|Surveys?|Assessments?|Forms?|Tests?|Status|Identifiers?|Numbers?|Study|Visits?|Information|Demographics|Registry|Safety|Data|Records?|Education|Portal|Care|Satisfaction|Summary|Quality|Thickness|Volume|Pressure|Eye|Eyes|Determined|Specific|Consent|Enrol?lment|Population|Characteristics)\b",
    )
    .unwrap()
});

// "Field name: Quality" names a field.
static NAME_OF_A_THING: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b(?:field|file|folder|variable|column|study|form|instrument|test|drug|brand|trade|generic|gene|protein|site|event|project|host|class|function|device|model|display|table|sheet|dataset|sample|assay)[ _]?$",
    )
    .unwrap()
});

// Conservative person-name pass: a title or explicit "name:"/"patient" keyword
// followed by 1–2 Capitalized words. Keyword-anchored to keep precision high.
static PERSON_NAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?:(?i:\b(?:patient|name|mr|mrs|ms|dr|miss)\b\.?[:\s]+))([A-Z][a-z]+(?:\s+[A-Z][a-z]+){0,2})",
    )
    .unwrap()
});

// `PATIENT NAME: SMITH, JOHN`, `{"patient_name": "Jane Demo"}`: the label says whose name it is, so
// capitals, a family name first and an accent are read too. Two words or more: one alone is a type
// or a class (`patient_name: String`).
static PATIENT_NAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?:\b|_)(?i:patient(?:['’]?s)?[ _]?(?:full[ _]?)?name|name of (?:the )?patient)\\*["']?\s*[:=]\s*\\*["']?(\p{Lu}[\p{L}'’.-]*(?:,?[ \t]+\p{Lu}[\p{L}'’.-]*){1,3})"#,
    )
    .unwrap()
});

// What stands in place of a name, in any case. Every word has to be one of these: "Anna Field" is
// a person.
static NO_NAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?:(?:not|none|unknown|anonymous|withheld|removed|redacted|hidden|missing|required|optional|recorded|provided|text|string|field|column|patient|full|name|last|first|middle|initial|here|n/?a)(?:\W+|$))+$",
    )
    .unwrap()
});

// The label of what comes after the name on the same line. What it labels has to follow it, or it is
// the name: "Anna Room".
static NEXT_LABEL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i),?[ \t]+(?:dob|mrn|ssn|age|sex|gender|date|born|visit|id|phone|tel|address|email|room|admitted|account)\b",
    )
    .unwrap()
});

/// Luhn checksum (credit-card validity).
fn luhn_ok(digits: &str) -> bool {
    let ds: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if ds.len() < 13 || ds.len() > 19 {
        return false;
    }
    let mut sum = 0u32;
    let mut dbl = false;
    for &d in ds.iter().rev() {
        let mut v = d;
        if dbl {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        dbl = !dbl;
    }
    sum.is_multiple_of(10)
}

/// `HEALTH` as `Health`.
fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters.flat_map(char::to_lowercase)).collect()
}

/// The local detector. Cheap to construct (patterns are shared statics).
#[derive(Debug, Default, Clone, Copy)]
pub struct PiiDetector;

impl PiiDetector {
    pub fn new() -> Self {
        PiiDetector
    }

    /// Find all PII/PHI spans in `text`. Overlapping matches are resolved in
    /// favor of the earliest, then longest, so the returned spans are sorted and
    /// non-overlapping — safe to feed directly into [`PiiDetector::mask`].
    pub fn scan(&self, text: &str) -> Vec<PiiMatch> {
        let mut raw: Vec<PiiMatch> = Vec::new();

        let push_full = |raw: &mut Vec<PiiMatch>, kind: PiiKind, m: regex::Match| {
            raw.push(PiiMatch {
                kind,
                start: m.start(),
                end: m.end(),
                text: m.as_str().to_string(),
            });
        };

        for m in EMAIL.find_iter(text) {
            push_full(&mut raw, PiiKind::Email, m);
        }
        let study = numbered_by_a_study(text);
        for m in SSN.find_iter(text) {
            if ssn_valid(m.as_str()) && !study.contains(&m.start()) {
                push_full(&mut raw, PiiKind::Ssn, m);
            }
        }
        for g in SSN_LABELED
            .captures_iter(text)
            .filter_map(|caps| caps.get(1))
        {
            if ssn_valid(g.as_str()) {
                push_full(&mut raw, PiiKind::Ssn, g);
            }
        }
        for m in PHONE_CANDIDATE.find_iter(text) {
            if not_inside_a_longer_number(text, m.start(), m.end()) && phone_shape_ok(m.as_str()) {
                push_full(&mut raw, PiiKind::Phone, m);
            }
        }
        // A labelled number needs no shape signal — the label is the signal.
        // Overlap resolution below drops the duplicate when both paths agree.
        for caps in PHONE_LABELED.captures_iter(text) {
            if let Some(g) = caps.get(1) {
                if phone_digits_plausible(g.as_str()) {
                    push_full(&mut raw, PiiKind::Phone, g);
                }
            }
        }
        for m in IPV4.find_iter(text) {
            if !NUMBERED.is_match(before(text, m.start(), 24)) {
                push_full(&mut raw, PiiKind::IpAddress, m);
            }
        }
        // Keyword-anchored kinds: redact the captured identifier, not the keyword.
        for caps in MRN.captures_iter(text) {
            if let Some(g) = caps.get(1) {
                if g.as_str().bytes().any(|b| b.is_ascii_digit()) {
                    push_full(&mut raw, PiiKind::Mrn, g);
                }
            }
        }
        for caps in DOB.captures_iter(text) {
            if let Some(g) = caps.get(1) {
                push_full(&mut raw, PiiKind::Dob, g);
            }
        }
        for caps in PERSON_NAME.captures_iter(text) {
            if let (Some(all), Some(g)) = (caps.get(0), caps.get(1)) {
                let word = all.as_str().to_ascii_lowercase();
                // A title is always a person's.
                let thing = (word.starts_with("patient") || word.starts_with("name"))
                    && (NOT_A_PERSON.is_match(g.as_str()) || NO_NAME.is_match(g.as_str()))
                    || word.starts_with("name")
                        && NAME_OF_A_THING.is_match(before(text, all.start(), 24));
                if !thing {
                    push_full(&mut raw, PiiKind::PersonName, g);
                }
            }
        }
        for g in PATIENT_NAME
            .captures_iter(text)
            .filter_map(|caps| caps.get(1))
        {
            let end = NEXT_LABEL
                .find(g.as_str())
                .filter(|m| {
                    let after = text.get(g.start() + m.end()..).unwrap_or_default();
                    after
                        .trim_start_matches([' ', '\t'])
                        .starts_with(|c: char| c.is_ascii_digit() || matches!(c, ':' | '=' | '#'))
                })
                .map_or(g.end(), |m| g.start() + m.start());
            let name = text.get(g.start()..end).unwrap_or_default();
            // The words of a study, in capitals too.
            let title: Vec<String> = name.split_whitespace().map(capitalized).collect();
            if !NOT_A_PERSON.is_match(&title.join(" ")) && !NO_NAME.is_match(name) {
                raw.push(PiiMatch {
                    kind: PiiKind::PersonName,
                    start: g.start(),
                    end,
                    text: name.to_string(),
                });
            }
        }
        for card in cards(text) {
            raw.push(PiiMatch {
                kind: PiiKind::CreditCard,
                start: card.start,
                end: card.end,
                text: text.get(card).unwrap_or_default().to_string(),
            });
        }

        // Resolve overlaps: earliest start first, then longest span wins.
        raw.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        let mut out: Vec<PiiMatch> = Vec::new();
        let mut cursor = 0usize;
        for m in raw {
            if m.start >= cursor {
                cursor = m.end;
                out.push(m);
            }
        }
        out
    }

    /// True if `text` contains any PII/PHI.
    pub fn has_pii(&self, text: &str) -> bool {
        !self.scan(text).is_empty()
    }

    /// Return `text` with every detected span replaced by `[REDACTED:KIND]`,
    /// plus the spans that were masked.
    pub fn mask(&self, text: &str) -> (String, Vec<PiiMatch>) {
        let matches = self.scan(text);
        if matches.is_empty() {
            return (text.to_string(), matches);
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0usize;
        for m in &matches {
            out.push_str(text.get(last..m.start).unwrap_or_default());
            out.push_str(&format!("[REDACTED:{}]", m.kind.tag()));
            last = m.end;
        }
        out.push_str(text.get(last..).unwrap_or_default());
        (out, matches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<PiiKind> {
        PiiDetector::new()
            .scan(text)
            .into_iter()
            .map(|m| m.kind)
            .collect()
    }

    /// Study data that looks like an identifier, each line invented.
    #[test]
    fn study_data_is_not_personal_information() {
        // Every window of a row of retinal thickness numbers, so one that passes Luhn is among
        // them whatever the numbers are.
        let row: Vec<String> = (0..60).map(|i| (260 + (i * 37) % 90).to_string()).collect();
        for size in 4..=6 {
            for window in row.windows(size) {
                let line = window.join(" ");
                assert_eq!(kinds(&line), [], "{line}");
            }
        }
        for line in [
            "Thickness 4287 4301 4295 4310 4302 4299",
            "OD 287 30 1024, OS 301 28 1019",
            // A study's own numbers, which begin alike: a site, then an arm, then a person.
            "Subject ID 104-12-0031 enrolled, subject ID 104-12-0032 withdrew",
            "record_id: 104-12-0031\nrecord_id: 104-13-0007",
            "Study number: \"104-12-0031\", study number: \"104-12-0040\"",
            "4287 4301 4295 4310 1530 980",
            "volume 300 cc, 4 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1",
            "OCT software version 6.0.13.4",
            "see section 4.2.1.3 of the protocol",
            "protocol § 10.1.2.3",
            "Patient Health Questionnaire 9",
            "Patient Global Impression of Change",
            "Field name: Quality",
            "Name: Central Macular Thickness",
            "{\"patient_name\": \"Central Macular Thickness\"}",
            "PATIENT NAME: HEALTH QUESTIONNAIRE",
            "Patient name: NOT RECORDED",
            "patient_name: String",
            "patient_name = PatientName(required=True)",
            "Patient name: Last, First",
            "Patient name: Not Recorded",
            "Name: Text Field",
            "PATIENT NAME, BIRTH DATE, MRN",
            "birth_weight: 2024-10-12",
            "MRN column was empty",
            "MRN is missing",
            "accession 4000123412341234",
            "visit on 2026-03-14",
        ] {
            assert_eq!(kinds(line), [], "{line}");
        }
    }

    /// The other half: the same shapes when they do identify a person. All invented.
    #[test]
    fn identifiers_in_the_ways_records_write_them_are_found() {
        for (line, kind) in [
            ("his medical record number is 00123456", PiiKind::Mrn),
            ("{\"mrn\": \"A1234567\"}", PiiKind::Mrn),
            ("DOB: 1968-07-22", PiiKind::Dob),
            ("date of birth is 1968-07-22", PiiKind::Dob),
            ("{\"dob\": \"1968-07-22\"}", PiiKind::Dob),
            ("{\"birth_date\":\"1968-07-22\"}", PiiKind::Dob),
            (
                "{\\\"patient_birth_date\\\": \\\"1968-07-22\\\"}",
                PiiKind::Dob,
            ),
            ("date_of_birth = 1968-07-22", PiiKind::Dob),
            ("PATIENT NAME: SMITH, JOHN", PiiKind::PersonName),
            ("{\"patient_name\":\"Jane Demo\"}", PiiKind::PersonName),
            (
                "{\"patientName\": \"O'NEIL-DEMO, ANA M.\"}",
                PiiKind::PersonName,
            ),
            ("Name of patient: Élodie Démo", PiiKind::PersonName),
            ("Name: Demo Field", PiiKind::PersonName),
            ("PATIENT NAME: FIELD, DEMO", PiiKind::PersonName),
            ("SSN 123456789", PiiKind::Ssn),
            ("social security number is 123 45 6789", PiiKind::Ssn),
            ("Patient record, SSN: 123-45-6789", PiiKind::Ssn),
            ("123-45-6789", PiiKind::Ssn),
            ("paid with 4111111111111111 today", PiiKind::CreditCard),
            ("4111-1111-1111-1111 exp 12/28", PiiKind::CreditCard),
            ("4111 1111 1111 1111 123", PiiKind::CreditCard),
            ("3782 822463 10005", PiiKind::CreditCard),
            ("5555 5555 5555 4444", PiiKind::CreditCard),
            (
                "participant paid by card 4111111111111111",
                PiiKind::CreditCard,
            ),
            // With the expiry and the code after it, and in the other groups people write.
            ("Visa 4111 1111 1111 1111 1228", PiiKind::CreditCard),
            ("4111 1111 1111 1111 1228 123", PiiKind::CreditCard),
            ("card 4111-1111-1111-1111-1228", PiiKind::CreditCard),
            ("card 4111 1111 1111 1111 9999", PiiKind::CreditCard),
            ("41111111 11111111", PiiKind::CreditCard),
            ("3782 8224 6310 005", PiiKind::CreditCard),
            ("3782 822463 10005 1234", PiiKind::CreditCard),
            ("6759 6498 2643 8453", PiiKind::CreditCard),
            ("credit_card: 41 11 11 11 11 11 11 11", PiiKind::CreditCard),
            ("4111 1111-1111 1111 (Visa)", PiiKind::CreditCard),
            ("Study card number 4111111111111111", PiiKind::CreditCard),
            ("Subject 4111111111111111", PiiKind::CreditCard),
            // A study's word before a number does not make it the study's.
            ("Subject 123-45-6789", PiiKind::Ssn),
            ("Subject ID 123-45-6789", PiiKind::Ssn),
            ("Patient record 123-45-6789", PiiKind::Ssn),
            ("Study participant 123-45-6789 (SSN)", PiiKind::Ssn),
            (
                "Participant ID 123-45-6789, participant ID 123-46-6789 (their SSNs or SSN)",
                PiiKind::Ssn,
            ),
            ("Record 123-45-6789\nRecord 123-99-6789", PiiKind::Ssn),
            ("Patient Maria Garcia", PiiKind::PersonName),
            ("Name: Maria Garcia", PiiKind::PersonName),
            ("Dr Health", PiiKind::PersonName),
            ("reached the server at 10.1.2.3", PiiKind::IpAddress),
        ] {
            assert!(kinds(line).contains(&kind), "{kind:?} missed in {line}");
        }
    }

    /// All of a card's digits go, however they are grouped, and what follows it stays.
    #[test]
    fn a_whole_card_number_is_masked() {
        let mask = |text: &str| PiiDetector::new().mask(text).0;
        for (line, masked) in [
            ("4111 1111 1111 1111 1228 123", "[REDACTED:CC] 1228 123"),
            ("41111111 11111111 paid", "[REDACTED:CC] paid"),
            (
                "4111111111111111 5555555555554444",
                "[REDACTED:CC] [REDACTED:CC]",
            ),
            ("Visa 4111-1111-1111-1111", "Visa [REDACTED:CC]"),
        ] {
            assert_eq!(mask(line), masked, "{line}");
        }
    }

    /// The whole of a labelled name goes, and the label after it stays.
    #[test]
    fn a_whole_patient_name_is_masked() {
        let mask = |text: &str| PiiDetector::new().mask(text).0;
        for (line, masked) in [
            (
                "PATIENT NAME: SMITH, JOHN DOB: 07/22/1968",
                "PATIENT NAME: [REDACTED:NAME] DOB: [REDACTED:DOB]",
            ),
            (
                "Patient name: Anna Room, seen today",
                "Patient name: [REDACTED:NAME], seen today",
            ),
            (
                r#"{"patient_name":"Jane Demo","quality":"Good"}"#,
                r#"{"patient_name":"[REDACTED:NAME]","quality":"Good"}"#,
            ),
            (
                "Patient name: SMITH, JOHN Q\nQuality: Good",
                "Patient name: [REDACTED:NAME]\nQuality: Good",
            ),
        ] {
            assert_eq!(mask(line), masked, "{line}");
        }
    }

    #[test]
    fn detects_email() {
        assert!(kinds("contact jane.doe@hospital.org for results").contains(&PiiKind::Email));
        // Not an email.
        assert!(!kinds("the dose is 5mg @ noon").contains(&PiiKind::Email));
    }

    #[test]
    fn detects_dashed_ssn_but_not_arbitrary_9_digits() {
        assert!(kinds("SSN 123-45-6789 on file").contains(&PiiKind::Ssn));
        // A bare 9-digit accession number must NOT be flagged as SSN.
        assert!(!kinds("accession 123456789 archived").contains(&PiiKind::Ssn));
        // Invalid area numbers rejected.
        assert!(!kinds("000-12-3456").contains(&PiiKind::Ssn));
        assert!(!kinds("666-12-3456").contains(&PiiKind::Ssn));
    }

    #[test]
    fn detects_phone_formats() {
        for s in [
            "call (415) 555-0132",
            "415-555-0132",
            "+1 415.555.0132",
            "+1 (415) 555-0132",
            "415.555.0132",
            // Space-separated and bare digits have no shape signal of their
            // own, so they are carried by their label — which is how a real
            // phone number in a record is nearly always written.
            "Phone: 415 555 0132",
            "Telephone: (415) 555-0132",
            "Tel 4155550132",
            "Fax: 415-555-0199",
        ] {
            assert!(kinds(s).contains(&PiiKind::Phone), "missed phone in {s:?}");
        }
    }

    /// Measured false positive (2026-08 subagent stress pass): a subagent
    /// returned the integers 1..1500, one per line, and the parent received the
    /// whole thing prefixed with "1 potential PII/PHI span(s) detected (PHONE)".
    /// `998\n999\n1000` was the span — the separator class was `[-.\s]`, and
    /// `\s` matches a newline.
    ///
    /// Every false positive here teaches the model to discount the warning,
    /// which costs more than the miss it is guarding against.
    #[test]
    fn a_run_of_plain_integers_is_not_a_phone_number() {
        let column: String = (1..=1500).map(|n| format!("{n}\n")).collect();
        let hits = PiiDetector::new().scan(&column);
        assert!(
            hits.is_empty(),
            "the integers 1..1500 one per line are not PII: {:?}",
            hits.iter().map(|m| (m.kind, &m.text)).collect::<Vec<_>>()
        );

        // The same digits on ONE line are not a phone number either: groups
        // separated only by spaces carry no phone signal.
        assert!(!kinds("998 999 1000").contains(&PiiKind::Phone));
        assert!(!kinds("500 600 7000").contains(&PiiKind::Phone));
        // Ordinary numeric tool output: ids, counts, coordinates.
        assert!(!kinds("accession 4155550132 archived").contains(&PiiKind::Phone));
        assert!(!kinds("rows: 1024 4096 65536").contains(&PiiKind::Phone));
        assert!(!kinds("chr1:155-550-1320").contains(&PiiKind::Phone));
        // An area code or exchange starting with 0/1 is not dialable, which is
        // what a punctuated id usually looks like.
        assert!(!kinds("100-200-3000").contains(&PiiKind::Phone));
        assert!(!kinds("415-155-0132").contains(&PiiKind::Phone));
        // Too long / too short to be a phone number.
        assert!(!kinds("4155550132999999").contains(&PiiKind::Phone));
        assert!(!kinds("415-555-013").contains(&PiiKind::Phone));
    }

    #[test]
    fn detects_mrn_keyword_anchored_and_redacts_id_only() {
        let d = PiiDetector::new();
        let (masked, matches) = d.mask("Patient MRN: AB12345 admitted");
        assert!(matches.iter().any(|m| m.kind == PiiKind::Mrn));
        // The MRN value is redacted; the literal "MRN:" label stays.
        assert!(masked.contains("MRN:"));
        assert!(masked.contains("[REDACTED:MRN]"));
        assert!(!masked.contains("AB12345"));
    }

    #[test]
    fn detects_dob_only_when_keyword_anchored() {
        assert!(kinds("DOB: 03/14/1981").contains(&PiiKind::Dob));
        assert!(kinds("born 3-14-1981").contains(&PiiKind::Dob));
        // A bare date (e.g. an appointment) is not flagged as DOB.
        assert!(!kinds("follow-up on 03/14/2026").contains(&PiiKind::Dob));
    }

    #[test]
    fn detects_credit_card_only_when_luhn_valid() {
        // 4111 1111 1111 1111 is the canonical Luhn-valid test number.
        assert!(kinds("card 4111 1111 1111 1111").contains(&PiiKind::CreditCard));
        // Same shape, last digit changed → Luhn-invalid → not flagged.
        assert!(!kinds("card 4111 1111 1111 1112").contains(&PiiKind::CreditCard));
    }

    #[test]
    fn detects_ipv4_but_not_version_strings() {
        assert!(kinds("client 192.168.1.42 connected").contains(&PiiKind::IpAddress));
        assert!(!kinds("running v1.86.0 build").contains(&PiiKind::IpAddress));
    }

    #[test]
    fn detects_keyword_anchored_person_name() {
        assert!(kinds("Patient: John Smith presented").contains(&PiiKind::PersonName));
        assert!(kinds("seen by Dr Alice Wong").contains(&PiiKind::PersonName));
        // Capitalized non-name prose is NOT flagged (no name keyword).
        assert!(!kinds("The Mitochondria Powerhouse").contains(&PiiKind::PersonName));
    }

    #[test]
    fn realistic_clinical_note_masks_all_phi_and_keeps_clinical_content() {
        let note = "Patient: John Smith, MRN: A1234567, DOB: 07/22/1968. \
                    Reachable at 415-555-0188 or john.smith@example.com. \
                    Presented with elevated CFTR-related symptoms; started on ivacaftor 150mg BID.";
        let d = PiiDetector::new();
        let (masked, matches) = d.mask(note);

        // Every PHI identifier is gone from the output.
        assert!(!masked.contains("John Smith"));
        assert!(!masked.contains("A1234567"));
        assert!(!masked.contains("07/22/1968"));
        assert!(!masked.contains("415-555-0188"));
        assert!(!masked.contains("john.smith@example.com"));

        // The clinically meaningful content survives untouched.
        assert!(masked.contains("CFTR-related symptoms"));
        assert!(masked.contains("ivacaftor 150mg BID"));

        // We detected at least one of each expected kind.
        let found: std::collections::HashSet<_> = matches.iter().map(|m| m.kind).collect();
        for k in [
            PiiKind::PersonName,
            PiiKind::Mrn,
            PiiKind::Dob,
            PiiKind::Phone,
            PiiKind::Email,
        ] {
            assert!(
                found.contains(&k),
                "expected to detect {k:?} in the clinical note"
            );
        }
    }

    #[test]
    fn clean_text_is_untouched() {
        let d = PiiDetector::new();
        let s = "Differential expression analysis of 2,000 genes showed no significant change.";
        let (masked, matches) = d.mask(s);
        assert_eq!(masked, s);
        assert!(matches.is_empty());
    }

    #[test]
    fn masked_output_has_no_overlapping_corruption() {
        // Adjacent identifiers must each be replaced cleanly with no leftover.
        let d = PiiDetector::new();
        let (masked, _) = d.mask("email a@b.co phone 415-555-0001 done");
        assert!(masked.contains("[REDACTED:EMAIL]"));
        assert!(masked.contains("[REDACTED:PHONE]"));
        assert!(masked.contains("done"));
        assert!(masked.starts_with("email "));
    }
}
