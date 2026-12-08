//! Window-owned and main-owned settings on a daemon that holds a user-action key, as the
//! desktop's does (agent-settings design, "Window-owned and main-owned settings").
//!
//! A chat's change goes out on the catalog feed with its value; a window answers on
//! `PUT /settings/client-state` with the person's proof, and the journal records the `before`
//! that window reported. A caller holding only the secret can neither answer a change nor change
//! what a chat reads back, a report never carries a sensitive or chat-scoped value, and a chat's
//! own delta reaches only a caller who reaches that chat.
//!
//! Its own binary because the installed digest is a process-global `OnceLock`
//! (`settings_client_state_no_user_key.rs` installs none).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::catalog::{CatalogChangeReason, CatalogDelta, CatalogEvents, SettingDelta};
use biorouter::model::ModelConfig;
use biorouter::privacy::SessionClassification;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked, SetOutcome};
use biorouter::settings::window::NO_WINDOW;
use biorouter_server::routes::settings::{NOT_A_REPORT, REPORT_NEEDS_USER};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const TEST_SECRET: &str = "settings-window-secret";
const USER_KEY: &str = "settings-window-user-action-key";
const WINDOW: &str = "test-window-desktop";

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

/// The daemon's state with its settings host installed (first install wins in a binary).
async fn daemon() -> Arc<AppState> {
    install_the_desktop_key();
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), true);
    state
}

/// The settings and catalog routes behind the same `check_token` the daemon installs.
fn app(state: Arc<AppState>) -> axum::Router {
    biorouter_server::routes::settings::routes(state.clone())
        .merge(biorouter_server::routes::catalog::routes(state))
        .layer(axum::middleware::from_fn_with_state(
            TEST_SECRET.to_string(),
            biorouter_server::auth::check_token,
        ))
}

