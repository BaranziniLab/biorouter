//! The `models` capability, shown as **Model setup**: setting up providers and models from a
//! chat, with `models__read` and `models__change` (Models design, "The chat tools").
//!
//! The client lists both tools; which a chat is offered is decided where its tool list is built
//! ([`ModelsToolStanding::offers`]: `Agent::list_tools`, `GET /agent/tools` and dispatch ask the
//! same rule), so a tool is never offered and then refused. The rule is the one the person
//! capabilities share (`person_tools::offer`, with `direct_only_ok: false`): only a person's own
//! chat, only where a host is installed, and `models__change` only where the host makes changes
//! and a person's proof can be obtained, so its cards can be approved.
//!
//! By identity, never by name (`person_tools`): the rule speaks only for a chat that holds this
//! capability's own client. A person may have an extension of their own keyed `models`; its
//! `models__` tools are its own, listed and run in every chat as any extension's are.
//!
//! Every call goes to the installed [`ModelSetupHost`] (`model_setup::tool_host`): the daemon's
//! answers both tools; an in-process CLI session's only reads.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rmcp::model::{
    CallToolResult, Content, Implementation, InitializeResult, JsonObject, ListToolsResult,
    ProtocolVersion, ServerCapabilities, ServerNotification, Tool, ToolAnnotations,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agents::{
    extension::PlatformExtensionContext,
    extension_manager::ExtensionManager,
    mcp_client::{Error, McpClientTrait, McpMeta},
    person_tools::PersonCapability,
};
use crate::model_setup::tool_host::{
    self, ModelSetupHost, ModelsTool, ModelsToolCall, ToolProgress,
};
use crate::providers::coding_agent::discovery::CodingAgentKind;
use crate::session::SessionManager;

/// The `PLATFORM_EXTENSIONS` key, and the prefix its tools carry.
pub const EXTENSION_NAME: &str = "models";
/// The name a person reads for it.
pub const LABEL: &str = "Model setup";
/// The read tool, as the model calls it.
pub const READ_TOOL: &str = "models__read";
/// The change tool, as the model calls it. Every action waits for the person's card.
pub const CHANGE_TOOL: &str = "models__change";

/// Said where the chat is not a person's own (a subagent, a scheduled run, an app's chat).
pub(crate) const NOT_A_PERSONS_CHAT: &str =
    "Model setup is available only in your own chats. Use the Models page instead.";
/// Said where this process has no host.
pub(crate) const NO_HOST: &str =
    "Model setup is not available from a chat here. Use the Models page instead.";
/// Said where the change tool is withheld: no person's proof can be obtained, or the host
/// only reads.
pub(crate) const NO_CHANGES_HERE: &str = tool_host::CHANGE_UNAVAILABLE;

/// The model's instructions: short and fixed (design, "The `models` capability").
const INSTRUCTIONS: &str = "\
Model setup lets you see and set up the person's models from this chat.
- models__read reads what is set up; no action sends a request to a provider.
- models__change asks the person on a card for every change. One card at a time.
- Never ask the person to paste a key into the chat. Use models__change set_up_provider, which opens a password box they fill in.
- Report a failed check with the fix line the result gives.
- After switch_chat, finish your reply; the new model answers the next message.
- Where models__change is offered, install and sign_in open a step card: the person runs the install with a click, or signs in in their own terminal. Never run an installer or a sign-in command yourself.
- To update an installed Claude Code or Codex CLI, use extensionmanager__update_coding_agent_cli.
- To add a second account, call add_account.
- To rename a provider account (a name such as Lab, or an id such as claude_code@lab), call rename_account. Crew's tools rename only Crew workspaces, teams and channels.
- Sign-in happens on the vendor's page, in the person's browser.
- Never ask for a key in chat.
- If models__change is not offered, say where setup works: the Models page in the Biorouter app (or in this browser when Biorouter runs in one), or biorouter models setup <provider> in a terminal.";

