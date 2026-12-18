use super::*;

fn create(components: Value) -> Value {
    json!({"version":"1.0","createSurface":{
        "surfaceId":"s","catalogId":CATALOG_ID,"components":components
    }})
}

fn text(value: Value) -> Value {
    create(json!([{"id":"root","component":"Text","text":value}]))
}

fn update(path: &str, value: Value) -> Value {
    json!({"version":"1.0","updateDataModel":{"surfaceId":"s","path":path,"value":value}})
}

fn remove() -> Value {
    json!({"version":"1.0","deleteSurface":{"surfaceId":"s"}})
}

#[test]
fn visible_unicode_preserves_joiners_and_rejects_direction_controls() {
    let label = "B cells · 👩‍🔬 · نمونه‌ها";
    let visible = parse_messages(&text(json!(label)).to_string()).unwrap();
    assert_eq!(summarize(&visible), label);
    for control in ['\u{061c}', '\u{200e}', '\u{202d}', '\u{2069}'] {
        let source = text(json!(format!("left{control}right"))).to_string();
        assert!(parse_messages(&source).is_err());
        assert_eq!(
            crate::untrusted_text::sanitize_untrusted_label(&format!("left{control}right"), 12),
            "leftright"
        );
    }
}

#[test]
fn shared_catalog_examples_render_locally_in_order() {
    let groups: Vec<Value> = serde_json::from_str(include_str!(
        "../../tests/fixtures/a2ui/all-components.json"
    ))
    .unwrap();
    let read = |group: &Value| summarize(&parse_messages(&group.to_string()).unwrap());
    let summary = read(&groups[0]);
    assert!(summary.starts_with("Sample overview\nAll values are synthetic."));
    assert!(summary.contains("Suggested reply · Compare the samples"));
    assert!(summary.contains("North, 12, Yes"));
    assert!(summary.contains("Day 1 (1, 3)"));
    assert!(summary.contains("Fewest reads, 0 to 20 million, now 5 million"));
    assert!(summary.contains("\n1. Leave it out (15 samples stay)\n2. Keep it\nOr write your own"));
    assert_eq!(
        read(&groups[1]),
        "Where should I save the figures?\n\
         Save to, a folder, now \\~/Downloads/counts\n\
         As, now PDF\n1. PDF\n2. PNG\nChoose one or more.\n\
         A folder that is not there yet is made."
    );
    assert!(!summary.contains("createSurface"));
    assert_eq!(
        agent_capabilities()["1.0"]["supportedCatalogIds"],
        json!([CATALOG_ID])
    );
    assert_eq!(agent_capabilities()["1.0"]["acceptsInlineCatalogs"], false);
}

#[test]
fn json_lines_support_forward_references_updates_and_surface_lifecycle() {
    let messages = [
        json!({"version":"1.0","createSurface":{"surfaceId":"s","catalogId":CATALOG_ID,"sendDataModel":false}}),
        json!({"version":"1.0","updateComponents":{"surfaceId":"s","components":[
            {"id":"root","component":"Card","child":"heading"}
        ]}}),
        json!({"version":"1.0","updateComponents":{"surfaceId":"s","components":[
            {"id":"heading","component":"Text","text":"old"}
        ]}}),
        json!({"version":"1.0","updateComponents":{"surfaceId":"s","components":[
            {"id":"heading","component":"Text","text":{"@path":"/a~1b/~0key/0"}}
        ]}}),
        update("/a~1b/~0key", json!(["old", "pending"])),
        update("/a~1b/~0key/0", Value::Null),
        update("/a~1b/~0key/0", json!("Ready")),
    ];
    let source = messages
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n\n");
    assert_eq!(summarize(&parse_messages(&source).unwrap()), "Ready");
    assert!(parse_messages(&remove().to_string()).is_err());
    let mut group = messages.to_vec();
    group.push(remove());
    assert_eq!(summarize(&group), "[A2UI display removed]");
    group.push(text(json!("Reused")));
    assert_eq!(summarize(&group), "Reused");
}

#[test]
fn model_changes_cannot_rebind_or_traverse_unsafe_paths() {
    let mut start = text(json!({"@path":"/values/0"}));
    start["createSurface"]["dataModel"] = json!({"values":["First"]});
    assert_eq!(
        summarize(&[start.clone(), update("/", json!({"values":["Second"]}))]),
        "Second"
    );
    for change in [
        update("", Value::Null),
        update("/values/0", json!({"@path":"/other"})),
        update("/values/0", json!(42)),
        update("/values/0/subkey", json!("nested")),
        update("/values/-", json!("append")),
        update("/values/01", json!("bad")),
        update("/values/~2", json!("bad")),
        update("/constructor/unsafe", json!(true)),
        update("/__proto__", json!(true)),
        update("/x", json!({"prototype":"bad"})),
        update(&"/x".repeat(33), Value::Null),
        update(&"/x".repeat(32), json!({"nested":1})),
    ] {
        let source = json!([start, change]).to_string();
        assert!(parse_messages(&source).is_err());
    }
}

