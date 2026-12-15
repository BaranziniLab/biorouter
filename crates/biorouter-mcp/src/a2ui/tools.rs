//! MCP transport for the embedded science catalog and the built-in figure renderers.

use super::{children, parse_messages, summarize, validate, CATALOG, CATALOG_ID, MIME};
use crate::autovisualiser::look;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, Content, ErrorData, Implementation, RawContent, ResourceContents, Role,
        ServerCapabilities, ServerInfo,
    },
    tool, tool_handler, tool_router, ServerHandler,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

/// Where a figure's HTML resource says which figure it is:
/// `{"id": "fig-7k2m9q", "kind": "boxplot", "title": "Expression by stage"}`.
pub const ARTIFACT_META: &str = "biorouter/artifact";

#[derive(Clone)]
pub struct A2uiRouter {
    pub(crate) tool_router: ToolRouter<Self>,
    pub(crate) figure_router: ToolRouter<Self>,
    pub(crate) instructions: String,
}

impl Default for A2uiRouter {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for A2uiRouter {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            server_info: Implementation {
                name: "biorouter-a2ui".to_string(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
                title: Some("Biorouter A2UI".to_string()),
                icons: None,
                website_url: None,
            },
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            instructions: Some(self.instructions.clone()),
            ..Default::default()
        }
    }
}

#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PresentSurfaceParams {
    /// A2UI Express source without sentinel tags. Begin with root = Component(...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub express: Option<String>,
    /// Alternative ordered A2UI 1.0 message objects. Begin with createSurface using
    /// catalogId "biorouter:science:v1" and a root component with id "root".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub messages: Option<Vec<Map<String, Value>>>,
}

#[derive(Debug, Serialize, Deserialize, rmcp::schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DescribeCatalogParams {
    /// Exact component name, such as LineChart. Omit for the list and a worked example.
    pub component: Option<String>,
}

#[tool_router(router = surface_router, vis = "pub(crate)")]
impl A2uiRouter {
    #[tool(
        name = "present_surface",
        description = "Present an A2UI 1.0 view with express (raw A2UI Express source, no tags). Alternatively pass messages. Supply exactly one. Use describe_catalog for schemas. Interactions can prepare drafts for review."
    )]
    pub async fn present_surface(
        &self,
        Parameters(params): Parameters<PresentSurfaceParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let messages = match (params.express, params.messages) {
            (Some(source), None) => {
                super::compile_express(&source).map_err(|e| ErrorData::invalid_params(e, None))?
            }
            (None, Some(messages)) => messages.into_iter().map(Value::Object).collect(),
            _ => {
                return Err(ErrorData::invalid_params(
                    "Supply exactly one of express or messages.",
                    None,
                ))
            }
        };
        let text = serde_json::to_string(&messages)
            .map_err(|_| ErrorData::invalid_params("Invalid A2UI messages.", None))?;
        let messages = parse_messages(&text).map_err(|e| ErrorData::invalid_params(e, None))?;
        let looks = look_line(&messages);
        let mut summary = summarize(&messages);
        if !looks.is_empty() {
            summary.push_str(&format!("\n{looks}"));
        }
        Ok(CallToolResult::success(vec![
            resource(Uuid::new_v4(), text),
            Content::text(summary),
        ]))
    }

    #[tool(
        name = "describe_catalog",
        description = "List local A2UI components and a present_surface example, or supply one component name for its exact schema."
    )]
    pub async fn describe_catalog(
        &self,
        Parameters(params): Parameters<DescribeCatalogParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut answer = json!({
            "catalogId": CATALOG_ID,
            "protocolVersion": "1.0",
            "instructions": CATALOG["instructions"],
        });
        if let Some(name) = params.component {
            let mut schema = CATALOG["components"].get(&name).cloned().ok_or_else(|| {
                ErrorData::invalid_params("Unknown component. Call describe_catalog with no arguments to list components.", None)
            })?;
            let mut definitions = Map::new();
            collect_definitions(&schema, &mut definitions);
            schema["$defs"] = Value::Object(definitions);
            answer["component"] = json!(name);
            answer["schema"] = schema;
        } else {
            let components = CATALOG["components"]
                .as_object()
                .expect("catalog components");
            answer["a2uiAgentCapabilities"] = super::agent_capabilities();
            answer["components"] = json!(components.keys().collect::<Vec<_>>());
            answer["example"] = json!({
                "express": r#"root = LineChart(title="Example counts", points=[{x: 1, y: 3}, {x: 2, y: 5}])"#
            });
        }
        Ok(CallToolResult::success(vec![
            Content::json(answer)?.with_audience(vec![Role::Assistant])
        ]))
    }
}