/// The model's instructions: [`INSTRUCTIONS`], then the install and sign-in commands of the two
/// coding-agent CLIs on the computer Biorouter runs on. Where `models__change` is withheld (a
/// browser connected to `biorouter serve`, a terminal chat) no page or card offers an Install
/// button, so a chat asked to install one hands the person the command for that computer's
/// terminal, the one the desktop's card would have run ([`CodingAgentKind::install_hint`]).
fn instructions() -> String {
    let commands: Vec<String> = CodingAgentKind::all()
        .into_iter()
        .map(|kind| {
            format!(
                "{}: `{}`, then `{}`",
                kind.display_name(),
                kind.install_hint(),
                kind.login_command()
            )
        })
        .collect();
    format!(
        "{INSTRUCTIONS}\n- To install Claude Code or Codex where models__change is not offered, there is no Install button to point to: give the person the command to run in a terminal on the computer Biorouter runs on. {}.",
        commands.join("; ")
    )
}

/// Which of Model setup's tools a chat that holds its own client is offered, sampled once by
/// each reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ModelsToolStanding {
    /// A person's own chat ([`crate::agents::person_chat::is_persons_chat`]).
    pub persons_chat: bool,
    /// A host is installed.
    pub host: bool,
    /// The host makes changes and a person's proof can be obtained.
    pub changes: bool,
}

impl ModelsToolStanding {
    /// Whether the chat is offered `name` (prefixed). Tools of other extensions are not this
    /// rule's; in a chat that holds Model setup's own client, every `models__` tool is its.
    pub fn offers(&self, name: &str) -> bool {
        if !PersonCapability::Models.owns_tool(name) {
            return true;
        }
        let offer = PersonCapability::Models.offer(self.persons_chat, self.host, self.changes);
        match ModelsTool::from_name(name) {
            Some(ModelsTool::Read) => offer.read,
            Some(ModelsTool::Change) => offer.change.is_offered(),
            None => false,
        }
    }

    /// The sentence a call to `name` is refused with, or `None` when it is offered.
    pub fn refusal(&self, name: &str) -> Option<&'static str> {
        if self.offers(name) {
            return None;
        }
        Some(if !self.persons_chat {
            NOT_A_PERSONS_CHAT
        } else if !self.host {
            NO_HOST
        } else {
            NO_CHANGES_HERE
        })
    }
}

/// Sample a chat's standing. `host` is the host the caller found.
pub(crate) async fn standing(
    sessions: &SessionManager,
    extensions: Option<&ExtensionManager>,
    session_id: &str,
    host: Option<&Arc<dyn ModelSetupHost>>,
) -> ModelsToolStanding {
    ModelsToolStanding {
        persons_chat: crate::agents::person_chat::is_persons_chat(sessions, extensions, session_id)
            .await,
        host: host.is_some(),
        changes: host.is_some_and(|host| host.changes())
            && crate::pending_user_action::user_proof_available(),
    }
}

/// [`standing`] for a reader holding the chat's extension manager.
pub(crate) async fn standing_for(
    extensions: &ExtensionManager,
    session_id: &str,
) -> ModelsToolStanding {
    standing(
        &extensions.get_context().session_manager,
        Some(extensions),
        session_id,
        tool_host::get().as_ref(),
    )
    .await
}

/// Whether this chat's `models__` tools are Model setup's: it holds the capability's own client
/// ([`ExtensionManager::own_person_clients`]). Where it does not, a tool of such a name is
/// served by an extension of the person's own, and nothing here speaks for it.
async fn holds_own_client(extensions: &ExtensionManager) -> bool {
    extensions
        .own_person_clients()
        .await
        .contains(&PersonCapability::Models)
}

/// The roster's standing: `None` when `tools` holds none of Model setup's tools, so a chat
/// without the capability pays nothing, and a chat with an extension of the person's own keyed
/// `models` keeps every tool of it.
async fn roster_standing(
    extensions: &ExtensionManager,
    session_id: &str,
    tools: &[Tool],
) -> Option<ModelsToolStanding> {
    let named = tools
        .iter()
        .any(|tool| PersonCapability::Models.owns_tool(&tool.name));
    if !named || !holds_own_client(extensions).await {
        return None;
    }
    Some(standing_for(extensions, session_id).await)
}

/// `tools` without the tools of Model setup's the chat is not offered, for `GET /agent/tools`,
/// by the rule the model's own list follows.
pub async fn offered_models_tools(
    extensions: &ExtensionManager,
    session_id: &str,
    tools: Vec<Tool>,
) -> Vec<Tool> {
    let Some(standing) = roster_standing(extensions, session_id, &tools).await else {
        return tools;
    };
    tools
        .into_iter()
        .filter(|tool| standing.offers(&tool.name))
        .collect()
}

