//! The value a setting holds now, and where it came from.
//!
//! Read only. A `config` setting is read the way its owner reads it ([`Config::get_param`]),
//! and [`Config::env_shadow`] names what won when it was not `config.yaml`. A capability
//! default is read from `config.yaml`'s `extensions` map. Stores this process does not hold
//! (a window's preferences, main's files, the records other services own, a chat's state)
//! say so rather than guess; the write path adds their readers.

use serde_json::Value;

use super::registry::{Entry, PercentStorage, Store, ValueType};
use crate::agents::person_tools::PERSON_ONLY;
use crate::config::{Config, EnvShadow};

/// Where a reported value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// `config.yaml`.
    Config,
    /// The environment the process started with; a write to the file would not reach it.
    Environment,
    /// A provider profile's scoped value.
    ProviderProfile,
    /// A task-local override.
    TaskOverride,
    /// Nothing is stored, so the default applies.
    Default,
    /// The store lives outside this process (a window, the desktop, another service, a
    /// chat). The write path reads it there.
    NotReadHere,
    /// A pointer or a person act: there is no value.
    NoValue,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Config => "config",
            Source::Environment => "environment",
            Source::ProviderProfile => "provider profile",
            Source::TaskOverride => "task override",
            Source::Default => "default",
            Source::NotReadHere => "not read here",
            Source::NoValue => "no value",
        }
    }

    /// The value in force does not come from `config.yaml`, so writing the file would
    /// change nothing.
    pub fn is_shadow(self) -> bool {
        matches!(
            self,
            Source::Environment | Source::ProviderProfile | Source::TaskOverride
        )
    }
}

impl From<EnvShadow> for Source {
    fn from(shadow: EnvShadow) -> Self {
        match shadow {
            EnvShadow::ProviderProfile => Source::ProviderProfile,
            EnvShadow::TaskOverride => Source::TaskOverride,
            EnvShadow::Environment => Source::Environment,
        }
    }
}

/// A setting's value as Settings shows it (a percent as 80, not 0.8), and its source.
#[derive(Debug, Clone, PartialEq)]
pub struct Effective {
    pub value: Option<Value>,
    pub source: Source,
}

impl Effective {
    fn of(value: Option<Value>, source: Source) -> Self {
        Self { value, source }
    }
}

/// Read one entry's value from `config`.
pub fn effective(entry: &Entry, config: &Config) -> Effective {
    match &entry.store {
        Store::Config { key } => {
            let source = Config::env_shadow(key).map(Source::from);
            match config.get_param::<Value>(key) {
                Ok(raw) => Effective::of(Some(shown(entry, raw)), source.unwrap_or(Source::Config)),
                Err(_) => Effective::of(entry.default.clone(), Source::Default),
            }
        }
        Store::ExtensionDefault { key } => {
            let row = config
                .get_persisted_param::<Value>("extensions")
                .ok()
                .and_then(|map| map.get(key).cloned());
            // Model setup gives its key up to an extension of the person's own, whose switch
            // this row is not: the capability is not offered there, so no chat starts with it.
            if row.as_ref().is_some_and(|row| is_persons_own(key, row)) {
                return Effective::of(Some(Value::Bool(false)), Source::Config);
            }
            let stored = row.and_then(|row| row.get("enabled")?.as_bool());
            match stored {
                Some(enabled) => Effective::of(Some(Value::Bool(enabled)), Source::Config),
                None => Effective::of(entry.default.clone(), Source::Default),
            }
        }
        Store::Env { key } => match std::env::var(key) {
            Ok(raw) => Effective::of(Some(Value::String(raw)), Source::Environment),
            Err(_) => Effective::of(None, Source::Default),
        },
        Store::Pointer { .. } | Store::Action => Effective::of(None, Source::NoValue),
        Store::Permission { .. }
        | Store::Record { .. }
        | Store::Chat { .. }
        | Store::AppWindow { .. }
        | Store::Main { .. } => Effective::of(None, Source::NotReadHere),
    }
}

/// Whether the stored extension `row` under a person capability's `key` is an extension of the
/// person's own (`inject_platform_extensions` in `config/extensions.rs` leaves the key to it).
fn is_persons_own(key: &str, row: &Value) -> bool {
    PERSON_ONLY
        .iter()
        .any(|capability| capability.extension_key() == key)
        && row.get("type").and_then(Value::as_str) != Some("platform")
}

/// A stored value as the person sees it: a fraction percent times 100, rounded to a tenth.
pub fn shown(entry: &Entry, raw: Value) -> Value {
    match (&entry.value_type, raw.as_f64()) {
        (
            Some(ValueType::Percent {
                stored_as: PercentStorage::Fraction,
                ..
            }),
            Some(fraction),
        ) => {
            let percent = (fraction * 1000.0).round() / 10.0;
            if percent.fract() == 0.0 {
                Value::from(percent as i64)
            } else {
                Value::from(percent)
            }
        }
        _ => raw,
    }
}

/// The inverse of [`shown`]: what the owner stores for a value as Settings shows it.
pub fn stored(entry: &Entry, value: Value) -> Value {
    match (&entry.value_type, value.as_f64()) {
        (
            Some(ValueType::Percent {
                stored_as: PercentStorage::Fraction,
                ..
            }),
            Some(percent),
        ) => Value::from(percent / 100.0),
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::registry::registry;

    /// A capability default is read from its own entry. Under Model setup's key, an extension of
    /// the person's own is not its switch: the capability is off there, whatever theirs says.
    #[test]
    fn a_capability_default_is_never_read_from_a_persons_own_extension() {
        let read = |id: &str, yaml: &str| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.yaml");
            std::fs::write(&path, yaml).unwrap();
            let config =
                Config::new_with_file_secrets(path, dir.path().join("secrets.yaml")).unwrap();
            effective(registry().entry(id).unwrap(), &config)
        };
        let is = |value: bool, source| Effective::of(Some(Value::Bool(value)), source);

        let id = "capabilities.models";
        assert_eq!(read(id, "extensions: {}\n"), is(true, Source::Default));
        for enabled in [true, false] {
            let row = |kind: &str| {
                format!(
                    "extensions:\n  models:\n    enabled: {enabled}\n    type: {kind}\n    \
                     name: models\n"
                )
            };
            assert_eq!(read(id, &row("platform")), is(enabled, Source::Config));
            assert_eq!(read(id, &row("stdio")), is(false, Source::Config));
        }
        // Every other capability's key is reserved, so its row is its switch whatever it is.
        assert_eq!(
            read(
                "capabilities.developer",
                "extensions:\n  developer:\n    enabled: true\n    type: stdio\n"
            ),
            is(true, Source::Config)
        );
    }
}