#[test]
fn reject_unrooted_disconnected_reused_or_cyclic_components() {
    for tree in [
        json!([]),
        json!([{"component":"Text","id":"orphan","text":"unseen"}]),
        json!([{"component":"Card","id":"root","child":"missing"}]),
        json!([{"component":"Card","id":"root","child":"root"}]),
        json!([{"component":"Divider","id":"root"},{"component":"Divider","id":"root"}]),
        json!([{"component":"Divider","id":"root"},{"component":"Divider","id":"orphan"}]),
        json!([{"component":"Row","id":"root","children":["x","x"]},{"component":"Divider","id":"x"}]),
        json!([{"component":"Button","id":"root","child":"x","action":{"event":{"name":"draft"}}},
               {"component":"Divider","id":"x"}]),
    ] {
        assert!(parse_messages(&create(tree).to_string()).is_err());
    }
}

#[test]
fn no_permission_metadata_sharing_markup_or_execution() {
    let start = text(json!("private_test"));
    for field in [
        json!({"catalogId":"https://example.invalid/other"}),
        json!({"sendDataModel":true}),
        json!({"approvalId":"example"}),
        json!({"surfaceId":"prototype"}),
    ] {
        let mut message = start.clone();
        message["createSurface"]
            .as_object_mut()
            .unwrap()
            .extend(field.as_object().unwrap().clone());
        assert!(!parse_messages(&message.to_string())
            .unwrap_err()
            .contains("private_test"));
    }
    for invalid in [
        json!({"version":"0.9","createSurface":start["createSurface"]}),
        json!({"version":"1.0","createSurface":start["createSurface"],"deleteSurface":{"surfaceId":"s"}}),
        json!([start, start]),
        text(json!("private_test<script>")),
        text(json!("private_test\u{1b}[2J")),
        text(json!("\u{202e}private_test")),
        text(json!({"@call":"run"})),
        create(json!([{"id":"root","component":"TextField","label":"API\u{200b}_KEY"}])),
        create(
            json!([{"id":"root","component":"ParameterForm","fields":[{"name":"pass_word","label":"Example","type":"text"}]}]),
        ),
        create(json!([{"id":"root","component":"Card","child":{"@path":"/child"}}])),
        create(
            json!([{"id":"root","component":"Button","child":"x","action":{"functionCall":{"name":"run"}}},
                      {"id":"x","component":"Text","text":"private_test"}]),
        ),
    ] {
        let message = parse_messages(&invalid.to_string()).unwrap_err();
        assert!(!message.contains("private_test"));
    }
}

#[test]
fn reject_invalid_scientific_relationships_even_after_binding() {
    for mut component in [
        json!({"component":"LineChart","points":[{"x":1}]}),
        json!({"component":"Heatmap","rows":["A"],"columns":["B","C"],"values":[[1]]}),
        json!({"component":"DataFrameViewer","columns":["A"],"rows":[[1,2]]}),
        json!({"component":"VolcanoPlot","points":[{"label":"A","log2FoldChange":0,"pValue":1.1}]}),
        json!({"component":"NetworkGraph","nodes":[{"id":"a","label":"A"}],"edges":[{"source":"a","target":"b"}]}),
        json!({"component":"KaplanMeierPlot","series":[{"label":"A","points":[{"time":2,"survival":1},{"time":1,"survival":0.5}]}]}),
        json!({"component":"ChoicePicker","label":"Choose","options":[{"label":"A","value":"a"}],"value":"b"}),
        json!({"component":"ParameterForm","fields":[{"name":"n","label":"N","type":"number","min":2,"max":1}]}),
    ] {
        component["id"] = json!("root");
        assert!(parse_messages(&create(json!([component])).to_string()).is_err());
    }
    let bound = create(json!([{"id":"root","component":"Histogram","values":{"@path":"/items"}}]));
    assert!(
        parse_messages(&json!([bound, update("/items", json!([1, "two"]))]).to_string()).is_err()
    );
}

