//! The tool row's Undo, `POST /sessions/{id}/settings/changes/{change}/undo`, on a daemon that
//! holds a user-action key, as the desktop's does (agent-settings design, "Undo and the
//! journal").
//!
//! The person's click carries the proof, and the click is the approval: a reverse that would
//! need a card from the chat applies without one. A caller holding only the secret is refused,
//! an id another chat made answers as though it did not exist, and the chat gains a note so the
//! model does not set it again.
//!
//! Its own binary because the installed digest is a process-global `OnceLock`
//! (`settings_undo_no_user_key.rs` installs none).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::config::Config;
use biorouter::conversation::message::MessageContent;
use biorouter::pending_user_action::PendingUserActions;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked};
use biorouter_server::routes::settings::{NO_SUCH_CHANGE, UNDO_NEEDS_USER};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const TEST_SECRET: &str = "settings-undo-secret";
const USER_KEY: &str = "settings-undo-user-action-key";

fn install_the_desktop_key() {
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("X-User-Action", USER_KEY.parse().unwrap());
    assert!(
        biorouter_server::auth::is_user_action(&headers),
        "the digest did not take, so every positive arm below would be measuring a refusal"
    );
}

/// The route behind the same `check_token` the daemon installs.
fn app(state: Arc<AppState>) -> axum::Router {
    biorouter_server::routes::settings::routes(state).layer(axum::middleware::from_fn_with_state(
        TEST_SECRET.to_string(),
        biorouter_server::auth::check_token,
    ))
}

async fn undo(
    state: &Arc<AppState>,
    chat: &str,
    change: &str,
    proof: bool,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("/sessions/{chat}/settings/changes/{change}/undo"))
        .header("X-Secret-Key", TEST_SECRET);
    if proof {
        builder = builder.header("X-User-Action", USER_KEY);
    }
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

/// A setting's value as Settings shows it. An Undo writes back the value the chat saw, which is
/// the default when nothing was stored, so the file may gain the default where it held nothing.
fn shown(id: &str) -> Value {
    biorouter::settings::appliers::config_value(
        biorouter::settings::registry().entry(id).unwrap(),
        Config::global(),
    )
}

async fn last_text(state: &Arc<AppState>, chat: &str) -> String {
    let session = state
        .session_manager()
        .get_session(chat, true)
        .await
        .unwrap();
    let messages = session
        .conversation
        .map(|c| c.messages().clone())
        .unwrap_or_default();
    messages
        .last()
        .and_then(|message| {
            message.content.iter().find_map(|content| match content {
                MessageContent::Text(text) => Some(text.text.clone()),
                _ => None,
            })
        })
        .unwrap_or_default()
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
async fn only_the_persons_click_undoes_and_only_in_its_own_chat() {
    install_the_desktop_key();
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), true);
    let mine = chat(&state).await;
    let theirs = chat(&state).await;
    let before = shown("approvals.max_turns");

    let id = change(&mine, "approvals.max_turns", json!(40)).await;
    assert_eq!(stored("BIOROUTER_MAX_TURNS"), Some(json!(40)));

    // The secret alone is what a model with a shell holds: refused, nothing moves.
    let (status, body) = undo(&state, &mine, &id, false).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, UNDO_NEEDS_USER);
    assert_eq!(stored("BIOROUTER_MAX_TURNS"), Some(json!(40)));

    // Another chat's row, or an id that is not one, answers as though it did not exist.
    let (status, body) = undo(&state, &theirs, &id, true).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::NOT_FOUND, NO_SUCH_CHANGE)
    );
    let (status, body) = undo(&state, &mine, "not-a-change", true).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::NOT_FOUND, NO_SUCH_CHANGE)
    );
    assert_eq!(stored("BIOROUTER_MAX_TURNS"), Some(json!(40)));

    // The click: reverted, and the chat holds the note.
    let (status, body) = undo(&state, &mine, &id, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    let note = answer["note"].as_str().unwrap().to_string();
    assert!(note.starts_with("Undone: Max turns is back to"), "{note}");
    assert_eq!(answer["noted"], json!(true));
    assert_eq!(shown("approvals.max_turns"), before);
    assert_eq!(last_text(&state, &mine).await, note);

    // Once.
    let (status, body) = undo(&state, &mine, &id, true).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body, "That change was already undone.");

    for chat in [mine, theirs] {
        state.session_manager().delete_session(&chat).await.unwrap();
    }
}

/// The chat tightened approvals; undoing that loosens them, which the chat could only do with a
/// card. The person's click on Undo is that approval, so no card is raised.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_click_is_the_approval_for_a_loosening_reverse() {
    install_the_desktop_key();
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), true);
    let mine = chat(&state).await;
    let before = shown("approvals.mode");

    let id = change(&mine, "approvals.mode", json!("approve")).await;
    assert_eq!(stored("BIOROUTER_MODE"), Some(json!("approve")));

    let (status, body) = undo(&state, &mine, &id, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !PendingUserActions::global().has_pending_in_session(&mine),
        "the Undo raised a card the click had already answered"
    );
    assert_eq!(shown("approvals.mode"), before);

    state.session_manager().delete_session(&mine).await.unwrap();
}
