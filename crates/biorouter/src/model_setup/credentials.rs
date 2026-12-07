//! The provider credential card: setting up a chat provider's key from a chat (Models design,
//! "The provider credential card").
//!
//! # The property this module holds
//!
//! **A key goes from the person's card to the credential store, and the provider it is for
//! is the one the card named.** The model names a provider; the daemon writes the card from
//! that provider's own registry entry and configuration; the person types into it; the values
//! reach [`submit_provider_card`] over the proven `POST /action-required/secrets` and nothing
//! else ever sees them. The parked call learns key names and outcomes, never a value.
//!
//! - **Who may mint it.** [`SecretDestination::Provider`] is constructed in one function,
//!   [`park_provider_card`], which records the card in a registry bound to the chat and the
//!   provider it was drawn for. [`submit_provider_card`] refuses a card the registry does not
//!   hold, or one whose parked request names another chat or provider, before it reads a
//!   field. An extension install cannot carry the variant at all
//!   (`extension_install::ExtensionDestination`). `only_park_provider_card_constructs_the_provider_destination`
//!   counts the construction sites.
//! - **Which fields it may carry.** The provider's declared keys, less program and
//!   certificate paths ([`NEVER_CARD_FIELDS`]) and every capability key
//!   (`privacy::CAPABILITY_CONFIG_KEYS`): those move only on the page or through `set_default`.
//! - **The key goes where the card showed.** An address field starts with the configured value
//!   or the provider's default, the person may edit it, and the candidate check and the save
//!   both use the value in the field.
//! - **Checked before it is saved.** [`submit_provider_card`] asks the provider whether it
//!   accepts the typed values ([`super::checks::candidate`], the function `check_provider`'s
//!   candidate arm calls) and saves nothing on a rejection; an address it could not reach
//!   offers **Save anyway** and **Try again**. A rejection is stored as Biorouter's fixed
//!   sentence and the error class; the provider's own words go to the person's card only.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio_util::sync::CancellationToken;
use tracing::debug;

use super::checks::{self, Candidate};
use super::destinations;
use super::CheckTarget;
use crate::config::Config;
use crate::conversation::message::{
    ProviderCardLine, SecretDestination, SecretFieldHint, SecretFieldKind, SecretKeyRequest,
};
use crate::extension_install::SubmitOutcome;
use crate::pending_user_action::{
    PendingUserAction, PendingUserActions, ResolveOutcome, SecretsRequest, UserActionOutcome,
    UserActionRequest,
};
use crate::providers::base::{ConfigKey, ProviderMetadata, ProviderType};

/// Keys a card never carries: a path that names a program or a certificate is set on the
/// page, where the person types it, never in a card a model asked for.
pub const NEVER_CARD_FIELDS: &[&str] = &[
    "CLAUDE_CODE_COMMAND",
    "CODEX_COMMAND",
    "BIOROUTER_CA_CERT_PATH",
    "BIOROUTER_CLIENT_CERT_PATH",
    "BIOROUTER_CLIENT_KEY_PATH",
    "LLAMACPP_EXTRA_ARGS",
];

/// How long a provider card waits for the person: long enough to go and find a key.
pub const CARD_TTL: Duration = Duration::from_secs(15 * 60);

/// Said when a card's confirm finds the address it drew has moved.
pub const ADDRESS_CHANGED: &str =
    "The address changed after this card opened. Ask again to see the new one.";

/// One field a provider card shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CardField {
    pub key: String,
    pub required: bool,
    /// Decided from the provider's declaration, never from the hint.
    pub secret: bool,
    pub kind: SecretFieldKind,
    /// What the field starts with (never for a secret).
    pub value: Option<String>,
    /// The provider's declared default.
    pub default_value: Option<String>,
}

impl CardField {
    fn as_key_request(&self) -> SecretKeyRequest {
        SecretKeyRequest {
            key: self.key.clone(),
            label: self.key.clone(),
            description: None,
            required: self.required && self.default_value.is_none(),
            hint: Some(SecretFieldHint {
                kind: self.kind,
                value: (!self.secret).then(|| self.value.clone()).flatten(),
                default_value: (self.kind == SecretFieldKind::Address)
                    .then(|| self.default_value.clone())
                    .flatten(),
            }),
        }
    }
}

