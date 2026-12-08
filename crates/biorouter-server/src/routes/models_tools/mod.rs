//! The daemon's Model setup host: what `models__read` and `models__change` do in a chat
//! (Models design, "The chat tools", PR 4).
//!
//! Reads are the core's ([`tool_host::read`]); every change here waits for the person on a
//! proof-backed card whose text the daemon writes from its own records: the provider's display
//! name, its tier and institution, and the address its key goes to, with a warning line when
//! that is not the provider's default. The model supplies identifiers only (a provider id, a
//! model name); never a value, a URL or a card's words.
//!
//! - `set_up_provider` opens the provider credential card (`model_setup::credentials`): the
//!   person types the key into a password box, a candidate check runs before anything is saved,
//!   and then a check job runs.
//! - `check` asks first, listing each target with its address, then runs one check job.
//! - `set_default`, `set_worker` and `set_crew_task_model` write one setting each.
//! - `switch_chat` previews the model's tier and DR-26 warnings from metadata, then binds
//!   through Gate A's body with [`BindStanding::from_approved_card`](crate::routes::agent).
//! - `remove_provider_key` removes the provider's secret keys only.
//!
//! One card at a time per chat. Every result passes through the core reduction for a Public
//! capability, so a public chat (a bridged Claude Code or Codex chat included) reads a private
//! provider as `GET /models/status` shows it to a caller without private standing.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use biorouter::config::Config;
use biorouter::conversation::message::ProviderCardLine;
use biorouter::conversation::tool_preview::ToolPreview;
use biorouter::model_setup::checks::{CheckJobView, TargetPhase, TargetProgress};
use biorouter::model_setup::credentials::{self, CardOutcome, CardTarget};
use biorouter::model_setup::destinations::{self, Destination};
use biorouter::model_setup::preview::PreviewAxes;
use biorouter::model_setup::status::ModelRow;
use biorouter::model_setup::tool_host::{
    self, display_name, ModelProgress, ModelSetupHost, ModelsTool, ModelsToolCall,
};
use biorouter::model_setup::{self as setup, checks, CheckTarget, DetailStanding, KeyMap};
use biorouter::pending_user_action::{
    user_proof_available, ProvenApproval, ToolApprovalRequest, UserActionOutcome, UserActionRequest,
};
use biorouter::permission::tool_risk::ToolRisk;
use biorouter::privacy::ProviderTier;
use biorouter::providers::base::{ProviderMetadata, ProviderType};
use biorouter::providers::coding_agent::accounts::{self, SignOut};
use biorouter::providers::coding_agent::discovery::CodingAgentKind;
use biorouter::providers::decision::install::{self as decision_install, DecisionInstaller};
use biorouter::providers::provider_profiles::{self, parse_profile_selector};
use serde_json::{json, Map, Value};

use crate::routes::crew_tools::{within_call, within_the_bridge};
use crate::state::AppState;

mod downloads;
mod steps;

/// How long an approval card waits for the person.
pub(crate) const APPROVAL_TTL: Duration = Duration::from_secs(600);
/// How long a call waits for its check job before answering with the job's id.
const CHECK_WAIT: Duration = Duration::from_secs(180);
/// How often a call waiting for its check reads the job to update the tool row's live line.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// How much of a card's arguments its preview shows.
const CARD_PAYLOAD_CHARS: usize = 2_000;

/// Said when a second card is asked for while one is open in the chat.
pub const CARD_OPEN: &str = "A card is already open in this chat.";
/// Said where no person's proof can be obtained.
pub(crate) const NO_PROOF: &str = tool_host::CHANGE_UNAVAILABLE;
/// Said when a bridged call has no time left to show a card.
pub const NO_TIME_LEFT: &str =
    "There was no time left to show the card, so nothing was changed. Ask again.";
/// Said when an address changed while the card was open.
pub const ADDRESS_CHANGED_WHILE_OPEN: &str =
    "The address a key goes to changed while the card was open, so nothing was changed. Ask again to see the new address.";
/// Said when a card was allowed but the chat was stopped before the change ran.
pub(crate) const STOPPED_BEFORE_IT_RAN: &str =
    "Nothing was changed: the chat was stopped before it ran.";
/// Said when the chat was stopped while its card was open.
pub const STOPPED_WHILE_OPEN: &str = "Nothing was changed: the chat was stopped.";
/// Said for a coding agent, which signs in with its own CLI and holds no key here.
pub(crate) const CODING_AGENT_HAS_NO_KEY: &str = "Claude Code and Codex sign in with their own CLI, so Biorouter keeps no key for them. Sign in from the Models page or in a terminal.";
/// Said on a card for an Ollama cloud tag, whose provider line names the local Ollama it
/// reaches first.
pub(crate) const OLLAMA_CLOUD_LINE: &str =
    "Ollama sends this model to ollama.com, so it is public.";
/// Said when `remove_provider_key` names an account (fix H2): an account's key is removed with
/// the account.
pub(crate) const THAT_IS_AN_ACCOUNT: &str = "That is an account. Use remove_account to remove it.";
/// Said when `add_account` names an account rather than a provider.
pub(crate) const ADD_ACCOUNT_TAKES_A_PROVIDER: &str =
    "add_account takes a provider id, such as openai or claude_code, not an account id.";
/// Said when `sign_out` names something that is not a stored Claude Code or Codex account.
pub(crate) const SIGN_OUT_TAKES_AN_ACCOUNT: &str =
    "sign_out takes a stored Claude Code or Codex account id (claude_code@lab), from models__read accounts.";
/// Said when `remove_account` names a provider's own setup rather than a stored account.
pub(crate) const REMOVE_TAKES_AN_ACCOUNT: &str = "remove_account takes a stored account id (provider@name), from models__read accounts. A provider's own key is removed with remove_provider_key.";
/// Said on a card for a private provider sent to an address that is not its own.
pub(crate) const MOVED_ADDRESS_LINE: &str =
    "Its address is not the provider's own, so it is public.";

/// The daemon's [`ModelSetupHost`].
pub struct ChatModelsHost {
    state: Arc<AppState>,
    /// What `install_decision_model` installs through: the installer the
    /// `/decisions/models/install` route uses.
    decisions: &'static DecisionInstaller,
}

/// Install the daemon's host, so the `models` capability offers its tools. First install wins.
pub fn install(state: Arc<AppState>) {
    install_with_decision_installer(state, decision_install::installer());
}

