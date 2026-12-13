//! A provider can reuse a call ID. A click on a stopped reply may first reach
//! the daemon only after the next reply has parked another identical call.

use super::{approval_relay, routes, AppState, Permission};
use crate::routes::session::diverge_tests::{install_test_user_action_key, TEST_USER_ACTION_KEY};
use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use biorouter::agents::extension_manager::resolve_bundled_extension;
use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::{BioRouterMode, PermissionManager};
use biorouter::conversation::message::{ActionRequiredData, Message, MessageContent};
use biorouter::model::ModelConfig;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::{EnabledExtensionsState, ExtensionState, SessionManager, SessionType};
use biorouter::session_events::{subscribe, SessionBusEvent};
use futures::stream::BoxStream;
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, Tool};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const PROVIDER_ID: &str = "call_0";
const TOOL: &str = "skills__searchSkills";
const MODEL: &str = "approval-fixture";

#[derive(Default)]
struct RepeatingProvider(AtomicUsize);

#[async_trait::async_trait]
impl Provider for RepeatingProvider {
    fn get_name(&self) -> &str {
        MODEL
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            MODEL,
            "Fixture",
            "Synthetic provider",
            MODEL,
            vec![],
            "",
            vec![],
        )
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail(MODEL)
    }

    async fn complete_with_model(
        &self,
        _model: &ModelConfig,
        _system: &str,
        _messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        // Auxiliary calls (such as title generation) never consume a turn.
        let message = if tools.iter().any(|tool| tool.name.as_ref() == TOOL)
            && self.0.fetch_add(1, Ordering::Relaxed) < 2
        {
            Message::assistant().with_tool_request(
                PROVIDER_ID,
                Ok(CallToolRequestParams {
                    name: TOOL.into(),
                    arguments: Some(rmcp::object!({"query": "approval fixture"})),
                    task: None,
                    meta: None,
                }),
            )
        } else {
            Message::assistant().with_text("Finished")
        };
        Ok((
            message,
            ProviderUsage::new(MODEL.into(), Usage::new(Some(1), Some(1), Some(2))),
        ))
    }
}

async fn at_card<'a>(
    agent: &'a Agent,
    session_id: &str,
    parent: Option<&str>,
    turn: &str,
) -> (
    BoxStream<'a, anyhow::Result<AgentEvent>>,
    String,
    approval_relay::AskKey,
) {
    let mut observer = parent.map(subscribe);
    let mut stream = agent
        .reply(
            Message::user().with_text(turn),
            SessionConfig {
                id: session_id.into(),
                schedule_id: None,
                max_turns: Some(3),
                max_tool_calls: None,
                budget: None,
                retry_config: None,
                reasoning_effort: None,
            },
            Some(CancellationToken::new()),
        )
        .await
        .unwrap();
    let mut key = None;
    while let Some(event) = stream.next().await {
        let AgentEvent::Message(message) = event.unwrap() else {
            continue;
        };
        for content in &message.content {
            if let Some(request) = content.as_tool_request() {
                assert_eq!(request.id, PROVIDER_ID);
                key = approval_relay::AskKey::for_request(request);
            }
            let MessageContent::ActionRequired(action) = content else {
                continue;
            };
            let ActionRequiredData::ToolConfirmation { id, tool_name, .. } = &action.data else {
                panic!("expected a tool confirmation");
            };
            assert_eq!(tool_name, TOOL);
            assert!(message.is_user_visible() && !message.is_agent_visible());
            assert!(agent.has_pending_confirmation(id));
            if let Some(bus) = observer.as_mut() {
                let SessionBusEvent::Agent(AgentEvent::Message(copy)) = bus.try_recv().unwrap()
                else {
                    panic!("the parent must receive a relayed card");
                };
                assert_eq!(copy.content, message.content);
            }
            return (
                stream,
                id.clone(),
                key.expect("the provider request precedes its card"),
            );
        }
    }
    panic!("reply ended before the {turn} approval");
}

fn click(surface: &str, id: &str, action: &str) -> Request<Body> {
    Request::post("/action-required/tool-confirmation")
        .header("Content-Type", "application/json")
        .header("X-User-Action", TEST_USER_ACTION_KEY)
        .body(Body::from(
            json!({"id": id, "action": action, "sessionId": surface}).to_string(),
        ))
        .unwrap()
}