/// The sentence a tool of Model setup's this chat is not offered is refused with at dispatch,
/// or `None`. Any other tool costs nothing here, and one an extension of the person's own keyed
/// `models` serves is never refused.
pub(crate) async fn dispatch_refusal(
    extensions: &ExtensionManager,
    session_id: &str,
    name: &str,
) -> Option<&'static str> {
    if !PersonCapability::Models.owns_tool(name) || !holds_own_client(extensions).await {
        return None;
    }
    standing_for(extensions, session_id).await.refusal(name)
}

fn tool_definition(tool: ModelsTool) -> Tool {
    let (summary, title, read_only) = match tool {
        ModelsTool::Read => (
            "Read the person's model setup: providers, models, checks and this chat's model. Sends nothing to any provider.",
            "Read model setup",
            true,
        ),
        ModelsTool::Change => (
            "Set up and choose models as the person, and add, rename, sign out or remove their provider accounts (a name such as Lab, or an id such as claude_code@lab); every action but describe waits for the person's card.",
            "Change model setup",
            false,
        ),
    };
    Tool::new(
        tool.tool_name(),
        format!("{summary} Actions: {}.", tool.actions().join(", ")),
        serde_json::from_value::<JsonObject>(json!({
            "type": "object",
            "required": ["action"],
            "properties": {
                "action": {"type": "string", "enum": tool.actions()},
                "params": {"type": "object", "description": "The action's parameters; describe lists them.", "default": {}}
            },
            "additionalProperties": false
        }))
        .expect("a models tool's schema is an object"),
    )
    .annotate(ToolAnnotations {
        title: Some(title.to_owned()),
        read_only_hint: Some(read_only),
        destructive_hint: Some(!read_only),
        idempotent_hint: None,
        open_world_hint: None,
    })
}

/// A call's `action` and `params`: the action one of the tool's own, the parameters an object.
fn arguments(tool: ModelsTool, arguments: Option<JsonObject>) -> anyhow::Result<(String, Value)> {
    let mut arguments = arguments.unwrap_or_default();
    let action = match arguments.remove("action") {
        Some(Value::String(action)) if tool.actions().contains(&action.as_str()) => action,
        Some(Value::String(action)) => anyhow::bail!(
            "{} has no action {action}. Its actions: {}.",
            tool.name(),
            tool.actions().join(", ")
        ),
        _ => anyhow::bail!(
            "{} needs an action, one of: {}.",
            tool.name(),
            tool.actions().join(", ")
        ),
    };
    let params = match arguments.remove("params") {
        None | Some(Value::Null) => json!({}),
        Some(params @ Value::Object(_)) => params,
        Some(_) => anyhow::bail!("params must be an object of the action's parameters."),
    };
    Ok((action, params))
}

fn tool_result(result: anyhow::Result<Value>) -> CallToolResult {
    match result {
        Ok(value) => CallToolResult::success(vec![Content::text(value.to_string())]),
        Err(error) => CallToolResult::error(vec![Content::text(error.to_string())]),
    }
}

pub struct ModelsClient {
    info: InitializeResult,
    context: PlatformExtensionContext,
    /// Each dispatch's notification sender, by the progress token
    /// [`McpClientTrait::register_dispatch`] minted for it, until its call takes it.
    progress_routes: Mutex<HashMap<String, mpsc::Sender<ServerNotification>>>,
}

/// How many progress lines one call may have waiting before the newest is dropped.
const PROGRESS_CHANNEL_CAPACITY: usize = 16;

impl ModelsClient {
    pub fn new(context: PlatformExtensionContext) -> Self {
        Self {
            info: InitializeResult {
                protocol_version: ProtocolVersion::V_2025_03_26,
                capabilities: ServerCapabilities::default(),
                server_info: Implementation {
                    name: EXTENSION_NAME.into(),
                    title: Some(LABEL.into()),
                    version: "1.0.0".into(),
                    icons: None,
                    website_url: None,
                },
                instructions: Some(instructions()),
            },
            context,
            progress_routes: Mutex::default(),
        }
    }