/// Whether `name` is a program or certificate path, which no card carries.
pub fn is_never_a_card_field(name: &str) -> bool {
    NEVER_CARD_FIELDS
        .iter()
        .any(|never| never.eq_ignore_ascii_case(name))
}

/// The display kind of a declared key: a secret is masked; an address (a destination key, or
/// a key that names a host or an endpoint) and any other setting are shown in clear.
pub fn kind_of(key: &ConfigKey) -> SecretFieldKind {
    if key.secret {
        SecretFieldKind::Secret
    } else if crate::providers::is_destination_key(&key.name) || names_an_address(&key.name) {
        SecretFieldKind::Address
    } else {
        SecretFieldKind::Setting
    }
}

fn names_an_address(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.ends_with("_HOST")
        || upper.ends_with("_ENDPOINT")
        || upper.ends_with("_BASE_URL")
        || upper.ends_with("_URL")
        || upper.starts_with("AWS_ENDPOINT_URL")
}

/// The saved, non-secret value of `key`, or `None`.
fn configured(config: &Config, key: &str) -> Option<String> {
    config
        .get_param::<Value>(key)
        .ok()
        .map(|value| destinations::setting_text(&value))
        .filter(|text| !text.trim().is_empty())
}

/// The fields a card for `metadata` shows: every declared key but [`NEVER_CARD_FIELDS`] and
/// the capability keys, each prefilled (never a secret) with its configured value or default.
/// An account's card reads the account's own settings, never the first setup's.
pub fn card_fields(metadata: &ProviderMetadata) -> Vec<CardField> {
    let config = Config::global();
    metadata
        .config_keys
        .iter()
        .filter(|key| !is_never_a_card_field(&key.name))
        .filter(|key| !crate::privacy::is_capability_key(&key.name.to_uppercase()))
        .map(|key| CardField {
            key: key.name.clone(),
            required: key.required,
            secret: key.secret,
            kind: kind_of(key),
            value: if key.secret {
                None
            } else {
                destinations::target_value(config, &metadata.name, &key.name)
                    .or_else(|| key.default.clone())
            },
            default_value: key.default.clone(),
        })
        .collect()
}

/// Everything that decides where `metadata`'s key goes, read now: every destination key, the
/// AWS profile and region where the provider reads them, a custom provider's `base_url` and
/// `api_key_env`, and the names of the keys it sends. A card keeps one from when it was drawn
/// and compares it with a fresh one at confirm, so a profile or region change that moves the
/// endpoint without changing the shown text still stops the send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationSnapshot(BTreeMap<String, Option<String>>);

impl DestinationSnapshot {
    /// The names it compares, for a test that changes each in turn.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// This snapshot without the keys `fields` carries: what a provider card's own fields
    /// cannot change.
    fn outside(&self, fields: &[CardField]) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(name, _)| !fields.iter().any(|field| &field.key == *name))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
        )
    }
}

/// Read [`DestinationSnapshot`] for `metadata` now. An account's snapshot reads the
/// account's own settings, so its guard moves with the account's address and never with
/// the first setup's.
pub fn snapshot(metadata: &ProviderMetadata, provider_type: ProviderType) -> DestinationSnapshot {
    let config = Config::global();
    let mut keys = BTreeMap::new();
    let declares = |name: &str| {
        metadata
            .config_keys
            .iter()
            .any(|key| key.name.eq_ignore_ascii_case(name))
    };
    for key in &metadata.config_keys {
        if crate::providers::is_destination_key(&key.name) || names_an_address(&key.name) {
            keys.insert(
                key.name.clone(),
                destinations::target_value(config, &metadata.name, &key.name),
            );
        }
    }
    if let Some(versa) = destinations::versa_address(&metadata.name) {
        keys.insert(versa.key.to_string(), Some(versa.current));
    }
    let aws = matches!(
        crate::providers::provider_profiles::canonical_provider_name(&metadata.name),
        "aws_bedrock" | "sagemaker_tgi"
    );
    for name in ["AWS_PROFILE", "AWS_REGION"] {
        if aws || declares(name) {
            keys.insert(
                name.to_string(),
                destinations::target_value(config, &metadata.name, name),
            );
        }
    }
    if matches!(
        provider_type,
        ProviderType::Custom | ProviderType::Declarative
    ) {
        if let Ok(loaded) =
            crate::config::declarative_providers::load_provider(metadata.name.as_str())
        {
            keys.insert("base_url".to_string(), Some(loaded.config.base_url.clone()));
            keys.insert(
                "api_key_env".to_string(),
                Some(loaded.config.api_key_env.clone()),
            );
        }
    }
    let mut names: Vec<&str> = metadata
        .config_keys
        .iter()
        .filter(|key| key.secret)
        .map(|key| key.name.as_str())
        .collect();
    names.sort_unstable();
    keys.insert("key names".to_string(), Some(names.join(",")));
    DestinationSnapshot(keys)
}

