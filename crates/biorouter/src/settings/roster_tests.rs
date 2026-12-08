//! Which chats Settings' two tools reach (agent-settings S5, DESIGN "Which chats"): one case per
//! kind of chat, each read by the three readers the design names and by the client itself.
//!
//! For each kind that is not a person's own chat the model's list leaves both tools out
//! (`offered_settings_tools`, which `GET /agent/tools` also reads), a call is refused at
//! dispatch by its name with the capability's sentence (`dispatch_refusal`), and the client
//! refuses it again when it is reached some other way (the host refusal). An extension of the
//! person's own keyed `settings` keeps its tools in every kind, because the readers decide by
//! identity, never by name.
//!
//! The doors that could attach the capability to another chat are W's and are pinned where they
//! live, for both person capabilities at once (`person_tools::PERSON_ONLY`):
//! `workspace_extension::tests::a_persons_own_extension_keyed_settings_or_models_is_not_refused_at_the_doors`
//! and the refusals beside it, `subagent_tool`'s `self_managed_capability` and
//! `drop_person_only_capabilities`, `routes::agent`'s `unproven_person_capability_attach` and
//! `unproven_person_capability_start`, and ACP's `run_ws`. The cases below that need no live
//! agent are pinned here too. A Crew-scoped chat is a person's chat whose Crew scope refuses
//! the tools: `crew::freshness_tests::a_crew_scoped_chat_is_a_persons_chat_whose_scope_refuses_the_person_capabilities`.

use std::sync::Arc;

use rmcp::model::{CallToolRequestParams, Tool};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::agents::extension::{ExtensionConfig, PlatformExtensionContext};
use crate::agents::extension_manager::ExtensionManager;
use crate::agents::person_chat::APP_CONTROL_EXTENSION;
use crate::agents::person_tools::test_clients::{load, own_client, persons_own, RAN};
use crate::agents::person_tools::{PersonCapability, SETTINGS_ATTACH_REFUSAL};
use crate::agents::settings_extension::tests::{call, host_fixture, text_of};
use crate::agents::settings_extension::{
    offered_settings_tools, SettingsClient, CHANGE_TOOL, NOT_A_PERSONS_CHAT, NO_HOST, READ_TOOL,
};
use crate::session::session_manager::SessionType;
use crate::settings::host::with_host_for_tests;

const SETTINGS: PersonCapability = PersonCapability::Settings;

/// The kinds of chat Settings is not for, and how each is made.
#[derive(Clone, Copy, Debug)]
enum Kind {
    SubAgent,
    Scheduled,
    Hidden,
    Terminal,
    /// An application's chat: the daemon names it `app:<id>`.
    AppChat,
    /// An application's chat the auto-namer renamed, recognised by its app-control server.
    RenamedAppChat,
    /// A worker profile's chat: `app:<id>:<profile>`.
    WorkerProfile,
    /// A decision model bound as the chat's main model: no tool loop.
    Decision,
}

impl Kind {
    const ALL: [Kind; 8] = [
        Kind::SubAgent,
        Kind::Scheduled,
        Kind::Hidden,
        Kind::Terminal,
        Kind::AppChat,
        Kind::RenamedAppChat,
        Kind::WorkerProfile,
        Kind::Decision,
    ];

    fn session(self) -> (SessionType, &'static str) {
        match self {
            Kind::SubAgent => (SessionType::SubAgent, "A subagent"),
            Kind::Scheduled => (SessionType::Scheduled, "A scheduled run"),
            Kind::Hidden => (SessionType::Hidden, "A hidden session"),
            Kind::Terminal => (SessionType::Terminal, "A terminal"),
            Kind::AppChat => (SessionType::User, "app:lab-notebook"),
            Kind::RenamedAppChat => (SessionType::User, "Plate reader analysis"),
            Kind::WorkerProfile => (SessionType::User, "app:lab-notebook:critic"),
            Kind::Decision => (SessionType::User, "A decision chat"),
        }
    }
}

/// A chat of `kind` holding Settings under its key as `config` says, and Settings' own client
/// for the chat (used for the host refusal whatever `config` is).
struct Chat {
    _dir: tempfile::TempDir,
    manager: Arc<ExtensionManager>,
    id: String,
    client: SettingsClient,
}

