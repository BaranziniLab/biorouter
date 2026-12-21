use super::common::validate_data_param;
use super::*;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{ErrorCode, RawContent, ResourceContents, Role};
use rmcp::ServerHandler;
use serde_json::json;

#[tokio::test]
async fn figure_receipt_is_small_while_the_user_keeps_the_complete_artifact() {
    let html = format!(
        "<html><body>{}</body></html>",
        "synthetic-figure".repeat(20_000)
    );
    let (result, _) = common::render_fragment(async {
        common::finish(
            "ui://chart/test",
            "receipt-test",
            &"Δ".repeat(2_000),
            html.clone(),
        )
    })
    .await;
    let wire = serde_json::to_value(&result).unwrap();
    let receipt = wire.get("structuredContent").expect("model-facing receipt");
    assert_eq!(receipt["status"], "created");
    assert_eq!(receipt["uri"], "ui://chart/test");
    assert_eq!(receipt["mimeType"], "text/html");
    assert_eq!(receipt["summary"].as_str().unwrap().chars().count(), 512);
    assert!(serde_json::to_string(receipt).unwrap().len() < 2_000);
    assert_eq!(common::html_from_result(&result).unwrap(), html);
    assert_eq!(result.content.len(), 2);
    assert_eq!(result.content[0].audience().unwrap(), &vec![Role::User]);
    assert_eq!(
        result.content[1].audience().unwrap(),
        &vec![Role::Assistant]
    );
}

#[test]
fn forced_theme_injection_preserves_unicode_document_content() {
    let html = "<!doctype html><html><head><title>Résumé</title></head><body>Δ</body></html>";
    let result = inject_forced_theme(html.to_string(), "dark");

    assert!(result
        .contains("<head><script>window.__BR_VIZ_THEME__=\"dark\";</script><title>Résumé</title>"));
    assert!(result.ends_with("<body>Δ</body></html>"));
}

// ---------------------------------------------------------------------------
// validate_data_param (loosely-typed data guard)
// ---------------------------------------------------------------------------

#[test]
fn test_validate_data_param_rejects_string() {
    let params = json!({
        "data": "{\"labels\": [\"A\", \"B\"], \"matrix\": [[0, 1], [1, 0]]}"
    });
    let err = validate_data_param(&params, false).unwrap_err();
    assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
    assert!(err
        .message
        .contains("must be a JSON object, not a JSON string"));
    assert!(err.message.contains("without comments"));
}

#[test]
fn test_validate_data_param_accepts_object() {
    let params = json!({ "data": { "labels": ["A", "B"], "matrix": [[0, 1], [1, 0]] } });
    let data = validate_data_param(&params, false).unwrap();
    assert!(data.is_object());
    assert_eq!(data["labels"][0], "A");
}

#[test]
fn test_validate_data_param_rejects_array_when_not_allowed() {
    let params = json!({ "data": [{"label": "A", "value": 10}] });
    let err = validate_data_param(&params, false).unwrap_err();
    assert_eq!(err.code, ErrorCode::INVALID_PARAMS);
    assert!(err.message.contains("must be a JSON object"));
}

#[test]
fn test_validate_data_param_accepts_array_when_allowed() {
    let params = json!({ "data": [{"label": "A", "value": 10}] });
    let data = validate_data_param(&params, true).unwrap();
    assert!(data.is_array());
    assert_eq!(data[0]["label"], "A");
}

#[test]
fn test_validate_data_param_missing_data() {
    let params = json!({ "other": "value" });
    let err = validate_data_param(&params, false).unwrap_err();
    assert!(err.message.contains("Missing 'data' parameter"));
}

#[test]
fn test_validate_data_param_rejects_primitive_values() {
    assert!(validate_data_param(&json!({ "data": 42 }), false).is_err());
    assert!(validate_data_param(&json!({ "data": true }), false).is_err());
    assert!(validate_data_param(&json!({ "data": null }), false).is_err());
}

// ---------------------------------------------------------------------------
// Shared infrastructure (escaping, assets, lenient enums)
// ---------------------------------------------------------------------------

#[test]
fn test_js_data_neutralizes_script_breakout() {
    // A literal </script> in data must not be able to break out of the script tag.
    let v = json!({ "name": "</script><script>alert(1)</script>" });
    let s = common::js_data(&v).unwrap();
    assert!(!s.contains("</script>"));
    assert!(s.contains("\\u003c"));
}

#[test]
fn test_js_data_escapes_line_separators() {
    let v = Value::String("line\u{2028}sep\u{2029}end".to_string());
    let s = common::js_data(&v).unwrap();
    assert!(!s.contains('\u{2028}'));
    assert!(!s.contains('\u{2029}'));
    assert!(s.contains("\\u2028"));
}

#[test]
fn test_html_escape() {
    assert_eq!(
        common::html_escape("<b>\"x\" & 'y'</b>"),
        "&lt;b&gt;&quot;x&quot; &amp; &#39;y&#39;&lt;/b&gt;"
    );
}

#[test]
fn test_asset_html_inline_default() {
    let html = common::asset_html(&[Asset::D3]);
    assert!(html.contains("<script>"));
    assert!(!html.contains("cdn.jsdelivr.net"));
}

#[test]
fn test_lenient_chart_type_parsing() {
    // Capitalized / uppercase / padded all parse.
    for raw in ["\"Line\"", "\"LINE\"", "\" line \"", "\"line\""] {
        let parsed: ChartType = serde_json::from_str(raw).unwrap();
        assert!(matches!(parsed, ChartType::Line));
    }
    assert!(serde_json::from_str::<ChartType>("\"pie\"").is_err());
}

#[test]
fn test_lenient_donut_type_parsing() {
    for raw in ["\"Doughnut\"", "\"DONUT\"", "\"doughnut\""] {
        let parsed: DonutChartType = serde_json::from_str(raw).unwrap();
        assert!(matches!(parsed, DonutChartType::Doughnut));
    }
    assert!(matches!(
        serde_json::from_str::<DonutChartType>("\"Pie\"").unwrap(),
        DonutChartType::Pie
    ));
}

// ---------------------------------------------------------------------------
// Result-shape helper used by every render-tool test below.
// ---------------------------------------------------------------------------

fn assert_resource_result(result: &CallToolResult, expected_uri: &str) {
    // Two items: user-audience resource + assistant-audience text confirmation.
    assert_eq!(result.content.len(), 2);
    assert_eq!(result.content[0].audience().unwrap(), &vec![Role::User]);
    assert_eq!(
        result.content[1].audience().unwrap(),
        &vec![Role::Assistant]
    );
    assert!(matches!(&*result.content[1], RawContent::Text(_)));
    if let RawContent::Text(text) = &*result.content[1] {
        assert!(!text.text.contains("rendered inline"));
        assert!(!text.text.contains("already displayed"));
    }
    if let RawContent::Resource(resource) = &*result.content[0] {
        if let ResourceContents::BlobResourceContents {
            uri,
            mime_type,
            blob,
            ..
        } = &resource.resource
        {
            assert_eq!(uri, expected_uri);
            assert_eq!(mime_type.as_ref().unwrap(), "text/html");
            assert!(!blob.is_empty(), "HTML content should not be empty");
        } else {
            panic!("Expected BlobResourceContents");
        }
    } else {
        panic!("Expected Resource content");
    }
}

// ---------------------------------------------------------------------------
// Existing tools (happy path)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_render_sankey() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderSankeyParams {
        data: SankeyData {
            nodes: vec![
                SankeyNode {
                    name: "A".to_string(),
                    category: None,
                },
                SankeyNode {
                    name: "B".to_string(),
                    category: None,
                },
            ],
            links: vec![SankeyLink {
                source: "A".to_string(),
                target: "B".to_string(),
                value: 10.0,
            }],
        },
    });
    let result = router.render_sankey(params).await.unwrap();
    assert_resource_result(&result, "ui://sankey/diagram");
}

