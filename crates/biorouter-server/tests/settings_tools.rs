//! A chat's Settings tools on the daemon's side (agent-settings S5): the host `biorouterd`
//! installs (`routes::settings_tools`), with every card answered through the real routes and
//! the desktop's proof, as the person's click does.
//!
//! What is pinned:
//!
//! * a direct config change writes `config.yaml`, publishes exactly one settings delta, and
//!   `settings__read get` and `/config/read` agree on it;
//! * a change that needs the person parks one proof-backed card in the calling chat, naming
//!   the enabled schedules; allowing it with only the daemon secret changes nothing, and with
//!   the proof applies it; a denied card changes nothing;
//! * an allowed approval-mode change sets the calling chat's mode and not another open chat's;
//! * `/agent/call_tool` refuses both tools, whatever the chat.
//!
//! Its own binary: the user-action digest, the host and the pending cards are process-global
//! (`settings_no_user_key.rs` installs no digest).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::agents::settings_extension::{CHANGE_TOOL, READ_TOOL};
use biorouter::catalog::CatalogEvents;
use biorouter::config::{BioRouterMode, Config};
use biorouter::pending_user_action::PendingUserActions;
use biorouter::scheduler::ScheduledJob;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked, SetOutcome};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;
use tower::ServiceExt;

const SECRET: &str = "settings-tools-secret";
const USER_KEY: &str = "settings-tools-user-action-key";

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

/// One request through the daemon's routes behind `check_token`, with the person's proof
/// (`proof`) or with the secret alone. The body as text.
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