async fn send(state: &Arc<AppState>, request: Request<Body>) -> (StatusCode, String) {
    let response = app(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// A window's report. `proof` adds the desktop's user-action proof.
async fn report(state: &Arc<AppState>, body: Value, proof: bool) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method("PUT")
        .uri("/settings/client-state")
        .header("X-Secret-Key", TEST_SECRET)
        .header("content-type", "application/json");
    if proof {
        builder = builder.header("X-User-Action", USER_KEY);
    }
    send(state, builder.body(Body::from(body.to_string())).unwrap()).await
}

/// The catalog deltas after `since`, as a caller with or without the proof polls them.
async fn poll(state: &Arc<AppState>, since: u64, timeout_ms: u64, proof: bool) -> CatalogDelta {
    let mut builder = Request::builder()
        .uri(format!(
            "/catalog/changes?since={since}&timeout_ms={timeout_ms}"
        ))
        .header("X-Secret-Key", TEST_SECRET);
    if proof {
        builder = builder.header("X-User-Action", USER_KEY);
    }
    let (status, body) = send(state, builder.body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn settings_of(delta: &CatalogDelta) -> Vec<SettingDelta> {
    delta
        .changes
        .iter()
        .flat_map(|change| change.settings.clone())
        .collect()
}

/// A window that holds `values`, reporting them with the proof.
async fn open_window(state: &Arc<AppState>, values: Value) {
    let (status, body) = report(
        state,
        json!({"clientId": WINDOW, "surface": "desktop", "snapshot": values}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

async fn chat(state: &Arc<AppState>, private: bool) -> String {
    let manager = state.session_manager();
    let session = manager
        .create_session(
            std::env::temp_dir().join("settings_window_channel"),
            "Settings window fixture".to_string(),
            SessionType::User,
        )
        .await
        .unwrap();
    if private {
        manager
            .update(&session.id)
            .provider_name("versa_azure")
            .model_config(ModelConfig::new("gpt-4o").unwrap())
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();
    }
    session.id
}

/// Start a chat's change; it waits for a window.
fn change(chat: &str, id: &str, value: Value) -> tokio::task::JoinHandle<SetOutcome> {
    let chat = chat.to_string();
    let id = id.to_string();
    tokio::spawn(async move {
        host::get()
            .expect("the daemon's settings host is installed")
            .set(&chat, &[ChangeAsked { id, value }], &|_| false, None)
            .await
    })
}

/// The window-owned delta for `id` the proven window sees after `since`.
async fn delivered(state: &Arc<AppState>, since: u64, id: &str) -> SettingDelta {
    for _ in 0..50 {
        let delta = poll(state, since, 200, true).await;
        if let Some(found) = settings_of(&delta).into_iter().find(|delta| delta.id == id) {
            return found;
        }
    }
    panic!("no delta for {id}");
}

/// A window-owned change publishes a delta that carries its value; the proven window's report
/// answers it and supplies the `before` the journal records.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_proven_window_report_answers_a_change() {
    let state = daemon().await;
    open_window(&state, json!({"appearance.theme": "light"})).await;
    let mine = chat(&state, false).await;
    let since = CatalogEvents::global().revision();
    let call = change(&mine, "appearance.theme", json!("dark"));
    let delta = delivered(&state, since, "appearance.theme").await;
    assert_eq!(delta.value, Some(json!("dark")));
    assert_eq!(delta.group.as_deref(), Some("appearance"));
    assert!(delta.expires_at_ms.is_some());
    let change_id = delta.change_id.unwrap();
    let (status, body) = report(
        &state,
        json!({
            "clientId": WINDOW,
            "surface": "desktop",
            "applied": [{"changeId": change_id, "before": "light", "after": "dark"}],
            "snapshot": {"appearance.theme": "dark"},
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let outcome = call.await.unwrap();
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].change_id, change_id);
    assert_eq!(outcome.applied[0].before, json!("light"));
    let settings = host::get().unwrap();
    assert_eq!(
        settings
            .journal()
            .find(&change_id)
            .map(|entry| entry.before),
        Some(json!("light"))
    );
    assert_eq!(
        settings
            .window_value("appearance.theme")
            .map(|(value, _)| value),
        Some(json!("dark"))
    );
    state.session_manager().delete_session(&mine).await.unwrap();
}

/// The same report with only the secret, which a public chat's shell can recover, is refused:
/// the change waits out, answers that no window answered, and nothing is journaled.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_report_with_only_the_secret_answers_nothing() {
    let state = daemon().await;
    open_window(&state, json!({"appearance.palette": "parchment"})).await;
    let mine = chat(&state, false).await;
    let since = CatalogEvents::global().revision();
    let call = change(&mine, "appearance.palette", json!("alma-mater"));
    let change_id = delivered(&state, since, "appearance.palette")
        .await
        .change_id
        .unwrap();
    let forged = json!({
        "clientId": "a-shell-not-a-window",
        "surface": "desktop",
        "applied": [{"changeId": change_id, "before": "roche-limit", "after": "alma-mater"}],
        "snapshot": {"appearance.palette": "roche-limit"},
    });
    let (status, body) = report(&state, forged, false).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::FORBIDDEN, REPORT_NEEDS_USER)
    );
    let outcome = call.await.unwrap();
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert!(outcome.text.ends_with(NO_WINDOW), "{}", outcome.text);
    let settings = host::get().unwrap();
    assert!(settings.journal().made_by(&mine).is_empty());
    assert_eq!(
        settings
            .window_value("appearance.palette")
            .map(|(value, _)| value),
        Some(json!("parchment"))
    );
    state.session_manager().delete_session(&mine).await.unwrap();
}

/// A snapshot may not name a sensitive value, a setting only the person changes, a held one or
/// a chat's own: the route refuses the whole report and stores nothing.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_client_snapshot_never_carries_a_sensitive_value() {
    let state = daemon().await;
    for (id, value) in [
        ("general.external_server_url", json!("http://127.0.0.1:1")),
        ("general.external_server_secret", json!("a-secret")),
        ("general.external_server_user_action", json!("a-key")),
        ("general.external_server", json!(true)),
        ("display.tool_call_details", json!("concise")),
        ("this_chat.effort", json!("deep")),
    ] {
        let (status, body) = report(
            &state,
            json!({"clientId": "test-window-leaky", "surface": "desktop", "snapshot": {id: value}}),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}: {body}");
        assert_eq!(host::get().unwrap().window_value(id), None, "{id}");
    }
}

/// An answer names a change id and values, never a chat: a chat-scoped change's chat is the one
/// the daemon recorded when it issued the id.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_ack_that_names_a_chat_is_refused() {
    let state = daemon().await;
    let (status, body) = report(
        &state,
        json!({
            "clientId": WINDOW,
            "surface": "desktop",
            "applied": [{
                "changeId": "c00000000000000000000000000000000",
                "before": "normal",
                "after": "deep",
                "sessionId": "another-chat",
            }],
        }),
        true,
    )
    .await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::BAD_REQUEST, NOT_A_REPORT)
    );
}

