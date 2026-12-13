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
    Extensions, Meta, NumberOrString, ProgressNotification, ProgressNotificationMethod,
    ProgressNotificationParam, ProgressToken, ServerNotification,
};
use serde::Serialize;
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::pending_user_action::PendingUserActions;
use crate::privacy::{CallCapability, ProviderTier, SessionClassification};
use crate::session::SessionManager;

use super::checks::{CheckJobView, Outcome, TargetPhase};
use super::status::{ModelRow, RowState};
use super::{CheckTarget, DetailStanding, KeyMap, TargetKind};

/// What `models__read` does.
pub const READ_ACTIONS: &[&str] = &["describe", "status", "models", "chat", "checks", "accounts"];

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
    "install",
    "sign_in",
    "download_local",
    "install_decision_model",
    "install_speech_model",
    "select_speech_model",
    "add_account",
    "rename_account",
    "sign_out",
    "remove_account",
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

/// The `_meta` key a check's progress line carries its [`ModelProgress`] list under. The
/// desktop's tool row draws it (`ModelCheckToolSummary.tsx`); every other client reads the line.
pub const CHECK_PROGRESS_META: &str = "biorouter/model-check";

/// How far a running check got with one model: its provider's display name, where it stands,
/// what it is doing now ("reply") and how it came out. Never a model name, an address or a
/// step's sentence, so it shows nothing a reduced result withholds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelProgress {
    pub name: String,
    pub phase: TargetPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
}