#[tokio::test]
async fn test_render_sankey_rejects_unknown_node() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderSankeyParams {
        data: SankeyData {
            nodes: vec![SankeyNode {
                name: "A".to_string(),
                category: None,
            }],
            links: vec![SankeyLink {
                source: "A".to_string(),
                target: "GHOST".to_string(),
                value: 1.0,
            }],
        },
    });
    let err = router.render_sankey(params).await.unwrap_err();
    assert!(err.message.contains("GHOST"));
}

#[tokio::test]
async fn test_render_sankey_rejects_empty() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderSankeyParams {
        data: SankeyData {
            nodes: vec![],
            links: vec![],
        },
    });
    assert!(router.render_sankey(params).await.is_err());
}

#[tokio::test]
async fn test_render_radar() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderRadarParams {
        data: RadarData {
            labels: vec![
                "Speed".to_string(),
                "Power".to_string(),
                "Agility".to_string(),
            ],
            datasets: vec![RadarDataset {
                label: "Player 1".to_string(),
                data: vec![80.0, 90.0, 85.0],
            }],
        },
    });
    let result = router.render_radar(params).await.unwrap();
    assert_resource_result(&result, "ui://radar/chart");
}

#[tokio::test]
async fn test_render_radar_rejects_length_mismatch() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderRadarParams {
        data: RadarData {
            labels: vec!["A".to_string(), "B".to_string()],
            datasets: vec![RadarDataset {
                label: "x".to_string(),
                data: vec![1.0],
            }],
        },
    });
    assert!(router.render_radar(params).await.is_err());
}

#[tokio::test]
async fn test_render_donut() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderDonutParams {
        data: DonutData {
            data: DonutChartData::Single(SingleDonutChart {
                data: vec![
                    DonutDataItem::Number(30.0),
                    DonutDataItem::Number(40.0),
                    DonutDataItem::Number(30.0),
                ],
                labels: Some(vec!["A".to_string(), "B".to_string(), "C".to_string()]),
                title: None,
                chart_type: None,
            }),
        },
    });
    let result = router.render_donut(params).await.unwrap();
    assert_resource_result(&result, "ui://donut/chart");
}

#[tokio::test]
async fn test_render_treemap() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderTreemapParams {
        data: TreemapNode {
            name: "root".to_string(),
            value: None,
            category: None,
            children: Some(vec![
                TreemapNode {
                    name: "A".to_string(),
                    value: Some(100.0),
                    category: Some("Type1".to_string()),
                    children: None,
                },
                TreemapNode {
                    name: "B".to_string(),
                    value: Some(200.0),
                    category: Some("Type2".to_string()),
                    children: None,
                },
            ]),
        },
    });
    let result = router.render_treemap(params).await.unwrap();
    assert_resource_result(&result, "ui://treemap/visualization");
}

#[tokio::test]
async fn test_render_chord() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderChordParams {
        data: ChordData {
            labels: vec!["A".to_string(), "B".to_string(), "C".to_string()],
            matrix: vec![
                vec![0.0, 10.0, 5.0],
                vec![10.0, 0.0, 15.0],
                vec![5.0, 15.0, 0.0],
            ],
        },
    });
    let result = router.render_chord(params).await.unwrap();
    assert_resource_result(&result, "ui://chord/diagram");
}

#[tokio::test]
async fn test_render_chord_rejects_non_square() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderChordParams {
        data: ChordData {
            labels: vec!["A".to_string(), "B".to_string()],
            matrix: vec![vec![0.0, 1.0]],
        },
    });
    assert!(router.render_chord(params).await.is_err());
}

#[tokio::test]
async fn test_render_map() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderMapParams {
        data: MapData {
            markers: vec![MapMarker {
                lat: 0.0,
                lng: 0.0,
                name: Some("Origin".to_string()),
                value: None,
                description: None,
                popup: None,
                color: None,
                label: None,
            }],
            title: None,
            subtitle: None,
            center: None,
            zoom: None,
            auto_fit: None,
        },
    });
    let result = router.render_map(params).await.unwrap();
    assert_resource_result(&result, "ui://map/visualization");
}

#[tokio::test]
async fn test_render_map_rejects_bad_coords() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderMapParams {
        data: MapData {
            markers: vec![MapMarker {
                lat: 999.0,
                lng: 0.0,
                name: None,
                value: None,
                description: None,
                popup: None,
                color: None,
                label: None,
            }],
            title: None,
            subtitle: None,
            center: None,
            zoom: None,
            auto_fit: None,
        },
    });
    assert!(router.render_map(params).await.is_err());
}

#[tokio::test]
async fn test_show_chart() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(ShowChartParams {
        data: ChartData {
            chart_type: ChartType::Scatter,
            datasets: vec![ChartDataset {
                label: "Test Data".to_string(),
                data: ChartDataValues::Points(vec![
                    ChartPoint { x: 1.0, y: 2.0 },
                    ChartPoint { x: 2.0, y: 4.0 },
                ]),
                background_color: None,
                border_color: None,
                fill: None,
                error: None,
                low: None,
                high: None,
                points: None,
            }],
            labels: None,
            title: None,
            subtitle: None,
            x_axis_label: None,
            y_axis_label: None,
            error_is: None,
            bars: None,
            worked_out: None,
        },
    });
    let result = router.show_chart(params).await.unwrap();
    assert_resource_result(&result, "ui://scatter/chart");
}

#[tokio::test]
async fn academic_chart_defaults_preserve_labels_styles_and_script_escaping() {
    let html = render_standalone_figure(
        "show_chart",
        json!({"data": {
            "type": "line",
            "title": "Δοκιμή 東京 — study outcome",
            "subtitle": "Synthetic </script><script>bad()</script> evidence",
            "xAxisLabel": "Follow-up (days)",
            "yAxisLabel": "Outcome (mg/L)",
            "labels": ["Long Unicode category — 東京 🧬", "Comparison"],
            "datasets": [{"label": "Cohort A", "data": [1.0, 2.0],
                "backgroundColor": "#123456", "borderColor": "#654321",
                "borderWidth": 3.0, "tension": 0.2, "fill": true}]
        }}),
    )
    .await
    .expect("academic chart renders");

    assert!(!html.contains("Interactive data visualization"));
    assert_figure_shell(&html);
    assert!(html.contains("Δοκιμή 東京 — study outcome"));
    assert!(html.contains("Outcome (mg/L)"));
    assert!(html.contains("#123456"));
    assert!(html.contains("#654321"));
    assert!(html.contains("\"fill\":true"));
    assert!(!html.contains("</script><script>bad()"));
    assert!(html.contains("\\u003c/script>\\u003cscript>bad()"));
}

#[test]
fn academic_figure_guidance_is_part_of_the_capability_prompt() {
    let router = AutoVisualiserRouter::new();
    for guidance in [
        "scientific defaults",
        "inspect headers and sample rows",
        "For totals, sum only additive amounts across disjoint groups",
        "Count rows only when each represents one requested unit",
        "known units on numeric axes in each panel",
        "zero baseline for bars",
        "avoid red with green",
        "never invent them",
        "claim visual inspection only when you saw the image",
    ] {
        assert!(router.instructions.contains(guidance), "{guidance}");
    }
}

#[tokio::test]
async fn test_render_mermaid() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderMermaidParams {
        mermaid_code: "graph TD;\n    A-->B;\n    A-->C;".to_string(),
    });
    let result = router.render_mermaid(params).await.unwrap();
    assert_resource_result(&result, "ui://mermaid/diagram");
}

#[tokio::test]
async fn test_render_mermaid_rejects_empty() {
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderMermaidParams {
        mermaid_code: "   ".to_string(),
    });
    assert!(router.render_mermaid(params).await.is_err());
}

