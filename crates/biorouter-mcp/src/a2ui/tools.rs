//! MCP transport for the embedded science catalog and the built-in figure renderers.

use super::express::UNKNOWN_COMPONENT;
use super::{answer, children, parse_messages, summarize, validate, CATALOG, CATALOG_ID, MIME};
use crate::autovisualiser::look;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, ClientResult, Content, CreateElicitationRequest,
        CreateElicitationRequestParams, CreateElicitationResult, ElicitationAction,
        ElicitationSchema, ErrorCode, ErrorData, Implementation, Meta, PrimitiveSchema, RawContent,
        ResourceContents, Role, ServerCapabilities, ServerInfo, ServerRequest, StringSchema,
    },
    service::{Peer, PeerRequestOptions, RequestContext, RoleServer, ServiceError},
    tool, tool_handler, tool_router, ServerHandler,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::time::Duration;
use uuid::Uuid;

/// Where a figure's HTML resource says which figure it is:
/// `{"id": "fig-7k2m9q", "kind": "boxplot", "title": "Expression by stage"}`.
pub const ARTIFACT_META: &str = "biorouter/artifact";

/// Where a waiting question carries the view it is drawn from, for the host that built it in.
pub const SURFACE_META: &str = "org.biorouter/a2ui-surface";

/// The `_meta` key Biorouter's MCP client names the calling chat under.
const SESSION_ID_META_KEY: &str = "biorouter-session-id";

/// Where a question names the call it comes from, by that call's progress token. One chat can have
/// several calls open on this server at once, and only the one that asked says whether anybody can
/// answer it.
pub const CALL_META: &str = "biorouter-call";

/// How long a question holds its call open before the host that drew it gives up. Not longer: the
/// call itself ends after 300 seconds.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(240);

/// What a host answers a question with that ran out of time, the code other MCP clients use.
pub const NO_ANSWER_IN_TIME: ErrorCode = ErrorCode(-32001);

/// Only for a client with no limit of its own. The host ends a question first, because only it knows
/// of an answer that is being stored at that moment.
const WAIT: Duration = Duration::from_secs(255);

const SKIPPED: &str = "The person did not pick an answer here. If a message from them follows, that is the answer. If not, use the most reasonable answer and say which.";
const NO_ANSWER: &str = "No answer yet. The question stays open. Finish what you can with the most reasonable answer, say which, then stop.";

/// Added to an unknown component's refusal, so a model that reached for a figure finds the figure
/// tool instead of leaving A2UI. The model's own name for the component is never repeated.
const FIGURE_ROUTE: &str =
    "Chart: `render_figure` with `vega-lite`. Components: `describe_catalog`.";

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
    /// Ask now and return the answer to this call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
}

/// A view that passed every check, ready to show or to ask.
struct View {
    messages: Vec<Value>,
    text: String,
}

