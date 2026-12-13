//! MCP transport for the embedded science catalog and the built-in figure renderers.

use super::{parse_messages, summarize, validate, CATALOG, CATALOG_ID, MIME};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, Content, ErrorData, Implementation, ResourceContents, Role,
        ServerCapabilities, ServerInfo,
    },
    tool, tool_handler, tool_router, ServerHandler,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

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
        Ok(CallToolResult::success(vec![
            resource(Uuid::new_v4(), text),
            Content::text(summarize(&messages)),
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

/// The figure slot is supplied by the host. It is never a field of a component.
/// Preserve the original HTML, assistant receipt, dashboard metadata and order.
pub(crate) fn attach_figure(
    mut result: CallToolResult,
    kind: &str,
    title: Option<&str>,
    summary: String,
) -> Result<CallToolResult, ErrorData> {
    let id = Uuid::new_v4();
    let title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(160).collect::<String>())
        .filter(|s| validate::safe_json(&json!(s), 0, false).is_ok())
        .unwrap_or_else(|| {
            let mut name = kind.replace('_', " ");
            if let Some(initial) = name.get_mut(..1) {
                initial.make_ascii_uppercase();
            }
            name
        });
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
    use rmcp::model::{ErrorCode, RawContent};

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
                kind: FigureKind::Flowchart,
                data: json!({"title":"Example","edges":[{"from":"a","to":"b"}]}),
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

    #[test]
    fn each_legacy_kind_has_a_valid_figure_in_the_live_catalog() {
        assert_eq!(FigureKind::ALL.len(), 32);
        for kind in FigureKind::ALL {
            let result = attach_figure(
                CallToolResult::success(vec![]),
                kind.slug(),
                None,
                "Example".into(),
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
