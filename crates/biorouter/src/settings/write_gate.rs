//! The gates a configuration write passes before it lands, owned once.
//!
//! `/config/upsert` and `/config/remove` ran these inline. They live here so that the routes
//! and the settings capability's configuration applier run one chain, in one order, with the
//! same refusals (agent settings S2). Nothing in this module writes: it answers whether a
//! write may go ahead, and the caller writes. The master switch and the mixing policy are
//! written by their owners ([`crate::privacy::master_switch::apply`],
//! [`crate::privacy::mixing::apply`]), behind the same chain.
//!
//! Who is asking is a [`WriteStanding`]: whether the person's proof came with the request, and,
//! for the keys that choose the host's providers, who a refusal is written for. The daemon
//! reads both from a request's headers in one place (`biorouter_server::auth::write_standing`),
//! and `privacy_guard_wiring` holds that to be the only place one is made.
//!
//! ⚠ Every refusal keeps the status and the words the routes gave before the move;
//! `crates/biorouter-server/tests/privacy_toggle_config.rs` pins them.

use serde_json::Value;

use super::standing::Standing;
use crate::config::Config;
use crate::model_setup::destinations::{
    declared_defaults, leaves_destination_unchanged, DestinationChange,
};
use crate::privacy::PrivacyRefusal;

/// Who reads a refusal to move where a provider's key goes, which decides what it should say.
/// The gate is the same for all three; only the sentence differs, because the sentence
/// written for a model in a chat (go and ask the user) sent a person in a browser back to the
/// page they were on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReader {
    /// A daemon that holds a user-action key, and a caller that did not present it. The
    /// desktop app sends the key with every settings write, so this is a script or a model
    /// holding the daemon secret.
    Agent,
    /// A daemon that holds no key and was never handed one: `biorouter serve`, whose reader
    /// is a person in a browser, or a hand-run `biorouterd`.
    HostComputer,
    /// The desktop app's own daemon, started without the key the app meant to hand it. A
    /// person at the desktop, and a fault a restart repairs.
    DesktopWithoutItsKey,
}

/// Who asked for a configuration write, as the request showed it.
///
/// Two answers, read once: whether the request carried the person's proof (the usage limits,
/// the mixing policy and the master switch's record ask this), and whether it carried the
/// proof the provider choices ask for, with who a refusal is written for when it did not (the
/// capability and destination keys ask this; SD-18 adds the person in a `biorouter serve`
/// page). The fields are private and there is no `Default`, so there are two ways to make
/// one, both pinned by `privacy_guard_wiring`:
///
/// * [`WriteStanding::from_request_proofs`], the daemon's own reading of a request. It stays
///   `pub` because its one caller, `biorouter_server::auth::write_standing`, is in another
///   crate, and Rust has no visibility between `pub(crate)` and `pub`; the census is what
///   holds it to that caller.
/// * [`WriteStanding::from_settings`], a settings change's [`Standing`] (agent settings S3).
///   It takes nothing but the standing, so it can give a person's proof only to a
///   [`Standing::PersonApproved`], whose token `person_approved_is_minted_only_where_the_design_says`
///   pins; the standing is the seal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteStanding {
    user_action: bool,
    provider_choice_refused_for: Option<RefusalReader>,
}

impl WriteStanding {
    /// The standing a request's own proof reads give it: `user_action` is
    /// `auth::is_user_action`, and `provider_choice_refused_for` is `None` when
    /// `auth::provider_choice_proof` admitted the request and otherwise names who reads the
    /// refusal. Called by `biorouter_server::auth::write_standing` and nowhere else.
    pub fn from_request_proofs(
        user_action: bool,
        provider_choice_refused_for: Option<RefusalReader>,
    ) -> Self {
        Self {
            user_action,
            provider_choice_refused_for,
        }
    }

    /// The standing a settings change carries to its owners' gates (agent settings S3): the
    /// chat's own request is a caller holding only the daemon secret on a daemon that holds a
    /// key (no proof, and a provider-choice refusal written for a model), and a change the
    /// person approved on a card, or by clicking the tool row's Undo, carries both proofs, as
    /// the person's own request from the app does.
    pub fn from_settings(standing: Standing) -> Self {
        match standing {
            Standing::Agent => Self {
                user_action: false,
                provider_choice_refused_for: Some(RefusalReader::Agent),
            },
            Standing::PersonApproved(_) => Self {
                user_action: true,
                provider_choice_refused_for: None,
            },
        }
    }

    /// Did the request carry the person's proof?
    pub fn is_user_action(&self) -> bool {
        self.user_action
    }