/// A parked provider card, as the registry binds it.
struct Card {
    session_id: String,
    provider: String,
    display_name: String,
    provider_type: ProviderType,
    host: Option<String>,
    fields: Vec<CardField>,
    drawn: DestinationSnapshot,
    /// The fixed sentence of the last rejection, for a card the person then dismissed.
    rejected: Option<String>,
    /// Saved after **Save anyway**, so no check accepted the key.
    saved_unchecked: bool,
}

fn cards() -> std::sync::MutexGuard<'static, HashMap<String, Card>> {
    static CARDS: OnceLock<Mutex<HashMap<String, Card>>> = OnceLock::new();
    CARDS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Whether `id` is a provider card this process parked and still holds.
pub fn is_provider_card(id: &str) -> bool {
    cards().contains_key(id)
}

/// Drop the registry's record of `id`, as a dismissal does.
pub fn forget_card(id: &str) {
    cards().remove(id);
}

/// How a provider card ended, for the call that parked it.
#[derive(Debug, Clone, PartialEq)]
pub enum CardOutcome {
    /// The person's values were saved. `unchecked` when they pressed **Save anyway** on an
    /// address that could not be reached.
    Saved {
        configured_keys: Vec<String>,
        unchecked: bool,
    },
    /// Nothing was saved. `rejected` is the fixed sentence of the provider's last rejection,
    /// when there was one.
    NotSaved {
        outcome: UserActionOutcome,
        rejected: Option<String>,
    },
}

/// A published provider card, before the person has answered it.
pub struct ParkedProviderCard {
    parked: PendingUserAction,
}

impl ParkedProviderCard {
    /// The id the card is answered under.
    pub fn id(&self) -> &str {
        self.parked.id()
    }

    /// Wait for the person, `ttl` at most, or until `cancel`.
    pub async fn wait(self, ttl: Duration, cancel: Option<&CancellationToken>) -> CardOutcome {
        let id = self.parked.id().to_string();
        let outcome = self.parked.wait(ttl, cancel).await;
        let card = cards().remove(&id);
        match outcome {
            UserActionOutcome::SecretsConfigured { configured_keys } => CardOutcome::Saved {
                configured_keys,
                unchecked: card.is_some_and(|card| card.saved_unchecked),
            },
            outcome => CardOutcome::NotSaved {
                outcome,
                rejected: card.and_then(|card| card.rejected),
            },
        }
    }
}

/// Park a provider credential card for `metadata` in the chat `session_id`, with `line` (the
/// provider, its tier and institution, and the address its key goes to) in its title.
///
/// ⚠ **The one constructor of [`SecretDestination::Provider`]**; the card is recorded, bound
/// to this chat and this provider, before anyone can answer it.
pub fn park_provider_card(
    session_id: &str,
    metadata: &ProviderMetadata,
    provider_type: ProviderType,
    line: ProviderCardLine,
) -> ParkedProviderCard {
    let fields = card_fields(metadata);
    let request = UserActionRequest::Secrets(SecretsRequest {
        prompt: format!("Set up {}", metadata.display_name),
        keys: fields.iter().map(CardField::as_key_request).collect(),
        destination: SecretDestination::Provider {
            provider: metadata.name.clone(),
            line: line.clone(),
        },
    });
    let drawn = snapshot(metadata, provider_type);
    let parked = PendingUserActions::global().park(Some(session_id), None, request);
    cards().insert(
        parked.id().to_string(),
        Card {
            session_id: session_id.to_string(),
            provider: metadata.name.clone(),
            display_name: metadata.display_name.clone(),
            provider_type,
            host: line.host,
            fields,
            drawn,
            rejected: None,
            saved_unchecked: false,
        },
    );
    ParkedProviderCard { parked }
}

