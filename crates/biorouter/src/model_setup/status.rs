//! The rows `GET /models/status` and `biorouter models status` show: every
//! chat provider and coding agent, every decision model and every speech model,
//! each with whether it is set up, where its key goes, and its last check.
//!
//! Building the rows sends nothing anywhere. It reads the registry, the saved
//! settings, the stored results and the local servers' own state; a coding
//! agent's sign-in is never probed here (that spawns the vendor CLI), so a row
//! reads Signed out only after a check found it so.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::checks::{self, LocalLoad, ModelCheck, Outcome};
use super::destinations::{self, Destination};
use super::store::Store;
use super::{CheckTarget, KeyMap, TargetKind};
use crate::config::Config;
use crate::privacy::ProviderTier;
use crate::providers::base::{AffiliationInstitution, ProviderMetadata, ProviderType};
use crate::providers::readiness::{provider_readiness, ProviderReadiness};

/// How long the decision model list may take before the rows go without it.
const DECISION_LIST_TIMEOUT: Duration = Duration::from_secs(5);

/// A row's status chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    /// A required key is missing, the runtime is missing, or the model is not
    /// downloaded.
    NotSetUp,
    /// Set up, but no check has run since Biorouter last changed its settings.
    NotChecked,
    Checking,
    /// The last check passed every step it ran.
    Works,
    /// The last check passed its required steps and warned at one.
    Limited,
    /// The last check failed at a step.
    NeedsAttention,
    /// A coding agent whose last check found it signed out.
    SignedOut,
}

/// One row.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ModelRow {
    /// The target's id ([`CheckTarget::id`]), which `POST /models/checks` takes.
    pub id: String,
    pub target: CheckTarget,
    pub display_name: String,
    /// The provider's declared tier: a type-level claim, which may say Private
    /// where a built instance would be Public (a cloud Ollama tag), so it errs
    /// toward reducing a row and toward asking for private standing.
    pub tier: ProviderTier,
    #[serde(default)]
    pub institutions: Vec<AffiliationInstitution>,
    /// It runs on this computer.
    pub local: bool,
    pub state: RowState,
    /// The names of the required keys that are not saved, for Not set up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs_keys: Vec<String>,
    /// Why a row that was set up still cannot run (a coding agent's CLI that
    /// does not resolve).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
    /// Where its key goes. Withheld from a reduced row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<Destination>,
    /// The model a check would use now. Withheld from a reduced row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The last check of the settings as they stand, if one ran since
    /// Biorouter last changed them and it used the model shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<ModelCheck>,
    /// Why Check all leaves this row out, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out_of_check_all: Option<String>,
    /// Private details were withheld from this caller ([`super::reduce_for`]).
    #[serde(default)]
    pub reduced: bool,
}

/// Every row, in the page's section order: chat providers and coding agents,
/// then decision models, then speech models.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ModelStatus {
    pub rows: Vec<ModelRow>,
}

/// The chip for a row that is set up (or not), being checked (or not), with
/// this last result.
pub fn state_for(set_up: bool, checking: bool, last: Option<&ModelCheck>) -> RowState {
    if !set_up {
        return RowState::NotSetUp;
    }
    if checking {
        return RowState::Checking;
    }
    let Some(last) = last else {
        return RowState::NotChecked;
    };
    match last.outcome {
        Outcome::Passed => RowState::Works,
        Outcome::Warning => RowState::Limited,
        Outcome::Failed
            if last.steps.iter().any(|step| {
                step.name == "Signed in"
                    && step.outcome == Outcome::Failed
                    && step.class.as_deref() == Some("auth")
            }) =>
        {
            RowState::SignedOut
        }
        Outcome::Failed => RowState::NeedsAttention,
        Outcome::Skipped => RowState::NotChecked,
    }
}

