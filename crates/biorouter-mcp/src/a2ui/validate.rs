use super::answer::{cell, choices, label_for};
use super::{Checked, Refusal, CATALOG, MAX_DEPTH};
use crate::protected_fields;
use crate::untrusted_text::plain_text;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

// Only compile this embedded catalog. No schema identifier, definition or
// reference from a message is passed to the schema compiler.
static COMPONENTS: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    jsonschema::validator_for(&json!({
        "$defs": CATALOG["$defs"],
        "components": CATALOG["components"],
        "$ref": "#/$defs/anyComponent",
    }))
    .expect("bundled A2UI component schemas")
});

pub(super) fn catalog(component: &Value) -> Checked<()> {
    if !COMPONENTS.is_valid(component) {
        return Err("A component does not match the Biorouter A2UI catalog.");
    }
    Ok(())
}

fn valid_key(key: &str) -> bool {
    !matches!(key, "__proto__" | "constructor" | "prototype") && !key.starts_with('@')
}

pub(super) fn id(value: &Value) -> Checked<&str> {
    static ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            CATALOG["$defs"]["Id"]["pattern"]
                .as_str()
                .expect("catalog ID pattern"),
        )
        .expect("valid catalog ID pattern")
    });
    value
        .as_str()
        .filter(|s| valid_key(s) && ID.is_match(s))
        .ok_or("Invalid A2UI identifier.")
}

fn safe_text(text: &str) -> Checked<()> {
    static MARKUP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<!--|<!doctype|</?[a-z][^>]*>").unwrap());
    if text.chars().any(|c| {
        (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || crate::untrusted_text::is_bidi_control(c)
    }) || MARKUP.is_match(text)
    {
        return Err("A2UI requires plain text without HTML or control sequences.");
    }
    Ok(())
}

pub(super) fn safe_json(value: &Value, depth: usize, paths: bool) -> Checked<()> {
    if depth > MAX_DEPTH {
        return Err("A2UI data exceeds the nesting limit.");
    }
    match value {
        Value::Array(list) => {
            for item in list {
                safe_json(item, depth + 1, paths)?;
            }
        }
        Value::Object(map) => {
            for (name, item) in map {
                safe_text(name)?;
                if paths && name == "@path" && map.len() == 1 {
                    pointer(item.as_str().ok_or("Invalid data binding.")?)?;
                } else if !valid_key(name) {
                    return Err("Unsupported A2UI property.");
                }
                safe_json(item, depth + 1, paths)?;
            }
        }
        Value::String(s) => safe_text(s)?,
        _ => {}
    }
    Ok(())
}

pub(super) fn pointer(path: &str) -> Checked<Vec<String>> {
    if path.is_empty() || path == "/" {
        return Ok(Vec::new());
    }
    let mut tokens = Vec::new();
    for part in path
        .strip_prefix('/')
        .ok_or("Invalid JSON Pointer.")?
        .split('/')
    {
        if tokens.len() == MAX_DEPTH || part.split('~').skip(1).any(|s| !s.starts_with(['0', '1']))
        {
            return Err("Invalid JSON Pointer.");
        }
        let key = part.replace("~1", "/").replace("~0", "~");
        if !valid_key(&key) {
            return Err("Unsupported data model path.");
        }
        tokens.push(key);
    }
    Ok(tokens)
}

pub(super) fn index(key: &str, len: usize) -> Checked<usize> {
    key.parse::<usize>()
        .ok()
        .filter(|i| *i < len && i.to_string() == key)
        .ok_or("Invalid array index in an A2UI data path.")
}

fn lookup<'a>(mut value: &'a Value, path: &str) -> Checked<&'a Value> {
    for key in pointer(path)? {
        value = match value {
            Value::Array(list) => &list[index(&key, list.len())?],
            _ => value
                .get(key.as_str())
                .ok_or("A bound A2UI value is missing.")?,
        };
    }
    Ok(value)
}

pub(super) fn charge(value: &Value, budget: &mut usize) -> Checked<()> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| "Invalid A2UI data.")?
        .len();
    *budget = budget
        .checked_sub(bytes)
        .ok_or("A2UI data exceeds 1 MiB.")?;
    Ok(())
}

