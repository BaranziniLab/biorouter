#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use biorouter_mcp::{
    a2ui::{
        compile_express, parse_messages, project_text, summarize, summarize_in_prose, CATALOG_JSON,
    },
    autovisualiser::{FigureKind, RenderFigureParams},
};
use serde_json::{json, Value};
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

// Capture the spec after the shipped dispatcher checks and expands the example.
// The worker itself lives in the biorouter crate.
async fn renderer_input(params: RenderFigureParams) -> Value {
    use biorouter_mcp::{autovisualiser::plot_runner, A2uiRouter};
    use rmcp::handler::server::wrapper::Parameters;
    use std::sync::{mpsc, Arc};

    let (send, receive) = mpsc::channel();
    let runner: Arc<plot_runner::Runner> = Arc::new(move |text| {
        let request: Value = serde_json::from_str(text).unwrap();
        send.send(request["spec"].clone()).unwrap();
        None
    });
    let router = A2uiRouter::new();
    let result = plot_runner::scoped_vega(Some(runner), router.render_figure(Parameters(params)))
        .await
        .unwrap();
    receive
        .try_recv()
        .unwrap_or_else(|_| panic!("Guide example rejected before rendering: {result:?}"))
}

#[tokio::test]
async fn guide_matches_the_shipped_catalog_and_figure_dispatcher() {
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
    let charts = figures.split("\n## ").next().unwrap();
    let mut examples = BTreeSet::new();
    for example in charts.split("```json\n").skip(1) {
        let (body, _) = example.split_once("\n```").expect("closed chart example");
        let params: RenderFigureParams = serde_json::from_str(body).unwrap();
        assert_eq!(params.kind, Some(FigureKind::VegaLite));
        let compact = params.data.as_ref().unwrap().get("layers").is_some();
        let spec = renderer_input(params).await;
        if compact {
            examples.insert("intervals");
            assert_eq!(
                spec["data"]["values"],
                json!([
                    {"date":"2025-01-01", "mean":3, "low":2, "high":4, "note":null},
                    {"date":"2025-01-02", "mean":5, "low":3, "high":7, "note":"Highest mean"},
                    {"date":"2025-01-03", "mean":4, "low":3, "high":5, "note":null}
                ])
            );
            let layers = spec["layer"].as_array().unwrap();
            assert_eq!(layers.len(), 3);
            for (layer, (mark, field)) in
                layers
                    .iter()
                    .zip([("rule", "low"), ("point", "mean"), ("text", "mean")])
            {
                assert_eq!(layer["mark"], mark);
                let encoding = &layer["encoding"];
                assert_eq!(encoding["x"]["field"], "date");
                assert_eq!(encoding["x"]["scale"]["type"], "utc");
                assert_eq!(encoding["y"]["field"], field);
                assert_eq!(encoding["y"]["title"], "Speed (m/s)");
            }
            assert_eq!(layers[0]["encoding"]["y2"]["field"], "high");
            assert_eq!(layers[2]["encoding"]["text"]["field"], "note");
            assert_eq!(
                layers[2]["transform"],
                json!([{"filter":{"not":{"field":"note","equal":null}}}])
            );
        } else if let Some(layers) = spec["layer"].as_array() {
            examples.insert("calibration");
            assert_eq!(spec["encoding"]["x"]["field"], "date");
            assert!(spec["encoding"].get("y").is_none());
            assert_eq!(layers[0]["mark"]["type"], "rule");
            assert_eq!(layers[0]["data"]["values"], json!([{"date":"2025-01-02"}]));
            assert_eq!(layers[1]["mark"]["type"], "line");
            assert_eq!(layers[1]["encoding"]["y"]["field"], "mean");
        } else {
            examples.insert("desks");
            assert_eq!(spec["mark"], "bar");
            assert_eq!(spec["encoding"]["x"]["field"], "floor");
            assert_eq!(spec["encoding"]["y"]["field"], "desks");
            assert_eq!(
                spec["data"]["values"],
                json!([{"floor": "North", "desks": 4}, {"floor": "South", "desks": 7}])
            );
        }
    }
    assert_eq!(
        examples,
        BTreeSet::from(["calibration", "desks", "intervals"])
    );
}
