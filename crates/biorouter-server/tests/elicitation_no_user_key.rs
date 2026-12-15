//! A daemon that cannot tell a person from a program (`biorouter serve`) refuses every answer to a
//! question that holds the turn, so the question must never hold one: the view comes back at once
//! and is answered in the chat like any other.
//!
//! Its own test binary, because whether a person can be proven is a fact of the process.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;
use std::time::Duration;

use axum::{body::Body, http::Request, http::StatusCode};
use biorouter::action_required_manager::ActionRequiredManager;
use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::extension_manager::ExtensionManager;
use biorouter_server::state::AppState;
use serde_json::json;
use tower::ServiceExt;

#[tokio::test(flavor = "multi_thread")]
async fn a_keyless_daemon_never_holds_a_turn_for_an_answer() {
    // What `biorouterd agent` does when it was given no key.
    biorouter::pending_user_action::set_user_proof_available(false);
    let folder = tempfile::tempdir().unwrap().keep();
    let sessions = Arc::new(biorouter::session::SessionManager::new(folder.clone()));
    let kind = biorouter::session::session_manager::SessionType::User;
    let chat = sessions.create_session(folder, "keyless question".into(), kind);
    let chat = chat.await.unwrap().id;
    let provider = Arc::new(tokio::sync::Mutex::new(None));
    let manager = Arc::new(ExtensionManager::new(provider, sessions));
    let a2ui = json!({ "type": "builtin", "name": "a2ui", "description": "" });
    let a2ui: ExtensionConfig = serde_json::from_value(a2ui).unwrap();
    manager.add_extension(a2ui).await.unwrap();

    let ask = json!({
        "name": "a2ui__present_surface",
        "arguments": {
            "express": "root = Question(\"Which arm?\", [\"Stage II\", \"Stage III\"])",
            "wait": true
        }
    });
    let asked = async {
        let call = serde_json::from_value(ask).unwrap();
        let cap = biorouter::privacy::CallCapability::public_enforced();
        let running = manager.dispatch_tool_call(&chat, call, cap, Default::default());
        running.await.unwrap().result.await.unwrap()
    };
    let result = tokio::time::timeout(Duration::from_secs(30), asked)
        .await
        .expect("the call waited for an answer nobody can give");
    let content = serde_json::to_string(&result.content).unwrap();
    assert!(content.contains("application/vnd.a2ui+json"), "{content}");
    assert!(content.contains("No answer yet."), "{content}");
    assert!(ActionRequiredManager::global()
        .drain_requests(&chat)
        .is_empty());

    // And this is why: the one route an answer could take refuses it.
    let answer = json!({ "session_id": chat, "id": "any", "data": {} });
    let request = Request::post("/action-required/elicitation")
        .header("content-type", "application/json")
        .body(Body::from(answer.to_string()))
        .unwrap();
    let state = AppState::new().await.unwrap();
    let routes = biorouter_server::routes::action_required::routes(state);
    let refused = routes.oneshot(request).await.unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
}
