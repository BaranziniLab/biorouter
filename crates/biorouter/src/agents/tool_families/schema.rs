use std::collections::BTreeMap;

use rmcp::model::Tool;
use serde_json::{json, Map, Value};

use super::super::reply_parts::coerce_tool_arguments;

fn wire_name(name: &str) -> &str {
    if name == "action" {
        "operation"
    } else {
        name
    }
}

pub(super) fn build_schema(actions: &[(&str, &Tool)]) -> Option<Value> {
    let mut fields: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut requirements = Vec::new();
    for (action, tool) in actions {
        let root = Value::Object((*tool.input_schema).clone());
        let properties = root.get("properties").and_then(Value::as_object);
        if root.get("type").and_then(Value::as_str) != Some("object")
            || properties.is_some_and(|props| {
                props.contains_key("action") && props.contains_key("operation")
            })
        {
            return None;
        }
        for (name, property) in properties.into_iter().flatten() {
            let schema = inline_refs(property, &root, &mut Vec::new())?;
            let variants = fields.entry(wire_name(name).to_owned()).or_default();
            if !variants.contains(&schema) {
                variants.push(schema);
            }
        }
        if let Some(required) = root.get("required").and_then(Value::as_array) {
            let required: Vec<_> = required
                .iter()
                .filter_map(Value::as_str)
                .map(wire_name)
                .collect();
            if !required.is_empty() {
                requirements.push(format!("{action} ({})", required.join(", ")));
            }
        }
    }

    let mut properties: Map<String, Value> = fields
        .into_iter()
        .map(|(name, mut variants)| {
            let schema = if variants.len() == 1 {
                variants.pop().unwrap()
            } else {
                json!({"anyOf": variants})
            };
            (name, schema)
        })
        .collect();
    let mut selector = json!({
        "type": "string",
        "enum": actions.iter().map(|(action, _)| action).collect::<Vec<_>>()
    });
    if !requirements.is_empty() {
        selector["description"] = json!(format!(
            "Required fields by action: {}.",
            requirements.join("; ")
        ));
    }
    properties.insert("action".to_owned(), selector);
    Some(json!({
        "type": "object",
        "properties": properties,
        "required": ["action"],
        "additionalProperties": false
    }))
}

// Inline local definitions so each property's references retain the meaning of
// its original schema, even when another leaf uses the same definition names.
fn inline_refs(value: &Value, root: &Value, active: &mut Vec<String>) -> Option<Value> {
    match value {
        Value::Object(object) => {
            if let Some(reference) = object.get("$ref") {
                let reference = reference.as_str()?.strip_prefix("#/")?;
                let pointer = format!("/{reference}");
                if active.contains(&pointer) {
                    return None;
                }
                let target = root.pointer(&pointer)?;
                active.push(pointer);
                let result = inline_refs(target, root, active);
                active.pop();
                let mut target = result?;
                let mut siblings = object.clone();
                siblings.remove("$ref");
                if siblings.is_empty() {
                    return Some(target);
                }
                let siblings = inline_refs(&Value::Object(siblings), root, active)?;
                if let (Some(target_fields), Some(sibling_fields)) =
                    (target.as_object_mut(), siblings.as_object())
                {
                    if sibling_fields
                        .keys()
                        .all(|key| !target_fields.contains_key(key))
                    {
                        target_fields.extend(sibling_fields.clone());
                        return Some(target);
                    }
                }
                return Some(json!({"allOf": [target, siblings]}));
            }
            let object = object
                .iter()
                .map(|(key, value)| Some((key.clone(), inline_refs(value, root, active)?)))
                .collect::<Option<Map<_, _>>>()?;
            Some(Value::Object(object))
        }
        Value::Array(values) => values
            .iter()
            .map(|value| inline_refs(value, root, active))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array),
        _ => Some(value.clone()),
    }
}

pub(super) fn decode_arguments(
    action: &str,
    tool: &Tool,
    mut arguments: Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let schema = Value::Object((*tool.input_schema).clone());
    let properties = schema.get("properties").and_then(Value::as_object);

    if arguments.contains_key("action") {
        return Err(format!("Duplicate action for {action}."));
    }
    if properties.is_some_and(|props| props.contains_key("action")) {
        if let Some(operation) = arguments.remove("operation") {
            arguments.insert("action".to_owned(), operation);
        }
    }
    if let Some(field) = arguments
        .keys()
        .find(|key| !properties.is_some_and(|props| props.contains_key(*key)))
    {
        return Err(format!("Unexpected field {field} for {action}."));
    }

    let coerced = coerce_tool_arguments(Some(arguments.clone()), &schema)
        .unwrap_or_else(|| arguments.clone());
    let validator =
        jsonschema::validator_for(&schema).map_err(|_| format!("Invalid schema for {action}."))?;
    validator
        .validate(&Value::Object(coerced))
        .map_err(|error| format!("Invalid arguments for {action} at {}.", error.instance_path))?;
    Ok(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(schema: Value) -> Tool {
        Tool::new(
            "test".to_string(),
            "Test".to_string(),
            schema.as_object().unwrap().clone(),
        )
    }

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn merges_conflicting_refs_and_preserves_each_action_type() {
        let read = tool(json!({
            "type": "object",
            "properties": {"target": {"$ref":"#/$defs/Target", "description":"Read one target"}},
            "required": ["target"],
            "$defs": {"Target": {"type":"string"}}
        }));
        let search = tool(json!({
            "type": "object",
            "properties": {"target": {"$ref":"#/$defs/Target"}, "limit": {"type":"integer"}},
            "required": ["target"],
            "$defs": {"Target": {"type":"array", "items":{"type":"string"}}}
        }));
        let schema = build_schema(&[("read", &read), ("search", &search)]).unwrap();
        assert_eq!(schema["required"], json!(["action"]));
        assert!(schema.get("oneOf").is_none());
        assert_eq!(schema["properties"]["target"]["anyOf"][0]["type"], "string");
        assert_eq!(schema["properties"]["target"]["anyOf"][1]["type"], "array");
        assert!(decode_arguments("read", &read, args(json!({"target": ["a"]}))).is_err());
        assert!(decode_arguments("read", &read, args(json!({"target":"a", "limit":5}))).is_err());
        assert!(decode_arguments("read", &read, args(json!({}))).is_err());
        assert!(decode_arguments(
            "search",
            &search,
            args(json!({"target":["a"], "limit":"5"}))
        )
        .is_ok());
    }

    #[test]
    fn native_action_requires_operation_and_keeps_its_enum() {
        let monitor = tool(json!({
            "type": "object",
            "properties": {"action": {"type":"string", "enum":["add","list"]}},
            "required": ["action"]
        }));
        let schema = build_schema(&[("monitor", &monitor)]).unwrap();
        assert_eq!(schema["properties"]["action"]["enum"], json!(["monitor"]));
        assert_eq!(
            schema["properties"]["operation"]["enum"],
            json!(["add", "list"])
        );
        assert_eq!(
            decode_arguments("monitor", &monitor, args(json!({"operation":"add"}))).unwrap(),
            args(json!({"action":"add"}))
        );
        assert!(
            decode_arguments("monitor", &monitor, args(json!({"operation":"delete"}))).is_err()
        );
        assert!(decode_arguments("monitor", &monitor, args(json!({"action":"add"}))).is_err());
    }
}
