//! Settings in a terminal chat (agent-settings S5): the host `biorouter session` installs in
//! its own process, through the same pieces `session::builder::build_session` uses.
//!
//! - A non-interactive run (`biorouter run`, a scheduled run, a pipe) installs no host, so its
//!   chat is offered no settings tool. Its card arm is the one every approval takes there:
//!   `headless_auto_decision` denies it (pinned by
//!   `session::tests::headless_auto_decision_covers_the_full_matrix`), and the settings card
//!   reaches that arm before its own Allow and Deny prompt.
//! - An interactive chat at a terminal installs the host and is offered both tools, with
//!   cards. A core change writes this process's `config.yaml`; an approval-mode change is
//!   followed by the chat (`take_chat_mode`, which the session hands to `Agent::set_mode`).
//! - A change to a store this process does not hold answers at once, with where to make it:
//!   a usage limit is the daemon's record, and the app's theme is the window's.
//!
//! ⚠ A binary of its own, holding ONE test: the settings host is process-global and cannot
//! be uninstalled, so the not-installed half must run first, in the same process.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::Arc;

use biorouter::agents::extension_manager::ExtensionManager;
use biorouter::agents::settings_extension::{CHANGE_TOOL, READ_TOOL};
use biorouter::agents::{Agent, ExtensionConfig};
use biorouter::config::{BioRouterMode, Config};
use biorouter::privacy::CallCapability;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use biorouter::settings::terminal::{installs_terminal_host, take_chat_mode, terminal_host};
use rmcp::model::CallToolRequestParams;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

fn settings_tools(tools: &[String]) -> Vec<&str> {
    let mut names: Vec<&str> = tools
        .iter()
        .map(String::as_str)
        .filter(|name| name.starts_with("settings__"))
        .collect();
    names.sort_unstable();
    names
}

async fn tool_names(agent: &Agent, session: &str) -> Vec<String> {
    agent
        .list_tools(session, None)
        .await
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

/// A person's own chat with the Settings capability loaded, as this process's agent carries
/// it. A change is dispatched in it the way a turn's tool call is.
struct SettingsChat {
    _dir: tempfile::TempDir,
    manager: Arc<ExtensionManager>,
    id: String,
}

async fn settings_chat() -> SettingsChat {
    let dir = tempfile::tempdir().unwrap();
    let manager = Arc::new(ExtensionManager::new(
        Arc::new(tokio::sync::Mutex::new(None)),
        Arc::new(SessionManager::new(dir.path().to_path_buf())),
    ));
    manager
        .add_extension(ExtensionConfig::Platform {
            name: "settings".to_string(),
            bundled: None,
            description: "settings".to_string(),
            available_tools: vec![],
        })
        .await
        .unwrap();
    let id = manager
        .get_context()
        .session_manager
        .create_session(
            dir.path().to_path_buf(),
            "A chat".to_string(),
            SessionType::User,
        )
        .await
        .unwrap()
        .id;
    SettingsChat {
        _dir: dir,
        manager,
        id,
    }
}

/// One `settings__change set`, dispatched in `chat`: the answer's text.
async fn set(chat: &SettingsChat, id: &str, value: Value) -> String {
    let call = chat
        .manager
        .dispatch_tool_call(
            &chat.id,
            CallToolRequestParams {
                meta: None,
                task: None,
                name: CHANGE_TOOL.into(),
                arguments:
                    json!({"action": "set", "params": {"changes": [{"id": id, "value": value}]}})
                        .as_object()
                        .cloned(),
            },
            CallCapability::public_enforced(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let result = call.result.await.unwrap();
    result
        .content
        .iter()
        .filter_map(|content| content.as_text().map(|text| text.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_terminal_chat_holds_settings_only_when_a_person_is_at_the_prompt() {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(16 * 1024 * 1024)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let agent = Agent::new();
            agent
                .add_extension(ExtensionConfig::Platform {
                    name: "settings".to_string(),
                    bundled: None,
                    description: "settings".to_string(),
                    available_tools: vec![],
                })
                .await
                .unwrap();
            let sessions = Arc::new(SessionManager::instance());
            let work = tempfile::tempdir().unwrap();
            let chat = sessions
                .create_session(
                    work.path().to_path_buf(),
                    "Terminal chat".to_string(),
                    SessionType::User,
                )
                .await
                .unwrap();

            // A non-interactive run installs nothing, and its chat is offered nothing.
            for (interactive, terminal, scheduled) in [
                (false, true, false),
                (true, false, false),
                (true, true, true),
            ] {
                assert!(!installs_terminal_host(interactive, terminal, scheduled));
            }
            assert!(biorouter::settings::host::get().is_none());
            let tools = tool_names(&agent, &chat.id).await;
            assert!(
                settings_tools(&tools).is_empty(),
                "a run with no host is offered no settings tool: {tools:?}"
            );

            // An interactive chat at a terminal installs the host and is offered both tools.
            assert!(installs_terminal_host(true, true, false));
            biorouter::settings::host::install(Arc::new(terminal_host()));
            let tools = tool_names(&agent, &chat.id).await;
            assert_eq!(
                settings_tools(&tools),
                [CHANGE_TOOL, READ_TOOL],
                "{tools:?}"
            );
            let change = agent
                .list_tools(&chat.id, None)
                .await
                .into_iter()
                .find(|tool| tool.name == CHANGE_TOOL)
                .unwrap();
            assert!(
                change
                    .description
                    .as_deref()
                    .is_some_and(|text| text.contains("wait for the person's approval")),
                "the terminal raises cards: {:?}",
                change.description
            );

            let changing = settings_chat().await;
            let config = Config::global();

            // A core change writes this process's configuration.
            let answer = set(&changing, "terminal.theme", json!("light")).await;
            assert!(answer.contains("Terminal theme"), "{answer}");
            assert_eq!(
                config.get_param::<String>("BIOROUTER_CLI_THEME").unwrap(),
                "light"
            );

            // A tightened approval mode applies to this chat, which follows it once.
            config.set_param("BIOROUTER_MODE", "approve").unwrap();
            let answer = set(&changing, "approvals.mode", json!("chat")).await;
            assert!(answer.contains("Approval mode"), "{answer}");
            assert_eq!(take_chat_mode(&changing.id), Some(BioRouterMode::Chat));
            assert_eq!(take_chat_mode(&changing.id), None);

            // A usage limit is the daemon's record: said at once, nothing written.
            let answer = set(&changing, "usage.monthly_limit", json!({"dollars": 25})).await;
            assert!(answer.contains("changed in the Biorouter app"), "{answer}");
            // The app's theme is the window's: said at once, nothing waited on.
            let answer = set(&changing, "appearance.theme", json!("dark")).await;
            assert!(
                answer.contains("a setting of the Biorouter app window"),
                "{answer}"
            );
        });
}
