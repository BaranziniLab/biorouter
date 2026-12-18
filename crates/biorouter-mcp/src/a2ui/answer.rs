//! A question in plain text, and the words of its answer.
//!
//! The desktop app draws a `Question` or a `Form` with controls. A terminal, an ACP client, a copy
//! and the model read the same question here as numbered text. The words an answer is sent as are
//! the same in both: `ui/desktop/src/a2ui/ask/answerWords.ts` writes them in the app, and both are
//! held to `tests/fixtures/a2ui/answers.json`.

use super::{children, fold, Surface};
use crate::untrusted_text::plain_text;
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

/// The most rows of a table that are printed. The others can still be named.
const ROWS_SHOWN: usize = 20;

/// One question, or one field of a form.
#[derive(Debug, Clone, PartialEq)]
pub struct PlainAsk {
    /// The id of the question, or the name of the field: its key in an answer.
    pub name: String,
    /// The question itself, or the field's label.
    pub label: String,
    /// What to print: the question with its numbered answers, or one line on what fits.
    pub text: String,
    /// The words an empty reply stands for: the value a form field shows on its own line. A
    /// question never has one, because only the person can pick an answer.
    pub suggested: Option<String>,
    pub required: bool,
    /// A field the app keeps behind **More options**. Its suggestion is sent only if it was shown.
    pub more: bool,
    /// The field this one waits for, and the words it waits for.
    when: Option<(String, String)>,
    place: Place,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Place {
    /// The only question of its block: the answer is the words alone.
    Alone,
    /// One of two or three questions.
    Together,
    Field,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Choice {
        options: Vec<Choice>,
        many: bool,
        closed: bool,
    },
    Number {
        min: Option<f64>,
        max: Option<f64>,
        unit: String,
        pair: bool,
    },
    Text {
        long: bool,
    },
    Boolean,
    Date {
        pair: bool,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        edit: Vec<String>,
    },
    File {
        folder: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Choice {
    pub label: String,
    note: String,
    value: Value,
}

/// A number as JavaScript writes it, so the app and the terminal send the same text.
pub(super) fn number(n: f64) -> String {
    let size = n.abs();
    if size == 0.0 {
        "0".into()
    } else if (1e-6..1e21).contains(&size) {
        n.to_string()
    } else {
        let text = format!("{n:e}");
        if size >= 1e21 {
            text.replace('e', "e+")
        } else {
            text
        }
    }
}

/// A table cell, a label or a suggested value as it is shown and sent.
pub(super) fn cell(value: &Value) -> String {
    match value {
        Value::String(text) => plain_text(text, false),
        Value::Number(n) => number(n.as_f64().unwrap_or_default()),
        Value::Bool(true) => "Yes".into(),
        Value::Bool(false) => "No".into(),
        _ => String::new(),
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn cells(value: &Value) -> Vec<String> {
    items(value).iter().map(cell).collect()
}

/// One value, or each of two.
fn each(value: &Value) -> &[Value] {
    value.as_array().map_or(std::slice::from_ref(value), |v| v)
}

pub(super) fn choices(options: &Value) -> Vec<Choice> {
    items(options)
        .iter()
        .map(|option| match option {
            Value::Object(parts) => Choice {
                label: cell(&option["label"]),
                note: cell(&option["note"]),
                value: parts.get("value").cloned().unwrap_or_default(),
            },
            _ => Choice {
                label: cell(option),
                note: String::new(),
                value: option.clone(),
            },
        })
        .collect()
}

/// The label a suggested or bound value stands for: the label itself, or an option's `value`.
pub(super) fn label_for<'a>(options: &'a [Choice], value: &Value) -> Option<&'a str> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(_) => cell(value),
        _ => return None,
    };
    let same = |option: &&Choice| match (&option.value, value) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (a, b) => a == b,
    };
    options
        .iter()
        .find(|option| option.label == text)
        .or_else(|| {
            let plain = plain_text(&text, false);
            options
                .iter()
                .find(|option| same(option) || option.label == plain)
        })
        .map(|option| option.label.as_str())
}

/// Names in one line. A name with a comma of its own asks for a stronger mark between them.
fn list(names: &[String]) -> String {
    let comma = names.iter().any(|name| name.contains(','));
    names.join(if comma { "; " } else { ", " })
}

/// One value or two, with the unit after the last. Empty while a part of it is missing.
fn span(value: &Value, unit: &str) -> String {
    let parts = cells(&Value::Array(each(value).to_vec()));
    if parts.iter().any(String::is_empty) {
        return String::new();
    }
    let unit = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    parts.join(" to ") + &unit
}

impl PlainAsk {
    fn read(field: &Value, place: Place) -> Option<Self> {
        let flag = |key: &str| field[key].as_bool().unwrap_or(false);
        let pair = field["value"].is_array();
        let kind = match field["type"].as_str()? {
            "choice" => Kind::Choice {
                options: choices(&field["options"]),
                many: flag("many"),
                closed: flag("closed"),
            },
            "number" => Kind::Number {
                min: field["min"].as_f64(),
                max: field["max"].as_f64(),
                unit: cell(&field["unit"]),
                pair,
            },
            "text" => Kind::Text { long: flag("long") },
            "boolean" => Kind::Boolean,
            "date" => Kind::Date { pair },
            "table" => Kind::Table {
                columns: cells(&field["columns"]),
                rows: items(&field["rows"]).iter().map(cells).collect(),
                edit: cells(&field["edit"]),
            },
            "file" => Kind::File {
                folder: flag("folder"),
            },
            _ => return None,
        };
        let mut ask = Self {
            name: field["name"].as_str()?.to_owned(),
            label: cell(&field["label"]),
            text: String::new(),
            suggested: None,
            required: flag("required"),
            more: flag("more"),
            when: None,
            place,
            kind,
        };
        let now = ask.value_words(&ask.start(&field["value"]));
        ask.text = ask.print(&cell(&field["help"]), &now);
        if place == Place::Field && !now.is_empty() {
            ask.suggested = Some(now);
        }
        Some(ask)
    }