/// [`install`], over a given decision-model installer: a test hands in one whose Llama Server
/// downloads nothing, as the decision routes' tests do (`decisions::routes_with_service`).
pub fn install_with_decision_installer(
    state: Arc<AppState>,
    decisions: &'static DecisionInstaller,
) {
    tool_host::install(Arc::new(ChatModelsHost { state, decisions }));
}

/// The chats with a Model setup card open, so a second call waits for none.
static OPEN_CARDS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// One chat's claim on its one card, released when dropped.
struct OneCard(String);

impl OneCard {
    fn claim(session_id: &str) -> Result<Self> {
        let mut open = OPEN_CARDS.lock().unwrap_or_else(PoisonError::into_inner);
        if !open.insert(session_id.to_string()) {
            bail!(CARD_OPEN);
        }
        Ok(Self(session_id.to_string()))
    }
}

impl Drop for OneCard {
    fn drop(&mut self) {
        OPEN_CARDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

#[async_trait::async_trait]
impl ModelSetupHost for ChatModelsHost {
    fn changes(&self) -> bool {
        true
    }

    async fn call(&self, call: ModelsToolCall) -> Result<Value> {
        match call.tool {
            ModelsTool::Read => tool_host::read(&call).await,
            ModelsTool::Change if call.action == "describe" => {
                Ok(tool_host::describe(ModelsTool::Change))
            }
            ModelsTool::Change => {
                if !user_proof_available() {
                    bail!(NO_PROOF);
                }
                let _card = OneCard::claim(&call.session_id)?;
                within_the_bridge(self.change(&call)).await
            }
        }
    }
}

/// A provider this machine knows, with its type, and the registry it was found in.
struct Known {
    metadata: ProviderMetadata,
    provider_type: ProviderType,
    map: KeyMap,
}

async fn known(provider: &str) -> Result<Known> {
    let map = KeyMap::load().await;
    let (metadata, provider_type) = map
        .providers()
        .iter()
        .find(|(metadata, _)| metadata.name == provider)
        .cloned()
        .ok_or_else(|| {
            anyhow!("Biorouter has no provider {provider}. models__read status lists the ids.")
        })?;
    Ok(Known {
        metadata,
        provider_type,
        map,
    })
}

/// What a card that names one model says about it.
struct ModelCard {
    /// The provider, the model and the tier the model previews as, as a headline names them:
    /// "Ollama gpt-oss:120b-cloud (Public)".
    named: String,
    /// `named`, where its requests go, and why its tier is not the provider's own.
    lines: Vec<String>,
    axes: PreviewAxes,
}

impl Known {
    fn destination(&self) -> Destination {
        destinations::describe_among(&self.metadata, self.provider_type, self.map.providers())
    }

    fn line(&self) -> ProviderCardLine {
        self.line_from(self.destination())
    }

    /// The card for `model` on this provider. Its tier and institutions are the ones the
    /// model previews as ([`setup::preview::preview_axes`], metadata only), never the
    /// provider's declared ones: an Ollama cloud tag and a moved address read Public, each with
    /// the line that says why.
    fn model_card(&self, model: &str) -> ModelCard {
        let axes = setup::preview::preview_axes(&self.metadata, self.provider_type, model);
        let mut line = self.line();
        line.tier = tier_word(axes.tier).to_string();
        if axes.tier == ProviderTier::Public {
            // A public model belongs to no institution, whatever its provider declares.
            line.institutions.clear();
        }
        let mut lines = provider_lines(&line, Some(model));
        if axes.cloud_model {
            lines.push(OLLAMA_CLOUD_LINE.to_string());
        }
        if axes.moved_address {
            lines.push(MOVED_ADDRESS_LINE.to_string());
        }
        ModelCard {
            named: lines[0].clone(),
            lines,
            axes,
        }
    }

    fn line_from(&self, destination: Destination) -> ProviderCardLine {
        ProviderCardLine {
            display_name: self.metadata.display_name.clone(),
            tier: tier_word(self.metadata.tier).to_string(),
            institutions: self
                .metadata
                .institutions
                .iter()
                .map(|institution| {
                    institution
                        .display_name
                        .clone()
                        .unwrap_or_else(|| institution.id.clone())
                })
                .collect(),
            host: destination.host,
            note: destination.note,
        }
    }

    /// Claude Code or Codex, the main account or a stored one: told by the provider the id
    /// names, so `claude_code@lab` is a coding agent everywhere a card decides.
    fn is_coding_agent(&self) -> bool {
        matches!(base_provider(&self.metadata.name), "claude_code" | "codex")
    }
}

/// The provider an id names: itself, or an account's provider (`openai@work` is `openai`).
fn base_provider(id: &str) -> &str {
    parse_profile_selector(id)
        .ok()
        .flatten()
        .map_or(id, |(provider, _)| provider)
}

/// Whether `id` names a stored account (`provider@slug`).
fn is_account(id: &str) -> bool {
    matches!(parse_profile_selector(id), Ok(Some(_)))
}

/// What a closed or refused provider card tells the model. Never the person's typed values:
/// only the card's own fixed sentences.
fn not_saved(outcome: UserActionOutcome, rejected: Option<String>, stopped: bool) -> anyhow::Error {
    let mut message = match outcome {
        _ if stopped => "Nothing was saved: the chat was stopped.".to_string(),
        UserActionOutcome::Denied { .. } | UserActionOutcome::Cancelled => {
            "The person closed the card. Nothing was saved.".to_string()
        }
        // The card's own fixed sentence; any other failure reason may carry what the person
        // typed, so it is never read to the model.
        UserActionOutcome::Failed { reason } if reason == credentials::ADDRESS_CHANGED => {
            format!("Nothing was saved. {}", credentials::ADDRESS_CHANGED)
        }
        other => format!("Nothing was saved: the card {}.", other.refusal_detail()),
    };
    if let Some(rejected) = rejected {
        message.push(' ');
        message.push_str(&rejected);
    }
    anyhow!(message)
}

/// The card line for an account that does not exist yet: where its key goes by the account's
/// own defaults, never the first setup's address.
fn new_account_line(known: &Known, account_metadata: &ProviderMetadata) -> ProviderCardLine {
    let keys: Vec<destinations::ResolvedKey> = account_metadata
        .config_keys
        .iter()
        .filter(|key| {
            !key.secret
                && credentials::kind_of(key)
                    == biorouter::conversation::message::SecretFieldKind::Address
        })
        .filter(|key| !key.name.ends_with("_COMMAND") && !key.name.ends_with("_PATH"))
        .map(|key| destinations::ResolvedKey {
            name: key.name.clone(),
            declared_default: key.default.clone(),
            current: None,
        })
        .collect();
    let key_names = account_metadata
        .config_keys
        .iter()
        .filter(|key| key.secret)
        .map(|key| key.name.clone())
        .collect();
    let mut line = known.line_from(destinations::judge(&keys, None, key_names, None));
    line.display_name = account_metadata.display_name.clone();
    line
}

/// The settings that start new chats, subagents and Crew tasks on `account`, as card lines.
fn uses_of(account: &str) -> Vec<String> {
    use biorouter::agents::default_worker::WORKER_PROVIDER_KEY;
    let config = Config::global();
    let names = |key: &str| config.get_param::<String>(key).ok();
    let mut lines = Vec::new();
    if names("BIOROUTER_PROVIDER").as_deref() == Some(account) {
        lines.push("New chats start on it.".to_string());
    }
    if names(WORKER_PROVIDER_KEY).as_deref() == Some(account) {
        lines.push("Subagents run on it by default.".to_string());
    }
    if config
        .get_param::<Value>("CREW_TASK_MODEL")
        .ok()
        .and_then(|value| value["provider"].as_str().map(str::to_string))
        .as_deref()
        == Some(account)
    {
        lines.push("Crew tasks start on it.".to_string());
    }
    lines
}

/// Which settings name `account`, for the sentence that refuses its removal.
fn in_use_words(account: &str) -> Vec<&'static str> {
    use biorouter::agents::default_worker::WORKER_PROVIDER_KEY;
    let config = Config::global();
    let names = |key: &str| config.get_param::<String>(key).ok();
    let mut words = Vec::new();
    if names("BIOROUTER_PROVIDER").as_deref() == Some(account) {
        words.push("the default model");
    }
    if names(WORKER_PROVIDER_KEY).as_deref() == Some(account) {
        words.push("the worker model");
    }
    if config
        .get_param::<Value>("CREW_TASK_MODEL")
        .ok()
        .and_then(|value| value["provider"].as_str().map(str::to_string))
        .as_deref()
        == Some(account)
    {
        words.push("the Crew task model");
    }
    words
}

/// "a", "a and b", "a, b and c".
fn joined(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A stored Claude Code or Codex account, or the sentence every door gives for a main account
/// or anything else. Asked before any card is drawn.
fn stored_agent_account(account: &str) -> Result<CodingAgentKind> {
    match parse_profile_selector(account) {
        Ok(Some((provider, _))) => {
            let kind = CodingAgentKind::from_provider_id(provider)
                .ok_or_else(|| anyhow!(SIGN_OUT_TAKES_AN_ACCOUNT))?;
            provider_profiles::get_profile(account)
                .map_err(|error| anyhow!("{account}: {error}"))?;
            Ok(kind)
        }
        Ok(None) => match CodingAgentKind::from_provider_id(account) {
            Some(kind) => {
                bail!(accounts::AccountError::MainAccount(kind.display_name()).to_string())
            }
            None => bail!(SIGN_OUT_TAKES_AN_ACCOUNT),
        },
        Err(_) => bail!(SIGN_OUT_TAKES_AN_ACCOUNT),
    }
}

fn tier_word(tier: ProviderTier) -> &'static str {
    match tier {
        ProviderTier::Private => "private",
        ProviderTier::Public => "public",
    }
}

/// The tier as a card says it in a sentence, the way the provider line and the model menu
/// write it.
fn tier_label(tier: ProviderTier) -> &'static str {
    match tier {
        ProviderTier::Private => "Private",
        ProviderTier::Public => "Public",
    }
}