#[tokio::test]
async fn test_mermaid_blob_has_escaped_code() {
    // The mermaid source must be injected without a raw </script> breakout.
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let router = AutoVisualiserRouter::new();
    let params = Parameters(RenderMermaidParams {
        mermaid_code: "graph TD; A[\"</script>\"]-->B;".to_string(),
    });
    let result = router.render_mermaid(params).await.unwrap();
    if let RawContent::Resource(resource) = &*result.content[0] {
        if let ResourceContents::BlobResourceContents { blob, .. } = &resource.resource {
            let html = String::from_utf8(STANDARD.decode(blob).unwrap()).unwrap();
            // The injected JS string literal must not contain a literal </script>.
            let marker = "const mermaidCode =";
            let start = html.find(marker).unwrap();
            let snippet: String = html
                .get(start..)
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect();
            assert!(!snippet.contains("</script>"));
        }
    }
}

// ---------------------------------------------------------------------------
// render_standalone_figure — the embedding API (figures inside apps).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn standalone_figure_returns_self_contained_html() {
    let html = render_standalone_figure(
        "render_network",
        json!({"data": {"nodes": [{"id": "A"}, {"id": "B"}], "links": [{"source": "A", "target": "B"}]}}),
    )
    .await
    .expect("render_network should render");

    // A complete standalone document...
    assert!(html.contains("<!DOCTYPE") || html.contains("<html"));
    // ...with the library inlined (not a CDN reference).
    assert!(html.contains("https://d3js.org v7"), "D3 should be inlined");
    assert!(html.contains("<script>"));
    assert!(!html.contains("cdn.jsdelivr.net"));
}

#[tokio::test]
async fn standalone_figure_accepts_prefixless_name() {
    // "volcano" must resolve to render_volcano just like the dashboard panels.
    let html = render_standalone_figure(
        "volcano",
        json!({"data": {"points": [{"label": "MYC", "log2fc": 2.4, "negLog10P": 4.0}]}}),
    )
    .await
    .expect("prefixless 'volcano' should render");
    assert!(html.contains("<!DOCTYPE") || html.contains("<html"));
}

#[tokio::test]
async fn standalone_figure_dashboard_works() {
    // A report embedded in an app is legitimate: render_dashboard must dispatch.
    let html = render_standalone_figure(
        "render_dashboard",
        json!({
            "title": "Embedded report",
            "panels": [
                {"title": "Counts", "figure": {"tool": "show_chart", "params": {"data": {
                    "type": "bar", "labels": ["A"], "datasets": [{"label": "S", "data": [1.0]}]
                }}}}
            ]
        }),
    )
    .await
    .expect("render_dashboard should render");
    assert!(html.contains("Embedded report"));
    // A report inlines its libraries too — never a CDN reference.
    assert!(!html.contains("cdn.jsdelivr.net"));
}

/// ⚠ This asserts the per-kind TOOL NAMES on purpose, and it is the one place
/// that still should.
///
/// The dashboard's copy of this message was rewritten to name `render_figure`
/// and the `kind` slugs, because a chat agent sees only three tools and cannot
/// call `render_volcano` (#142). This door is Application Drafter's `ui_figure`, whose
/// own description hands the app agent exactly these names and which has neither
/// `render_figure` nor `describe_figure` — `configure_agent` never injects
/// autovisualiser into an app agent. Sharing one phrasing between the two doors
/// is what created a NEW dead end here while fixing the one over there; the
/// vocabulary is therefore chosen per call site.
#[tokio::test]
async fn standalone_figure_unknown_tool_errs_with_suggestions() {
    let err = render_standalone_figure("totally_made_up", json!({"data": {}}))
        .await
        .unwrap_err();
    assert!(err.contains("Unknown visualization"), "got: {err}");
    // Names the caller can reach for instead.
    assert!(
        err.contains("render_volcano") || err.contains("show_chart"),
        "got: {err}"
    );
    assert!(
        !err.contains("describe_figure"),
        "an app agent has no describe_figure to call: {err}"
    );
}

