//! The tool row's Undo on a daemon that holds NO user-action key: a `biorouter serve` page,
//! which cannot prove a person clicked (agent-settings design, "Undo and the journal").
//!
//! Such a page may make a reverse the chat could make by itself, and nothing more: a reverse
//! that would need a card is refused with the place to change it.
//!
//! Its own binary because the installed digest is a process-global `OnceLock`
//! (`settings_undo_route.rs` installs one).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::config::Config;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const TEST_SECRET: &str = "settings-undo-keyless-secret";

/// The route behind the same `check_token` the daemon installs.
fn app(state: Arc<AppState>) -> axum::Router {
    biorouter_server::routes::settings::routes(state).layer(axum::middleware::from_fn_with_state(
        TEST_SECRET.to_string(),
        biorouter_server::auth::check_token,
    ))
}

async fn undo(state: &Arc<AppState>, chat: &str, change: &str) -> (StatusCode, String) {
    let builder = Request::builder()
        .method("POST")
        .uri(format!("/sessions/{chat}/settings/changes/{change}/undo"))
        .header("X-Secret-Key", TEST_SECRET);
    let response = app(state.clone())
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn chat(state: &Arc<AppState>) -> String {
    state
        .session_manager()
        .create_session(
            std::env::temp_dir().join("settings_undo_route"),
            "Settings undo fixture".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id
}

fn stored(key: &str) -> Option<Value> {
    Config::global().all_values().ok()?.get(key).cloned()
}

/// A setting's value as Settings shows it.
fn shown(id: &str) -> Value {
    biorouter::settings::appliers::config_value(
        biorouter::settings::registry().entry(id).unwrap(),
        Config::global(),
    )
}

async fn change(chat: &str, id: &str, value: Value) -> String {
    let outcome = host::get()
        .expect("the daemon's settings host is installed")
        .set(
            chat,
            &[ChangeAsked {
                id: id.to_string(),
                value,
            }],
            &|_| false,
            None,
        )
        .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    outcome.applied[0].change_id.clone()
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_keyless_page_makes_only_the_reverses_the_chat_could_make_itself() {
    // As `biorouterd agent` publishes it at startup when it was handed no key.
    biorouter::pending_user_action::set_user_proof_available(false);
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), true);
    let mine = chat(&state).await;
    let tabs_before = shown("general.never_open_tabs");

    // Direct both ways: the page's Undo applies it.
    let tabs = change(
        &mine,
        "general.never_open_tabs",
        json!(!tabs_before.as_bool().unwrap()),
    )
    .await;
    let (status, body) = undo(&state, &mine, &tabs).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(shown("general.never_open_tabs"), tabs_before);

    // Tightening was direct; its reverse loosens approvals, which needs the person.
    let mode = change(&mine, "approvals.mode", json!("approve")).await;
    let (status, body) = undo(&state, &mine, &mode).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.starts_with("Undoing this needs your approval, which this page can't give."),
        "{body}"
    );
    assert_eq!(stored("BIOROUTER_MODE"), Some(json!("approve")));

    state.session_manager().delete_session(&mine).await.unwrap();
}
