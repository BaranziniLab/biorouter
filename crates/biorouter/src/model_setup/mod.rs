//! Model setup: one place that knows, for every chat provider, coding agent,
//! decision model and speech model, whether it is set up, where its key goes,
//! and whether it worked the last time a person asked Biorouter to check it.
//!
//! - [`status`] builds the rows `GET /models/status` and `biorouter models
//!   status` show.
//! - [`checks`] runs a check: a few short requests per target, each step with
//!   its own timeout, at most four targets at once, in one daemon job.
//! - [`store`] keeps one result file per target and the changed-at markers that
//!   drop a result when Biorouter itself changes that target's settings.
//! - [`destinations`] answers where a target's key goes, and holds the one
//!   destination rule the HTTP config routes apply.
//! - [`tool_host`] answers the `models` capability's chat tools, and
//!   [`credentials`] holds the provider credential card they open; [`preview`]
//!   reads a model's tier from metadata for the card that switches a chat.
//!
//! Design: `docs/providers/model-setup.md` (PR 1 of that plan).
//!
//! ## When a result goes stale
//!
//! Configuration writes are observed, not listed. [`observe_config_writes`]
//! registers one observer on `Config::global()` (the daemon and the CLI both
//! call it at start), and `Config` tells it the NAMES of the keys every write
//! changed, never their values. The observer records a changed-at marker per
//! name; a target's result is dropped when a marker for a name it reads
//! ([`KeyMap::reads`]) is newer than the check that produced it. Writes that are
//! not configuration (a local model downloaded, deleted or installed, a coding
//! agent's CLI updated) call [`changed`], and only the callers the census in
//! `checks::tests::only_listed_writers_call_changed` names may.
//!
//! A change made outside Biorouter (a hand edit of `config.yaml`, an
//! environment variable) reaches no observer: the row keeps its last result
//! and its age, and **Check again** shows the truth.

pub mod checks;
pub mod credentials;
pub mod destinations;
pub mod preview;
pub mod status;
pub mod store;
pub mod tool_host;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::catalog::CatalogEvents;
use crate::config::Config;
use crate::providers::base::{ProviderMetadata, ProviderType};
use crate::providers::coding_agent::discovery::CodingAgentKind;
use crate::providers::provider_profiles::parse_profile_selector;

/// What kind of model a target is, which decides the steps its check runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    /// A chat provider: an API (Versa, Bedrock, OpenAI, a custom provider),
    /// Ollama, or Llama Server.
    Chat,
    /// Claude Code or Codex, driven through the person's own vendor CLI.
    CodingAgent,
    /// A decision model.
    Decision,
    /// A speech model for dictation.
    Speech,
}

/// One thing a check can run against.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub struct CheckTarget {
    pub kind: TargetKind,
    /// The provider id (`versa_azure`, `claude_code`, `baseten_decision`), or
    /// `dictation` for a speech model.
    pub provider: String,
    /// The model, when the target names one: always for a decision or speech
    /// model; for a chat provider only when a caller asked for a model other
    /// than the one a check would use now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The provider id speech targets carry.
pub const SPEECH_PROVIDER: &str = "dictation";

impl CheckTarget {
    /// A chat provider, or a coding agent when `provider` is one.
    pub fn chat(provider: &str, model: Option<&str>) -> Self {
        let base = crate::providers::provider_profiles::canonical_provider_name(provider);
        let kind = if CodingAgentKind::from_provider_id(base).is_some() {
            TargetKind::CodingAgent
        } else {
            TargetKind::Chat
        };
        Self {
            kind,
            provider: provider.to_string(),
            model: model.map(str::to_string),
        }
    }

    pub fn decision(provider: &str, model: &str) -> Self {
        Self {
            kind: TargetKind::Decision,
            provider: provider.to_string(),
            model: Some(model.to_string()),
        }
    }

    pub fn speech(model: &str) -> Self {
        Self {
            kind: TargetKind::Speech,
            provider: SPEECH_PROVIDER.to_string(),
            model: Some(model.to_string()),
        }
    }

