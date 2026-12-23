//! The local A2UI 1.0 subset shared by the tool and text-only clients.
//! Apply the projector only to assistant prose. Stored messages stay intact.

pub mod answer;
mod express;
mod project;
mod secret_words;
mod summary;
pub mod tools;
mod validate;

#[cfg(test)]
mod tests;

use regex::Regex;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub use express::compile_express;
pub use project::{project_text, TextProjector};
pub use tools::A2uiRouter;

pub const CATALOG_ID: &str = "biorouter:science:v1";
pub const MIME: &str = "application/vnd.a2ui+json";
pub const CATALOG_JSON: &str = include_str!("catalog.json");

static CATALOG: LazyLock<Value> = LazyLock::new(|| {
    let spec: Value = serde_json::from_str(CATALOG_JSON).expect("bundled A2UI catalog");
    assert_eq!(spec["catalogId"], CATALOG_ID);
    assert_eq!(spec["protocolVersion"], "1.0");
    spec
});

pub fn agent_capabilities() -> Value {
    json!({"1.0":{"supportedCatalogIds":[CATALOG_ID],"acceptsInlineCatalogs":false}})
}

const MAX_BYTES: usize = 1 << 20;
const MAX_MESSAGES: usize = 256;
const MAX_SURFACES: usize = 32;
const MAX_COMPONENTS: usize = 256;
const MAX_DEPTH: usize = 32;

type Checked<T> = Result<T, &'static str>;
/// Why a view is not drawn. Owned only when it quotes the question that asks for a secret.
type Refusal = Cow<'static, str>;

/// Parse one tagged Express block, object, JSON list or JSON Lines group. Validate a
/// whole group before publishing any of it. Errors quote no supplied data but the words of a
/// question that asks for a secret.
pub fn parse_messages(source: &str) -> Result<Vec<Value>, String> {
    if source.len() > MAX_BYTES {
        return Err("A2UI content exceeds 1 MiB.".into());
    }
    if let Some(body) = project::express_body(source) {
        return compile_express(body);
    }
    let messages = decode(source)?;
    fold(&messages)?;
    Ok(messages)
}

fn decode(source: &str) -> Checked<Vec<Value>> {
    match serde_json::from_str::<Value>(source) {
        Ok(Value::Array(messages)) => Ok(messages),
        Ok(message) => Ok(vec![message]),
        Err(_) => source
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(MAX_MESSAGES + 1)
            .map(|line| serde_json::from_str(line).map_err(|_| "Invalid A2UI JSON."))
            .collect(),
    }
}

/// Render only reachable, visible content in child order, using final values.
pub fn summarize(messages: &[Value]) -> String {
    fold(messages)
        .map(|surfaces| summary::render(&surfaces))
        .unwrap_or_else(|reason| project::unavailable(&reason))
}

/// [`summarize`] for an answer, whose other words are read as Markdown. There a line after a list
/// joins its last item, and two fields run together on one line.
pub fn summarize_in_prose(messages: &[Value]) -> String {
    in_prose(messages, summarize(messages))
}

fn in_prose(messages: &[Value], summary: String) -> String {
    if answer::plain(messages).is_empty() {
        return summary;
    }
    static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+\. ").unwrap());
    let lines: Vec<&str> = summary.lines().collect();
    let mut text = String::new();
    for (at, line) in lines.iter().enumerate() {
        text.push_str(line);
        text.push_str(match lines.get(at + 1) {
            None => "",
            Some(next) if next.is_empty() || line.is_empty() || ITEM.is_match(next) => "\n",
            Some(_) if ITEM.is_match(line) => "\n\n",
            Some(_) => "  \n",
        });
    }
    text
}

/// What a view shows beside its questions, for a client that asks them one at a time. Plain text,
/// not the Markdown of [`summarize`], and empty when there is nothing but the questions.
pub fn summarize_around(messages: &[Value]) -> String {
    let Ok(mut surfaces) = fold(messages) else {
        return String::new();
    };
    let components = surfaces.iter_mut().flat_map(|s| s.components.values_mut());
    let shown = components.fold(false, |shown, c| {
        if matches!(c["component"].as_str(), Some("Question" | "Form")) {
            *c = Value::Null;
            return shown;
        }
        shown || children(c).next().is_none()
    });
    if !shown {
        return String::new();
    }
    static ESCAPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\(.)").unwrap());
    ESCAPED
        .replace_all(&summary::render(&surfaces), "$1")
        .into_owned()
}

#[derive(Default)]
struct Surface {
    model: Value,
    components: HashMap<String, Value>,
}