/// The required keys of `metadata` that have no saved value.
/// An account (`openai@work`) is judged by its own saved values only.
fn missing_keys(metadata: &ProviderMetadata) -> Vec<String> {
    use crate::providers::provider_profiles::{get_profile, parse_profile_selector};
    let config = Config::global();
    let account = match parse_profile_selector(&metadata.name) {
        Ok(Some(_)) => Some(get_profile(&metadata.name).ok()),
        _ => None,
    };
    metadata
        .config_keys
        .iter()
        .filter(|key| key.required && key.default.is_none())
        .filter(|key| match &account {
            Some(profile) => !profile.as_ref().is_some_and(|profile| {
                if key.secret {
                    profile.configured_secrets.contains(&key.name)
                } else {
                    profile.settings.contains_key(&key.name)
                }
            }),
            None if key.secret => config.get_secret::<serde_json::Value>(&key.name).is_err(),
            None => config.get_param::<serde_json::Value>(&key.name).is_err(),
        })
        .map(|key| key.name.clone())
        .collect()
}

/// The last check that still describes `target` with `model`.
fn last_check(
    store: &Store,
    map: &KeyMap,
    target: &CheckTarget,
    model: Option<&str>,
) -> Option<ModelCheck> {
    store
        .current(&target.id(), &|name| map.reads(target, name))
        .filter(|check| check.model.as_deref() == model)
}

fn chat_row(
    metadata: &ProviderMetadata,
    provider_type: ProviderType,
    all: &[(ProviderMetadata, ProviderType)],
    store: &Store,
    map: &KeyMap,
    llama: &LocalLoad,
) -> ModelRow {
    let target = CheckTarget::chat(&metadata.name, None);
    let readiness = provider_readiness(metadata, provider_type);
    let (set_up, needs_keys, unavailable) = match &readiness {
        ProviderReadiness::Configured => (true, Vec::new(), None),
        ProviderReadiness::NotConfigured => (false, missing_keys(metadata), None),
        ProviderReadiness::Unavailable(reason) => (false, Vec::new(), Some(reason.clone())),
    };
    let model = checks::resolve_chat_model(&target, Some(&metadata.default_model));
    let last = last_check(store, map, &target, model.as_deref());
    let checking = checks::jobs().checking(&target.id());
    ModelRow {
        id: target.id(),
        display_name: metadata.display_name.clone(),
        tier: metadata.tier,
        institutions: metadata.institutions.clone(),
        local: metadata.runs_locally,
        state: state_for(set_up, checking, last.as_ref()),
        needs_keys,
        unavailable,
        destination: Some(destinations::describe_among(metadata, provider_type, all)),
        left_out_of_check_all: checks::left_out_of_check_all(&target, model.as_deref(), llama)
            .map(str::to_string),
        model,
        last_check: last,
        reduced: false,
        target,
    }
}

async fn decision_rows(store: &Store, map: &KeyMap) -> Vec<ModelRow> {
    let entries = tokio::time::timeout(
        DECISION_LIST_TIMEOUT,
        crate::decision::service::global().models(),
    )
    .await
    .unwrap_or_default();
    let providers = map.providers();
    entries
        .into_iter()
        .map(|entry| {
            let target = CheckTarget::decision(&entry.provider, &entry.model);
            let metadata = providers
                .iter()
                .find(|(metadata, _)| metadata.name == entry.provider);
            let last = last_check(store, map, &target, Some(&entry.model));
            let checking = checks::jobs().checking(&target.id());
            ModelRow {
                id: target.id(),
                display_name: entry.display_name.clone(),
                tier: entry.tier,
                institutions: metadata
                    .map(|(metadata, _)| metadata.institutions.clone())
                    .unwrap_or_default(),
                local: entry.local,
                state: state_for(entry.load_refusal.is_none(), checking, last.as_ref()),
                needs_keys: Vec::new(),
                unavailable: entry.load_refusal.clone(),
                destination: metadata.map(|(metadata, provider_type)| {
                    destinations::describe_among(metadata, *provider_type, providers)
                }),
                model: Some(entry.model.clone()),
                last_check: last,
                left_out_of_check_all: None,
                reduced: false,
                target,
            }
        })
        .collect()
}