#[test]
fn bound_the_wire_group_and_each_copy_of_a_large_bound_value() {
    assert!(parse_messages(&" ".repeat(MAX_BYTES + 1)).is_err());
    let mut group = vec![text(json!("Visible"))];
    group.extend((0..MAX_MESSAGES).map(|_| update("/unused", Value::Null)));
    assert!(parse_messages(&json!(group).to_string()).is_err());
    let message = create(json!([
        {"id":"root","component":"Column","children":["left","right"]},
        {"id":"left","component":"Text","text":{"@path":"/large"}},
        {"id":"right","component":"Text","text":{"@path":"/large"}},
    ]));
    let source = json!([message, update("/large", json!("x".repeat(MAX_BYTES / 2)))]).to_string();
    assert!(source.len() < MAX_BYTES);
    assert!(parse_messages(&source).unwrap_err().contains("1 MiB"));
}

#[test]
fn stream_express_and_json_across_every_utf8_split() {
    let express = "  <a2ui>  \nroot = Text(\"Δ reading\")\n </a2ui>\t";
    let compiled = parse_messages(express).unwrap();
    assert_eq!(summarize(&compiled), "Δ reading");
    let raw = text(json!("Second"));
    let input = format!("Intro\n{express}\n   ~~~~ \tA2UI \r\n{raw}\r\n ~~~~~");
    let expected = "Intro\nΔ reading\nSecond";
    assert_eq!(project_text(&input), expected);
    for boundary in input.char_indices().map(|(i, _)| i) {
        let (a, b) = input.split_at(boundary);
        let mut stream = TextProjector::with_messages();
        let mut output = stream.push(a);
        output.push_str(&stream.push(b));
        output.push_str(&stream.finish());
        assert_eq!(output, expected, "split at {boundary}");
        assert_eq!(
            stream.take_messages(),
            vec![compiled.clone(), vec![raw.clone()]]
        );
        assert!(stream.take_messages().is_empty());
        assert!(stream.finish().is_empty());
    }
}

#[test]
fn prose_is_immediate_and_capture_requires_a_complete_valid_group() {
    let mut stream = TextProjector::with_messages();
    assert_eq!(stream.push("Ordinary prose"), "Ordinary prose");
    assert_eq!(stream.push("\n<a"), "\n");
    assert_eq!(stream.push("2ui>\nroot = Text(\"Ready\")\n</a2ui>"), "");
    assert!(stream.take_messages().is_empty());
    assert_eq!(stream.push("\nDone"), "Ready\nDone");
    assert_eq!(stream.take_messages().len(), 1);
    assert!(stream.finish().is_empty());
    for input in [
        "<a2ui>\nroot = Text(\"private_test\")\n",
        "<a2ui>\nroot = Unknown(\"private_test\")\n</a2ui>",
        "~~~a2ui\nprivate_test\n~~~",
        "~~~a2ui\nprivate_test\n",
    ] {
        let mut result = String::new();
        for c in input.chars() {
            result.push_str(&stream.push(&c.to_string()));
        }
        result.push_str(&stream.finish());
        assert!(result.contains("unavailable"));
        assert!(!result.contains("private_test"));
        assert!(stream.take_messages().is_empty());
    }
    let huge = format!("<a2ui>\n{}\n</a2ui>\nResumed", "x".repeat(MAX_BYTES + 1));
    let output = project_text(&huge);
    assert!(output.contains("1 MiB"));
    assert!(output.ends_with("\nResumed"));
}

#[test]
fn preserve_markdown_quotes_and_literal_code_examples() {
    for source in [
        "> <a2ui>\n> root = Text(\"Example\")\n> </a2ui>",
        "    <a2ui>\n    root = Text(\"Example\")\n    </a2ui>",
        "~~~text\n<a2ui>\nroot = Text(\"Example\")\n</a2ui>\n~~~",
        "````markdown\n```a2ui\n{}\n```\n````",
        "```json\r\n{\"text\":\"example\"}\r\n```",
        "Ordinary <a2ui> mention and inline ```a2ui",
        "   ~~~a2ui preview\nexample\n~~~",
        "   <a2ui> preview\nexample\n</a2ui>",
    ] {
        let mut stream = TextProjector::default();
        let mut result = String::new();
        for c in source.chars() {
            result.push_str(&stream.push(&c.to_string()));
        }
        result.push_str(&stream.finish());
        assert_eq!(result, source);
    }
}

#[test]
fn summaries_do_not_turn_citations_into_active_markdown_or_disclose_context() {
    let message = create(json!([
        {"id":"root","component":"Button","child":"label","action":{"event":{
            "name":"compare","context":{"details":"private_test"}
        }}},
        {"id":"label","component":"Text","text":"![Image](https://example.invalid/a) WWW.example.invalid"}
    ]));
    let messages = parse_messages(&message.to_string()).unwrap();
    let summary = summarize(&messages);
    assert!(summary.contains(r"!\[Image\](https\://example.invalid/a) WWW\.example.invalid"));
    assert!(!summary.contains("private_test"));
    assert!(!summary.contains("compare"));
}