fn bind(value: &mut Value, model: &Value, remaining: &mut usize) -> Checked<()> {
    match value {
        Value::Object(map) => {
            if let Some(path) = map.get("@path").and_then(Value::as_str) {
                let replacement = lookup(model, path)?;
                // A short pointer may repeat a large array. Charge each copy
                // before allocating it, including repeated uses within a field.
                charge(replacement, remaining)?;
                *value = replacement.clone();
            } else {
                for item in map.values_mut() {
                    bind(item, model, remaining)?;
                }
            }
        }
        Value::Array(list) => {
            for item in list {
                bind(item, model, remaining)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn resolve(
    component: &mut Value,
    model: &Value,
    budget: &mut usize,
) -> Result<(), Refusal> {
    let mut available = *budget;
    bind(component, model, &mut available)?;
    charge(component, budget)?;
    safe_json(component, 0, false)?;
    catalog(component)?;
    no_secret_asked(component)?;
    semantic_checks(component)?;
    Ok(())
}

/// What no question asks for or suggests. The words for a password, a code, a card and a key are
/// [`crate::protected_fields`], the ones the Biorouter Browser and Biorouter Copilot go by, so
/// "Pin site infection" and "Study card number" are questions like any other. A form has only its
/// labels to go by, so they are read more strictly than a page's. The catalog's `neverAsked`, which
/// the app reads too, adds identity numbers and the shapes of keys and secret files. This is an
/// extra check for what is plainly a secret. A model that asks in other words is why a key shape in
/// an answer is held back as well, and the secret guard still refuses to read a protected file.
struct NeverAsked {
    label_parts: Vec<&'static str>,
    label_words: Vec<&'static str>,
    key: Regex,
    path: Regex,
}

static NEVER_ASKED: LazyLock<NeverAsked> = LazyLock::new(|| {
    let words = |key: &str| {
        let words = list(&CATALOG["neverAsked"][key]).iter();
        words.filter_map(Value::as_str).collect()
    };
    let pattern = |key: &str| CATALOG["neverAsked"][key].as_str().expect("a pattern");
    NeverAsked {
        label_parts: words("labelParts"),
        label_words: words("labelWords"),
        key: Regex::new(pattern("keys")).expect("a valid pattern"),
        path: Regex::new(&format!("(?i){}", pattern("paths"))).expect("a valid pattern"),
    }
});

const CREDENTIALS: &str = "A2UI cannot request credentials.";
const QUOTED: usize = 80;

/// The words of a component that ask, and the names a model gives its fields.
fn no_secret_asked(c: &Value) -> Result<(), Refusal> {
    match c["component"].as_str() {
        Some("Question") => input_label(&c["question"])?,
        Some("Form") => input_label(&c["title"])?,
        Some("TextField") => {
            input_label(&c["label"])?;
            return input_name(&c["id"]);
        }
        Some("ParameterForm") => {
            for field in list(&c["fields"]).iter().filter(|f| f["type"] == "text") {
                input_label(&field["label"])?;
                input_name(&field["name"])?;
            }
            return Ok(());
        }
        Some("Controls") => {}
        _ => return Ok(()),
    }
    input_label(&c["note"])?;
    for field in list(&c["fields"]) {
        input_label(&field["label"])?;
        input_label(&field["help"])?;
        input_name(&field["name"])?;
        list(&field["edit"]).iter().try_for_each(input_label)?;
    }
    Ok(())
}

/// Words a person reads: a label, a question, a note.
fn input_label(value: &Value) -> Result<(), Refusal> {
    asked(value, protected_fields::form_asks_for_secret)
}

/// The name a model gives a field, which can say more than its label.
fn input_name(value: &Value) -> Result<(), Refusal> {
    asked(value, |name| {
        protected_fields::protected_identifier(name).is_some()
    })
}

/// Refuses words that ask for a secret, and quotes them, so the model knows which question of a
/// long form to leave out. A label that holds a key itself is not repeated.
fn asked(value: &Value, is_secret: fn(&str) -> bool) -> Result<(), Refusal> {
    let label = plain_text(value.as_str().unwrap_or_default(), false);
    let lower = label.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let joined = words.concat();
    let never = &*NEVER_ASKED;
    if is_secret(&label)
        || never.label_parts.iter().any(|&part| joined.contains(part))
        || words.iter().any(|word| never.label_words.contains(word))
    {
        if never.key.is_match(&label) {
            return Err(CREDENTIALS.into());
        }
        let line = label.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut quoted: String = line.chars().take(QUOTED).collect();
        if quoted.len() < line.len() {
            quoted = format!("{}…", quoted.trim_end());
        }
        return Err(format!(
            "A2UI cannot request credentials: \"{quoted}\" asks for a password, a code, a payment \
             card, a key or an account number. The person enters those where they belong, never in \
             a chat. Ask for the rest without that question."
        )
        .into());
    }
    Ok(())
}

/// No text of a question, its answers and suggested values included, holds a provider's key.
fn no_key(value: &Value) -> Checked<()> {
    match value {
        Value::String(text) if NEVER_ASKED.key.is_match(&plain_text(text, false)) => {
            Err(CREDENTIALS)
        }
        Value::Array(items) => items.iter().try_for_each(no_key),
        Value::Object(fields) => fields.values().try_for_each(no_key),
        _ => Ok(()),
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn unique<'a>(items: impl Iterator<Item = &'a Value>) -> Checked<HashSet<&'a str>> {
    let mut seen = HashSet::new();
    for item in items {
        let key = item.as_str().ok_or("Expected a name or label.")?;
        if !seen.insert(key) {
            return Err("Duplicate name or option in A2UI content.");
        }
    }
    Ok(seen)
}

fn form(fields: &[Value]) -> Checked<()> {
    unique(fields.iter().map(|field| &field["name"]))?;
    for field in fields {
        id(&field["name"])?;
        match field["type"].as_str() {
            Some("number") => {
                let min = field["min"].as_f64().unwrap_or(f64::NEG_INFINITY);
                let max = field["max"].as_f64().unwrap_or(f64::INFINITY);
                if min > max
                    || field["value"]
                        .as_f64()
                        .is_some_and(|n| !(min..=max).contains(&n))
                {
                    return Err("Invalid numeric range in a parameter form.");
                }
            }
            Some("select") => {
                let choices = unique(list(&field["options"]).iter())?;
                if field["value"]
                    .as_str()
                    .is_some_and(|v| !choices.contains(v))
                {
                    return Err("The selected parameter is unavailable.");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The options of a question or a field, and the one the author would pick.
fn choice(c: &Value) -> Checked<()> {
    let options = choices(&c["options"]);
    let mut seen = HashSet::new();
    if options
        .iter()
        .any(|o| o.label.is_empty() || !seen.insert(&o.label))
    {
        return Err("Give each option a label of its own.");
    }
    let many = c["many"].as_bool().unwrap_or(false);
    let known = |value: &Value| label_for(&options, value).is_some();
    match c.get("value") {
        None => Ok(()),
        Some(Value::Array(_)) if !many => Err("Only a choice with many takes a list as its value."),
        Some(Value::Array(values)) if values.iter().all(known) => Ok(()),
        Some(Value::Array(_)) => Err("A suggested value must be one of the options."),
        Some(_) if many => Err("A choice with many takes a list as its value."),
        Some(value) if known(value) => Ok(()),
        Some(_) => Err("A suggested value must be one of the options."),
    }
}

fn number(c: &Value) -> Checked<()> {
    let min = c["min"].as_f64().unwrap_or(f64::NEG_INFINITY);
    let max = c["max"].as_f64().unwrap_or(f64::INFINITY);
    if min >= max || c["step"].as_f64().is_some_and(|step| step <= 0.0) {
        return Err("A number needs min below max and a step above zero.");
    }
    let value = &c["value"];
    let parts = value.as_array().map_or(std::slice::from_ref(value), |v| v);
    let inside = |n: &f64| (min..=max).contains(n);
    let parts: Vec<f64> = parts.iter().filter_map(Value::as_f64).collect();
    if !parts.iter().all(inside) || !parts.is_sorted() {
        return Err("A suggested number must be inside its range.");
    }
    Ok(())
}

const ROW_NAME: usize = 120;
const EDITED_CELL: usize = 60;

fn table(c: &Value) -> Checked<()> {
    let columns: Vec<String> = list(&c["columns"]).iter().map(cell).collect();
    let rows: Vec<Vec<String>> = list(&c["rows"])
        .iter()
        .map(|row| list(row).iter().map(cell).collect())
        .collect();
    if rows.iter().any(|row| row.len() != columns.len()) {
        return Err("Every row of a table needs one cell for each column.");
    }
    let mut names = HashSet::new();
    for row in &rows {
        let name = row[0].as_str();
        if name.is_empty() || name.chars().count() > ROW_NAME || !names.insert(name) {
            return Err(
                "The first column names each row, differently and in at most 120 characters.",
            );
        }
    }
    let edit = list(&c["edit"]);
    let picked = list(&c["value"]);
    if !edit.is_empty() && !picked.is_empty() {
        return Err("A table is to pick from or to edit, not both.");
    }
    if picked
        .iter()
        .any(|name| !names.contains(cell(name).as_str()))
    {
        return Err("A picked row must be one of the rows.");
    }
    let mut edited = HashSet::new();
    for name in edit {
        let name = cell(name);
        let mut found = (0..columns.len()).filter(|&i| columns[i] == name);
        let at = match (found.next(), found.next()) {
            (Some(at), None) if at > 0 => at,
            _ => return Err("Only a column after the first can be edited, by its own name."),
        };
        if rows.iter().any(|row| row[at].chars().count() > EDITED_CELL) {
            return Err("A cell to edit holds at most 60 characters.");
        }
        if !edited.insert(name) {
            return Err("Name each column to edit once.");
        }
    }
    Ok(())
}

/// A path as a person would write it: from the root, the home folder or a drive, on one line. Never
/// one that holds keys or passwords.
fn file(c: &Value) -> Checked<()> {
    static START: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:~?/|[A-Za-z]:[\\/])[^\r\n]*$").unwrap());
    let Some(path) = c["value"].as_str() else {
        return Ok(());
    };
    if !START.is_match(path) {
        return Err("A suggested path starts with / or ~/ and is on one line.");
    }
    if NEVER_ASKED.path.is_match(&plain_text(path, false)) {
        return Err(CREDENTIALS);
    }
    Ok(())
}

fn fields(c: &Value) -> Checked<()> {
    let mut names = HashSet::new();
    for field in list(&c["fields"]) {
        if cell(&field["label"]).is_empty() {
            return Err("A field needs a label.");
        }
        let when = &field["when"]["name"];
        if when.as_str().is_some_and(|name| !names.contains(name)) {
            return Err("A field can only wait for a field before it.");
        }
        if !names.insert(id(&field["name"])?) {
            return Err("Duplicate field name.");
        }
        if field["more"] == true && field["required"] == true {
            return Err("A field behind More options cannot be required.");
        }
        let kind = field["type"].as_str().unwrap_or_default();
        if c["component"] == "Controls"
            && (!matches!(kind, "number" | "choice" | "boolean") || field["many"] == true)
        {
            return Err("Controls take a number, a choice of one, or a boolean.");
        }
        match kind {
            "choice" => choice(field)?,
            "number" => number(field)?,
            "table" => table(field)?,
            "file" => file(field)?,
            _ => {}
        }
    }
    Ok(())
}

/// Every binding in a component, as its path.
fn bound<'a>(value: &'a Value, paths: &mut Vec<&'a str>) {
    match value {
        Value::Object(map) => {
            paths.extend(map.get("@path").and_then(Value::as_str));
            map.values().for_each(|item| bound(item, paths));
        }
        Value::Array(items) => items.iter().for_each(|item| bound(item, paths)),
        _ => {}
    }
}

/// What one block may ask, read before any value is filled in. An answer has one Send, so a block
/// holds up to three questions or one form. A question is plain text, so it cannot change while a
/// person reads it; only `Controls` follow the data, and only data the view shows.
pub(super) fn questions<'a>(
    surfaces: impl Iterator<Item = &'a HashMap<String, Value>>,
) -> Checked<()> {
    let (mut questions, mut forms) = (0, 0);
    for components in surfaces {
        let mut shown = Vec::new();
        for c in components.values().filter(|c| c["component"] != "Controls") {
            let before = shown.len();
            bound(c, &mut shown);
            let count = match c["component"].as_str() {
                Some("Question") => &mut questions,
                Some("Form") => &mut forms,
                _ => continue,
            };
            *count += 1;
            if shown.len() > before {
                return Err("A question or form is plain text. Only Controls use a $/ path.");
            }
        }
        let shown: Vec<Vec<String>> = shown.into_iter().map(pointer).collect::<Checked<_>>()?;
        for c in components.values().filter(|c| c["component"] == "Controls") {
            for field in list(&c["fields"]) {
                let path = field["value"]["@path"]
                    .as_str()
                    .ok_or("Set the value of each control to a $/ path.")?;
                let path = pointer(path)?;
                if !shown.iter().any(|read| path.starts_with(read)) {
                    return Err("Nothing in this view reads the path of a control.");
                }
            }
        }
    }
    if questions > 3 || forms > 1 || (questions > 0 && forms > 0) {
        return Err("One block asks up to three Questions, or one Form.");
    }
    Ok(())
}

fn semantic_checks(c: &Value) -> Checked<()> {
    let kind = c["component"].as_str().unwrap_or_default();
    if matches!(kind, "Question" | "Form" | "Controls") {
        no_key(c)?;
    }
    match kind {
        "Question" => {
            if cell(&c["question"]).is_empty() {
                return Err("A question needs words.");
            }
            choice(c)?;
        }
        "Form" | "Controls" => fields(c)?,
        "ParameterForm" => form(list(&c["fields"]))?,
        "Button" => {
            id(&c["action"]["event"]["name"])?;
        }
        "ChoicePicker" | "Decision" => {
            let choices = list(if c["component"] == "Decision" {
                &c["choices"]
            } else {
                &c["options"]
            });
            unique(choices.iter().map(|option| &option["label"]))?;
            let values = unique(choices.iter().map(|option| &option["value"]))?;
            if c["value"].as_str().is_some_and(|v| !values.contains(v)) {
                return Err("The selected option is unavailable.");
            }
        }
        "Heatmap" | "DataFrameViewer" => {
            let rows = list(&c["rows"]);
            let columns = list(&c["columns"]).len();
            let matrix = if c["component"] == "Heatmap" {
                list(&c["values"])
            } else {
                rows
            };
            if matrix.len() != rows.len() || matrix.iter().any(|row| list(row).len() != columns) {
                return Err("A2UI table dimensions do not match.");
            }
        }
        "NetworkGraph" | "PipelineGraph" => {
            let nodes = list(&c["nodes"]);
            let ids = unique(nodes.iter().map(|node| &node["id"]))?;
            for node in nodes {
                id(&node["id"])?;
            }
            for edge in list(&c["edges"]) {
                if !ids.contains(id(&edge["source"])?) || !ids.contains(id(&edge["target"])?) {
                    return Err("A graph edge refers to a missing node.");
                }
            }
        }
        "KaplanMeierPlot" => {
            let mut count = 0;
            for series in list(&c["series"]) {
                let points = list(&series["points"]);
                count += points.len();
                if count > 10_000
                    || points
                        .windows(2)
                        .any(|p| p[0]["time"].as_f64() > p[1]["time"].as_f64())
                {
                    return Err("Use at most 10,000 survival points in time order.");
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{input_label, input_name, NEVER_ASKED};
    use crate::secret_guard::SecretGuard;
    use serde_json::{json, Value};

    /// The table every reader of `protected_fields/words.json` passes, and what only a form adds.
    #[test]
    fn a_form_asks_for_measurements_and_never_for_a_secret() {
        let cases: Value =
            serde_json::from_str(include_str!("../protected_fields/cases.json")).unwrap();
        let rows = |key: &str| cases["words"][key].as_array().unwrap().clone();
        let form = |key: &str| cases["words"]["form"][key].as_array().unwrap().clone();
        // "Study PIN" is a question of a page, and refused here.
        let refused = form("protected");
        for label in rows("ordinary") {
            assert!(
                input_label(&label).is_ok() != refused.contains(&label),
                "{label}"
            );
        }
        for row in rows("protected") {
            assert!(input_label(&row["text"]).is_err(), "{}", row["text"]);
        }
        for label in form("ordinary") {
            assert_eq!(input_label(&label), Ok(()), "{label}");
        }
        for label in form("protected") {
            assert!(input_label(&label).is_err(), "{label}");
        }
        for row in rows("protectedNames") {
            assert!(input_name(&row["text"]).is_err(), "{}", row["text"]);
        }
        for name in rows("ordinaryNames") {
            assert_eq!(input_name(&name), Ok(()), "{name}");
        }
        for label in [
            "Your credentials",
            "SSN",
            "Social security number",
            "Bank account number",
            "Routing number",
            "Wallet seed phrase",
            "Your OTP code from the app",
        ] {
            assert!(input_label(&json!(label)).is_err(), "{label}");
        }
    }

    /// The refusal names the question, so the model can ask the other nine, on every way in.
    #[test]
    fn a_refused_form_says_which_question_asks_for_a_secret() {
        let ask = |label: &str| {
            json!([{"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": super::super::CATALOG_ID, "components": [{
                    "id": "root", "component": "Form", "title": "Visit 1", "fields": [
                        {"name": "quality", "label": "Quality", "type": "text"},
                        {"name": "extra", "label": label, "type": "text"},
                    ],
                }],
            }}])
            .to_string()
        };
        for label in ["Portal password", "Employee PIN", "P-card number"] {
            let error = super::super::parse_messages(&ask(label)).unwrap_err();
            let named = format!("cannot request credentials: \"{label}\" asks for");
            assert!(error.contains(&named), "{error}");
            let express = format!(
                "root = Form(title=\"Visit 1\", fields=[{{\"name\": \"extra\", \
                 \"label\": \"{label}\", \"type\": \"text\"}}])"
            );
            let error = super::super::compile_express(&express).unwrap_err();
            assert!(error.contains(&named), "{error}");
            let shown = super::super::project_text(&format!("<a2ui>\n{express}\n</a2ui>"));
            assert!(shown.contains(&named), "{shown}");
        }
        super::super::parse_messages(&ask("Anesthesia recovery code")).unwrap();
        // Long words are cut, and a key in a label is never repeated.
        let long = format!("{} password", "very ".repeat(40));
        let error = input_label(&json!(long)).unwrap_err();
        assert!(
            error.contains("very…\"") && !error.contains("password\""),
            "{error}"
        );
        let key = format!("API key sk-ant-{}", "x1Y2".repeat(12));
        let error = input_label(&json!(key)).unwrap_err();
        assert!(!error.contains("x1Y2"), "{error}");
        // The name a model gives a field, when that is what asks.
        let error = input_name(&json!("userPassword")).unwrap_err();
        assert!(error.contains("\"userPassword\""), "{error}");
    }

    /// A path the secret guard would refuse to read is not one to suggest either, and an ordinary
    /// data file is.
    #[test]
    fn a_suggested_file_agrees_with_the_secret_guard() {
        let folder = tempfile::tempdir().unwrap();
        let guard = SecretGuard::for_dir(folder.path());
        for (path, secret) in [
            ("/data/.ssh/id_rsa", true),
            ("/data/id_ed25519", true),
            ("/data/.aws/credentials", true),
            ("/data/run/.env", true),
            ("/data/run/.env.local", true),
            ("/data/run/secrets.yaml", true),
            ("/data/tls/server.pem", true),
            ("/data/.netrc", true),
            ("/data/.pgpass", true),
            ("/data/.git-credentials", true),
            ("/data/.claude/.credentials.json", true),
            ("/data/.codex/auth.json", true),
            ("/data/.docker/config.json", true),
            ("/data/.kube/config", true),
            ("/data/.config/gh/hosts.yml", true),
            ("/data/run/.env.example", false),
            ("/data/run/config.json", false),
            ("/data/run/secretome.csv", false),
            ("/data/run/samples.csv", false),
        ] {
            assert_eq!(NEVER_ASKED.path.is_match(path), secret, "{path}");
            assert_eq!(
                guard.is_denied(std::path::Path::new(path)),
                secret,
                "the guard on {path}"
            );
        }
    }
}