    /// The target's stable id: `chat/<provider>[/<model>]`, `agent/<provider>`,
    /// `decision/<provider>/<model>` or `speech/<model>`. A model name may hold
    /// `/` or `:`, so it is always the last part.
    pub fn id(&self) -> String {
        let model = self.model.as_deref();
        match (self.kind, model) {
            (TargetKind::Chat, None) => format!("chat/{}", self.provider),
            (TargetKind::Chat, Some(model)) => format!("chat/{}/{model}", self.provider),
            (TargetKind::CodingAgent, _) => format!("agent/{}", self.provider),
            (TargetKind::Decision, model) => {
                format!("decision/{}/{}", self.provider, model.unwrap_or_default())
            }
            (TargetKind::Speech, model) => format!("speech/{}", model.unwrap_or_default()),
        }
    }

    /// Read an id [`Self::id`] wrote. A bare provider name (`openai`,
    /// `claude_code`) is read as that chat provider, so `biorouter models check
    /// openai` works.
    pub fn parse(id: &str) -> Option<Self> {
        let id = id.trim();
        if id.is_empty() {
            return None;
        }
        let Some((kind, rest)) = id.split_once('/') else {
            return Some(Self::chat(id, None));
        };
        let nonempty = |text: &str| (!text.is_empty()).then(|| text.to_string());
        match kind {
            "chat" => {
                let (provider, model) = match rest.split_once('/') {
                    Some((provider, model)) => (provider, nonempty(model)),
                    None => (rest, None),
                };
                nonempty(provider).map(|provider| Self::chat(&provider, model.as_deref()))
            }
            "agent" => nonempty(rest).map(|provider| Self::chat(&provider, None)),
            "decision" => {
                let (provider, model) = rest.split_once('/')?;
                Some(Self::decision(&nonempty(provider)?, &nonempty(model)?))
            }
            "speech" => nonempty(rest).map(|model| Self::speech(&model)),
            _ => None,
        }
    }

    /// The registered provider id behind this target, with a profile's alias
    /// removed (`openai@work` is `openai`).
    pub fn base_provider(&self) -> &str {
        crate::providers::provider_profiles::canonical_provider_name(&self.provider)
    }
}

/// Keys every target that sends a request over Biorouter's own HTTP client
/// reads, whatever its provider: which servers a request trusts, and the client
/// identity it presents.
pub const GLOBAL_TRANSPORT_KEYS: &[&str] = &[
    "BIOROUTER_CA_CERT_PATH",
    "BIOROUTER_CLIENT_CERT_PATH",
    "BIOROUTER_CLIENT_KEY_PATH",
];

/// Configuration keys that drop no stored result, each with the reason. A
/// destination or capability key missing from both this list and every
/// target's reads fails `every_provider_config_key_maps_to_its_target`.
pub const KEYS_THAT_MAP_TO_NO_TARGET: &[(&str, &str)] = &[
    (
        "BIOROUTER_PROVIDER",
        "chooses which provider new chats use, not how one is reached; a check records the \
         provider and model it used, and a row whose current model differs reads Not checked",
    ),
    (
        "BIOROUTER_MODEL",
        "chooses the default model; a check records the model it used, and a row whose current \
         model differs reads Not checked",
    ),
    (
        "BIOROUTER_LEAD_PROVIDER",
        "the retired lead/worker pair, moved into BIOROUTER_PROVIDER at the next start",
    ),
    (
        "BIOROUTER_LEAD_MODEL",
        "the retired lead/worker pair, moved into BIOROUTER_MODEL at the next start",
    ),
];

/// Which configuration names each target reads, for the staleness rule.
pub struct KeyMap {
    providers: Vec<(ProviderMetadata, ProviderType)>,
    /// A declarative or custom provider's `api_key_env`, by provider id.
    custom_keys: HashMap<String, String>,
}

impl KeyMap {
    /// The registry as it stands now.
    pub async fn load() -> Self {
        let providers = crate::providers::providers().await;
        let custom_keys = crate::config::declarative_providers::credential_references()
            .unwrap_or_default()
            .into_iter()
            .map(|(key, provider)| (provider, key))
            .collect();
        Self::from_parts(providers, custom_keys)
    }

