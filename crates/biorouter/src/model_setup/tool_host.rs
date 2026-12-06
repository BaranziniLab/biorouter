//! The host behind the `models` capability's two tools, `models__read` and `models__change`
//! (Models design, "The chat tools").
//!
//! The extension (`agents/models_extension.rs`) offers the tools and hands each call to the
//! installed [`ModelSetupHost`]. The daemon installs one that answers both tools
//! (`biorouter-server`'s `routes/models_tools`); an in-process CLI session installs
//! [`ReadOnlyHost`], so `models__read` works there and `models__change` is withheld.
//!
//! Every read lives here ([`read`]) and never sends a request to a provider, raises a card or
//! spawns a vendor CLI. Every result, a read's or a change's, is reduced for the call's admitted
//! capability by [`detail_standing`] and the one reduction ([`super::reduce_for`]), so a public
//! chat and `GET /models/status` read a private provider the same way.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use rmcp::model::{
    NumberOrString, ProgressNotification, ProgressNotificationMethod, ProgressNotificationParam,
    ProgressToken, ServerNotification,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::pending_user_action::PendingUserActions;
use crate::privacy::{CallCapability, ProviderTier, SessionClassification};
use crate::session::SessionManager;

use super::status::{ModelRow, RowState};
use super::{CheckTarget, DetailStanding, KeyMap, TargetKind};

/// What `models__read` does.
pub const READ_ACTIONS: &[&str] = &["describe", "status", "models", "chat", "checks"];

/// What `models__change` does. Every action but `describe` waits for the person's card.
pub const CHANGE_ACTIONS: &[&str] = &[
    "describe",
    "set_up_provider",
    "check",
    "set_default",
    "set_worker",
    "set_crew_task_model",
    "switch_chat",
    "remove_provider_key",
];

/// Said when `models__change` reaches a host that only reads.
pub const CHANGE_UNAVAILABLE: &str = "Model setup changes can't be made from this chat here. Use the Models page in the Biorouter app, or biorouter models setup <provider> in a terminal.";

/// One of the capability's two tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelsTool {
    Read,
    Change,
}

impl ModelsTool {
    pub const ALL: [ModelsTool; 2] = [ModelsTool::Read, ModelsTool::Change];

    /// The prefixed name the model calls.
    pub const fn name(self) -> &'static str {
        match self {
            ModelsTool::Read => crate::agents::models_extension::READ_TOOL,
            ModelsTool::Change => crate::agents::models_extension::CHANGE_TOOL,
        }
    }

    /// The name the extension lists, without its prefix.
    pub const fn tool_name(self) -> &'static str {
        match self {
            ModelsTool::Read => "read",
            ModelsTool::Change => "change",
        }
    }

    pub const fn actions(self) -> &'static [&'static str] {
        match self {
            ModelsTool::Read => READ_ACTIONS,
            ModelsTool::Change => CHANGE_ACTIONS,
        }
    }

    /// The tool a prefixed or unprefixed name is.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|tool| name == tool.name() || name == tool.tool_name())
    }
}

/// One call, as the host receives it.
pub struct ModelsToolCall {
    pub tool: ModelsTool,
    pub action: String,
    pub params: Value,
    pub session_id: String,
    /// The agent loop's (or the bridge's) id for this tool call, when there is one.
    pub tool_call_id: Option<String>,
    /// The capability the call was admitted on, sampled once at dispatch.
    pub capability: CallCapability,
    pub cancel: CancellationToken,
    pub approvals: Arc<PendingUserActions>,
    pub sessions: Arc<SessionManager>,
    /// Where the call's live line goes while it waits for a check, when the dispatch has a
    /// tool row to show it in.
    pub progress: Option<ToolProgress>,
}

/// Where one call's progress lines go: the live line of its tool row, as MCP progress
/// notifications carrying the dispatch's token (`ModelsClient::register_dispatch`). A call
/// with none (the terminal, a bridged coding agent's call, a test) shows nothing.
///
/// Each line's `progress` is a counter that rises by one per line, with no total: the tool
/// row shows the line with the highest count, so the newest line always wins, and the line
/// itself says how far the check got ("Checking 2 of 4: OpenAI, reply").
#[derive(Clone, Debug)]
pub struct ToolProgress {
    token: String,
    sender: mpsc::Sender<ServerNotification>,
    sent: Arc<AtomicU64>,
}

