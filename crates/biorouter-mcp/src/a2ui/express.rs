//! Local A2UI Express subset. Constructors produce data. Only a child slot
//! accepts another constructor and only an action slot accepts an Event.
use super::{
    fold, validate, Checked, Refusal, CATALOG_ID, CATALOG_JSON, MAX_BYTES, MAX_COMPONENTS,
    MAX_DEPTH, MAX_MESSAGES,
};
use regex::Regex;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

const MAX_ITEMS: usize = 10_001;
const TOO_DEEP: &str = "A2UI Express exceeds the nesting limit.";
const TOO_MANY: &str = "A2UI Express exceeds the collection size limit.";
const BAD_ARGS: &str = "Unknown, duplicate or extra A2UI Express argument.";
/// What a component name the catalog does not hold gets. It never repeats the name.
pub(crate) const UNKNOWN_COMPONENT: &str = "Unknown A2UI Express component.";

// Value::Object may sort keys. Read property names directly from the catalog's
// token stream, preserving the positional signature on every build.
#[derive(Deserialize)]
struct Signature {
    #[serde(deserialize_with = "ordered_properties")]
    properties: Vec<String>,
}

fn ordered_properties<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    struct Properties;
    impl<'de> Visitor<'de> for Properties {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("catalog properties")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut keys = Vec::new();
            while let Some((key, _)) = map.next_entry::<String, IgnoredAny>()? {
                if !matches!(key.as_str(), "id" | "component") {
                    keys.push(key);
                }
            }
            Ok(keys)
        }
    }
    d.deserialize_map(Properties)
}

#[derive(Deserialize)]
struct Signatures {
    components: HashMap<String, Signature>,
}

static SIGNATURES: LazyLock<Signatures> =
    LazyLock::new(|| serde_json::from_str(CATALOG_JSON).expect("bundled A2UI catalog"));

/// Compile and validate one complete, unwrapped Express block. Syntax errors
/// never include source text, including values that fail protocol validation.
pub fn compile_express(source: &str) -> Result<Vec<Value>, String> {
    Ok(compile(source)?)
}

pub(super) fn compile(source: &str) -> Result<Vec<Value>, Refusal> {
    if source.len() > MAX_BYTES {
        return Err("A2UI content exceeds 1 MiB.".into());
    }
    let messages = Parser {
        rest: source,
        count: 0,
    }
    .parse()?;
    fold(&messages)?;
    Ok(messages)
}

struct Parser<'a> {
    rest: &'a str,
    count: usize,
}

fn variable(name: &str) -> Checked<()> {
    if matches!(
        name,
        "true" | "false" | "null" | "_" | "constructor" | "__proto__" | "prototype"
    ) {
        return Err("Reserved A2UI Express variable.");
    }
    Ok(())
}

