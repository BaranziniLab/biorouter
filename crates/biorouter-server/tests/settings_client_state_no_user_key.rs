//! A window's settings report on a daemon that holds NO user-action key: a `biorouter serve`
//! page (agent-settings design, "Served page"; SD-23).
//!
//! The person in the served page (the served document's cookie, sent by the page's own script)
//! reports its window's values and answers, as the desktop's proof does; a caller holding only
//! the secret does not, and a desktop daemon whose key did not arrive gains nothing. The page
//! keeps the reach its stated capability gives it, so it cannot answer a private chat's change.
//!
//! Its own binary because the user-action digest and the served operator are process-global
//! `OnceLock`s (`settings_window_channel.rs` installs a digest).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::catalog::CatalogEvents;
use biorouter::model::ModelConfig;
use biorouter::privacy::{ProviderTier, SessionClassification};
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked, SetOutcome};
use biorouter::settings::window::NO_WINDOW;
use biorouter_server::routes::settings::REPORT_NEEDS_USER;
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const TEST_SECRET: &str = "settings-client-state-keyless-secret";
const BROWSER_TOKEN: &str = "settings-client-state-browser-token";
const PAGE: &str = "test-window-served";

/// A keyless `serve` daemon whose launcher promised no key, its served person public, and its
/// settings host installed with no main process.
async fn daemon() -> Arc<AppState> {
    biorouter_server::launch::record_launch_state(false);
    biorouter_server::auth::install_served_operator(
        BROWSER_TOKEN.to_string(),
        ProviderTier::Public,
    );
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), false);
    state
}

fn app(state: Arc<AppState>) -> axum::Router {
    biorouter_server::routes::settings::routes(state).layer(axum::middleware::from_fn_with_state(
        TEST_SECRET.to_string(),
        biorouter_server::auth::check_token,
    ))
}

/// A report from the served page's own script (`person`), or with the secret alone.
async fn report(state: &Arc<AppState>, body: Value, person: bool) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method("PUT")
        .uri("/settings/client-state")
        .header("X-Secret-Key", TEST_SECRET)
        .header("content-type", "application/json");
    if person {
        builder = builder
            .header("cookie", format!("biorouter_session={BROWSER_TOKEN}"))
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header("X-Caller-Provider", "anthropic");
    }
    let response = app(state.clone())
        .oneshot(builder.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn value_of(id: &str) -> Option<Value> {
    host::get()
        .expect("the daemon's settings host is installed")
        .window_value(id)
        .map(|(value, _)| value)
}

/// The served page's report is taken, and speaks for a browser page whatever surface it names
/// (so never for main's values); the secret alone is refused.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_served_pages_report_is_taken_and_a_bare_secret_is_refused() {
    let state = daemon().await;
    let (status, body) = report(
        &state,
        json!({"clientId": "a-shell-not-a-page", "surface": "served",
               "snapshot": {"appearance.theme": "dark"}}),
        false,
    )
    .await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::FORBIDDEN, REPORT_NEEDS_USER)
    );
    assert_eq!(value_of("appearance.theme"), None);

    let (status, body) = report(
        &state,
        json!({"clientId": PAGE, "surface": "desktop",
               "snapshot": {"appearance.theme": "light", "general.menu_bar_icon": false}}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(value_of("appearance.theme"), Some(json!("light")));
    assert_eq!(value_of("general.menu_bar_icon"), None);
}

/// A desktop daemon whose key did not arrive is a fault to repair, not a served page: the same
/// person's report gains nothing there.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_desktop_daemon_whose_key_did_not_arrive_gains_nothing() {
    let state = daemon().await;
    biorouter_server::launch::record_launch_state(true);
    let (status, body) = report(
        &state,
        json!({"clientId": "test-window-keyless", "surface": "desktop",
               "snapshot": {"layout.home_usage_range": "7d"}}),
        true,
    )
    .await;
    biorouter_server::launch::record_launch_state(false);
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::FORBIDDEN, REPORT_NEEDS_USER)
    );
    assert_eq!(value_of("layout.home_usage_range"), None);
}

/// A public served page is held to its stated capability: its answer to a private chat's
/// effort change resolves nothing (the change answers that no window answered, and nothing is
/// journaled for it), while the rest of the same report lands.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_public_served_page_cannot_ack_a_private_chats_change() {
    let state = daemon().await;
    let (status, body) = report(
        &state,
        json!({"clientId": PAGE, "surface": "served",
               "snapshot": {"appearance.text_size": "standard"}}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let manager = state.session_manager();
    let private = manager
        .create_session(
            std::env::temp_dir().join("settings_client_state"),
            "Settings client state fixture".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    manager
        .update(&private)
        .provider_name("versa_azure")
        .model_config(ModelConfig::new("gpt-4o").unwrap())
        .raise_privacy(SessionClassification::Private, "turn:versa_azure")
        .apply()
        .await
        .unwrap();

    let since = CatalogEvents::global().revision();
    let chat = private.clone();
    let call: tokio::task::JoinHandle<SetOutcome> = tokio::spawn(async move {
        host::get()
            .unwrap()
            .set(
                &chat,
                &[
                    ChangeAsked {
                        id: "this_chat.effort".into(),
                        value: json!("deep"),
                    },
                    ChangeAsked {
                        id: "appearance.text_size".into(),
                        value: json!("large"),
                    },
                ],
                &|_| false,
                None,
            )
            .await
    });
    // The page learns the change ids some other way (the catalog withholds the private one
    // from it); what it sends with them is what is measured.
    let mut issued = Vec::new();
    while issued.len() < 2 {
        let delta = CatalogEvents::global()
            .wait_for_change(since, std::time::Duration::from_secs(5))
            .await;
        issued = delta
            .changes
            .into_iter()
            .flat_map(|change| change.settings)
            .filter_map(|delta| Some((delta.id, delta.change_id?)))
            .collect();
    }
    let id_of = |setting: &str| {
        issued
            .iter()
            .find(|(id, _)| id == setting)
            .map(|(_, change_id)| change_id.clone())
            .unwrap()
    };
    let (status, body) = report(
        &state,
        json!({
            "clientId": PAGE,
            "surface": "served",
            "applied": [
                {"changeId": id_of("this_chat.effort"), "before": "normal", "after": "deep"},
                {"changeId": id_of("appearance.text_size"), "before": "standard", "after": "large"},
            ],
            "snapshot": {"appearance.text_size": "large"},
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let outcome = call.await.unwrap();
    assert_eq!(
        outcome
            .applied
            .iter()
            .map(|change| change.setting.as_str())
            .collect::<Vec<_>>(),
        ["appearance.text_size"],
        "{}",
        outcome.text
    );
    assert!(
        outcome.text.contains(&format!("Effort: {NO_WINDOW}")),
        "{}",
        outcome.text
    );
    manager.delete_session(&private).await.unwrap();
}
