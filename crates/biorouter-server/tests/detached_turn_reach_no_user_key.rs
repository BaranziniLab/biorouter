//! The daemon's own check on a turn one chat starts in another (issue #56), on a
//! daemon that holds no proof-of-user key.
//!
//! `workspace_send_prompt` and `workspace_open` ask before they get here. The
//! daemon asks again where the turn starts, on the reach it is handed, so a
//! caller that forgot to ask is refused as well: a caller that can reach only
//! public work may not start a turn that runs on a private model.
//!
//! `POST /reply` starts a turn too, for a caller outside the daemon, and follows
//! the same rule: the last tests here.
//!
//! ⚠ **Its own test binary**, for the reason `new_chat_no_user_key.rs` gives: the
//! digest is a process-global `OnceLock`, and nothing here installs one. The
//! keyed half is `detached_turn_reach_keyed.rs`.

#[path = "detached_turn_reach_support/mod.rs"]
mod support;
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use biorouter::config::with_config_overrides;
use biorouter::conversation::message::Message;
use biorouter::model::ModelConfig;
use biorouter::privacy::refusal::{public_only_turn_refusal, workspace_out_of_reach};
use biorouter::privacy::{CallCapability, ProviderTier, SessionClassification};
use biorouter::workspace_services::{DetachedTurnReach, WorkspaceServices};
use biorouter_server::auth::{user_action_proof, UserActionProof};
use biorouter_server::routes::session_reach::{new_turn_reach, SESSION_REACH_NO_KEY};
use biorouter_server::state::AppState;
use biorouter_server::workspace::services::ServerWorkspaceServices;
use biorouter_server::workspace::turn::{run_turn, TurnRequest};
use serde_json::json;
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
    record(&state, &id, PRIVATE).await;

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

/// The same through the door another chat uses. The model was public when the turn
/// was asked for and accepted, and private when the turn sampled it.
///
/// ⚠ One thread, on purpose: the turn runs on a task of its own, which does not get
/// the thread before this test has held it at its extensions.
#[tokio::test(flavor = "current_thread")]
#[serial]
async fn a_started_turn_carries_the_limit_of_the_chat_that_started_it() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: carried to the turn").await;
    bind(&state, &id, &stub, PUBLIC).await;

    start(&state, &id, &stub, a_public_caller())
        .await
        .expect("a public chat takes a public caller's turn");
    let go = hold_the_turn(&state, &id).await;
    bind(&state, &id, &stub, PRIVATE).await;
    assert!(state.is_turn_active(&id), "the turn was not held");
    drop(go);
    turn_ends(&state, &id).await;

    assert_untouched(&state, &id, &stub, Some("ollama")).await;

    discard(&state, &id).await;
}

/// The restore can leave a model bound that the row alone did not show: a chat keeps
/// the address its model was saved with, and another address may be configured since.
/// The daemon asks again of what was restored, so no turn starts.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_restore_that_leaves_a_private_model_bound_starts_no_turn() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: restored private model").await;
    let settings = |address: Option<&str>| {
        let mut settings =
            HashMap::from([("VERSA_AZURE_API_KEY".to_string(), "test-key".to_string())]);
        if let Some(address) = address {
            settings.insert("VERSA_AZURE_ENDPOINT".to_string(), address.to_string());
        }
        settings
    };
    let saved = with_config_overrides(
        settings(None),
        biorouter::providers::create("versa_azure", ModelConfig::new_or_fail("gpt-5.5")),
    )
    .await
    .unwrap();
    assert!(saved.tier().is_private());
    let agent = state.get_agent(id.clone()).await.unwrap();
    agent.update_provider(saved, &id).await.unwrap();
    drop(agent);
    state.clear_cached_agents().await;

    let answer = with_config_overrides(
        settings(Some("https://configured.invalid/general")),
        async {
            let row = state
                .session_manager()
                .get_session(&id, false)
                .await
                .unwrap();
            assert!(
                biorouter::privacy::next_turn::next_turn_is_public(&row, None).await,
                "precondition: the row alone reads as public"
            );
            ServerWorkspaceServices::new(state.clone())
                .start_detached_turn(&id, hello(), a_public_caller())
                .await
        },
    )
    .await;
    assert_eq!(answer, Err(workspace_out_of_reach()));
    assert_untouched(&state, &id, &stub, Some("versa_azure")).await;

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
            DetachedTurnReach::OwnChat(ProviderTier::Private),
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