async fn chat(kind: Option<Kind>, config: ExtensionConfig) -> Chat {
    let dir = tempfile::tempdir().unwrap();
    let manager = Arc::new(ExtensionManager::new_without_provider(
        dir.path().to_path_buf(),
    ));
    let (session_type, name) = kind.map_or((SessionType::User, "A chat"), Kind::session);
    let sessions = manager.get_context().session_manager.clone();
    let id = sessions
        .create_session(dir.path().to_path_buf(), name.into(), session_type)
        .await
        .unwrap()
        .id;
    if matches!(kind, Some(Kind::Decision)) {
        sessions
            .update(&id)
            .provider_name(crate::providers::decision::chat::DECISION_CHAT_PROVIDERS[0])
            .apply()
            .await
            .unwrap();
    }
    if matches!(kind, Some(Kind::RenamedAppChat)) {
        manager
            .add_client(
                APP_CONTROL_EXTENSION.to_owned(),
                ExtensionConfig::Platform {
                    name: APP_CONTROL_EXTENSION.to_owned(),
                    description: String::new(),
                    bundled: None,
                    available_tools: Vec::new(),
                },
                Arc::new(crate::agents::person_tools::test_clients::ReadAndChange),
                None,
                None,
            )
            .await;
    }
    load(&manager, SETTINGS, config).await;
    let client = SettingsClient::new(PlatformExtensionContext {
        extension_manager: Some(Arc::downgrade(&manager)),
        session_manager: sessions,
    });
    Chat {
        _dir: dir,
        manager,
        id,
        client,
    }
}

fn roster() -> Vec<Tool> {
    [READ_TOOL, CHANGE_TOOL, "developer__shell"]
        .map(|name| Tool::new(name, "a tool", rmcp::model::JsonObject::new()))
        .into()
}