    /// What the field holds before anyone touches it. A box nobody ticked is a No.
    fn start(&self, value: &Value) -> Value {
        match &self.kind {
            Kind::Boolean => Value::Bool(value.as_bool().unwrap_or(false)),
            Kind::Choice { options, .. } => each(value)
                .iter()
                .filter_map(|v| label_for(options, v))
                .map(Value::from)
                .collect(),
            Kind::Table { edit, .. } if !edit.is_empty() => Value::Object(Map::new()),
            Kind::Text { long } => value
                .as_str()
                .map(|text| plain_text(text, *long).into())
                .unwrap_or_default(),
            _ => value.clone(),
        }
    }

    /// What a value says: the words after the label, or, for a table to fix, one line a change.
    fn value_words(&self, value: &Value) -> String {
        match &self.kind {
            Kind::Choice { options, .. } => {
                let picked = each(value);
                let mut names: Vec<String> = options
                    .iter()
                    .map(|option| option.label.clone())
                    .filter(|label| picked.iter().any(|v| v.as_str() == Some(label)))
                    .collect();
                names.extend(
                    picked
                        .iter()
                        .filter_map(|v| v["other"].as_str())
                        .map(|other| other.trim().to_owned())
                        .filter(|other| !other.is_empty()),
                );
                if self.place == Place::Alone && names.iter().any(|name| name.contains(',')) {
                    names.join("\n")
                } else {
                    list(&names)
                }
            }
            Kind::Number { unit, .. } => span(value, unit),
            Kind::Date { .. } => span(value, ""),
            Kind::Boolean => cell(value),
            Kind::Text { .. } | Kind::File { .. } => {
                value.as_str().unwrap_or_default().trim().to_owned()
            }
            Kind::Table { edit, .. } if edit.is_empty() => list(&cells(value)),
            Kind::Table {
                columns,
                rows,
                edit,
            } => {
                let mut changes = Vec::new();
                for row in rows {
                    for column in edit {
                        let at = columns.iter().position(|name| name == column);
                        let was = at.and_then(|i| row.get(i)).map_or("", String::as_str);
                        let now = value[&row[0]][column].as_str().map(str::trim);
                        if let Some(now) = now.filter(|now| *now != was) {
                            let now = if now.is_empty() { "empty" } else { now };
                            changes.push(format!("{}, {column}: {now}", row[0]));
                        }
                    }
                }
                if changes.is_empty() {
                    NO_CHANGES.into()
                } else {
                    changes.join("\n")
                }
            }
        }
    }

