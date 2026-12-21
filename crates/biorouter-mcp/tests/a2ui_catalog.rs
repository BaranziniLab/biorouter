//! Check the catalog as published, independently of the renderer's per-type dispatch.

#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use biorouter_mcp::a2ui::{parse_messages, CATALOG_ID};
use biorouter_mcp::autovisualiser::FigureKind;
use jsonschema::draft202012;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::LazyLock;

const EXAMPLES: &str = include_str!("fixtures/a2ui/all-components.json");
static CATALOG: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../src/a2ui/catalog.json")).unwrap());

static COMPONENT: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    // The catalog envelope names the A2UI meta-schema. Its contents use Draft 2020-12.
    draft202012::new(&json!({
        "$defs": CATALOG["$defs"],
        "components": CATALOG["components"],
        "$ref": "#/$defs/anyComponent"
    }))
    .unwrap()
});

fn check_local_refs(node: &Value) {
    match node {
        Value::Object(map) => {
            if let Some(reference) = map.get("$ref") {
                let path = reference.as_str().unwrap().strip_prefix('#').unwrap();
                assert!(CATALOG.pointer(path).is_some(), "unresolved {path}");
            }
            map.values().for_each(check_local_refs);
        }
        Value::Array(items) => items.iter().for_each(check_local_refs),
        _ => {}
    }
}

#[test]
fn published_catalog_uses_closed_component_schemas_and_local_references() {
    assert_eq!(
        CATALOG["$schema"],
        "https://a2ui.org/specification/v1_0/catalog_definition.json"
    );
    assert_eq!(CATALOG["catalogId"], "biorouter:science:v1");
    assert_eq!(CATALOG["catalogId"], CATALOG_ID);
    assert_eq!(CATALOG["protocolVersion"], "1.0");
    assert_eq!(CATALOG["functions"], json!({}));
    assert_eq!(CATALOG["$defs"]["anyFunction"], false);
    check_local_refs(&CATALOG);

    for schema in CATALOG["$defs"].as_object().unwrap().values() {
        draft202012::meta::validate(schema).unwrap();
    }
    let definitions = CATALOG["components"].as_object().unwrap();
    assert!(!definitions.contains_key("Surface"));
    assert_eq!(definitions.len(), 29);
    for name in CATALOG["retired"].as_array().unwrap() {
        assert!(definitions.contains_key(name.as_str().unwrap()), "{name}");
    }
    for (name, schema) in definitions {
        draft202012::meta::validate(schema).unwrap();
        assert!(schema.get("anyOf").is_none() && schema.get("oneOf").is_none());
        assert_eq!(schema["properties"]["component"]["const"], name.as_str());
        assert_eq!(schema["additionalProperties"], false);
    }
}