/// The card lines for one provider, or one model on it: who it is, its tier and institution,
/// and where its requests go, with the warning line when that is not the default.
pub(crate) fn provider_lines(line: &ProviderCardLine, model: Option<&str>) -> Vec<String> {
    let name = match model {
        Some(model) => format!("{} {model}", line.display_name),
        None => line.display_name.clone(),
    };
    let mut who = format!(
        "{} ({}",
        name,
        if line.tier == tier_word(ProviderTier::Private) {
            tier_label(ProviderTier::Private)
        } else {
            tier_label(ProviderTier::Public)
        }
    );
    if !line.institutions.is_empty() {
        who.push_str(", ");
        who.push_str(&line.institutions.join(", "));
    }
    who.push(')');
    let mut lines = vec![who];
    match &line.host {
        Some(host) => lines.push(format!("Sends requests to {host}.")),
        None => lines.push("Runs through its own program; Biorouter sends it no key.".into()),
    }
    if let Some(note) = &line.note {
        lines.push(note.clone());
    }
    lines
}

/// The settings a key-sending change reads, as they were when its card was drawn.
fn snapshots(known: &[&Known]) -> Vec<credentials::DestinationSnapshot> {
    known
        .iter()
        .map(|known| credentials::snapshot(&known.metadata, known.provider_type))
        .collect()
}

/// A provider id and a model name, both required. The model name is one a card may show
/// ([`tool_host::card_model_name`]): the card writes it into its first line, so a name that
/// carries a second line or a phrase is refused before any card is drawn.
fn provider_and_model(params: &Value) -> Result<(String, String)> {
    let provider = tool_host::param_str(params, "provider")?.trim().to_string();
    let model = tool_host::model_param(params, "model")?;
    Ok((provider, model))
}

/// An optional model name, as [`provider_and_model`] admits a required one; absent or blank is
/// `None`.
fn optional_model(params: &Value) -> Result<Option<String>> {
    match params.get("model").and_then(Value::as_str).map(str::trim) {
        None | Some("") => Ok(None),
        Some(model) => tool_host::card_model_name(model).map(Some),
    }
}

fn not_approved(outcome: &UserActionOutcome, stopped: bool) -> anyhow::Error {
    match outcome {
        UserActionOutcome::Denied { .. } => anyhow!("The person declined. Nothing was changed."),
        UserActionOutcome::Approved { .. } => anyhow!(STOPPED_BEFORE_IT_RAN),
        _ if stopped => anyhow!(STOPPED_WHILE_OPEN),
        other => anyhow!(
            "Nothing was changed: the approval {}.",
            other.refusal_detail()
        ),
    }
}

impl ChatModelsHost {
    /// Ask the person on one proof-backed card. Answers the approval's proof once they allowed
    /// it and the chat was not stopped; every other outcome is a refusal saying nothing changed.
    async fn approve(
        &self,
        call: &ModelsToolCall,
        summary: String,
        lines: Vec<String>,
    ) -> Result<Option<ProvenApproval>> {
        self.approve_graded(call, summary, lines, ToolRisk::High)
            .await
    }