#[test]
fn shared_express_markup_cases_project_with_independent_scope_per_block() {
    let corpus: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/a2ui/express.json")).unwrap();
    let views = corpus["valid"].as_array().unwrap();
    let cases = corpus["markup"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let source = case["text"].as_str().unwrap();
        let expected: Vec<_> = case["views"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| {
                let view = views.iter().find(|v| v["name"] == *name).unwrap();
                view["messages"].clone()
            })
            .collect();
        let mut stream = TextProjector::with_messages();
        let mut output = String::new();
        for c in source.chars() {
            output.push_str(&stream.push(&c.to_string()));
        }
        output.push_str(&stream.finish());
        assert_eq!(
            json!(stream.take_messages()),
            Value::Array(expected.clone()),
            "{}",
            case["name"]
        );
        if expected.is_empty() {
            assert_eq!(output, source);
        } else {
            assert!(!output.contains("root = "));
            assert!(!output.contains("<a2ui>"));
        }
    }
}

#[test]
fn malformed_nested_express_stays_hidden_through_the_outer_close() {
    let body = concat!(
        "<a2ui>\r\n  <a2ui>\t\n<a2ui>\nroot = Text(\"Inner\")\n",
        "</a2ui>\r\n  </a2ui> \n![Discarded](file:///private_test)\n",
        "<b>private_test</b>\n~~~a2ui\n{}\n~~~\n",
    );
    let closed = format!("{body}</a2ui>\nAfter");
    let expected = "[A2UI display unavailable. Nested A2UI Express blocks are unsupported.]\nAfter";
    for (boundary, _) in closed.char_indices() {
        let mut stream = TextProjector::with_messages();
        let (a, b) = closed.split_at(boundary);
        let mut output = stream.push(a);
        if boundary <= body.len() {
            assert!(output.is_empty());
        }
        output.push_str(&stream.push(b));
        output.push_str(&stream.finish());
        assert_eq!(output, expected, "split at {boundary}");
        assert!(stream.take_messages().is_empty());
    }
    for suffix in ["", "</a2", "</a2ui> extra\n"] {
        let mut stream = TextProjector::with_messages();
        for c in body.chars().chain(suffix.chars()) {
            assert!(stream.push(&c.to_string()).is_empty());
        }
        assert_eq!(
            stream.finish(),
            "[A2UI display unavailable. The answer ended before the closing delimiter.]"
        );
        assert!(stream.take_messages().is_empty());
        assert_eq!(stream.push("Next answer"), "Next answer");
    }
}

#[test]
fn oversized_express_keeps_tracking_nested_delimiters() {
    let mut stream = TextProjector::with_messages();
    assert!(stream.push("<a2ui>\n").is_empty());
    assert!(stream.push(&"x".repeat(MAX_BYTES + 1)).is_empty());
    assert!(stream
        .push("\n<a2ui>\n</a2ui>\nprivate_test\n</a2ui>")
        .is_empty());
    let result = stream.finish();
    assert!(result.contains("unavailable"));
    assert!(!result.contains("private_test"));
    assert!(stream.take_messages().is_empty());
}

