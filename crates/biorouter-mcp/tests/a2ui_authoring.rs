#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use biorouter_mcp::{
    a2ui::{
        compile_express, parse_messages, project_text, summarize, summarize_in_prose, CATALOG_JSON,
    },
    autovisualiser::{FigureKind, RenderFigureParams},
};
use serde_json::Value;
use std::collections::BTreeSet;

const GUIDE: &str = include_str!("../../../docs/extensions/built-in/auto-visualiser.md");
const PROMPT: &str = include_str!("../../biorouter/src/prompts/system_tool_state.md");

#[test]
fn express_examples_compile_and_read_well_without_a_renderer() {
    for (source, minimum, words) in [
        (PROMPT, 1, ["1. Stage II", "3. Both"]),
        (GUIDE, 2, ["North", "South"]),
    ] {
        let source = source.replace("\r\n", "\n");
        let mut count = 0;
        for block in source.split("\n<a2ui>\n").skip(1) {
            let (body, _) = block.split_once("\n</a2ui>").expect("closed example");
            let tagged = format!("<a2ui>\n{body}\n</a2ui>");
            let messages = compile_express(body).expect("valid unwrapped tool input");
            assert_eq!(parse_messages(&tagged).unwrap(), messages);
            let wire = serde_json::to_string(&messages).unwrap();
            assert_eq!(parse_messages(&wire).unwrap(), messages);
            let text = summarize_in_prose(&messages);
            let projected = project_text(&tagged);
            assert!(projected.contains(&text));
            assert!(words.iter().all(|words| text.contains(words)), "{text}");
            assert!(!projected.contains("root ="));
            count += 1;
        }
        assert!(count >= minimum);
    }
}

#[test]
fn legacy_example_renders_only_the_final_table() {
    let guide = GUIDE.replace("\r\n", "\n");
    let (_, example) = guide.split_once("```a2ui\n").unwrap();
    let (body, _) = example.split_once("\n```").unwrap();
    let messages = parse_messages(body).unwrap();
    let projected = project_text(&format!("```a2ui\n{body}\n```\n"));
    assert!(projected.contains(&summarize(&messages)));
    assert!(projected.contains("Desks") && projected.contains("South"));
    assert!(!projected.contains("Bar chart"));
    assert!(!projected.contains("createSurface"));
}

fn documented_names(table: &str) -> BTreeSet<&str> {
    table
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|line| line.split('`').skip(1).step_by(2))
        .collect()
}

#[test]
fn guide_matches_the_shipped_catalog_and_figure_dispatcher() {
    let guide = GUIDE.replace("\r\n", "\n");
    let (_, catalog) = guide.split_once("## Local component catalog").unwrap();
    let (components, figures) = catalog.split_once("## Visualization types").unwrap();
    let catalog: Value = serde_json::from_str(CATALOG_JSON).unwrap();
    let retired = catalog["retired"].as_array().unwrap();
    let names = catalog["components"].as_object().unwrap().keys();
    assert_eq!(
        documented_names(components),
        names
            .map(String::as_str)
            .filter(|&name| !retired.contains(&name.into()))
            .collect()
    );
    for name in retired {
        assert!(!guide.contains(name.as_str().unwrap()), "{name}");
    }
    assert_eq!(
        documented_names(figures),
        FigureKind::ALL.iter().map(|kind| kind.slug()).collect()
    );
    let (_, example) = figures.split_once("```json\n").unwrap();
    let (body, _) = example.split_once("\n```").unwrap();
    let params: RenderFigureParams = serde_json::from_str(body).unwrap();
    assert_eq!(params.kind, Some(FigureKind::VegaLite));
    let spec = params.data.unwrap();
    assert_eq!(spec["mark"], "bar");
    assert_eq!(spec["encoding"]["x"]["field"], "floor");
    assert_eq!(spec["encoding"]["y"]["field"], "desks");
    assert_eq!(
        spec["data"]["values"],
        serde_json::json!([{"floor": "North", "desks": 4}, {"floor": "South", "desks": 7}])
    );
}