impl View {
    fn read(params: PresentSurfaceParams) -> Result<Self, ErrorData> {
        let messages = match (params.express, params.messages) {
            (Some(source), None) => super::compile_express(&source).map_err(express_refusal)?,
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
        Ok(Self { messages, text })
    }

    fn show(self) -> CallToolResult {
        let looks = look_line(&self.messages);
        let mut summary = summarize(&self.messages);
        if !looks.is_empty() {
            summary.push_str(&format!("\n{looks}"));
        }
        CallToolResult::success(vec![
            resource(Uuid::new_v4(), self.text),
            Content::text(summary),
        ])
    }

    /// Nobody can answer inside this call, so the view is shown as any other and the question stays
    /// in the chat.
    fn leave_open(self) -> CallToolResult {
        let summary = summarize(&self.messages);
        CallToolResult::success(vec![
            resource(Uuid::new_v4(), self.text),
            Content::text(summary).with_audience(vec![Role::User]),
            for_the_model(NO_ANSWER),
        ])
    }

    /// Ask, wait, and answer the call with what the person said. The view itself is not returned:
    /// the host has already drawn it where it asked.
    async fn ask(
        self,
        context: RequestContext<RoleServer>,
        wait: Duration,
    ) -> Result<CallToolResult, ErrorData> {
        let asks = answer::plain(&self.messages);
        if asks.is_empty() {
            return Err(ErrorData::invalid_params(
                "wait needs a Question or a Form in the view.",
                None,
            ));
        }
        let peer = &context.peer;
        if peer
            .peer_info()
            .is_none_or(|client| client.capabilities.elicitation.is_none())
        {
            return Ok(self.leave_open());
        }
        let said = tokio::select! {
            biased;
            // The person stopped the turn, so nobody reads this result.
            () = context.ct.cancelled() => return Err(ErrorData::internal_error("Stopped.", None)),
            said = send(peer, question(&self.messages, &asks, &context.meta), wait) => said,
        };
        let said = match said {
            Ok(CreateElicitationResult {
                action: ElicitationAction::Accept,
                content,
            }) => {
                let content = content.unwrap_or_default();
                match answer::answer(&asks, content.as_object().unwrap_or(&Map::new())) {
                    words if words.is_empty() => SKIPPED.to_owned(),
                    words => format!("The person answered:\n{words}"),
                }
            }
            Ok(CreateElicitationResult {
                action: ElicitationAction::Decline,
                ..
            }) => SKIPPED.to_owned(),
            // The chat keeps the question it drew, with its view, so this does not send a second one.
            Err(ServiceError::Timeout { .. }) => NO_ANSWER.to_owned(),
            Err(ServiceError::McpError(error)) if error.code == NO_ANSWER_IN_TIME => {
                NO_ANSWER.to_owned()
            }
            Ok(_) | Err(_) => return Ok(self.leave_open()),
        };
        Ok(CallToolResult::success(vec![for_the_model(said)]))
    }
}

/// Why an Express source was refused. Every refusal is fixed text, never the source.
fn express_refusal(error: String) -> ErrorData {
    if error == UNKNOWN_COMPONENT {
        return ErrorData::invalid_params(format!("{error} {FIGURE_ROUTE}"), None);
    }
    ErrorData::invalid_params(error, None)
}

/// How a question went. The person was there, so no surface shows them this.
fn for_the_model(said: impl Into<String>) -> Content {
    Content::text(said).with_audience(vec![Role::Assistant])
}

/// rmcp writes the `_meta` of a request from its options and not from its parameters, beside a
/// progress token of its own. Both at once would be one key twice, which no client reads.
async fn send(
    peer: &Peer<RoleServer>,
    (params, meta): (CreateElicitationRequestParams, Meta),
    wait: Duration,
) -> Result<CreateElicitationResult, ServiceError> {
    let request = ServerRequest::CreateElicitationRequest(CreateElicitationRequest {
        method: Default::default(),
        params,
        extensions: Default::default(),
    });
    let options = PeerRequestOptions {
        timeout: Some(wait),
        meta: Some(meta),
    };
    let sent = peer.send_request_with_option(request, options).await?;
    match sent.await_response().await? {
        ClientResult::CreateElicitationResult(result) => Ok(result),
        _ => Err(ServiceError::UnexpectedResponse),
    }
}

/// The question as any MCP client can ask it: one line of text for each part. Biorouter draws the
/// view in `_meta` instead. The chat's id goes back as it came, so two chats on one server never get
/// each other's question.
fn question(
    messages: &[Value],
    asks: &[answer::PlainAsk],
    call: &Meta,
) -> (CreateElicitationRequestParams, Meta) {
    let parts = asks.iter().map(|ask| {
        let part = StringSchema::new()
            .title(ask.label.clone())
            .description(ask.text.clone());
        (ask.name.clone(), PrimitiveSchema::String(part))
    });
    let mut meta = Meta::default();
    meta.0.insert(SURFACE_META.to_owned(), json!(messages));
    if let Some(session) = call.0.get(SESSION_ID_META_KEY) {
        meta.0
            .insert(SESSION_ID_META_KEY.to_owned(), session.clone());
    }
    if let Some(token) = call.get_progress_token() {
        meta.0.insert(CALL_META.to_owned(), json!(token));
    }
    let request = CreateElicitationRequestParams {
        meta: None,
        message: answer::heading(messages, asks),
        requested_schema: ElicitationSchema::new(parts.collect()),
    };
    (request, meta)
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
        description = "Present an A2UI 1.0 view with express (raw A2UI Express source, no tags). Alternatively pass messages. Supply exactly one. Use describe_catalog for schemas. `wait`: true asks now and returns the answer to this call. Use it only when stopping would lose work in hand. Needs a Question or Form."
    )]
    pub async fn present_surface(
        &self,
        Parameters(params): Parameters<PresentSurfaceParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let wait = params.wait;
        let view = View::read(params)?;
        if wait {
            view.ask(context, WAIT).await
        } else {
            Ok(view.show())
        }
    }

    #[tool(
        name = "describe_catalog",
        description = "List local A2UI components and a present_surface example, or pass one exact name from that list for its schema. Any other name answers with the list and the names that share a word with it."
    )]
    pub async fn describe_catalog(
        &self,
        Parameters(params): Parameters<DescribeCatalogParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Some(short) = params.component.as_deref().and_then(short_form) {
            return Ok(CallToolResult::success(vec![
                Content::json(short)?.with_audience(vec![Role::Assistant])
            ]));
        }
        let mut answer = json!({
            "catalogId": CATALOG_ID,
            "protocolVersion": "1.0",
            "instructions": CATALOG["instructions"],
        });
        let schema = params
            .component
            .as_deref()
            .and_then(|name| CATALOG["components"].get(name))
            .cloned();
        if let (Some(name), Some(mut schema)) = (&params.component, schema) {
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
            // The ones the questions replaced still draw, for a saved answer. Nobody is told of them.
            let retired = CATALOG["retired"].as_array().expect("retired components");
            let current: Vec<&String> = components
                .keys()
                .filter(|name| !retired.contains(&json!(name)))
                .collect();
            // A name that is not a component gets the list in the same call, never a stand-in.
            if let Some(asked) = &params.component {
                answer["note"] = json!(NOT_A_COMPONENT);
                answer["matches"] = json!(sharing_a_word(asked, &current));
            }
            answer["components"] = json!(current);
            answer["example"] = json!({
                "express": r#"root = LineChart(title="Example counts", points=[{x: 1, y: 3}, {x: 2, y: 5}])"#
            });
        }
        Ok(CallToolResult::success(vec![
            Content::json(answer)?.with_audience(vec![Role::Assistant])
        ]))
    }
}

