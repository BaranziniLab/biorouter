use super::*;

#[test]
fn vega_lite_entry_schemas_keep_kind_compact() {
    for schema in [
        serde_json::to_value(rmcp::schemars::schema_for!(RenderFigureParams)).unwrap(),
        serde_json::to_value(rmcp::schemars::schema_for!(DescribeFigureParams)).unwrap(),
    ] {
        let kind = &schema["properties"]["kind"];
        assert_eq!(kind["type"], "string", "{kind}");
        assert!(!kind.to_string().contains("kaplan_meier"), "{kind}");
    }
}

#[tokio::test]
async fn describe_vega_lite_returns_one_inline_example() {
    let params = serde_json::from_value(json!({"kind": "vega-lite"})).unwrap();
    let result = A2uiRouter::new()
        .describe_figure(Parameters(params))
        .await
        .unwrap();
    let description: Value =
        serde_json::from_str(&result.content[0].as_text().unwrap().text).unwrap();
    assert_eq!(description["kind"], "vega-lite");
    assert!(description["example"]["data"]["data"]["values"].is_array());
    assert!(description["compact"]["data"]["rows"].is_array());
    assert!(!description.to_string().contains("kaplan_meier"));
}

#[tokio::test]
async fn a_vega_lite_revision_rejects_an_unknown_id_before_rendering() {
    let params = serde_json::from_value(json!({
        "id": "never-drawn",
        "kind": "vega-lite",
        "data": {"data": {"values": [{"a": 1}]}, "mark": "point"}
    }))
    .unwrap();
    let error = A2uiRouter::new()
        .render_figure(Parameters(params))
        .await
        .unwrap_err();
    assert!(error.message.contains("No figure never-drawn"), "{error}");
}

#[test]
fn a_malformed_revision_id_is_not_treated_as_initial_creation() {
    let result = serde_json::from_value::<RenderFigureParams>(json!({
        "id": {"wrong": "type"}, "kind": "vega-lite", "data": {"mark": "point"}
    }));
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("existing Vega-Lite figure"));
}

#[tokio::test]
async fn vega_lite_explains_how_to_change_appearance() {
    let params = serde_json::from_value(json!({
        "id": "earlier",
        "kind": "vega-lite",
        "look": {"text": "larger"},
        "stored": {"kind": "vega-lite", "data": {"mark": "point"}}
    }))
    .unwrap();
    let error = A2uiRouter::new()
        .render_figure(Parameters(params))
        .await
        .unwrap_err();
    assert!(error.message.contains("specification"), "{error}");
}

#[tokio::test]
async fn vega_lite_replaces_the_same_artifact_and_keeps_updated_source() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use image::ImageEncoder;
    use rmcp::model::{RawContent, ResourceContents};
    use std::sync::Arc;

    fn artifact(result: &CallToolResult) -> &Value {
        assert_ne!(result.is_error, Some(true), "{result:?}");
        let RawContent::Resource(resource) = &result.content[0].raw else {
            panic!("expected a figure resource");
        };
        let ResourceContents::BlobResourceContents { meta, .. } = &resource.resource else {
            panic!("expected a figure blob");
        };
        &meta.as_ref().unwrap().0[crate::a2ui::tools::ARTIFACT_META]
    }

    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&[120, 60, 40], 1, 1, image::ColorType::Rgb8)
        .unwrap();
    let preview = STANDARD.encode(bytes);
    let runner: Arc<plot_runner::Runner> = Arc::new(move |_| {
        Some(Ok(
            json!({"drawn": true, "receipt": "drawn", "preview_png": preview}).to_string(),
        ))
    });
    let router = A2uiRouter::new();
    let call = |args| router.render_figure(Parameters(serde_json::from_value(args).unwrap()));
    plot_runner::scoped_vega(Some(runner), async {
        let mut spec = json!({
            "title": "First version",
            "data": {"values": [{"group": "A", "value": 4}]},
            "mark": "bar",
            "encoding": {"x": {"field": "group", "type": "nominal"}, "y": {"field": "value", "type": "quantitative"}}
        });
        let first = call(json!({"kind": "vega-lite", "data": spec})).await.unwrap();
        let original = artifact(&first);
        let id = &original["id"];
        assert!(id.is_string());
        assert_eq!(original["source"]["data"], spec);

        spec["title"] = json!("Revised title");
        spec["data"]["values"][0]["value"] = json!(9);
        let revised = call(json!({
            "id": id.as_str().unwrap().to_ascii_uppercase(),
            "data": spec,
            "stored": original["source"]
        }))
            .await
            .unwrap();
        assert_eq!(artifact(&revised)["id"], *id);
        assert_eq!(artifact(&revised)["title"], "Revised title");
        assert_eq!(artifact(&revised)["source"]["data"], spec);
        assert_eq!(revised.structured_content.unwrap()["id"], *id);

        let mut chart = json!({
            "fields": ["group", "value"], "rows": [["A", 4], ["B", 6]],
            "layers": [{"mark":"bar", "x":"group", "y":"value"}]
        });
        let drawn = call(json!({"kind":"vega-lite", "data":chart})).await.unwrap();
        let prior = artifact(&drawn);
        assert_eq!(prior["source"]["data"], chart);
        let changes = json!({"reuse":true, "title":"Measurements", "height":350});
        let update = call(json!({
            "id":prior["id"], "data":changes, "stored":prior["source"]
        })).await.unwrap();
        chart["height"] = json!(350);
        chart["title"] = json!("Measurements");
        assert_eq!(artifact(&update)["source"]["data"], chart);
        assert_eq!(artifact(&update)["id"], prior["id"]);
        for bad in [
            json!({"id":prior["id"], "stored":prior["source"], "data":{"reuse":true}}),
            json!({"kind":"vega-lite","data":changes}),
            json!({"id":id,"stored":original["source"],"data":changes}),
            json!({"id":id,"stored":{"kind":"vega-lite"},"data":changes}),
            json!({"id":prior["id"],"stored":prior["source"],"data":{"reuse":true,"rows":[["A",99]]}}),
            json!({"id":prior["id"],"stored":prior["source"],"data":{"reuse":true,"fields":["x","y"]}}),
            json!({"id":prior["id"],"stored":prior["source"],"data":{"reuse":true,"url":"blocked"}}),
        ] {
            assert!(call(bad).await.is_err());
        }
    })
    .await;
}

#[test]
fn a_table_edit_cannot_be_silently_mistaken_for_a_redraw() {
    let misplaced = json!({"id":"fig-a", "reuse":true, "width":700});
    assert!(serde_json::from_value::<RenderFigureParams>(misplaced).is_err());
}