#[tokio::test]
async fn standalone_figure_invalid_args_err_is_friendly() {
    // show_chart validates that at least one dataset is present.
    let err = render_standalone_figure(
        "show_chart",
        json!({"data": {"type": "bar", "datasets": []}}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("at least one dataset"), "got: {err}");
}

/// The same rule for a REJECTED PAYLOAD, which is the half the shared
/// `figure_argument_error` choke point actually broke.
///
/// Measured before this fix: `ui_figure("render_volcano", …)` with a missing
/// field came back as "`render_figure` arguments are invalid for kind
/// \"volcano\": missing field `log2fc`. Call describe_figure with kind
/// \"volcano\"…" — an app agent being told to fix a call it never made, with two
/// tools it does not have. It must name the tool the caller named.
#[tokio::test]
async fn standalone_figure_invalid_args_name_the_tool_the_caller_named() {
    let err = render_standalone_figure(
        "render_volcano",
        json!({"data": {"points": [{"label": "MYC", "negLog10P": 4.0}]}}),
    )
    .await
    .unwrap_err();

    assert!(
        err.contains("log2fc"),
        "must still say what is wrong: {err}"
    );
    assert!(
        err.contains("render_volcano"),
        "must name the tool `ui_figure` takes: {err}"
    );
    assert!(
        !err.contains("render_figure"),
        "an app agent cannot call render_figure: {err}"
    );
    assert!(
        !err.contains("describe_figure"),
        "an app agent cannot call describe_figure: {err}"
    );
}

#[tokio::test]
async fn offline_diagrams_forbid_external_and_interactive_directives() {
    let router = A2uiRouter::new();
    for source in [
        "%%{init: { 'securityLevel': 'loose' }}%%\ngraph TD; A-->B",
        "---\nconfig:\n  theme: base\n---\ngraph TD; A-->B",
        "graph TD; A-->B; click A callback",
        "graph TD; A-->B\nclick A \"https://example.invalid/\"",
        "graph TD; A@{ img: \"https://example.invalid/p.png\" }",
        "graph TD; A-->B\nstyle A fill:url(https://example.invalid/a)",
    ] {
        let error = router
            .render_mermaid(Parameters(RenderMermaidParams {
                mermaid_code: source.into(),
            }))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(!error.message.contains("example.invalid"));
    }
}

#[test]
fn dashboard_links_and_marker_popups_are_plain_text() {
    let report = include_str!("templates/dashboard_template.html");
    assert!(!report.contains("target=\"_blank\""));
    assert!(report.contains("inlineMd(escapeHtml(panel.caption))"));
    assert!(report.contains("frame.setAttribute('sandbox', 'allow-scripts')"));
    for template in [
        include_str!("templates/map_template.html"),
        include_str!("templates/choropleth_template.html"),
    ] {
        assert!(template.contains("offlineMap()"));
        assert!(!template.contains("tileLayer("));
    }
}

#[tokio::test]
async fn standalone_figure_has_only_local_assets() {
    let html = render_standalone_figure(
        "render_network",
        json!({"data": {"nodes": [{"id": "A"}, {"id": "B"}], "links": [{"source": "A", "target": "B"}]}}),
    )
    .await
    .unwrap();
    assert!(html.contains("https://d3js.org v7"));
    assert!(!html.contains("cdn.jsdelivr.net"));
    assert!(!html.contains("<script src="));
}

// ---------------------------------------------------------------------------
// Third-party attribution.
//
// Every file in `templates/assets/` is `include_str!`d into the binary and
// inlined into the figures BioRouter generates, so shipping a figure is
// redistributing those libraries. MIT, BSD and ISC all require the copyright
// notice and the licence text to travel with the copy. Nothing used to check
// that, which is how four of the seven files came to ship with no notice at
// all, so these tests are the part that stops the fix rotting.
// ---------------------------------------------------------------------------

/// Fails when a file is added to `templates/assets/` without a `LICENSES.md`
/// entry, and when an entry names a file that is no longer there.
#[test]
fn every_vendored_asset_is_covered_by_the_licence_file() {
    use std::collections::BTreeSet;
    use std::path::Path;

    // Resolved through the constant the generated notice points readers at, so a
    // moved or misspelled path fails here rather than sending a user nowhere.
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/<crate> sits two levels below the repository root");
    let licences_path = repo_root.join(common::LICENSES_PATH);
    let licences = std::fs::read_to_string(&licences_path).unwrap_or_else(|e| {
        panic!(
            "{} is the notice BioRouter redistributes with every figure, and it \
             could not be read: {e}",
            licences_path.display()
        )
    });
    let dir = licences_path
        .parent()
        .expect("LICENSES.md lives in the assets directory");

    let on_disk: BTreeSet<String> = std::fs::read_dir(dir)
        .expect("assets directory")
        .map(|entry| entry.expect("assets directory entry"))
        .filter(|entry| entry.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "LICENSES.md" && !name.starts_with('.'))
        .collect();

    assert!(
        on_disk.len() >= 7,
        "expected the vendored libraries to still be present, found {on_disk:?}"
    );

    // A section per file, so an entry cannot decay into a passing mention of the
    // filename somewhere in the prose.
    let documented: BTreeSet<String> = licences
        .lines()
        .filter_map(|line| line.strip_prefix("## `"))
        .filter_map(|rest| rest.strip_suffix('`'))
        .map(str::to_string)
        .collect();

    for name in &on_disk {
        assert!(
            documented.contains(name),
            "{name} is inlined into generated figures, so BioRouter redistributes \
             it, but {} has no '## `{name}`' section. Add the library, version, \
             licence, copyright line and full licence text.",
            common::LICENSES_PATH
        );
    }
    for name in &documented {
        assert!(
            on_disk.contains(name),
            "{} documents {name}, which is not in the assets directory. Remove \
             the stale entry.",
            common::LICENSES_PATH
        );
    }

    // Each section carries the licence facts and a fenced notice. A URL
    // is not a notice that travels, so the text has to be here.
    for section in licences.split("\n## `").skip(1) {
        let name = section.split('`').next().unwrap_or("<unnamed>").to_string();
        for field in ["**Version:**", "**Licence:**", "**Copyright:**"] {
            assert!(
                section.contains(field),
                "the {name} entry in {} is missing {field}",
                common::LICENSES_PATH
            );
        }
        let fenced: String = section
            .split("\n```")
            .nth(1)
            .unwrap_or_default()
            .trim()
            .to_string();
        assert!(
            fenced.len() > 400,
            "the {name} entry in {} has no full licence text (found {} bytes in \
             its code fence)",
            common::LICENSES_PATH,
            fenced.len()
        );
    }
}

#[test]
fn attribution_comment_is_a_well_formed_html_comment() {
    let notice = common::ATTRIBUTION_COMMENT;
    assert!(notice.starts_with("<!--"));
    assert!(notice.trim_end().ends_with("-->"));

    let inner = notice
        .trim_end()
        .trim_start_matches("<!--")
        .trim_end_matches("-->");
    assert!(
        !inner.contains("--"),
        "'--' is illegal inside an HTML comment: {inner}"
    );

    for library in [
        "Chart.js 4.5.0",
        "D3 7.9.0",
        "d3-sankey 0.12.3",
        "Leaflet 1.9.4",
        "Leaflet.markercluster 1.5.3",
        "Mermaid 11.17.2",
        "Natural Earth 1:110m land v5.1.2",
    ] {
        assert!(
            notice.contains(library),
            "the notice does not name {library}"
        );
    }
    for licence in ["MIT", "ISC", "BSD-3-Clause", "BSD-2-Clause"] {
        assert!(notice.contains(licence), "the notice omits {licence}");
    }
    assert!(
        notice.contains(common::LICENSES_PATH),
        "the notice must say where the full texts live"
    );
    assert!(
        notice.len() < 700,
        "this rides in every figure and every dashboard panel, so keep it short: \
         {} bytes",
        notice.len()
    );
}

/// Every `"X.Y.Z"` string literal in a minified bundle, for reading a library's
/// own version back out of the bytes that ship rather than trusting a comment.
fn quoted_semvers(source: &str) -> std::collections::BTreeSet<String> {
    // Splitting on the quote is enough: a `"` byte cannot occur inside a
    // multi-byte UTF-8 character, so every segment is a whole string, and the
    // escaped quotes that break the strict inside/outside alternation only ever
    // add candidates, never hide one.
    source
        .split('"')
        .filter(|segment| is_semver(segment))
        .map(str::to_string)
        .collect()
}

/// Exactly three dot-separated runs of ASCII digits, nothing else.
fn is_semver(text: &str) -> bool {
    let mut parts = text.split('.');
    let three_numbers = (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    });
    three_numbers && parts.next().is_none()
}

/// Every semver-shaped token in `text`, by splitting on anything that is not a
/// digit or a dot.
fn semvers_in(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_ascii_digit() && c != '.')
        .filter(|token| is_semver(token))
        .map(str::to_string)
        .collect()
}

/// The versions a vendored bundle declares about itself.
///
/// Two places carry one, and which one it is varies by library: a `"x.y.z"`
/// string literal in the code (Chart.js, D3, Leaflet) and the banner comment the
/// minifier preserved at the top (d3-sankey has only that). Both are read, so no
/// library needs a rule of its own.
fn declared_versions(source: &str) -> std::collections::BTreeSet<String> {
    /// Long enough for the longest banner here, short enough that this is not a
    /// scan of a 3.5 MB bundle for tokens that are not version declarations.
    const BANNER_CHARS: usize = 2048;

    let banner: String = source.chars().take(BANNER_CHARS).collect();
    let mut versions = quoted_semvers(source);
    versions.extend(semvers_in(&banner));
    versions
}

/// The exact `major.minor.patch` a jsdelivr npm URL pins, or `None` when it
/// floats (`@11`, `@0.12`) or is not such a URL. A floating pin fails the test.
fn exact_version_pinned_in(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://cdn.jsdelivr.net/npm/")?;
    // `<package>@<version>/<path>`. A scoped package's leading `@scope` segment
    // has its `@` at index 0, which is how it is told apart from the one that
    // introduces the version.
    let segment = rest
        .split('/')
        .find(|s| s.find('@').is_some_and(|i| i > 0))?;
    let version = segment.split_once('@')?.1;
    is_semver(version).then(|| version.to_string())
}

/// The two vendored files that carry no version string anywhere in their bytes,
/// so the comparison below has nothing to read.
///
/// They are named rather than skipped silently: a new version-less asset has to
/// be a decision someone took, not one this test took for them.
const NO_VERSION_IN_THE_BYTES: &[&str] = &["leaflet.min.css", "leaflet.markercluster.min.js"];

fn repo_root_for_tests() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("crates/<crate> sits two levels below the repository root")
        .to_path_buf()
}

/// Every vendored file is either a version-pinned library or a hash-pinned data file.
#[test]
fn every_shipped_library_has_a_pinned_cdn_row() {
    use std::collections::BTreeSet;

    let dir = repo_root_for_tests()
        .join(common::LICENSES_PATH)
        .parent()
        .expect("LICENSES.md lives in the assets directory")
        .to_path_buf();

    let on_disk: BTreeSet<String> = std::fs::read_dir(&dir)
        .expect("assets directory")
        .map(|entry| entry.expect("assets directory entry"))
        .filter(|entry| entry.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "LICENSES.md" && !name.starts_with('.'))
        .collect();

    let mut tabled: BTreeSet<String> = common::PINNED_LIBRARIES
        .iter()
        .map(|lib| lib.file.to_string())
        .collect();

    use sha2::{Digest, Sha256};
    let geography = "ne_110m_land.geojson";
    let land = std::fs::read(dir.join(geography)).unwrap();
    let digest = format!("{:x}", Sha256::digest(&land));
    assert_eq!(
        digest,
        "9e0729ee253ca7d7a5c4ae9395fb1902264c5377c52e224d13dd85010e2835d9"
    );
    assert!(std::fs::read_to_string(dir.join("LICENSES.md"))
        .unwrap()
        .contains(&digest));
    let geometry: Value = serde_json::from_slice(&land).unwrap();
    assert_eq!(geometry["type"], "FeatureCollection");
    assert!(!geometry["features"].as_array().unwrap().is_empty());
    tabled.insert(geography.to_string());
    assert_eq!(
        on_disk, tabled,
        "PINNED_LIBRARIES and templates/assets/ have diverged. A vendored file \
         with no row is a library whose CDN pin nothing compares against, which \
         is how chart.js came to serve 4.5.1 against a vendored 4.5.0."
    );
}