    pub fn from_parts(
        providers: Vec<(ProviderMetadata, ProviderType)>,
        custom_keys: HashMap<String, String>,
    ) -> Self {
        Self {
            providers,
            custom_keys,
        }
    }

    pub fn providers(&self) -> &[(ProviderMetadata, ProviderType)] {
        &self.providers
    }

    /// The tier `target` is held to when deciding who may see its details and
    /// start its check: its provider's declared tier
    /// ([`ProviderMetadata::tier`], a type-level claim that errs toward
    /// Private), and Private for a speech model and for a provider the registry
    /// does not know. A refusal costs less than a leak.
    pub fn tier(&self, target: &CheckTarget) -> crate::privacy::ProviderTier {
        if target.kind == TargetKind::Speech {
            return crate::privacy::ProviderTier::Private;
        }
        self.metadata(target.base_provider())
            .map(|metadata| metadata.tier)
            .unwrap_or(crate::privacy::ProviderTier::Private)
    }

    fn metadata(&self, provider: &str) -> Option<&ProviderMetadata> {
        self.providers
            .iter()
            .map(|(metadata, _)| metadata)
            .find(|metadata| metadata.name == provider)
    }

    /// Whether a write to configuration name `name` (a key, or a custom
    /// provider's or profile's definition name) can change what a check of
    /// `target` would find.
    pub fn reads(&self, target: &CheckTarget, name: &str) -> bool {
        if target.kind == TargetKind::Speech {
            // A speech model reads no configuration a check depends on; its
            // installs and deletes call `changed`.
            return false;
        }
        let base = target.base_provider();
        // The provider's own definition: a custom provider's file, or any of
        // its profiles (`provider@alias`).
        let definition_base = parse_profile_selector(name)
            .ok()
            .flatten()
            .map_or(name, |(provider, _)| provider);
        if definition_base == base || name == target.provider {
            return true;
        }
        let declares = |metadata: &ProviderMetadata| {
            metadata
                .config_keys
                .iter()
                .any(|declared| declared.name.eq_ignore_ascii_case(name))
        };
        if self.metadata(&target.provider).is_some_and(declares)
            || self.metadata(base).is_some_and(declares)
        {
            return true;
        }
        if self
            .custom_keys
            .get(base)
            .is_some_and(|key| key.eq_ignore_ascii_case(name))
        {
            return true;
        }
        let upper = name.to_ascii_uppercase();
        let family = match base {
            "aws_bedrock" | "sagemaker_tgi" => upper.starts_with("AWS_"),
            "ollama" | "ollama_decision" => upper.starts_with("OLLAMA_"),
            "llamacpp" | "llamacpp_decision" => upper.starts_with("LLAMACPP_"),
            "baseten_decision" => upper.starts_with("BASETEN_"),
            // The gateway settings the providers read (`VERSA_AZURE_ENDPOINT`,
            // `VERSA_BEDROCK_REGION` and the rest), which their registry
            // metadata does not list.
            "versa_azure" => upper.starts_with("VERSA_AZURE_"),
            "versa_bedrock" => upper.starts_with("VERSA_BEDROCK_"),
            _ => false,
        };
        if family {
            return true;
        }
        target.kind != TargetKind::CodingAgent && GLOBAL_TRANSPORT_KEYS.contains(&upper.as_str())
    }
}

/// Record that `target` changed in a way that is not a configuration write (a
/// local model downloaded, deleted or installed, or a coding agent's CLI
/// updated), so its stored result is dropped, and tell the Models page. `reason`
/// is logged, never shown.
///
/// Every profile of a coding agent runs the one CLI, so a change to the agent
/// also marks its provider id, which each profile's target reads
/// ([`KeyMap::reads`]).
///
/// ⚠ Only the callers `checks::tests::only_listed_writers_call_changed` names
/// may call this. A configuration write needs no call: the observer sees it.
pub fn changed(target: &CheckTarget, reason: &str) {
    tracing::debug!(target = %target.id(), reason, "model setup changed");
    let store = store::Store::default();
    store.mark_target(&target.id());
    if target.kind == TargetKind::CodingAgent {
        store.mark_names(&[target.base_provider().to_string()]);
        crate::providers::coding_agent::accounts::invalidate_all();
    }
    CatalogEvents::global().publish_models_changed();
}