fn fold(messages: &[Value]) -> Result<Vec<Surface>, Refusal> {
    if messages.is_empty() || messages.len() > MAX_MESSAGES {
        return Err("Expected 1 to 256 A2UI messages.".into());
    }
    let mut surfaces: Vec<(&str, Surface)> = Vec::new();
    let mut input_budget = MAX_BYTES;
    for message in messages {
        validate::safe_json(message, 0, true)?;
        validate::charge(message, &mut input_budget)?;
        let envelope = message
            .as_object()
            .ok_or("Expected an A2UI message object.")?;
        if envelope.len() != 2 || message["version"] != "1.0" {
            return Err("Expected one A2UI 1.0 operation.".into());
        }
        let (operation, body) = envelope
            .iter()
            .find(|(key, _)| *key != "version")
            .ok_or("Missing A2UI operation.")?;
        let allowed: &[&str] = match operation.as_str() {
            "createSurface" => &[
                "surfaceId",
                "catalogId",
                "components",
                "dataModel",
                "sendDataModel",
            ],
            "updateComponents" => &["surfaceId", "components"],
            "updateDataModel" => &["surfaceId", "path", "value"],
            "deleteSurface" => &["surfaceId"],
            _ => return Err("Unsupported A2UI operation.".into()),
        };
        if !body
            .as_object()
            .is_some_and(|fields| fields.keys().all(|k| allowed.contains(&k.as_str())))
        {
            return Err("Unexpected fields in an A2UI operation.".into());
        }
        let id = validate::id(&body["surfaceId"])?;
        let existing = surfaces.iter().position(|(key, _)| *key == id);
        if operation == "createSurface" {
            if existing.is_some() || surfaces.len() >= MAX_SURFACES {
                return Err("Duplicate surface or too many A2UI surfaces.".into());
            }
            if body["catalogId"] != CATALOG_ID
                || body
                    .get("sendDataModel")
                    .is_some_and(|v| v.as_bool() != Some(false))
            {
                return Err("Use the Biorouter catalog without data sharing.".into());
            }
            let model = body.get("dataModel").cloned().unwrap_or_else(|| json!({}));
            if !model.is_object() {
                return Err("A surface data model must be an object.".into());
            }
            validate::safe_json(&model, 0, false)?;
            let mut surface = Surface {
                model,
                ..Surface::default()
            };
            if let Some(components) = body.get("components") {
                surface.update_components(components)?;
            }
            surfaces.push((id, surface));
        } else {
            let index =
                existing.ok_or("Create the A2UI surface before updating or deleting it.")?;
            match operation.as_str() {
                "updateComponents" => surfaces[index].1.update_components(&body["components"])?,
                "updateDataModel" => surfaces[index].1.update_model(body)?,
                _ => {
                    surfaces.remove(index);
                }
            }
        }
    }

    validate::questions(surfaces.iter().map(|(_, surface)| &surface.components))?;
    // A component can arrive before its children or its bound values.
    let mut budget = MAX_BYTES;
    surfaces
        .into_iter()
        .map(|(_, mut surface)| {
            for component in surface.components.values_mut() {
                validate::resolve(component, &surface.model, &mut budget)?;
            }
            surface.validate_tree()?;
            Ok(surface)
        })
        .collect()
}

impl Surface {
    fn update_components(&mut self, components: &Value) -> Checked<()> {
        let items = components
            .as_array()
            .filter(|items| !items.is_empty() && items.len() <= MAX_COMPONENTS)
            .ok_or("Expected 1 to 256 components per update.")?;
        let mut batch = HashSet::new();
        for component in items {
            let id = validate::id(&component["id"])?;
            if !batch.insert(id) {
                return Err("Duplicate component in an A2UI update.");
            }
            validate::catalog(component)?;
            self.components.insert(id.to_owned(), component.clone());
        }
        if self.components.len() > MAX_COMPONENTS {
            return Err("Too many A2UI components.");
        }
        Ok(())
    }

    fn update_model(&mut self, body: &Value) -> Checked<()> {
        let value = body.get("value").ok_or("Missing data model value.")?;
        let path = match body.get("path") {
            Some(path) => path.as_str().ok_or("Expected a JSON Pointer.")?,
            None => "",
        };
        let mut tokens = validate::pointer(path)?;
        validate::safe_json(value, tokens.len(), false)?;
        let Some(key) = tokens.pop() else {
            self.model = match value {
                Value::Object(_) => value.clone(),
                Value::Null => json!({}),
                _ => return Err("A surface data model must be an object."),
            };
            return Ok(());
        };
        let mut target = &mut self.model;
        for token in tokens {
            target = match target {
                Value::Object(map) => map.entry(token).or_insert_with(|| json!({})),
                Value::Array(list) => {
                    let index = validate::index(&token, list.len())?;
                    &mut list[index]
                }
                _ => return Err("Invalid data model path."),
            };
        }
        match target {
            Value::Object(map) => {
                if value.is_null() {
                    map.remove(&key);
                } else {
                    map.insert(key, value.clone());
                }
            }
            Value::Array(list) => {
                let index = validate::index(&key, list.len())?;
                if value.is_null() {
                    list.remove(index);
                } else {
                    list[index] = value.clone();
                }
            }
            _ => return Err("Invalid data model path."),
        }
        Ok(())
    }

    fn validate_tree(&self) -> Checked<()> {
        let mut pending = vec![("root", 1)];
        let mut seen = HashSet::new();
        while let Some((id, depth)) = pending.pop() {
            if depth > MAX_DEPTH || !seen.insert(id) {
                return Err("A2UI components must form a tree up to 32 levels deep.");
            }
            let node = self
                .components
                .get(id)
                .ok_or("Missing root or child component.")?;
            let kind = node["component"]
                .as_str()
                .ok_or("Missing component type.")?;
            let allowed = CATALOG["components"][kind]["allowedChildren"].as_array();
            for child in children(node) {
                if let Some(kinds) = allowed {
                    if !self
                        .components
                        .get(child)
                        .is_some_and(|c| kinds.contains(&c["component"]))
                    {
                        return Err("An A2UI control has an unsupported child.");
                    }
                }
                pending.push((child, depth + 1));
            }
        }
        if seen.len() != self.components.len() {
            return Err("An A2UI component is disconnected from the root.");
        }
        Ok(())
    }
}

fn children(component: &Value) -> impl Iterator<Item = &str> {
    component["child"].as_str().into_iter().chain(
        component["children"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    )
}