    /// [`Self::approve`], with the card's risk grade said by the action: High ("Destructive")
    /// for every change but one that deletes nothing and is undone the same way it was made.
    async fn approve_graded(
        &self,
        call: &ModelsToolCall,
        summary: String,
        lines: Vec<String>,
        risk: ToolRisk,
    ) -> Result<Option<ProvenApproval>> {
        let ttl = within_call(APPROVAL_TTL);
        if ttl.is_zero() {
            bail!(NO_TIME_LEFT);
        }
        let mut arguments = Map::new();
        arguments.insert("action".into(), json!(call.action));
        if let Value::Object(params) = &call.params {
            arguments.extend(params.clone());
        }
        let mut prompt = summary;
        for line in &lines {
            prompt.push('\n');
            prompt.push_str(line);
        }
        let preview = ToolPreview::arguments_within(&arguments, CARD_PAYLOAD_CHARS);
        let request = UserActionRequest::ToolApproval(ToolApprovalRequest {
            tool_name: ModelsTool::Change.name().to_owned(),
            arguments,
            // A prompt offers Allow once and Deny, never Always allow.
            prompt: Some(prompt),
            risk: Some(risk),
            preview: Some(preview),
            requires_user_proof: true,
        });
        let (outcome, proven) = call
            .approvals
            .park(Some(&call.session_id), None, request)
            .wait_for_approval(ttl, Some(&call.cancel))
            .await;
        match outcome {
            UserActionOutcome::Approved { .. } if !call.cancel.is_cancelled() => Ok(proven),
            other => Err(not_approved(&other, call.cancel.is_cancelled())),
        }
    }

    async fn change(&self, call: &ModelsToolCall) -> Result<Value> {
        let standing = call.standing();
        match call.action.as_str() {
            "set_up_provider" => self.set_up_provider(call, standing).await,
            "check" => self.check(call, standing).await,
            "set_default" => self.set_default(call).await,
            "set_worker" => self.set_worker(call).await,
            "set_crew_task_model" => self.set_crew_task_model(call).await,
            "switch_chat" => self.switch_chat(call).await,
            "remove_provider_key" => self.remove_provider_key(call).await,
            "install" => self.install(call).await,
            "sign_in" => self.sign_in(call).await,
            "download_local" => self.download_local(call).await,
            "install_decision_model" => self.install_decision_model(call).await,
            "install_speech_model" => self.install_speech_model(call).await,
            "select_speech_model" => self.select_speech_model(call).await,
            "add_account" => self.add_account(call, standing).await,
            "rename_account" => self.rename_account(call).await,
            "sign_out" => self.sign_out(call).await,
            "remove_account" => self.remove_account(call).await,
            other => bail!(
                "models__change has no action {other}. Its actions: {}.",
                tool_host::CHANGE_ACTIONS.join(", ")
            ),
        }
    }

    async fn set_up_provider(
        &self,
        call: &ModelsToolCall,
        standing: DetailStanding,
    ) -> Result<Value> {
        let provider = tool_host::param_str(&call.params, "provider")?;
        let model = optional_model(&call.params)?;
        let known = known(provider).await?;
        if known.is_coding_agent() {
            bail!(CODING_AGENT_HAS_NO_KEY);
        }
        if credentials::card_fields(&known.metadata).is_empty() {
            bail!(
                "{} needs no key or setting here. Use models__change check to see whether it works.",
                known.metadata.display_name
            );
        }
        let ttl = within_call(credentials::CARD_TTL);
        if ttl.is_zero() {
            bail!(NO_TIME_LEFT);
        }
        // An account's card writes that account and nothing else (fix H1).
        let target =
            CardTarget::for_provider(provider).map_err(|error| anyhow!("{provider}: {error}"))?;
        let parked = credentials::park_provider_card(
            &call.session_id,
            &known.metadata,
            known.provider_type,
            known.line(),
            target,
        );
        match parked.wait(ttl, Some(&call.cancel)).await {
            CardOutcome::Saved {
                configured_keys,
                unchecked,
                ..
            } => {
                let target = CheckTarget::chat(provider, model.as_deref());
                let check = self.run_check(call, vec![target], standing).await?;
                Ok(json!({
                    "saved": configured_keys,
                    "saved_without_a_check": unchecked,
                    "check": check,
                }))
            }
            CardOutcome::NotSaved { outcome, rejected } => {
                Err(not_saved(outcome, rejected, call.cancel.is_cancelled()))
            }
        }
    }

    /// `add_account {provider, name}`. A key provider: the provider card with a Name field
    /// first, the account minted at the submit from the typed name. Claude Code or Codex: an
    /// approval card, then the account and its folder, then the sign-in step card.
    async fn add_account(&self, call: &ModelsToolCall, standing: DetailStanding) -> Result<Value> {
        let provider = tool_host::param_str(&call.params, "provider")?
            .trim()
            .to_string();
        if is_account(&provider) {
            bail!(ADD_ACCOUNT_TAKES_A_PROVIDER);
        }
        let name =
            provider_profiles::clean_account_name(tool_host::param_str(&call.params, "name")?)
                .map_err(|error| anyhow!(error.to_string()))?;
        let known = known(&provider).await?;
        let metadata = biorouter::providers::provider_profile_metadata(&provider)
            .await
            .map_err(|_| {
                anyhow!(
                    "{} cannot hold a second account.",
                    known.metadata.display_name
                )
            })?;
        let display = metadata.display_name.clone();
        let name = provider_profiles::available_account_name(&provider, &display, &name)
            .map_err(|error| anyhow!(error.to_string()))?;
        if let Some(kind) = CodingAgentKind::from_provider_id(&provider) {
            let vendor = match kind {
                CodingAgentKind::ClaudeCode => "Claude's",
                CodingAgentKind::Codex => "OpenAI's",
            };
            self.approve(
                call,
                format!("Add a {display} account named {name}."),
                vec![format!(
                    "Biorouter keeps it in its own folder; you sign in next, on {vendor} own page."
                )],
            )
            .await?;
            let profile = provider_profiles::create_account(
                &provider,
                &display,
                &name,
                &metadata.config_keys,
                Default::default(),
            )
            .map_err(|error| anyhow!(error.to_string()))?;
            provider_profiles::provision_native_home(&profile)
                .map_err(|error| anyhow!(error.to_string()))?;
            let account = profile.selector();
            accounts::invalidate(&account);
            let sign_in = match self.sign_in_account(call, &account).await {
                Ok(answer) => answer,
                Err(error) => json!({"not_signed_in": error.to_string()}),
            };
            return Ok(json!({"account": account, "name": name, "sign_in": sign_in}));
        }
        let target = CardTarget::NewAccount {
            provider: provider.clone(),
            suggested_name: name,
        };
        if credentials::card_fields_for(&metadata, &target).len() <= 1 {
            bail!("{display} needs no key or setting here, so it has no second account.");
        }
        let ttl = within_call(credentials::CARD_TTL);
        if ttl.is_zero() {
            bail!(NO_TIME_LEFT);
        }
        let line = new_account_line(&known, &metadata);
        let parked = credentials::park_provider_card(
            &call.session_id,
            &metadata,
            known.provider_type,
            line,
            target,
        );
        match parked.wait(ttl, Some(&call.cancel)).await {
            CardOutcome::Saved {
                configured_keys,
                unchecked,
                account: Some(account),
            } => {
                let check = self
                    .run_check(call, vec![CheckTarget::chat(&account, None)], standing)
                    .await?;
                Ok(json!({
                    "account": account,
                    "name": provider_profiles::account_label_for(&account),
                    "saved": configured_keys,
                    "saved_without_a_check": unchecked,
                    "check": check,
                }))
            }
            CardOutcome::Saved { .. } => {
                bail!("The account could not be read back after it was saved.")
            }
            CardOutcome::NotSaved { outcome, rejected } => {
                Err(not_saved(outcome, rejected, call.cancel.is_cancelled()))
            }
        }
    }