/// Register the Config write observer on `Config::global()`: each write's
/// changed key names become changed-at markers, and the Models page is told.
/// The daemon (`biorouterd agent`) and the CLI call this at start, so a
/// setting any door writes (a route, a card, an approval, `biorouter
/// configure`) drops the stale result with no list of callers to keep in step.
pub fn observe_config_writes() {
    let store = store::Store::default();
    Config::global().observe_writes(std::sync::Arc::new(move |names: &[String]| {
        store.mark_names(names);
        CatalogEvents::global().publish_models_changed();
    }));
}

/// Whether a caller may see a private row whole: the HTTP layer's answer to
/// "does this caller have private standing" (the user-action proof, a stated
/// private `X-Caller-Provider`, or a `serve` operator whose model is Private),
/// and in the terminal always `Private` (the person's own process).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailStanding {
    Private,
    PublicOnly,
}

/// The line that stands in for a private row's withheld details.
pub const WITHHELD_DETAIL: &str = "Open Models > Chat models for details";

/// Why Check all leaves out a private row for a caller without private
/// standing, who may not start its check (SD-22).
pub const PRIVATE_NEEDS_STANDING: &str = "private; check it from the Biorouter app";

/// A private row as `standing` may see it. Kept: id, name, tier, institution,
/// coarse state, the names of missing keys and the last check's age and
/// outcome. Withheld: the address (shown only as set up or not), the model
/// name, and every step sentence and fix line.
pub fn reduce_for(mut row: status::ModelRow, standing: DetailStanding) -> status::ModelRow {
    if standing == DetailStanding::Private || row.tier != crate::privacy::ProviderTier::Private {
        return row;
    }
    row.reduced = true;
    row.destination = None;
    row.model = None;
    row.last_check = row.last_check.map(reduce_check);
    row.left_out_of_check_all
        .get_or_insert_with(|| PRIVATE_NEEDS_STANDING.to_string());
    row
}

/// Who may see a Claude Code or Codex account's full address and its folder:
/// the person, on a request carrying the user-action proof (their own Models
/// page and Settings) or at their own terminal. Everyone else, private standing
/// or not, gets the hint (P-4). Separate from [`DetailStanding`], which is about
/// tier: a Public account's address is still the person's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressStanding {
    Person,
    Other,
}

/// A row that may carry an account's address or folder.
pub trait AddressRow {
    /// Keep the hint; drop the full address and the folder.
    fn keep_only_the_hint(&mut self);
}

impl AddressRow for crate::providers::coding_agent::accounts::CodingAgentAccount {
    fn keep_only_the_hint(&mut self) {
        crate::providers::coding_agent::accounts::CodingAgentAccount::keep_only_the_hint(self);
    }
}

impl AddressRow for crate::providers::coding_agent::AgentAvailability {
    fn keep_only_the_hint(&mut self) {
        if let crate::providers::coding_agent::AuthState::SignedInSubscription {
            account: Some(address),
            ..
        } = &mut self.auth
        {
            *address =
                crate::providers::coding_agent::accounts::account_hint(address).unwrap_or_default();
        }
    }
}

/// A row as `standing` may see it. Runs before [`reduce_for`], which still
/// withholds a private row's details on top.
pub fn reduce_address<R: AddressRow>(mut row: R, standing: AddressStanding) -> R {
    if standing == AddressStanding::Other {
        row.keep_only_the_hint();
    }
    row
}

/// A job as `standing` may see it: each private target's steps, fix line and
/// model withheld, as [`reduce_for`] withholds them from a row. `map` says
/// which targets are private ([`KeyMap::tier`]).
pub fn reduce_job(
    mut view: checks::CheckJobView,
    standing: DetailStanding,
    map: &KeyMap,
) -> checks::CheckJobView {
    if standing == DetailStanding::Private {
        return view;
    }
    for progress in &mut view.targets {
        if map.tier(&progress.target) != crate::privacy::ProviderTier::Private {
            continue;
        }
        if progress.target.kind == TargetKind::Chat {
            progress.target.model = None;
        }
        for step in &mut progress.steps {
            step.sentence = WITHHELD_DETAIL.to_string();
        }
        progress.result = progress.result.take().map(reduce_check);
    }
    view
}

