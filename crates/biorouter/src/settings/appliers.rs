//! The appliers for the daemon-owned stores (agent-settings design, "Stores and appliers").
//!
//! Each applier writes through the function the owner's own door calls, so a chat is never
//! weaker than the door: `Config::set_param` behind the host's config gate, the capability
//! switch `config/extensions.rs` keeps, `PermissionManager`, and, through the host, each
//! service's record and the chat's own state. Every applier follows the same three steps:
//!
//! 1. re-read the value just before the write and refuse, "It changed while waiting (now X);
//!    nothing changed", when it is no longer the value the decision (or the card) showed;
//! 2. write;
//! 3. read the value back and report "nothing changed" when it did not move.
//!
//! Values cross this module as Settings shows them (a percent as 80); [`stored`] turns one into
//! what the owner stores. `Value::Null` is "unset".

use async_trait::async_trait;
use serde_json::Value;

use super::effective::{effective, stored};
use super::registry::{Entry, PermissionFamily, Store, ValueType, UNLIMITED};
use super::render::format_value;
use super::standing::Standing;
use super::write_gate::{config_write_refusal, ConfigChange, WriteStanding};
use crate::agents::usage_limit::ChatLimitOverride;
use crate::catalog::{CatalogEvents, CatalogExtensionChange};
use crate::config::permission::{PermissionLevel, PermissionManager};
use crate::config::{Config, EnvShadow};

/// The gate a `config` write passes before it lands, entered with the call's [`Standing`].
#[async_trait]
pub trait ConfigGate: Send + Sync {
    /// The sentence that refuses writing `value` (as stored; `Null` removes the key) to `key`
    /// in `config`, or `None`.
    async fn refusal(
        &self,
        config: &Config,
        key: &str,
        value: &Value,
        standing: Standing,
    ) -> Option<String>;
}

/// What [`CoreConfigGate`] says: a capability or destination key is the person's, on the
/// Models page.
pub const MODELS_KEY_REFUSAL: &str =
    "Only you can change this, on the Models page; nothing changed.";

/// The gate a host with no daemon around it uses: the keys no settings write may touch. The
/// tier rule already sends them to the person; this refuses them again at the write.
pub struct CoreConfigGate;

#[async_trait]
impl ConfigGate for CoreConfigGate {
    async fn refusal(
        &self,
        _config: &Config,
        key: &str,
        _value: &Value,
        _standing: Standing,
    ) -> Option<String> {
        core_refusal(key)
    }
}

fn core_refusal(key: &str) -> Option<String> {
    (crate::privacy::is_capability_key(key)
        || crate::providers::destination_keys::is_destination_key(key))
    .then(|| MODELS_KEY_REFUSAL.to_string())
}

/// The gate the daemon's host installs (agent settings S3, Part B): [`CoreConfigGate`]'s floor,
/// then the whole chain the configuration routes ask ([`config_write_refusal`]), in their order
/// and with their sentences, entered with the [`WriteStanding`] the call's [`Standing`] gives.
/// A chat's `config` write is therefore refused wherever the person's own door would refuse a
/// caller holding only the daemon secret, and an approved card passes where the person's own
/// request passes.
pub struct RouteConfigGate;

#[async_trait]
impl ConfigGate for RouteConfigGate {
    async fn refusal(
        &self,
        config: &Config,
        key: &str,
        value: &Value,
        standing: Standing,
    ) -> Option<String> {
        if let Some(refused) = core_refusal(key) {
            return Some(refused);
        }
        let write_as = WriteStanding::from_settings(standing);
        // A settings write stores an ordinary value: never into the credential store, and
        // never with the master switch's typed phrase (the switch is a record, not a key).
        let change = match value {
            Value::Null => ConfigChange::Remove { is_secret: false },
            value => ConfigChange::Write {
                value,
                is_secret: false,
                confirm: None,
            },
        };
        config_write_refusal(config, key, change, &write_as)
            .await
            .map(|refused| refused.message)
    }
}