/// The desktop's proof reaches a private chat: its effort change is delivered to the window and
/// the window's answer lands.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_proof_reaches_a_private_chats_effort_change() {
    let state = daemon().await;
    open_window(&state, json!({"appearance.theme": "light"})).await;
    let private = chat(&state, true).await;
    let since = CatalogEvents::global().revision();
    let call = change(&private, "this_chat.effort", json!("deep"));
    let delta = delivered(&state, since, "this_chat.effort").await;
    assert_eq!(delta.session_id.as_deref(), Some(private.as_str()));
    let change_id = delta.change_id.unwrap();
    let (status, body) = report(
        &state,
        json!({
            "clientId": WINDOW,
            "surface": "desktop",
            "applied": [{"changeId": change_id, "before": "normal", "after": "deep"}],
            "snapshot": {"appearance.theme": "light"},
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let outcome = call.await.unwrap();
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(outcome.applied[0].before, json!("normal"));
    state
        .session_manager()
        .delete_session(&private)
        .await
        .unwrap();
}

/// A chat-scoped delta on the catalog feed reaches only a caller `GET /sessions` would show the
/// chat to, and a withheld one does not answer the poll early; a public chat's delta and every
/// machine-wide one still reach a caller holding only the secret.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_private_chats_delta_reaches_only_a_caller_who_reaches_the_chat() {
    let state = daemon().await;
    let private = chat(&state, true).await;
    let public = chat(&state, false).await;
    let events = CatalogEvents::global();
    let chat_delta = |chat: &str| SettingDelta {
        session_id: Some(chat.to_string()),
        ..SettingDelta::daemon("this_chat.auto_compaction", None)
    };

    // Withheld: the secret-only poll parks to its deadline and sees nothing of the chat.
    let since = events.revision();
    events.publish_settings(
        CatalogChangeReason::Settings,
        Vec::new(),
        vec![chat_delta(&private)],
        None,
    );
    let started = std::time::Instant::now();
    let delta = poll(&state, since, 400, false).await;
    assert!(started.elapsed() >= Duration::from_millis(400));
    assert!(delta.changes.is_empty(), "{:?}", delta.changes);
    let delta = poll(&state, since, 400, true).await;
    assert_eq!(
        settings_of(&delta)
            .iter()
            .map(|delta| delta.session_id.clone())
            .collect::<Vec<_>>(),
        [Some(private.clone())]
    );

    // A public chat's delta, and a machine-wide one beside the withheld one, are shown.
    let since = events.revision();
    events.publish_settings(
        CatalogChangeReason::Settings,
        Vec::new(),
        vec![
            chat_delta(&private),
            chat_delta(&public),
            SettingDelta::daemon("approvals.max_turns", None),
        ],
        None,
    );
    let delta = poll(&state, since, 400, false).await;
    let shown: Vec<(String, Option<String>)> = settings_of(&delta)
        .into_iter()
        .map(|delta| (delta.id, delta.session_id))
        .collect();
    assert_eq!(
        shown,
        [
            (
                "this_chat.auto_compaction".to_string(),
                Some(public.clone())
            ),
            ("approvals.max_turns".to_string(), None),
        ]
    );
    for chat in [private, public] {
        state.session_manager().delete_session(&chat).await.unwrap();
    }
}

/// A truncated answer (a caller asking from a revision the buffer has already dropped) is
/// filtered as every other answer is: it still carries every change the buffer holds, so a
/// caller holding only the secret that asks from revision 0 must not find a private chat's
/// delta in it.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_truncated_answer_withholds_a_private_chats_delta() {
    let state = daemon().await;
    let private = chat(&state, true).await;
    let events = CatalogEvents::global();
    // More than the buffer holds, so an answer from revision 0 is truncated.
    for _ in 0..70 {
        events.publish_settings(
            CatalogChangeReason::Settings,
            Vec::new(),
            vec![SettingDelta::daemon("approvals.max_turns", None)],
            None,
        );
    }
    events.publish_settings(
        CatalogChangeReason::Settings,
        Vec::new(),
        vec![SettingDelta {
            session_id: Some(private.clone()),
            ..SettingDelta::daemon("this_chat.auto_compaction", None)
        }],
        None,
    );
    let chats_of = |delta: &CatalogDelta| -> Vec<Option<String>> {
        settings_of(delta)
            .into_iter()
            .filter_map(|delta| delta.session_id.is_some().then_some(delta.session_id))
            .collect()
    };

    let delta = poll(&state, 0, 400, false).await;
    assert!(delta.truncated, "the buffer did not roll past revision 0");
    assert!(chats_of(&delta).is_empty(), "{:?}", chats_of(&delta));
    assert!(
        !delta.changes.is_empty(),
        "the machine-wide deltas still go out"
    );

    let delta = poll(&state, 0, 400, true).await;
    assert!(delta.truncated);
    assert_eq!(chats_of(&delta), [Some(private.clone())]);
    state
        .session_manager()
        .delete_session(&private)
        .await
        .unwrap();
}

