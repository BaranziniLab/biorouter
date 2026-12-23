//! `detached_turn_reach_no_user_key.rs` on a daemon that HOLDS a proof-of-user
//! key (the desktop's): a public caller gets the same answer, so whether a key
//! is installed cannot be read from it.
//!
//! ⚠ Its own binary: the installed digest is a process global (`OnceLock`).

#[path = "detached_turn_reach_support/mod.rs"]
mod support;
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use axum::http::StatusCode;
use biorouter::config::with_config_overrides;
use biorouter::conversation::message::Message;
use biorouter::privacy::refusal::workspace_out_of_reach;
use biorouter::privacy::CallCapability;
use biorouter::workspace_services::{DetachedTurnReach, WorkspaceServices};
use biorouter_server::routes::session_reach::{new_turn_reach, SESSION_OUT_OF_REACH};
use biorouter_server::state::AppState;
use biorouter_server::workspace::services::ServerWorkspaceServices;
use support::*;

const USER_KEY: &str = "detached-turn-reach-user-action-key";

#[tokio::test(flavor = "multi_thread")]
async fn a_public_caller_starts_no_private_turn_on_a_daemon_with_a_key() {
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("X-User-Action", USER_KEY.parse().unwrap());
    assert!(biorouter_server::auth::is_user_action(&headers));

    let stub = stub_model_server().await;
    let state = AppState::new().await.unwrap();
    let services = ServerWorkspaceServices::new(state.clone());
    let dir = tempfile::tempdir().unwrap();
    let reach = DetachedTurnReach::Caller(CallCapability::public_enforced());

    // No model recorded, and a private default.
    let unbound = chat(&state, dir.path(), "reach, keyed: private default").await;
    let answer = with_config_overrides(
        configured(&stub, PRIVATE),
        services.start_detached_turn(&unbound, Message::user().with_text("hello"), reach),
    )
    .await;
    assert_eq!(answer, Err(workspace_out_of_reach()));
    assert_untouched(&state, &unbound, &stub, None).await;
    assert!(!has_live_agent(&unbound).await, "a refused chat was opened");

    // Switched to a private model by the person, not yet used.
    let switched = chat(&state, dir.path(), "reach, keyed: switched").await;
    bind(&state, &switched, &stub, PRIVATE).await;
    let answer = with_config_overrides(
        configured(&stub, PRIVATE),
        services.start_detached_turn(&switched, Message::user().with_text("hello"), reach),
    )
    .await;
    assert_eq!(answer, Err(workspace_out_of_reach()));
    assert_untouched(&state, &switched, &stub, Some("ollama")).await;

    // `POST /reply` follows the same rule, and the person's own proof starts it.
    for (id, provider) in [(&unbound, None), (&switched, Some("ollama"))] {
        let answer =
            with_config_overrides(configured(&stub, PRIVATE), reply(&state, id, None)).await;
        assert_eq!(
            answer,
            (StatusCode::FORBIDDEN, SESSION_OUT_OF_REACH.to_string())
        );
        assert_untouched(&state, id, &stub, provider).await;
    }
    let proof = Some(("X-User-Action", USER_KEY));
    let (status, body) =
        with_config_overrides(configured(&stub, PRIVATE), reply(&state, &switched, proof)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    turn_ends(&state, &switched).await;
    assert!(asked(&stub).await > 0);

    // The turn of a caller without the proof is held to public models, and the
    // person's own is not.
    let public = chat(&state, dir.path(), "reach, keyed: public model").await;
    bind(&state, &public, &stub, PUBLIC).await;
    for (headers, limited) in [(axum::http::HeaderMap::new(), true), (headers, false)] {
        let reach = new_turn_reach(&state, &public, false, &headers).await;
        assert_eq!(reach.ok(), Some(limited));
    }
    discard(&state, &public).await;

    discard(&state, &unbound).await;
    discard(&state, &switched).await;
}