/// A private target's check result with its sentences withheld.
pub fn reduce_check(mut check: checks::ModelCheck) -> checks::ModelCheck {
    if check.target.kind == TargetKind::Chat {
        check.target.model = None;
    }
    check.model = None;
    for step in &mut check.steps {
        step.sentence = WITHHELD_DETAIL.to_string();
    }
    if check.fix.is_some() {
        check.fix = Some(WITHHELD_DETAIL.to_string());
    }
    check
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Other` keeps the hint and drops the address and the folder on a Public
    /// row too; `Person` keeps both.
    #[test]
    fn only_the_person_sees_an_accounts_address_and_folder() {
        use crate::providers::coding_agent::accounts::{
            account_hint, CodingAgentAccount, CodingAgentAccountState,
        };
        use crate::providers::coding_agent::{AgentAvailability, AuthState, CodingAgentKind};
        let row = CodingAgentAccount {
            account: "claude_code@lab".into(),
            provider: "claude_code".into(),
            display_name: "Claude Code (Lab)".into(),
            name: Some("Lab".into()),
            main: false,
            state: CodingAgentAccountState::SignedIn,
            plan: Some("max".into()),
            address: Some("ada@example.com".into()),
            hint: account_hint("ada@example.com"),
            same_account_as: None,
            checked_at: None,
            folder: Some("/example/native/1".into()),
            detail: None,
            login_command: "biorouter models profile login claude_code@lab".into(),
        };
        let person = reduce_address(row.clone(), AddressStanding::Person);
        assert_eq!(person.address.as_deref(), Some("ada@example.com"));
        assert!(person.folder.is_some());
        let other = reduce_address(row, AddressStanding::Other);
        assert_eq!(other.address, None);
        assert_eq!(other.folder, None);
        assert_eq!(other.hint.as_deref(), Some("a…@example.com"));

        let main = AgentAvailability {
            kind: CodingAgentKind::ClaudeCode,
            provider_id: "claude_code".into(),
            display_name: "Claude Code".into(),
            path: None,
            version: None,
            auth: AuthState::SignedInSubscription {
                plan: Some("max".into()),
                account: Some("ada@example.com".into()),
            },
            login_command: "claude auth login".into(),
            install_hint: String::new(),
        };
        let reduced = reduce_address(main, AddressStanding::Other);
        let text = serde_json::to_string(&reduced).unwrap();
        assert!(!text.contains("ada@example.com"));
        assert!(text.contains("a…@example.com"));
    }

    #[test]
    fn target_ids_round_trip() {
        for target in [
            CheckTarget::chat("openai", None),
            CheckTarget::chat("ollama", Some("qwen3.8:27b")),
            CheckTarget::chat("llamacpp", Some("ggml-org/Qwen3.8-27B-GGUF:Q4_K_M")),
            CheckTarget::chat("claude_code", None),
            CheckTarget::decision("baseten_decision", "joey-1"),
            CheckTarget::decision("ollama_decision", "tev1:0.8b"),
            CheckTarget::speech("base.en"),
        ] {
            assert_eq!(CheckTarget::parse(&target.id()), Some(target.clone()));
        }
        assert_eq!(
            CheckTarget::parse("codex").map(|t| t.kind),
            Some(TargetKind::CodingAgent)
        );
        assert_eq!(CheckTarget::parse("chat/").map(|t| t.id()), None);
        assert_eq!(CheckTarget::parse("bogus/x"), None);
    }

    /// `every_provider_config_key_maps_to_its_target`: every key a provider
    /// declares drops that provider's result; every destination and capability
    /// key drops some target's, or is listed with its reason; and a write
    /// through the Config observer drops exactly the targets that read it.
    #[tokio::test]
    async fn every_provider_config_key_maps_to_its_target() {
        let map = KeyMap::load().await;
        let targets: Vec<CheckTarget> = map
            .providers()
            .iter()
            .map(|(metadata, _)| {
                if crate::providers::decision::chat::is_decision_chat_provider(&metadata.name) {
                    CheckTarget::decision(&metadata.name, &metadata.default_model)
                } else {
                    CheckTarget::chat(&metadata.name, None)
                }
            })
            .collect();
        for ((metadata, _), target) in map.providers().iter().zip(&targets) {
            for declared in &metadata.config_keys {
                assert!(
                    map.reads(target, &declared.name),
                    "{} declares {} but its result would not drop",
                    metadata.name,
                    declared.name
                );
            }
        }
        let no_target: Vec<&str> = KEYS_THAT_MAP_TO_NO_TARGET.iter().map(|(k, _)| *k).collect();
        let keys = crate::providers::destination_keys::DESTINATION_CONFIG_KEYS
            .iter()
            .map(|(key, _)| *key)
            .chain(crate::privacy::CAPABILITY_CONFIG_KEYS.iter().copied());
        for key in keys {
            let read = targets.iter().any(|target| map.reads(target, key));
            assert!(
                read || no_target.contains(&key),
                "{key} is read by no target and has no reason in KEYS_THAT_MAP_TO_NO_TARGET"
            );
            assert!(
                !(read && no_target.contains(&key)),
                "{key} is read by a target, so it must not be listed as mapping to none"
            );
        }

        // Through the observer: a write to OPENAI_HOST drops OpenAI's result and
        // leaves Anthropic's.
        let dir = tempfile::tempdir().unwrap();
        let config = Config::new_with_file_secrets(
            dir.path().join("config.yaml"),
            dir.path().join("secrets.yaml"),
        )
        .unwrap();
        let store = store::Store::at(dir.path().join("checks"));
        let observed = store.clone();
        assert!(
            config.observe_writes(std::sync::Arc::new(move |names: &[String]| {
                observed.mark_names(names)
            }))
        );
        let earlier = chrono::Utc::now() - chrono::Duration::seconds(1);
        for provider in ["openai", "anthropic"] {
            let check =
                checks::ModelCheck::passed_for_tests(CheckTarget::chat(provider, None), earlier);
            store.write_if_fresh(&check, &|_| false);
        }
        config
            .set_param("OPENAI_HOST", "https://proxy.example.org")
            .unwrap();
        config.set_secret("ANTHROPIC_UNRELATED_NOTE", &"x").unwrap();
        let openai = CheckTarget::chat("openai", None);
        let anthropic = CheckTarget::chat("anthropic", None);
        assert!(store
            .current(&openai.id(), &|name| map.reads(&openai, name))
            .is_none());
        assert!(store
            .current(&anthropic.id(), &|name| map.reads(&anthropic, name))
            .is_some());
        config.set_secret("ANTHROPIC_API_KEY", &"sk-test").unwrap();
        assert!(store
            .current(&anthropic.id(), &|name| map.reads(&anthropic, name))
            .is_none());
    }

    /// The observer is told names, never values, and a write that changes
    /// nothing reports nothing.
    #[test]
    fn the_observer_hears_names_not_values() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::new_with_file_secrets(
            dir.path().join("config.yaml"),
            dir.path().join("secrets.yaml"),
        )
        .unwrap();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let sink = heard.clone();
        config.observe_writes(std::sync::Arc::new(move |names: &[String]| {
            sink.lock().unwrap().extend(names.iter().cloned())
        }));
        config
            .set_param("OPENAI_HOST", "https://a.example")
            .unwrap();
        config
            .set_param("OPENAI_HOST", "https://a.example")
            .unwrap();
        config
            .set_secret("OPENAI_API_KEY", &"sk-SECRETVALUE")
            .unwrap();
        config.delete_secret("OPENAI_API_KEY").unwrap();
        let heard = heard.lock().unwrap().clone();
        assert_eq!(heard, ["OPENAI_HOST", "OPENAI_API_KEY", "OPENAI_API_KEY"]);
        assert!(!heard.iter().any(|name| name.contains("SECRETVALUE")));
        assert!(!heard.iter().any(|name| name.contains("a.example")));
    }

    /// Both processes that write settings register the observer at start.
    #[test]
    fn the_cli_registers_the_observer() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for file in [
            "biorouter-cli/src/main.rs",
            "biorouter-server/src/commands/agent.rs",
        ] {
            let text = std::fs::read_to_string(root.join(file)).expect(file);
            assert!(
                text.contains("model_setup::observe_config_writes()"),
                "{file} must register the Config write observer at start"
            );
        }
    }

    #[test]
    fn a_private_row_is_reduced_for_public_standing() {
        let row = status::ModelRow::for_tests("versa_azure", crate::privacy::ProviderTier::Private);
        let whole = reduce_for(row.clone(), DetailStanding::Private);
        assert!(!whole.reduced);
        assert!(whole.destination.is_some());
        let reduced = reduce_for(row, DetailStanding::PublicOnly);
        assert!(reduced.reduced);
        assert!(reduced.destination.is_none());
        assert!(reduced.model.is_none());
        let check = reduced.last_check.expect("the age and outcome stay");
        assert!(check
            .steps
            .iter()
            .all(|step| step.sentence == WITHHELD_DETAIL));
        assert_eq!(check.fix.as_deref(), Some(WITHHELD_DETAIL));
        assert_eq!(
            reduced.left_out_of_check_all.as_deref(),
            Some(PRIVATE_NEEDS_STANDING),
            "a caller who may not start its check is told so on the row"
        );

        let public = status::ModelRow::for_tests("openai", crate::privacy::ProviderTier::Public);
        assert!(!reduce_for(public, DetailStanding::PublicOnly).reduced);
    }

    #[test]
    fn a_private_target_in_a_job_is_reduced_for_public_standing() {
        use checks::{CheckJobView, Outcome, StepResult, TargetPhase, TargetProgress};
        let mut private = ProviderMetadata::empty();
        private.name = "versa_azure".to_string();
        private.tier = crate::privacy::ProviderTier::Private;
        let mut public = ProviderMetadata::empty();
        public.name = "openai".to_string();
        public.tier = crate::privacy::ProviderTier::Public;
        let map = KeyMap::from_parts(
            vec![
                (private, ProviderType::Builtin),
                (public, ProviderType::Builtin),
            ],
            HashMap::new(),
        );
        let progress = |target: CheckTarget| TargetProgress {
            target,
            phase: TargetPhase::Running,
            step: Some("Reply".to_string()),
            note: None,
            steps: vec![StepResult::new(
                "Credentials",
                Outcome::Passed,
                "The key was accepted.",
                5,
            )],
            result: None,
        };
        let view = CheckJobView {
            id: "job-1".to_string(),
            done: false,
            stopped: false,
            started_at: chrono::Utc::now(),
            targets: vec![
                progress(CheckTarget::chat("versa_azure", Some("gpt-5.5"))),
                progress(CheckTarget::chat("openai", Some("gpt-4o"))),
                progress(CheckTarget::speech("base.en")),
                progress(CheckTarget::chat("unknown_provider", None)),
            ],
        };
        let whole = reduce_job(view.clone(), DetailStanding::Private, &map);
        assert_eq!(whole.targets[0].steps[0].sentence, "The key was accepted.");

        let reduced = reduce_job(view, DetailStanding::PublicOnly, &map);
        assert_eq!(reduced.targets[0].target.model, None);
        assert_eq!(reduced.targets[0].steps[0].sentence, WITHHELD_DETAIL);
        assert_eq!(reduced.targets[1].target.model.as_deref(), Some("gpt-4o"));
        assert_eq!(
            reduced.targets[1].steps[0].sentence,
            "The key was accepted."
        );
        assert_eq!(reduced.targets[2].steps[0].sentence, WITHHELD_DETAIL);
        assert_eq!(
            reduced.targets[3].steps[0].sentence, WITHHELD_DETAIL,
            "a provider the registry does not know is held to Private"
        );
    }
}