/// For every library, the vendored bytes, the CDN pin, the attribution notice
/// and `LICENSES.md` must all name one release.
///
/// The vendored version is read back out of the bundle rather than written down
/// a second time, because a hand-written constant is exactly what drifts. An
/// inexact pin fails outright: a floating major cannot be compared to anything,
/// which is how the drift went unnoticed for so long.
#[test]
fn vendored_and_cdn_pins_are_the_same_version() {
    let licences = std::fs::read_to_string(repo_root_for_tests().join(common::LICENSES_PATH))
        .expect("LICENSES.md is read by every_vendored_asset_is_covered_by_the_licence_file");

    for lib in common::PINNED_LIBRARIES {
        let file = lib.file;
        let pinned = exact_version_pinned_in(lib.cdn_url).unwrap_or_else(|| {
            panic!(
                "the CDN pin for {file} must name an exact major.minor.patch so the \
                 vendored copy can be compared against it, found {}. A floating \
                 version silently changes what a figure loads, with no commit.",
                lib.cdn_url
            )
        });

        let declared = declared_versions(lib.vendored);
        if declared.is_empty() {
            assert!(
                NO_VERSION_IN_THE_BYTES.contains(&file),
                "{file} carries no version string, so its pin at {pinned} is \
                 unverifiable. Either the file was replaced with a build that \
                 dropped its banner, or it is a new asset that needs a line in \
                 NO_VERSION_IN_THE_BYTES saying so."
            );
        } else {
            assert!(
                declared.contains(&pinned),
                "the CDN pin for {file} names {pinned}, but the vendored bundle \
                 does not carry that version string. The versions it does carry \
                 are {declared:?}. Replace templates/assets/{file} with the {pinned} \
                 build, or move the pin to match the file."
            );
        }

        // The notice rides in every figure, so a stale version here is a licence
        // statement about bytes the figure does not contain.
        let named = format!("{} {pinned} ", lib.notice_name);
        assert!(
            common::ATTRIBUTION_COMMENT.contains(&named),
            "the attribution notice must say '{named}', the version {file} now \
             ships on both delivery paths: {}",
            common::ATTRIBUTION_COMMENT
        );

        let section = licences
            .split("\n## `")
            .find(|s| s.starts_with(&format!("{file}`")))
            .unwrap_or_else(|| panic!("{} has no {file} section", common::LICENSES_PATH));
        assert!(
            section.contains(&pinned),
            "the {file} entry in {} must record version {pinned}",
            common::LICENSES_PATH
        );
    }
}

#[test]
fn a_floating_cdn_pin_is_rejected() {
    // The shape the drift shipped in, kept as a negative control so the guard
    // above cannot quietly stop distinguishing the two.
    assert_eq!(
        exact_version_pinned_in("https://cdn.jsdelivr.net/npm/mermaid@11/dist/mermaid.min.js"),
        None
    );
    assert_eq!(
        exact_version_pinned_in("https://cdn.jsdelivr.net/npm/chart.js@4/dist/chart.umd.min.js"),
        None
    );
    assert_eq!(
        exact_version_pinned_in("https://cdn.jsdelivr.net/npm/d3@7.9.0/dist/d3.min.js").as_deref(),
        Some("7.9.0")
    );
    assert_eq!(
        exact_version_pinned_in("https://example.com/npm/d3@7.9.0/dist/d3.min.js"),
        None
    );
}

#[test]
fn the_attribution_notice_lands_in_the_head_and_never_twice() {
    let notice = common::ATTRIBUTION_COMMENT;

    let once = common::assemble(
        "<!DOCTYPE html><html><head>\n<title>t</title>\n</head><body></body></html>",
        &[],
        &[],
    );
    assert_eq!(once.matches(notice).count(), 1);
    assert!(once.contains(&format!("<head>\n{notice}")));

    // Re-assembling an assembled document must not stack notices.
    assert_eq!(common::assemble(&once, &[], &[]).matches(notice).count(), 1);

    // A template with no head still carries it.
    assert!(common::assemble("<p>x</p>", &[], &[]).starts_with(notice));

    // The combined report has its own template with no {{ASSETS}} slot, so it
    // would be the easy one to miss.
    let report = common::assemble(include_str!("templates/dashboard_template.html"), &[], &[]);
    assert_eq!(report.matches(notice).count(), 1);
}

#[tokio::test]
async fn a_generated_figure_carries_the_attribution_beside_the_libraries() {
    let html = render_standalone_figure(
        "render_network",
        json!({"data": {"nodes": [{"id": "A"}, {"id": "B"}], "links": [{"source": "A", "target": "B"}]}}),
    )
    .await
    .unwrap();

    let notice = common::ATTRIBUTION_COMMENT;
    assert_eq!(html.matches(notice).count(), 1);

    let head = html.find("<head>").expect("figure has a head");
    let at = html.find(notice).expect("figure carries the notice");
    let body = html.find("<body").expect("figure has a body");
    assert!(head < at && at < body, "the notice belongs in the head");

    // The figure really does inline the library the notice covers.
    assert!(html.contains("https://d3js.org v7.9.0"));
}

/// Missing offline assets cannot be repaired by regenerating the figure. The
/// figure runtime says so.
#[test]
fn the_figure_runtime_names_a_missing_library_plainly() {
    const SENTENCE: &str =
        "A local chart library is unavailable. Reopen the figure in an updated Biorouter app.";
    const GLOBAL: &str = "__biorouterUnavailableLibraries";
    let script = common::FIGURE_JS.as_str();
    assert!(
        script.contains(&format!("'{SENTENCE}'")),
        "the plain sentence"
    );
    assert!(
        script.contains("'library-unavailable'"),
        "the reason the panel skips"
    );
    assert!(
        script.contains(&format!("window.{GLOBAL}")),
        "reads the desktop's record"
    );

    let desktop = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../ui/desktop/src/utils/artifactCdnAssets.ts");
    let desktop = std::fs::read_to_string(&desktop)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", desktop.display()));
    assert!(
        desktop.contains(&format!("UNAVAILABLE_LIBRARIES_GLOBAL = '{GLOBAL}'")),
        "the desktop records missing libraries under the name the figure reads"
    );

    // Red is rare: a figure that cannot draw is a failure, not a danger.
    for red in [
        "#9b2c2c", "#f3c2c2", "#fff5f5", "#5b2a2a", "#2a1f22", "#f3b0b0",
    ] {
        assert!(!script.contains(red), "the error card still paints {red}");
    }
}