    /// May this request choose the host's providers (the capability and destination keys)?
    pub fn is_provider_choice_proven(&self) -> bool {
        self.provider_choice_refused_for.is_none()
    }

    /// Who reads a refusal to change a provider choice, or `None` for a caller nothing
    /// refuses.
    pub fn refusal_reader(&self) -> Option<RefusalReader> {
        self.provider_choice_refused_for
    }
}

/// What a configuration write is about to do to a key.
#[derive(Debug, Clone, Copy)]
pub enum ConfigChange<'a> {
    /// Store `value`, in the secret store when `is_secret`. `confirm` is the typed phrase the
    /// master switch's door sends.
    Write {
        value: &'a Value,
        is_secret: bool,
        confirm: Option<&'a str>,
    },
    /// Remove the key from the store `is_secret` names.
    Remove { is_secret: bool },
}

impl<'a> ConfigChange<'a> {
    fn destination(self) -> DestinationChange<'a> {
        match self {
            Self::Write { value, .. } => DestinationChange::Write(value),
            Self::Remove { is_secret } => DestinationChange::Remove { is_secret },
        }
    }

    /// The value the key holds after the change, or `None` for a removal.
    fn written(self) -> Option<&'a Value> {
        match self {
            Self::Write { value, .. } => Some(value),
            Self::Remove { .. } => None,
        }
    }
}

/// Which door a configuration write came through, which decides whether S6's rule for the
/// settings that moved out of the environment is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteDoor {
    /// `POST /config/upsert` and `POST /config/remove`: every guard, S6's rule included.
    ConfigRoutes,
    /// A reviewed extension bundle's declared secret. It lands in the credential store, which
    /// no reader of a moved setting reads (`Config::get_param` reads the environment, then
    /// `config.yaml`), so S6's rule is not asked, as the bundle check did not ask it before
    /// agent settings S2 moved these gates.
    BundleSecret,
}

/// Which kind of refusal, for a caller that answers with a status: 400, 403 and 409, as the
/// routes have always answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalKind {
    /// The value is not one this key can hold.
    BadRequest,
    /// Not through this door, whoever asks.
    Forbidden,
    /// The person decides this, and the request carried no proof it came from them.
    Conflict,
}

/// Why a configuration write may not go ahead, in the words its caller is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRefusal {
    pub kind: RefusalKind,
    pub message: String,
}

