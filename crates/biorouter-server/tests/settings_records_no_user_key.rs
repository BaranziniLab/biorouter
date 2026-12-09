//! The settings host's records on a daemon that holds NO user-action key, as a
//! `biorouter serve` page runs one (agent settings S3, Part B).
//!
//! No card can be approved on such a daemon, so:
//!
//! * a record change that needs a card (turning protection off, loosening the mixing policy, a
//!   usage limit, a raise of the dictionary or the dictation history) is refused before any card,
//!   and nothing moves;
//! * a change the route itself takes from a caller with no proof (a lowering of the dictionary
//!   or the history, turning protection on) lands directly, and stores what that route stores;
//! * the tool row's Undo makes no raise the page could not make.
//!
//! Its own binary because the installed digest is a process-global `OnceLock`
//! (`settings_privacy_card.rs` installs one).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::config::usage::UsageLimits;
use biorouter::config::Config;
use biorouter::pending_user_action::PendingUserActions;
use biorouter::privacy::master_switch::{self, ChangeStamp};
use biorouter::privacy::mixing;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked, SetOutcome};
use biorouter::settings::standing::Approved;
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const SECRET: &str = "settings-records-keyless-secret";

/// What the host answers for a card tier on a page that cannot show one.
const NO_CARD_HERE: &str = "can't be shown here";

async fn daemon() -> Arc<AppState> {
    biorouter::pending_user_action::set_user_proof_available(false);
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), true);
    state
}