    fn routes(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<String, mpsc::Sender<ServerNotification>>> {
        self.progress_routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The live line for the dispatch `token` names, taken out of the routes: one call, one
    /// line.
    fn take_progress(&self, token: Option<&str>) -> Option<ToolProgress> {
        let token = token?;
        let sender = self.routes().remove(token)?;
        Some(ToolProgress::new(token, sender))
    }

    async fn call(
        &self,
        tool: ModelsTool,
        arguments_in: Option<JsonObject>,
        meta: McpMeta,
        cancel: CancellationToken,
    ) -> anyhow::Result<Value> {
        let progress = self.take_progress(meta.progress_token.as_deref());
        let host = tool_host::get();
        let extensions = self
            .context
            .extension_manager
            .as_ref()
            .and_then(std::sync::Weak::upgrade);
        let standing = standing(
            &self.context.session_manager,
            extensions.as_deref(),
            &meta.session_id,
            host.as_ref(),
        )
        .await;
        if let Some(refusal) = standing.refusal(tool.name()) {
            anyhow::bail!(refusal);
        }
        let host = host.ok_or_else(|| anyhow::anyhow!(NO_HOST))?;
        let (action, params) = arguments(tool, arguments_in)?;
        host.call(ModelsToolCall {
            tool,
            action,
            params,
            session_id: meta.session_id,
            tool_call_id: crate::crew::tool_host::current_tool_call_id(),
            capability: meta.capability,
            cancel,
            approvals: Arc::clone(crate::pending_user_action::PendingUserActions::global()),
            sessions: Arc::clone(&self.context.session_manager),
            progress,
        })
        .await
    }
}

#[async_trait::async_trait]
impl McpClientTrait for ModelsClient {
    async fn list_tools(
        &self,
        _next_cursor: Option<String>,
        _cancellation_token: CancellationToken,
    ) -> Result<ListToolsResult, Error> {
        Ok(ListToolsResult {
            tools: ModelsTool::ALL.map(tool_definition).to_vec(),
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
        meta: McpMeta,
        cancellation_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        let Some(tool) = ModelsTool::from_name(name) else {
            return Ok(CallToolResult::error(vec![Content::text(format!(
                "Model setup has no tool {name}."
            ))]));
        };
        Ok(tool_result(
            self.call(tool, arguments, meta, cancellation_token).await,
        ))
    }

    /// A route per dispatch, so a check's live line reaches only the tool row of the call
    /// that started it. A route whose receiver is gone (a dispatch that never reached its
    /// call) is dropped here.
    async fn register_dispatch(&self) -> (Option<String>, mpsc::Receiver<ServerNotification>) {
        let (sender, receiver) = mpsc::channel(PROGRESS_CHANNEL_CAPACITY);
        let token = format!("models-{}", uuid::Uuid::new_v4());
        let mut routes = self.routes();
        routes.retain(|_, sender| !sender.is_closed());
        routes.insert(token.clone(), sender);
        (Some(token), receiver)
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        Some(&self.info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension_manager::GuardRefusal;
    use crate::agents::tool_errors::InnerRefusal;

    fn standing(persons_chat: bool, host: bool, changes: bool) -> ModelsToolStanding {
        ModelsToolStanding {
            persons_chat,
            host,
            changes,
        }
    }

    #[test]
    fn only_a_persons_chat_with_a_host_is_offered_the_tools() {
        for (persons_chat, host, changes, read, change) in [
            (true, true, true, true, true),
            // A read-only host, or no proof: reads only.
            (true, true, false, true, false),
            (true, false, false, false, false),
            (false, true, true, false, false),
        ] {
            let standing = standing(persons_chat, host, changes);
            assert_eq!(standing.offers(READ_TOOL), read);
            assert_eq!(standing.offers(CHANGE_TOOL), change);
            // Another extension's tool is never this rule's.
            assert!(standing.offers("developer__shell"));
            // Nor is a name the capability does not have ever offered.
            assert!(!standing.offers("models__other"));
        }
    }

    #[test]
    fn a_refusal_says_where_setup_works() {
        assert_eq!(
            standing(false, true, true).refusal(CHANGE_TOOL),
            Some(NOT_A_PERSONS_CHAT)
        );
        assert_eq!(
            standing(true, false, false).refusal(READ_TOOL),
            Some(NO_HOST)
        );
        assert_eq!(
            standing(true, true, false).refusal(CHANGE_TOOL),
            Some(NO_CHANGES_HERE)
        );
        assert_eq!(standing(true, true, true).refusal(CHANGE_TOOL), None);
    }

    /// By identity, never by name. In a chat Model setup is not for (a subagent's, a scheduled
    /// run's, and here any chat, since no host is installed) its own client's tools leave the
    /// list and a call to one is refused. An extension of the person's own keyed `models`
    /// serves tools of the very same names: the list keeps them, the one Model setup does not
    /// have included, and dispatch runs them.
    #[tokio::test]
    async fn an_extension_of_the_persons_own_keyed_models_keeps_its_tools_everywhere() {
        use crate::agents::person_tools::test_clients::{load, own_client, persons_own, RAN};
        use crate::session::session_manager::SessionType;

        const MODELS: PersonCapability = PersonCapability::Models;
        let roster = || -> Vec<Tool> {
            [READ_TOOL, CHANGE_TOOL, "models__other", "developer__shell"]
                .map(|name| Tool::new(name, "a tool", JsonObject::new()))
                .into()
        };
        for session_type in [
            SessionType::User,
            SessionType::SubAgent,
            SessionType::Scheduled,
        ] {
            for theirs in [true, false] {
                let what = format!("{session_type:?}, theirs: {theirs}");
                let dir = tempfile::tempdir().unwrap();
                let manager = Arc::new(ExtensionManager::new_without_provider(
                    dir.path().to_path_buf(),
                ));
                let session = manager
                    .get_context()
                    .session_manager
                    .create_session(dir.path().to_path_buf(), "a chat".into(), session_type)
                    .await
                    .unwrap();
                let config = if theirs {
                    persons_own(MODELS)
                } else {
                    own_client(MODELS)
                };
                load(&manager, MODELS, config).await;

                let offered: Vec<String> = tool_host::with_host_for_tests(
                    None,
                    offered_models_tools(&manager, &session.id, roster()),
                )
                .await
                .into_iter()
                .map(|tool| tool.name.to_string())
                .collect();
                let kept: Vec<String> = roster()
                    .into_iter()
                    .map(|tool| tool.name.to_string())
                    .filter(|name| theirs || !name.starts_with("models__"))
                    .collect();
                assert_eq!(offered, kept, "{what}");

                for tool in [READ_TOOL, CHANGE_TOOL] {
                    let ran: anyhow::Result<CallToolResult> =
                        tool_host::with_host_for_tests(None, async {
                            let call = manager
                                .dispatch_tool_call(
                                    &session.id,
                                    rmcp::model::CallToolRequestParams {
                                        meta: None,
                                        task: None,
                                        name: tool.into(),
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
                        })
                        .await;
                    match ran {
                        Ok(result) if theirs => assert_eq!(
                            result.content[0].as_text().map(|text| text.text.as_str()),
                            Some(RAN),
                            "{what} {tool}"
                        ),
                        Err(refusal) if !theirs => {
                            assert!(
                                [NO_HOST, NOT_A_PERSONS_CHAT]
                                    .contains(&refusal.to_string().as_str()),
                                "{what} {tool}: {refusal}"
                            );
                            assert_eq!(
                                GuardRefusal::refused(&refusal),
                                Some(InnerRefusal::Guard),
                                "{what} {tool}"
                            );
                        }
                        other => panic!("{what} {tool}: {other:?}"),
                    }
                }
            }
        }
    }

    /// A runtime because the session store opens its pool on one.
    #[tokio::test]
    async fn the_client_lists_both_tools_and_fixed_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let client = ModelsClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: Arc::new(SessionManager::new(dir.path().to_path_buf())),
        });
        let info = client.get_info().unwrap();
        let instructions = info.instructions.as_deref().unwrap();
        assert!(instructions.contains("Never ask the person to paste a key"));
        assert!(instructions.contains("One card at a time"));
        assert!(instructions.contains("To add a second account, call add_account."));
        assert!(instructions.contains("To rename a provider account"));
        assert!(instructions.contains("Never ask for a key in chat."));
        // Where models__change is withheld (a served browser, a terminal chat) there is no
        // Install button, so the chat hands over the command for the server's terminal, and
        // never sends the person to a Settings tab that holds no model setup.
        assert!(instructions.contains("there is no Install button to point to"));
        for kind in CodingAgentKind::all() {
            assert!(instructions.contains(kind.install_hint()), "{kind:?}");
            assert!(instructions.contains(kind.login_command()), "{kind:?}");
        }
        // Spelled in two pieces so the repository's copy guard does not read this line.
        let old_place = ["Settings", "Models"].join(" > ");
        assert!(!instructions.contains(&old_place));
        assert_eq!(info.server_info.title.as_deref(), Some(LABEL));
        let names: Vec<_> = ModelsTool::ALL
            .map(tool_definition)
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(names, ["read", "change"]);
    }

    /// "Rename Lab C to Lab C2" reached Crew's change tool, whose description named only Crew
    /// and whose actions include three renames, while this one named no account at all. The
    /// change tool now says it renames the person's provider accounts, and Crew's says it never
    /// does (`crew_extension_tests.rs`).
    #[test]
    fn the_change_tool_says_it_renames_provider_accounts() {
        let change = tool_definition(ModelsTool::Change);
        let description = change.description.as_deref().expect("described");
        assert!(
            description.contains("rename, sign out or remove their provider accounts"),
            "{description}"
        );
        assert!(description.contains("claude_code@lab"), "{description}");
        assert!(description.contains("rename_account"), "{description}");
    }

    #[test]
    fn an_action_must_be_the_tools_own() {
        let mut object = JsonObject::new();
        object.insert("action".into(), json!("set_default"));
        let error = arguments(ModelsTool::Read, Some(object)).unwrap_err();
        assert!(error.to_string().contains("models__read has no action"));
        let mut object = JsonObject::new();
        object.insert("action".into(), json!("status"));
        object.insert("params".into(), json!(3));
        assert!(arguments(ModelsTool::Read, Some(object)).is_err());
    }

    /// With no host a chat's call changes nothing and says where setup works.
    #[tokio::test]
    async fn a_call_with_no_host_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let client = ModelsClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: Arc::new(SessionManager::new(dir.path().to_path_buf())),
        });
        let answer = tool_host::with_host_for_tests(
            None,
            client.call_tool(
                "read",
                None,
                McpMeta::new(
                    "a-chat",
                    crate::privacy::CallCapability::for_test(
                        crate::privacy::ProviderTier::Private,
                        true,
                    ),
                ),
                CancellationToken::new(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(answer.is_error, Some(true));
        // No extension manager: not confirmably a person's chat.
        assert_eq!(
            answer.content[0].as_text().map(|text| text.text.as_str()),
            Some(NOT_A_PERSONS_CHAT)
        );
    }

    /// A check's live line reaches the tool row of the call that started it, and no other:
    /// each dispatch gets its own route, its call takes it once, and a route whose tool row
    /// is gone is dropped.
    #[tokio::test]
    async fn each_dispatch_gets_its_own_progress_route() {
        let dir = tempfile::tempdir().unwrap();
        let client = ModelsClient::new(PlatformExtensionContext {
            extension_manager: None,
            session_manager: Arc::new(SessionManager::new(dir.path().to_path_buf())),
        });
        let (first, mut first_row) = client.register_dispatch().await;
        let (second, second_row) = client.register_dispatch().await;
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_ne!(first, second);

        let progress = client.take_progress(Some(&first)).expect("the first route");
        assert!(
            client.take_progress(Some(&first)).is_none(),
            "a route is taken once"
        );
        assert!(client.take_progress(None).is_none());
        progress.say("Checking OpenAI", &[]);
        match first_row.try_recv() {
            Ok(ServerNotification::ProgressNotification(note)) => {
                assert_eq!(note.params.message.as_deref(), Some("Checking OpenAI"));
            }
            other => panic!("the first row got {other:?}"),
        }

        // The second dispatch's row went away before its call ran: the next registration
        // drops its route.
        drop(second_row);
        let _third = client.register_dispatch().await;
        assert!(client.take_progress(Some(&second)).is_none());
    }
}