/// A chat's own work wakes it on the tier that work was started on, so work that
/// could reach only public models starts no turn on a private one.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_chats_own_public_work_starts_no_turn_on_a_private_model() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reach: own public work").await;
    bind(&state, &id, &stub, PRIVATE).await;

    let reach = DetachedTurnReach::OwnChat(ProviderTier::Public);
    assert_eq!(
        start(&state, &id, &stub, reach).await,
        Err(workspace_out_of_reach())
    );
    assert_untouched(&state, &id, &stub, Some("ollama")).await;

    discard(&state, &id).await;
}

/// `POST /reply` with the daemon secret alone: a chat marked public whose next
/// turn would run on a private model gets the answer a private chat gives.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_reply_with_no_private_reach_starts_no_turn_on_a_private_model() {
    assert_the_daemon_is_keyless();
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (label, provider) in [
        ("reply: live private model", Some("ollama")),
        ("reply: recorded private model", Some("ollama")),
        ("reply: private default", None),
    ] {
        let stub = stub_model_server().await;
        let id = chat(&state, dir.path(), label).await;
        match label {
            "reply: live private model" => bind(&state, &id, &stub, PRIVATE).await,
            "reply: recorded private model" => record(&state, &id, PRIVATE).await,
            _ => {}
        }
        for header in [None, Some(("X-Caller-Provider", "anthropic"))] {
            let answer =
                with_config_overrides(configured(&stub, PRIVATE), reply(&state, &id, header)).await;
            assert_eq!(
                answer,
                (StatusCode::FORBIDDEN, SESSION_REACH_NO_KEY.to_string()),
                "{label}"
            );
            assert_untouched(&state, &id, &stub, provider).await;
        }
        discard(&state, &id).await;
    }
}

/// Who carries the limit to the turn it starts: a caller that reaches public work
/// only. One that states a private model does not, and one attaching to a turn the
/// daemon knows starts none.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn only_a_caller_with_public_reach_carries_the_limit() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reply: who carries the limit").await;
    bind(&state, &id, &stub, PUBLIC).await;
    for (caller, known_turn, limited) in [
        (None, false, true),
        (Some("anthropic"), false, true),
        (Some("ollama"), false, false),
        (None, true, false),
    ] {
        let mut headers = HeaderMap::new();
        if let Some(caller) = caller {
            headers.insert("X-Caller-Provider", caller.parse().unwrap());
        }
        let reach = with_config_overrides(
            configured(&stub, PRIVATE),
            new_turn_reach(&state, &id, known_turn, &headers),
        )
        .await;
        assert_eq!(reach.ok(), Some(limited), "{caller:?}, known {known_turn}");
    }
    discard(&state, &id).await;
}

/// The model was public when `POST /reply` was allowed and private when the turn
/// bound it. The limit travels with the turn, so nothing is sent.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_reply_carries_its_limit_to_the_turn_it_starts() {
    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    // The turn runs on a task of its own, which reads this address. The request reads
    // the one configured around it, which is on another machine and so public.
    let _host = env_lock::lock_env([("OLLAMA_HOST", Some(stub.uri()))]);
    let mut elsewhere = configured(&stub, PRIVATE);
    elsewhere.insert(
        "OLLAMA_HOST".to_string(),
        "http://198.51.100.7:11434".to_string(),
    );
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reply: moved after the check").await;
    record(&state, &id, PRIVATE).await;

    let (status, body) = with_config_overrides(elsewhere, reply(&state, &id, None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains(&public_only_turn_refusal()), "{body}");
    turn_ends(&state, &id).await;
    assert_untouched(&state, &id, &stub, Some("ollama")).await;

    discard(&state, &id).await;
}

