//! A legacy CDN environment flag must never change a dashboard's local assets.
//! Keep the flag isolated in its own integration test process.

#[path = "support/path_sandbox.rs"]
mod path_sandbox;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use biorouter_mcp::AutoVisualiserRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, RawContent, ResourceContents};
use serde_json::json;

const ASSET_PLACEHOLDER: &str = "<!--AUTOVIS_ASSETS-->";

fn html_of(result: &CallToolResult) -> String {
    if let RawContent::Resource(resource) = &*result.content[0] {
        if let ResourceContents::BlobResourceContents { blob, .. } = &resource.resource {
            return String::from_utf8(STANDARD.decode(blob).unwrap()).unwrap();
        }
    }
    panic!("expected a blob resource");
}

fn panel_documents(html: &str) -> Vec<String> {
    html.split("<script type=\"text/plain\" id=\"autovis-panel-")
        .skip(1)
        .filter_map(|chunk| {
            let (_, rest) = chunk.split_once('>')?;
            let (b64, _) = rest.split_once("</script>")?;
            Some(String::from_utf8(STANDARD.decode(b64.trim()).unwrap()).unwrap())
        })
        .collect()
}

#[tokio::test]
async fn cdn_mode_still_produces_a_self_contained_report() {
    std::env::set_var("BIOROUTER_AUTOVIS_CDN", "1");

    let router = AutoVisualiserRouter::new();
    let result = router
        .render_dashboard(Parameters(
            serde_json::from_value(json!({
                "title": "CDN report",
                "panels": [
                    {"title": "Network", "figure": {"tool": "render_network", "params": {"data": {
                        "nodes": [{"id": "TP53"}, {"id": "MDM2"}],
                        "links": [{"source": "TP53", "target": "MDM2"}]
                    }}}},
                    // A second D3 panel: the library must still be stored once.
                    {"title": "Shared", "figure": {"tool": "render_chord", "params": {"data": {
                        "labels": ["A", "B"], "matrix": [[0.0, 2.0], [2.0, 0.0]]
                    }}}}
                ]
            }))
            .unwrap(),
        ))
        .await
        .unwrap();

    let html = html_of(&result);
    std::env::remove_var("BIOROUTER_AUTOVIS_CDN");

    // Every panel still carries the sentinel, so the page's JS runs and injects
    // both the library sources and the embed stylesheet.
    let panels = panel_documents(&html);
    assert_eq!(panels.len(), 2);
    for panel in &panels {
        assert!(
            panel.contains(ASSET_PLACEHOLDER),
            "CDN mode must not pre-substitute the panel's asset placeholder"
        );
    }

    // The report never references a CDN: the renderer's CSP would block it.
    assert!(
        !html.contains("cdn.jsdelivr.net"),
        "a report must inline its libraries, not reference a CDN"
    );
    assert!(!html.contains("data-kind=\"tag\""));

    // D3 is stored exactly once, as inlined source, for both panels.
    assert_eq!(html.matches("data-autovis-asset=\"d3\"").count(), 1);
    assert!(html.contains("data-autovis-asset=\"d3\" data-kind=\"js\""));
    assert!(
        html.len() > 200_000,
        "D3 should be inlined (~280 KB), got {} bytes",
        html.len()
    );

    // Each panel still declares which libraries it needs.
    assert!(html.contains(r#""assets":["d3"]"#));
}