    /// Whether the answers are a numbered list to pick from.
    pub fn picks(&self) -> bool {
        match &self.kind {
            Kind::Choice { .. } => true,
            Kind::Table { edit, .. } => edit.is_empty(),
            _ => false,
        }
    }

    /// Whether the person may answer in words that are not in the list. A table to fix takes them
    /// too, because its cells cannot be reached in plain text.
    pub fn open(&self) -> bool {
        match &self.kind {
            Kind::Choice { closed, .. } => !closed,
            Kind::Table { edit, .. } => !edit.is_empty(),
            _ => false,
        }
    }

    /// Whether the field is asked, given the words of the answers before it.
    pub fn applies(&self, before: &Map<String, Value>) -> bool {
        self.when.as_ref().is_none_or(|(name, is)| {
            let said = before.get(name).and_then(Value::as_str).unwrap_or_default();
            // Several answers are one line, and the one asked for may be among them.
            let among = |mark: char| said.split(mark).any(|part| part.trim() == is);
            said == is || among(';') || among(',')
        })
    }

    fn print(&self, help: &str, now: &str) -> String {
        let mut lines = vec![self.label.clone()];
        let mut about = |words: String| {
            if !words.is_empty() {
                lines[0].push_str(", ");
                lines[0].push_str(&words);
            }
        };
        match &self.kind {
            Kind::Choice { .. } => {}
            Kind::Number {
                min,
                max,
                unit,
                pair,
            } => {
                let unit = if unit.is_empty() {
                    String::new()
                } else {
                    format!(" {unit}")
                };
                about(match (min, max) {
                    (Some(min), Some(max)) => {
                        format!("{} to {}{unit}", number(*min), number(*max))
                    }
                    (Some(min), None) => format!("{}{unit} or more", number(*min)),
                    (None, Some(max)) => format!("{}{unit} or less", number(*max)),
                    (None, None) if unit.is_empty() => "a number".into(),
                    (None, None) => format!("a number ({})", unit.trim()),
                });
                if *pair {
                    about("from and to".into());
                }
            }
            Kind::Text { .. } => {}
            Kind::Boolean => about("yes or no".into()),
            Kind::Date { pair } => about(
                if *pair {
                    "two dates like 2026-11-02 to 2026-11-30"
                } else {
                    "a date like 2026-11-02"
                }
                .into(),
            ),
            Kind::File { folder } => about(if *folder { "a folder" } else { "a file" }.into()),
            Kind::Table { edit, .. } if edit.is_empty() => {}
            Kind::Table { edit, .. } => about(format!("to fix: {}", list(edit))),
        }
        if self.place == Place::Field {
            if !now.is_empty() && now != NO_CHANGES {
                about(format!("now {}", now.replace('\n', " ")));
            } else if self.required {
                about("required".into());
            }
        }
        if !help.is_empty() {
            lines.push(help.to_owned());
        }
        match &self.kind {
            Kind::Choice {
                options,
                many,
                closed,
            } => {
                for (i, option) in options.iter().enumerate() {
                    let mut line = format!("{}. {}", i + 1, option.label);
                    if !option.note.is_empty() {
                        line.push_str(&format!(" ({})", option.note));
                    }
                    lines.push(line);
                }
                match (many, closed) {
                    (false, false) => lines.push("Or write your own answer.".into()),
                    (true, false) => {
                        lines.push("Choose one or more, or write your own answer.".into());
                    }
                    (true, true) => lines.push("Choose one or more.".into()),
                    (false, true) => {}
                }
            }
            Kind::Table { columns, rows, .. } => {
                if columns.len() > 1 {
                    lines.push(columns.join(", "));
                }
                for (i, row) in rows.iter().take(ROWS_SHOWN).enumerate() {
                    lines.push(format!("{}. {}", i + 1, row.join(", ")));
                }
                if rows.len() > ROWS_SHOWN {
                    lines.push(format!("And {} more rows.", rows.len() - ROWS_SHOWN));
                }
            }
            _ => {}
        }
        lines.join("\n")
    }
}

const NO_CHANGES: &str = "no changes";

/// The questions of a view, in the order they are drawn. Empty when it asks nothing.
///
/// `surface` is the view's list of A2UI messages: one block of an answer, or what a waiting
/// question carries. A list that does not validate asks nothing.
pub fn plain(surface: &[Value]) -> Vec<PlainAsk> {
    fold(surface)
        .unwrap_or_default()
        .iter()
        .flat_map(asks)
        .collect()
}

fn asks(surface: &Surface) -> Vec<PlainAsk> {
    let parts = in_order(surface);
    let questions = parts.iter().filter(|c| c["component"] == "Question");
    let place = if questions.clone().count() > 1 {
        Place::Together
    } else {
        Place::Alone
    };
    let form = parts.iter().filter(|c| c["component"] == "Form");
    questions
        .filter_map(|c| question(c, place))
        .chain(form.flat_map(|c| fields(c)))
        .collect()
}

pub(super) fn question(c: &Value, place: Place) -> Option<PlainAsk> {
    let mut field = c.clone();
    let parts = field.as_object_mut()?;
    for (to, from) in [("name", "id"), ("label", "question"), ("help", "note")] {
        let value = parts.get(from).cloned().unwrap_or_default();
        parts.insert(to.into(), value);
    }
    parts.insert("type".into(), "choice".into());
    parts.insert("required".into(), true.into());
    PlainAsk::read(&field, place)
}

/// The fields of a `Form`, or of `Controls`.
pub(super) fn fields(c: &Value) -> Vec<PlainAsk> {
    read(items(&c["fields"]), Place::Field)
}

fn read(fields: &[Value], place: Place) -> Vec<PlainAsk> {
    let mut asks: Vec<PlainAsk> = Vec::new();
    for field in fields {
        let Some(mut ask) = PlainAsk::read(field, place) else {
            continue;
        };
        let when = &field["when"];
        ask.when = when["name"].as_str().map(|name| {
            let before = asks.iter().find(|ask| ask.name == name);
            let is = before.map(|ask| ask.value_words(&ask.start(&when["is"])));
            (name.to_owned(), is.unwrap_or_default())
        });
        asks.push(ask);
    }
    asks
}

fn in_order(surface: &Surface) -> Vec<&Value> {
    let mut found = Vec::new();
    let mut pending = vec!["root"];
    while let Some(id) = pending.pop() {
        let Some(component) = surface.components.get(id) else {
            continue;
        };
        found.push(component);
        let below: Vec<&str> = children(component).collect();
        pending.extend(below.into_iter().rev());
    }
    found
}

/// The words a typed reply stands for: `2`, `1,3` and a label name the answers of a choice or the
/// rows of a table, and any other field takes its value as a person writes it.
///
/// `None` when the reply is none of those. For an open question it is then the person's own words.
pub fn words(ask: &PlainAsk, reply: &str) -> Option<String> {
    let reply = plain_text(reply, matches!(ask.kind, Kind::Text { long: true }));
    if reply.is_empty() {
        return None;
    }
    let value = match &ask.kind {
        Kind::Choice { options, many, .. } => {
            let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
            let picked = picked(&reply, &labels, options.len(), *many)?;
            picked.into_iter().map(|i| labels[i]).collect()
        }
        Kind::Table { rows, edit, .. } if edit.is_empty() => {
            let names: Vec<&str> = rows.iter().map(|row| row[0].as_str()).collect();
            let picked = picked(&reply, &names, names.len(), true)?;
            picked.into_iter().map(|i| names[i]).collect()
        }
        // A cell is fixed in the app. Here the table is sent as it is, or the person writes.
        Kind::Table { .. } => return None,
        Kind::Number {
            min,
            max,
            unit,
            pair,
        } => {
            let text = reply.strip_suffix(unit.as_str()).unwrap_or(&reply).trim();
            let fits = |part: &str| {
                let n = part.trim().parse::<f64>().ok().filter(|n| n.is_finite())?;
                (n >= min.unwrap_or(f64::MIN) && n <= max.unwrap_or(f64::MAX)).then_some(n)
            };
            let parts = parts(text, *pair)?
                .into_iter()
                .map(fits)
                .collect::<Option<Vec<f64>>>()?;
            if parts.len() == 2 && parts[0] > parts[1] {
                return None;
            }
            Value::from(parts)
        }
        Kind::Date { pair } => {
            let parts = parts(&reply, *pair)?;
            let valid = parts.iter().all(|part| is_date(part)) && parts.is_sorted();
            if !valid {
                return None;
            }
            Value::from(parts)
        }
        Kind::Boolean => match reply.to_lowercase().as_str() {
            "y" | "yes" | "true" | "on" => true.into(),
            "n" | "no" | "false" | "off" => false.into(),
            _ => return None,
        },
        Kind::Text { .. } | Kind::File { .. } => reply.into(),
    };
    Some(ask.value_words(&value))
}

/// The places named by a reply, in the order they are drawn. A label wins over a place, so `5`
/// picks the answer 5 wherever it stands.
fn picked(reply: &str, names: &[&str], count: usize, many: bool) -> Option<Vec<usize>> {
    let find = |part: &str| {
        let part = part.trim();
        let folded = part.to_lowercase();
        names
            .iter()
            .position(|name| *name == part)
            .or_else(|| names.iter().position(|name| name.to_lowercase() == folded))
            .or_else(|| {
                let place = part.trim_end_matches('.').parse::<usize>().ok()?;
                (1..=count).contains(&place).then(|| place - 1)
            })
    };
    if let Some(one) = find(reply) {
        return Some(vec![one]);
    }
    if !many {
        return None;
    }
    let split = |marks: &[char]| {
        reply
            .split(marks)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(find)
            .collect::<Option<Vec<usize>>>()
            .filter(|found| !found.is_empty())
    };
    let mut found = split(&[';'])
        .or_else(|| split(&[',', ';']))
        .or_else(|| split(&[',', ';', ' ']))?;
    found.sort_unstable();
    found.dedup();
    Some(found)
}

/// One value, or the two of a range written `18 to 65`.
fn parts(text: &str, pair: bool) -> Option<Vec<&str>> {
    let parts: Vec<&str> = text.split(" to ").map(str::trim).collect();
    (parts.len() == if pair { 2 } else { 1 }).then_some(parts)
}

fn is_date(text: &str) -> bool {
    static DATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$").unwrap());
    DATE.is_match(text) && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

/// One line that says what is asked, for a client that draws the parts below it.
pub fn heading(surface: &[Value], asks: &[PlainAsk]) -> String {
    let title = || {
        let surfaces = fold(surface).unwrap_or_default();
        let mut components = surfaces.iter().flat_map(|s| s.components.values());
        let form = components.find(|c| c["component"] == "Form")?;
        ["title", "note"]
            .iter()
            .map(|key| cell(&form[key]))
            .find(|words| !words.is_empty())
    };
    match asks {
        [ask] if ask.place == Place::Alone => ask.label.clone(),
        [ask, ..] if ask.place == Place::Together => "Please answer these questions.".into(),
        _ => title().unwrap_or_else(|| "Please fill this in.".into()),
    }
}

/// A whole answer from the words of each question or field, by name: what the person's message
/// says, what a terminal shows and what a waiting question gives back to the model.
///
/// Nothing that was left empty is in it.
pub fn answer(asks: &[PlainAsk], said: &Map<String, Value>) -> String {
    let mut lines = Vec::new();
    for ask in asks {
        let words = said.get(&ask.name).and_then(Value::as_str).unwrap_or("");
        let words = words.trim();
        if words.is_empty() {
            continue;
        }
        lines.push(match (ask.place, &ask.kind) {
            (Place::Alone, _) => words.to_owned(),
            (Place::Together, _) => format!("{} {words}", ask.label),
            // Each change names its own row and column.
            (_, Kind::Table { edit, .. }) if !edit.is_empty() && words != NO_CHANGES => {
                words.to_owned()
            }
            _ => format!("{}: {words}", ask.label),
        });
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::compile_express;
    use super::*;
    use serde_json::json;

    fn view(source: &str) -> Vec<PlainAsk> {
        plain(&compile_express(source).unwrap_or_else(|e| panic!("{e}: {source}")))
    }

    /// The cases the desktop app writes the same words for.
    #[test]
    fn the_words_of_an_answer_are_the_ones_the_app_sends() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/a2ui/answers.json")).unwrap();
        assert!(cases.len() > 15);
        for case in &cases {
            let fields = case["fields"].as_array().unwrap();
            let place = match (case["kind"].as_str().unwrap(), fields.len()) {
                ("question", 1) => Place::Alone,
                ("question", _) => Place::Together,
                _ => Place::Field,
            };
            let asks = super::read(fields, place);
            assert_eq!(asks.len(), fields.len());
            let mut said = Map::new();
            for (ask, field) in asks.iter().zip(fields) {
                let hidden = ask.more && case["moreOpened"] != true;
                if !hidden && ask.applies(&said) {
                    let start = ask.start(&field["value"]);
                    let value = case["values"].get(&ask.name).unwrap_or(&start);
                    said.insert(ask.name.clone(), ask.value_words(value).into());
                }
            }
            assert_eq!(answer(&asks, &said), case["words"], "{}", case["name"]);
            // What the app sends for a waiting question, put together here, is the same message.
            said.retain(|_, words| words != "");
            assert_eq!(Value::Object(said), case["byField"], "{}", case["name"]);
            let sent = case["byField"].as_object().unwrap();
            assert_eq!(answer(&asks, sent), case["words"], "{}", case["name"]);
        }
    }

    #[test]
    fn numbers_are_written_as_the_app_writes_them() {
        for (n, text) in [
            (7.0, "7"),
            (-0.0, "0"),
            (0.05, "0.05"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (0.000_001, "0.000001"),
            (0.000_000_05, "5e-8"),
            (-1.5e-9, "-1.5e-9"),
        ] {
            assert_eq!(number(n), text);
        }
    }

    #[test]
    fn a_question_reads_as_numbered_text_and_takes_a_number_or_a_label() {
        let source = r#"root = Question("S07 and S11 have each other's sex markers. What should I do?", [{label:"Swap their labels", note:"Both then match the sample sheet"}, {label:"Leave both out", note:"The model keeps 14 samples"}, "Keep them as they are"], value="Swap their labels")"#;
        let asks = view(source);
        assert_eq!(asks.len(), 1);
        let ask = &asks[0];
        assert_eq!(
            ask.text,
            "S07 and S11 have each other's sex markers. What should I do?\n\
             1. Swap their labels (Both then match the sample sheet)\n\
             2. Leave both out (The model keeps 14 samples)\n\
             3. Keep them as they are\n\
             Or write your own answer."
        );
        assert_eq!(ask.suggested, None, "Enter never answers a question");
        for reply in ["2", " 2. ", "leave both out", "Leave\u{a0}both out"] {
            assert_eq!(words(ask, reply).as_deref(), Some("Leave both out"));
        }
        for reply in ["", "0", "4", "1,3", "Swap, but only S07", "2 of them"] {
            assert_eq!(words(ask, reply), None, "{reply}");
        }
        assert_eq!(
            answer(
                &asks,
                json!({"root": "Leave both out"}).as_object().unwrap()
            ),
            "Leave both out"
        );
    }

    #[test]
    fn several_answers_are_named_by_numbers_or_labels_and_kept_in_order() {
        let ask = &view(
            r#"root = Question("Export as what?", ["CSV table", "PDF figure", "R script"], many=true)"#,
        )[0];
        for reply in [
            "3,1",
            "1 3",
            "1; 3",
            "r script, CSV table",
            "1, R script, 1",
        ] {
            assert_eq!(
                words(ask, reply).as_deref(),
                Some("CSV table, R script"),
                "{reply}"
            );
        }
        assert_eq!(words(ask, "1, a Stata file"), None);
        assert!(ask
            .text
            .ends_with("Choose one or more, or write your own answer."));

        let ask =
            &view(r#"root = Question("Where?", ["Puno, Peru", "Lima"], many=true, closed=true)"#)
                [0];
        assert_eq!(words(ask, "Puno, Peru").as_deref(), Some("Puno, Peru"));
        assert_eq!(words(ask, "1,2").as_deref(), Some("Puno, Peru\nLima"));
        assert!(ask.text.ends_with("\nChoose one or more."));
    }

    #[test]
    fn an_answer_that_is_a_number_wins_over_its_place() {
        let ask = &view(r#"root = Question("How many clusters?", [2, 5, 10], closed=true)"#)[0];
        assert_eq!(words(ask, "2").as_deref(), Some("2"));
        assert_eq!(words(ask, "5").as_deref(), Some("5"));
        assert_eq!(words(ask, "3").as_deref(), Some("10"));
    }

    #[test]
    fn each_field_says_what_fits_and_takes_only_that() {
        let asks = view(
            r#"root = Form("Run", [
              {name:"w", label:"Width", type:"number", value:7, min:3, max:12, step:0.5, unit:"in"},
              {name:"a", label:"Age", type:"number", value:[18,65], min:0, unit:"years"},
              {name:"n", label:"Run name", type:"text", required:true, help:"As in the lab book"},
              {name:"k", label:"Keep pairs", type:"boolean"},
              {name:"d", label:"From", type:"date", value:"2026-11-02"},
              {name:"to", label:"Save to", type:"file", folder:true, value:"~/out"},
              {name:"look", label:"Look", type:"choice", options:["Boxes","Points"], value:"Boxes", closed:true},
              {name:"s", label:"Point size", type:"number", value:3, when:{name:"look", is:"Points"}},
              {name:"h", label:"Height", type:"number", when:{name:"w", is:7}}
            ])"#,
        );
        let texts: Vec<&str> = asks.iter().map(|ask| ask.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Width, 3 to 12 in, now 7 in",
                "Age, 0 years or more, from and to, now 18 to 65 years",
                "Run name, required\nAs in the lab book",
                "Keep pairs, yes or no, now No",
                "From, a date like 2026-11-02, now 2026-11-02",
                "Save to, a folder, now ~/out",
                "Look, now Boxes\n1. Boxes\n2. Points",
                "Point size, a number, now 3",
                "Height, a number",
            ]
        );
        let suggested: Vec<Option<&str>> =
            asks.iter().map(|ask| ask.suggested.as_deref()).collect();
        assert_eq!(suggested[0], Some("7 in"));
        assert_eq!(suggested[2], None);
        for (i, reply, expected) in [
            (0, "7.5", Some("7.5 in")),
            (0, "7.5 in", Some("7.5 in")),
            (0, "13", None),
            (0, "wide", None),
            (0, "nan", None),
            (1, "20 to 40", Some("20 to 40 years")),
            (1, "40 to 20", None),
            (1, "20", None),
            (2, "  Run\t3 ", Some("Run 3")),
            (3, "Y", Some("Yes")),
            (3, "off", Some("No")),
            (3, "maybe", None),
            (4, "2026-02-28", Some("2026-02-28")),
            (4, "2026-02-30", None),
            (4, "2 Nov", None),
            (5, "/data/run 3", Some("/data/run 3")),
            (6, "2", Some("Points")),
        ] {
            assert_eq!(words(&asks[i], reply).as_deref(), expected, "{i} {reply}");
        }
        let before = |look: &str| json!({"look": look}).as_object().unwrap().clone();
        assert!(asks[7].applies(&before("Points")));
        assert!(!asks[7].applies(&before("Boxes")));
        assert!(asks[0].applies(&Map::new()));
        assert!(!asks[8].applies(&Map::new()));
        assert!(asks[8].applies(json!({"w": "7 in"}).as_object().unwrap()));
    }

    #[test]
    fn a_table_prints_twenty_rows_and_its_rows_are_picked_by_number_or_name() {
        let rows: Vec<Value> = (1..=24).map(|i| json!([format!("S{i:02}"), i])).collect();
        let form = json!([{"version":"1.0","createSurface":{
            "surfaceId":"a","catalogId":super::super::CATALOG_ID,"components":[
                {"id":"root","component":"Form","title":"Which?","fields":[
                    {"name":"s","label":"Samples","type":"table","columns":["Sample","Reads"],
                     "rows":rows,"value":["S02"]}]}]
        }}]);
        let ask = &plain(form.as_array().unwrap())[0];
        let lines: Vec<&str> = ask.text.lines().collect();
        assert_eq!(
            lines[..3],
            ["Samples, now S02", "Sample, Reads", "1. S01, 1"]
        );
        assert_eq!(lines.last(), Some(&"And 4 more rows."));
        assert_eq!(lines.len(), 23);
        assert_eq!(words(ask, "24, s03").as_deref(), Some("S03, S24"));
        assert_eq!(words(ask, "25"), None);

        let ask = &view(
            r#"root = Form("Dates", [{name:"d", label:"Dates", type:"table", columns:["Sample","Collected"], rows:[["S07","2026-03-14"]], edit:["Collected"]}])"#,
        )[0];
        assert!(ask.text.starts_with("Dates, to fix: Collected\n"));
        assert_eq!(ask.suggested.as_deref(), Some("no changes"));
        assert_eq!(words(ask, "1"), None);
    }

    #[test]
    fn a_whole_answer_reads_the_way_the_block_was_asked() {
        let said = |value: Value| value.as_object().unwrap().clone();
        let two = view(
            "root = Column([a, b])\na = Question(\"Which control group?\", [\"Sea level residents\", \"GTEx\"])\nb = Question(\"Which site?\", [\"Puno\", \"Lima\"])",
        );
        assert_eq!(two.len(), 2);
        assert_eq!(
            answer(
                &two,
                &said(json!({"b": "Puno", "a": "GTEx", "other": "left out"}))
            ),
            "Which control group? GTEx\nWhich site? Puno"
        );
        assert_eq!(answer(&two, &said(json!({"b": " "}))), "");
        let form = view(
            r#"root = Form("Dates", [{name:"d", label:"Dates", type:"table", columns:["Sample","Collected"], rows:[["S07","2026-03-14"]], edit:["Collected"]}, {name:"k", label:"Keep pairs", type:"boolean"}])"#,
        );
        assert_eq!(
            answer(
                &form,
                &said(json!({"d": "S07, Collected: 2026-03-15", "k": "Yes"}))
            ),
            "S07, Collected: 2026-03-15\nKeep pairs: Yes"
        );
        assert_eq!(
            answer(&form, &said(json!({"d": "no changes"}))),
            "Dates: no changes"
        );
    }

    #[test]
    fn a_view_without_a_question_asks_nothing() {
        assert!(view(r#"root = Text("Ready")"#).is_empty());
        assert!(plain(&[json!({"version": "1.0"})]).is_empty());
    }
}