/// One request through the daemon's routes behind the same `check_token` it installs, with the
/// secret alone (no page here can carry more). The body as text.
async fn http(state: &Arc<AppState>, method: &str, uri: &str, body: Value) -> (StatusCode, String) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", SECRET)
        .header("content-type", "application/json");
    let request = if body.is_null() {
        builder.body(Body::empty()).unwrap()
    } else {
        builder.body(Body::from(body.to_string())).unwrap()
    };
    let app = biorouter_server::routes::configure(state.clone(), SECRET.into()).layer(
        axum::middleware::from_fn_with_state(
            SECRET.to_string(),
            biorouter_server::auth::check_token,
        ),
    );
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn read(state: &Arc<AppState>, uri: &str) -> Value {
    let (status, body) = http(state, "GET", uri, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

async fn chat(state: &Arc<AppState>) -> String {
    state
        .session_manager()
        .create_session(
            std::env::temp_dir().join("settings_records_no_user_key"),
            "Settings records keyless fixture".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id
}

async fn set(chat: &str, id: &str, value: Value) -> SetOutcome {
    host::get()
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
        .await
}

/// The master switch's record as written now, and who stamped it.
fn switch_record() -> (bool, Option<ChangeStamp>) {
    let path = master_switch::path_for(Config::global());
    let record = master_switch::read_record_in(path.parent().unwrap())
        .expect("the switch's record is written");
    (record.enabled, record.changed_by)
}

/// Every record change that needs a card is refused before any card, and nothing moves.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_record_change_that_needs_a_card_is_refused_up_front() {
    let state = daemon().await;
    let mine = chat(&state).await;
    assert!(biorouter::privacy::privacy_tiers_enabled());
    let mixing_before = mixing::policy();
    let limits_before = UsageLimits::load();
    let dictionary_before = read(&state, "/dictionary/settings").await;
    let history_before = read(&state, "/dictation/history/settings").await;

    for (id, value) in [
        ("privacy.tiers", json!(false)),
        ("privacy.mixing", json!("open")),
        ("usage.monthly_limit", json!({ "dollars": 5 })),
        ("dictionary.agent_terms", json!("add")),
        ("dictation.public_by_default", json!(true)),
    ] {
        let outcome = set(&mine, id, value).await;
        assert!(outcome.applied.is_empty(), "{id}: {}", outcome.text);
        assert!(
            outcome.text.contains(NO_CARD_HERE),
            "{id}: {}",
            outcome.text
        );
        assert!(!PendingUserActions::global().has_pending_in_session(&mine));
    }

    assert!(biorouter::privacy::privacy_tiers_enabled());
    assert_eq!(mixing::policy(), mixing_before);
    assert_eq!(UsageLimits::load(), limits_before);
    assert_eq!(
        read(&state, "/dictionary/settings").await,
        dictionary_before
    );
    assert_eq!(
        read(&state, "/dictation/history/settings").await,
        history_before
    );

    state.session_manager().delete_session(&mine).await.unwrap();
}

/// A lowering the dictionary's and the history's own routes take from a caller with no proof
/// lands directly from the chat and stores what the route stores. The tool row's Undo would be
/// a raise, which this page cannot approve, so it is refused and the value stays.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_lowering_the_door_takes_without_proof_lands_directly_as_the_route_does() {
    let state = daemon().await;
    let mine = chat(&state).await;
    for (id, path, field) in [
        (
            "dictionary.learn_from_chats",
            "/dictionary/settings",
            "learn_from_chats",
        ),
        (
            "dictation.history",
            "/dictation/history/settings",
            "keep_history",
        ),
    ] {
        // Both are on in a new store, and a raise without proof is refused at the door.
        assert_eq!(read(&state, path).await[field], json!(true), "{id}");

        let outcome = set(&mine, id, json!(false)).await;
        assert_eq!(outcome.applied.len(), 1, "{id}: {}", outcome.text);
        assert_eq!(outcome.applied[0].approved, Approved::None, "{id}");
        let by_chat = read(&state, path).await;
        assert_eq!(by_chat[field], json!(false), "{id}");

        // The route's own lowering from a caller with no proof is taken too, and stores the
        // same answer.
        let (status, body) = http(&state, "POST", path, json!({ field: false })).await;
        assert_eq!(status, StatusCode::OK, "{id}: {body}");
        assert_eq!(read(&state, path).await, by_chat, "{id}");

        // Undo raises it again, which no card can approve here.
        let (status, body) = http(
            &state,
            "POST",
            &format!(
                "/sessions/{mine}/settings/changes/{}/undo",
                outcome.applied[0].change_id
            ),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{id}: {body}");
        assert!(body.contains("this page can't give"), "{id}: {body}");
        assert_eq!(read(&state, path).await, by_chat, "{id}");

        // And so does the route.
        let (status, body) = http(&state, "POST", path, json!({ field: true })).await;
        assert_ne!(status, StatusCode::OK, "{id}: {body}");
        assert_eq!(read(&state, path).await, by_chat, "{id}");
    }

    state.session_manager().delete_session(&mine).await.unwrap();
}

/// Turning protection on asks no proof at its door, so the chat turns it on directly, and the
/// record is stamped as the route's own request with no proof stamps it.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn turning_protection_on_is_direct_and_stamped_as_the_route_stamps_it() {
    let state = daemon().await;
    let mine = chat(&state).await;

    biorouter_mcp::privacy_toggle::set_privacy_tiers_enabled(false);
    let outcome = set(&mine, "privacy.tiers", json!(true)).await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].approved, Approved::None);
    assert!(biorouter::privacy::privacy_tiers_enabled());
    let by_chat = switch_record();
    assert!(by_chat.0);
    assert_eq!(by_chat.1.map(|stamp| stamp.set_to), Some(true));

    biorouter_mcp::privacy_toggle::set_privacy_tiers_enabled(false);
    let (status, body) = http(
        &state,
        "POST",
        "/config/upsert",
        json!({
            "key": biorouter::privacy::PRIVACY_TIERS_CONFIG_KEY,
            "value": "on",
            "is_secret": false,
            "confirm": biorouter::privacy::PRIVACY_TIERS_DISABLE_PHRASE,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(biorouter::privacy::privacy_tiers_enabled());
    assert_eq!(switch_record(), by_chat);

    state.session_manager().delete_session(&mine).await.unwrap();
}
