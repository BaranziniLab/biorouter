//! What the two `detached_turn_reach_*` binaries share: a chat, and a stub model
//! server that counts what it is sent.
//!
//! The daemon rebuilds a chat's model from its row before a detached turn, so the
//! models here are real Ollama instances on a stub. [`PRIVATE`] runs on this
//! computer and is private; [`PUBLIC`] is a cloud tag, which is public.

// Each of the two binaries uses part of this.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use biorouter::config::with_config_overrides;
use biorouter::conversation::message::Message;
use biorouter::execution::manager::AgentManager;
use biorouter::model::ModelConfig;
use biorouter::privacy::SessionClassification;
use biorouter::providers::base::Provider;
use biorouter::session::extension_data::{EnabledExtensionsState, ExtensionState};
use biorouter::session::SessionType;
use biorouter_server::state::AppState;
use serde_json::json;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub const PRIVATE: &str = "stub-model";
pub const PUBLIC: &str = "stub-model:cloud";

/// A model server that answers every chat request with one word.
pub async fn stub_model_server() -> MockServer {
    let stub = MockServer::start().await;
    let reply = json!({
        "model": PRIVATE,
        "message": { "role": "assistant", "content": "ready" },
        "done": true,
        "done_reason": "stop",
        "prompt_eval_count": 20_000,
        "eval_count": 1
    });
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/x-ndjson")
                .set_body_string(format!("{reply}\n")),
        )
        .mount(&stub)
        .await;
    stub
}

/// How many requests that carry a conversation reached the stub.
pub async fn asked(stub: &MockServer) -> usize {
    stub.received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| matches!(request.url.path(), "/api/chat" | "/v1/chat/completions"))
        .count()
}

/// The stub as the address of Ollama, with `model` as the configured default.
pub fn configured(stub: &MockServer, model: &str) -> HashMap<String, String> {
    HashMap::from([
        ("BIOROUTER_PROVIDER".to_string(), "ollama".to_string()),
        ("BIOROUTER_MODEL".to_string(), model.to_string()),
        ("OLLAMA_HOST".to_string(), stub.uri()),
    ])
}

pub async fn model_on(stub: &MockServer, model: &str) -> Arc<dyn Provider> {
    with_config_overrides(
        configured(stub, model),
        biorouter::providers::create("ollama", ModelConfig::new_or_fail(model)),
    )
    .await
    .unwrap()
}

/// A chat marked public that loads no extension and records no model.
pub async fn chat(state: &Arc<AppState>, dir: &std::path::Path, label: &str) -> String {
    let id = state
        .session_manager()
        .create_session(dir.to_path_buf(), label.to_string(), SessionType::User)
        .await
        .unwrap()
        .id;
    let mut row = state
        .session_manager()
        .get_session(&id, false)
        .await
        .unwrap();
    EnabledExtensionsState::new(Vec::new())
        .to_extension_data(&mut row.extension_data)
        .unwrap();
    state
        .session_manager()
        .update(&id)
        .extension_data(row.extension_data)
        .apply()
        .await
        .unwrap();
    id
}

/// Bind a model to the chat, live and in its row, as a switch does.
pub async fn bind(state: &Arc<AppState>, id: &str, stub: &MockServer, model: &str) {
    let agent = state.get_agent(id.to_string()).await.unwrap();
    agent
        .update_provider(model_on(stub, model).await, id)
        .await
        .unwrap();
}

/// Nothing ran and nothing was written: no turn, no message, no mark, no model,
/// and nothing sent.
pub async fn assert_untouched(
    state: &Arc<AppState>,
    id: &str,
    stub: &MockServer,
    provider: Option<&str>,
) {
    assert!(!state.is_turn_active(id), "a turn is running");
    // Long enough for a turn that was started by mistake to reach its model.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let row = state.session_manager().get_session(id, true).await.unwrap();
    assert_eq!(asked(stub).await, 0, "the model was asked");
    assert_eq!(row.conversation.unwrap().messages().len(), 0);
    assert_eq!(row.privacy_tier, SessionClassification::Public);
    assert_eq!(row.provider_name.as_deref(), provider);
}

pub async fn has_live_agent(id: &str) -> bool {
    AgentManager::instance()
        .await
        .unwrap()
        .peek_agent(id)
        .await
        .is_some()
}

pub async fn turn_ends(state: &Arc<AppState>, id: &str) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while state.is_turn_active(id) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the turn did not end within a minute");
}

/// `POST /reply` with a new turn, holding the daemon secret alone or with
/// `header` beside it.
pub async fn reply(
    state: &Arc<AppState>,
    id: &str,
    header: Option<(&str, &str)>,
) -> (StatusCode, String) {
    let response = open_reply(state, id, header, json!({})).await;
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// The response of a `POST /reply` whose body has the fields of `more` as well.
pub async fn open_reply(
    state: &Arc<AppState>,
    id: &str,
    header: Option<(&str, &str)>,
    more: serde_json::Value,
) -> axum::response::Response {
    let mut request = Request::post("/reply").header("content-type", "application/json");
    if let Some((name, value)) = header {
        request = request.header(name, value);
    }
    let message = Message::user().with_text("hello");
    let mut body = json!({ "session_id": id, "user_message": message });
    body.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    biorouter_server::routes::reply::routes(state.clone())
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

/// Hold the chat's next turn where it waits for the chat's extensions, which is
/// after the turn has started and before Gate B asks about its model. The turn goes
/// on when the sender is used or dropped.
pub async fn hold_the_turn(state: &Arc<AppState>, id: &str) -> tokio::sync::oneshot::Sender<()> {
    let (release, held) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let _ = held.await;
        Vec::new()
    });
    state.set_extension_loading_task(id.to_string(), task).await;
    release
}

/// Record a model in the chat's row and bind nothing.
pub async fn record(state: &Arc<AppState>, id: &str, model: &str) {
    state
        .session_manager()
        .update(id)
        .provider_name("ollama")
        .model_config(ModelConfig::new_or_fail(model))
        .apply()
        .await
        .unwrap();
}

pub async fn discard(state: &Arc<AppState>, id: &str) {
    state.clear_cached_agents().await;
    let _ = state.session_manager().delete_session(id).await;
}