/// Every template takes every colour, size and font from the figure style, so a
/// theme or a fix there reaches all of them.
#[test]
fn templates_take_their_look_from_the_figure_style() {
    // Mermaid is styled by its own `themeCSS`, which needs the family by name.
    const MERMAID_FONT: &str = "font-family: ${L.font}";
    let hex = regex::Regex::new(r"#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\b").unwrap();
    let check = |name: &str, source: &str| {
        let source = source.replace(MERMAID_FONT, "");
        if let Some(colour) = hex.find(&source) {
            panic!("{name} writes the colour {}", colour.as_str());
        }
        for own in [
            "font-family",
            "fontFamily: '",
            "-apple-system",
            "box-shadow",
            "gradient",
        ] {
            assert!(!source.contains(own), "{name} writes its own {own}");
        }
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/autovisualiser/templates");
    let mut checked = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with("_template.html") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(
            source.contains("{{FIGURE}}"),
            "{name} has a runtime of its own"
        );
        check(&name, &source);
        checked.push(name);
    }
    assert_eq!(checked.len(), 28, "{checked:?}");
    for name in ["custom_template.html", "timeline_template.html"] {
        assert!(checked.iter().any(|checked| checked == name), "{name}");
    }
    let map = include_str!("templates/_map.js");
    if !map.contains("BioRouterViz.dark") {
        check("_map.js", map);
    }
}

// ── Kind `plot` (generic-plot.md): what Rust refuses before anything runs, and how a dry run's answer is used ──

/// A dry run that answers from the mark fixtures of `01` and `02`, as the worker would, and with one point for
/// any other plot. This crate links no JavaScript engine; `crates/biorouter/tests/plot_cases.rs` runs the real one.
fn fixture_runner() -> std::sync::Arc<plot_runner::Runner> {
    let fixed: Vec<(String, Value)> = [
        include_str!("../../tests/fixtures/figure-marks/plot-marks-01.json"),
        include_str!("../../tests/fixtures/figure-marks/plot-marks-02.json"),
    ]
    .iter()
    .map(|text| {
        let marks: Value = serde_json::from_str(text).unwrap();
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("figure/plot-cases.json")).unwrap();
        let case = cases.iter().find(|case| case["name"] == marks["case"]).unwrap();
        let answer = json!({
            "drawn": true, "receipt": case["receipt"], "main": marks["main"], "marks": marks["marks"],
        });
        (case["data"]["title"].as_str().unwrap().to_owned(), answer)
    })
    .collect();
    std::sync::Arc::new(move |data: &str| {
        let data: Value = serde_json::from_str(data).unwrap();
        let answer = fixed
            .iter()
            .find(|(title, _)| data["title"] == title.as_str())
            .map(|(_, answer)| answer.clone())
            .unwrap_or_else(|| json!({"drawn": true, "receipt": "Drawn: 1 point.", "main": "point", "marks": {"point": []}}));
        Some(Ok(answer.to_string()))
    })
}

fn plot_call(data: Value) -> RenderFigureParams {
    serde_json::from_value(json!({"kind": "plot", "data": data})).unwrap()
}

async fn plot_refusal(data: Value) -> String {
    let refused = AutoVisualiserRouter::new()
        .render_figure(Parameters(plot_call(data)))
        .await
        .expect_err("refused");
    assert_eq!(refused.code, ErrorCode::INVALID_PARAMS);
    refused.message.to_string()
}

fn a_plot() -> Value {
    json!({"title": "Viability falls with dose", "table": "dose,viability\n1,0.9\n10,0.4",
           "script": "plot({x: 'dose', y: 'viability'}).points()"})
}

fn a_plot_with(field: &str, value: Value) -> Value {
    let mut data = a_plot();
    match value {
        Value::Null => {
            data.as_object_mut().unwrap().remove(field);
        }
        value => data[field] = value,
    }
    data
}

/// Section 8, sentence by sentence.
#[tokio::test]
async fn a_plot_is_refused_in_plain_words_before_anything_runs() {
    let script = |kib: usize| format!("plot().points()\n{}", "/".repeat(kib * 1024 - 16));
    let controls = |n: usize| -> Value {
        (0..n)
            .map(|i| json!({"name": format!("c{i}"), "type": "toggle"}))
            .collect()
    };
    for (data, said) in [
        (a_plot_with("title", json!("  ")), "`title` is empty. Say what the figure shows."),
        (a_plot_with("title", json!("t".repeat(161))), "`title` has 161 characters; the limit is 160. Shorten it."),
        (a_plot_with("caption", json!("c".repeat(601))), "`caption` has 601 characters; the limit is 600. Shorten it."),
        (
            a_plot_with("script", json!(script(40))),
            "`script` is 40 KiB; the limit is 32 KiB. Shorten it or move data into `table`.",
        ),
        (
            a_plot_with("table", json!("a".repeat(300 * 1024))),
            "`table` is 301 KiB; the limit is 256 KiB. Summarize the data or leave out the columns the figure does not use.",
        ),
        (a_plot_with("layers", json!([{"mark": "points"}])), "Give script or layers, not both."),
        (a_plot_with("script", Value::Null), "Give a script, as plot({x, y}).points(), or layers."),
        (a_plot_with("controls", controls(5)), "controls: at most 4 fit under a figure, not 5."),
        (
            a_plot_with("controls", json!("dose")),
            "`controls` is a list of controls, or an object of them keyed by name.",
        ),
        (
            a_plot_with("script", json!("const rows = fetch('https://x.test/a.csv');\nplot().points()")),
            "A figure runs offline: remove fetch( and put the data in table.",
        ),
        (
            a_plot_with("script", json!("import { a } from \"https://x.test/kit.js\";\nplot().points()")),
            "A figure runs offline: remove import and put the data in table.",
        ),
        (a_plot_with("table", json!({"from": "fig-x"})), "No figure fig-x in this chat; send its data as `table`."),
        (
            a_plot_with("table", json!({"mice": {"from": "fig-x"}, "doses": [{"dose": 1}]})),
            "No figure fig-x in this chat; send its data as `table`.",
        ),
    ] {
        assert_eq!(plot_refusal(data).await, said);
    }
    let layers: Vec<Value> = (0..65).map(|_| json!({"mark": "points"})).collect();
    let mut data = a_plot_with("script", Value::Null);
    data["layers"] = json!(layers);
    assert_eq!(
        plot_refusal(data).await,
        "`layers` has 65; the limit is 64. Draw it with a script."
    );
    // At the limits, each is drawn: a 4 control plot, and a script of exactly 32 KiB.
    for data in [
        a_plot_with("controls", controls(4)),
        a_plot_with("script", json!(script(32))),
    ] {
        let drawn = AutoVisualiserRouter::new()
            .render_figure(Parameters(plot_call(data)))
            .await;
        assert!(drawn.is_ok(), "{drawn:?}");
    }
}

/// The largest plot a call may send is kept whole, so a look can change it by its id (section 8).
#[tokio::test]
async fn the_largest_plot_is_kept_with_its_look() {
    // A CSV table of exactly 256 KiB as JSON: quotes, and each newline written as two characters.
    let mut table = String::from("dose,viability\n");
    // Its length as JSON: two quotes, and one more character for each newline.
    let mut as_json = 2 + table.len() + 1;
    for i in 0.. {
        let row = format!("{},{}\n", i % 97, i % 89);
        if as_json + row.len() + 1 > 256 * 1024 - 8 {
            break;
        }
        as_json += row.len() + 1;
        table.push_str(&row);
    }
    table.push_str(&"9".repeat(256 * 1024 - as_json));
    assert_eq!(json!(table).to_string().len(), 256 * 1024);
    let mut script = String::from("plot({x: 'dose', y: 'viability'}).points()\n// ");
    script.push_str(&"x".repeat(32 * 1024 - script.len()));
    // A look as large as a look may be (8 KiB), with every rule it may have.
    let rule = |i: usize, names: usize| json!({"marks": {"names": (0..names).map(|n| format!("sample {i}-{n}")).collect::<Vec<_>>()}, "color": "navy"});
    let mut names = 1;
    let look = loop {
        let look = json!({"text": "larger", "rules": (0..24).map(|i| rule(i, names + 1)).collect::<Vec<_>>()});
        if look.to_string().len() > 8 * 1024 - 64 {
            break json!({"text": "larger", "rules": (0..24).map(|i| rule(i, names)).collect::<Vec<_>>()});
        }
        names += 1;
    };
    assert!(
        look.to_string().len() > 7 * 1024,
        "{}",
        look.to_string().len()
    );
    let data = json!({"title": "Viability falls with dose", "table": table, "script": script});
    let params =
        serde_json::from_value(json!({"kind": "plot", "data": data, "look": look})).unwrap();
    let drawn = AutoVisualiserRouter::new()
        .render_figure(Parameters(params))
        .await
        .unwrap();
    let said = receipt(&drawn);
    assert!(
        !said.contains("look was over") && !said.contains("look is over"),
        "{said}"
    );
    let kept = kept(&drawn);
    assert_eq!(
        kept["data"]["table"].as_str().map(str::len),
        Some(table.len())
    );
    assert_eq!(
        kept["data"]["script"].as_str().map(str::len),
        Some(32 * 1024)
    );
    assert_eq!(kept["look"]["rules"].as_array().map(Vec::len), Some(24));
}

