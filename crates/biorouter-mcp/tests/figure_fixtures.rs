//! One synthetic example of every figure kind, drawn through `render_figure`.
//!
//! `fixtures/figures/<kind>.json` is `{ "data": …, "page"?: … }`: the payload a model sends,
//! and what the page is handed when Rust compiles that payload into something else (Mermaid
//! source, a normalised chart). A second example of a kind names it in `kind`. The desktop's `figures.browser.test.ts` draws the same files.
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

/// The kind an example is of: the one it names, else its file's name.
fn kind_of<'a>(name: &'a str, fixture: &'a Value) -> &'a str {
    fixture["kind"].as_str().unwrap_or(name)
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

/// The text just before a kind's payload in its template.
fn before_payload(kind: &str) -> String {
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
    payload.captures(&template).expect("a payload slot")[1].to_owned()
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
fn every_kind_has_an_example_of_its_own_name() {
    let mut kinds: Vec<&str> = FigureKind::ALL.iter().map(|kind| kind.slug()).collect();
    kinds.sort_unstable();
    let (second, first): (Vec<_>, Vec<_>) = fixtures()
        .into_iter()
        .partition(|(_, fixture)| fixture.get("kind").is_some());
    let names: Vec<&str> = first.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, kinds);
    for (name, fixture) in &second {
        assert!(name.starts_with(kind_of(name, fixture)), "{name}");
        assert!(kinds.contains(&kind_of(name, fixture)), "{name}");
    }
}

#[tokio::test]
async fn every_example_draws_with_the_payload_it_says() {
    let slot = regex::Regex::new(r"\{\{[A-Z_]+\}\}").unwrap();
    for (name, fixture) in fixtures() {
        let kind = kind_of(&name, &fixture);
        let html = html_of(&draw(kind, &fixture["data"]).await);
        assert!(!slot.is_match(&html), "{name} left a slot unfilled");
        let got = payload_of(&html, &before_payload(kind));
        let page = fixture.get("page").unwrap_or(&fixture["data"]);
        assert!(same(page, &got), "{name}: {page}\n{got}");
    }
}

/// Every kind takes a title and a caption, as data: text that looks like
/// markup or like a slot stays text.
#[tokio::test]
async fn every_kind_takes_a_title_and_a_caption() {
    const CAPTION: &str =
        "Mean and SEM. </script><script>bad()</script> {{CUSTOM_DATA}} {{TIMELINE_DATA}}";
    for (name, fixture) in fixtures() {
        let kind = kind_of(&name, &fixture);
        let mut data = match &fixture["data"] {
            Value::String(code) => json!({ "code": code }),
            data => data.clone(),
        };
        data["title"] = json!("What it shows");
        data["subtitle"] = json!("Pilot cohort");
        data["caption"] = json!(CAPTION);
        let html = html_of(&draw(kind, &data).await);
        assert!(!html.contains("<script>bad()"), "{name}");
        let words = payload_of(&html, "window.__BR_VIZ_TEXT__=");
        assert_eq!(words["title"], "What it shows", "{name}");
        assert_eq!(
            words["caption"],
            format!("Pilot cohort. {CAPTION}"),
            "{name}"
        );
    }
}

/// Every kind as it is, with a look, and drawn from its own source as a custom figure, then
/// reports of them all, plain and with a look.
#[tokio::test]
#[ignore = "writes every figure to $FIGURE_FIXTURE_DIR"]
async fn dump_every_figure() {
    let out = PathBuf::from(std::env::var("FIGURE_FIXTURE_DIR").expect("set FIGURE_FIXTURE_DIR"));
    std::fs::create_dir_all(&out).unwrap();
    let write = |name: String, result: &CallToolResult| {
        std::fs::write(out.join(format!("{name}.html")), html_of(result)).unwrap()
    };
    let router = A2uiRouter::new();
    let look = json!({
        "text": "larger",
        "legend": "bottom",
        "rules": [{ "marks": { "top": 1 }, "color": "navy" }],
    });
    let figure =
        |call: Value| router.render_figure(Parameters(serde_json::from_value(call).unwrap()));
    let mut panels = Vec::new();
    for (name, fixture) in fixtures() {
        let (kind, data) = (kind_of(&name, &fixture), &fixture["data"]);
        write(name.clone(), &draw(kind, data).await);
        let call = json!({ "kind": kind, "data": data, "look": look });
        write(format!("{name}.look"), &figure(call).await.unwrap());
        panels.push(json!({ "figure": { "kind": kind, "data": data } }));

        let asked = serde_json::from_value(json!({ "kind": kind, "source": true })).unwrap();
        let told = router.describe_figure(Parameters(asked)).await.unwrap();
        let told = &told.content[0].as_text().unwrap().text;
        let mut call = serde_json::from_str::<Value>(told).unwrap()["source"].take();
        if call.is_object() {
            call["data"]["input"] = fixture.get("page").unwrap_or(data).clone();
            write(format!("{name}.source"), &figure(call).await.unwrap());
        }
    }
    // A report takes 24 figures at most.
    for (page, panels) in panels.chunks(17).enumerate() {
        for look in [None, Some(&look)] {
            let mut report = json!({ "title": "Every figure", "panels": panels });
            if let Some(look) = look {
                report["look"] = look.clone();
            }
            let params = serde_json::from_value(report).unwrap();
            let drawn = router.render_dashboard(Parameters(params)).await.unwrap();
            let name = if look.is_some() { ".look" } else { "" };
            write(format!("report-{}{name}", page + 1), &drawn);
        }
    }
}