/// Whether two values are the same setting value: numbers compare as numbers at any depth, so
/// 70 and 70.0 are one percent and `{"dollars": 5}` is `{"dollars": 5.0}`.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() < 1e-9,
            _ => a == b,
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, value)| y.get(key).is_some_and(|other| same(value, other)))
        }
        _ => a == b,
    }
}

/// "It changed while waiting (now X); nothing changed."
pub fn moved(entry: &Entry, now: &Value) -> String {
    format!(
        "It changed while waiting (now {}); nothing changed.",
        shown_text(entry, now)
    )
}

/// The write did not take.
pub fn unmoved(entry: &Entry) -> String {
    format!("{} did not change; nothing changed.", entry.label)
}

/// A value as a result line shows it: "set" or "not set" for a sensitive value.
pub fn shown_text(entry: &Entry, value: &Value) -> String {
    if entry.sensitive_value {
        let set = match value {
            Value::Null => false,
            Value::String(text) => !text.trim().is_empty(),
            Value::Array(items) => !items.is_empty(),
            _ => true,
        };
        return if set { "set" } else { "not set" }.into();
    }
    if let (
        Some(ValueType::Enum { values }) | Some(ValueType::Keyed { values }),
        Value::String(text),
    ) = (&entry.value_type, value)
    {
        if let Some(found) = values.iter().find(|candidate| &candidate.value == text) {
            return found.label.clone();
        }
    }
    format_value(entry, value)
}

/// What wins over `config.yaml`, in words, with where to change it.
pub fn shadow_sentence(shadow: EnvShadow) -> &'static str {
    match shadow {
        EnvShadow::Environment => {
            "The environment Biorouter started with sets this, so a change here would not take \
             effect; set it where Biorouter starts. Nothing changed."
        }
        EnvShadow::ProviderProfile => {
            "A provider profile sets this, so a change here would not take effect. Nothing \
             changed."
        }
        EnvShadow::TaskOverride => {
            "A running task holds this value for now; try again in a moment. Nothing changed."
        }
    }
}

// ---------------------------------------------------------------------------------------
// config

/// A `config` setting as Settings shows it; `Null` when nothing is stored and there is no
/// default.
pub fn config_value(entry: &Entry, config: &Config) -> Value {
    effective(entry, config).value.unwrap_or(Value::Null)
}

/// What `config.yaml` itself holds for `key`, for the watcher's snapshot.
fn stored_in_file(config: &Config, key: &str) -> Option<Value> {
    config.all_values().ok()?.remove(key)
}