/// One line on what the view's looks could not do, or empty. The components are read in the order they are
/// shown, with the values they are bound to.
fn look_line(messages: &[Value]) -> String {
    let mut looks = Vec::new();
    for surface in super::fold(messages).unwrap_or_default() {
        let mut pending = vec!["root"];
        while let Some(id) = pending.pop() {
            let Some(component) = surface.components.get(id) else {
                continue;
            };
            if let (Some(look), Some(kind)) =
                (component.get("look"), component["component"].as_str())
            {
                looks.push((
                    id.to_owned(),
                    look::check(Some(look), None, kind, component),
                ));
            }
            let children: Vec<&str> = children(component).collect();
            pending.extend(children.into_iter().rev());
        }
    }
    look::say_each(&looks)
}

// A single component schema must resolve all its local references without
// sending the entire catalog or following an address supplied by the caller.
fn collect_definitions(schema: &Value, definitions: &mut Map<String, Value>) {
    match schema {
        Value::Object(fields) => {
            if let Some(name) = schema["$ref"]
                .as_str()
                .and_then(|s| s.strip_prefix("#/$defs/"))
            {
                if !definitions.contains_key(name) {
                    let definition = &CATALOG["$defs"][name];
                    definitions.insert(name.to_string(), definition.clone());
                    collect_definitions(definition, definitions);
                }
            }
            for value in fields.values() {
                collect_definitions(value, definitions);
            }
        }
        Value::Array(list) => {
            for value in list {
                collect_definitions(value, definitions);
            }
        }
        _ => {}
    }
}

fn resource(id: Uuid, text: String) -> Content {
    Content::resource(ResourceContents::TextResourceContents {
        uri: format!("ui://biorouter/a2ui/{id}"),
        mime_type: Some(MIME.to_owned()),
        text,
        meta: None,
    })
    .with_audience(vec![Role::User])
    .with_priority(0.0)
}

/// Whether a surface accepts this text: no markup and no control characters.
pub(crate) fn is_plain_text(text: &str) -> bool {
    validate::safe_json(&json!(text), 0, false).is_ok()
}