/// The words for an error class in a fixed sentence.
fn class_words(class: crate::providers::errors::ProviderErrorKind) -> String {
    match class.wire_code() {
        "auth" => "authentication error".to_string(),
        other => other.replace('_', " ") + " error",
    }
}

/// The sentence stored when `display_name` refused a key.
pub fn rejected_sentence(
    display_name: &str,
    class: crate::providers::errors::ProviderErrorKind,
) -> String {
    format!(
        "{display_name} did not accept this key ({}).",
        class_words(class)
    )
}

/// What the candidate check answered for the typed values.
enum Answer {
    Checked(Candidate),
    /// The provider could not be built from the values; the reason is for the person only.
    NotBuilt(String),
}

/// Ask the provider whether it accepts `typed`, as the task-local overrides a check runs
/// under: a secret goes in as a JSON string literal, as `check_provider`'s candidate does, so
/// an all-digit key is not read back as a number. A key the person left blank is read from
/// the store, as it would be once saved.
async fn candidate_with(
    provider: &str,
    fields: &[CardField],
    typed: &BTreeMap<String, String>,
) -> Answer {
    let mut overrides = HashMap::new();
    for field in fields {
        let Some(value) = typed
            .get(&field.key)
            .filter(|value| !value.trim().is_empty())
        else {
            continue;
        };
        let value = if field.secret {
            serde_json::to_string(value).unwrap_or_else(|_| value.clone())
        } else {
            value.trim().to_string()
        };
        overrides.insert(field.key.to_uppercase(), value);
    }
    let target = CheckTarget::chat(provider, None);
    crate::config::with_config_overrides(overrides, async move {
        match checks::build_for_check(&target, None).await {
            Ok(built) => Answer::Checked(
                checks::candidate(built.provider().as_ref(), checks::CREDENTIALS_TIMEOUT).await,
            ),
            Err(error) => Answer::NotBuilt(error.to_string()),
        }
    })
    .await
}

/// What a submit reads from the registry: the card as drawn, with no lock held.
struct HeldCard {
    provider: String,
    display_name: String,
    provider_type: ProviderType,
    host: Option<String>,
    fields: Vec<CardField>,
    drawn: DestinationSnapshot,
}

/// The card parked under `id`, if it is still this provider's card in the chat it was drawn
/// for. The binding is checked before any field is read; a card that fails it is forgotten.
fn bound_card(pending: &PendingUserActions, id: &str) -> Option<HeldCard> {
    let (session_id, held) = {
        let held = cards();
        let card = held.get(id)?;
        (
            card.session_id.clone(),
            HeldCard {
                provider: card.provider.clone(),
                display_name: card.display_name.clone(),
                provider_type: card.provider_type,
                host: card.host.clone(),
                fields: card.fields.clone(),
                drawn: card.drawn.clone(),
            },
        )
    };
    let bound = matches!(
        pending.peek(id),
        Some(UserActionRequest::Secrets(SecretsRequest {
            destination: SecretDestination::Provider { provider: named, .. },
            ..
        })) if named == held.provider
    ) && pending.home_session_of(id) == Some(Some(session_id));
    if !bound {
        forget_card(id);
        return None;
    }
    Some(held)
}

/// Only the card's own fields; anything else came from a client that made it up.
fn typed_values(fields: &[CardField], values: HashMap<String, String>) -> BTreeMap<String, String> {
    let mut typed: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in values {
        match fields.iter().find(|field| field.key == key) {
            Some(field) => {
                typed.insert(field.key.clone(), value);
            }
            None => debug!("Dropping `{key}`: the provider card did not ask for it"),
        }
    }
    typed
}

/// The required fields the person left blank that have no saved value and no default.
fn missing_fields(
    config: &Config,
    fields: &[CardField],
    typed: &BTreeMap<String, String>,
) -> Vec<String> {
    fields
        .iter()
        .filter(|field| field.required && field.default_value.is_none())
        .filter(|field| typed.get(&field.key).is_none_or(|v| v.trim().is_empty()))
        .filter(|field| {
            if field.secret {
                config.get_secret::<Value>(&field.key).is_err()
            } else {
                configured(config, &field.key).is_none()
            }
        })
        .map(|field| field.key.clone())
        .collect()
}