/// Write a `config` setting. `expected` is the value the decision was made against.
pub async fn apply_config(
    entry: &Entry,
    config: &Config,
    gate: &dyn ConfigGate,
    standing: Standing,
    expected: &Value,
    to: &Value,
    catalog: &CatalogEvents,
) -> Result<(), String> {
    let Store::Config { key } = &entry.store else {
        return Err("That setting is not kept in the configuration.".into());
    };
    if let Some(shadow) = Config::env_shadow(key) {
        return Err(shadow_sentence(shadow).into());
    }
    let now = config_value(entry, config);
    if !same(&now, expected) {
        return Err(moved(entry, &now));
    }
    let value = stored(entry, to.clone());
    if let Some(refusal) = gate.refusal(config, key, &value, standing).await {
        return Err(refusal);
    }
    // The watcher announces only what moved under this process, so the write and its record
    // are one step it cannot look between.
    catalog
        .write_setting(
            key,
            || {
                if value.is_null() {
                    config.delete(key)
                } else {
                    config.set_param(key, &value)
                }
            },
            || stored_in_file(config, key),
        )
        .map_err(|error| format!("Biorouter could not save it ({error}); nothing changed."))?;
    let after = config_value(entry, config);
    let wanted = if to.is_null() {
        entry.default.clone().unwrap_or(Value::Null)
    } else {
        to.clone()
    };
    if !same(&after, &wanted) {
        return Err(unmoved(entry));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// extension_default

/// Whether new chats start with a built-in capability.
pub fn extension_default_value(entry: &Entry, config: &Config) -> Value {
    effective(entry, config).value.unwrap_or(Value::Null)
}

/// Turn a built-in capability on or off for new chats. Only a key the registry lists as a
/// capability reaches here, and the capability is found by identity, so an extension of the
/// person's own that holds the name is refused and never switched. Returns the catalog row the
/// call announces.
pub fn apply_extension_default(
    entry: &Entry,
    config: &Config,
    standing: Standing,
    expected: &Value,
    to: &Value,
    catalog: &CatalogEvents,
) -> Result<Option<CatalogExtensionChange>, String> {
    use crate::config::extensions::{
        refresh_extension_snapshot_in, set_own_capability_enabled_in, OwnCapabilitySwitch,
    };
    let Store::ExtensionDefault { key } = &entry.store else {
        return Err("That setting is not a capability.".into());
    };
    let Some(enabled) = to.as_bool() else {
        return Err(format!("{} is on or off.", entry.label));
    };
    // The dictionary's own door asks the person to turn it on (decision O-3's exception).
    if key == "dictionary" && enabled && !standing.is_person() {
        return Err("Turning on Dictionary needs your approval; nothing changed.".into());
    }
    let now = extension_default_value(entry, config);
    if !same(&now, expected) {
        return Err(moved(entry, &now));
    }
    let switched = set_own_capability_enabled_in(config, key, enabled)
        .map_err(|error| format!("Biorouter could not save it ({error}); nothing changed."))?;
    let announced = match switched {
        OwnCapabilitySwitch::Moved(row) => {
            // The watcher announces only what moved under this process.
            refresh_extension_snapshot_in(config, catalog);
            Some(*row)
        }
        OwnCapabilitySwitch::AlreadySo => None,
        OwnCapabilitySwitch::PersonsOwn => {
            return Err(format!(
                "An extension of your own uses the name {key}, so {} is not offered; nothing \
                 changed.",
                entry.label
            ))
        }
        OwnCapabilitySwitch::NotOffered => {
            return Err(format!(
                "{} is not offered in this installation; nothing changed.",
                entry.label
            ))
        }
    };
    let after = extension_default_value(entry, config);
    if !same(&after, to) {
        return Err(unmoved(entry));
    }
    Ok(announced)
}

// ---------------------------------------------------------------------------------------
// permission

fn level_value(level: Option<PermissionLevel>) -> Value {
    match level {
        Some(PermissionLevel::AlwaysAllow) => Value::from("always_allow"),
        Some(PermissionLevel::AskBefore) => Value::from("ask_before"),
        Some(PermissionLevel::NeverAllow) => Value::from("never_allow"),
        None => Value::Null,
    }
}

fn level_of(value: &Value) -> Option<PermissionLevel> {
    match value.as_str()? {
        "always_allow" => Some(PermissionLevel::AlwaysAllow),
        "ask_before" => Some(PermissionLevel::AskBefore),
        "never_allow" => Some(PermissionLevel::NeverAllow),
        _ => None,
    }
}

/// One tool's level in a permission family; `Null` when the person never chose one.
pub fn permission_value(
    manager: &PermissionManager,
    family: PermissionFamily,
    tool: &str,
) -> Value {
    level_value(match family {
        PermissionFamily::Tool => manager.get_user_permission(tool),
        PermissionFamily::Smart => manager.get_smart_approve_permission(tool),
    })
}

/// The sentence refusing a value the registry lists but the store cannot hold, or `None`.
/// Smart approval never keeps "Always allow" for a tool: an automatic tool-wide approval
/// cannot authorize a new call, so the store reads it back as unset. Asked before any tier, so
/// no card is shown for a change that could not take.
pub fn store_refusal(entry: &Entry, to: &Value) -> Option<String> {
    match &entry.store {
        Store::Permission {
            family: PermissionFamily::Smart,
        } if matches!(level_of(to), Some(PermissionLevel::AlwaysAllow)) => Some(format!(
            "{} can't be Always allow, because Smart approval still judges each call. It takes \
             Never allow or Ask before.",
            entry.label
        )),
        Store::Chat { field } if field == "usage_limit" => chat_usage_limit(entry, to).err(),
        _ => None,
    }
}

/// The override a chat's usage limit value asks for: [`UNLIMITED`] (no limit for this chat,
/// whatever the default says), the units it names with every other unit lifted, or `None` to
/// follow the default. Tokens are whole and at least one, so nothing is written that the chat
/// would read back as another value (a fraction of a token rounding to none is unlimited).
pub fn chat_usage_limit(entry: &Entry, value: &Value) -> Result<Option<ChatLimitOverride>, String> {
    let wrong = || {
        format!(
            "{} takes {}. Tokens are a whole number.",
            entry.label,
            super::render::limit_shape_of(entry)
        )
    };
    let Value::Object(units) = value else {
        return match value {
            Value::Null => Ok(None),
            Value::String(text) if text == UNLIMITED => Ok(Some(ChatLimitOverride::Unlimited)),
            _ => Err(wrong()),
        };
    };
    if units.is_empty()
        || units
            .keys()
            .any(|unit| unit != "dollars" && unit != "tokens")
    {
        return Err(wrong());
    }
    let max_usd = match units.get("dollars").map(Value::as_f64) {
        None => None,
        Some(Some(usd)) if usd.is_finite() && usd > 0.0 => Some(usd),
        Some(_) => return Err(wrong()),
    };
    let max_tokens = match units.get("tokens").map(Value::as_f64) {
        None => None,
        // Below 2^53, so the count is read back exactly as it was asked for.
        Some(Some(tokens))
            if tokens.fract() == 0.0 && (1.0..=9_007_199_254_740_992.0).contains(&tokens) =>
        {
            Some(tokens as u64)
        }
        Some(_) => return Err(wrong()),
    };
    Ok(Some(ChatLimitOverride::Limit {
        max_tokens,
        max_usd,
    }))
}

/// Set (or, with `Null`, forget) one tool's level. The administrator's lock was asked by the
/// tier rule; the managed policy still judges every call whatever this file says.
pub fn apply_permission(
    entry: &Entry,
    manager: &PermissionManager,
    tool: &str,
    expected: &Value,
    to: &Value,
) -> Result<(), String> {
    let Store::Permission { family } = &entry.store else {
        return Err("That setting is not a tool permission.".into());
    };
    if let Some(refusal) = store_refusal(entry, to) {
        return Err(refusal);
    }
    let now = permission_value(manager, *family, tool);
    if !same(&now, expected) {
        return Err(moved(entry, &now));
    }
    match (to, level_of(to)) {
        (Value::Null, _) => match family {
            PermissionFamily::Tool => manager.clear_user_permission(tool),
            PermissionFamily::Smart => manager.clear_smart_approve_permission(tool),
        }
        .map_err(|error| format!("Biorouter could not save it ({error}); nothing changed."))?,
        (_, Some(level)) => match family {
            PermissionFamily::Tool => manager.update_user_permission(tool, level),
            PermissionFamily::Smart => manager.update_smart_approve_permission(tool, level),
        },
        (_, None) => return Err(format!("{} takes a level.", entry.label)),
    }
    if !same(&permission_value(manager, *family, tool), to) {
        return Err(unmoved(entry));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::registry::registry;
    use crate::settings::standing::PersonApproved;
    use serde_json::json;

    fn config_in(dir: &std::path::Path) -> Config {
        Config::new_with_file_secrets(dir.join("config.yaml"), dir.join("secrets.yaml")).unwrap()
    }

    struct Refuse;
    #[async_trait]
    impl ConfigGate for Refuse {
        async fn refusal(
            &self,
            _config: &Config,
            key: &str,
            _value: &Value,
            standing: Standing,
        ) -> Option<String> {
            (!standing.is_person()).then(|| format!("{key} needs the person"))
        }
    }

    /// The config applier writes, reports the source, refuses a moved value, refuses what its
    /// gate refuses, and keeps the watcher's snapshot current.
    #[tokio::test]
    async fn the_config_applier_writes_once_and_refuses_a_moved_value() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let entry = registry().entry("approvals.max_turns").unwrap();
        let catalog = CatalogEvents::default();
        catalog.sync_settings_snapshot(Default::default());

        let before = config_value(entry, &config);
        assert_eq!(before, json!(0));
        apply_config(
            entry,
            &config,
            &CoreConfigGate,
            Standing::Agent,
            &before,
            &json!(40),
            &catalog,
        )
        .await
        .unwrap();
        assert_eq!(config.get_param::<u64>("BIOROUTER_MAX_TURNS").unwrap(), 40);
        // The snapshot already holds the write, so the watcher stays quiet.
        let mut file = std::collections::BTreeMap::new();
        file.insert("BIOROUTER_MAX_TURNS".to_string(), json!(40));
        assert!(catalog.detect_external_setting_changes(file).is_empty());

        // The card showed 0, but it is 40 now.
        let error = apply_config(
            entry,
            &config,
            &CoreConfigGate,
            Standing::Agent,
            &json!(0),
            &json!(10),
            &catalog,
        )
        .await
        .unwrap_err();
        assert_eq!(error, "It changed while waiting (now 40); nothing changed.");

        // The gate is the door's.
        let refused = apply_config(
            entry,
            &config,
            &Refuse,
            Standing::Agent,
            &json!(40),
            &json!(10),
            &catalog,
        )
        .await
        .unwrap_err();
        assert_eq!(refused, "BIOROUTER_MAX_TURNS needs the person");
        apply_config(
            entry,
            &config,
            &Refuse,
            Standing::PersonApproved(PersonApproved::for_test()),
            &json!(40),
            &json!(10),
            &catalog,
        )
        .await
        .unwrap();
        assert_eq!(config_value(entry, &config), json!(10));
    }

    /// A percent is written as its owner stores it and read back as Settings shows it.
    #[tokio::test]
    async fn a_percent_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let entry = registry()
            .settings
            .iter()
            .find(|entry| {
                matches!(entry.store, Store::Config { .. })
                    && matches!(
                        entry.value_type,
                        Some(crate::settings::registry::ValueType::Percent {
                            stored_as: crate::settings::registry::PercentStorage::Fraction,
                            ..
                        })
                    )
            })
            .expect("a fraction percent in config");
        let Store::Config { key } = &entry.store else {
            unreachable!()
        };
        let before = config_value(entry, &config);
        apply_config(
            entry,
            &config,
            &CoreConfigGate,
            Standing::Agent,
            &before,
            &json!(70),
            &CatalogEvents::default(),
        )
        .await
        .unwrap();
        let raw: f64 = config.get_param(key).unwrap();
        assert!((raw - 0.7).abs() < 1e-9, "{raw}");
        assert!(same(&config_value(entry, &config), &json!(70.0)));
    }

    /// A tool permission is set, read back and forgotten; a moved level is refused.
    #[test]
    fn the_permission_applier_sets_and_forgets_a_level() {
        let dir = tempfile::tempdir().unwrap();
        let manager = PermissionManager::new(dir.path().to_path_buf());
        let entry = registry().entry("approvals.tool_permission").unwrap();
        let tool = "developer__shell";
        apply_permission(entry, &manager, tool, &Value::Null, &json!("never_allow")).unwrap();
        assert_eq!(
            manager.get_user_permission(tool),
            Some(PermissionLevel::NeverAllow)
        );
        assert_eq!(
            apply_permission(
                entry,
                &manager,
                tool,
                &json!("ask_before"),
                &json!("always_allow")
            )
            .unwrap_err(),
            "It changed while waiting (now Never allow); nothing changed."
        );
        apply_permission(entry, &manager, tool, &json!("never_allow"), &Value::Null).unwrap();
        assert_eq!(manager.get_user_permission(tool), None);
    }

    fn config_with(dir: &std::path::Path, yaml: &str) -> Config {
        let path = dir.join("config.yaml");
        std::fs::write(&path, yaml).unwrap();
        Config::new_with_file_secrets(path, dir.join("secrets.yaml")).unwrap()
    }

    fn stored_row(config: &Config, key: &str) -> Option<Value> {
        config
            .get_persisted_param::<Value>("extensions")
            .ok()?
            .get(key)
            .cloned()
    }

    /// A built-in capability nothing has saved yet is found by identity, switched, read back,
    /// and announced once: the watcher's baseline already holds the write.
    #[test]
    fn a_capability_is_switched_by_identity_and_announced_once() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let entry = registry().entry("capabilities.developer").unwrap();
        let catalog = CatalogEvents::default();

        let before = extension_default_value(entry, &config);
        assert_eq!(before, json!(true));
        let row = apply_extension_default(
            entry,
            &config,
            Standing::Agent,
            &before,
            &json!(false),
            &catalog,
        )
        .unwrap()
        .expect("the switch moved, so the call announces a row");
        assert_eq!(row.key, "developer");
        assert!(!row.enabled);
        assert_eq!(extension_default_value(entry, &config), json!(false));
        assert_eq!(
            stored_row(&config, "developer")
                .and_then(|row| row.get("type").cloned())
                .and_then(|kind| kind.as_str().map(str::to_string)),
            Some("builtin".to_string())
        );
        let now = crate::config::extensions::all_extensions_in(&config);
        assert!(
            catalog.detect_external_change(&now).is_empty(),
            "the watcher must not announce the write a second time"
        );

        // A platform capability is found the same way.
        let todo = registry().entry("capabilities.todo").unwrap();
        let before = extension_default_value(todo, &config);
        apply_extension_default(
            todo,
            &config,
            Standing::Agent,
            &before,
            &json!(!before.as_bool().unwrap()),
            &catalog,
        )
        .unwrap();
        assert_eq!(
            extension_default_value(todo, &config),
            json!(!before.as_bool().unwrap())
        );
    }

    /// An extension of the person's own that holds a capability's name is never switched.
    #[test]
    fn an_extension_of_the_persons_own_under_the_name_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_with(
            dir.path(),
            "extensions:\n  developer:\n    enabled: true\n    type: stdio\n    name: developer\n    \
             cmd: my-developer\n    args: []\n    description: mine\n    timeout: 30\n",
        );
        let entry = registry().entry("capabilities.developer").unwrap();
        let before = extension_default_value(entry, &config);
        let refusal = apply_extension_default(
            entry,
            &config,
            Standing::Agent,
            &before,
            &json!(false),
            &CatalogEvents::default(),
        )
        .unwrap_err();
        assert_eq!(
            refusal,
            "An extension of your own uses the name developer, so Developer is not offered; \
             nothing changed."
        );
        let row = stored_row(&config, "developer").unwrap();
        assert_eq!(row.get("type"), Some(&json!("stdio")));
        assert_eq!(row.get("enabled"), Some(&json!(true)));
        assert_eq!(row.get("cmd"), Some(&json!("my-developer")));
    }

    /// A moved switch is refused, and turning the dictionary on needs the person.
    #[test]
    fn a_moved_switch_and_the_dictionary_raise_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let entry = registry().entry("capabilities.memory").unwrap();
        let catalog = CatalogEvents::default();
        let refusal = apply_extension_default(
            entry,
            &config,
            Standing::Agent,
            &json!(false),
            &json!(true),
            &catalog,
        )
        .unwrap_err();
        assert_eq!(
            refusal,
            "It changed while waiting (now on); nothing changed."
        );

        let dictionary = registry().entry("capabilities.dictionary").unwrap();
        let before = extension_default_value(dictionary, &config);
        if before == json!(true) {
            apply_extension_default(
                dictionary,
                &config,
                Standing::Agent,
                &before,
                &json!(false),
                &catalog,
            )
            .unwrap();
        }
        assert_eq!(
            apply_extension_default(
                dictionary,
                &config,
                Standing::Agent,
                &json!(false),
                &json!(true),
                &catalog,
            )
            .unwrap_err(),
            "Turning on Dictionary needs your approval; nothing changed."
        );
        apply_extension_default(
            dictionary,
            &config,
            Standing::PersonApproved(PersonApproved::for_test()),
            &json!(false),
            &json!(true),
            &catalog,
        )
        .unwrap();
        assert_eq!(extension_default_value(dictionary, &config), json!(true));
    }

    /// The core gate refuses the keys a chat never writes, whoever stands behind the write.
    #[tokio::test]
    async fn the_core_gate_keeps_capability_and_destination_keys() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        assert!(CoreConfigGate
            .refusal(&config, "BIOROUTER_PROVIDER", &json!("x"), Standing::Agent)
            .await
            .is_some());
        assert!(CoreConfigGate
            .refusal(&config, "BIOROUTER_MAX_TURNS", &json!(3), Standing::Agent)
            .await
            .is_none());
    }

    /// The daemon's gate runs the configuration routes' chain: the chat's own request is
    /// refused where the route refuses a caller holding only the daemon secret, with the
    /// route's sentence, and the same request approved on a card passes where the person's
    /// own request from the app passes.
    #[tokio::test]
    async fn the_route_gate_answers_as_the_routes_do() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_in(dir.path());
        let person = Standing::PersonApproved(PersonApproved::for_test());
        // A capability key: refused whoever asks (the person sets it on the Models page).
        for standing in [Standing::Agent, person] {
            assert_eq!(
                RouteConfigGate
                    .refusal(&config, "BIOROUTER_PROVIDER", &json!("openai"), standing)
                    .await
                    .as_deref(),
                Some(MODELS_KEY_REFUSAL)
            );
        }
        // The usage limits: the route's sentence for the chat, nothing for the person.
        let limits = json!({ "monthly_dollar_limit": 5 });
        assert_eq!(
            RouteConfigGate
                .refusal(&config, "usage", &limits, Standing::Agent)
                .await
                .as_deref(),
            Some(super::super::write_gate::USAGE_LIMITS_NEED_USER)
        );
        assert_eq!(
            RouteConfigGate
                .refusal(&config, "usage", &limits, person)
                .await,
            None
        );
        // A value of the wrong shape is the route's own refusal, for anyone.
        assert!(RouteConfigGate
            .refusal(&config, "BIOROUTER_MAX_TURNS", &json!("many"), person)
            .await
            .is_some());
        assert_eq!(
            RouteConfigGate
                .refusal(&config, "BIOROUTER_MAX_TURNS", &json!(3), Standing::Agent)
                .await,
            None
        );
        // Removing the master switch is refused at its door, for anyone.
        assert!(RouteConfigGate
            .refusal(
                &config,
                crate::privacy::PRIVACY_TIERS_CONFIG_KEY,
                &Value::Null,
                person
            )
            .await
            .is_some());
    }

    #[test]
    fn numbers_compare_as_numbers() {
        assert!(same(&json!(70), &json!(70.0)));
        assert!(!same(&json!(70), &json!("70")));
        assert!(same(&Value::Null, &Value::Null));
        // At any depth: a limit read back as a float is the limit written as an integer.
        assert!(same(&json!({ "dollars": 5 }), &json!({ "dollars": 5.0 })));
        assert!(!same(&json!({ "dollars": 5 }), &json!({ "tokens": 5 })));
        assert!(!same(
            &json!({ "dollars": 5 }),
            &json!({ "dollars": 5, "tokens": 1 })
        ));
        assert!(same(&json!([1, { "a": 2 }]), &json!([1.0, { "a": 2.0 }])));
    }
}
