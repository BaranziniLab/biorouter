//! The settings host's records on a daemon that holds a user-action key, as the desktop's does
//! (agent settings S3, Part B): the privacy master switch, the mixing policy, the usage limits,
//! the dictionary and the dictation history, each written through the one function its route
//! calls.
//!
//! What is pinned:
//!
//! * a chat's own write is refused where the route refuses a caller holding only the daemon
//!   secret, with the route's own sentence, and nothing moves;
//! * a change the person approved on a card lands exactly as the person's own request from the
//!   app does (the same record, stamp and stored values);
//! * the operating system's sign-in still decides turning protection off;
//! * a record change is journaled, announced once, and undone by the tool row's click.
//!
//! The computer's sign-in is the test seam (`privacy-test-auth`), so nothing here asks for a
//! password. Its own binary because the installed digest is a process-global `OnceLock`
//! (`settings_records_no_user_key.rs` installs none).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::catalog::CatalogEvents;
use biorouter::config::usage::UsageLimits;
use biorouter::config::Config;
use biorouter::pending_user_action::PendingUserActions;
use biorouter::privacy::master_switch::{self, ChangeStamp};
use biorouter::privacy::mixing::{self, MixingPolicy};
use biorouter::privacy::system_auth::AuthOutcome;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked, RecordStore, SetOutcome};
use biorouter::settings::records::{MixingRecord, PrivacySwitchRecord};
use biorouter::settings::registry;
use biorouter::settings::standing::{Approved, Standing};
use biorouter::settings::write_gate::USAGE_LIMITS_NEED_USER;
use biorouter_server::routes::settings_tools::records::{
    DictationHistoryRecord, DictionaryRecord, UsageRecord,
};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const SECRET: &str = "settings-records-secret";
const USER_KEY: &str = "settings-records-user-action-key";

fn install_the_desktop_key() {
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    biorouter::pending_user_action::set_user_proof_available(true);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("X-User-Action", USER_KEY.parse().unwrap());
    assert!(
        biorouter_server::auth::is_user_action(&headers),
        "the digest did not take, so every positive arm below would be measuring a refusal"
    );
}

async fn daemon() -> Arc<AppState> {
    install_the_desktop_key();
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), true);
    state
}

