//! The hidden repair is one fixed instruction. Serve page identity can
//! authorize it on a keyless daemon without conferring desktop authority.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::body::{to_bytes, Body};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::Router;
use biorouter::conversation::message::Message;
use biorouter::privacy::{ProviderTier, SessionClassification};
use biorouter::session::SessionType;
use biorouter_server::auth::{self, UserActionProof};
use biorouter_server::routes::reply::{routes, MessageEvent, TurnErrorScope};
use biorouter_server::routes::session_reach::{SESSION_INCARNATION_HEADER, SESSION_REACH_NO_KEY};
use biorouter_server::state::{AppState, TurnGuard};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const SECRET: &str = "fixture-daemon-secret";
const COOKIE: &str = "fixture-browser-token";
const PROOF: &str = "fixture-desktop-proof";
const REPAIR: &str = include_str!("../src/routes/artifact-repair.txt");
const UNTRUSTED: &str = "untrusted-preview-error";
const NEW: &str = "attempted-repair";
const HELD: &str = "held-turn";

// Both identities are process-wide OnceLocks. Each test enters its own
// throwaway process before installing either one.
async fn daemon(desktop: bool) -> (Arc<AppState>, Router) {
    auth::install_user_action_digest(
        desktop.then(|| <sha2::Sha256 as sha2::Digest>::digest(PROOF.as_bytes()).into()),
    );
    auth::install_served_operator(COOKIE.into(), ProviderTier::Public);
    biorouter_server::launch::record_launch_state(desktop);
    assert!(biorouter::privacy::privacy_tiers_enabled());
    assert_eq!(
        auth::user_action_proof(&HeaderMap::new()),
        if desktop {
            UserActionProof::Unproven
        } else {
            UserActionProof::NoKeyInstalled
        }
    );
    let state = AppState::new().await.unwrap();
    let app =
        routes(Arc::clone(&state)).layer(from_fn_with_state(SECRET.to_owned(), auth::check_token));
    (state, app)
}

async fn held_chat(state: &Arc<AppState>, kind: SessionType) -> TurnGuard {
    let chat = state
        .session_manager()
        .create_session(std::env::temp_dir(), "Repair fixture".into(), kind)
        .await
        .unwrap();
    state
        .try_begin_turn_idempotent(&chat.id, CancellationToken::new(), Some(HELD.into()))
        .unwrap()
}

fn repair() -> Value {
    json!({
        "id": "repair01",
        "created": 123,
        "role": "user",
        "content": [{"type": "text", "text": REPAIR}],
        "metadata": {"userVisible": false, "agentVisible": true}
    })
}

fn page(id: &str, turn: &str, message: Value) -> Request<Body> {
    Request::post("/reply")
        .header("content-type", "application/json")
        .header("x-secret-key", SECRET)
        .header("cookie", format!("biorouter_session={COOKIE}"))
        .header("sec-fetch-site", "same-origin")
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-dest", "empty")
        .body(Body::from(
            json!({
                "session_id": id, "turn_id": turn, "user_message": message
            })
            .to_string(),
        ))
        .unwrap()
}

async fn post(app: &Router, request: Request<Body>, expected: StatusCode) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected);
        let body = String::from_utf8(to_bytes(response.into_body(), 8192).await.unwrap().to_vec())
            .unwrap();
        assert!(!body.contains(UNTRUSTED));
        assert!(!body.contains("artifact render guardrail"));
        body
    })
    .await
    .expect("reply admission should need no provider")
}

// A different running turn is the first barrier *after* input validation.
// Its exact conflict proves admission here without ever invoking a model.
async fn reaches_turn_lock(app: &Router, request: Request<Body>, held: &TurnGuard) {
    let body = post(app, request, StatusCode::CONFLICT).await;
    let conflict: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(conflict["running_turn_id"], held.turn_id());
    assert_eq!(conflict["duplicate"], false);
}

async fn unchanged(state: &AppState, held: &TurnGuard) {
    let id = held.session_id();
    assert!(Arc::ptr_eq(
        &state.active_turn_stream(id).unwrap(),
        &held.stream()
    ));
    assert!(!state.knows_turn(id, NEW));
    assert!(state.peek_agent(id).await.is_none());
    let session = state.session_manager().get_session(id, true).await.unwrap();
    assert!(session.conversation.unwrap().is_empty());
}

#[tokio::test]
async fn served_page_cannot_replace_installed_desktop_proof() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let (state, app) = daemon(true).await;
    let held = held_chat(&state, SessionType::User).await;
    let request = || page(held.session_id(), NEW, repair());
    let unproven = request();
    assert!(auth::served_person_present(unproven.headers()));
    assert_eq!(
        auth::user_action_proof(unproven.headers()),
        UserActionProof::Unproven
    );
    post(&app, unproven, StatusCode::BAD_REQUEST).await;

    let mut desktop = request();
    desktop.headers_mut().remove("cookie");
    desktop
        .headers_mut()
        .insert("x-user-action", PROOF.parse().unwrap());
    assert_eq!(
        auth::user_action_proof(desktop.headers()),
        UserActionProof::Proven
    );
    reaches_turn_lock(&app, desktop, &held).await;
    unchanged(&state, &held).await;
}

