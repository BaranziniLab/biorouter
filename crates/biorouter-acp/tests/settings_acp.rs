//! Settings in an ACP chat (agent-settings S5, decision O-8). An ACP process cannot prove a
//! person answered a card, so its host raises none: a cosmetic change and a tightening apply at
//! once, and a loosening and every change that needs a card answer where to make it instead.
//!
//! ⚠ A binary of its own, holding ONE test. It points `BIOROUTER_PATH_ROOT` at a temporary
//! directory, so `config.yaml` and the settings journal are written there and never in the
//! person's own configuration, and it installs the process-global settings host, which no test
//! sharing its process could undo.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use biorouter::agents::extension_manager::ExtensionManager;
use biorouter::agents::settings_extension::{CHANGE_TOOL, READ_TOOL};
use biorouter::agents::ExtensionConfig;
use biorouter::config::{BioRouterMode, Config};
use biorouter::model::ModelConfig;
use biorouter::privacy::CallCapability;
use biorouter::providers::api_client::{ApiClient, AuthMethod};
use biorouter::providers::openai::OpenAiProvider;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use biorouter::settings::policy::ACP_REFUSAL;
use biorouter_acp::server::{BioRouterAcpAgent, BioRouterAcpConfig};
use rmcp::model::CallToolRequestParams;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// A provider for an agent that runs no turn. Construction makes no network call.
fn no_turn_provider() -> Arc<dyn biorouter::providers::base::Provider> {
    let api_client = ApiClient::new(
        "http://127.0.0.1:1".to_string(),
        AuthMethod::BearerToken("test-key".to_string()),
    )
    .unwrap();
    Arc::new(OpenAiProvider::new(
        api_client,
        ModelConfig::new("gpt-5-nano").unwrap(),
    ))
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
    call(
        chat,
        CHANGE_TOOL,
        json!({"action": "set", "params": {"changes": [{"id": id, "value": value}]}}),
    )
    .await
}

/// One settings tool call, dispatched in `chat`: the answer's text.
async fn call(chat: &SettingsChat, tool: &str, arguments: Value) -> String {
    let call = chat
        .manager
        .dispatch_tool_call(
            &chat.id,
            CallToolRequestParams {
                meta: None,
                task: None,
                name: tool.to_string().into(),
                arguments: arguments.as_object().cloned(),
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
fn an_acp_chat_changes_cosmetic_settings_and_tightens_but_takes_no_card() {
    let root = tempfile::tempdir().unwrap();
    // Set before anything reads it; this binary has no other test to race.
    std::env::set_var("BIOROUTER_PATH_ROOT", root.path());
    // What `biorouter acp` installs over stdio.
    biorouter::settings::host::install(Arc::new(biorouter::settings::terminal::acp_host()));

    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(16 * 1024 * 1024)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let data = root.path().join("acp");
            let agent = BioRouterAcpAgent::with_config(BioRouterAcpConfig {
                provider: no_turn_provider(),
                builtins: vec![],
                work_dir: root.path().to_path_buf(),
                data_dir: data.clone(),
                config_dir: data.clone(),
                biorouter_mode: BioRouterMode::Approve,
                extensions: vec![ExtensionConfig::Platform {
                    name: "settings".to_string(),
                    bundled: None,
                    description: "settings".to_string(),
                    available_tools: vec![],
                }],
            })
            .await
            .unwrap();
            assert!(!biorouter::pending_user_action::user_proof_available());

            let sessions = Arc::new(SessionManager::new(data));
            let chat = sessions
                .create_session(
                    root.path().to_path_buf(),
                    "ACP chat".to_string(),
                    SessionType::User,
                )
                .await
                .unwrap();
            let tools = agent.list_tool_names(&chat.id).await;
            for tool in [READ_TOOL, CHANGE_TOOL] {
                assert!(
                    tools.iter().any(|name| name == tool),
                    "an ACP chat is offered {tool}: {tools:?}"
                );
            }

            let changing = settings_chat().await;
            let config = Config::global();

            // A cosmetic change applies.
            let answer = set(&changing, "terminal.theme", json!("light")).await;
            assert!(answer.contains("Terminal theme"), "{answer}");
            assert_eq!(
                config.get_param::<String>("BIOROUTER_CLI_THEME").unwrap(),
                "light"
            );

            // A tightening applies; the loosening back is refused and changes nothing.
            config.set_param("BIOROUTER_MAX_TURNS", 40).unwrap();
            let answer = set(&changing, "approvals.max_turns", json!(10)).await;
            assert!(!answer.contains(ACP_REFUSAL), "{answer}");
            assert_eq!(config.get_param::<u64>("BIOROUTER_MAX_TURNS").unwrap(), 10);
            let answer = set(&changing, "approvals.max_turns", json!(40)).await;
            assert!(answer.contains(ACP_REFUSAL), "{answer}");
            assert_eq!(config.get_param::<u64>("BIOROUTER_MAX_TURNS").unwrap(), 10);

            // A capability switched off for new chats is a tightening and applies; on again is
            // refused, and a read says which way a change can go here (L6).
            let answer = set(&changing, "capabilities.memory", json!(false)).await;
            assert!(!answer.contains(ACP_REFUSAL), "{answer}");
            assert!(answer.contains("Memory"), "{answer}");
            let answer = set(&changing, "capabilities.memory", json!(true)).await;
            assert!(answer.contains(ACP_REFUSAL), "{answer}");
            let read = call(
                &changing,
                READ_TOOL,
                json!({"action": "describe", "params": {"id": "capabilities.memory"}}),
            )
            .await;
            assert!(
                read.contains(
                    "Change: off is direct; the other way only in the Biorouter app or a desktop \
                     chat; new chats."
                ),
                "{read}"
            );
            let read = call(
                &changing,
                READ_TOOL,
                json!({"action": "describe", "params": {"id": "approvals.mode"}}),
            )
            .await;
            assert!(
                read.contains("the other way only in the Biorouter app or a desktop chat"),
                "{read}"
            );

            // Every card tier is refused before any card: the approval mode, and the privacy
            // switch that also needs the computer's sign-in (whose record this host does not
            // hold, so it may answer with the app's place first). Each names the app.
            config.set_param("BIOROUTER_MODE", "approve").unwrap();
            let mode_before = config.get_param::<String>("BIOROUTER_MODE").ok();
            let answer = set(&changing, "approvals.mode", json!("auto")).await;
            assert!(answer.contains(ACP_REFUSAL), "{answer}");
            let answer = set(&changing, "privacy.tiers", json!(false)).await;
            assert!(answer.contains("the Biorouter app"), "{answer}");
            assert_eq!(
                config.get_param::<String>("BIOROUTER_MODE").ok(),
                mode_before
            );
            assert!(
                biorouter::privacy::privacy_tiers_enabled(),
                "the master switch is untouched"
            );
        });
}
