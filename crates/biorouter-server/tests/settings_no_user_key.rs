//! A chat's Settings tools on a daemon that holds NO user-action key: a `biorouter serve`
//! page, which cannot prove a person answered a card (agent-settings S5).
//!
//! What is pinned: the change tool says changes needing the person are not available here; a
//! change that needs a card is refused before any card is parked, with where to make it, and
//! changes nothing; a direct change applies.
//!
//! Its own binary because the installed digest is a process-global `OnceLock`
//! (`settings_tools.rs` installs one).

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use biorouter::agents::settings_extension::CHANGE_TOOL;
use biorouter::agents::ExtensionConfig;
use biorouter::config::Config;
use biorouter::pending_user_action::PendingUserActions;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked, SetOutcome};
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use serial_test::serial;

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

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_keyless_daemon_applies_direct_changes_and_parks_no_card() {
    // As `biorouterd agent` publishes it at startup when it was handed no key.
    biorouter::pending_user_action::set_user_proof_available(false);
    let state = AppState::new().await.unwrap();
    biorouter_server::routes::settings_tools::install(state.clone(), false);
    let chat = state
        .session_manager()
        .create_session(
            std::env::temp_dir().join("settings_no_user_key"),
            "Settings keyless fixture".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    let config = Config::global();

    // The change tool says what this page cannot do.
    let agent = state.get_agent(chat.clone()).await.unwrap();
    agent
        .add_extension(ExtensionConfig::Platform {
            name: "settings".to_string(),
            bundled: None,
            description: "settings".to_string(),
            available_tools: vec![],
        })
        .await
        .unwrap();
    let tools = agent.list_tools(&chat, None).await;
    let names: Vec<String> = tools.iter().map(|tool| tool.name.to_string()).collect();
    let change = tools
        .into_iter()
        .find(|tool| tool.name == CHANGE_TOOL)
        .unwrap_or_else(|| panic!("a keyless page's chat is offered the change tool: {names:?}"));
    assert!(
        change
            .description
            .as_deref()
            .is_some_and(|text| text.contains("are not available here")),
        "{:?}",
        change.description
    );

    // A direct change applies.
    let outcome = set(&chat, "terminal.theme", json!("light")).await;
    assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
    assert_eq!(
        config.get_param::<String>("BIOROUTER_CLI_THEME").unwrap(),
        "light"
    );

    // A card tier is refused before any card, and nothing moves.
    config.set_param("BIOROUTER_MODE", "approve").unwrap();
    let outcome = set(&chat, "approvals.mode", json!("auto")).await;
    assert!(outcome.applied.is_empty(), "{}", outcome.text);
    assert!(
        outcome.text.contains("can't be shown here"),
        "{}",
        outcome.text
    );
    assert!(PendingUserActions::global()
        .pending_cards_for_session(&chat)
        .is_empty());
    assert_eq!(
        config.get_param::<String>("BIOROUTER_MODE").unwrap(),
        "approve"
    );

    state.session_manager().delete_session(&chat).await.unwrap();
}