/// Ask the provider about the typed values: `Ok(unchecked)` when they may be saved (true after
/// **Save anyway** at an address that did not answer), or the outcome that keeps the card
/// open.
async fn check_typed(
    id: &str,
    card: &HeldCard,
    typed: &BTreeMap<String, String>,
    save_anyway: bool,
) -> Result<bool, SubmitOutcome> {
    let display_name = &card.display_name;
    let rejected = |sentence: String, detail: String| {
        if let Some(card) = cards().get_mut(id) {
            card.rejected = Some(sentence.clone());
        }
        SubmitOutcome::Rejected {
            sentence,
            detail: Some(detail),
        }
    };
    match candidate_with(&card.provider, &card.fields, typed).await {
        Answer::Checked(Candidate::Accepted) => Ok(false),
        Answer::Checked(Candidate::Rejected { class, message }) => {
            Err(rejected(rejected_sentence(display_name, class), message))
        }
        Answer::Checked(Candidate::Unreachable { class }) if !save_anyway => {
            let address = card
                .fields
                .iter()
                .filter(|field| field.kind == SecretFieldKind::Address)
                .find_map(|field| typed.get(&field.key))
                .filter(|value| !value.trim().is_empty())
                .map(|value| destinations::display_host(value))
                .or_else(|| card.host.clone());
            Err(SubmitOutcome::Unreachable {
                sentence: format!(
                    "{display_name} could not be reached at the address on this card ({}).",
                    class_words(class)
                ),
                address,
            })
        }
        Answer::Checked(Candidate::Unreachable { .. }) => Ok(true),
        Answer::NotBuilt(reason) => Err(rejected(
            format!("{display_name} could not be set up with these values."),
            reason,
        )),
    }
}

/// Save the typed values: secrets to the credential store, settings and addresses to the
/// configuration. A setting the card left as it was is not written again. On a failed write
/// the secrets this call wrote are removed again and the reason returned.
fn save_typed(
    config: &Config,
    fields: &[CardField],
    typed: &BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    let mut configured_keys = Vec::new();
    let mut written_secrets: Vec<String> = Vec::new();
    for field in fields {
        let Some(value) = typed.get(&field.key).filter(|v| !v.trim().is_empty()) else {
            continue;
        };
        let written = if field.secret {
            config.set_secret(&field.key, value).map(|()| {
                written_secrets.push(field.key.clone());
            })
        } else {
            let value = value.trim();
            let unchanged = configured(config, &field.key).as_deref() == Some(value)
                || (configured(config, &field.key).is_none()
                    && field.default_value.as_deref() == Some(value));
            if unchanged {
                continue;
            }
            config.set_param(&field.key, Value::String(value.to_string()))
        };
        if let Err(error) = written {
            for secret in &written_secrets {
                let _ = config.delete_secret(secret);
            }
            return Err(format!("Could not save `{}`: {error}", field.key));
        }
        configured_keys.push(field.key.clone());
    }
    configured_keys.sort();
    Ok(configured_keys)
}

/// End the card `id` as failed with `reason`, for the call that parked it.
fn fail_card(pending: &PendingUserActions, id: &str, reason: String) -> SubmitOutcome {
    forget_card(id);
    pending.resolve_trusted_sessionless_secret(
        id,
        UserActionOutcome::Failed {
            reason: reason.clone(),
        },
    );
    SubmitOutcome::Failed { reason }
}