/// A machine-wide window delta whose value is an identifier (the microphone's device id) or a
/// secret reaches only a caller with private standing, as a private chat's delta does; a
/// cosmetic one beside it reaches every caller (S4 review).
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_identifying_window_value_reaches_only_the_persons_windows() {
    let state = daemon().await;
    let events = CatalogEvents::global();
    let registry = biorouter::settings::registry();
    let microphone = biorouter::settings::window::window_delta(
        registry.entry("dictation.microphone").unwrap(),
        json!("a1b2c3d4e5f6a7b8"),
        None,
        None,
    )
    .unwrap();
    let theme = biorouter::settings::window::window_delta(
        registry.entry("appearance.theme").unwrap(),
        json!("dark"),
        None,
        None,
    )
    .unwrap();
    let since = events.revision();
    events.publish_settings(
        CatalogChangeReason::Settings,
        Vec::new(),
        vec![microphone, theme],
        None,
    );
    let ids = |delta: &CatalogDelta| -> Vec<String> {
        settings_of(delta)
            .into_iter()
            .map(|delta| delta.id)
            .collect()
    };
    assert_eq!(
        ids(&poll(&state, since, 400, false).await),
        ["appearance.theme"]
    );
    assert_eq!(
        ids(&poll(&state, since, 400, true).await),
        ["dictation.microphone", "appearance.theme"]
    );
    // Alone, it never answers a secret-only poll early.
    let since = events.revision();
    events.publish_settings(
        CatalogChangeReason::Settings,
        Vec::new(),
        vec![biorouter::settings::window::window_delta(
            registry.entry("dictation.microphone").unwrap(),
            json!("default"),
            None,
            None,
        )
        .unwrap()],
        None,
    );
    let started = std::time::Instant::now();
    let delta = poll(&state, since, 400, false).await;
    assert!(started.elapsed() >= Duration::from_millis(400));
    assert!(delta.changes.is_empty(), "{:?}", delta.changes);
}
