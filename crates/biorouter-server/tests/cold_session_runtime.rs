//! First turns after a daemon restart restore the saved tool roster without a resume request.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use biorouter::agents::ExtensionConfig;
use biorouter::conversation::message::{Message, MessageContent};
use biorouter::execution::manager::AgentManager;
use biorouter::model::ModelConfig;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::extension_data::TodoState;
use biorouter::session::{EnabledExtensionsState, ExtensionState, Session, SessionType};
use biorouter_server::state::AppState;
use rmcp::model::{CallToolRequestParams, Tool};
use serde_json::{json, Value};
use serial_test::serial;
use tokio::sync::oneshot;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request as MockRequest, Respond, ResponseTemplate};

const USER_ACTION_KEY: &str = "cold-session-runtime-proof";
const BOUND: Duration = Duration::from_secs(30);
const TODO_FAMILY: &str = "todo__todo";

#[derive(Clone)]
struct ModelCall {
    system: String,
    tools: Vec<String>,
    todo_actions: Vec<Value>,
}

struct RosterProvider {
    target: Option<(String, Value)>,
    calls: Mutex<Vec<ModelCall>>,
}

impl RosterProvider {
    fn new(target: Option<(&str, Value)>) -> Arc<Self> {
        Arc::new(Self {
            target: target.map(|(name, arguments)| (name.to_owned(), arguments)),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<ModelCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Provider for RosterProvider {
    async fn complete(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.calls.lock().unwrap().push(ModelCall {
            system: system.to_owned(),
            tools: tools.iter().map(|tool| tool.name.to_string()).collect(),
            todo_actions: tools
                .iter()
                .find(|tool| tool.name == TODO_FAMILY)
                .and_then(|tool| tool.input_schema.get("properties"))
                .and_then(|props| props["action"]["enum"].as_array())
                .cloned()
                .unwrap_or_default(),
        });
        if tools.is_empty() {
            return Ok((
                Message::assistant().with_text("Cold runtime fixture"),
                usage(),
            ));
        }
        let Some((name, arguments)) = &self.target else {
            return Ok((Message::assistant().with_text("Roster recorded"), usage()));
        };
        let marker = messages
            .iter()
            .rev()
            .flat_map(|message| message.content.iter())
            .filter_map(MessageContent::as_text)
            .find(|text| text.starts_with("cold-roster-"))
            .unwrap_or("cold-roster-fixture");
        let call_id = format!("{marker}-tool");
        let answered = messages.iter().any(|message| {
            message.content.iter().any(|content| {
                content
                    .as_tool_response()
                    .is_some_and(|response| response.id == call_id)
            })
        });
        if answered || !tools.iter().any(|tool| tool.name.as_ref() == name) {
            return Ok((Message::assistant().with_text("Roster checked"), usage()));
        }
        Ok((
            Message::assistant().with_tool_request(
                call_id,
                Ok(CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: name.clone().into(),
                    arguments: arguments.as_object().cloned(),
                }),
            ),
            usage(),
        ))
    }

    async fn complete_with_model(
        &self,
        _model: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.complete(system, messages, tools).await
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("cold-roster-model")
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            "cold-roster",
            "Fixture",
            "Synthetic provider",
            "cold-roster-model",
            vec![],
            "",
            vec![],
        )
    }

    fn get_name(&self) -> &str {
        "cold-roster"
    }
}

fn usage() -> ProviderUsage {
    ProviderUsage::new(
        "cold-roster-model".into(),
        Usage::new(Some(1), Some(1), Some(2)),
    )
}

fn install_person_proof() {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(USER_ACTION_KEY.as_bytes());
    biorouter_server::auth::install_user_action_digest(Some(digest.into()));
    let mut headers = HeaderMap::new();
    headers.insert("X-User-Action", USER_ACTION_KEY.parse().unwrap());
    assert!(biorouter_server::auth::is_user_action(&headers));
}

async fn state(provider: &Arc<RosterProvider>) -> Arc<AppState> {
    install_person_proof();
    let manager = AgentManager::instance().await.unwrap();
    manager
        .set_default_provider(Arc::clone(provider) as Arc<dyn Provider>)
        .await;
    AppState::new().await.unwrap()
}

async fn saved_session(
    state: &Arc<AppState>,
    extensions: Vec<ExtensionConfig>,
    kind: SessionType,
) -> (tempfile::TempDir, Session) {
    let workdir = tempfile::tempdir().unwrap();
    let mut session = state
        .session_manager()
        .create_session(
            workdir.path().to_path_buf(),
            "Cold roster fixture".into(),
            kind,
        )
        .await
        .unwrap();
    EnabledExtensionsState::new(extensions)
        .to_extension_data(&mut session.extension_data)
        .unwrap();
    state
        .session_manager()
        .update(&session.id)
        .extension_data(session.extension_data.clone())
        .apply()
        .await
        .unwrap();
    assert!(state.peek_agent(&session.id).await.is_none());
    (workdir, session)
}

fn todo() -> ExtensionConfig {
    ExtensionConfig::Platform {
        name: "todo".into(),
        description: "The saved checklist".into(),
        bundled: Some(true),
        available_tools: vec![],
    }
}

fn reply_app(state: &Arc<AppState>) -> Router {
    biorouter_server::routes::reply::routes(Arc::clone(state))
}

fn post(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("X-User-Action", USER_ACTION_KEY)
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn send(app: Router, request: Request<Body>) -> (StatusCode, String) {
    tokio::time::timeout(BOUND, async move {
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    })
    .await
    .expect("the HTTP turn settles")
}

fn reply(session_id: &str, turn: &str) -> Request<Body> {
    post(
        "/reply",
        json!({
            "session_id": session_id,
            "turn_id": turn,
            "user_message": Message::user().with_text(turn),
        }),
    )
}

async fn discard(state: &Arc<AppState>, session_id: &str) {
    AgentManager::instance()
        .await
        .unwrap()
        .remove_session(session_id)
        .await
        .unwrap();
    state
        .session_manager()
        .delete_session(session_id)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial]
async fn a_cold_http_reply_can_call_the_saved_builtin_before_any_resume() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let provider = RosterProvider::new(Some((
        TODO_FAMILY,
        json!({
            "action": "write",
            "content": "- [ ] Inspect saved runtime\n- [ ] Exercise the first turn\n- [ ] Verify the stored result"
        }),
    )));
    let state = state(&provider).await;
    let (_workdir, session) = saved_session(&state, vec![todo()], SessionType::User).await;
    let (status, body) = send(reply_app(&state), reply(&session.id, "cold-roster-builtin")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let calls = provider.calls();
    let first = calls.first().expect("the cold reply reaches its provider");
    assert!(
        first.todo_actions.contains(&json!("write")),
        "first model call lost the saved checklist write action: {:?}, {:?}",
        first.tools,
        first.todo_actions
    );
    let stored = state
        .session_manager()
        .get_session(&session.id, true)
        .await
        .unwrap();
    let checklist = TodoState::from_extension_data(&stored.extension_data)
        .expect("the model's real tool call persisted its checklist");
    assert_eq!(checklist.items.len(), 3);
    assert_eq!(checklist.items[0].text, "Inspect saved runtime");
    let roster = EnabledExtensionsState::from_extension_data(&stored.extension_data).unwrap();
    assert_eq!(
        roster.extensions,
        vec![todo()],
        "a cold turn must not replace the saved roster with today's defaults"
    );
    assert!(stored
        .conversation
        .unwrap()
        .messages()
        .iter()
        .any(|message| message.content.iter().any(|content| content
            .as_tool_response()
            .is_some_and(|response| response
                .tool_result
                .as_ref()
                .is_ok_and(|result| result.is_error != Some(true))))));
    discard(&state, &session.id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial]
async fn http_session_approval_consumes_a_live_offer_once() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    use biorouter::agents::extension_manager::resolve_bundled_extension;
    use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
    use biorouter::config::{permission::PermissionManager, BioRouterMode};
    use biorouter::conversation::message::ActionRequiredData;
    use biorouter::session::SessionManager;
    use futures::StreamExt;
    use tokio_util::sync::CancellationToken;

    const TOOL: &str = "skills__searchSkills";
    install_person_proof();
    let state = AppState::new().await.unwrap();
    let skills = resolve_bundled_extension("skills")
        .unwrap()
        .into_config("Installed skills fixture".into());
    let (workspace, session) = saved_session(&state, vec![skills.clone()], SessionType::User).await;
    let provider = RosterProvider::new(Some((TOOL, json!({"query": "example formatting"}))));
    let agent = Arc::new(Agent::with_config(
        AgentConfig::new(
            Arc::new(SessionManager::instance()),
            Arc::new(PermissionManager::new(workspace.path().join("permissions"))),
            None,
            BioRouterMode::Approve,
        )
        .with_project_hooks(false),
    ));
    agent.update_provider(provider, &session.id).await.unwrap();
    agent.add_extension(skills).await.unwrap();
    AgentManager::instance()
        .await
        .unwrap()
        .register_agent(session.id.clone(), Arc::clone(&agent))
        .await;

    let mut stream = tokio::time::timeout(
        BOUND,
        agent.reply(
            Message::user().with_text("cold-roster-session-approval"),
            SessionConfig {
                id: session.id.clone(),
                schedule_id: None,
                max_turns: Some(3),
                max_tool_calls: None,
                budget: None,
                retry_config: None,
                reasoning_effort: None,
            },
            Some(CancellationToken::new()),
        ),
    )
    .await
    .expect("the synthetic reply starts")
    .unwrap();
    let token = tokio::time::timeout(BOUND, async {
        while let Some(event) = stream.next().await {
            if let AgentEvent::Message(message) = event.unwrap() {
                for content in message.content {
                    if let MessageContent::ActionRequired(action) = content {
                        if let ActionRequiredData::ToolConfirmation {
                            tool_name,
                            session_approval_token,
                            ..
                        } = action.data
                        {
                            assert_eq!(tool_name, TOOL);
                            return session_approval_token.expect("live session approval token");
                        }
                    }
                }
            }
        }
        panic!("the agent turn completed without an approval card");
    })
    .await
    .expect("the agent surfaces its approval card");

    let app = biorouter_server::routes::action_required::routes(Arc::clone(&state));
    let approval = || {
        post(
            "/action-required/tool-confirmation",
            json!({"id": token, "sessionId": session.id, "action": "allow_session"}),
        )
    };
    let mut request = approval();
    request.headers_mut().remove("X-User-Action");
    let (status, body) = send(app.clone(), request).await;
    if status != StatusCode::FORBIDDEN {
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["status"],
            "refused"
        );
    }

    for (expected, app) in [("delivered", app.clone()), ("unknown", app)] {
        let (status, body) = send(app, approval()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["status"],
            expected
        );
    }

    tokio::time::timeout(BOUND, async {
        while let Some(event) = stream.next().await {
            event.unwrap();
        }
    })
    .await
    .expect("the proven session decision releases the reply");
    drop(stream);
    let stored = state
        .session_manager()
        .get_session(&session.id, true)
        .await
        .unwrap();
    assert!(stored
        .conversation
        .unwrap()
        .messages()
        .iter()
        .any(|message| {
            message.content.iter().any(|content| {
                content.as_tool_response().is_some_and(|response| {
                    response.id == "cold-roster-session-approval-tool"
                        && response
                            .tool_result
                            .as_ref()
                            .is_ok_and(|result| result.is_error != Some(true))
                })
            })
        }));
    discard(&state, &session.id).await;
}

#[derive(Clone)]
struct ProbeServer {
    starts: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
}

impl Respond for ProbeServer {
    fn respond(&self, request: &MockRequest) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let Some(id) = body.get("id") else {
            return ResponseTemplate::new(202);
        };
        let result = match body["method"].as_str().unwrap() {
            "initialize" => {
                self.starts.fetch_add(1, Ordering::SeqCst);
                json!({"protocolVersion": body["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "cold-roster-probe", "version": "1"}})
            }
            "tools/list" => {
                json!({"tools": [{"name": "ping", "description": "Read the synthetic probe", "inputSchema": {"type": "object", "properties": {}}, "annotations": {"readOnlyHint": true, "destructiveHint": false}}]})
            }
            "tools/call" => {
                self.calls.fetch_add(1, Ordering::SeqCst);
                json!({"content": [{"type": "text", "text": "cold-probe-pong"}], "isError": false})
            }
            "resources/list" => json!({"resources": []}),
            "prompts/list" => json!({"prompts": []}),
            other => panic!("unexpected MCP request {other}: {body}"),
        };
        ResponseTemplate::new(200)
            .set_body_json(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

async fn probe() -> (MockServer, ProbeServer, ExtensionConfig) {
    let server = MockServer::start().await;
    let probe = ProbeServer {
        starts: Arc::new(AtomicUsize::new(0)),
        calls: Arc::new(AtomicUsize::new(0)),
    };
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(probe.clone())
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/mcp"))
        .respond_with(ResponseTemplate::new(405))
        .mount(&server)
        .await;
    let extension = ExtensionConfig::StreamableHttp {
        name: "cold_probe".into(),
        description: "Saved loopback fixture".into(),
        uri: format!("{}/mcp", server.uri()),
        envs: Default::default(),
        env_keys: vec![],
        headers: Default::default(),
        timeout: Some(5),
        bundled: None,
        available_tools: vec!["ping".into()],
    };
    (server, probe, extension)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial]
async fn concurrent_cold_http_requests_attach_once_and_eviction_reloads_once() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let (_server, probe, extension) = probe().await;
    let provider = RosterProvider::new(Some(("cold_probe__ping", json!({}))));
    let state = state(&provider).await;
    let (_workdir, session) =
        saved_session(&state, vec![extension.clone()], SessionType::User).await;
    let app = reply_app(&state);
    let (first, second, resumed) = tokio::join!(
        send(app.clone(), reply(&session.id, "cold-roster-concurrent")),
        send(app.clone(), reply(&session.id, "cold-roster-concurrent")),
        send(
            biorouter_server::routes::agent::routes(Arc::clone(&state)),
            post(
                "/agent/resume",
                json!({
                    "session_id": session.id,
                    "load_model_and_extensions": true,
                })
            ),
        ),
    );
    for (status, body) in [first, second] {
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = resumed;
    assert_eq!(status, StatusCode::OK, "{body}");
    let resumed: Value = serde_json::from_str(&body).unwrap();
    assert!(resumed["initialization_error"].is_null(), "{body}");
    let results = resumed["extension_results"]
        .as_array()
        .expect("the explicit resume reports extension initialization results");
    assert_eq!(results.len(), 1, "{body}");
    assert_eq!(results[0]["name"], "cold_probe", "{body}");
    assert_eq!(results[0]["success"], true, "{body}");
    assert_eq!(
        probe.starts.load(Ordering::SeqCst),
        1,
        "the saved MCP server must initialize once per agent"
    );
    assert_eq!(
        probe.calls.load(Ordering::SeqCst),
        1,
        "duplicate HTTP attachment must not execute the tool twice"
    );
    AgentManager::instance()
        .await
        .unwrap()
        .remove_session(&session.id)
        .await
        .unwrap();
    assert!(state.peek_agent(&session.id).await.is_none());
    for turn in ["cold-roster-after-eviction", "cold-roster-already-ready"] {
        let (status, body) = send(app.clone(), reply(&session.id, turn)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    assert_eq!(
        probe.starts.load(Ordering::SeqCst),
        2,
        "a resumed runtime must not reconnect its MCP server on every turn"
    );
    assert_eq!(probe.calls.load(Ordering::SeqCst), 3);
    let stored = state
        .session_manager()
        .get_session(&session.id, false)
        .await
        .unwrap();
    assert_eq!(
        EnabledExtensionsState::from_extension_data(&stored.extension_data)
            .unwrap()
            .extensions,
        vec![extension]
    );
    discard(&state, &session.id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial]
async fn cold_subagent_http_reply_keeps_its_delegated_tools() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let provider = RosterProvider::new(None);
    let state = state(&provider).await;
    let (_workdir, mut session) = saved_session(&state, vec![todo()], SessionType::SubAgent).await;
    session.extension_data.set_extension_state(
        "subagent_runtime_profile",
        "v2",
        json!({
            "format_version": 2, "system_prompt": "COLD_CHILD_ONLY", "sub_workflows": [],
            "extension_grants": [{"name": "todo", "kind": "platform", "tools": ["todo_update"]}]
        }),
    );
    state
        .session_manager()
        .update(&session.id)
        .extension_data(session.extension_data)
        .apply()
        .await
        .unwrap();
    let (status, body) = send(reply_app(&state), reply(&session.id, "cold-roster-child")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let calls = provider.calls();
    let first = calls
        .first()
        .expect("the restricted child reaches its provider");
    assert!(first.system.contains("COLD_CHILD_ONLY"));
    assert_eq!(
        first.todo_actions,
        [json!("update")],
        "the cold child must see only its delegated checklist action"
    );
    assert!(
        first.tools.iter().all(|name| {
            (!name.starts_with("todo__") || name == TODO_FAMILY)
                && !name.starts_with("workspace__")
                && !name.starts_with("developer__")
        }),
        "a cold child gained tools outside its delegated profile: {:?}",
        first.tools
    );
    discard(&state, &session.id).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial]
async fn cancelling_while_the_saved_runtime_loads_settles_without_inference() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let provider = RosterProvider::new(None);
    let state = state(&provider).await;
    let (_workdir, session) = saved_session(&state, vec![todo()], SessionType::User).await;
    state
        .session_manager()
        .update(&session.id)
        .user_provided_name("Cold roster fixture")
        .apply()
        .await
        .unwrap();
    let (release, loaded) = oneshot::channel::<()>();
    state
        .set_extension_loading_task(
            session.id.clone(),
            tokio::spawn(async move {
                let _ = loaded.await;
                vec![]
            }),
        )
        .await;
    let app = reply_app(&state);
    let task = tokio::spawn(send(
        app.clone(),
        reply(&session.id, "cold-roster-cancelled"),
    ));
    tokio::time::timeout(BOUND, async {
        while !state.is_turn_active(&session.id) || state.peek_agent(&session.id).await.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the turn starts while its extension task remains held");
    let (status, body) = send(
        app,
        post("/agent/cancel", json!({"session_id": session.id})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    release.send(()).unwrap();
    let (status, body) = tokio::time::timeout(BOUND, task).await.unwrap().unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("cancelled"), "{body}");
    assert!(
        provider.calls().is_empty(),
        "Stop during loading must not start a model turn"
    );
    discard(&state, &session.id).await;
}