async fn post_click(app: &Router, request: Request<Body>) -> Value {
    assert!(biorouter_server::auth::is_user_action(request.headers()));
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap()
}

async fn exercise(kind: SessionType) {
    install_test_user_action_key();
    let state = AppState::new().await.unwrap();
    let app = routes(Arc::clone(&state));
    let workspace = tempfile::tempdir().unwrap();
    let store = state.session_manager();
    let parent = if kind == SessionType::SubAgent {
        Some(
            store
                .create_session(workspace.path().into(), "Parent".into(), SessionType::User)
                .await
                .unwrap()
                .id,
        )
    } else {
        None
    };
    let mut chat = store
        .create_session(workspace.path().into(), "Approval fixture".into(), kind)
        .await
        .unwrap();
    let skills = resolve_bundled_extension("skills")
        .unwrap()
        .into_config("Fixture".into());
    EnabledExtensionsState::new(vec![skills.clone()])
        .to_extension_data(&mut chat.extension_data)
        .unwrap();
    store
        .update(&chat.id)
        .parent_session_id(parent.clone())
        .extension_data(chat.extension_data)
        .apply()
        .await
        .unwrap();

    let permissions = Arc::new(PermissionManager::new(workspace.path().join("permissions")));
    let agent = Arc::new(Agent::with_config(
        AgentConfig::new(
            Arc::new(SessionManager::instance()),
            Arc::clone(&permissions),
            None,
            BioRouterMode::Approve,
        )
        .with_project_hooks(false),
    ));
    agent
        .update_provider(Arc::new(RepeatingProvider::default()), &chat.id)
        .await
        .unwrap();
    agent.add_extension(skills).await.unwrap();
    state
        .agent_manager
        .register_agent(chat.id.clone(), Arc::clone(&agent))
        .await;

    let surface = parent.as_deref().unwrap_or(&chat.id);
    let (first, old_id, old_key) = at_card(&agent, &chat.id, parent.as_deref(), "First").await;
    let delayed = click(surface, &old_id, "always_allow");
    drop(first);

    let (mut second, new_id, key) = at_card(&agent, &chat.id, parent.as_deref(), "Retry").await;
    assert_eq!(key, old_key);
    // No earlier HTTP request was in flight. Guarding only the time between
    // the route's lookup and delivery cannot protect this second prompt.
    let stale = post_click(&app, delayed).await;
    assert_eq!(stale["status"], "unknown");
    assert!(stale.get("dismissed").is_none());
    assert_ne!(old_id, new_id);
    assert!(agent.has_pending_confirmation(&new_id));
    let dir = chat.working_dir.to_string_lossy();
    assert_eq!(approval_relay::remembered(surface, &dir, &key), None);

    let current = post_click(&app, click(surface, &new_id, "deny")).await;
    assert_eq!(current["status"], "delivered");
    if parent.is_some() {
        assert_eq!(current["dismissed"], json!([chat.id]));
    }

    let mut denied = false;
    while let Some(event) = second.next().await {
        if let AgentEvent::Message(message) = event.unwrap() {
            for response in message
                .content
                .iter()
                .filter_map(MessageContent::as_tool_response)
            {
                assert_eq!(response.id, PROVIDER_ID);
                assert_eq!(response.tool_result.as_ref().unwrap().is_error, Some(true));
                denied = true;
            }
        }
    }
    assert!(
        denied,
        "the live card's refusal must answer the provider call"
    );
    assert_eq!(permissions.get_user_permission(TOOL), None);
    if parent.is_some() {
        assert_eq!(
            approval_relay::remembered(surface, &dir, &key),
            Some(Permission::DenyOnce)
        );
    }
    state
        .agent_manager
        .deregister_agent_if_same(&chat.id, &agent)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn stale_post_cannot_decide_a_reused_provider_id() {
    if crate::test_sandbox::in_a_process_of_its_own() {
        tokio::time::timeout(Duration::from_secs(45), exercise(SessionType::User))
            .await
            .expect("the fresh origin card must release the reply");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn stale_parent_post_cannot_decide_a_reused_provider_id() {
    if crate::test_sandbox::in_a_process_of_its_own() {
        tokio::time::timeout(Duration::from_secs(45), exercise(SessionType::SubAgent))
            .await
            .expect("the fresh relayed card must release the child reply");
    }
}