async fn listed(chat: &Chat) -> Vec<String> {
    offered_settings_tools(&chat.manager, &chat.id, roster())
        .await
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

/// What dispatch answers `tool`: the refusal's sentence, or the text the client ran with.
async fn dispatched(chat: &Chat, tool: &str) -> Result<String, String> {
    let ran: anyhow::Result<rmcp::model::CallToolResult> = async {
        let call = chat
            .manager
            .dispatch_tool_call(
                &chat.id,
                CallToolRequestParams {
                    meta: None,
                    task: None,
                    name: tool.to_owned().into(),
                    arguments: None,
                },
                crate::privacy::CallCapability::for_test(
                    crate::privacy::ProviderTier::Private,
                    true,
                ),
                CancellationToken::new(),
            )
            .await?;
        Ok(call.result.await?)
    }
    .await;
    match ran {
        Ok(result) => Ok(text_of(&result)),
        Err(refusal) => Err(refusal.to_string()),
    }
}

/// The client's own answer to a read: its refusal, whoever reached it.
async fn hosted(chat: &Chat, tool: &str) -> (bool, String) {
    let action = if tool == READ_TOOL { "describe" } else { "set" };
    let params = if tool == READ_TOOL {
        json!({})
    } else {
        json!({"changes": [{"id": "terminal.theme", "value": "dark"}]})
    };
    let result = call(&chat.client, &chat.id, tool, action, params).await;
    (result.is_error == Some(true), text_of(&result))
}

/// Every kind that is not a person's own chat: no listing, refused at dispatch by name, refused
/// by the client, and nothing written.
#[tokio::test]
async fn no_other_kind_of_chat_reaches_the_settings_tools() {
    for kind in Kind::ALL {
        let fx = host_fixture(true);
        let chat = chat(Some(kind), own_client(SETTINGS)).await;
        with_host_for_tests(Some(fx.host.clone()), async {
            assert_eq!(listed(&chat).await, vec!["developer__shell"], "{kind:?}");
            for tool in [READ_TOOL, CHANGE_TOOL] {
                assert_eq!(
                    dispatched(&chat, tool).await,
                    Err(NOT_A_PERSONS_CHAT.to_string()),
                    "{kind:?} {tool}"
                );
                assert_eq!(
                    hosted(&chat, tool).await,
                    (true, NOT_A_PERSONS_CHAT.to_string()),
                    "{kind:?} {tool}"
                );
            }
            assert_eq!(
                fx.host.history(&chat.id),
                "This chat has changed no settings.",
                "{kind:?}: a refused change was journaled"
            );
        })
        .await;
        assert_eq!(
            fx.config.get_param::<String>("BIOROUTER_CLI_THEME").ok(),
            None,
            "{kind:?}: a refused change was written"
        );
    }
}

/// A process with no host (`biorouter run`, a workflow, any non-interactive run of the CLI):
/// the person's own chat lists nothing, and both tools answer where settings change.
#[tokio::test]
async fn a_run_with_no_host_is_offered_nothing() {
    let chat = chat(None, own_client(SETTINGS)).await;
    with_host_for_tests(None, async {
        assert_eq!(listed(&chat).await, vec!["developer__shell"]);
        for tool in [READ_TOOL, CHANGE_TOOL] {
            assert_eq!(
                dispatched(&chat, tool).await,
                Err(NO_HOST.to_string()),
                "{tool}"
            );
            assert_eq!(
                hosted(&chat, tool).await,
                (true, NO_HOST.to_string()),
                "{tool}"
            );
        }
    })
    .await;
}

/// The person's own chat with a host: both tools listed, and dispatch reaches the client.
#[tokio::test]
async fn the_persons_own_chat_is_offered_both_tools() {
    let fx = host_fixture(true);
    let chat = chat(None, own_client(SETTINGS)).await;
    with_host_for_tests(Some(fx.host.clone()), async {
        assert_eq!(
            listed(&chat).await,
            vec![READ_TOOL, CHANGE_TOOL, "developer__shell"]
        );
        for tool in [READ_TOOL, CHANGE_TOOL] {
            // The loaded client is the test double, so reaching it is what this asks.
            assert_eq!(dispatched(&chat, tool).await, Ok(RAN.to_string()), "{tool}");
        }
        let (refused, text) = hosted(&chat, CHANGE_TOOL).await;
        assert!(!refused, "{text}");
        assert!(text.contains("Terminal theme"), "{text}");
    })
    .await;
}

/// By identity, never by name: an extension of the person's own keyed `settings` keeps every
/// tool of it, in every kind of chat, whether or not a host is installed.
#[tokio::test]
async fn a_persons_own_extension_keyed_settings_keeps_its_tools_in_every_kind() {
    for kind in Kind::ALL.map(Some).into_iter().chain([None]) {
        for host in [true, false] {
            let fx = host_fixture(true);
            let chat = chat(kind, persons_own(SETTINGS)).await;
            with_host_for_tests(host.then(|| fx.host.clone()), async {
                assert_eq!(
                    listed(&chat).await,
                    vec![READ_TOOL, CHANGE_TOOL, "developer__shell"],
                    "{kind:?} host {host}"
                );
                for tool in [READ_TOOL, CHANGE_TOOL] {
                    assert_eq!(
                        dispatched(&chat, tool).await,
                        Ok(RAN.to_string()),
                        "{kind:?} host {host} {tool}"
                    );
                }
            })
            .await;
        }
    }
}

/// The doors an agent is handed a name at refuse Settings with its sentence, by key and by
/// label, while no extension of the person's own answers to the name; a chat imported from a
/// file loses the capability's own client and keeps the person's own extension.
#[test]
fn the_doors_refuse_the_capability_and_keep_the_persons_own() {
    for name in ["settings", "Settings", "SETTINGS"] {
        assert_eq!(
            crate::agents::person_tools::attach_refusal(name),
            Some(SETTINGS_ATTACH_REFUSAL),
            "{name}"
        );
    }
    assert_eq!(
        SETTINGS.subagent_refusal(),
        "Settings is never given to a subagent"
    );

    use crate::session::extension_data::{EnabledExtensionsState, ExtensionData, ExtensionState};
    let mut data = ExtensionData::default();
    EnabledExtensionsState::new(vec![own_client(SETTINGS)])
        .to_extension_data(&mut data)
        .unwrap();
    let mut workflow = vec![own_client(SETTINGS), persons_own(SETTINGS)];
    assert_eq!(
        crate::agents::person_tools::drop_from_imported_chat(&mut data, Some(&mut workflow)),
        2
    );
    let roster = EnabledExtensionsState::from_extension_data(&data).unwrap();
    assert!(roster.extensions.is_empty());
    assert_eq!(workflow, vec![persons_own(SETTINGS)]);
}