    /// `rename_account {account, name}`: an account's name, or a main account's, after a card
    /// that shows the new name in full.
    async fn rename_account(&self, call: &ModelsToolCall) -> Result<Value> {
        let account = tool_host::param_str(&call.params, "account")?
            .trim()
            .to_string();
        let name =
            provider_profiles::clean_account_name(tool_host::param_str(&call.params, "name")?)
                .map_err(|error| anyhow!(error.to_string()))?;
        let known = known(&account).await?;
        let provider = base_provider(&account).to_string();
        let plain = biorouter::providers::provider_profile_metadata(&provider)
            .await
            .map(|metadata| metadata.display_name)
            .unwrap_or_else(|_| known.metadata.display_name.clone());
        // A rename changes only the name a person reads, deletes nothing and is undone by
        // renaming it back, so its card says "Modifies data", not "Destructive". Removing an
        // account keeps High: it deletes the saved key, or signs out and removes the folder.
        self.approve_graded(
            call,
            format!("Rename {} to {name}.", known.metadata.display_name),
            vec![format!("New name: {name}")],
            ToolRisk::Medium,
        )
        .await?;
        provider_profiles::rename_account(&account, &plain, &name)
            .map_err(|error| anyhow!(error.to_string()))?;
        Ok(json!({"account": account, "name": name}))
    }

    /// `sign_out {account}`: a stored Claude Code or Codex account only. Proves the folder, then
    /// runs the vendor's own sign-out under it.
    async fn sign_out(&self, call: &ModelsToolCall) -> Result<Value> {
        let account = tool_host::param_str(&call.params, "account")?
            .trim()
            .to_string();
        stored_agent_account(&account)?;
        let known = known(&account).await?;
        let mut lines = vec!["Chats on it stop until you sign in again.".to_string()];
        lines.extend(uses_of(&account));
        self.approve(
            call,
            format!("Sign {} out on this computer.", known.metadata.display_name),
            lines,
        )
        .await?;
        let row = accounts::sign_out(&account)
            .await
            .map_err(|error| anyhow!(error.to_string()))?;
        Ok(json!({
            "account": row.account,
            "state": row.state,
            "plan": row.plan,
            "account_hint": row.hint,
        }))
    }

    /// `remove_account {account}`: a stored account only. Refused while it is the default, worker
    /// or Crew task model; a Claude Code or Codex account is signed out first.
    async fn remove_account(&self, call: &ModelsToolCall) -> Result<Value> {
        let account = tool_host::param_str(&call.params, "account")?
            .trim()
            .to_string();
        if !is_account(&account) {
            if let Some(kind) = CodingAgentKind::from_provider_id(&account) {
                bail!(accounts::AccountError::MainAccount(kind.display_name()).to_string());
            }
            bail!(REMOVE_TAKES_AN_ACCOUNT);
        }
        let known = known(&account).await?;
        let display = known.metadata.display_name.clone();
        let in_use = in_use_words(&account);
        if !in_use.is_empty() {
            bail!(
                "{display} is {}. Choose another before removing it. Nothing was changed.",
                joined(&in_use)
            );
        }
        let chats = self
            .state
            .session_manager()
            .count_sessions_on_provider(&account)
            .await
            .unwrap_or(0);
        let mut lines = Vec::new();
        if known.is_coding_agent() {
            lines.push("Signs it out on this computer first, then removes its folder.".to_string());
        } else {
            lines.push("Removes its saved key and settings.".to_string());
        }
        lines.push(format!(
            "Chats on it ({chats}) will ask you to choose another model."
        ));
        self.approve(call, format!("Remove {display}."), lines)
            .await?;
        accounts::remove_account(&account, SignOut::First)
            .await
            .map_err(|error| anyhow!(error.to_string()))?;
        Ok(json!({"removed": account}))
    }

    /// Start one check job for `targets` in this chat, wait for it (bounded by the call's
    /// deadline), and answer its view reduced for `standing`. While it waits, the tool row's
    /// live line says what runs ([`progress_line`]), so a check is never a silent spinner.
    async fn run_check(
        &self,
        call: &ModelsToolCall,
        targets: Vec<CheckTarget>,
        standing: DetailStanding,
    ) -> Result<Value> {
        let jobs = checks::jobs();
        let id = jobs.start(targets, Some(call.session_id.clone()));
        let map = KeyMap::load().await;
        let deadline = tokio::time::Instant::now() + within_call(CHECK_WAIT);
        let finished = jobs.wait(&id);
        tokio::pin!(finished);
        let mut shown = None;
        let view = loop {
            if let (Some(progress), Some(view)) = (&call.progress, jobs.view(&id)) {
                let name = |target: &CheckTarget| display_name(&map, target);
                let now = (progress_line(&view, name), progress_models(&view, name));
                if shown.as_ref() != Some(&now) {
                    progress.say(now.0.clone(), &now.1);
                    shown = Some(now);
                }
            }
            tokio::select! {
                view = &mut finished => break view,
                () = tokio::time::sleep(PROGRESS_EVERY) => {}
                () = tokio::time::sleep_until(deadline) => break None,
                () = call.cancel.cancelled() => break jobs.cancel(&id),
            }
        };
        match view {
            Some(view) => tool_host::job_result(view, standing, &map),
            None => Ok(json!({
                "job_id": id,
                "running": true,
                "note": "The check is still running. Read it with models__read checks and this job_id.",
            })),
        }
    }