impl<'a> Parser<'a> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
    }

    fn take(&mut self, token: &str) -> bool {
        if let Some(rest) = self.rest.strip_prefix(token) {
            self.rest = rest;
            return true;
        }
        false
    }

    fn expect(&mut self, token: &str) -> Checked<()> {
        self.space();
        self.take(token)
            .then_some(())
            .ok_or("Missing A2UI Express punctuation.")
    }

    fn token(&mut self, pattern: &Regex, error: &'static str) -> Checked<&'a str> {
        let token = pattern.find(self.rest).ok_or(error)?.as_str();
        self.rest = self.rest.strip_prefix(token).ok_or(error)?;
        Ok(token)
    }

    fn word(&mut self) -> Checked<&'a str> {
        static IDENT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[\p{XID_Start}_]\p{XID_Continue}*").unwrap());
        self.space();
        self.token(&IDENT, "Expected an A2UI Express identifier.")
    }

    fn quoted(&self) -> bool {
        self.rest.starts_with('"') || self.rest.starts_with("r\"")
    }

    fn string(&mut self) -> Checked<String> {
        self.space();
        let raw = self.take("r");
        let delimiter = if self.take("\"\"\"") {
            "\"\"\""
        } else if self.take("\"") {
            "\""
        } else {
            return Err("Expected an A2UI Express string.");
        };
        let mut result = String::new();
        while !self.take(delimiter) {
            let escaped = !raw && self.take("\\");
            let mut chars = self.rest.chars();
            let ch = chars.next().ok_or("Unclosed A2UI Express string.")?;
            self.rest = chars.as_str();
            result.push(if escaped {
                match ch {
                    'n' => '\n',
                    't' => '\t',
                    '\\' | '"' => ch,
                    _ => return Err("Unsupported A2UI Express string escape."),
                }
            } else {
                ch
            });
        }
        Ok(result)
    }

    fn number(&mut self) -> Checked<Value> {
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?").unwrap()
        });
        let text = self.token(&NUMBER, "Expected an A2UI Express literal.")?;
        let n = text
            .parse::<f64>()
            .map_err(|_| "Invalid A2UI Express number.")?;
        if !n.is_finite() || n.abs() > 9_007_199_254_740_991.0 {
            return Err("A2UI Express number outside the portable range.");
        }
        Ok(if n.fract() == 0.0 {
            Value::from(n as i64)
        } else {
            Value::from(n)
        })
    }

    fn path(&mut self, assignment: bool) -> Checked<&'a str> {
        self.expect("$")?;
        let end = self
            .rest
            .find([' ', '\t', '\r', '\n', ',', '=', ')', ']', '}'])
            .unwrap_or(self.rest.len());
        let (path, rest) = self.rest.split_at(end);
        self.rest = rest;
        if path.is_empty() && assignment {
            return Ok("/");
        }
        if !path.starts_with('/') {
            return Err("A2UI Express requires an absolute data path.");
        }
        validate::pointer(path)?;
        Ok(path)
    }

    fn items(&mut self, end: &str, mut parse: impl FnMut(&mut Self) -> Checked<()>) -> Checked<()> {
        self.space();
        while !self.take(end) {
            parse(self)?;
            self.space();
            if self.take(end) {
                break;
            }
            self.expect(",")?;
            self.space();
        }
        Ok(())
    }

    fn value(&mut self, depth: usize, bindings: bool) -> Checked<Value> {
        if depth > MAX_DEPTH {
            return Err(TOO_DEEP);
        }
        self.space();
        if self.quoted() {
            return self.string().map(Value::String);
        }
        if self.take("[") {
            let mut values = Vec::new();
            self.items("]", |p| {
                if values.len() >= MAX_ITEMS {
                    return Err(TOO_MANY);
                }
                values.push(p.value(depth + 1, bindings)?);
                Ok(())
            })?;
            return Ok(Value::Array(values));
        }
        if self.take("{") {
            let mut map = Map::new();
            self.items("}", |p| {
                if map.len() >= MAX_ITEMS {
                    return Err(TOO_MANY);
                }
                let key = if p.rest.starts_with('"') {
                    p.string()?
                } else {
                    p.word()?.to_owned()
                };
                if key.starts_with('@')
                    || matches!(key.as_str(), "prototype" | "constructor" | "__proto__")
                    || map.contains_key(&key)
                {
                    return Err("Unsafe or duplicate A2UI Express map key.");
                }
                p.expect(":")?;
                map.insert(key, p.value(depth + 1, bindings)?);
                Ok(())
            })?;
            return Ok(Value::Object(map));
        }
        if bindings && self.rest.starts_with('$') {
            return Ok(json!({"@path": self.path(false)?}));
        }
        if self.take("true") {
            return Ok(Value::Bool(true));
        }
        if self.take("false") {
            return Ok(Value::Bool(false));
        }
        if self.take("null") {
            return Ok(Value::Null);
        }
        self.number()
    }

    fn arguments(
        &mut self,
        positional: &[&str],
        keywords: &[&str],
        mut parse: impl FnMut(&mut Self, &str) -> Checked<()>,
    ) -> Checked<()> {
        self.expect("(")?;
        let mut used = HashSet::new();
        self.items(")", |p| {
            let start = p.rest;
            let word = p.word().ok();
            p.space();
            let named = word.filter(|_| p.take("="));
            let key = if let Some(name) = named {
                if !positional.contains(&name) && !keywords.contains(&name) {
                    return Err(BAD_ARGS);
                }
                name
            } else {
                positional
                    .iter()
                    .copied()
                    .find(|&name| !used.contains(name))
                    .ok_or(BAD_ARGS)?
            };
            if !used.insert(key.to_owned()) {
                return Err(BAD_ARGS);
            }
            if named.is_none() {
                if word == Some("_") {
                    return Ok(());
                }
                p.rest = start;
            }
            p.space();
            parse(p, key)
        })
    }

    fn event(&mut self, depth: usize) -> Checked<Value> {
        if depth > MAX_DEPTH {
            return Err(TOO_DEEP);
        }
        if self.word()? != "Event" {
            return Err("Only an A2UI Event action is supported.");
        }
        let mut event = json!({"context": {}});
        self.arguments(&["name", "context"], &[], |p, key| {
            event[key] = p.value(depth + 1, key == "context")?;
            Ok(())
        })?;
        Ok(json!({"event": event}))
    }

    fn child(&mut self, depth: usize) -> Checked<Child> {
        if depth > MAX_DEPTH {
            return Err(TOO_DEEP);
        }
        self.space();
        if self.quoted() {
            return self.string().map(Child::Id);
        }
        let name = self.word()?;
        self.space();
        if self.rest.starts_with('(') {
            return self.component(name, depth).map(Child::Inline);
        }
        variable(name)?;
        Ok(Child::Reference(name.to_owned()))
    }

    fn component(&mut self, name: &str, depth: usize) -> Checked<Component> {
        self.count += 1;
        if self.count > MAX_COMPONENTS {
            return Err("Too many A2UI components.");
        }
        let signature = SIGNATURES.components.get(name).ok_or(UNKNOWN_COMPONENT)?;
        let positional: Vec<_> = signature.properties.iter().map(String::as_str).collect();
        let mut node = Component {
            fields: json!({"component": name}),
            id: None,
            children: Vec::new(),
        };
        self.arguments(&positional, &["id"], |p, key| {
            match key {
                "id" => node.id = Some(p.string()?),
                "child" => node.children.push(p.child(depth + 1)?),
                "children" => {
                    p.expect("[")?;
                    p.items("]", |p| {
                        if node.children.len() >= MAX_COMPONENTS {
                            return Err(TOO_MANY);
                        }
                        node.children.push(p.child(depth + 2)?);
                        Ok(())
                    })?;
                    node.fields[key] = json!([]);
                }
                "action" => node.fields[key] = p.event(depth + 1)?,
                _ => node.fields[key] = p.value(depth + 1, true)?,
            }
            Ok(())
        })?;
        Ok(node)
    }

    fn lifecycle(&mut self, delete: bool) -> Checked<Scope<'a>> {
        let mut options = json!({});
        let (names, flags): (&[&str], &[&str]) = if delete {
            (&["surfaceId"], &[])
        } else {
            (&["surfaceId", "catalogId"], &["sendDataModel", "update"])
        };
        self.arguments(names, flags, |p, key| {
            options[key] = p.value(2, false)?;
            Ok(())
        })?;
        let id = validate::id(&options["surfaceId"])?;
        if options.get("catalogId").is_some_and(|v| v != CATALOG_ID)
            || options
                .get("sendDataModel")
                .is_some_and(|v| v.as_bool() != Some(false))
        {
            return Err("Use the Biorouter catalog without data sharing.");
        }
        let update = options
            .get("update")
            .unwrap_or(&Value::Bool(false))
            .as_bool()
            .ok_or("The A2UI Express update flag must be boolean.")?;
        Ok(Scope {
            id: Some(id.to_owned()),
            update,
            ..Scope::default()
        })
    }

    fn parse(mut self) -> Checked<Vec<Value>> {
        let mut output = Output {
            messages: Vec::new(),
            slots: MAX_ITEMS,
            remaining: MAX_BYTES - 1,
        };
        let mut scope = Scope::default();
        self.space();
        while !self.rest.is_empty() {
            if self.rest.starts_with('$') {
                let path = self.path(true)?;
                if scope.data.len() >= MAX_MESSAGES || !scope.paths.insert(path) {
                    return Err("Duplicate or excessive A2UI data assignments.");
                }
                self.rest = self.rest.trim_start_matches([' ', '\t', '\r']);
                if !self.take("=") {
                    return Err("Expected an A2UI Express data assignment.");
                }
                let value = self.value(1, false)?;
                if path == "/" && !value.is_object() {
                    return Err("A surface data model must be an object.");
                }
                validate::safe_json(&value, validate::pointer(path)?.len(), false)?;
                scope.data.push((path, value));
            } else {
                let name = self.word()?;
                self.rest = self.rest.trim_start_matches([' ', '\t', '\r']);
                if self.take("=") {
                    variable(name)?;
                    let constructor = self.word()?;
                    let node = self.component(constructor, 1)?;
                    let id = node.id.as_deref().unwrap_or(name);
                    if (name == "root") != (id == "root")
                        || scope.aliases.insert(name, id.to_owned()).is_some()
                    {
                        return Err("Duplicate variable or invalid A2UI root ID.");
                    }
                    validate::id(&Value::from(id))?;
                    scope.nodes.push((name, node));
                } else {
                    scope.finish(&mut output)?;
                    self.count = 0;
                    scope = match name {
                        "surface" => self.lifecycle(false)?,
                        "deleteSurface" => {
                            let target = self.lifecycle(true)?;
                            output.emit("deleteSurface", json!({"surfaceId": target.id}))?;
                            Scope::default()
                        }
                        _ => return Err("Unsupported A2UI Express operation."),
                    };
                }
            }
            self.rest = self.rest.trim_start_matches([' ', '\t', '\r']);
            if !self.rest.is_empty() && !self.take("\n") {
                return Err("Separate A2UI Express statements with a newline.");
            }
            self.space();
        }
        scope.finish(&mut output)?;
        Ok(output.messages)
    }
}