/// What a dry run answers decides the result: refused with its sentence, drawn with its receipt, or drawn
/// unchecked when there is no worker.
#[tokio::test]
async fn a_plot_says_what_its_dry_run_drew() {
    let answer = |text: &'static str| -> std::sync::Arc<plot_runner::Runner> {
        std::sync::Arc::new(move |_: &str| Some(Ok(text.to_owned())))
    };
    let draw = |runner: Option<std::sync::Arc<plot_runner::Runner>>| async move {
        plot_runner::scoped(
            runner,
            AutoVisualiserRouter::new().render_figure(Parameters(plot_call(a_plot()))),
        )
        .await
    };
    let drawn = draw(Some(answer(
        r#"{"drawn": true, "receipt": "Drawn: 2 points.", "main": "point", "marks": {"point": []}}"#,
    )))
    .await
    .unwrap();
    assert!(
        receipt(&drawn).contains("Drawn: 2 points."),
        "{}",
        receipt(&drawn)
    );
    let html = decode_html(&drawn);
    assert!(
        html.contains("\"seen\":{\"main\":\"point\""),
        "the page gets what was drawn"
    );
    assert!(html.contains("plotPage(document.getElementById('figure'), DATA)"));

    let refused = draw(Some(answer(
        r#"{"drawn": false, "receipt": "This figure could not be drawn. points: no column \"dos\" for x."}"#,
    )))
    .await
    .unwrap_err();
    assert_eq!(
        refused.message,
        "This figure could not be drawn. points: no column \"dos\" for x. \
         `describe_figure` with kind `plot` gives its words."
    );
    let nothing = draw(Some(answer(
        r#"{"drawn": false, "receipt": "Nothing was drawn. A plot has no layer."}"#,
    )))
    .await
    .unwrap_err();
    assert_eq!(
        nothing.message,
        "Nothing was drawn. A plot has no layer. `describe_figure` with kind `plot` gives its words."
    );
    // A receipt that already says where the words are says it once.
    let once = draw(Some(answer(
        r#"{"drawn": false, "receipt": "Nothing was drawn. `describe_figure` with kind `plot` gives its words."}"#,
    )))
    .await
    .unwrap_err();
    assert_eq!(
        once.message
            .matches("`describe_figure` with kind `plot`")
            .count(),
        1,
        "{}",
        once.message
    );
    let stopped: std::sync::Arc<plot_runner::Runner> = std::sync::Arc::new(|_: &str| {
        Some(Err(
            "The script ran for 15 s and did not finish; nothing was drawn.".to_owned(),
        ))
    });
    let refused = draw(Some(stopped)).await.unwrap_err();
    assert_eq!(
        refused.message,
        "The script ran for 15 s and did not finish; nothing was drawn."
    );
    // An answer that is not the worker's is said to have stopped, never shown as it came.
    let refused = draw(Some(answer("</script><script>bad()</script>")))
        .await
        .unwrap_err();
    assert_eq!(refused.message, plot_runner::STOPPED);

    // No runner, or one that could not start: drawn, and the page says what it drew.
    let gone: std::sync::Arc<plot_runner::Runner> = std::sync::Arc::new(|_: &str| None);
    for runner in [None, Some(gone)] {
        let drawn = draw(runner).await.unwrap();
        assert!(
            receipt(&drawn).contains("The page says what was drawn."),
            "{}",
            receipt(&drawn)
        );
        assert!(!decode_html(&drawn).contains("\"seen\":"));
    }
}

/// What a look is judged against comes from the dry run alone. A call that sends its own `seen` has it left out:
/// with no worker the look is the page's to apply, and the worker is not handed it either.
#[tokio::test]
async fn a_plot_keeps_no_seen_of_its_own() {
    let made_up = json!({"main": "bar", "marks": {"bar": [
        {"name": "Invented", "group": null, "rank": 1, "v": {"value": 9}}
    ]}});
    let call = || -> RenderFigureParams {
        serde_json::from_value(
            json!({"kind": "plot", "data": a_plot_with("seen", made_up.clone()),
            "look": {"only": {"top": 1}}}),
        )
        .unwrap()
    };
    let gone: std::sync::Arc<plot_runner::Runner> = std::sync::Arc::new(|_: &str| None);
    for runner in [None, Some(gone)] {
        let drawn = plot_runner::scoped(
            runner,
            AutoVisualiserRouter::new().render_figure(Parameters(call())),
        )
        .await
        .unwrap();
        let html = decode_html(&drawn);
        assert!(
            !html.contains("Invented") && !html.contains("\"seen\":"),
            "{html}"
        );
        let text = all_text(&drawn);
        assert!(!text.contains("Invented"), "{text}");
    }
    // A worker that answers is handed the call without it, and the page gets the worker's own.
    let handed = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let kept = handed.clone();
    let answers: std::sync::Arc<plot_runner::Runner> = std::sync::Arc::new(move |data: &str| {
        *kept.lock().unwrap() = data.to_owned();
        Some(Ok(
            r#"{"drawn": true, "receipt": "Drawn: 2 points.", "main": "point", "marks": {"point": []}}"#.to_owned(),
        ))
    });
    let drawn = plot_runner::scoped(
        Some(answers),
        AutoVisualiserRouter::new().render_figure(Parameters(call())),
    )
    .await
    .unwrap();
    assert!(!handed.lock().unwrap().contains("Invented"));
    let html = decode_html(&drawn);
    assert!(!html.contains("Invented") && html.contains("\"seen\":{\"main\":\"point\""));
}

/// The page carries the kit once, in its plain form, and only the call's data.
#[tokio::test]
async fn a_plot_page_runs_the_kit_on_its_own_data() {
    let data = a_plot_with(
        "caption",
        json!("</script><script>bad()</script>{{PLOT_DATA}}"),
    );
    let drawn = AutoVisualiserRouter::new()
        .render_figure(Parameters(plot_call(data)))
        .await
        .unwrap();
    let html = decode_html(&drawn);
    assert!(!html.contains("<script>bad()"));
    assert!(!html.contains("export const"), "a page runs no modules");
    assert_eq!(html.matches("const plotKit").count(), 1);
    assert_eq!(html.matches("const plotPage").count(), 1);
    assert!(html.find("const plotKit").unwrap() < html.find("plotPage(document").unwrap());
    let summary = all_text(&drawn);
    assert!(
        summary.contains("Table: 2 rows (dose, viability)."),
        "{summary}"
    );
}

/// A plot whose data came as JSON in a string is drawn, and its text says what its table holds as it does for
/// the same data as an object.
#[tokio::test]
async fn a_plot_sent_as_text_names_its_table() {
    let drawn = AutoVisualiserRouter::new()
        .render_figure(Parameters(plot_call(json!(a_plot().to_string()))))
        .await
        .unwrap();
    let summary = all_text(&drawn);
    assert!(
        summary.contains("Table: 2 rows (dose, viability)."),
        "{summary}"
    );
}