#[tokio::test]
async fn served_page_cannot_replace_a_missing_desktop_key() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let (state, app) = daemon(false).await;
    biorouter_server::launch::record_launch_state(true);
    let held = held_chat(&state, SessionType::User).await;
    let request = page(held.session_id(), NEW, repair());
    assert!(auth::served_person_present(request.headers()));
    assert!(biorouter_server::launch::expected_a_user_action_key());
    assert_eq!(
        auth::user_action_proof(request.headers()),
        UserActionProof::NoKeyInstalled
    );
    post(&app, request, StatusCode::BAD_REQUEST).await;
    unchanged(&state, &held).await;
}

#[tokio::test]
async fn only_the_tokened_same_origin_page_can_send_the_exact_hidden_repair() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let (state, app) = daemon(false).await;
    let held = held_chat(&state, SessionType::User).await;
    let id = held.session_id();
    let request = || page(id, NEW, repair());
    assert!(auth::served_person_present(request().headers()));
    reaches_turn_lock(&app, request(), &held).await;

    let mut no_secret = request();
    no_secret.headers_mut().remove("x-secret-key");
    post(&app, no_secret, StatusCode::UNAUTHORIZED).await;

    let mut bearer_only = request();
    let mut cookie_only = request();
    for header in ["sec-fetch-site", "sec-fetch-mode", "sec-fetch-dest"] {
        bearer_only.headers_mut().remove(header);
        cookie_only.headers_mut().remove(header);
    }
    bearer_only.headers_mut().remove("cookie");
    post(&app, bearer_only, StatusCode::BAD_REQUEST).await;
    post(&app, cookie_only, StatusCode::BAD_REQUEST).await;

    let mut no_cookie = request();
    no_cookie.headers_mut().remove("cookie");
    post(&app, no_cookie, StatusCode::BAD_REQUEST).await;
    for (header, value) in [
        ("cookie", "biorouter_session=expired"),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-dest", "iframe"),
    ] {
        let mut other = request();
        other.headers_mut().insert(header, value.parse().unwrap());
        post(&app, other, StatusCode::BAD_REQUEST).await;
    }

    let mut altered = repair();
    altered["content"][0]["text"] = json!(format!("{REPAIR}\n{UNTRUSTED}"));
    let mut extra = repair();
    extra["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"text","text":UNTRUSTED}));
    let mut metadata = repair();
    metadata["content"][0]["_meta"] = json!({"detail":UNTRUSTED});
    let mut annotated = repair();
    annotated["content"][0]["annotations"] = json!({"audience":["assistant"]});
    let mut pinned = repair();
    pinned["metadata"]["pinned"] = json!(true);
    let mut assistant = repair();
    assistant["role"] = json!("assistant");
    for message in [altered, extra, metadata, annotated, pinned, assistant] {
        // Exercise the policy on valid wire messages, not JSON rejection.
        serde_json::from_value::<Message>(message.clone()).unwrap();
        post(&app, page(id, NEW, message), StatusCode::BAD_REQUEST).await;
    }
    unchanged(&state, &held).await;
}

#[tokio::test]
async fn repair_respects_session_reach_and_known_turn_attachments_are_read_only() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let (state, app) = daemon(false).await;
    let child = held_chat(&state, SessionType::SubAgent).await;
    let private = held_chat(&state, SessionType::User).await;
    state
        .session_manager()
        .update(private.session_id())
        .raise_privacy(SessionClassification::Private, "synthetic-private-chat")
        .apply()
        .await
        .unwrap();
    for turn in [NEW, HELD] {
        post(
            &app,
            page(child.session_id(), turn, repair()),
            StatusCode::FORBIDDEN,
        )
        .await;
        for id in [private.session_id(), "absent-chat"] {
            let body = post(&app, page(id, turn, repair()), StatusCode::FORBIDDEN).await;
            assert_eq!(body, SESSION_REACH_NO_KEY);
        }
    }
    unchanged(&state, &child).await;
    unchanged(&state, &private).await;

    let held = held_chat(&state, SessionType::User).await;
    let id = held.session_id();
    let mut stale = page(id, NEW, repair());
    let incarnation = state
        .session_manager()
        .session_incarnation(id)
        .await
        .unwrap()
        .unwrap();
    let replaced = if incarnation == 1 { "2" } else { "1" };
    stale
        .headers_mut()
        .insert(SESSION_INCARNATION_HEADER, replaced.parse().unwrap());
    post(&app, stale, StatusCode::NOT_FOUND).await;

    // A duplicate reads the held turn's log. Its mandatory message is ignored,
    // even if the very same placeholder could never start a new turn.
    let stream = held.stream();
    stream.publish(&MessageEvent::Error {
        turn_id: None,
        error: "Fixture terminal".into(),
        code: "fixture_terminal".into(),
        scope: TurnErrorScope::Internal,
        retryable: false,
        provider_kind: None,
    });
    let placeholder = json!(Message::user().with_text(UNTRUSTED).agent_only());
    post(
        &app,
        page(id, NEW, placeholder.clone()),
        StatusCode::BAD_REQUEST,
    )
    .await;
    for message in [repair(), placeholder] {
        let body = post(&app, page(id, HELD, message), StatusCode::OK).await;
        let replay: Value =
            serde_json::from_str(body.trim().strip_prefix("data: ").unwrap()).unwrap();
        assert_eq!(replay["code"], "fixture_terminal");
        assert_eq!(replay["turn_id"], held.turn_id());
        assert_eq!(replay["replay"], true);
        assert_eq!(replay["seq"], 0);
    }
    assert_eq!(stream.next_seq(), 1);
    unchanged(&state, &held).await;
}