async fn chat(state: &Arc<AppState>, name: &str) -> String {
    state
        .session_manager()
        .create_session(
            std::env::temp_dir().join("settings_tools"),
            name.to_string(),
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

/// The one card parked in `chat`: its id and its text, once it is there.
async fn parked_card(chat: &str) -> (String, String) {
    for _ in 0..500 {
        let found = PendingUserActions::global()
            .pending_cards_for_session(chat)
            .iter()
            .find_map(|message| {
                let shown = serde_json::to_value(message).unwrap();
                let data = &shown["content"][0]["data"];
                Some((
                    data["id"].as_str()?.to_string(),
                    data["prompt"].as_str().unwrap_or_default().to_string(),
                ))
            });
        if let Some(found) = found {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no card was parked in {chat}");
}

/// Answer the card `id` in `chat` through `/action-required/tool-confirmation`.
async fn answer(
    state: &Arc<AppState>,
    chat: &str,
    id: &str,
    action: &str,
    proof: bool,
) -> (StatusCode, String) {
    http(
        state,
        "POST",
        "/action-required/tool-confirmation",
        json!({
            "id": id,
            "action": action,
            "principalType": "Tool",
            "sessionId": chat,
        }),
        proof,
    )
    .await
}

fn mode() -> Option<String> {
    Config::global().get_param::<String>("BIOROUTER_MODE").ok()
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_chats_settings_change_applies_directly_or_on_the_persons_card() {
    let state = daemon().await;
    let config = Config::global();

    // One enabled schedule, so the approval-mode card has a count to name.
    let dir = tempfile::tempdir().unwrap();
    let workflow = dir.path().join("probe.yaml");
    std::fs::write(
        &workflow,
        "version: 1.0.0\ntitle: Settings card probe\ndescription: probe\n\
         prompt: Reply with the single word OK.\n",
    )
    .unwrap();
    state
        .scheduler()
        .add_scheduled_job(
            ScheduledJob {
                id: "settings-tools-probe".to_string(),
                source: workflow.to_string_lossy().into_owned(),
                cron: "0 0 0 1 1 *".to_string(),
                last_run: None,
                currently_running: false,
                paused: false,
                current_session_id: None,
                process_start_time: None,
                run_count: 0,
                max_runs: None,
                creator_session_id: None,
                last_error: None,
                last_attempt: None,
                owns_source: None,
                armed_with_private_reach: None,
            },
            true,
        )
        .await
        .unwrap();

    let calling = chat(&state, "Settings tools, calling chat").await;
    let other = chat(&state, "Settings tools, another open chat").await;
    let calling_agent = state.get_agent(calling.clone()).await.unwrap();
    let other_agent = state.get_agent(other.clone()).await.unwrap();
    calling_agent.set_mode(BioRouterMode::Approve);
    other_agent.set_mode(BioRouterMode::Approve);
    config.set_param("BIOROUTER_MODE", "approve").unwrap();

    // A direct change writes, publishes one delta, and every reader agrees.
    let since = CatalogEvents::global().revision();
    let outcome = set(&calling, "terminal.theme", json!("light")).await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(
        config.get_param::<String>("BIOROUTER_CLI_THEME").unwrap(),
        "light"
    );
    let published: Vec<_> = CatalogEvents::global()
        .since(since)
        .changes
        .into_iter()
        .filter(|change| {
            change
                .settings
                .iter()
                .any(|delta| delta.id == "terminal.theme")
        })
        .collect();
    assert_eq!(published.len(), 1, "one delta per change: {published:?}");
    let entry = biorouter::settings::registry::registry()
        .entry("terminal.theme")
        .unwrap();
    let read = host::get().unwrap().read(&calling, entry, None).await;
    assert_eq!(read, Ok(json!("light")));

    // A loosening parks one card, naming the enabled schedules.
    let change = tokio::spawn({
        let calling = calling.clone();
        async move { set(&calling, "approvals.mode", json!("auto")).await }
    });
    let (card, text) = parked_card(&calling).await;
    assert!(
        PendingUserActions::global().requires_user_proof_in_session(&calling, &card),
        "the card is proof-backed"
    );
    // Every enabled schedule this daemon holds, ours among them (the scheduler may hold one of
    // its own, such as the skill update run).
    let enabled = state
        .scheduler()
        .list_scheduled_jobs()
        .await
        .iter()
        .filter(|job| !job.paused)
        .count();
    assert!(enabled >= 1);
    let named = if enabled == 1 {
        "1 scheduled run ".to_string()
    } else {
        format!("{enabled} scheduled runs")
    };
    assert!(text.contains(&named), "{named}: {text}");
    // The secret alone cannot allow it.
    let (status, body) = answer(&state, &calling, &card, "allow_once", false).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    assert_eq!(mode().as_deref(), Some("approve"));
    // The person's proof does.
    let (status, body) = answer(&state, &calling, &card, "allow_once", true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let outcome = change.await.unwrap();
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(mode().as_deref(), Some("auto"));
    // The desktop's own reader of the key agrees (`/config/read` serves only the keys it
    // declares plaintext, which the approval mode is and the terminal theme is not).
    let (status, body) = http(
        &state,
        "POST",
        "/config/read",
        json!({"key": "BIOROUTER_MODE", "is_secret": false}),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("auto"), "{body}");
    // The calling chat follows it; another open chat keeps its own.
    assert_eq!(calling_agent.mode(), BioRouterMode::Auto);
    assert_eq!(other_agent.mode(), BioRouterMode::Approve);

    // A denied card changes nothing.
    config.set_param("BIOROUTER_MODE", "approve").unwrap();
    let change = tokio::spawn({
        let calling = calling.clone();
        async move { set(&calling, "approvals.mode", json!("auto")).await }
    });
    let (card, _) = parked_card(&calling).await;
    let (status, body) = answer(&state, &calling, &card, "deny_once", true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let outcome = change.await.unwrap();
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert_eq!(mode().as_deref(), Some("approve"));

    // `/agent/call_tool` reaches neither tool: their cards need a turn.
    calling_agent
        .add_extension(biorouter::agents::ExtensionConfig::Platform {
            name: "settings".to_string(),
            bundled: None,
            description: "settings".to_string(),
            available_tools: vec![],
        })
        .await
        .unwrap();
    for tool in [READ_TOOL, CHANGE_TOOL] {
        let (status, body) = http(
            &state,
            "POST",
            "/agent/call_tool",
            json!({
                "session_id": calling,
                "name": tool,
                "arguments": {"action": "describe"},
            }),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{tool}: {body}");
        assert!(
            body.contains(biorouter::agents::person_tools::SETTINGS_DIRECT_CALL_REFUSAL),
            "{tool}: {body}"
        );
    }
}
