use super::{Checked, CATALOG, MAX_DEPTH};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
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
    if text.chars().any(|c| (c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || MARKUP.is_match(text)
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

pub(super) fn resolve(component: &mut Value, model: &Value, budget: &mut usize) -> Checked<()> {
    let mut available = *budget;
    bind(component, model, &mut available)?;
    charge(component, budget)?;
    safe_json(component, 0, false)?;
    catalog(component)?;
    semantic_checks(component)
}

fn input_label(value: &Value) -> Checked<()> {
    let label: String = value
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if [
        "password",
        "passphrase",
        "apikey",
        "privatekey",
        "accesstoken",
        "refreshtoken",
        "clientsecret",
        "secretkey",
    ]
    .iter()
    .any(|&term| label.contains(term))
    {
        return Err("A2UI cannot request credentials.");
    }
    Ok(())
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
            Some("text") => {
                input_label(&field["label"])?;
                input_label(&field["name"])?;
            }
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

fn semantic_checks(c: &Value) -> Checked<()> {
    match c["component"].as_str().unwrap_or_default() {
        "TextField" => {
            input_label(&c["label"])?;
            input_label(&c["id"])?;
        }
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