/// Answer the provider card `id` with the person's values: check them, then save them, then
/// release the call. Every arm but a save keeps the call parked, so the person can fix the
/// card. See the module header for the rules.
pub async fn submit_provider_card(
    id: &str,
    values: HashMap<String, String>,
    save_anyway: bool,
) -> SubmitOutcome {
    let pending = PendingUserActions::global();
    let Some(card) = bound_card(pending, id) else {
        return SubmitOutcome::Unknown;
    };
    let typed = typed_values(&card.fields, values);

    let config = Config::global();
    let missing = missing_fields(config, &card.fields, &typed);
    if !missing.is_empty() {
        return SubmitOutcome::Incomplete { missing };
    }

    // What the card drew still holds for everything its own fields do not carry.
    let metadata = crate::providers::providers()
        .await
        .into_iter()
        .find(|(metadata, _)| metadata.name == card.provider);
    let still = metadata.as_ref().is_some_and(|(metadata, _)| {
        snapshot(metadata, card.provider_type).outside(&card.fields)
            == card.drawn.outside(&card.fields)
    });
    if !still {
        return fail_card(pending, id, ADDRESS_CHANGED.to_string());
    }

    let unchecked = match check_typed(id, &card, &typed, save_anyway).await {
        Ok(unchecked) => unchecked,
        Err(outcome) => return outcome,
    };
    let configured_keys = match save_typed(config, &card.fields, &typed) {
        Ok(keys) => keys,
        Err(reason) => return fail_card(pending, id, reason),
    };
    if let Some(card) = cards().get_mut(id) {
        card.saved_unchecked = unchecked;
    }
    match pending.resolve_trusted_sessionless_secret(
        id,
        UserActionOutcome::SecretsConfigured {
            configured_keys: configured_keys.clone(),
        },
    ) {
        ResolveOutcome::Delivered => SubmitOutcome::Configured { configured_keys },
        other => {
            debug!("Provider card {id} was not delivered: {other:?}");
            forget_card(id);
            SubmitOutcome::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extension_install::ExtensionDestination;

    fn metadata(keys: Vec<ConfigKey>) -> ProviderMetadata {
        let mut metadata = ProviderMetadata::empty();
        metadata.name = "card_test_provider".to_string();
        metadata.display_name = "Card Test".to_string();
        metadata.config_keys = keys;
        metadata
    }

    /// An account's card, snapshot and destination read the account's own settings and
    /// never the first setup's (change 2 of the provider accounts design).
    #[test]
    fn an_account_reads_its_own_settings() {
        use crate::providers::provider_profiles::{delete_profile, save_profile};
        let keys = vec![
            ConfigKey::new("OPENAI_API_KEY", true, true, None),
            ConfigKey::new("OPENAI_HOST", true, false, Some("https://api.openai.com")),
        ];
        let profile = save_profile(
            "openai",
            "own-settings-test",
            &keys,
            [(
                "OPENAI_HOST".to_string(),
                "https://work.example.test".to_string(),
            )]
            .into(),
        )
        .unwrap();
        let mut account = metadata(keys);
        account.name = profile.selector();
        let fields = card_fields(&account);
        let host = fields.iter().find(|field| field.key == "OPENAI_HOST");
        assert_eq!(
            host.and_then(|field| field.value.as_deref()),
            Some("https://work.example.test")
        );
        let snapshot = snapshot(&account, ProviderType::Preferred);
        assert_eq!(
            snapshot.0.get("OPENAI_HOST").cloned().flatten().as_deref(),
            Some("https://work.example.test")
        );
        let destination = destinations::describe_among(&account, ProviderType::Preferred, &[]);
        assert_eq!(destination.host.as_deref(), Some("work.example.test"));
        delete_profile(&profile.selector()).unwrap();
    }

    #[test]
    fn program_and_certificate_paths_are_never_card_fields() {
        let mut keys: Vec<ConfigKey> = NEVER_CARD_FIELDS
            .iter()
            .map(|name| ConfigKey::new(name, false, false, None))
            .collect();
        keys.push(ConfigKey::new("CARD_TEST_API_KEY", true, true, None));
        let fields = card_fields(&metadata(keys));
        let names: Vec<&str> = fields.iter().map(|field| field.key.as_str()).collect();
        assert_eq!(names, ["CARD_TEST_API_KEY"]);
    }

    #[test]
    fn a_capability_key_is_refused() {
        let keys = vec![
            ConfigKey::new("BIOROUTER_PROVIDER", false, false, None),
            ConfigKey::new("BIOROUTER_MODEL", false, false, None),
            ConfigKey::new("OLLAMA_HOST", false, false, Some("localhost")),
            ConfigKey::new("LLAMACPP_EXTERNAL_HOST", false, false, None),
            ConfigKey::new("CARD_TEST_REGION", false, false, Some("us-west-2")),
        ];
        let fields = card_fields(&metadata(keys));
        let names: Vec<&str> = fields.iter().map(|field| field.key.as_str()).collect();
        assert_eq!(names, ["CARD_TEST_REGION"]);
    }

    /// The hint shows a key masked and an address in clear, but the writer reads `secret`
    /// from the declaration: a key declared secret stays secret whatever its name says.
    #[test]
    fn setting_hints_do_not_change_what_is_secret() {
        let keys = vec![
            ConfigKey::new("CARD_TEST_HOST", true, true, None),
            ConfigKey::new(
                "CARD_TEST_ENDPOINT",
                false,
                false,
                Some("https://api.example.com"),
            ),
            ConfigKey::new("CARD_TEST_DEPLOYMENT", false, false, Some("gpt")),
        ];
        let fields = card_fields(&metadata(keys));
        assert!(fields[0].secret);
        assert_eq!(fields[0].kind, SecretFieldKind::Secret);
        assert_eq!(fields[0].value, None, "a secret is never prefilled");
        assert_eq!(fields[1].kind, SecretFieldKind::Address);
        assert_eq!(fields[1].value.as_deref(), Some("https://api.example.com"));
        assert_eq!(fields[2].kind, SecretFieldKind::Setting);
        let request = fields[0].as_key_request();
        assert_eq!(request.hint.as_ref().and_then(|h| h.value.clone()), None);
    }

    #[test]
    fn an_extension_install_card_cannot_carry_provider() {
        for destination in [
            ExtensionDestination::Keyring,
            ExtensionDestination::ExtensionEnv {
                extension_name: "card-test-extension".to_string(),
            },
        ] {
            let published: SecretDestination = destination.into();
            assert!(!matches!(published, SecretDestination::Provider { .. }));
        }
    }

    /// Census: `SecretDestination::Provider {` is written once in production code, in
    /// `park_provider_card`.
    #[test]
    fn only_park_provider_card_constructs_the_provider_destination() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut sites = Vec::new();
        for crate_dir in [
            "biorouter",
            "biorouter-server",
            "biorouter-cli",
            "biorouter-mcp",
        ] {
            let src = root.join(crate_dir).join("src");
            for entry in walkdir::WalkDir::new(&src).into_iter().flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(path) else {
                    continue;
                };
                let production = text.split("\nmod tests {").next().unwrap_or_default();
                for (number, line) in production.lines().enumerate() {
                    if line.contains("SecretDestination::Provider {")
                        && !line.trim_start().starts_with("//")
                        && !line.contains("..")
                    {
                        sites.push(format!("{}:{}", path.display(), number + 1));
                    }
                }
            }
        }
        assert_eq!(
            sites.len(),
            1,
            "SecretDestination::Provider is constructed outside park_provider_card: {sites:?}"
        );
        assert!(sites[0].contains("model_setup/credentials.rs"), "{sites:?}");
    }

    #[test]
    fn a_rejection_is_a_fixed_sentence_with_the_class() {
        assert_eq!(
            rejected_sentence(
                "Versa API Azure",
                crate::providers::errors::ProviderErrorKind::Auth
            ),
            "Versa API Azure did not accept this key (authentication error)."
        );
    }

    #[tokio::test]
    async fn a_provider_request_the_host_did_not_park_is_refused() {
        assert_eq!(
            submit_provider_card(
                "not-a-card",
                HashMap::from([("X".to_string(), "y".to_string())]),
                false
            )
            .await,
            SubmitOutcome::Unknown
        );
    }

    /// A card recorded for one chat and provider, whose parked request names another chat or
    /// provider, is refused before any field is read, and nothing is written.
    #[tokio::test]
    async fn a_provider_request_for_another_session_or_provider_is_refused() {
        let line = ProviderCardLine {
            display_name: "Card Test".to_string(),
            tier: "public".to_string(),
            institutions: Vec::new(),
            host: Some("api.example.com".to_string()),
            note: None,
        };
        let metadata = metadata(vec![ConfigKey::new("CARD_TEST_API_KEY", true, true, None)]);
        let parked = park_provider_card("chat-a", &metadata, ProviderType::Builtin, line);
        let id = parked.id().to_string();
        // Rebind the record to another chat: the parked request still lives in chat-a.
        cards().get_mut(&id).expect("recorded").session_id = "chat-b".to_string();
        assert_eq!(
            submit_provider_card(
                &id,
                HashMap::from([("CARD_TEST_API_KEY".to_string(), "k".to_string())]),
                false
            )
            .await,
            SubmitOutcome::Unknown
        );
        assert!(!is_provider_card(&id), "the record is dropped");
        drop(parked);
    }
}