impl ConfigRefusal {
    fn new(kind: RefusalKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// Why `change` to `key` may not go ahead, or `None` when it may: every gate the
/// configuration routes ask, in their order.
///
/// A write meets [`config_guard_refusal`]'s gates (S6's rule for the settings that moved out of
/// the environment included), then the mixing policy's refusal of the secret store, then the
/// shape of the few values the daemon knows (`BIOROUTER_MAX_TURNS`), then whether a provider
/// name names a provider this daemon can build. A removal meets the guards alone. The master
/// switch and the mixing policy pass with the request still to be judged by their owners,
/// which the caller asks next.
pub async fn config_write_refusal(
    config: &Config,
    key: &str,
    change: ConfigChange<'_>,
    standing: &WriteStanding,
) -> Option<ConfigRefusal> {
    if let Some(refused) =
        config_guard_refusal(config, key, change, standing, WriteDoor::ConfigRoutes).await
    {
        return Some(refused);
    }
    let ConfigChange::Write {
        value, is_secret, ..
    } = change
    else {
        return None;
    };
    // Never into the SECRET store, for the master switch's reason: the credential store is
    // not what the resolver reads, so a secret write would move this process's cached value
    // and silently revert at the next launch.
    if crate::privacy::mixing::is_mixing_policy_key(key) && is_secret {
        return Some(ConfigRefusal::new(
            RefusalKind::Forbidden,
            format!(
                "'{key}' is the cross-institution mixing policy and cannot be stored as a \
                 secret: the daemon reads it from its own record in the configuration \
                 directory and would not see a value written to the credential store."
            ),
        ));
    }
    if let Some(refusal) = config_value_refusal(key, value) {
        return Some(ConfigRefusal::new(RefusalKind::BadRequest, refusal));
    }
    provider_name_refusal(key, value)
        .await
        .map(|refusal| ConfigRefusal::new(RefusalKind::BadRequest, refusal))
}

/// The privacy and spending guards every configuration write and removal passes, in order:
/// the master switch's door, the mixing policy's (removal only), the usage limits, S6's rule
/// for the settings that moved out of the environment (through [`WriteDoor::ConfigRoutes`]
/// only), the capability keys and the destination keys. A reviewed extension bundle's
/// declared secrets ([`WriteDoor::BundleSecret`]) pass these and no more.
pub async fn config_guard_refusal(
    config: &Config,
    key: &str,
    change: ConfigChange<'_>,
    standing: &WriteStanding,
    door: WriteDoor,
) -> Option<ConfigRefusal> {
    let is_switch = crate::privacy::is_privacy_tiers_key(key);
    match change {
        ConfigChange::Write {
            is_secret, confirm, ..
        } => {
            // Issue #56 Task 30, hardening measure (2). The master switch is the ONE key a
            // configuration write will not store as an ordinary value.
            //
            // ⚠ The confirmed write must pass and a BARE write must be refused. What
            // separates them is the confirmation field, which is what Settings > Privacy
            // sends and what a tool call composing an ordinary config write does not. Exact
            // comparison, deliberately: a case-insensitive or trimmed match would let
            // "disable privacy tiers" through, and the phrase exists to be typed rather than
            // guessed.
            if is_switch {
                if confirm != Some(crate::privacy::PRIVACY_TIERS_DISABLE_PHRASE) {
                    return Some(ConfigRefusal::new(
                        RefusalKind::Forbidden,
                        master_switch_refusal(key),
                    ));
                }
                // ⚠ And never into the SECRET store, which the start-up loader does not read:
                // a confirmed secret write would set this process's atomic to `off` and then
                // silently revert to `on` at the next launch.
                if is_secret {
                    return Some(ConfigRefusal::new(
                        RefusalKind::Forbidden,
                        format!(
                            "'{key}' is the master privacy switch and cannot be stored as a \
                             secret: the daemon reads it from its own record in the \
                             configuration directory at start-up and would not see a value \
                             written to the credential store."
                        ),
                    ));
                }
            }
        }
        ConfigChange::Remove { .. } => {
            // Refused OUTRIGHT rather than taking the confirmation phrase: a delete of this
            // key removes it from disk, so the next start-up reads *absent* and resolves to
            // ON while the running daemon keeps whatever its atomic held. There is no
            // legitimate caller: Settings > Privacy writes 'on' or 'off' and never deletes.
            if is_switch {
                return Some(ConfigRefusal::new(
                    RefusalKind::Forbidden,
                    master_switch_refusal(key),
                ));
            }
            // Issue #56 Task 52, DR-27: "one predicate, every verb". A delete of the mixing
            // policy is a way to ask for the default back without proving a human or facing
            // the direction guard, and the panel writes one of the three modes and never
            // deletes.
            if crate::privacy::mixing::is_mixing_policy_key(key) {
                return Some(ConfigRefusal::new(
                    RefusalKind::Forbidden,
                    format!(
                        "'{key}' is the cross-institution mixing policy and cannot be removed as \
                         an ordinary configuration value: set it to 'open', 'standard' or \
                         'strict' from Settings > Privacy, which is the one door that \
                         proves a human and asks the operating system before it relaxes \
                         anything."
                    ),
                ));
            }
        }
    }
    // The usage limits are enforced, so writing or deleting their section needs the same
    // proof `PUT /usage/limits` asks for.
    if let Some(refused) = usage_limits_refusal(key, standing) {
        return Some(refused);
    }
    // The settings that were read only from the environment until S6 (the shell sandbox,
    // checkpoints, project hooks, the cost caps) could not be loosened through these routes
    // before they moved into `config.yaml`, so loosening one still needs the person. A
    // removal hands one back to its default, which can be looser (a strict sandbox is off
    // when unset).
    if door == WriteDoor::ConfigRoutes {
        if let Some(refused) = moved_setting_refusal(config, key, change.written(), standing) {
            return Some(refused);
        }
    }
    // Issue #56 DR-16, open question 24. A handful of keys decide what capability the next
    // session comes up with (`restore_provider_from_session` falls back to the config
    // provider), so a write here is a tier raise with no `/agent/update_provider` call at
    // all, and a delete is a write of the DEFAULT (`OLLAMA_HOST` falls back to loopback, which
    // is Private). Key-scoped, NOT blanket: the GUI writes config on nearly every settings
    // interaction, and a rule that fires constantly is a rule people route around.
    //
    // DR-15's master opt-out, read INSIDE the gate. A direct read, not a `CallCapability`: a
    // configuration write is not a tool call and has no admitted capability to inherit.
    // SD-18: the person in a `biorouter serve` page proves themselves here too; a caller
    // holding only the secret does not.
    if crate::privacy::privacy_tiers_enabled()
        && crate::privacy::is_capability_key(key)
        && !standing.is_provider_choice_proven()
    {
        return Some(ConfigRefusal::new(
            RefusalKind::Conflict,
            PrivacyRefusal::CapabilityConfigNeedsUser {
                key: key.to_owned(),
            }
            .to_string(),
        ));
    }
    destination_change_refusal(config, key, change.destination(), standing).await
}

/// Why a change to `key` may not move where a provider sends its requests, or `None` when it
/// may.
///
/// A key in [`crate::providers::destination_keys`] decides where a provider sends its
/// requests, and with them its saved key or this computer's own sign-in. A chat on that
/// provider, `GET /config/providers/{name}/models` and a live `/config/check_provider` all
/// send the credential wherever the key points, so a caller holding only the daemon secret
/// (which a public chat's shell can recover) that could move it would decide who receives the
/// key. Changing one therefore takes the proof of a person, as the capability keys do
/// (DR-16). Unlike them it does not wait on the privacy master switch: it protects a
/// credential in every tier, as the secret guard does.
///
/// A daemon that holds no user-action key (`biorouter serve`, or the desktop's fault state)
/// can prove no one, so there the key is changed on the computer itself. A change that leaves
/// the key resolving to what it resolves to now is not refused: a settings form re-saves an
/// untouched host beside a new key, and that moves nothing.
///
/// ⚠ This closes the HTTP door only. `config.yaml` itself is still writable by the agent's
/// shell (DR-14's filesystem deny is deferred), and every sender above follows the file.
pub async fn destination_change_refusal(
    config: &Config,
    key: &str,
    change: DestinationChange<'_>,
    standing: &WriteStanding,
) -> Option<ConfigRefusal> {
    if !crate::providers::is_destination_key(key) {
        return None;
    }
    let reader = standing.refusal_reader()?;
    let defaults = declared_defaults(key).await;
    (!leaves_destination_unchanged(config, key, change, &defaults))
        .then(|| ConfigRefusal::new(RefusalKind::Conflict, destination_refusal(key, reader)))
}

/// Why this daemon cannot tell who asked, for the two readers who are people.
pub const CANNOT_CONFIRM_A_PERSON: &str = "This Biorouter cannot confirm who makes a change, \
     and a browser opened with `biorouter serve` never can";
/// …and for the desktop app's daemon started without its key.
pub const DESKTOP_KEY_MISSING: &str = "Biorouter cannot confirm that this change came from \
     you: the app that started it was meant to hand it a key for that, and none arrived";

/// The refusal a configuration write or removal gives for a destination key.
pub fn destination_refusal(key: &str, reader: RefusalReader) -> String {
    let what = format!(
        "'{key}' decides where a provider sends its requests and the key or sign-in they carry"
    );
    match reader {
        RefusalReader::Agent => format!(
            "{what}, so changing it is the user's decision, and this request carried no proof it \
             came from them. Nothing was changed. The user can change it in the provider's \
             settings in the Biorouter app, or with `biorouter configure` on the computer running \
             Biorouter."
        ),
        RefusalReader::HostComputer => format!(
            "{what}. {CANNOT_CONFIRM_A_PERSON}, so this setting is changed on the computer running \
             Biorouter: run `biorouter configure` there, or use the Biorouter desktop app on that \
             computer. Nothing was changed."
        ),
        RefusalReader::DesktopWithoutItsKey => format!(
            "{DESKTOP_KEY_MISSING}. {what}, so nothing was changed. Quit and reopen Biorouter, then \
             change it again."
        ),
    }
}

/// What a configuration write or removal of the usage-limits section says without the
/// person's proof.
///
/// The limits are enforced in the reply loop, so this section is a spending control:
/// `PUT /usage/limits` takes the proof for that reason, and the generic config routes must
/// not be a way around it. Written for a model, because a model is who reaches it.
pub const USAGE_LIMITS_NEED_USER: &str =
    "Biorouter's usage limits are a setting only the person at the keyboard may change, and this \
     request carried no proof it came from them. Nothing was changed. Do not retry; the same \
     call will be refused again. Tell the user the limit was reached and let them raise it from \
     the chat's cost card or Settings > Usage and cost.";

/// The refusal for a write or delete of the usage-limits section that carries no user-action
/// proof, or `None` when the key is another one or the proof is there. Independent of the
/// privacy master switch: a budget is not a privacy control, and turning privacy tiers off
/// must not lift it.
fn usage_limits_refusal(key: &str, standing: &WriteStanding) -> Option<ConfigRefusal> {
    (crate::config::usage::is_usage_limits_key(key) && !standing.is_user_action())
        .then(|| ConfigRefusal::new(RefusalKind::Forbidden, USAGE_LIMITS_NEED_USER))
}

/// What a configuration write or removal says when it would loosen one of the settings that
/// moved out of the environment without the person's proof. Written for a model, because a
/// model is who reaches it.
pub const MOVED_SETTING_NEEDS_USER: &str =
    "Loosening this setting needs the person at the keyboard, and this request carried no \
     proof it came from them. Nothing was changed. Do not retry; the same call will be \
     refused again. Tightening it needs no proof.";

/// The refusal for a write (`to` is the value) or removal (`to` is `None`) of a setting that
/// was read only from the environment until S6, when the change would loosen it and carries
/// no user-action proof ([`crate::settings::loosening_needs_person`]), or `None` when it may
/// go ahead. Before the move a write to `config.yaml` changed nothing about these settings,
/// so this keeps an unproven caller exactly where it was. Independent of the privacy master
/// switch: the sandbox and the cost caps are not privacy controls.
pub fn moved_setting_refusal(
    config: &Config,
    key: &str,
    to: Option<&Value>,
    standing: &WriteStanding,
) -> Option<ConfigRefusal> {
    (!standing.is_user_action() && super::loosening_needs_person(config, key, to))
        .then(|| ConfigRefusal::new(RefusalKind::Forbidden, MOVED_SETTING_NEEDS_USER))
}

/// The one sentence both verbs refuse the master switch with. One copy, so the two channels
/// cannot drift into saying different things about the same rule.
pub fn master_switch_refusal(key: &str) -> String {
    format!(
        "'{key}' is the master privacy switch. It cannot be written or removed as an ordinary \
         configuration value: change it in Settings > Privacy, which asks the user to type \
         the confirmation phrase and explains what turning it off exposes."
    )
}

/// Why a value cannot be stored under `key`, for the few keys whose shape the daemon knows,
/// or `None` when it may be written.
///
/// Zero explicitly means unlimited turns. Empty and invalid entries must not silently remove
/// a saved limit.
fn config_value_refusal(key: &str, value: &Value) -> Option<String> {
    if key != "BIOROUTER_MAX_TURNS" {
        return None;
    }
    let parsed = match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    };
    match parsed.map(u32::try_from) {
        Some(Ok(_)) => None,
        _ => Some(format!(
            "Max turns must be a whole number of at least 0 (0 means unlimited), so {value} was not saved."
        )),
    }
}

/// Whether `key` holds a provider NAME: the one new chats start on, the default worker
/// model's, or the retired lead provider (which `config::retired_lead_worker` carries onto
/// `BIOROUTER_PROVIDER` at the next start, so it is checked like the key it becomes).
fn names_a_provider(key: &str) -> bool {
    key.eq_ignore_ascii_case("BIOROUTER_PROVIDER")
        || key.eq_ignore_ascii_case(crate::agents::default_worker::WORKER_PROVIDER_KEY)
        || key.eq_ignore_ascii_case("BIOROUTER_LEAD_PROVIDER")
}

/// Why `value` may not be stored under `key` because it names no provider this daemon can
/// build, or `None` when it may be written (and always for a key that does not name a
/// provider). Asked after every privacy gate and before the write.
///
/// A custom provider another process added (`biorouter configure`) is on disk but not yet in
/// this daemon's registry, so the custom providers are read again once before a name is
/// called unknown.
async fn provider_name_refusal(key: &str, value: &Value) -> Option<String> {
    if !names_a_provider(key) {
        return None;
    }
    let registered = || async {
        crate::providers::providers()
            .await
            .into_iter()
            .map(|(metadata, _)| metadata.name)
            .collect::<Vec<String>>()
    };
    // `?` returns `None` here: a registered name may be written.
    unknown_provider_refusal(key, value, &registered().await)?;
    if let Err(error) = crate::providers::refresh_custom_providers().await {
        // The target the route logged under before agent settings S2 moved this check, so a
        // log filter that named it still sees the line.
        tracing::warn!(
            target: "biorouter_server::routes::config_management",
            "could not re-read custom providers: {}",
            crate::logging::error_kind(&error)
        );
    }
    unknown_provider_refusal(key, value, &registered().await)
}

/// Why `value` cannot be stored under a key that names a provider (see [`names_a_provider`]),
/// or `None` when it names one of `registered`: the built-in, declarative and custom
/// providers this daemon can build.
///
/// T3-SH-7. Settings' "Edit configuration" writes through `/config/upsert`, and it saved
/// `BIOROUTER_PROVIDER: bogus_provider_qa` with "Configuration updated". Every new chat then
/// failed to start, and the app raised the non-private-model disclosure for a provider that
/// does not exist. `/config/set_provider` already refuses such a name, by building the
/// provider.
///
/// ⚠ The name is compared exactly as it will be stored. The route writes `value` unchanged,
/// and the factory looks a provider up by that exact string (`get_from_registry` does not
/// trim), so a check that trimmed first passed `" openai "` and saved a name no new chat could
/// start on. A name with spaces around it is refused with a sentence that says so, rather than
/// quietly rewritten: every gate above this check judged the value as sent, and the value
/// written must be the value they judged.
fn unknown_provider_refusal(key: &str, value: &Value, registered: &[String]) -> Option<String> {
    let name = value.as_str().unwrap_or_default();
    let is_registered = |candidate: &str| registered.iter().any(|known| known == candidate);
    if !name.is_empty() && is_registered(name) {
        return None;
    }
    let trimmed = name.trim();
    if trimmed != name && !trimmed.is_empty() && is_registered(trimmed) {
        return Some(format!(
            "'{name}' has spaces around the provider name, so {key} was not changed. Save it \
             as '{trimmed}'."
        ));
    }
    let shown = if name.is_empty() {
        value.to_string()
    } else {
        format!("'{name}'")
    };
    Some(format!(
        "{shown} is not a provider Biorouter can use, so {key} was not changed. Choose a \
         provider in Models > Chat models."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn standing(user_action: bool, refused_for: Option<RefusalReader>) -> WriteStanding {
        WriteStanding::from_request_proofs(user_action, refused_for)
    }

    /// W2-PRV-8. Privacy is a section of Settings, not a tab of its own, so
    /// a refusal that sends the person to "Settings > App > Privacy" names a place
    /// that does not exist.
    #[test]
    fn the_master_switch_refusal_names_the_real_place() {
        let refusal = master_switch_refusal("BIOROUTER_PRIVACY_TIERS");
        assert!(refusal.contains("Settings > Privacy"), "{refusal}");
        assert!(!refusal.contains("Settings > App > Privacy"), "{refusal}");
    }

    /// Explicit zero removes the limit; malformed or empty entries do not.
    #[test]
    fn max_turns_accepts_unlimited_and_refuses_invalid_values() {
        for refused in [
            json!(-5),
            json!(""),
            json!(" -1 "),
            json!(2.5),
            json!("many"),
            json!(null),
            json!(u64::from(u32::MAX) + 1),
        ] {
            let refusal = config_value_refusal("BIOROUTER_MAX_TURNS", &refused)
                .unwrap_or_else(|| panic!("{refused} was accepted as a max-turns limit"));
            assert!(
                refusal.starts_with(
                    "Max turns must be a whole number of at least 0 (0 means unlimited)"
                ),
                "{refusal}"
            );
        }
        for accepted in [
            json!(0),
            json!("0"),
            json!(1),
            json!(100),
            json!("250"),
            json!(u32::MAX),
        ] {
            assert_eq!(
                config_value_refusal("BIOROUTER_MAX_TURNS", &accepted),
                None,
                "{accepted}"
            );
        }
        // Only the one key is shaped here.
        assert_eq!(config_value_refusal("SOME_OTHER_KEY", &json!(0)), None);
    }

    /// T3-SH-7: Edit configuration saved any provider name, and every new chat
    /// then failed to start.
    #[test]
    fn a_provider_name_must_be_one_this_daemon_can_build() {
        let registered = ["openai".to_string(), "versa_azure".to_string()];
        for key in [
            "BIOROUTER_PROVIDER",
            "BIOROUTER_WORKER_PROVIDER",
            "BIOROUTER_LEAD_PROVIDER",
            "biorouter_provider",
        ] {
            assert!(names_a_provider(key), "{key}");
            for accepted in [json!("openai"), json!("versa_azure")] {
                assert_eq!(
                    unknown_provider_refusal(key, &accepted, &registered),
                    None,
                    "{key} = {accepted}"
                );
            }
            // The route stores the value as sent and the factory does not trim
            // when it looks the name up, so a padded name is refused, in words
            // that say what to change, rather than saved for every new chat to
            // fail on.
            for (padded, bare) in [
                (" versa_azure ", "versa_azure"),
                ("openai ", "openai"),
                ("\topenai\n", "openai"),
            ] {
                let refusal = unknown_provider_refusal(key, &json!(padded), &registered)
                    .unwrap_or_else(|| panic!("{key} = {padded:?} was accepted"));
                assert!(refusal.contains("has spaces around"), "{refusal}");
                assert!(refusal.contains(&format!("'{bare}'")), "{refusal}");
                assert!(refusal.contains(key), "{refusal}");
            }
            for refused in [
                json!("bogus_provider_qa"),
                json!("OpenAI"),
                json!(" bogus_provider_qa "),
                json!("   "),
                json!(""),
                json!(null),
                json!(3),
            ] {
                let refusal = unknown_provider_refusal(key, &refused, &registered)
                    .unwrap_or_else(|| panic!("{key} = {refused} was accepted"));
                assert!(
                    refusal.contains("is not a provider Biorouter can use"),
                    "{refusal}"
                );
                assert!(refusal.contains(key), "{refusal}");
            }
        }
        let refusal = unknown_provider_refusal(
            "BIOROUTER_PROVIDER",
            &json!("bogus_provider_qa"),
            &registered,
        )
        .expect("refused");
        assert!(
            refusal.starts_with("'bogus_provider_qa' is not a provider"),
            "{refusal}"
        );
        // Only the keys that name a provider are checked.
        assert!(!names_a_provider("BIOROUTER_MODEL"));
        assert!(!names_a_provider("OPENAI_HOST"));
    }

    /// Review of W2-PRV-2, round 4. A daemon that holds no user-action key
    /// refuses every change to a destination key, and on `biorouter serve` the
    /// reader is a person in the Biorouter page of a browser. The agent's
    /// sentence ("this request carried no proof it came from them ... change it
    /// in the provider's settings in the Biorouter app") pointed that person
    /// back at the page they were on. Each reader now gets its own sentence;
    /// the gate does not change.
    #[test]
    fn a_destination_refusal_is_worded_for_whoever_reads_it() {
        let agent = destination_refusal("OPENAI_HOST", RefusalReader::Agent);
        assert!(agent.contains("no proof it came from them"), "{agent}");
        assert!(agent.contains("The user can change it"), "{agent}");

        let person = destination_refusal("OPENAI_HOST", RefusalReader::HostComputer);
        assert!(person.contains("'OPENAI_HOST'"), "{person}");
        assert!(person.contains("`biorouter configure`"), "{person}");
        assert!(person.contains("computer running Biorouter"), "{person}");
        assert!(person.contains("`biorouter serve`"), "{person}");
        for agent_words in ["no proof", "the user's decision", "provider's settings"] {
            assert!(!person.contains(agent_words), "{person}");
        }

        let desktop = destination_refusal("OPENAI_HOST", RefusalReader::DesktopWithoutItsKey);
        assert!(desktop.contains("Quit and reopen Biorouter"), "{desktop}");
        assert!(!desktop.contains("no proof"), "{desktop}");

        for sentence in [agent, person, desktop] {
            assert!(
                sentence.contains("Nothing was changed")
                    || sentence.contains("nothing was changed")
            );
        }
    }

    /// The usage limits are a spending control: a write or delete of their
    /// section needs the person's proof, whatever the privacy switch says, and
    /// no other key is touched by that rule.
    #[test]
    fn the_usage_section_needs_the_person_and_other_keys_do_not() {
        let refused = usage_limits_refusal("usage", &standing(false, Some(RefusalReader::Agent)))
            .expect("an unproven write of the usage section is refused");
        assert_eq!(refused.kind, RefusalKind::Forbidden);
        assert_eq!(refused.message, USAGE_LIMITS_NEED_USER);
        assert!(usage_limits_refusal("usage", &standing(true, None)).is_none());
        assert!(usage_limits_refusal("BIOROUTER_MAX_TURNS", &standing(false, None)).is_none());
        // The provider-choice proof is not the person's proof: SD-18 admits the
        // served person for providers and nothing else.
        assert!(usage_limits_refusal("usage", &standing(false, None)).is_some());
    }

    /// S6's rule for the settings that moved out of the environment is asked by the
    /// configuration routes' chain, in both verbs, and not of a bundle's declared secret,
    /// which lands in the credential store no reader of those settings reads. The
    /// provider-choice proof is not the person's proof here either.
    #[tokio::test]
    async fn only_the_config_routes_ask_the_moved_settings_rule() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(&path, "BIOROUTER_SHELL_SANDBOX: strict\n").unwrap();
        let config = Config::new_with_file_secrets(path, dir.path().join("secrets.yaml")).unwrap();
        let off = json!("off");
        let write = ConfigChange::Write {
            value: &off,
            is_secret: false,
            confirm: None,
        };
        let remove = ConfigChange::Remove { is_secret: false };
        let asked = |change, standing, door| {
            let config = &config;
            async move {
                config_guard_refusal(config, "BIOROUTER_SHELL_SANDBOX", change, &standing, door)
                    .await
            }
        };
        for unproven in [
            standing(false, Some(RefusalReader::Agent)),
            standing(false, None),
        ] {
            for change in [write, remove] {
                let refused = asked(change, unproven, WriteDoor::ConfigRoutes)
                    .await
                    .expect("loosening the sandbox without the person's proof is refused");
                assert_eq!(refused.kind, RefusalKind::Forbidden);
                assert_eq!(refused.message, MOVED_SETTING_NEEDS_USER);
                assert_eq!(asked(change, unproven, WriteDoor::BundleSecret).await, None);
            }
        }
        for change in [write, remove] {
            assert_eq!(
                asked(change, standing(true, None), WriteDoor::ConfigRoutes).await,
                None
            );
        }
        // Keeping the value in force moves nothing.
        let strict = json!("strict");
        let keep = ConfigChange::Write {
            value: &strict,
            is_secret: false,
            confirm: None,
        };
        assert_eq!(
            asked(
                keep,
                standing(false, Some(RefusalReader::Agent)),
                WriteDoor::ConfigRoutes
            )
            .await,
            None
        );
    }

    /// The two proofs stay apart in a standing, as they do in a request: SD-18's
    /// served person is proven for the provider keys and for nothing else.
    #[test]
    fn a_standing_keeps_its_two_proofs_apart() {
        let served = standing(false, None);
        assert!(served.is_provider_choice_proven());
        assert!(!served.is_user_action());
        assert_eq!(served.refusal_reader(), None);
        let agent = standing(false, Some(RefusalReader::Agent));
        assert!(!agent.is_provider_choice_proven());
        assert_eq!(agent.refusal_reader(), Some(RefusalReader::Agent));
        let person = standing(true, None);
        assert!(person.is_user_action() && person.is_provider_choice_proven());
    }

    /// The chain's order is the routes' order before agent settings S2, so a
    /// request that two gates would refuse is told the same thing it was told
    /// then. A source scan: the routes' own tests prove each gate, and this
    /// fails when a gate is moved, dropped or put after another.
    #[test]
    fn the_chain_asks_its_gates_in_the_routes_order() {
        let source = include_str!("write_gate.rs");
        let body_of = |signature: &str| -> String {
            let (_, body) = source
                .split_once(signature)
                .unwrap_or_else(|| panic!("{signature} is in this file"));
            let (body, _) = body.split_once("\n}\n").expect("the function's end");
            body.lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let in_order = |signature: &str, steps: &[&str]| {
            let body = body_of(signature);
            let at: Vec<usize> = steps
                .iter()
                .map(|step| {
                    body.find(step)
                        .unwrap_or_else(|| panic!("{signature} no longer asks {step}"))
                })
                .collect();
            assert!(
                at.windows(2).all(|pair| pair[0] < pair[1]),
                "{signature} asks {steps:?} out of order: {at:?}"
            );
        };
        in_order(
            "pub async fn config_guard_refusal(",
            &[
                "PRIVACY_TIERS_DISABLE_PHRASE",
                "is_secret {",
                "ConfigChange::Remove",
                "is_mixing_policy_key(",
                "usage_limits_refusal(",
                "door == WriteDoor::ConfigRoutes",
                "moved_setting_refusal(",
                "privacy_tiers_enabled()",
                "is_capability_key(",
                "is_provider_choice_proven()",
                "destination_change_refusal(",
            ],
        );
        in_order(
            "pub async fn config_write_refusal(",
            &[
                "config_guard_refusal(",
                "WriteDoor::ConfigRoutes",
                "is_mixing_policy_key(",
                "config_value_refusal(",
                "provider_name_refusal(",
            ],
        );
        // And the provider-name check is the registry, re-read once before a
        // name is called unknown, and its second answer is the refusal.
        let helper = body_of("async fn provider_name_refusal(");
        let first = helper
            .find("unknown_provider_refusal(")
            .expect("the helper asks the registry");
        let reread = helper
            .find("refresh_custom_providers(")
            .expect("the helper re-reads custom providers");
        let last = helper
            .rfind("unknown_provider_refusal(")
            .expect("the helper asks again");
        assert!(first < reread && reread < last, "{helper}");
        assert!(
            helper
                .trim_end()
                .ends_with("unknown_provider_refusal(key, value, &registered().await)"),
            "the second answer is the refusal: {helper}"
        );
    }
}