enum Child {
    Reference(String),
    Id(String),
    Inline(Component),
}

struct Component {
    id: Option<String>,
    fields: Value,
    children: Vec<Child>,
}

impl Component {
    // Resolve aliases only after parsing the entire scope, so forward
    // references work even when an explicit id occurs after the reference.
    fn flatten(
        mut self,
        fallback: &str,
        aliases: &HashMap<&str, String>,
        out: &mut Vec<Value>,
    ) -> Checked<String> {
        let id = self.id.take().unwrap_or_else(|| fallback.to_owned());
        if id == "root" && fallback != "root" {
            return Err("Only the root variable may use the root ID.");
        }
        self.fields["id"] = Value::from(id.as_str());
        validate::id(&self.fields["id"])?;
        let index = out.len();
        out.push(Value::Null);
        let multiple = self.fields.get("children").is_some();
        let mut ids = Vec::new();
        for (i, child) in self.children.into_iter().enumerate() {
            let child_id = match child {
                Child::Id(value) => value,
                Child::Reference(name) => aliases.get(name.as_str()).cloned().unwrap_or(name),
                Child::Inline(node) => {
                    let key = if multiple {
                        format!("{id}_children_{i}")
                    } else {
                        format!("{id}_child")
                    };
                    node.flatten(&key, aliases, out)?
                }
            };
            ids.push(Value::String(child_id));
        }
        if multiple {
            self.fields["children"] = Value::Array(ids);
        } else if let Some(child) = ids.pop() {
            self.fields["child"] = child;
        }
        out[index] = self.fields;
        Ok(id)
    }
}