#[test]
fn every_component_has_a_valid_wire_example_and_rejects_unknown_or_missing_fields() {
    let groups: Vec<Value> = serde_json::from_str(EXAMPLES).unwrap();
    let examples: Vec<Value> = groups
        .iter()
        .flat_map(|group| parse_messages(&group.to_string()).expect("a group renders together"))
        .collect();
    let mut covered = BTreeSet::new();
    for message in &examples {
        for component in message["createSurface"]["components"].as_array().unwrap() {
            let name = component["component"].as_str().unwrap();
            covered.insert(name);
            COMPONENT.validate(component).unwrap();
            for key in CATALOG["components"][name]["required"].as_array().unwrap() {
                let mut missing = component.clone();
                missing
                    .as_object_mut()
                    .unwrap()
                    .remove(key.as_str().unwrap());
                assert!(!COMPONENT.is_valid(&missing), "{name} requires {key}");
            }
            let mut extra = component.clone();
            extra["props"] = json!({});
            assert!(!COMPONENT.is_valid(&extra), "{name} accepted nested props");
        }
    }
    let expected: BTreeSet<_> = CATALOG["components"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(covered, expected);
}

#[test]
fn figure_kinds_match_the_local_renderer_including_composite_reports() {
    let kinds = &CATALOG["components"]["Figure"]["properties"]["kind"]["enum"];
    let actual: BTreeSet<_> = kinds
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind.as_str().unwrap())
        .collect();
    let expected: BTreeSet<_> = FigureKind::ALL
        .iter()
        .map(|kind| kind.slug())
        .chain(["dashboard", FigureKind::VegaLite.slug()])
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn only_data_properties_accept_bindings_and_actions_are_draft_events() {
    let binding = json!({"@path": "/sample~1day/0/~0note"});
    let text = json!({"component":"Text","id":"root","text":binding});
    assert!(COMPONENT.is_valid(&text));
    let button = json!({
        "id":"root", "component":"Button", "child":"label",
        "action":{"event":{"name":"ask","context":{"note":binding,"day":1,"selected":false}}}
    });
    assert!(COMPONENT.is_valid(&button));
    for (path, replacement) in [
        ("/id", binding.clone()),
        ("/child", binding.clone()),
        ("/action/event/name", binding.clone()),
        ("/action/event/context/note", json!({"@call":"run"})),
        ("/action/event/context/note", json!({"@path":"/bad~2"})),
        ("/action/event/context/note", json!({"@path":"/a","also":1})),
        ("/action/event/context/note", json!({"nested":true})),
        ("/action", json!({"functionCall":{"@call":"run"}})),
    ] {
        let mut invalid = button.clone();
        *invalid.pointer_mut(path).unwrap() = replacement;
        assert!(!COMPONENT.is_valid(&invalid), "accepted invalid {path}");
    }
    for mut invalid in [
        json!({
            "component": "Decision", "question": "Choose", "approvalId": "id",
            "choices": [{"label": "A", "value": "a"}]
        }),
        json!({"component":"ArtifactViewer","name":"A","uri":"file:///example"}),
        json!({"component":"Figure","kind":"chart","summary":"A","html":"<div>"}),
        json!({"component":"Column","children":{"componentId":"template","path":"/values"}}),
        json!({"component":"CheckBox","label":"Include","value":"true"}),
        json!({"component":"ParameterForm","fields":[{"name":"n","label":"N","type":"select"}]}),
        json!({
            "component": "ParameterForm",
            "fields": [{"name": "n", "label": "N", "type": "number", "value": "1"}]
        }),
        json!({"component":"VolcanoPlot","points":[{"label":"A","log2FoldChange":1,"pValue":1.1}]}),
        json!({
            "component": "KaplanMeierPlot",
            "series": [{"label": "A", "points": [{"time": 0, "survival": 1, "atRisk": 1.5}]}]
        }),
        json!({"component":"Heatmap","rows":["A"],"columns":["B"],"values":[["missing"]]}),
    ] {
        invalid["id"] = json!("root");
        assert!(!COMPONENT.is_valid(&invalid), "{}", invalid["component"]);
    }
}

#[test]
fn row_and_graph_budgets_have_inclusive_upper_bounds() {
    let mut histogram = json!({"component":"Histogram","id":"root","values":vec![1;10_000]});
    assert!(COMPONENT.is_valid(&histogram));
    histogram["values"].as_array_mut().unwrap().push(json!(2));
    assert!(!COMPONENT.is_valid(&histogram));

    let nodes: Vec<_> = (0..512)
        .map(|i| json!({"id":format!("n{i}"),"label":format!("Label {i}")}))
        .collect();
    let edges: Vec<_> = (0..2048)
        .map(|i| json!({"source":format!("n{}", i % 512),"target":format!("n{}", (i + 1 + i / 512) % 512)}))
        .collect();
    let mut graph = json!({"component":"NetworkGraph","id":"root","nodes":nodes,"edges":edges});
    assert!(COMPONENT.is_valid(&graph));
    for key in ["nodes", "edges"] {
        let items = graph[key].as_array_mut().unwrap();
        items.push(items[0].clone());
        assert!(!COMPONENT.is_valid(&graph), "{key} limit");
        graph[key].as_array_mut().unwrap().pop();
    }
}