    async fn check(&self, call: &ModelsToolCall, standing: DetailStanding) -> Result<Value> {
        let targets: Vec<CheckTarget> = match call.params.get("targets") {
            None | Some(Value::Null) => {
                let rows: Vec<ModelRow> = setup::status::rows().await;
                tool_host::every_set_up_chat_target(&rows)
            }
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    let provider = tool_host::param_str(item, "provider")?;
                    let model = optional_model(item)?;
                    Ok(CheckTarget::chat(provider, model.as_deref()))
                })
                .collect::<Result<_>>()?,
            Some(_) => bail!("targets must be a list of {{provider, model?}}."),
        };
        if targets.is_empty() {
            bail!("No chat model is set up yet, so there is nothing to check.");
        }
        let mut providers = Vec::new();
        let mut lines = Vec::new();
        for target in &targets {
            let known = known(target.base_provider()).await?;
            // The model this check will use, read from settings alone, so the card states
            // that model's tier: a cloud tag on a local provider reads Public here too.
            let model = checks::resolve_chat_model(target, Some(&known.metadata.default_model));
            lines.extend(match model {
                Some(model) => known.model_card(&model).lines,
                None => provider_lines(&known.line(), None),
            });
            providers.push(known);
        }
        let before = snapshots(&providers.iter().collect::<Vec<_>>());
        let summary = match targets.len() {
            1 => "Check this model with a few short requests?".to_string(),
            count => format!("Check {count} models with a few short requests each?"),
        };
        self.approve(call, summary, lines).await?;
        if snapshots(&providers.iter().collect::<Vec<_>>()) != before {
            bail!(ADDRESS_CHANGED_WHILE_OPEN);
        }
        self.run_check(call, targets, standing).await
    }

    async fn set_default(&self, call: &ModelsToolCall) -> Result<Value> {
        let (provider, model) = provider_and_model(&call.params)?;
        let known = known(&provider).await?;
        let card = known.model_card(&model);
        let summary = format!("New chats will start on {}.", card.named);
        self.approve(call, summary, card.lines).await?;
        crate::routes::config_management::write_default_provider(provider.clone(), model.clone())
            .await
            .map_err(|error| anyhow!("The default model was not changed: {error}"))?;
        Ok(json!({"default": {"provider": provider, "model": model}}))
    }

    async fn set_worker(&self, call: &ModelsToolCall) -> Result<Value> {
        use biorouter::agents::default_worker::{WORKER_MODEL_KEY, WORKER_PROVIDER_KEY};
        let config = Config::global();
        if call.params.get("clear").and_then(Value::as_bool) == Some(true) {
            self.approve(
                call,
                "Subagents will run on their chat's own model unless a spawn names another."
                    .to_string(),
                Vec::new(),
            )
            .await?;
            for key in [WORKER_PROVIDER_KEY, WORKER_MODEL_KEY] {
                let _ = config.delete(key);
            }
            return Ok(json!({"worker": null}));
        }
        let (provider, model) = provider_and_model(&call.params)?;
        let known = known(&provider).await?;
        let card = known.model_card(&model);
        let summary = format!(
            "Subagents will run on {} unless a spawn names another model.",
            card.named
        );
        self.approve(call, summary, card.lines).await?;
        config
            .set_params(&[
                (WORKER_PROVIDER_KEY, provider.as_str()),
                (WORKER_MODEL_KEY, model.as_str()),
            ])
            .map_err(|error| anyhow!("The worker model was not changed: {error}"))?;
        Ok(json!({"worker": {"provider": provider, "model": model}}))
    }

    async fn set_crew_task_model(&self, call: &ModelsToolCall) -> Result<Value> {
        const CREW_TASK_MODEL: &str = "CREW_TASK_MODEL";
        let config = Config::global();
        if call
            .params
            .get("same_as_new_chats")
            .and_then(Value::as_bool)
            == Some(true)
        {
            self.approve(
                call,
                "Crew tasks will start on the model new chats start on.".to_string(),
                Vec::new(),
            )
            .await?;
            let _ = config.delete(CREW_TASK_MODEL);
            return Ok(json!({"crew_task_model": null}));
        }
        let (provider, model) = provider_and_model(&call.params)?;
        let known = known(&provider).await?;
        let card = known.model_card(&model);
        let summary = format!("Crew tasks will start on {}.", card.named);
        self.approve(call, summary, card.lines).await?;
        config
            .set_param(
                CREW_TASK_MODEL,
                json!({"provider": provider, "model": model}),
            )
            .map_err(|error| anyhow!("The Crew task model was not changed: {error}"))?;
        Ok(json!({"crew_task_model": {"provider": provider, "model": model}}))
    }

    async fn switch_chat(&self, call: &ModelsToolCall) -> Result<Value> {
        let (provider, model) = provider_and_model(&call.params)?;
        let known = known(&provider).await?;
        // The chat that called is running a turn, so its agent is live. `peek_agent`, never
        // `get_agent`: a miss there mints a bare placeholder agent for the id, and the switch
        // would bind that instead of the chat.
        let agent = self
            .state
            .peek_agent(&call.session_id)
            .await
            .ok_or_else(|| anyhow!("This chat could not be reached. Nothing was changed."))?;
        let ModelCard {
            named,
            mut lines,
            axes,
        } = known.model_card(&model);
        for (_, warning) in agent
            .extension_manager
            .cross_affiliation_preview(axes.tier, axes.affiliation)
            .await
        {
            lines.push(warning);
        }
        lines.push(
            "Ends Biorouter Copilot's and the Biorouter Browser's permission in this chat, if either has one."
                .to_string(),
        );
        let summary = format!("This chat will use {named} from your next message.");
        let before = snapshots(&[&known]);
        let proven = self.approve(call, summary, lines).await?.ok_or_else(|| {
            anyhow!("The approval could not be confirmed as yours. Nothing was changed.")
        })?;
        if snapshots(&[&known]) != before {
            bail!(ADDRESS_CHANGED_WHILE_OPEN);
        }
        let model_config = biorouter::model::ModelConfig::new(&model)
            .map_err(|error| anyhow!("{model} is not a model name Biorouter can use: {error}"))?;
        match crate::routes::agent::bind_chat_from_approved_card(
            &agent,
            &call.session_id,
            &provider,
            model_config,
            proven,
        )
        .await
        {
            Ok(notice) => Ok(json!({
                "switched": {"provider": provider, "model": model},
                "note": "The new model answers the person's next message.",
                "cross_affiliation_notice": (!notice.is_empty()).then_some(notice),
            })),
            Err(refusal) => bail!(crate::routes::agent::bind_refusal_text(&refusal)),
        }
    }

    async fn remove_provider_key(&self, call: &ModelsToolCall) -> Result<Value> {
        use biorouter::agents::default_worker::WORKER_PROVIDER_KEY;
        let provider = tool_host::param_str(&call.params, "provider")?;
        if is_account(provider.trim()) {
            bail!(THAT_IS_AN_ACCOUNT);
        }
        let known = known(provider).await?;
        let secrets: Vec<String> = known
            .metadata
            .config_keys
            .iter()
            .filter(|key| key.secret)
            .map(|key| key.name.clone())
            .collect();
        if secrets.is_empty() {
            bail!(
                "{} has no saved key to remove.",
                known.metadata.display_name
            );
        }
        let config = Config::global();
        let names = |key: &str| config.get_param::<String>(key).ok();
        let mut lines = Vec::new();
        if names("BIOROUTER_PROVIDER").as_deref() == Some(provider) {
            lines.push(
                "New chats start on it, so they will not start until another model is chosen."
                    .to_string(),
            );
        }
        if names(WORKER_PROVIDER_KEY).as_deref() == Some(provider) {
            lines.push("Subagents run on it by default.".to_string());
        }
        if config
            .get_param::<Value>("CREW_TASK_MODEL")
            .ok()
            .and_then(|value| value["provider"].as_str().map(str::to_string))
            .as_deref()
            == Some(provider)
        {
            lines.push("Crew tasks start on it.".to_string());
        }
        lines.push("Chats on it stop answering until a key is saved again.".to_string());
        let summary = format!("Removes the saved key for {}.", known.metadata.display_name);
        self.approve(call, summary, lines).await?;
        // Only the keys that were saved: deleting a key the store never held succeeds too.
        let mut removed = Vec::new();
        for key in secrets {
            if config.get_secret::<Value>(&key).is_ok() && config.delete_secret(&key).is_ok() {
                removed.push(key);
            }
        }
        Ok(json!({"removed": removed}))
    }
}