#[derive(Default)]
struct Scope<'a> {
    id: Option<String>,
    update: bool,
    aliases: HashMap<&'a str, String>,
    nodes: Vec<(&'a str, Component)>,
    paths: HashSet<&'a str>,
    data: Vec<(&'a str, Value)>,
}

struct Output {
    messages: Vec<Value>,
    slots: usize,
    remaining: usize,
}

impl Output {
    fn emit(&mut self, operation: &str, body: Value) -> Checked<()> {
        if self.messages.len() >= MAX_MESSAGES {
            return Err("Too many A2UI messages.");
        }
        let mut message = json!({"version": "1.0"});
        message[operation] = body;
        // Account for the leading bracket and a comma or closing bracket
        // per message, so this block round-trips through parse_messages.
        self.remaining = self.remaining.checked_sub(1).ok_or(TOO_MANY)?;
        validate::charge(&message, &mut self.remaining)?;
        self.messages.push(message);
        Ok(())
    }
}

impl Scope<'_> {
    fn finish(self, output: &mut Output) -> Checked<()> {
        if self.nodes.is_empty() && self.data.is_empty() {
            return if self.id.is_none() {
                Ok(())
            } else {
                Err("Empty A2UI Express surface.")
            };
        }
        let id = self.id.as_deref().unwrap_or("answer");
        let mut components = Vec::new();
        for (name, component) in self.nodes {
            component.flatten(name, &self.aliases, &mut components)?;
        }
        if self.aliases.contains_key("root") && !self.update {
            let has_data = !self.data.is_empty();
            let mut model = json!({});
            for (path, value) in self.data {
                assign(&mut model, path, value, &mut output.slots)?;
            }
            let mut create =
                json!({"surfaceId": id, "catalogId": CATALOG_ID, "components": components});
            if has_data {
                create["dataModel"] = model;
            }
            output.emit("createSurface", create)?;
        } else {
            if !components.is_empty() {
                output.emit(
                    "updateComponents",
                    json!({"surfaceId":id, "components":components}),
                )?;
            }
            for (path, value) in self.data {
                output.emit(
                    "updateDataModel",
                    json!({"surfaceId":id, "path":path, "value":value}),
                )?;
            }
        }
        Ok(())
    }
}