/// The figure slot is supplied by the host. It is never a field of a component.
/// Preserve the original HTML, assistant receipt, dashboard metadata and order.
///
/// `figure` is the id a later call replaces the figure by. The client reads it,
/// with the kind and title, from the HTML resource's `_meta`. `source` is kept
/// there too: what the figure was drawn from, so that a later call with the id
/// and a look alone can draw it again. `look` is the line on what a look could
/// not do; it is in the assistant's receipt and goes to structured clients here.
pub(crate) fn attach_figure(
    mut result: CallToolResult,
    kind: &str,
    title: Option<&str>,
    summary: String,
    figure: &str,
    look: &str,
    source: Option<Value>,
) -> Result<CallToolResult, ErrorData> {
    let id = Uuid::new_v4();
    let title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(160).collect::<String>())
        .filter(|s| is_plain_text(s))
        .unwrap_or_else(|| {
            let mut name = kind.replace('_', " ");
            if let Some(initial) = name.get_mut(..1) {
                initial.make_ascii_uppercase();
            }
            name
        });
    let page = result
        .content
        .iter_mut()
        .find_map(|content| match &mut content.raw {
            RawContent::Resource(embedded) => match &mut embedded.resource {
                ResourceContents::BlobResourceContents { meta, .. } => Some(meta),
                _ => None,
            },
            _ => None,
        });
    if let Some(meta) = page {
        let mut about = json!({ "id": figure, "kind": kind, "title": title });
        if let Some(source) = source {
            about["source"] = source;
        }
        meta.get_or_insert_default()
            .0
            .insert(ARTIFACT_META.to_owned(), about);
    }
    if let Some(Value::Object(receipt)) = &mut result.structured_content {
        receipt.insert("id".to_owned(), json!(figure));
        if !look.is_empty() {
            receipt.insert("look".to_owned(), json!(look));
        }
    }
    let source = json!([{
        "version": "1.0",
        "createSurface": {
            "surfaceId": id.to_string(),
            "catalogId": CATALOG_ID,
            "components": [{
                "id": "root", "component": "Figure", "kind": kind, "title": title, "summary": summary
            }]
        }
    }]).to_string();
    let messages = parse_messages(&source)
        .map_err(|_| ErrorData::internal_error("Invalid built-in figure description.", None))?;
    result.content.push(resource(id, source));
    result
        .content
        .push(Content::text(summarize(&messages)).with_audience(vec![Role::User]));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autovisualiser::{FigureKind, RenderDashboardParams, RenderFigureParams};
    use rmcp::model::ErrorCode;

    fn read_surface(content: &Content) -> (String, Vec<Value>) {
        assert_eq!(content.audience(), Some(&vec![Role::User]));
        assert_eq!(content.priority(), Some(0.0));
        let RawContent::Resource(embedded) = &content.raw else {
            panic!("expected an embedded resource");
        };
        let ResourceContents::TextResourceContents {
            uri,
            mime_type,
            text,
            meta,
        } = &embedded.resource
        else {
            panic!("expected a text resource");
        };
        assert_eq!(mime_type.as_deref(), Some(MIME));
        assert!(meta.is_none());
        let id = uri.strip_prefix("ui://biorouter/a2ui/").unwrap();
        assert_eq!(Uuid::parse_str(id).unwrap().get_version_num(), 4);
        let messages = parse_messages(text).unwrap();
        assert_eq!(serde_json::to_string(&messages).unwrap(), *text);
        (id.to_string(), messages)
    }

    async fn describe(router: &A2uiRouter, name: Option<&str>) -> Value {
        let result = router
            .describe_catalog(Parameters(DescribeCatalogParams {
                component: name.map(str::to_string),
            }))
            .await
            .unwrap();
        assert_eq!(result.content.len(), 1);
        assert_eq!(result.content[0].audience(), Some(&vec![Role::Assistant]));
        serde_json::from_str(&result.content[0].as_text().unwrap().text).unwrap()
    }

    #[tokio::test]
    async fn advertised_example_renders_with_an_offline_schema_and_text() {
        let router = A2uiRouter::new();
        assert_eq!(router.get_info().server_info.name, "biorouter-a2ui");
        let catalog = describe(&router, None).await;
        assert_eq!(catalog["catalogId"], CATALOG_ID);
        assert_eq!(
            catalog["a2uiAgentCapabilities"],
            super::super::agent_capabilities()
        );
        assert_eq!(
            catalog["components"].as_array().unwrap().len(),
            CATALOG["components"].as_object().unwrap().len()
        );
        let chart = describe(&router, Some("LineChart")).await;
        let example = &catalog["example"];
        let result = router
            .present_surface(Parameters(serde_json::from_value(example.clone()).unwrap()))
            .await
            .unwrap();
        assert_eq!(result.content.len(), 2);
        let (_, messages) = read_surface(&result.content[0]);
        let component = messages
            .iter()
            .find_map(|m| {
                m.get("createSurface")
                    .or_else(|| m.get("updateComponents"))
                    .and_then(|body| body["components"].as_array())
                    .and_then(|list| list.first())
            })
            .unwrap();
        assert!(jsonschema::validator_for(&chart["schema"])
            .unwrap()
            .is_valid(component));
        let json_params = serde_json::from_value(json!({"messages": messages})).unwrap();
        let from_json = router
            .present_surface(Parameters(json_params))
            .await
            .unwrap();
        assert_eq!(read_surface(&from_json.content[0]).1, messages);
        let summary = &result.content[1].as_text().unwrap().text;
        assert_eq!(summary, &summarize(&messages));
        assert!(summary.contains("Example counts"));
        assert!(!summary.contains("createSurface"));
    }

    #[tokio::test]
    async fn no_untrusted_html_or_alternate_catalog_and_no_input_echo_on_failure() {
        let router = A2uiRouter::new();
        for component in [
            json!({"id":"root","component":"Text","text":"<script>private_test</script>"}),
            json!({"id":"root","component":"Figure","kind":"chart","summary":"A","html":"private_test"}),
            json!({"id":"root","component":"WebView","url":"https://invalid.example/private_test"}),
        ] {
            let params = serde_json::from_value(json!({"messages":[{
                "version":"1.0",
                "createSurface":{"surfaceId":"s","catalogId":CATALOG_ID,"components":[component]}
            }]}))
            .unwrap();
            let error = router
                .present_surface(Parameters(params))
                .await
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
            assert!(!error.message.contains("private_test"));
        }
        for input in [
            json!({}),
            json!({"express": "root = Text('ok')", "messages": []}),
            json!({"express": "root = WebView('private_test')"}),
            json!({"express": "a".repeat(super::super::MAX_BYTES + 1)}),
        ] {
            let params = serde_json::from_value(input).unwrap();
            let error = router
                .present_surface(Parameters(params))
                .await
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
            assert!(!error.message.contains("private_test"));
        }
        let example = json!({"messages": [{"version":"1.0","createSurface": {
            "surfaceId":"a", "catalogId":"https://invalid.example/private_test",
            "components":[{"id":"root","component":"Text","text":"Example"}]
        }}]});
        let error = router
            .present_surface(Parameters(serde_json::from_value(example).unwrap()))
            .await
            .unwrap_err();
        assert!(!error.message.contains("private_test"));
        assert!(serde_json::from_value::<PresentSurfaceParams>(json!({
            "messages": [], "html": "untrusted"
        }))
        .is_err());
    }

    /// What the page's own resource says about the figure.
    fn artifact_meta(result: &CallToolResult) -> Value {
        let RawContent::Resource(embedded) = &result.content[0].raw else {
            panic!("missing HTML sibling");
        };
        let ResourceContents::BlobResourceContents { meta, .. } = &embedded.resource else {
            panic!("expected a page");
        };
        meta.as_ref().expect("figure meta").0[ARTIFACT_META].clone()
    }

    fn read_figure(result: &CallToolResult) -> Value {
        assert_eq!(result.content.len(), 4);
        let RawContent::Resource(embedded) = &result.content[0].raw else {
            panic!("missing HTML sibling");
        };
        assert!(
            matches!(&embedded.resource, ResourceContents::BlobResourceContents {
            mime_type: Some(mime), ..
        } if mime == "text/html")
        );
        assert_eq!(result.content[0].audience(), Some(&vec![Role::User]));
        assert_eq!(result.content[1].audience(), Some(&vec![Role::Assistant]));
        let (id, messages) = read_surface(&result.content[2]);
        assert_eq!(messages.len(), 1);
        let surface = &messages[0]["createSurface"];
        assert_eq!(surface["surfaceId"], id);
        let components = surface["components"].as_array().unwrap();
        assert_eq!(components.len(), 1);
        assert_eq!(components[0]["id"], "root");
        assert_eq!(components[0]["component"], "Figure");
        assert_eq!(result.content[3].audience(), Some(&vec![Role::User]));
        assert_eq!(
            result.content[3].as_text().unwrap().text,
            summarize(&messages)
        );
        components[0].clone()
    }

    #[tokio::test]
    async fn only_public_figures_attach_a_preview_and_diagrams_keep_their_typed_kind() {
        let router = A2uiRouter::new();
        let figure = router
            .render_figure(Parameters(RenderFigureParams {
                kind: Some(FigureKind::Flowchart),
                data: Some(json!({"title":"Example","edges":[{"from":"a","to":"b"}]})),
                ..Default::default()
            }))
            .await
            .unwrap();
        let root = read_figure(&figure);
        assert_eq!(root["kind"], "flowchart");
        assert_eq!(root["title"], "Example");
        assert!(root["summary"].as_str().unwrap().contains("1 edge"));
        let dashboard: RenderDashboardParams = serde_json::from_value(json!({
            "title":"<i>Unsafe markup</i>",
            "panels":[
                {"figure":{"tool":"render_figure","params":{"kind":"histogram","data":{"values":[1,2,3]}}}},
                {"figure":{"tool":"unrecognized","params":{}}}
            ]
        })).unwrap();
        let report = router
            .render_dashboard(Parameters(dashboard))
            .await
            .unwrap();
        let root = read_figure(&report);
        assert_eq!(root["kind"], "dashboard");
        assert_eq!(root["title"], "Dashboard");
        assert_eq!(root["summary"], "1 of 2 figures created. 1 failed.");
        assert_eq!(
            report.structured_content.unwrap()["status"],
            "created_with_errors"
        );
    }

    /// A component takes a look as a figure does, and the answer says what it could not do.
    #[tokio::test]
    async fn a_views_looks_are_checked_like_a_figures() {
        let present = |looks: [&str; 2]| {
            let chart = |name: &str, look: &str| {
                format!(
                    "{name} = BarChart(points=[{{x:1,y:2,label:\"A\"}},{{x:2,y:5,label:\"B\"}}], look={look})"
                )
            };
            let source = [
                "root = Column([first, second])".to_owned(),
                chart("first", looks[0]),
                chart("second", looks[1]),
            ]
            .join("\n");
            async move {
                let params = serde_json::from_value(json!({ "express": source })).unwrap();
                let shown = A2uiRouter::new()
                    .present_surface(Parameters(params))
                    .await
                    .unwrap();
                shown.content[1].as_text().unwrap().text.clone()
            }
        };
        let fine = r#"{rules:[{marks:"B",color:"navy"}]}"#;
        let said = present([fine, fine]).await;
        assert!(!said.contains("Look: "), "{said}");
        let said = present([r#"{rules:[{marks:"C",color:"navy"}]}"#, r#"{jitter:2}"#]).await;
        let line = said.lines().last().unwrap();
        assert!(
            line.starts_with("Look: Not applied as asked: first: "),
            "{line}"
        );
        assert!(
            line.contains("nothing is named \"C\"") && line.contains("second: "),
            "{line}"
        );
        assert_eq!(said.matches("Look: ").count(), 1, "{said}");
    }

    async fn donut(call: Value) -> (Value, CallToolResult) {
        let params: RenderFigureParams = serde_json::from_value(call).unwrap();
        let result = A2uiRouter::new()
            .render_figure(Parameters(params))
            .await
            .unwrap();
        (artifact_meta(&result), result)
    }

    /// A new figure gets an id, the client reads it from the page's `_meta`, the
    /// model from the receipt, and the page itself never sees it.
    #[tokio::test]
    async fn a_figure_is_named_and_the_name_stays_out_of_its_payload() {
        let data = json!({"title": "Reads", "data": [{"label": "A", "value": 1.0}]});
        let minted = regex::Regex::new("^fig-[0-9abcdefghjkmnpqrstvwxyz]{6}$").unwrap();
        let mut ids = std::collections::HashSet::new();
        for _ in 0..20 {
            let (meta, result) = donut(json!({"kind": "donut", "data": data})).await;
            let id = meta["id"].as_str().unwrap().to_owned();
            assert!(minted.is_match(&id), "{id}");
            assert_eq!(
                meta,
                json!({"id": id, "kind": "donut", "title": "Reads",
                       "source": {"kind": "donut", "data": data}})
            );
            read_figure(&result);
            assert_eq!(
                result.content[1].as_text().unwrap().text,
                format!(
                    "Figure {id} is in the answer. To change how it looks, call render_figure with id \
                     \"{id}\" and a look only; to change its data, send kind and data too. Do not draw \
                     it again to show or confirm it."
                )
            );
            ids.insert(id);
        }
        assert_eq!(ids.len(), 20);

        // No payload key: what is left of the call is the payload, without the id.
        let loose: RenderFigureParams = serde_json::from_value(json!({
            "id": "stage", "kind": "treemap", "name": "Reads", "children": []
        }))
        .unwrap();
        assert_eq!(loose.id.as_deref(), Some("stage"));
        assert_eq!(loose.data, Some(json!({"name": "Reads", "children": []})));

        // Written beside `data` or inside a wrapped call.
        for call in [
            json!({"id": "Cost: By Stage!", "kind": "donut", "data": data}),
            json!({"tool": "render_figure", "id": "other",
                   "params": {"id": "cost by stage", "kind": "donut", "data": data}}),
            json!({"tool": "render_figure", "id": "COST_BY_STAGE",
                   "params": {"kind": "donut", "data": data}}),
        ] {
            let params: RenderFigureParams = serde_json::from_value(call.clone()).unwrap();
            assert!(params.data.unwrap().get("id").is_none(), "{call}");
            let (meta, result) = donut(call.clone()).await;
            assert_eq!(meta["id"], "cost-by-stage", "{call}");
            let RawContent::Resource(page) = &result.content[0].raw else {
                unreachable!()
            };
            let ResourceContents::BlobResourceContents { blob, .. } = &page.resource else {
                unreachable!()
            };
            let html = {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD
                    .decode(blob)
                    .unwrap()
            };
            assert!(!String::from_utf8(html).unwrap().contains("cost-by-stage"));
        }

        // An id is never a reason to refuse a figure.
        for (given, expected) in [
            (json!(7), Some("7".to_owned())),
            (json!("  -- "), None),
            (json!("東京"), None),
            (json!({"a": 1}), None),
            (Value::Null, None),
            (
                json!("long name ".repeat(40)),
                Some("long-name-".repeat(4).trim_end_matches('-').to_owned()),
            ),
        ] {
            let (meta, _) = donut(json!({"id": given, "kind": "donut", "data": data})).await;
            let id = meta["id"].as_str().unwrap();
            match expected {
                Some(expected) => assert_eq!(id, expected),
                None => assert!(minted.is_match(id), "{given}: {id}"),
            }
        }
    }

    #[tokio::test]
    async fn a_report_keeps_its_id_and_its_frame_size() {
        let panels = json!([{"figure": {"kind": "donut", "data": {"data": [{"label": "A", "value": 1.0}]}}}]);
        for call in [
            json!({"id": "Costs", "title": "Monthly cost", "panels": panels}),
            json!({"id": "costs", "data": {"title": "Monthly cost", "panels": panels}}),
            json!({"data": {"id": "costs", "title": "Monthly cost", "panels": panels}}),
        ] {
            let params: RenderDashboardParams = serde_json::from_value(call.clone()).unwrap();
            let report = A2uiRouter::new()
                .render_dashboard(Parameters(params))
                .await
                .unwrap();
            let mut meta = artifact_meta(&report);
            let source = meta
                .as_object_mut()
                .unwrap()
                .shift_remove("source")
                .unwrap();
            assert_eq!(
                meta,
                json!({"id": "costs", "kind": "dashboard", "title": "Monthly cost"}),
                "{call}"
            );
            assert_eq!(
                source,
                json!({"kind": "dashboard", "data": {
                    "title": "Monthly cost",
                    "sections": [{"panels": [{"figure": {"tool": "render_figure", "params": {
                        "kind": "donut", "data": {"data": [{"label": "A", "value": 1.0}]}
                    }}}]}],
                }}),
                "{call}"
            );
            let RawContent::Resource(page) = &report.content[0].raw else {
                unreachable!()
            };
            let ResourceContents::BlobResourceContents { uri, meta, .. } = &page.resource else {
                unreachable!()
            };
            assert_eq!(uri, "ui://dashboard/monthly-cost");
            assert!(meta
                .as_ref()
                .unwrap()
                .0
                .contains_key("mcpui.dev/ui-preferred-frame-size"));
            assert_eq!(report.structured_content.as_ref().unwrap()["id"], "costs");
            read_figure(&report);
        }
    }

    /// The caption is printed by the page. A reader of plain text has it in the
    /// description, unless it holds markup the surface would refuse.
    #[tokio::test]
    async fn a_caption_reaches_the_description_when_it_is_plain_text() {
        let caption = "Five runs a stage. ".repeat(20);
        let (_, result) = donut(json!({"kind": "donut", "data": {
            "data": [{"label": "A", "value": 1.0}], "subtitle": "Pilot cohort", "caption": caption
        }}))
        .await;
        let root = read_figure(&result);
        let expected = format!("Pilot cohort. {}", caption.trim());
        assert!(root["summary"].as_str().unwrap().ends_with(&expected));
        assert!(result.content[3]
            .as_text()
            .unwrap()
            .text
            .ends_with(&expected));

        let (_, result) = donut(json!({"kind": "donut", "data": {
            "data": [{"label": "A", "value": 1.0}], "caption": "<b>bold</b>"
        }}))
        .await;
        assert!(!read_figure(&result)["summary"]
            .as_str()
            .unwrap()
            .contains("bold"));
    }

    #[test]
    fn each_legacy_kind_has_a_valid_figure_in_the_live_catalog() {
        assert_eq!(FigureKind::ALL.len(), 33);
        for kind in FigureKind::ALL {
            let result = attach_figure(
                CallToolResult::success(vec![]),
                kind.slug(),
                None,
                "Example".into(),
                "fig-1",
                "",
                None,
            )
            .unwrap();
            let (_, messages) = read_surface(&result.content[0]);
            assert_eq!(
                messages[0]["createSurface"]["components"][0]["kind"],
                kind.slug()
            );
        }
    }
}
