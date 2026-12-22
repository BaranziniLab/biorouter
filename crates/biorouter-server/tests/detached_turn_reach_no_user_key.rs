//! The daemon's own check on a turn one chat starts in another (issue #56), on a
//! daemon that holds no proof-of-user key.
//!
//! `workspace_send_prompt` and `workspace_open` ask before they get here. The
//! daemon asks again where the turn starts, on the reach it is handed, so a
//! caller that forgot to ask is refused as well: a caller that can reach only
//! public work may not start a turn that runs on a private model.
//!
//! ⚠ **Its own test binary**, for the reason `new_chat_no_user_key.rs` gives: the
//! digest is a process-global `OnceLock`, and nothing here installs one. The
//! keyed half is `detached_turn_reach_keyed.rs`.

#[path = "detached_turn_reach_support/mod.rs"]
mod support;
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use axum::http::HeaderMap;
use biorouter::config::with_config_overrides;
use biorouter::conversation::message::Message;
use biorouter::model::ModelConfig;
use biorouter::privacy::refusal::workspace_out_of_reach;
use biorouter::privacy::{CallCapability, SessionClassification};
use biorouter::workspace_services::{DetachedTurnReach, WorkspaceServices};
use biorouter_server::auth::{user_action_proof, UserActionProof};
use biorouter_server::state::AppState;
use biorouter_server::workspace::services::ServerWorkspaceServices;
use biorouter_server::workspace::turn::{run_turn, TurnRequest};
use serial_test::serial;
use support::*;
use tokio_util::sync::CancellationToken;

fn assert_the_daemon_is_keyless() {
    assert_eq!(
        user_action_proof(&HeaderMap::new()),
        UserActionProof::NoKeyInstalled
    );
    assert!(biorouter::privacy::privacy_tiers_enabled());
}

fn hello() -> Message {
    Message::user().with_text("hello")
}

fn a_public_caller() -> DetachedTurnReach {
    DetachedTurnReach::Caller(CallCapability::public_enforced())
}

/// Start a turn from another chat, with the stub as the configured model.
async fn start(
    state: &Arc<AppState>,
    id: &str,
    stub: &wiremock::MockServer,
    reach: DetachedTurnReach,
) -> Result<String, String> {
    with_config_overrides(
        configured(stub, PRIVATE),
        ServerWorkspaceServices::new(state.clone()).start_detached_turn(id, hello(), reach),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_public_caller_starts_no_turn_on_a_live_private_model() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: live private model").await;
    bind(&state, &id, &stub, PRIVATE).await;

    assert_eq!(
        start(&state, &id, &stub, a_public_caller()).await,
        Err(workspace_out_of_reach())
    );
    assert_untouched(&state, &id, &stub, Some("ollama")).await;

    discard(&state, &id).await;
}

/// A chat nobody has open: its row decides, and no agent is made to refuse it.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_public_caller_starts_no_turn_in_a_cold_chat_that_records_a_private_model() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: cold private model").await;
    state
        .session_manager()
        .update(&id)
        .provider_name("ollama")
        .model_config(ModelConfig::new_or_fail(PRIVATE))
        .apply()
        .await
        .unwrap();

    assert_eq!(
        start(&state, &id, &stub, a_public_caller()).await,
        Err(workspace_out_of_reach())
    );
    assert_untouched(&state, &id, &stub, Some("ollama")).await;
    assert!(!has_live_agent(&id).await, "a refused chat was opened");

    discard(&state, &id).await;
}

/// On this daemon the default it was launched with binds to a new chat without a
/// proof (SD-12). That is for the person's own next turn, not a public caller's.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_public_caller_binds_no_private_default_on_a_daemon_with_no_key() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    with_config_overrides(configured(&stub, PRIVATE), async {
        biorouter_server::launch::record_launch_state(false);
    })
    .await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: private default").await;

    assert_eq!(
        start(&state, &id, &stub, a_public_caller()).await,
        Err(workspace_out_of_reach())
    );
    assert_untouched(&state, &id, &stub, None).await;
    assert!(!has_live_agent(&id).await, "a refused chat was opened");

    discard(&state, &id).await;
}

/// The model was public when the turn was allowed and private when it ran. The
/// limit travels with the turn, so the turn ends before anything is sent.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_model_switched_after_the_check_ends_the_turn_before_it_is_sent() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: switched after the check").await;
    bind(&state, &id, &stub, PRIVATE).await;

    let cancel = CancellationToken::new();
    let guard = state
        .try_begin_turn_idempotent(&id, cancel.clone(), None)
        .expect("the chat is idle");
    let mut request = TurnRequest::new(id.clone(), hello());
    request.extras.public_only = true;
    run_turn(state.clone(), request, guard, cancel).await;

    assert_untouched(&state, &id, &stub, Some("ollama")).await;

    discard(&state, &id).await;
}

/// Everything the rule leaves alone starts its turn and reaches its model.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_other_callers_still_start_their_turns() {
    assert_the_daemon_is_keyless();
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let caller_model = model_on(&stub_model_server().await, PRIVATE).await;
    let caller_slot = Arc::new(tokio::sync::Mutex::new(Some(caller_model)));
    let private_caller = DetachedTurnReach::Caller(CallCapability::sample(&caller_slot).await);

    for (label, model, reach, ends) in [
        (
            "a public caller, a public chat",
            PUBLIC,
            a_public_caller(),
            SessionClassification::Public,
        ),
        (
            "a private caller, a chat on a private model",
            PRIVATE,
            private_caller,
            SessionClassification::Private,
        ),
        (
            "a chat its own job watch wakes",
            PRIVATE,
            DetachedTurnReach::OwnChat,
            SessionClassification::Private,
        ),
    ] {
        let stub = stub_model_server().await;
        let id = chat(&state, dir.path(), label).await;
        bind(&state, &id, &stub, model).await;
        start(&state, &id, &stub, reach)
            .await
            .unwrap_or_else(|refusal| panic!("{label}: {refusal}"));
        turn_ends(&state, &id).await;
        assert!(asked(&stub).await > 0, "{label}: no model ran");
        let row = state
            .session_manager()
            .get_session(&id, false)
            .await
            .unwrap();
        assert_eq!(row.privacy_tier, ends, "{label}");
        discard(&state, &id).await;
    }
}

/// With privacy tiers off nothing is refused.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn with_privacy_tiers_off_a_public_caller_starts_the_turn() {
    struct TiersOn;
    impl Drop for TiersOn {
        fn drop(&mut self) {
            biorouter_mcp::privacy_toggle::set_privacy_tiers_enabled(true);
        }
    }
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: tiers off").await;
    bind(&state, &id, &stub, PRIVATE).await;

    let _restore = TiersOn;
    biorouter_mcp::privacy_toggle::set_privacy_tiers_enabled(false);
    let nothing_bound = Arc::new(tokio::sync::Mutex::new(None));
    let caller = CallCapability::sample(&nothing_bound).await;
    start(&state, &id, &stub, DetachedTurnReach::Caller(caller))
        .await
        .unwrap();
    turn_ends(&state, &id).await;
    assert!(asked(&stub).await > 0);

    discard(&state, &id).await;
}