impl ToolProgress {
    pub fn new(token: impl Into<String>, sender: mpsc::Sender<ServerNotification>) -> Self {
        Self {
            token: token.into(),
            sender,
            sent: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Show `message` as the call's live line. Never waits: a full channel drops the line, and
    /// the next one replaces it anyway.
    pub fn say(&self, message: impl Into<String>) {
        let count = self.sent.fetch_add(1, Ordering::Relaxed) + 1;
        let notification = ServerNotification::ProgressNotification(ProgressNotification {
            params: ProgressNotificationParam {
                progress_token: ProgressToken(NumberOrString::String(self.token.clone().into())),
                progress: count as f64,
                total: None,
                message: Some(message.into()),
            },
            method: ProgressNotificationMethod,
            extensions: Default::default(),
        });
        let _ = self.sender.try_send(notification);
    }
}

impl ModelsToolCall {
    /// How much of a private provider this call may read ([`detail_standing`]).
    pub fn standing(&self) -> DetailStanding {
        detail_standing(&self.capability)
    }
}

/// A call's detail standing: whole rows for a Private capability, or when tiers are not
/// enforced; the reduced shape for a Public one, a coding agent's bridged call included
/// (design, "Private providers in a public chat").
pub fn detail_standing(capability: &CallCapability) -> DetailStanding {
    if !capability.enforced() || capability.tier() == ProviderTier::Private {
        DetailStanding::Private
    } else {
        DetailStanding::PublicOnly
    }
}

/// What a process implements to answer the two tools.
#[async_trait::async_trait]
pub trait ModelSetupHost: Send + Sync {
    /// Whether this host makes changes. When it does not, `models__change` is never offered.
    fn changes(&self) -> bool;

    /// Run `call` and answer with what the model is shown. A refusal is an `Err` whose text is
    /// a sentence for the person.
    async fn call(&self, call: ModelsToolCall) -> anyhow::Result<Value>;
}

static HOST: OnceLock<Arc<dyn ModelSetupHost>> = OnceLock::new();

// A task-local override for unit tests, for the reason `crew::tool_host` gives: a test that
// installed a host would offer the tools to every other test's chats.
#[cfg(test)]
tokio::task_local! {
    static TEST_HOST: Option<Arc<dyn ModelSetupHost>>;
}

/// Install this process's host. First install wins. **Production only**; a unit test uses
/// [`with_host_for_tests`].
pub fn install(host: Arc<dyn ModelSetupHost>) {
    let _ = HOST.set(host);
}

/// The installed host, or `None` (the tools are then not offered).
pub fn get() -> Option<Arc<dyn ModelSetupHost>> {
    #[cfg(test)]
    {
        if let Ok(over) = TEST_HOST.try_with(Clone::clone) {
            return over;
        }
    }
    HOST.get().cloned()
}

/// Run `f` as though `host` were installed, for this future only.
#[cfg(test)]
pub(crate) async fn with_host_for_tests<F: std::future::Future>(
    host: Option<Arc<dyn ModelSetupHost>>,
    f: F,
) -> F::Output {
    TEST_HOST.scope(host, f).await
}

/// The host an in-process CLI or TUI session installs: reads only.
pub struct ReadOnlyHost;

#[async_trait::async_trait]
impl ModelSetupHost for ReadOnlyHost {
    fn changes(&self) -> bool {
        false
    }

    async fn call(&self, call: ModelsToolCall) -> anyhow::Result<Value> {
        match call.tool {
            ModelsTool::Read => read(&call).await,
            ModelsTool::Change if call.action == "describe" => Ok(describe(ModelsTool::Change)),
            ModelsTool::Change => anyhow::bail!(CHANGE_UNAVAILABLE),
        }
    }
}

/// `models__read`, for every host.
pub async fn read(call: &ModelsToolCall) -> anyhow::Result<Value> {
    let standing = call.standing();
    match call.action.as_str() {
        "describe" => Ok(describe(ModelsTool::Read)),
        "status" => {
            let include_unconfigured = call
                .params
                .get("include_unconfigured")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(status(include_unconfigured, standing).await)
        }
        "models" => models(param_str(&call.params, "provider")?).await,
        "chat" => chat(&call.sessions, &call.session_id, standing).await,
        "checks" => {
            let job = call.params.get("job_id").and_then(Value::as_str);
            checks(job, standing).await
        }
        other => anyhow::bail!(
            "models__read has no action {other}. Its actions: {}.",
            READ_ACTIONS.join(", ")
        ),
    }
}

/// A required string parameter.
pub fn param_str<'a>(params: &'a Value, name: &str) -> anyhow::Result<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("{name} is required."))
}