/// What a model is told when it sends `data` as JSON in a string that does not parse: one sentence, saying where.
/// Models stringify nested arguments, and some drop the last brace when they do.
#[tokio::test]
async fn data_sent_as_broken_text_is_told_where_it_breaks() {
    // The text with its last `n` characters dropped.
    let cut = |text: String, n: usize| -> String {
        let mut text = text;
        for _ in 0..n {
            text.pop();
        }
        text
    };
    let text = cut(a_plot().to_string(), 1);
    let chart = json!({"type": "bar", "labels": ["a"], "datasets": [{"label": "v", "data": [1]}]})
        .to_string();
    for (kind, data, said) in [
        ("plot", json!(text), "it ends before its last }"),
        (
            "chart",
            json!(cut(chart.clone(), 1)),
            "it ends before its last }",
        ),
        (
            "chart",
            json!(cut(chart.clone(), 4)),
            "it ends before its last ]}]}",
        ),
        (
            "chart",
            json!(r#"{"type": "bar", "labels": ["a"#),
            "it ends inside a quoted string",
        ),
        (
            "chart",
            json!(r#"{"type": "bar" "labels": ["a"]}"#),
            "line 1, column 16",
        ),
        (
            "chart",
            json!("{\"type\": \"bar\",\n\"labels\": [a]}"),
            "line 2, column 12",
        ),
    ] {
        let params: RenderFigureParams =
            serde_json::from_value(json!({"kind": kind, "data": data})).unwrap();
        let refused = AutoVisualiserRouter::new()
            .render_figure(Parameters(params))
            .await
            .expect_err("refused");
        assert_eq!(refused.code, ErrorCode::INVALID_PARAMS);
        assert_eq!(
            refused.message,
            format!("`data` is a JSON string that does not parse ({said}); send the object itself, not a string."),
            "{kind}: {data}"
        );
    }
    // In a report the panel says the same, and the other panels are drawn.
    let report = json!({"title": "R", "panels": [
        {"title": "Broken", "figure": {"tool": "render_figure", "params": {"kind": "plot", "data": text}}},
        {"title": "Whole", "figure": {"tool": "render_figure", "params": {"kind": "chart", "data": chart}}},
    ]});
    let drawn = AutoVisualiserRouter::new()
        .render_dashboard(Parameters(serde_json::from_value(report).unwrap()))
        .await
        .unwrap();
    let said = all_text(&drawn);
    assert!(
        said.contains(
            "Figure 1 (Broken): `data` is a JSON string that does not parse (it ends before its last }); send the \
             object itself, not a string."
        ),
        "{said}"
    );
    // A report's own parts sent as broken text are named too.
    for (report, said) in [
        (json!({"title": "R", "panels": "[{\"figure\": {}}"}), "`panels` is a JSON string that does not parse (it ends before its last ]); send the list itself, not a string."),
        (json!({"data": "{\"title\": \"R\""}), "`data` is a JSON string that does not parse (it ends before its last }); send the object itself, not a string."),
    ] {
        let refused = serde_json::from_value::<RenderDashboardParams>(report.clone()).err();
        assert!(
            refused.as_ref().is_some_and(|e| e.to_string() == said),
            "{report}: {refused:?}"
        );
    }
}

/// Data sent as JSON in a string that does parse is the object at every step: its text names its table, as it does
/// for the object, and the chat keeps the object, so a later look can draw it again.
#[tokio::test]
async fn data_sent_as_text_is_read_as_the_object() {
    let data = json!({
        "title": "Weight by genotype",
        "table": [{"genotype": "WT", "weight": 1}, {"genotype": "KO", "weight": 2},
                  {"genotype": "WT", "weight": 3}, {"genotype": "KO", "weight": 4}],
        "script": "plot({x: 'genotype', y: 'weight'}).points()",
    });
    let four: std::sync::Arc<plot_runner::Runner> = std::sync::Arc::new(|_| {
        Some(Ok(json!({"drawn": true, "receipt": "Drawn: 4 points.", "main": "point", "marks": {"point": []}}).to_string()))
    });
    // What the figure is said to hold, after the line naming its id.
    let holds = |result: &CallToolResult| {
        let text = all_text(result);
        text.split_once("confirm it.")
            .map_or(text.clone(), |(_, rest)| rest.to_owned())
    };
    let mut said = Vec::new();
    for sent in [data.clone(), json!(data.to_string())] {
        let drawn = plot_runner::scoped(
            Some(four.clone()),
            AutoVisualiserRouter::new().render_figure(Parameters(plot_call(sent))),
        )
        .await
        .unwrap();
        assert_eq!(kept(&drawn)["data"], data);
        said.push(holds(&drawn));
    }
    assert!(
        said[1].contains("Plot: 4 points. Table: 4 rows (genotype, weight)."),
        "{}",
        said[1]
    );
    assert_eq!(said[0], said[1]);
    // Every kind: a chart sent as text says what the same chart as an object says.
    let chart = json!({"type": "bar", "title": "Counts", "labels": ["a", "b"], "datasets": [{"label": "n", "data": [1, 2]}]});
    let mut said = Vec::new();
    for sent in [chart.clone(), json!(chart.to_string())] {
        let params: RenderFigureParams =
            serde_json::from_value(json!({"kind": "chart", "data": sent})).unwrap();
        let drawn = AutoVisualiserRouter::new()
            .render_figure(Parameters(params))
            .await
            .unwrap();
        assert_eq!(kept(&drawn)["data"], chart);
        said.push(holds(&drawn));
    }
    assert_eq!(said[0], said[1]);
}

/// The parts beside the table and the script have size limits too, so a layer, a control or a field beside them
/// cannot carry what belongs in the table (section 8).
#[tokio::test]
async fn a_plot_is_refused_when_its_other_parts_are_too_large() {
    let layers = |kib: usize| {
        let mut data = a_plot_with("script", Value::Null);
        data["layers"] = json!([{"mark": "points", "note": "n".repeat(kib * 1024)}]);
        data
    };
    let controls = |kib: usize| {
        a_plot_with(
            "controls",
            json!([{"name": "dose", "type": "select", "options": ["o".repeat(kib * 1024)]}]),
        )
    };
    let other = |fields: &[(&str, usize)]| {
        let mut data = a_plot();
        for (name, kib) in fields {
            data[*name] = json!("v".repeat(kib * 1024));
        }
        data
    };
    for (data, said) in [
        (layers(40), "`layers` is 41 KiB as JSON; the limit is 32 KiB. Move data into `table`."),
        (controls(20), "`controls` is 21 KiB as JSON; the limit is 16 KiB. Give fewer options or values."),
        (other(&[("x", 20)]), "`x` is 21 KiB as JSON; the limit is 16 KiB. Move data into `table`."),
        (
            other(&[("x", 6), ("colors", 12)]),
            "`colors` and `x` are 19 KiB as JSON together; the limit is 16 KiB. Move data into `table`.",
        ),
        (
            other(&[("a", 4), ("b", 4), ("c", 4), ("d", 4), ("e", 4)]),
            "`a` and 4 other fields are 21 KiB as JSON together; the limit is 16 KiB. Move data into `table`.",
        ),
        (
            other(&[("<b>bold</b>", 20)]),
            "A field beside the table is 21 KiB as JSON; the limit is 16 KiB. Move data into `table`.",
        ),
    ] {
        assert_eq!(plot_refusal(data).await, said);
    }
    // Just under each limit, each is drawn.
    for data in [layers(31), controls(15), other(&[("x", 15)])] {
        let drawn = AutoVisualiserRouter::new()
            .render_figure(Parameters(plot_call(data)))
            .await;
        assert!(drawn.is_ok(), "{drawn:?}");
    }
}

include!("tests_extra.rs");
include!("tests_dashboard.rs");
include!("tests_distributions.rs");
include!("tests_cartesian.rs");
include!("tests_look.rs");