/// Where one call's progress lines go: the live line of its tool row, as MCP progress
/// notifications carrying the dispatch's token (`ModelsClient::register_dispatch`). A call
/// with none (the terminal, a bridged coding agent's call, a test) shows nothing.
///
/// Each line's `progress` is a counter that rises by one per line, with no total: the tool
/// row shows the line with the highest count, so the newest line always wins, and the line
/// itself says how far the check got ("Checking 2 of 4: OpenAI, reply").
///
/// A line may also carry its check's models ([`CHECK_PROGRESS_META`]), for a tool row that
/// draws one line for each.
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

    /// Show `message` as the call's live line, over `models`, how far its check got with each.
    /// Never waits: a full channel drops the line, and the next one replaces it anyway.
    pub fn say(&self, message: impl Into<String>, models: &[ModelProgress]) {
        let count = self.sent.fetch_add(1, Ordering::Relaxed) + 1;
        let mut extensions = Extensions::new();
        extensions.insert(Meta(Map::from_iter([(
            CHECK_PROGRESS_META.to_string(),
            json!(models),
        )])));
        let notification = ServerNotification::ProgressNotification(ProgressNotification {
            params: ProgressNotificationParam {
                progress_token: ProgressToken(NumberOrString::String(self.token.clone().into())),
                progress: count as f64,
                total: None,
                message: Some(message.into()),
            },
            method: ProgressNotificationMethod,
            extensions,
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
        "models" => models(param_str(&call.params, "provider")?, standing).await,
        "chat" => chat(&call.sessions, &call.session_id, standing).await,
        "checks" => {
            let job = call.params.get("job_id").and_then(Value::as_str);
            checks(job, standing).await
        }
        "accounts" => accounts(call, standing).await,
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

/// The longest model name a card names.
pub const MODEL_NAME_LIMIT: usize = 200;

/// Said when a call names a model whose name could not be a model's: a card writes the model
/// into its first line, so a name that carries a second line, a bracket or a phrase would put
/// the model's words on the card the person relies on.
pub const NOT_A_MODEL_NAME: &str = "That is not a model name, so no card was opened and nothing was changed. A model name is one word of at most 200 characters, with no spaces, brackets, commas or quotes. models__read models lists a provider's model names.";

/// A model name a card may show, trimmed: the model supplies identifiers only, never a card's
/// words (Models design, "The chat tools"). Refused: an empty name, a name over
/// [`MODEL_NAME_LIMIT`] characters, and any name holding a control character, a line break,
/// whitespace, invisible formatting, a bracket, a comma, a semicolon or a quote. Every model id
/// Biorouter ships fits (`[A-Za-z0-9._:/@+=~-]`), as do Ollama tags, Hugging Face specs and
/// Bedrock ARNs.
pub fn card_model_name(raw: &str) -> anyhow::Result<String> {
    let name = raw.trim();
    let refused = |ch: char| {
        ch.is_control()
            || ch.is_whitespace()
            || crate::utils::is_invisible_formatting(ch)
            || matches!(
                ch,
                '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | '"' | '\'' | '`'
            )
    };
    if name.is_empty() || name.chars().count() > MODEL_NAME_LIMIT || name.chars().any(refused) {
        anyhow::bail!(NOT_A_MODEL_NAME);
    }
    Ok(name.to_string())
}

/// A required model name parameter, as [`card_model_name`] admits it.
pub fn model_param(params: &Value, name: &str) -> anyhow::Result<String> {
    card_model_name(param_str(params, name)?)
}

/// What each action takes, for `describe`.
fn action_params(tool: ModelsTool) -> Value {
    match tool {
        ModelsTool::Read => json!({
            "describe": {},
            "status": {"include_unconfigured": "bool, optional: also list providers that are not set up"},
            "models": {"provider": "a provider id from status"},
            "chat": {},
            "checks": {"job_id": "optional: one running check's progress"},
            "accounts": {"provider": "optional: one provider's accounts"}
        }),
        ModelsTool::Change => json!({
            "describe": {},
            "set_up_provider": {"provider": "a provider id", "model": "optional model name"},
            "check": {"targets": "optional list of {provider, model?}; all set-up chat models when absent"},
            "set_default": {"provider": "a provider id", "model": "a model name"},
            "set_worker": {"provider": "a provider id", "model": "a model name", "clear": "true to use the chat's own model"},
            "set_crew_task_model": {"provider": "a provider id", "model": "a model name", "same_as_new_chats": "true to follow the new-chat model"},
            "switch_chat": {"provider": "a provider id", "model": "a model name"},
            "remove_provider_key": {"provider": "a provider id"},
            "install": {"target": "claude_code, codex, ollama or node"},
            "sign_in": {"agent": "claude_code or codex, for the main account", "account": "or a Claude Code or Codex account id (claude_code@lab)"},
            "download_local": {"runtime": "llama_server or ollama", "model": "a catalog model name from models__read models"},
            "install_decision_model": {"name": "a decision model from the installable list"},
            "install_speech_model": {"id": "a speech model id"},
            "select_speech_model": {"id": "an installed speech model id"},
            "add_account": {"provider": "a provider id", "name": "the name the person will see, such as Lab"},
            "rename_account": {"account": "an account id from models__read accounts, or a provider id for its main account", "name": "the new name"},
            "sign_out": {"account": "a stored Claude Code or Codex account id"},
            "remove_account": {"account": "a stored account id"}
        }),
    }
}

/// `describe`: the actions and their parameters.
pub fn describe(tool: ModelsTool) -> Value {
    json!({
        "tool": tool.name(),
        "actions": action_params(tool),
        "notes": match tool {
            ModelsTool::Read => "No action sends a request to a provider. Provider ids come from status; account ids (provider@name) come from accounts, which never runs a coding agent and reads not_checked for an account nothing has read yet.",
            ModelsTool::Change => "Every action except describe opens a card the person answers. Never ask for a key in the chat: set_up_provider opens a password box. install shows the command and runs it only after the person's click; sign_in shows the vendor's own sign-in command for the person's terminal. A provider or model parameter may be an account id. add_account adds a second account of a provider; sign_out and remove_account take a stored account only, never a main account. To update an installed coding agent CLI, use extensionmanager__update_coding_agent_cli.",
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
/// and no request to the provider. A private provider read by a Public capability (a public
/// chat, a bridged Claude Code or Codex chat) is named and nothing more, as [`super::reduce_for`]
/// names a private row: its default and its model names stay with the person.
pub async fn models(provider: &str, standing: DetailStanding) -> anyhow::Result<Value> {
    let map = KeyMap::load().await;
    let Some((metadata, _)) = map
        .providers()
        .iter()
        .find(|(metadata, _)| metadata.name == provider)
    else {
        anyhow::bail!("Biorouter has no provider {provider}. Its ids are listed by status.");
    };
    if standing == DetailStanding::PublicOnly && metadata.tier == ProviderTier::Private {
        return Ok(json!({
            "provider": provider,
            "display_name": metadata.display_name,
            "reduced": true,
            "detail": super::WITHHELD_DETAIL,
        }));
    }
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

/// `accounts`: every stored account, and each main account that is set up, of a provider that
/// can hold accounts. Never spawns anything: a Claude Code or Codex account's state, plan, hint
/// and `same_account_as` come from the probe cache, and an account nothing has read yet reads
/// `not_checked`. Never a folder or a full address; a private account is reduced to its id,
/// provider and tier for a caller without private standing.
pub async fn accounts(call: &ModelsToolCall, standing: DetailStanding) -> anyhow::Result<Value> {
    use crate::agents::default_worker::WORKER_PROVIDER_KEY;
    use crate::providers::coding_agent::accounts as agent_accounts;
    use crate::providers::coding_agent::discovery::CodingAgentKind;
    use crate::providers::provider_profiles::{self, parse_profile_selector};

    let only = call
        .params
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|provider| !provider.is_empty());
    let names = provider_profiles::account_names();
    let profiles = provider_profiles::list_profiles().unwrap_or_default();
    let config = crate::config::Config::global();
    let default = config.get_param::<String>("BIOROUTER_PROVIDER").ok();
    let worker = config.get_param::<String>(WORKER_PROVIDER_KEY).ok();
    let crew = config
        .get_param::<Value>("CREW_TASK_MODEL")
        .ok()
        .and_then(|value| value["provider"].as_str().map(str::to_string));
    let mut rows = Vec::new();
    for row in super::status::rows().await {
        if !matches!(row.target.kind, TargetKind::Chat | TargetKind::CodingAgent) {
            continue;
        }
        let account = row.target.provider.clone();
        let (provider, main) = match parse_profile_selector(&account) {
            Ok(Some((provider, _))) => (provider.to_string(), false),
            Ok(None) => (account.clone(), true),
            Err(_) => continue,
        };
        if only.is_some_and(|only| only != provider && only != account) {
            continue;
        }
        if main
            && (row.state == RowState::NotSetUp
                || crate::providers::provider_profile_metadata(&provider)
                    .await
                    .is_err())
        {
            continue;
        }
        if standing == DetailStanding::PublicOnly && row.tier == ProviderTier::Private {
            rows.push(json!({
                "account": account,
                "provider": provider,
                "tier": row.tier,
                "reduced": true,
            }));
            continue;
        }
        let name = if main {
            names.of_main(&provider).map(str::to_string)
        } else {
            profiles
                .iter()
                .find(|profile| profile.selector() == account)
                .and_then(|profile| names.of(profile))
                .map(str::to_string)
        };
        let sign_in = CodingAgentKind::from_provider_id(&provider).is_some();
        let mut entry = json!({
            "account": account,
            "provider": provider,
            "name": name,
            "display_name": row.display_name,
            "main": main,
            "sign_in": sign_in,
            "tier": row.tier,
            "institutions": row.institutions,
            "used_by": {
                "default": default.as_deref() == Some(account.as_str()),
                "worker": worker.as_deref() == Some(account.as_str()),
                "crew_task_model": crew.as_deref() == Some(account.as_str()),
                "chats": call.sessions.count_sessions_on_provider(&account).await.unwrap_or(0),
            },
        });
        if sign_in {
            match agent_accounts::cached_status(&account) {
                Ok(status) => {
                    let status = super::reduce_address(status, super::AddressStanding::Other);
                    entry["state"] = json!(status.state);
                    entry["checked_at"] = json!(status.checked_at);
                    entry["plan"] = json!(status.plan);
                    entry["account_hint"] = json!(status.hint);
                    entry["same_account_as"] = json!(status.same_account_as);
                }
                Err(_) => entry["state"] = json!("unknown"),
            }
        } else {
            entry["state"] = json!(if row.state == RowState::NotSetUp {
                "needs_key"
            } else {
                "ready"
            });
        }
        rows.push(entry);
    }
    Ok(json!({ "accounts": rows }))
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
        return job_result(view, standing, &KeyMap::load().await);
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

/// A target's name as a chat says it: its provider's display name.
pub fn display_name(map: &KeyMap, target: &CheckTarget) -> String {
    map.providers()
        .iter()
        .find(|(metadata, _)| metadata.name == target.base_provider())
        .map_or_else(
            || target.base_provider().to_string(),
            |(metadata, _)| metadata.display_name.clone(),
        )
}

/// A check job as a tool result: reduced for `standing`, each target named by its display name
/// beside its id, so the chat's list and the model call it what the Models page does.
pub fn job_result(
    view: CheckJobView,
    standing: DetailStanding,
    map: &KeyMap,
) -> anyhow::Result<Value> {
    let view = super::reduce_job(view, standing, map);
    let mut result = serde_json::to_value(&view)?;
    for (shown, progress) in result["targets"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .zip(&view.targets)
    {
        shown["name"] = json!(display_name(map, &progress.target));
    }
    Ok(result)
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
        progress.say("Checking OpenAI", &[]);
        progress.say("Checking OpenAI: reply", &[]);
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
        let error = models("no_such_provider", DetailStanding::Private)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no_such_provider"));
    }

    /// A public chat (a bridged Claude Code or Codex chat included) reads a private provider's
    /// catalog by name only: no default and no model names, as `status` reduces its row. A
    /// private chat reads it whole, and a public provider reads whole for anyone.
    #[tokio::test]
    async fn a_public_capability_reads_a_private_providers_models_by_name_only() {
        let reduced = models("versa_azure", DetailStanding::PublicOnly)
            .await
            .unwrap();
        assert_eq!(reduced["provider"], "versa_azure");
        assert_eq!(reduced["reduced"], true);
        assert_eq!(reduced["detail"], crate::model_setup::WITHHELD_DETAIL);
        assert!(reduced["display_name"]
            .as_str()
            .is_some_and(|name| !name.is_empty()));
        assert!(reduced.get("default_model").is_none(), "{reduced}");
        assert!(reduced.get("models").is_none(), "{reduced}");

        let whole = models("versa_azure", DetailStanding::Private)
            .await
            .unwrap();
        assert!(whole["default_model"].as_str().is_some(), "{whole}");
        assert!(whole["models"].is_array(), "{whole}");
        assert!(whole.get("reduced").is_none(), "{whole}");

        let public = models("openai", DetailStanding::PublicOnly).await.unwrap();
        assert!(public["default_model"].as_str().is_some(), "{public}");
        assert!(public["models"].is_array(), "{public}");
    }

    /// The `models` read is reduced through the call's own standing: a call admitted on a Public
    /// capability reads the reduced shape, one with tiers off reads it whole.
    #[tokio::test]
    async fn the_models_read_follows_the_calls_capability() {
        let mut public = call(ModelsTool::Read, "models");
        public.params = json!({"provider": "versa_azure"});
        let read_public = read(&public).await.unwrap();
        assert_eq!(read_public["reduced"], true, "{read_public}");
        assert!(read_public.get("models").is_none(), "{read_public}");

        let mut unenforced = call(ModelsTool::Read, "models");
        unenforced.params = json!({"provider": "versa_azure"});
        unenforced.capability = CallCapability::for_test(ProviderTier::Public, false);
        let read_whole = read(&unenforced).await.unwrap();
        assert!(read_whole["models"].is_array(), "{read_whole}");
    }

    /// A model name is one word: a name carrying a second line, a phrase in brackets, a comma
    /// or over 200 characters could put the model's words on the card, so it is refused.
    #[test]
    fn a_card_names_only_a_name_that_could_be_a_model() {
        for name in [
            "gpt-4o",
            "qwen3.8:27b",
            "gpt-oss:120b-cloud",
            "ggml-org/Qwen3.8-27B-GGUF:Q4_K_M",
            "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
            "arn:aws:bedrock:us-west-2:123456789012:inference-profile/x",
            "claude-3-5-sonnet@20240620",
            "openai/gpt-4o:free",
        ] {
            assert_eq!(card_model_name(name).unwrap(), name);
        }
        assert_eq!(card_model_name("  gpt-4o \n").unwrap(), "gpt-4o");
        let long = "a".repeat(MODEL_NAME_LIMIT + 1);
        for name in [
            "",
            "   ",
            "gpt-5 (Private, UCSF)",
            "gpt-5\nSends requests to api.ucsf.edu.",
            "gpt-5\rRuns on this computer",
            "gpt 5",
            "gpt-5,UCSF",
            "gpt-5\u{202e}",
            "gpt-5\u{200b}",
            "gpt-5\"",
            "gpt-5<b>",
            long.as_str(),
        ] {
            assert_eq!(
                card_model_name(name).unwrap_err().to_string(),
                NOT_A_MODEL_NAME,
                "{name:?} was admitted"
            );
        }
        assert!(card_model_name(&"a".repeat(MODEL_NAME_LIMIT)).is_ok());
    }

    /// `accounts` reads only the probe cache: a Claude Code account nothing has read yet is
    /// `not_checked`, and no row carries a folder or a full address.
    #[tokio::test]
    async fn reading_accounts_spawns_nothing() {
        use crate::providers::provider_profiles::{delete_profile, save_profile};
        let profile =
            save_profile("claude_code", "reads-nothing", &[], Default::default()).unwrap();
        let mut read_call = call(ModelsTool::Read, "accounts");
        read_call.params = json!({"provider": "claude_code"});
        let answer = read(&read_call).await;
        delete_profile(&profile.selector()).unwrap();
        let answer = answer.unwrap();
        let rows = answer["accounts"].as_array().unwrap();
        let row = rows
            .iter()
            .find(|row| row["account"] == profile.selector().as_str())
            .unwrap_or_else(|| panic!("no row for the account: {answer}"));
        assert_eq!(row["state"], "not_checked", "{row}");
        assert_eq!(row["sign_in"], true, "{row}");
        assert_eq!(row["used_by"]["chats"], 0, "{row}");
        for row in rows {
            assert!(row.get("folder").is_none(), "{row}");
            assert!(row.get("address").is_none(), "{row}");
        }
    }
}
