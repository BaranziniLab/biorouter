#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use biorouter_mcp::a2ui::{
    compile_express, parse_messages, project_text, summarize, summarize_in_prose, CATALOG_ID,
};
use serde_json::{json, Value};

fn summary(component: Value) -> String {
    let source = json!({"version":"1.0","createSurface":{
        "surfaceId":"review","catalogId":CATALOG_ID,"components":[component]
    }})
    .to_string();
    let messages = parse_messages(&source).expect("valid form fixture");
    let text = summarize(&messages);
    let shown = summarize_in_prose(&messages);
    assert_eq!(project_text(&format!("```a2ui\n{source}\n```")), shown);
    let lines = |text: &str| -> Vec<String> {
        let lines = text.lines().map(str::trim_end);
        let lines = lines.filter(|line| !line.is_empty());
        lines.map(str::to_owned).collect()
    };
    assert_eq!(lines(&shown), lines(&text));
    text
}

#[test]
fn parameter_summary_explains_required_fields_defaults_bounds_and_choices() {
    let text = summary(json!({
        "id":"root","component":"ParameterForm","title":"Chart settings",
        "fields":[
            {"name":"title","label":"Heading","type":"text","value":"Quarterly totals"},
            {"name":"offset","label":"Offset","type":"number","min":-2.5,"max":8,"value":0,"required":true},
            {"name":"labels","label":"Labels","type":"boolean","value":false},
            {"name":"grouping","label":"Grouping","type":"select","required":true,"value":"Week","options":["Day","Week","Month"]},
            {"name":"start","label":"Start","type":"number","min":0},
            {"name":"end","label":"End","type":"number","max":20}
        ],
        "caption":"Use the dates shown."
    }));
    assert!(text.starts_with("Chart settings\n"));
    assert!(text.contains("Heading · text · optional · default Quarterly totals"));
    assert!(text.contains("Offset · number · required · minimum -2.5 · maximum 8 · default 0"));
    assert!(text.contains("Labels · boolean (Yes or No) · optional · default No"));
    assert!(text.contains("Grouping · select · required · default Week"));
    assert!(text.contains("1. Day · 2. Week · 3. Month"));
    assert!(text.contains("Start · number · optional · minimum 0\n"));
    assert!(text.contains("End · number · optional · maximum 20\n"));
    assert!(text.ends_with("Use the dates shown."));
}

#[test]
fn a_question_reads_as_numbered_lines_without_the_value_behind_a_label() {
    let text = summary(json!({
        "id":"root","component":"Question","question":"Which control group?",
        "options":[
            {"label":"Sea level residents","note":"18 samples","value":"hidden_1"},
            {"label":"GTEx","value":"hidden_2","color":2,"sketch":"box"}
        ],
        "value":"hidden_1",
        "note":"GTEx has no placenta."
    }));
    assert_eq!(
        text,
        "Which control group?\nGTEx has no placenta.\n1. Sea level residents (18 samples)\n2. GTEx\nOr write your own answer."
    );
}

/// In Markdown, a line after a list is part of its last item and two lines are one paragraph.
#[test]
fn a_question_in_an_answer_keeps_its_lines_in_markdown() {
    let prose = |view: &str| summarize_in_prose(&compile_express(view).expect("a valid view"));
    assert_eq!(
        prose(r#"root = Question("Which arm?", ["Stage II", "Stage III"])"#),
        "Which arm?\n1. Stage II\n2. Stage III\n\nOr write your own answer."
    );
    assert_eq!(
        prose(
            r#"root = Form("Cut", [{name:"as", label:"As", type:"choice", options:["PDF","PNG"], value:"PNG", closed:true}, {name:"w", label:"Width", type:"number", value:7}, {name:"n", label:"Names", type:"boolean", value:false}])"#
        ),
        "Cut  \nAs, now PNG\n1. PDF\n2. PNG\n\nWidth, a number, now 7  \nNames, yes or no, now No"
    );
}

#[test]
fn picker_summary_lists_late_choices_and_resolves_the_current_label_only() {
    let options: Vec<_> = (1..=12)
        .map(|i| json!({"label":format!("Floor {i}"),"value":format!("hidden_{i}")}))
        .collect();
    let source = format!(
        "<a2ui>\n$/floor = \"hidden_1\"\nroot = ChoicePicker(label=\"Floor\", options={}, value=$/floor)\nsurface(\"answer\", update=true)\n$/floor = \"hidden_12\"\n</a2ui>",
        Value::Array(options)
    );
    let messages = parse_messages(&source).unwrap();
    let text = project_text(&source);
    assert_eq!(text, summarize(&messages));
    assert!(text.contains("Floor · selected Floor 12 · Choose one"));
    assert!(text.contains("9. Floor 9 · 10. Floor 10 · 11. Floor 11 · 12. Floor 12"));
    assert!(!text.contains("hidden_"));
}

#[test]
fn form_summary_keeps_newly_visible_defaults_and_late_options_inert() {
    let text = summary(json!({"id":"root","component":"ParameterForm","fields":[
        {"name":"note","label":"Note","type":"text","value":"![Preview](https://example.invalid)\n`demo`"},
        {"name":"area","label":"Area","type":"select","options":["A","B","C","D","E","F","G","H","www.example.invalid"]}
    ]}));
    assert!(text.contains(r"!\[Preview\](https\://example.invalid) \`demo\`"));
    assert!(text.contains(r"9. www\.example.invalid"));
    assert!(!text.contains("https://"));
}

#[test]
fn oversized_forms_and_pickers_end_with_a_bounded_omission_notice() {
    let choices: Vec<_> = (1..=256)
        .map(|i| json!({"label":format!("{} {i}", "広".repeat(120)), "value":format!("code{i}")}))
        .collect();
    let fields: Vec<_> = (1..=64)
        .map(|i| json!({"name":format!("n{i}"), "label":format!("Field {i}"), "type":"text"}))
        .collect();
    for component in [
        json!({"id":"root","component":"ChoicePicker","label":"District","options":choices,"value":"code256"}),
        json!({"id":"root","component":"ParameterForm","title":"Details","fields":fields}),
    ] {
        let text = summary(component);
        assert!(text.ends_with("… More content omitted."));
        assert!(text.chars().count() <= 4096);
        assert!(text.lines().count() <= 64);
        if text.starts_with("District") {
            assert!(text.contains(" 256 · Choose one"));
            assert!(!text.contains("code256"));
        } else {
            assert!(text.contains("Field 9 · text"));
        }
    }
}

#[test]
fn decisions_include_the_last_label_without_exposing_internal_values() {
    let choices: Vec<_> = (1..=11)
        .map(|index| json!({"label":format!("Month {index}"),"value":format!("internal_{index}")}))
        .collect();
    let text = summary(json!({
        "id": "root", "component":"Decision", "question":"Which month?", "choices":choices
    }));
    assert!(text.starts_with("Which month? · Choose one · 1. Month 1"));
    assert!(text.ends_with("10. Month 10 · 11. Month 11"));
    assert!(!text.contains("internal_"));
}