/// A chat becomes private as its turn begins, and a caller that reached it before
/// that can be following the turn. It gets nothing after the mark, as `GET
/// /sessions/{id}/events` gives it nothing. The caller whose turn it is, which
/// states a private model, gets all of it.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_caller_following_a_turn_is_told_nothing_once_the_chat_is_private() {
    use axum::body::{to_bytes, Body};
    use futures::StreamExt;

    async fn rest(body: Body) -> String {
        let read = tokio::time::timeout(Duration::from_secs(60), to_bytes(body, usize::MAX));
        let bytes = read.await.expect("the response did not end").unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    assert_the_daemon_is_keyless();
    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reply: following a turn").await;
    bind(&state, &id, &stub, PRIVATE).await;
    let go = hold_the_turn(&state, &id).await;

    let own = with_config_overrides(
        configured(&stub, PRIVATE),
        open_reply(
            &state,
            &id,
            Some(("X-Caller-Provider", "ollama")),
            json!({ "turn_id": "followed" }),
        ),
    )
    .await;
    assert_eq!(own.status(), StatusCode::OK);
    let mark = || async {
        let row = state.session_manager().get_session(&id, false).await;
        row.unwrap().privacy_tier
    };
    assert_eq!(mark().await, SessionClassification::Public);
    let other = open_reply(
        &state,
        &id,
        None,
        json!({ "turn_id": "followed", "from_seq": 0 }),
    )
    .await;
    assert_eq!(other.status(), StatusCode::OK);
    // It is following: the chat is public so far, and the stream says it is alive.
    let mut other = other.into_body().into_data_stream();
    let first = tokio::time::timeout(Duration::from_secs(10), other.next()).await;
    assert!(matches!(first, Ok(Some(Ok(_)))), "{first:?}");

    go.send(()).unwrap();
    let (own, other) = tokio::join!(rest(own.into_body()), rest(Body::from_stream(other)));
    turn_ends(&state, &id).await;
    assert_eq!(mark().await, SessionClassification::Private);
    assert!(own.contains("ready"), "{own}");
    for (frame, what) in [("ready", "the model's words"), ("\"Finish\"", "the ending")] {
        assert!(
            own.contains(frame),
            "the caller's own turn lost {what}: {own}"
        );
        assert!(
            !other.contains(frame),
            "{what} reached the other caller: {other}"
        );
    }

    discard(&state, &id).await;
}

/// The callers the rule leaves alone: one that states a private model, and any
/// caller on a chat whose model is public.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_reply_within_reach_starts_its_turn() {
    assert_the_daemon_is_keyless();
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (label, model, header, ends) in [
        (
            "reply: a caller on a private model",
            PRIVATE,
            Some(("X-Caller-Provider", "ollama")),
            SessionClassification::Private,
        ),
        (
            "reply: a public model",
            PUBLIC,
            None,
            SessionClassification::Public,
        ),
    ] {
        let stub = stub_model_server().await;
        let id = chat(&state, dir.path(), label).await;
        bind(&state, &id, &stub, model).await;
        let (status, body) =
            with_config_overrides(configured(&stub, PRIVATE), reply(&state, &id, header)).await;
        assert_eq!(status, StatusCode::OK, "{label}: {body}");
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

/// A chat with no model bound, recorded or configured is not refused as private:
/// the turn starts and says that no provider is set.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_reply_in_a_chat_with_no_model_says_that_none_is_set() {
    assert_the_daemon_is_keyless();
    let state = AppState::new().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = chat(&state, dir.path(), "reply: no model").await;
    let (status, body) = reply(&state, &id, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Provider not set"), "{body}");
    turn_ends(&state, &id).await;
    discard(&state, &id).await;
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
    let first = asked(&stub).await;
    assert!(first > 0);
    let (status, body) =
        with_config_overrides(configured(&stub, PRIVATE), reply(&state, &id, None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    turn_ends(&state, &id).await;
    assert!(asked(&stub).await > first);

    discard(&state, &id).await;
}