fn assign(mut target: &mut Value, path: &str, value: Value, slots: &mut usize) -> Checked<()> {
    for key in validate::pointer(path)? {
        let index = validate::index(&key, MAX_ITEMS);
        if target.is_null() {
            let numeric = key == "0"
                || !key.is_empty()
                    && !key.starts_with('0')
                    && key.bytes().all(|b| b.is_ascii_digit());
            *target = if numeric { json!([]) } else { json!({}) };
        }
        target = match target {
            Value::Object(map) => map.entry(key).or_insert(Value::Null),
            Value::Array(list) => {
                let i = index?;
                if i >= list.len() {
                    // Charge the whole block before extending sparse arrays,
                    // even when later statements replace an ancestor.
                    *slots = slots.checked_sub(i + 1 - list.len()).ok_or(TOO_MANY)?;
                    list.resize(i + 1, Value::Null);
                }
                &mut list[i]
            }
            _ => return Err("Invalid A2UI Express data assignment path."),
        };
    }
    *target = value;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_stop_at_utf8_boundaries() {
        let mut parser = Parser {
            rest: r#"値"μm 📊"2.5Δ"#,
            count: 0,
        };
        assert_eq!(parser.word().unwrap(), "値");
        assert_eq!(parser.string().unwrap(), "μm 📊");
        assert_eq!(parser.number().unwrap(), json!(2.5));
        assert_eq!(parser.word().unwrap(), "Δ");
        assert!(parser.rest.is_empty());
    }

    #[test]
    fn express_parity_corpus() {
        let corpus: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/a2ui/express.json")).unwrap();
        for group in ["valid", "invalid", "invalidProtocol"] {
            let cases = corpus[group].as_array().unwrap();
            assert!(!cases.is_empty());
            for case in cases {
                let result = compile_express(case["source"].as_str().unwrap());
                if group == "valid" {
                    assert_eq!(
                        Value::Array(result.unwrap_or_else(|e| panic!("{}: {e}", case["name"]))),
                        case["messages"],
                        "{}",
                        case["name"]
                    );
                } else {
                    assert!(result.is_err(), "{}", case["name"]);
                }
            }
        }
    }

    #[test]
    fn catalog_order_survives_keyword_interleaving() {
        let messages =
            compile_express(r#"root = Histogram(title="Counts", _, [2., 3, +4e0], 2)"#).unwrap();
        assert_eq!(
            messages[0]["createSurface"]["components"][0],
            json!({
                "component": "Histogram", "id": "root", "title":"Counts", "values":[2,3,4], "bins":2
            })
        );
    }

    #[test]
    fn explicit_ids_and_quoted_previous_ids_preserve_wire_order() {
        let messages = compile_express(
            r#"
            root = Card(heading)
            heading = Text("First", id="first-item")
            surface("answer", update=true)
            root = Row(["first-item", Card(Text("Last"), id="tail")])
        "#,
        )
        .unwrap();
        let update = &messages[1]["updateComponents"]["components"];
        assert_eq!(update[0]["children"], json!(["first-item", "tail"]));
        assert_eq!(update[1]["child"], "tail_child");
        assert_eq!(update[2]["id"], "tail_child");
    }

    #[test]
    fn pointer_escapes_and_numeric_map_keys_survive_creation() {
        let messages = compile_express(
            r#"
            $ = {items: {}, more: [null]}
            $/items/0 = "map"
            $/more/0/a~1b~0 = "list"
            root = Row([Text($/items/0), Text($/more/0/a~1b~0)])
        "#,
        )
        .unwrap();
        assert_eq!(
            messages[0]["createSurface"]["dataModel"],
            json!({
                "items":{"0":"map"}, "more":[{"a/b~":"list"}]
            })
        );
    }

    #[test]
    fn reject_ambiguous_or_expensive_inputs_without_echoing_source() {
        for source in [
            "root = Text(\"private\") root = Text(\"again\")",
            "root = Text(\"private\\z\")",
            "root = Text(\"private\", id=\"changed\")",
            "$/n = 9007199254740992\nroot = Text(\"private\")",
            "$/a/10000 = 1\n$/b/1 = 2\nroot = Text(\"private\")",
            "$/data = $/private\nroot = Text(\"private\")",
            "$/x/y = \"<script>\"\n$/x = {}\nroot = Text(\"private\")",
            "$/data = {\"@path\":\"/private\"}\nroot = Text(\"private\")",
            "root = Text(\"private\", catalogId=\"other\")",
            "root = Button(Text(\"private\"), {event:{name:\"go\"}})",
        ] {
            assert!(!compile_express(source).unwrap_err().contains("private"));
        }
        assert!(compile_express(&" ".repeat(MAX_BYTES + 1)).is_err());
        let compact = format!("root = Text(\"{}\")", "a".repeat(MAX_BYTES - 40));
        assert!(compact.len() < MAX_BYTES);
        assert!(compile_express(&compact).is_err());
        let huge = format!(
            "root = Card({}Text(\"private\"){})",
            "Card(".repeat(1024),
            ")".repeat(1024)
        );
        assert!(compile_express(&huge).is_err());
    }
}