/// What each action takes, for `describe`.
fn action_params(tool: ModelsTool) -> Value {
    match tool {
        ModelsTool::Read => json!({
            "describe": {},
            "status": {"include_unconfigured": "bool, optional: also list providers that are not set up"},
            "models": {"provider": "a provider id from status"},
            "chat": {},
            "checks": {"job_id": "optional: one running check's progress"}
        }),
        ModelsTool::Change => json!({
            "describe": {},
            "set_up_provider": {"provider": "a provider id", "model": "optional model name"},
            "check": {"targets": "optional list of {provider, model?}; all set-up chat models when absent"},
            "set_default": {"provider": "a provider id", "model": "a model name"},
            "set_worker": {"provider": "a provider id", "model": "a model name", "clear": "true to use the chat's own model"},
            "set_crew_task_model": {"provider": "a provider id", "model": "a model name", "same_as_new_chats": "true to follow the new-chat model"},
            "switch_chat": {"provider": "a provider id", "model": "a model name"},
            "remove_provider_key": {"provider": "a provider id"}
        }),
    }
}

/// `describe`: the actions and their parameters.
pub fn describe(tool: ModelsTool) -> Value {
    json!({
        "tool": tool.name(),
        "actions": action_params(tool),
        "notes": match tool {
            ModelsTool::Read => "No action sends a request to a provider. Provider ids come from status.",
            ModelsTool::Change => "Every action except describe opens a card the person answers. Never ask for a key in the chat: set_up_provider opens a password box.",
        }
    })
}

/// `status`: one row per target, reduced for `standing`.
pub async fn status(include_unconfigured: bool, standing: DetailStanding) -> Value {
    let rows: Vec<ModelRow> = super::status::rows()
        .await
        .into_iter()
        .filter(|row| include_unconfigured || row.state != RowState::NotSetUp)
        .map(|row| super::reduce_for(row, standing))
        .collect();
    json!({ "rows": rows })
}

/// `models`: a provider's declared catalog, with what Biorouter's shipped live catalog adds,
/// and no request to the provider.
pub async fn models(provider: &str) -> anyhow::Result<Value> {
    let map = KeyMap::load().await;
    let Some((metadata, _)) = map
        .providers()
        .iter()
        .find(|(metadata, _)| metadata.name == provider)
    else {
        anyhow::bail!("Biorouter has no provider {provider}. Its ids are listed by status.");
    };
    let names: Vec<String> =
        crate::providers::live_catalog::merged_models(provider, metadata.known_models.clone())
            .into_iter()
            .map(|model| model.name)
            .collect();
    Ok(json!({
        "provider": provider,
        "display_name": metadata.display_name,
        "default_model": metadata.default_model,
        "models": names,
    }))
}

/// `chat`: this chat's model, its classification, and the set-up models a switch may move to
/// (those whose declared tier is at least the chat's classification).
pub async fn chat(
    sessions: &SessionManager,
    session_id: &str,
    standing: DetailStanding,
) -> anyhow::Result<Value> {
    let session = sessions
        .get_session(session_id, false)
        .await
        .map_err(|_| anyhow::anyhow!("This chat could not be read."))?;
    let private_chat = session.privacy_tier == SessionClassification::Private;
    let rows = super::status::rows().await;
    let bound = session.provider_name.clone();
    let bound_tier = bound.as_deref().and_then(|provider| {
        rows.iter()
            .find(|row| row.target.kind == TargetKind::Chat && row.target.provider == provider)
            .map(|row| row.tier)
    });
    let model = session
        .model_config
        .as_ref()
        .map(|config| config.model_name.clone());
    // A private chat's model name is the chat's own, but a public capability reading a
    // private chat's binding is the reduction's case: name the provider, withhold the model.
    let withhold_model =
        standing == DetailStanding::PublicOnly && bound_tier == Some(ProviderTier::Private);
    let switchable: Vec<Value> = rows
        .iter()
        .filter(|row| {
            matches!(row.target.kind, TargetKind::Chat | TargetKind::CodingAgent)
                && row.state != RowState::NotSetUp
                && (!private_chat || row.tier == ProviderTier::Private)
        })
        .map(|row| {
            json!({
                "provider": row.target.provider,
                "display_name": row.display_name,
                "tier": row.tier,
            })
        })
        .collect();
    Ok(json!({
        "provider": bound,
        "model": if withhold_model { None } else { model },
        "classification": session.privacy_tier,
        "switchable": switchable,
    }))
}