/// What `describe_catalog` says beside the list when the name it was given is not a component.
/// It never repeats that name.
const NOT_A_COMPONENT: &str = "No component has that exact name. Pass a name exactly as it is in components; matches holds the ones that share a word with it, closest first.";

/// The components that share a word with a name that is not one of them, closest first, in
/// catalog order otherwise: `Chart` finds BarChart and LineChart, and `bar chart` puts BarChart
/// first. A word is shared when one starts with the other, so `charts` and `heat map` still find
/// theirs.
fn sharing_a_word<'a>(asked: &str, components: &[&'a String]) -> Vec<&'a String> {
    let asked_words = words(asked);
    let mut found: Vec<(usize, &String)> = components
        .iter()
        .filter_map(|&name| {
            let own = words(name);
            let shared = asked_words
                .iter()
                .filter(|word| {
                    own.iter().any(|part| {
                        part.starts_with(word.as_str()) || word.starts_with(part.as_str())
                    })
                })
                .count();
            (shared > 0).then_some((shared, name))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, name)| name).collect()
}

/// The lowercase words of a name, split at anything but a letter or digit and where a capital
/// follows a small letter (`KaplanMeierPlot` is kaplan, meier, plot). Words under three letters
/// say too little to match on.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut after_small = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            words.push(String::new());
            after_small = false;
            continue;
        }
        if c.is_ascii_uppercase() && after_small {
            words.push(String::new());
        }
        after_small = !c.is_ascii_uppercase();
        if let Some(word) = words.last_mut() {
            word.push(c.to_ascii_lowercase());
        }
    }
    words.retain(|word| word.len() >= 3);
    words
}

