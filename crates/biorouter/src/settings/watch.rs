//! What the config watcher compares for settings (agent-settings design, "Hand edits").
//!
//! The watcher (`catalog::spawn_config_watcher`) already stats `config.yaml` every two seconds
//! for extension changes another process made. It also keeps the registry's `config` settings
//! as the file holds them, and when the file moves under it, announces a [`SettingDelta`] for
//! each setting whose stored value moved: a `biorouter configure` run, a classic CLI `/t`, a
//! hand edit. The settings host updates the same snapshot in the step it writes
//! (`CatalogEvents::write_setting`, which the watcher's read cannot fall inside), so a chat-made
//! change is announced once, by the host.
//!
//! The watcher sees only the file. Every read-back and `get` uses `get_param` with its source,
//! so an environment shadow is reported as the value in force, never the file's.

use crate::catalog::{SettingDelta, SettingsSnapshot};
use crate::config::Config;

use super::registry::{registry, Store};

/// The registry's `config` settings as `config.yaml` holds them now: key to stored value, a
/// key the file does not hold left out. Empty when the file cannot be read, which the next
/// look corrects.
pub fn stored_settings() -> SettingsSnapshot {
    stored_settings_in(Config::global())
}

/// [`stored_settings`] for one configuration.
pub fn stored_settings_in(config: &Config) -> SettingsSnapshot {
    let Ok(values) = config.all_values() else {
        return SettingsSnapshot::new();
    };
    config_keys()
        .filter_map(|key| {
            values
                .get(key)
                .map(|value| (key.to_string(), value.clone()))
        })
        .collect()
}

fn config_keys() -> impl Iterator<Item = &'static str> {
    registry()
        .settings
        .iter()
        .filter_map(|entry| match &entry.store {
            Store::Config { key } => Some(key.as_str()),
            _ => None,
        })
}

/// One daemon-owned delta for every registry setting stored on one of `keys`.
pub fn moved_settings(keys: Vec<String>) -> Vec<SettingDelta> {
    keys.iter()
        .flat_map(|key| {
            registry()
                .settings
                .iter()
                .filter(move |entry| matches!(&entry.store, Store::Config { key: k } if k == key))
                .map(|entry| SettingDelta::daemon(entry.id.clone(), None))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::CatalogEvents;

    fn config(yaml: &str) -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(&path, yaml).unwrap();
        let config = Config::new_with_file_secrets(path, dir.path().join("secrets.yaml")).unwrap();
        (dir, config)
    }

    /// Only the registry's own keys are kept, and only where the file holds them.
    #[test]
    fn the_snapshot_holds_the_registrys_keys_the_file_holds() {
        let (_dir, config) = config("BIOROUTER_MAX_TURNS: 40\nSOMETHING_ELSE: 3\n");
        let snapshot = stored_settings_in(&config);
        assert_eq!(
            snapshot.get("BIOROUTER_MAX_TURNS"),
            Some(&serde_json::json!(40))
        );
        assert!(!snapshot.contains_key("SOMETHING_ELSE"));
        assert!(!snapshot.contains_key("BIOROUTER_MODE"));
    }

    /// A hand edit that moved one key is announced once, by registry id; a write this process
    /// recorded with `sync_setting_value` is not announced again.
    #[test]
    fn a_hand_edit_is_announced_and_an_own_write_is_not() {
        let events = CatalogEvents::default();
        let (_dir, config) = config("BIOROUTER_MAX_TURNS: 40\n");
        // The first look adopts silently.
        assert!(events
            .detect_external_setting_changes(stored_settings_in(&config))
            .is_empty());

        config.set_param("BIOROUTER_MAX_TURNS", 12).unwrap();
        let moved = events.detect_external_setting_changes(stored_settings_in(&config));
        assert_eq!(moved, vec!["BIOROUTER_MAX_TURNS".to_string()]);
        let deltas = moved_settings(moved);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].id, "approvals.max_turns");
        assert!(deltas[0].value.is_none());

        // This process writes and records it: the watcher finds nothing.
        config.set_param("BIOROUTER_MAX_TURNS", 20).unwrap();
        events.sync_setting_value("BIOROUTER_MAX_TURNS", Some(serde_json::json!(20)));
        assert!(events
            .detect_external_setting_changes(stored_settings_in(&config))
            .is_empty());

        // A removed key moved too.
        config.delete("BIOROUTER_MAX_TURNS").unwrap();
        assert_eq!(
            events.detect_external_setting_changes(stored_settings_in(&config)),
            vec!["BIOROUTER_MAX_TURNS".to_string()]
        );
    }
}