/// A step's name inside a sentence: "Tool call" reads "tool call".
fn in_a_sentence(step: &str) -> String {
    let mut chars = step.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What a target under way is doing: its step, or what it waits for.
fn doing(target: &TargetProgress) -> String {
    match (target.phase, target.step.as_deref()) {
        (TargetPhase::Waiting, _) => in_a_sentence(checks::WAITING_FOR_CHAT),
        (_, Some(step)) => in_a_sentence(step),
        (_, None) => "starting".to_string(),
    }
}

/// How far a check job got with each of its targets, for the list in its tool row. It says of a
/// target what [`progress_line`] does, and how the check of it came out.
fn progress_models(
    view: &CheckJobView,
    name: impl Fn(&CheckTarget) -> String,
) -> Vec<ModelProgress> {
    view.targets
        .iter()
        .map(|target| ModelProgress {
            name: name(&target.target),
            phase: target.phase,
            doing: matches!(target.phase, TargetPhase::Running | TargetPhase::Waiting)
                .then(|| doing(target)),
            outcome: target.result.as_ref().map(|check| check.outcome),
        })
        .collect()
}

/// The tool row's live line for a check job: "Checking OpenAI: reply", or "Checking 2 of 4:
/// Versa API Azure, credentials" when it checks several (design, "Where results show"). It
/// names a target by its provider's display name and a step by its fixed name, never a model,
/// an address or a step's sentence, so it shows nothing a reduced result withholds.
fn progress_line(view: &CheckJobView, name: impl Fn(&CheckTarget) -> String) -> String {
    let total = view.targets.len();
    let finished = view
        .targets
        .iter()
        .filter(|target| matches!(target.phase, TargetPhase::Done | TargetPhase::Stopped))
        .count();
    let current = view
        .targets
        .iter()
        .find(|target| matches!(target.phase, TargetPhase::Running | TargetPhase::Waiting));
    let Some(current) = current else {
        return match view.targets.as_slice() {
            [only] => format!("Checking {}", name(&only.target)),
            _ => format!("Checking {total} models"),
        };
    };
    let doing = doing(current);
    let who = name(&current.target);
    if total == 1 {
        format!("Checking {who}: {doing}")
    } else {
        format!(
            "Checking {} of {total}: {who}, {doing}",
            (finished + 1).min(total)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_card_in_one_chat_is_refused_until_the_first_ends() {
        let first = OneCard::claim("chat-a").unwrap();
        assert_eq!(
            OneCard::claim("chat-a").err().map(|e| e.to_string()),
            Some(CARD_OPEN.to_string())
        );
        // Another chat is unaffected.
        let other = OneCard::claim("chat-b").unwrap();
        drop(first);
        assert!(OneCard::claim("chat-a").is_ok());
        drop(other);
    }

    #[test]
    fn a_card_names_the_provider_its_tier_and_where_it_sends() {
        let lines = provider_lines(
            &ProviderCardLine {
                display_name: "Versa".into(),
                tier: "private".into(),
                institutions: vec!["UCSF".into()],
                host: Some("gateway.example.org".into()),
                note: Some("Sends your key to gateway.example.org, not versa.ucsf.edu.".into()),
            },
            None,
        );
        assert_eq!(lines[0], "Versa (Private, UCSF)");
        assert_eq!(lines[1], "Sends requests to gateway.example.org.");
        assert_eq!(
            lines[2],
            "Sends your key to gateway.example.org, not versa.ucsf.edu."
        );
        let agent = provider_lines(
            &ProviderCardLine {
                display_name: "Claude Code".into(),
                tier: "public".into(),
                institutions: Vec::new(),
                host: None,
                note: None,
            },
            None,
        );
        assert_eq!(agent[0], "Claude Code (Public)");
        assert_eq!(agent.len(), 2);
        let with_model = provider_lines(
            &ProviderCardLine {
                display_name: "OpenAI".into(),
                tier: "public".into(),
                institutions: Vec::new(),
                host: Some("api.openai.com".into()),
                note: None,
            },
            Some("gpt-4o"),
        );
        assert_eq!(with_model[0], "OpenAI gpt-4o (Public)");
    }

    /// A provider this machine knows, with no destination key, so the card reads no setting.
    fn known_private(name: &str, display_name: &str, institutions: &[&str]) -> Known {
        let mut metadata = ProviderMetadata::empty();
        metadata.name = name.to_string();
        metadata.display_name = display_name.to_string();
        metadata.tier = ProviderTier::Private;
        metadata.runs_locally = institutions.is_empty();
        metadata.institutions = institutions
            .iter()
            .map(|id| biorouter::providers::base::AffiliationInstitution {
                id: (*id).to_string(),
                display_name: Some(id.to_uppercase()),
            })
            .collect();
        Known {
            map: KeyMap::from_parts(
                vec![(metadata.clone(), ProviderType::Builtin)],
                Default::default(),
            ),
            metadata,
            provider_type: ProviderType::Builtin,
        }
    }

    /// The card states the tier of the model it names, not the provider's declared one: an
    /// Ollama cloud tag is Public, and the card says why, on every card that names a model.
    #[test]
    fn a_card_states_the_tier_of_the_model_it_names() {
        let ollama = known_private("ollama", "Ollama", &[]);
        let cloud = ollama.model_card("gpt-oss:120b-cloud");
        assert_eq!(cloud.named, "Ollama gpt-oss:120b-cloud (Public)");
        assert_eq!(cloud.axes.tier, ProviderTier::Public);
        assert!(cloud.lines.iter().any(|line| line == OLLAMA_CLOUD_LINE));
        assert!(
            !cloud.lines.iter().any(|line| line.contains("(Private")),
            "{:?}",
            cloud.lines
        );

        let local = ollama.model_card("qwen3.8:27b");
        assert_eq!(local.named, "Ollama qwen3.8:27b (Private)");
        assert!(!local.lines.iter().any(|line| line == OLLAMA_CLOUD_LINE));

        let versa = known_private("versa_azure", "Versa API Azure", &["ucsf"]);
        let card = versa.model_card("gpt-5.5");
        assert_eq!(card.named, "Versa API Azure gpt-5.5 (Private, UCSF)");
    }

    fn progress(provider: &str, phase: TargetPhase, step: Option<&str>) -> checks::TargetProgress {
        checks::TargetProgress {
            target: CheckTarget::chat(provider, Some("a-model-name")),
            phase,
            step: step.map(str::to_string),
            note: None,
            steps: Vec::new(),
            result: None,
        }
    }

    fn view(targets: Vec<checks::TargetProgress>) -> CheckJobView {
        CheckJobView {
            id: "job".into(),
            done: false,
            stopped: false,
            started_at: chrono::Utc::now(),
            targets,
        }
    }

    /// The live line says which model and which step, and never a model name.
    #[test]
    fn the_live_line_names_the_target_and_its_step() {
        let name = |target: &CheckTarget| match target.provider.as_str() {
            "openai" => "OpenAI".to_string(),
            "versa_azure" => "Versa API Azure".to_string(),
            other => other.to_string(),
        };
        assert_eq!(
            progress_line(
                &view(vec![progress("openai", TargetPhase::Queued, None)]),
                name
            ),
            "Checking OpenAI"
        );
        assert_eq!(
            progress_line(
                &view(vec![progress(
                    "openai",
                    TargetPhase::Running,
                    Some("Tool call")
                )]),
                name
            ),
            "Checking OpenAI: tool call"
        );
        let several = view(vec![
            progress("openai", TargetPhase::Done, None),
            progress("versa_azure", TargetPhase::Running, Some("Reply")),
            progress("anthropic", TargetPhase::Queued, None),
            progress("google", TargetPhase::Queued, None),
        ]);
        let line = progress_line(&several, name);
        assert_eq!(line, "Checking 2 of 4: Versa API Azure, reply");
        assert!(!line.contains("a-model-name"));
        // The same job as the tool row's list reads it, in the notification the row receives.
        let (sender, mut lines) = tokio::sync::mpsc::channel(1);
        tool_host::ToolProgress::new("call", sender).say(line, &progress_models(&several, name));
        let sent = serde_json::to_value(lines.try_recv().expect("the line was sent")).unwrap();
        assert_eq!(
            sent["params"]["_meta"][tool_host::CHECK_PROGRESS_META],
            json!([
                {"name": "OpenAI", "phase": "done"},
                {"name": "Versa API Azure", "phase": "running", "doing": "reply"},
                {"name": "anthropic", "phase": "queued"},
                {"name": "google", "phase": "queued"},
            ]),
            "{sent}"
        );
        assert!(!sent.to_string().contains("a-model-name"), "{sent}");
        assert_eq!(
            progress_line(
                &view(vec![
                    progress("openai", TargetPhase::Queued, None),
                    progress("anthropic", TargetPhase::Queued, None),
                ]),
                name
            ),
            "Checking 2 models"
        );
        assert_eq!(
            progress_line(
                &view(vec![progress("llamacpp", TargetPhase::Waiting, None)]),
                name
            ),
            "Checking llamacpp: waiting for the chat's reply to finish"
        );
    }

    /// `claude_code@lab` is a coding agent wherever a card decides; an account of a key
    /// provider is not.
    #[test]
    fn an_account_is_told_by_its_provider() {
        let mut known = known_private("claude_code@lab", "Claude Code (Lab)", &[]);
        assert!(known.is_coding_agent());
        known.metadata.name = "codex@team".to_string();
        assert!(known.is_coding_agent());
        known.metadata.name = "openai@work".to_string();
        assert!(!known.is_coding_agent());
        assert_eq!(base_provider("openai@work"), "openai");
        assert_eq!(base_provider("openai"), "openai");
        assert!(is_account("openai@work"));
        assert!(!is_account("openai"));
    }

    /// Fix H2, and the main-account refusal, both before any card: neither needs a card host.
    #[test]
    fn a_main_account_or_an_account_key_is_refused_by_name() {
        assert_eq!(
            stored_agent_account("claude_code").unwrap_err().to_string(),
            "Biorouter does not sign out your main Claude Code account. It is yours to sign out, in your own terminal."
        );
        assert_eq!(
            stored_agent_account("codex").unwrap_err().to_string(),
            "Biorouter does not sign out your main Codex account. It is yours to sign out, in your own terminal."
        );
        assert_eq!(
            stored_agent_account("openai@work").unwrap_err().to_string(),
            SIGN_OUT_TAKES_AN_ACCOUNT
        );
        assert_eq!(
            THAT_IS_AN_ACCOUNT,
            "That is an account. Use remove_account to remove it."
        );
    }

    #[test]
    fn uses_are_joined_in_a_sentence() {
        assert_eq!(joined(&["the default model"]), "the default model");
        assert_eq!(
            joined(&[
                "the default model",
                "the worker model",
                "the Crew task model"
            ]),
            "the default model, the worker model and the Crew task model"
        );
    }
}