/// One request through the daemon's routes behind the same `check_token` it installs, with the
/// person's proof (`proof`) or with the secret alone. The body as text.
async fn http(
    state: &Arc<AppState>,
    method: &str,
    uri: &str,
    body: Value,
    proof: bool,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", SECRET)
        .header("content-type", "application/json");
    if proof {
        builder = builder.header("X-User-Action", USER_KEY);
    }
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

/// The `message` of a JSON refusal (the dictionary's and the history's shape).
fn message_of(body: &str) -> String {
    serde_json::from_str::<Value>(body).unwrap_or_else(|_| panic!("not JSON: {body}"))["message"]
        .as_str()
        .unwrap_or_else(|| panic!("no message: {body}"))
        .to_string()
}

async fn chat(state: &Arc<AppState>) -> String {
    state
        .session_manager()
        .create_session(
            std::env::temp_dir().join("settings_privacy_card"),
            "Settings records fixture".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id
}

fn entry(id: &str) -> &'static registry::Entry {
    registry::registry().entry(id).unwrap()
}

/// The next prompt of the computer's sign-in answers `outcome`.
fn arm_the_sign_in(outcome: AuthOutcome) {
    biorouter::privacy::system_auth_seam::reset();
    biorouter::privacy::system_auth_seam::answer_next_prompt(outcome);
}

/// The master switch's record as written now, and who stamped it.
fn switch_record() -> (bool, Option<ChangeStamp>) {
    let path = master_switch::path_for(Config::global());
    let record = master_switch::read_record_in(path.parent().unwrap())
        .expect("the switch's record is written");
    (record.enabled, record.changed_by)
}

/// Wait for one card parked in `chat` and allow it from the app, with the person's proof, as
/// the desktop's card does.
async fn allow_one_card(state: &Arc<AppState>, chat: &str) {
    let id = loop {
        let found = PendingUserActions::global()
            .pending_cards_for_session(chat)
            .iter()
            .find_map(|message| {
                let shown = serde_json::to_value(message).unwrap();
                shown["content"][0]["data"]["id"]
                    .as_str()
                    .map(str::to_string)
            });
        if let Some(id) = found {
            break id;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let (status, body) = http(
        state,
        "POST",
        "/action-required/tool-confirmation",
        json!({
            "id": id,
            "action": "allow_once",
            "principalType": "Tool",
            "sessionId": chat,
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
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

/// A change the chat asks for and the person allows on its card.
async fn set_with_card(state: &Arc<AppState>, chat: &str, id: &str, value: Value) -> SetOutcome {
    let (outcome, ()) = tokio::join!(set(chat, id, value), allow_one_card(state, chat));
    outcome
}

/// The person clicks Undo on the tool row.
async fn undo(state: &Arc<AppState>, chat: &str, change: &str) -> (StatusCode, String) {
    http(
        state,
        "POST",
        &format!("/sessions/{chat}/settings/changes/{change}/undo"),
        Value::Null,
        true,
    )
    .await
}

/// The person's own switch change from Settings > Privacy: the phrase, and the proof.
async fn person_sets_the_switch(state: &Arc<AppState>, on: bool) {
    let (status, body) = http(
        state,
        "POST",
        "/config/upsert",
        json!({
            "key": biorouter::privacy::PRIVACY_TIERS_CONFIG_KEY,
            "value": if on { "on" } else { "off" },
            "is_secret": false,
            "confirm": biorouter::privacy::PRIVACY_TIERS_DISABLE_PHRASE,
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(biorouter::privacy::privacy_tiers_enabled(), on);
}

async fn person_sets_the_mixing_policy(state: &Arc<AppState>, policy: &str) {
    let (status, body) = http(
        state,
        "POST",
        "/config/upsert",
        json!({
            "key": mixing::MIXING_POLICY_CONFIG_KEY,
            "value": policy,
            "is_secret": false,
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(mixing::policy().as_str(), policy);
}

/// A chat's own write of each record is refused where the route refuses a caller holding only
/// the daemon secret, with the route's own sentence, and nothing moves.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_chats_own_record_write_is_refused_as_the_route_refuses_the_secret_alone() {
    let state = daemon().await;
    assert!(biorouter::privacy::privacy_tiers_enabled());
    let mixing_before = mixing::policy();
    let limits_before = UsageLimits::load();

    // The master switch: a bare request to turn it off.
    let (status, route) = http(
        &state,
        "POST",
        "/config/upsert",
        json!({
            "key": biorouter::privacy::PRIVACY_TIERS_CONFIG_KEY,
            "value": "off",
            "is_secret": false,
        }),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{route}");
    let chat_said = PrivacySwitchRecord::new(Config::global())
        .write(entry("privacy.tiers"), &json!(false), Standing::Agent)
        .await
        .unwrap_err();
    assert_eq!(chat_said, route);
    assert!(biorouter::privacy::privacy_tiers_enabled());

    // The mixing policy.
    let (status, route) = http(
        &state,
        "POST",
        "/config/upsert",
        json!({
            "key": mixing::MIXING_POLICY_CONFIG_KEY,
            "value": "open",
            "is_secret": false,
        }),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{route}");
    let chat_said = MixingRecord::new(Config::global())
        .write(entry("privacy.mixing"), &json!("open"), Standing::Agent)
        .await
        .unwrap_err();
    assert_eq!(chat_said, route);
    assert_eq!(mixing::policy(), mixing_before);

    // The usage limits: `PUT /usage/limits` answers a bare 403, and the configuration routes
    // give the section's sentence, which the chat reads.
    let (status, _) = http(
        &state,
        "PUT",
        "/usage/limits",
        json!({ "monthlyDollarLimit": 5 }),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, route) = http(
        &state,
        "POST",
        "/config/upsert",
        json!({
            "key": "usage",
            "value": { "monthly_dollar_limit": 5 },
            "is_secret": false,
        }),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{route}");
    assert_eq!(route, USAGE_LIMITS_NEED_USER);
    let chat_said = UsageRecord
        .write(
            entry("usage.monthly_limit"),
            &json!({ "dollars": 5 }),
            Standing::Agent,
        )
        .await
        .unwrap_err();
    assert_eq!(chat_said, route);
    assert_eq!(UsageLimits::load(), limits_before);

    // The dictionary: on a daemon that holds a key, the secret alone writes nothing.
    let (status, before) = http(&state, "GET", "/dictionary/settings", Value::Null, true).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    let (status, route) = http(
        &state,
        "POST",
        "/dictionary/settings",
        json!({ "learn_from_chats": false }),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{route}");
    let chat_said = DictionaryRecord
        .write(
            entry("dictionary.learn_from_chats"),
            &json!(false),
            Standing::Agent,
        )
        .await
        .unwrap_err();
    assert_eq!(chat_said, message_of(&route));
    let (_, after) = http(&state, "GET", "/dictionary/settings", Value::Null, true).await;
    assert_eq!(after, before);

    // The dictation history, likewise.
    let (status, before) = http(
        &state,
        "GET",
        "/dictation/history/settings",
        Value::Null,
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{before}");
    let (status, route) = http(
        &state,
        "POST",
        "/dictation/history/settings",
        json!({ "keep_history": false }),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{route}");
    let chat_said = DictationHistoryRecord
        .write(entry("dictation.history"), &json!(false), Standing::Agent)
        .await
        .unwrap_err();
    assert_eq!(chat_said, message_of(&route));
    let (_, after) = http(
        &state,
        "GET",
        "/dictation/history/settings",
        Value::Null,
        true,
    )
    .await;
    assert_eq!(after, before);
}

/// Turning protection off on an approved card is the person's own Settings > Privacy request:
/// the same sign-in, the same record and stamp. It is journaled and announced once, a denied
/// sign-in changes nothing, and the tool row's Undo turns protection back on.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_approved_card_turns_protection_off_as_the_persons_own_request_does() {
    let state = daemon().await;
    let mine = chat(&state).await;
    assert!(biorouter::privacy::privacy_tiers_enabled());

    // The person's own request, for comparison.
    arm_the_sign_in(AuthOutcome::Approved);
    person_sets_the_switch(&state, false).await;
    let by_the_person = switch_record();
    assert!(!by_the_person.0);
    person_sets_the_switch(&state, true).await;

    // A denied sign-in: the card was allowed, the computer said no, nothing moved.
    arm_the_sign_in(AuthOutcome::Denied);
    let outcome = set_with_card(&state, &mine, "privacy.tiers", json!(false)).await;
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert!(
        outcome.text.contains(master_switch::AUTH_REFUSED),
        "{}",
        outcome.text
    );
    assert!(biorouter::privacy::privacy_tiers_enabled());

    // Approved, by the card and the sign-in.
    arm_the_sign_in(AuthOutcome::Approved);
    let revision = CatalogEvents::global().revision();
    let outcome = set_with_card(&state, &mine, "privacy.tiers", json!(false)).await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    let change = outcome.applied[0].clone();
    assert_eq!(change.approved, Approved::CardAndOsAuth);
    assert!(!biorouter::privacy::privacy_tiers_enabled());
    assert_eq!(switch_record(), by_the_person);
    let journaled = host::get().unwrap().journal().find(&change.change_id);
    assert_eq!(journaled.as_ref(), Some(&change));
    let announced: Vec<_> = CatalogEvents::global()
        .since(revision)
        .changes
        .into_iter()
        .filter(|event| event.settings.iter().any(|s| s.id == "privacy.tiers"))
        .collect();
    assert_eq!(announced.len(), 1, "{announced:?}");

    // The person's click on the tool row turns it back on, with no card and no sign-in.
    let (status, body) = undo(&state, &mine, &change.change_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(biorouter::privacy::privacy_tiers_enabled());
    assert!(!PendingUserActions::global().has_pending_in_session(&mine));
    let (on, stamp) = switch_record();
    assert!(on);
    assert_eq!(stamp.map(|stamp| stamp.set_to), Some(true));

    state.session_manager().delete_session(&mine).await.unwrap();
}

/// Loosening the mixing policy on an approved card is the person's own request: the card and
/// the sign-in, then the same policy. Undo puts it back.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_approved_card_moves_the_mixing_policy_as_the_persons_own_request_does() {
    let state = daemon().await;
    let mine = chat(&state).await;
    person_sets_the_mixing_policy(&state, "standard").await;

    arm_the_sign_in(AuthOutcome::Approved);
    let outcome = set_with_card(&state, &mine, "privacy.mixing", json!("open")).await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].approved, Approved::CardAndOsAuth);
    assert_eq!(mixing::policy(), MixingPolicy::Open);
    let by_card = mixing::policy();

    let (status, body) = undo(&state, &mine, &outcome.applied[0].change_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(mixing::policy().as_str(), "standard");

    arm_the_sign_in(AuthOutcome::Approved);
    person_sets_the_mixing_policy(&state, "open").await;
    assert_eq!(mixing::policy(), by_card);
    person_sets_the_mixing_policy(&state, "standard").await;

    state.session_manager().delete_session(&mine).await.unwrap();
}

/// A usage limit set on an approved card stores what the person's own `PUT /usage/limits`
/// stores, and the tool row's Undo lifts it again.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_approved_card_sets_a_usage_limit_as_the_persons_own_request_does() {
    let state = daemon().await;
    let mine = chat(&state).await;
    let before = UsageLimits::load();
    assert_eq!(before.monthly_dollar_limit, None);

    let outcome = set_with_card(
        &state,
        &mine,
        "usage.monthly_limit",
        json!({ "dollars": 5 }),
    )
    .await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].approved, Approved::Card);
    let by_card = UsageLimits::load();
    assert_eq!(by_card.monthly_dollar_limit, Some(5.0));
    assert_eq!(by_card.monthly_token_limit, None);

    let (status, body) = undo(&state, &mine, &outcome.applied[0].change_id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(UsageLimits::load(), before);

    let (status, body) = http(
        &state,
        "PUT",
        "/usage/limits",
        json!({ "monthlyDollarLimit": 5, "monthlyTokenLimit": null }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(UsageLimits::load(), by_card);
    let (status, body) = http(
        &state,
        "PUT",
        "/usage/limits",
        json!({ "monthlyDollarLimit": null }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    state.session_manager().delete_session(&mine).await.unwrap();
}

/// On a daemon that holds a key the dictionary and the history refuse everything the chat asks
/// on its own, so a lowering their registry rule calls direct asks the person on a card, and
/// lands as the person's own request does. Undo raises it again with the click's approval.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_dictionary_and_the_history_ask_the_person_for_what_their_door_refuses_the_chat() {
    let state = daemon().await;
    let mine = chat(&state).await;
    for (id, read, path, field) in [
        (
            "dictionary.learn_from_chats",
            "/dictionary/settings",
            "/dictionary/settings",
            "learn_from_chats",
        ),
        (
            "dictation.history",
            "/dictation/history/settings",
            "/dictation/history/settings",
            "keep_history",
        ),
    ] {
        let (status, body) = http(&state, "POST", path, json!({ field: true }), true).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        let outcome = set_with_card(&state, &mine, id, json!(false)).await;
        assert_eq!(outcome.applied.len(), 1, "{id}: {}", outcome.text);
        assert_eq!(outcome.applied[0].approved, Approved::Card, "{id}");
        let (_, by_card) = http(&state, "GET", read, Value::Null, true).await;
        let by_card: Value = serde_json::from_str(&by_card).unwrap();
        assert_eq!(by_card[field], json!(false), "{id}");

        let (status, body) = undo(&state, &mine, &outcome.applied[0].change_id).await;
        assert_eq!(status, StatusCode::OK, "{id}: {body}");
        let (_, now) = http(&state, "GET", read, Value::Null, true).await;
        let now: Value = serde_json::from_str(&now).unwrap();
        assert_eq!(now[field], json!(true), "{id}");

        // The person's own request from the app stores what the card stored.
        let (status, body) = http(&state, "POST", path, json!({ field: false }), true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, by_person) = http(&state, "GET", read, Value::Null, true).await;
        let by_person: Value = serde_json::from_str(&by_person).unwrap();
        assert_eq!(by_person[field], by_card[field], "{id}");
    }

    state.session_manager().delete_session(&mine).await.unwrap();
}