/// The three components that ask, in the words a model needs: their whole schema is several
/// thousand words for a few lines of use.
fn short_form(name: &str) -> Option<Value> {
    const OPTIONS: &str = r#"options: 2 to 12 of "text" | number | {label, note?, value?, color?: 1..6, sketch?: "bar"|"line"|"scatter"|"box"|"histogram"|"heatmap"|"volcano"|"survival"|"network"|"table"}. label 120, note 160 characters"#;
    const FIELD: &str = r#"field: {name, label, type, help?, required?, when?: {name, is}, more?, ...by type}. label 80, help 160
  choice  options (2 to 24), value?, many?, closed?
  number  value? (n or [lo, hi]), min?, max?, step?, unit? (12)
  text    value? (600), long?
  boolean value?
  date    value? ("2026-11-02" or two dates)
  table   columns (1 to 8), rows (1 to 200), value? (names of the rows already picked, at most 8), edit? (names of columns to fix)
  file    value? (a path, 400), folder?"#;
    let (fields, example) = match name {
        "Question" => (
            format!("Question(question, options, value?, many?, closed?, note?). question 300, note 200 characters\n{OPTIONS}"),
            r#"root = Question("S07 and S11 have each other's sex markers. What should I do?", [{label:"Swap their labels", note:"Both then match the sample sheet"}, {label:"Leave both out", note:"14 samples stay"}, "Keep them as they are"], value="Swap their labels")"#,
        ),
        "Form" => (
            format!("Form(title?, fields, note?). title 80 characters, 1 to 12 fields\n{FIELD}\n{OPTIONS}"),
            r#"root = Form("Hypoxia genes figure", [{name:"p", label:"Significance level", type:"choice", closed:true, value:0.05, options:[0.05,0.01,0.001]}, {name:"w", label:"Width", type:"number", value:7, min:3, max:12, unit:"in"}])"#,
        ),
        "Controls" => (
            r#"Controls(fields). 1 to 4 of
  {name, label, type:"number", value: $/path, min?, max?, step?, unit?}
  {name, label, type:"choice", value: $/path, options: 2 to 24 of "text" | number | {label, value}}
  {name, label, type:"boolean", value: $/path}"#
                .to_owned(),
            r#"$/p = 0.05
root = Column([plot, adjust])
plot = VolcanoPlot(points=[{label:"HMOX2", log2FoldChange:2.8, pValue:0.00000005}], pThreshold=$/p)
adjust = Controls([{name:"p", label:"P below", type:"choice", value:$/p, options:[0.05,0.01,0.001]}])"#,
        ),
        _ => return None,
    };
    Some(json!({
        "component": name,
        "description": CATALOG["components"][name]["description"],
        "fields": fields,
        "example": { "express": example },
    }))
}