/// Past the palette's tenth color the app draws a series in its gray, and the summary says which in one sentence:
/// for line, bar and scatter charts, a survival plot and a network. Ten series, a quiet one, a look's palette and
/// a highlight say nothing.
#[test]
fn a_native_figure_with_more_series_than_colors_says_which_share_the_gray() {
    const NAMES: [&str; 15] = [
        "Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa",
        "Lambda", "Mu", "Nu", "Xi", "Omicron",
    ];
    const SAID: &str =
        "Series past the tenth (Lambda, Mu) share the gray; group them or split the figure.";
    let read = |component: Value| {
        let mut component = component;
        component["id"] = json!("root");
        summarize(&parse_messages(&create(json!([component])).to_string()).unwrap())
    };
    let points = |names: &[&str]| -> Value {
        (names.iter().enumerate())
            .flat_map(|(k, name)| {
                [
                    json!({"x": 1, "y": k, "series": name}),
                    json!({"x": 2, "y": k + 1, "series": name}),
                ]
            })
            .collect()
    };
    for chart in ["LineChart", "BarChart", "ScatterPlot"] {
        let summary =
            read(json!({"component": chart, "title": "Cohorts", "points": points(&NAMES[..12])}));
        assert!(
            summary.ends_with(&format!("\n{SAID}")),
            "{chart}: {summary}"
        );
        assert_eq!(summary.matches("past the tenth").count(), 1, "{summary}");
    }
    let many = read(json!({"component": "LineChart", "points": points(&NAMES)}));
    assert!(
        many.contains("Series past the tenth (Lambda, Mu, Nu and 2 more) share the gray;"),
        "{many}"
    );
    let quiet = [&NAMES[..10], &["Other"]].concat();
    for (why, chart) in [
        (
            "ten",
            json!({"component": "LineChart", "points": points(&NAMES[..10])}),
        ),
        (
            "quiet",
            json!({"component": "LineChart", "points": points(&quiet)}),
        ),
        (
            "palette",
            json!({"component": "LineChart", "points": points(&NAMES[..12]), "look": {"colors": "okabe-ito"}}),
        ),
        (
            "highlight",
            json!({"component": "LineChart", "points": points(&NAMES[..12]), "highlight": "Alpha"}),
        ),
    ] {
        assert!(!read(chart).contains("past the tenth"), "{why}");
    }
    let unlit =
        json!({"component": "LineChart", "points": points(&NAMES[..12]), "highlight": "Nobody"});
    assert!(read(unlit).contains(SAID));

    let series: Vec<Value> = (NAMES[..11].iter())
        .map(|label| json!({"label": label, "points": [{"time": 0, "survival": 1}, {"time": 5, "survival": 0.5}]}))
        .collect();
    let survival = read(json!({"component": "KaplanMeierPlot", "series": series}));
    assert!(
        survival.contains("Series past the tenth (Lambda) share the gray;"),
        "{survival}"
    );
    let nodes: Vec<Value> = (NAMES[..12].iter())
        .map(|name| json!({"id": name, "label": name, "group": name}))
        .collect();
    let edges = json!([{"source": "Alpha", "target": "Beta"}]);
    for graph in ["NetworkGraph", "PipelineGraph"] {
        let drawn = read(json!({"component": graph, "nodes": nodes, "edges": edges}));
        assert!(
            drawn.contains("Groups past the tenth (Lambda, Mu) share the gray;"),
            "{graph}: {drawn}"
        );
    }
}

/// What `present_surface` answers a served client, through the real tool router.
async fn present_over_mcp(express: &str) -> Result<rmcp::model::CallToolResult, String> {
    use rmcp::{model::CallToolRequestParams, service::ServiceError, ServiceExt};
    let (server_io, client_io) = tokio::io::duplex(1 << 20);
    let (server, client) = tokio::join!(A2uiRouter::new().serve(server_io), ().serve(client_io));
    let (_server, client) = (server.unwrap(), client.unwrap());
    let arguments = json!({ "express": express }).as_object().unwrap().clone();
    match client
        .call_tool(CallToolRequestParams {
            meta: None,
            name: "present_surface".into(),
            arguments: Some(arguments),
            task: None,
        })
        .await
    {
        Ok(result) => Ok(result),
        Err(ServiceError::McpError(error)) => {
            assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
            Err(error.message.into_owned())
        }
        Err(other) => panic!("present_surface did not answer: {other}"),
    }
}

#[tokio::test]
async fn an_unknown_component_points_to_the_figure_tool_without_repeating_its_name() {
    const POINTER: &str =
        "For a figure, call `render_figure` with kind `plot`; `describe_catalog` lists the components.";
    for source in [
        r#"root = Zebra(title="x")"#,
        r#"root = Column([Zebra("x")])"#,
    ] {
        let said = present_over_mcp(source).await.unwrap_err();
        assert_eq!(
            said,
            format!("{} {POINTER}", express::UNKNOWN_COMPONENT),
            "{source}"
        );
        assert!(!said.contains("Zebra"), "{source}");
    }
    // One sentence more, held to its measured cost: 23 tokens in o200k.
    let added = tiktoken_rs::o200k_base()
        .unwrap()
        .encode_ordinary(&format!(" {POINTER}"))
        .len();
    assert!(added <= 23, "the pointer costs {added} tokens");

    // Every other refusal stays as it was, and so does a block in prose.
    for source in [r#"root = Text("#, r#"root = Text(text="a", nope=1)"#] {
        let said = present_over_mcp(source).await.unwrap_err();
        assert!(!said.contains("render_figure"), "{source}: {said}");
    }
    let prose = project_text("<a2ui>\nroot = Zebra(title=\"x\")\n</a2ui>");
    assert!(prose.contains("unavailable") && !prose.contains("render_figure"));
    assert!(!prose.contains("Zebra"));
    assert!(present_over_mcp(r#"root = Text("Ready")"#).await.is_ok());
}