/// `checks`: one job's progress, or the last result of every set-up target.
pub async fn checks(job_id: Option<&str>, standing: DetailStanding) -> anyhow::Result<Value> {
    if let Some(id) = job_id {
        let view = super::checks::jobs()
            .view(id)
            .ok_or_else(|| anyhow::anyhow!("No check job {id} is known."))?;
        let map = KeyMap::load().await;
        return Ok(serde_json::to_value(super::reduce_job(
            view, standing, &map,
        ))?);
    }
    let results: Vec<Value> = super::status::rows()
        .await
        .into_iter()
        .filter(|row| row.last_check.is_some())
        .map(|row| super::reduce_for(row, standing))
        .map(|row| {
            json!({
                "id": row.id,
                "display_name": row.display_name,
                "state": row.state,
                "last_check": row.last_check,
            })
        })
        .collect();
    Ok(json!({ "results": results }))
}

/// The set-up chat targets a `check` with no targets covers.
pub fn every_set_up_chat_target(rows: &[ModelRow]) -> Vec<CheckTarget> {
    rows.iter()
        .filter(|row| row.target.kind == TargetKind::Chat && row.state != RowState::NotSetUp)
        .map(|row| row.target.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_capability_reads_the_reduced_shape_and_a_private_one_reads_it_whole() {
        assert_eq!(
            detail_standing(&CallCapability::for_test(ProviderTier::Public, true)),
            DetailStanding::PublicOnly
        );
        assert_eq!(
            detail_standing(&CallCapability::for_test(ProviderTier::Private, true)),
            DetailStanding::Private
        );
        // With tiers off nothing is reduced, as the page reduces nothing then.
        assert_eq!(
            detail_standing(&CallCapability::for_test(ProviderTier::Public, false)),
            DetailStanding::Private
        );
    }

    #[test]
    fn each_tool_names_its_actions_and_describe_lists_them_all() {
        for tool in ModelsTool::ALL {
            let described = describe(tool);
            let actions = described["actions"].as_object().unwrap();
            for action in tool.actions() {
                assert!(actions.contains_key(*action), "{action} is not described");
            }
            assert_eq!(actions.len(), tool.actions().len());
            assert_eq!(ModelsTool::from_name(tool.name()), Some(tool));
            assert_eq!(ModelsTool::from_name(tool.tool_name()), Some(tool));
        }
    }

    #[test]
    fn no_read_action_is_a_change() {
        for action in READ_ACTIONS {
            assert!(
                *action == "describe" || !CHANGE_ACTIONS.contains(action),
                "{action} is in both lists"
            );
        }
    }

    fn call(tool: ModelsTool, action: &str) -> ModelsToolCall {
        let dir = tempfile::tempdir().unwrap();
        ModelsToolCall {
            tool,
            action: action.to_string(),
            params: json!({}),
            session_id: "a-chat".into(),
            tool_call_id: None,
            capability: CallCapability::for_test(ProviderTier::Public, true),
            cancel: CancellationToken::new(),
            approvals: Arc::clone(PendingUserActions::global()),
            sessions: Arc::new(SessionManager::new(dir.path().to_path_buf())),
            progress: None,
        }
    }

    #[tokio::test]
    async fn each_progress_line_counts_higher_than_the_last() {
        let (sender, mut receiver) = mpsc::channel(8);
        let progress = ToolProgress::new("token-1", sender);
        progress.say("Checking OpenAI");
        progress.say("Checking OpenAI: reply");
        let mut seen = Vec::new();
        while let Ok(ServerNotification::ProgressNotification(note)) = receiver.try_recv() {
            assert_eq!(
                note.params.progress_token,
                ProgressToken(NumberOrString::String("token-1".into()))
            );
            assert_eq!(note.params.total, None);
            seen.push((note.params.progress, note.params.message.unwrap()));
        }
        assert_eq!(
            seen,
            [
                (1.0, "Checking OpenAI".to_string()),
                (2.0, "Checking OpenAI: reply".to_string())
            ]
        );
    }

    #[tokio::test]
    async fn the_read_only_host_refuses_every_change_but_describe() {
        let host = ReadOnlyHost;
        assert!(!host.changes());
        let error = host
            .call(call(ModelsTool::Change, "set_default"))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), CHANGE_UNAVAILABLE);
        let described = host
            .call(call(ModelsTool::Change, "describe"))
            .await
            .unwrap();
        assert_eq!(described["tool"], CHANGE_TOOL_NAME);
    }

    const CHANGE_TOOL_NAME: &str = crate::agents::models_extension::CHANGE_TOOL;

    #[tokio::test]
    async fn models_names_an_unknown_provider() {
        let error = models("no_such_provider").await.unwrap_err();
        assert!(error.to_string().contains("no_such_provider"));
    }
}