/// One line on what the view's looks could not do, or empty, and what a figure with no look chose by itself. The
/// components are read in the order they are shown, with the values they are bound to.
fn look_line(messages: &[Value]) -> String {
    let (mut looks, mut chosen) = (Vec::new(), Vec::new());
    for surface in super::fold(messages).unwrap_or_default() {
        let mut pending = vec!["root"];
        while let Some(id) = pending.pop() {
            let Some(component) = surface.components.get(id) else {
                continue;
            };
            match (component.get("look"), component["component"].as_str()) {
                (Some(look), Some(kind)) => looks.push((
                    id.to_owned(),
                    look::check(Some(look), None, kind, component),
                )),
                (None, Some(kind)) => chosen.extend(look::chosen_by_itself(kind, component)),
                _ => {}
            }
            let children: Vec<&str> = children(component).collect();
            pending.extend(children.into_iter().rev());
        }
    }
    chosen.dedup();
    let said = look::say_each(&looks);
    [said]
        .into_iter()
        .chain(chosen)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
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
/// and a look alone can draw it again. `look` is the line on what a look came to
/// and what it could not do; it is in the assistant's receipt and goes to
/// structured clients and scripts here.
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
        let meta = meta.get_or_insert_default();
        let mut about = json!({ "id": figure, "kind": kind, "title": title });
        if kind == "vega-lite" {
            if let Some(rendered_title) = meta
                .get(ARTIFACT_META)
                .and_then(|artifact| artifact["renderedTitle"].as_str())
            {
                about["renderedTitle"] = json!(rendered_title);
            }
        }
        if let Some(source) = source {
            about["source"] = source;
        }
        meta.0.insert(ARTIFACT_META.to_owned(), about);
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
    use rmcp::{
        model::{ClientInfo, NumberOrString, ProgressToken},
        service::RoleClient,
        ClientHandler, ServiceExt,
    };
    use std::sync::{Arc, Mutex};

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

    /// What a call without `wait` answers.
    fn present(params: Value) -> Result<CallToolResult, ErrorData> {
        View::read(serde_json::from_value(params).unwrap()).map(View::show)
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
        let listed = catalog["components"].as_array().unwrap();
        let retired = CATALOG["retired"].as_array().unwrap();
        assert_eq!(
            listed.len() + retired.len(),
            CATALOG["components"].as_object().unwrap().len()
        );
        assert!(retired.iter().all(|name| !listed.contains(name)));
        let chart = describe(&router, Some("LineChart")).await;
        let example = &catalog["example"];
        let result = present(example.clone()).unwrap();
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
        let from_json = present(json!({"messages": messages})).unwrap();
        assert_eq!(read_surface(&from_json.content[0]).1, messages);
        let summary = &result.content[1].as_text().unwrap().text;
        assert_eq!(summary, &summarize(&messages));
        assert!(summary.contains("Example counts"));
        assert!(!summary.contains("createSurface"));
    }

    #[test]
    fn no_untrusted_html_or_alternate_catalog_and_no_input_echo_on_failure() {
        for component in [
            json!({"id":"root","component":"Text","text":"<script>private_test</script>"}),
            json!({"id":"root","component":"Figure","kind":"chart","summary":"A","html":"private_test"}),
            json!({"id":"root","component":"WebView","url":"https://invalid.example/private_test"}),
        ] {
            let error = present(json!({"messages":[{
                "version":"1.0",
                "createSurface":{"surfaceId":"s","catalogId":CATALOG_ID,"components":[component]}
            }]}))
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
            let error = present(input).unwrap_err();
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
            assert!(!error.message.contains("private_test"));
        }
        let example = json!({"messages": [{"version":"1.0","createSurface": {
            "surfaceId":"a", "catalogId":"https://invalid.example/private_test",
            "components":[{"id":"root","component":"Text","text":"Example"}]
        }}]});
        let error = present(example).unwrap_err();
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
    #[test]
    fn a_views_looks_are_checked_like_a_figures() {
        let view = |looks: [&str; 2]| {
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
            let shown = present(json!({ "express": source })).unwrap();
            shown.content[1].as_text().unwrap().text.clone()
        };
        let fine = r#"{rules:[{marks:"B",color:"navy"}]}"#;
        let said = view([fine, fine]);
        assert!(!said.contains("Look: "), "{said}");
        let said = view([r#"{rules:[{marks:"C",color:"navy"}]}"#, r#"{jitter:2}"#]);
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

    /// A bar chart whose names are too long to stand under its bars lays them on their side by itself, and the
    /// answer says so and how to stand them up, so the model is not left to guess the chart cannot.
    #[test]
    fn a_bar_chart_says_its_bars_may_run_sideways_and_how_to_stand_them() {
        let said = |fields: &str| {
            let source = format!(
                "root = BarChart(points=[{{x:1,y:2,label:\"Group 1 high-dose untreated cohort\"}},{{x:2,y:5,label:\"Group 2 low-dose treated cohort\"}}]{fields})"
            );
            let shown = present(json!({ "express": source })).unwrap();
            shown.content[1].as_text().unwrap().text.clone()
        };
        let line = said("");
        assert!(
            line.ends_with(
                "\nThe bars may run sideways so their names fit, unless the look says {\"bars\": \"upright\"}."
            ),
            "{line}"
        );
        // Told which way, the chart has nothing to say.
        for told in [
            r#", bars="upright""#,
            r#", bars="horizontal""#,
            r#", look={bars:"vertical"}"#,
        ] {
            assert!(!said(told).contains("sideways"), "{told}: {}", said(told));
        }
        // Short names stand under their bars, and nothing is said.
        let short =
            present(json!({ "express": "root = BarChart(points=[{x:1,y:2,label:\"A\"}])" }))
                .unwrap();
        assert!(!short.content[1]
            .as_text()
            .unwrap()
            .text
            .contains("sideways"));
    }

    type Asked = (CreateElicitationRequestParams, Meta);

    /// A client that answers every question the same way, and keeps the last one it was asked.
    #[derive(Clone)]
    struct Person {
        answer: Option<(ElicitationAction, Value)>,
        hears: bool,
        asked: Arc<Mutex<Option<Asked>>>,
    }

    impl ClientHandler for Person {
        fn get_info(&self) -> ClientInfo {
            let mut info = ClientInfo::default();
            info.capabilities.elicitation = self.hears.then(Default::default);
            info
        }

        async fn create_elicitation(
            &self,
            request: CreateElicitationRequestParams,
            context: RequestContext<RoleClient>,
        ) -> Result<CreateElicitationResult, ErrorData> {
            *self.asked.lock().unwrap() = Some((request, context.meta));
            let Some((action, content)) = self.answer.clone() else {
                return std::future::pending().await;
            };
            Ok(CreateElicitationResult {
                action,
                content: (!content.is_null()).then_some(content),
            })
        }
    }

    const ASK: &str = r#"root = Form("Figure", [{name:"w", label:"Width", type:"number", value:7, unit:"in"}, {name:"as", label:"As", type:"choice", options:["PDF","PNG"]}])"#;

    async fn ask(
        source: &str,
        person: Person,
        stop: Option<Duration>,
    ) -> (Result<CallToolResult, ErrorData>, Option<Asked>) {
        let asked = person.asked.clone();
        let (server, client) = tokio::io::duplex(1 << 20);
        let (server, _client) = tokio::join!(A2uiRouter::new().serve(server), person.serve(client));
        let (server, _client) = (server.unwrap(), _client.unwrap());
        let mut meta = Meta::default();
        meta.0.insert(SESSION_ID_META_KEY.into(), json!("chat-7"));
        meta.set_progress_token(ProgressToken(NumberOrString::Number(12)));
        let context = RequestContext {
            ct: Default::default(),
            id: NumberOrString::Number(1),
            meta,
            extensions: Default::default(),
            peer: server.peer().clone(),
        };
        if let Some(stop) = stop {
            let ct = context.ct.clone();
            tokio::spawn(async move {
                tokio::time::sleep(stop).await;
                ct.cancel();
            });
        }
        let params = serde_json::from_value(json!({"express": source, "wait": true})).unwrap();
        let wait = Duration::from_millis(if stop.is_some() { 60_000 } else { 400 });
        let result = View::read(params).unwrap().ask(context, wait).await;
        let asked = asked.lock().unwrap().take();
        (result, asked)
    }

    fn person(answer: Option<(ElicitationAction, Value)>) -> Person {
        Person {
            answer,
            hears: true,
            asked: Arc::default(),
        }
    }

    fn only_text(result: &CallToolResult) -> &str {
        assert_eq!(result.content.len(), 1);
        &result.content[0].as_text().unwrap().text
    }

    #[tokio::test]
    async fn a_waiting_question_returns_what_the_person_said() {
        assert!(ANSWER_WITHIN < WAIT && WAIT < Duration::from_secs(300));
        let picked = json!({"as": "PNG", "w": "4 in", "other": "not asked"});
        let picked = person(Some((ElicitationAction::Accept, picked)));
        let (result, asked) = ask(ASK, picked, None).await;
        assert_eq!(
            only_text(&result.unwrap()),
            "The person answered:\nWidth: 4 in\nAs: PNG"
        );
        let (asked, meta) = asked.unwrap();
        let asked = serde_json::to_value(asked).unwrap();
        assert_eq!(asked["message"], "Figure");
        assert_eq!(meta.0[SESSION_ID_META_KEY], "chat-7");
        // The call that asked, so the host decides about it and not about another call of the chat.
        assert_eq!(meta.0[CALL_META], 12);
        let surface = meta.0[SURFACE_META].to_string();
        assert_eq!(
            parse_messages(&surface).unwrap(),
            super::super::compile_express(ASK).unwrap()
        );
        assert_eq!(
            asked["requestedSchema"]["properties"],
            json!({
                "as": {"type": "string", "title": "As", "description": "As\n1. PDF\n2. PNG\nOr write your own answer."},
                "w": {"type": "string", "title": "Width", "description": "Width, a number (in), now 7 in"},
            })
        );
    }

    #[tokio::test]
    async fn a_waiting_question_nobody_answered_says_so() {
        let question = r#"root = Question("Which?", ["A", "B"])"#;
        for said in [
            (ElicitationAction::Decline, Value::Null),
            (ElicitationAction::Accept, json!({"answer": " "})),
            (ElicitationAction::Accept, Value::Null),
        ] {
            let (result, _) = ask(question, person(Some(said)), None).await;
            assert_eq!(only_text(&result.unwrap()), SKIPPED);
        }
        // Too slow: the question is already drawn, so it is not sent again.
        let (result, _) = ask(question, person(None), None).await;
        assert_eq!(only_text(&result.unwrap()), NO_ANSWER);
        // Nobody can answer here, or the client has no way to ask: it stays in the chat.
        let nobody = person(Some((ElicitationAction::Cancel, Value::Null)));
        let deaf = Person {
            hears: false,
            ..person(None)
        };
        for person in [nobody, deaf] {
            let hears = person.hears;
            let (result, asked) = ask(question, person, None).await;
            let result = result.unwrap();
            assert_eq!(asked.is_some(), hears);
            assert_eq!(result.content.len(), 3);
            read_surface(&result.content[0]);
            assert_eq!(result.content[1].audience(), Some(&vec![Role::User]));
            assert_eq!(result.content[2].as_text().unwrap().text, NO_ANSWER);
        }
        let stopped = ask(question, person(None), Some(Duration::from_millis(50))).await;
        assert!(stopped.0.is_err());
        let (nothing, asked) = ask(r#"root = Text("A")"#, person(None), None).await;
        let error = nothing.unwrap_err();
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.contains("needs a Question or a Form"));
        assert!(asked.is_none());
    }

    #[tokio::test]
    async fn a_component_that_asks_is_described_in_a_few_lines() {
        let router = A2uiRouter::new();
        for name in ["Question", "Form", "Controls"] {
            let short = describe(&router, Some(name)).await;
            assert!(short["fields"].as_str().unwrap().starts_with(name));
            assert!(
                short.to_string().len() < 1_700,
                "{name}: {}",
                short.to_string().len()
            );
            let shown = present(short["example"].clone()).unwrap();
            assert!(read_surface(&shown.content[0]).1.iter().any(|message| {
                message["createSurface"]["components"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|c| c["component"] == name))
            }));
        }
        // An old answer's component is still described to whoever asks by name.
        assert!(describe(&router, Some("Decision")).await["schema"].is_object());
    }

    /// A name that is not a component answers in the same call: the list, and the components that
    /// share a word with it, so a model that asked for `Chart` goes straight to `BarChart`. Nothing
    /// stands in for the exact name, the asked text is not repeated, and a retired component is
    /// never suggested.
    #[tokio::test]
    async fn a_near_miss_lists_the_components_that_share_its_words() {
        let router = A2uiRouter::new();
        let listing = describe(&router, None).await;
        let matches = |answer: &Value| -> Vec<String> {
            let mut found: Vec<String> = answer["matches"]
                .as_array()
                .expect("a near miss lists its matches")
                .iter()
                .map(|name| name.as_str().unwrap().to_owned())
                .collect();
            found.sort();
            found
        };
        for (asked, expected) in [
            ("Chart", &["BarChart", "LineChart"][..]),
            (
                "Plot",
                &[
                    "KaplanMeierPlot",
                    "ManhattanPlot",
                    "ScatterPlot",
                    "VolcanoPlot",
                ],
            ),
            ("network graph", &["NetworkGraph", "PipelineGraph"]),
            ("linechart", &["LineChart"]),
            ("Heat map", &["Heatmap"]),
            ("Picker", &[]),
            ("Pie", &[]),
        ] {
            let answer = describe(&router, Some(asked)).await;
            assert_eq!(matches(&answer), expected, "{asked}");
            assert!(
                answer.get("schema").is_none(),
                "{asked} stood in for a component"
            );
            assert!(answer.get("component").is_none(), "{asked}");
            assert_eq!(answer["components"], listing["components"], "{asked}");
            assert_eq!(answer["example"], listing["example"], "{asked}");
            assert!(
                answer["note"].as_str().unwrap().contains("exact"),
                "{asked}"
            );
        }
        // The closest name comes first.
        let bar = describe(&router, Some("bar chart")).await;
        assert_eq!(bar["matches"][0], "BarChart");
        assert!(bar["matches"]
            .as_array()
            .unwrap()
            .contains(&json!("LineChart")));
        // The asked text never comes back, only names from the catalog.
        let echoed = describe(&router, Some("Chart private_test")).await;
        assert_eq!(matches(&echoed), ["BarChart", "LineChart"]);
        assert!(!echoed.to_string().contains("private_test"));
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
        assert_eq!(FigureKind::ALL.len(), 34);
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