async fn speech_rows(store: &Store) -> Vec<ModelRow> {
    let installed: Vec<String> = tokio::task::spawn_blocking(|| {
        let roots = crate::dictation::paths::Roots::current();
        let inventory =
            crate::dictation::paths::inventory(&roots, &crate::dictation::catalog::CATALOG);
        inventory
            .found
            .iter()
            .map(|found| found.entry.id.to_string())
            .collect()
    })
    .await
    .unwrap_or_default();
    crate::dictation::catalog::CATALOG
        .speech_models()
        .map(|entry| {
            let target = CheckTarget::speech(entry.id);
            let last = store.current(&target.id(), &|_| false);
            let set_up = installed.iter().any(|id| id == entry.id);
            let checking = checks::jobs().checking(&target.id());
            ModelRow {
                id: target.id(),
                display_name: entry.display_name.to_string(),
                tier: ProviderTier::Private,
                institutions: Vec::new(),
                local: true,
                state: state_for(set_up, checking, last.as_ref()),
                needs_keys: Vec::new(),
                unavailable: None,
                destination: None,
                model: Some(entry.id.to_string()),
                last_check: last,
                left_out_of_check_all: None,
                reduced: false,
                target,
            }
        })
        .collect()
}

/// Every row as it stands now, whole. Callers reduce each with
/// [`super::reduce_for`] for the caller's standing.
pub async fn rows() -> Vec<ModelRow> {
    let map = KeyMap::load().await;
    let store = Store::default();
    let llama = LocalLoad::current().await;
    let all = map.providers().to_vec();
    let mut rows: Vec<ModelRow> = all
        .iter()
        .filter(|(metadata, _)| {
            !crate::providers::decision::chat::is_decision_chat_provider(&metadata.name)
        })
        .map(|(metadata, provider_type)| {
            chat_row(metadata, *provider_type, &all, &store, &map, &llama)
        })
        .collect();
    rows.sort_by(|a, b| {
        let agent = |row: &ModelRow| row.target.kind == TargetKind::CodingAgent;
        agent(a).cmp(&agent(b)).then_with(|| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        })
    });
    rows.extend(decision_rows(&store, &map).await);
    rows.extend(speech_rows(&store).await);
    rows
}

/// The rows Check all offers: every set-up row it does not leave out.
pub fn check_all_targets(rows: &[ModelRow]) -> Vec<CheckTarget> {
    rows.iter()
        .filter(|row| row.state != RowState::NotSetUp && row.left_out_of_check_all.is_none())
        .map(|row| row.target.clone())
        .collect()
}

impl ModelRow {
    #[cfg(test)]
    pub(crate) fn for_tests(provider: &str, tier: ProviderTier) -> Self {
        use super::checks::StepResult;
        let target = CheckTarget::chat(provider, None);
        let started_at = chrono::Utc::now();
        let check = ModelCheck {
            target: target.clone(),
            model: Some("model-a".to_string()),
            outcome: Outcome::Failed,
            steps: vec![StepResult::new(
                "Credentials",
                Outcome::Failed,
                "The key was not accepted.",
                12,
            )],
            fix: Some("Enter it again with Set up….".to_string()),
            started_at,
            checked_at: started_at,
        };
        Self {
            id: target.id(),
            target,
            display_name: provider.to_string(),
            tier,
            institutions: Vec::new(),
            local: false,
            state: RowState::NeedsAttention,
            needs_keys: Vec::new(),
            unavailable: None,
            destination: Some(destinations::judge(&[], None, Vec::new(), None)),
            model: Some("model-a".to_string()),
            last_check: Some(check),
            left_out_of_check_all: None,
            reduced: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_all_offers_only_set_up_rows_it_does_not_leave_out() {
        let mut rows = vec![
            ModelRow::for_tests("openai", ProviderTier::Public),
            ModelRow::for_tests("anthropic", ProviderTier::Public),
            ModelRow::for_tests("llamacpp", ProviderTier::Private),
        ];
        rows[1].state = RowState::NotSetUp;
        rows[2].left_out_of_check_all = Some(checks::NOT_LOADED.to_string());
        let targets: Vec<String> = check_all_targets(&rows)
            .iter()
            .map(CheckTarget::id)
            .collect();
        assert_eq!(targets, ["chat/openai"]);
    }

    #[test]
    fn a_stopped_check_reads_as_not_checked() {
        let mut check =
            ModelCheck::passed_for_tests(CheckTarget::chat("openai", None), chrono::Utc::now());
        check.outcome = Outcome::Skipped;
        assert_eq!(state_for(true, false, Some(&check)), RowState::NotChecked);
        assert_eq!(state_for(true, true, Some(&check)), RowState::Checking);
        assert_eq!(state_for(false, true, Some(&check)), RowState::NotSetUp);
    }
}
