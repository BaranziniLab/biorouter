//! One synthetic example of every figure kind, drawn through `render_figure`.
//!
//! `fixtures/figures/<kind>.json` is `{ "data": …, "page"?: … }`: the payload a model sends,
//! and what the page is handed when Rust compiles that payload into something else (Mermaid
//! source, a normalised chart). The desktop's `figures.browser.test.ts` draws the same files.
//!
//! To look at the documents: `FIGURE_FIXTURE_DIR=/tmp/figures cargo test -p biorouter-mcp \
//!   --test figure_fixtures -- --ignored`

#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use biorouter_mcp::autovisualiser::FigureKind;
use biorouter_mcp::A2uiRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, RawContent, ResourceContents};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn fixtures() -> Vec<(String, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/figures");
    let mut all: Vec<(String, Value)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path: PathBuf = entry.unwrap().path();
            let kind = path.file_stem().unwrap().to_str().unwrap().to_string();
            let body = std::fs::read_to_string(&path).unwrap();
            (kind, serde_json::from_str(&body).unwrap())
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

fn html_of(result: &CallToolResult) -> String {
    for item in &result.content {
        if let RawContent::Resource(resource) = &item.raw {
            if let ResourceContents::BlobResourceContents {
                blob, mime_type, ..
            } = &resource.resource
            {
                if mime_type.as_deref() == Some("text/html") {
                    return String::from_utf8(STANDARD.decode(blob).unwrap()).unwrap();
                }
            }
        }
    }
    panic!("expected an HTML figure");
}

async fn draw(kind: &str, data: &Value) -> CallToolResult {
    let params = serde_json::from_value(json!({ "kind": kind, "data": data })).unwrap();
    A2uiRouter::new()
        .render_figure(Parameters(params))
        .await
        .unwrap_or_else(|error| panic!("{kind}: {}", error.message))
}

/// The template a kind is drawn with, and the text just before its payload.
fn template_of(kind: &str) -> (String, String) {
    let name = match kind {
        "calendar_heatmap" => "calendar",
        "flowchart" | "gantt" | "sequence" | "mindmap" | "er_diagram" | "state_diagram"
        | "class_diagram" => "mermaid",
        _ => kind,
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/autovisualiser/templates")
        .join(format!("{name}_template.html"));
    let template = std::fs::read_to_string(&path).unwrap();
    let payload = regex::Regex::new(r"([^\n]*)\{\{[A-Z]+_(?:DATA|CODE)\}\}").unwrap();
    let before = payload.captures(&template).expect("a payload slot")[1].to_owned();
    (template, before)
}

/// The payload a page was handed, read back off its script.
fn payload_of(html: &str, before: &str) -> Value {
    let (_, after) = html.split_once(before).expect("the payload's line");
    serde_json::Deserializer::from_str(after)
        .into_iter()
        .next()
        .unwrap()
        .unwrap()
}

/// `page` must say everything the page got. Rust adds the fields nobody set, as
/// null, false or an empty list, and writes 5 as 5.0.
fn same(page: &Value, got: &Value) -> bool {
    match (page, got) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.iter()
                .all(|(key, a)| same(a, b.get(key).unwrap_or(&Value::Null)))
                && b.iter().all(|(key, b)| {
                    a.contains_key(key)
                        || *b == Value::Null
                        || *b == json!(false)
                        || *b == json!([])
                })
        }
        _ => page == got,
    }
}

#[test]
fn every_kind_has_one_example() {
    let mut kinds: Vec<&str> = FigureKind::ALL.iter().map(|kind| kind.slug()).collect();
    kinds.sort_unstable();
    let examples = fixtures();
    let names: Vec<&str> = examples.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(names, kinds);
}

#[tokio::test]
async fn every_example_draws_with_the_payload_it_says() {
    // The older page script names `{{COMMON}}` in a comment.
    let slot = regex::Regex::new(r"\{\{(?:ASSETS|FIGURE|TITLE|[A-Z]+_(?:DATA|CODE))\}\}").unwrap();
    for (kind, fixture) in fixtures() {
        let html = html_of(&draw(&kind, &fixture["data"]).await);
        assert!(!slot.is_match(&html), "{kind} left a slot unfilled");
        let got = payload_of(&html, &template_of(&kind).1);
        let page = fixture.get("page").unwrap_or(&fixture["data"]);
        assert!(same(page, &got), "{kind}: {page}\n{got}");
    }
}

/// Every kind takes a title and a caption. A page drawn with `{{FIGURE}}` gets
/// them as data: text that looks like markup or like a slot stays text.
#[tokio::test]
async fn every_kind_takes_a_title_and_a_caption() {
    const CAPTION: &str =
        "Say so. </script><script>bad()</script> {{CUSTOM_DATA}} {{TIMELINE_DATA}}";
    for (kind, fixture) in fixtures() {
        let mut data = match &fixture["data"] {
            Value::String(code) => json!({ "code": code }),
            data => data.clone(),
        };
        data["title"] = json!("What it shows");
        data["subtitle"] = json!("Pilot cohort");
        data["caption"] = json!(CAPTION);
        let html = html_of(&draw(&kind, &data).await);
        assert!(!html.contains("<script>bad()"), "{kind}");
        if !template_of(&kind).0.contains("{{FIGURE}}") {
            continue;
        }
        let words = payload_of(&html, "window.__BR_VIZ_TEXT__=");
        assert_eq!(words["title"], "What it shows", "{kind}");
        assert_eq!(
            words["caption"],
            format!("Pilot cohort. {CAPTION}"),
            "{kind}"
        );
    }
}

#[tokio::test]
#[ignore = "writes every figure to $FIGURE_FIXTURE_DIR"]
async fn dump_every_figure() {
    let out = PathBuf::from(std::env::var("FIGURE_FIXTURE_DIR").expect("set FIGURE_FIXTURE_DIR"));
    std::fs::create_dir_all(&out).unwrap();
    for (kind, fixture) in fixtures() {
        let html = html_of(&draw(&kind, &fixture["data"]).await);
        std::fs::write(out.join(format!("{kind}.html")), html).unwrap();
    }
}
