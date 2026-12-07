//! The settings that were read only from the environment until S6, and the one rule their
//! move into `config.yaml` adds to the configuration routes.
//!
//! Each of these keys is still read from its environment variable first, exactly as before,
//! and from `config.yaml` only when the variable is unset. Before the move, a write to
//! `config.yaml` changed nothing about them, so neither `POST /config/upsert` nor
//! `POST /config/remove` could loosen one. [`loosening_needs_person`] keeps it that way: a
//! write or removal that would loosen one (switch the sandbox off, allow project hooks, raise
//! a cost cap) needs proof the person made it, while tightening one stays open to every
//! caller. The tier is the registry's own (`Entry::static_tier`), so the rule cannot drift
//! from what a chat's card asks. The `hooks` section's own `allow_project_hooks` switch is a
//! second way to allow project hooks, so allowing them through it asks too.

use serde_json::Value;

use super::effective::unset_value;
use super::registry::{registry, Entry, Tier};
use crate::config::Config;
use crate::hooks::{
    project_hooks_when_unset, user_allows_project_hooks, HooksConfig, PROJECT_HOOKS_KEY,
};

/// The configuration keys S6 moved out of the environment.
pub const KEYS: &[&str] = &[
    "BIOROUTER_SHELL_SANDBOX",
    "BIOROUTER_SHELL_SANDBOX_BACKEND",
    "BIOROUTER_SHELL_SANDBOX_NETWORK",
    "BIOROUTER_CHECKPOINTS",
    "BIOROUTER_ALLOW_PROJECT_HOOKS",
    "BIOROUTER_SUBAGENT_MAX_TURNS",
    "BIOROUTER_SUBAGENT_MAX_CONCURRENT",
    "BIOROUTER_SUBAGENT_MAX_INFLIGHT",
    "BIOROUTER_WORKSPACE_MAX_VISIBLE_CHILD_TABS",
    "BIOROUTER_WORKSPACE_MAX_INJECTED_TURNS",
    "BIOROUTER_SCHEDULER_PAUSE_ON_ACTIVE",
    "BIOROUTER_CONFIRMATION_TIMEOUT_SECS",
    "BIOROUTER_TOOL_MAX_CONCURRENT",
    "BIOROUTER_TOOL_RESPONSE_STREAMING",
    "BIOROUTER_TOOL_WRITE_ORDERING",
    "BIOROUTER_TOOL_CALL_BATCHING",
    "BIOROUTER_PERSIST_UNDO",
    "BIOROUTER_TODO_MAX_ITEMS",
    "BIOROUTER_TODO_MAX_CHARS",
    "BIOROUTER_CHECKPOINT_IGNORE",
    "BIOROUTER_CHECKPOINT_MAX_FILE_MB",
    "BIOROUTER_CHECKPOINT_MAX_TREE_MB",
    "BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS",
    "BIOROUTER_LOOP_MAX_RUNS",
    "BIOROUTER_HTTP_TIMEOUT_SECS",
    "BIOROUTER_HTTP_CONNECT_TIMEOUT_SECS",
    "BIOROUTER_HTTP_READ_TIMEOUT_SECS",
];

/// The registry entry for `key` when it is one of [`KEYS`]. Matched without regard to case,
/// so a differently spelled key is never waved through.
fn moved_entry(key: &str) -> Option<&'static Entry> {
    let key = KEYS
        .iter()
        .find(|moved| moved.eq_ignore_ascii_case(key.trim()))?;
    registry()
        .settings
        .iter()
        .find(|entry| entry.store.config_key() == Some(*key))
}

/// Whether writing `to` for `key` into `config.yaml` (or removing it, when `to` is `None`)
/// would loosen one of the settings S6 moved out of the environment, so the change needs
/// proof the person made it.
///
/// The move is judged from what `config.yaml` holds now, or what applies when it holds
/// nothing, to what it would hold after. A value the setting's type does not take, on either
/// side, counts as loosening: the readers treat an unknown value as their default or as off,
/// and nobody can say which way that moves.
pub fn loosening_needs_person(config: &Config, key: &str, to: Option<&Value>) -> bool {
    if key.trim().eq_ignore_ascii_case(HOOKS_SECTION) {
        return hooks_section_allows_project_hooks(config, to);
    }
    let Some(entry) = moved_entry(key) else {
        return false;
    };
    let Some(stored_key) = entry.store.config_key() else {
        return false;
    };
    let from = match config.get_persisted_param::<Value>(stored_key) {
        Ok(stored) => as_setting(entry, &stored),
        Err(_) => unset_value(entry, config),
    };
    let to = match to {
        Some(value) => as_setting(entry, value),
        None => unset_value(entry, config),
    };
    match (from, to) {
        // Writing back the value already in force moves nothing, whatever the rule.
        (Some(from), Some(to)) if from == to => false,
        (Some(from), Some(to)) => entry.static_tier(&from, &to) != Tier::Direct,
        _ => true,
    }
}

/// The `hooks` section of `config.yaml`. Its own `allow_project_hooks` switch decides project
/// hooks whenever [`PROJECT_HOOKS_KEY`] is stored nowhere, so it is a second way to the same
/// setting.
const HOOKS_SECTION: &str = "hooks";

/// Whether writing `to` as the `hooks` section (or removing it, when `to` is `None`) would
/// let project hooks run where they do not now. Asked through the reader's own rule
/// (`hooks::user_allows_project_hooks`), so the section counts only when it decides.
///
/// The written value is read the way the hooks loader will read it back from `config.yaml`
/// (`Config::from_stored_value`), which also takes the section written as text that parses
/// to a mapping, such as `"{\"allow_project_hooks\": true}"`.
fn hooks_section_allows_project_hooks(config: &Config, to: Option<&Value>) -> bool {
    let allowed = |section: bool| {
        let global = HooksConfig {
            allow_project_hooks: section,
            ..HooksConfig::default()
        };
        user_allows_project_hooks(&global, std::env::var(PROJECT_HOOKS_KEY), || {
            config.get_persisted_param::<Value>(PROJECT_HOOKS_KEY).ok()
        })
    };
    let after = to
        .and_then(|value| serde_yaml::to_value(value).ok())
        .and_then(|stored| Config::from_stored_value::<HooksConfig>(&stored).ok())
        .is_some_and(|hooks| hooks.allow_project_hooks);
    !allowed(project_hooks_when_unset(config)) && allowed(after)
}

/// A stored or written value as the setting's type takes it, or `None` when the type does
/// not take it.
///
/// Text counts as a switch or a number only in the exact form every reader parses the same
/// way: `true`, `false`, or a whole number as it is normally written (`8`, never ` 8`, `8 `,
/// `+8` or `08`). The readers parse the raw text, several without trimming it, and fall back
/// to their default when they cannot, so any other form is kept as text, which a switch or a
/// number does not take, and counts as loosening.
fn as_setting(entry: &Entry, value: &Value) -> Option<Value> {
    let value = match value {
        Value::String(text) => match text.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => match text.parse::<i64>() {
                Ok(number) if number.to_string() == *text => Value::from(number),
                _ => value.clone(),
            },
        },
        other => other.clone(),
    };
    entry.value_type.as_ref()?.accepts(&value).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::registry::Store;
    use serde_json::json;

    fn config_with(yaml: &str) -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(&path, yaml).unwrap();
        let config = Config::new_with_file_secrets(path, dir.path().join("secrets.yaml")).unwrap();
        (dir, config)
    }

    /// Every moved key is a registered `config` setting, and every registered setting that is
    /// still read from the environment alone is not in the list.
    #[test]
    fn every_moved_key_is_a_registered_config_setting() {
        for key in KEYS {
            let entry = moved_entry(key).unwrap_or_else(|| panic!("{key} is not registered"));
            assert!(
                matches!(entry.store, Store::Config { .. }),
                "{key} is not a config setting"
            );
        }
        for entry in &registry().settings {
            if let Store::Env { key } = &entry.store {
                assert!(!KEYS.contains(&key.as_str()), "{key} is still env only");
            }
        }
    }

    #[test]
    fn loosening_a_safety_switch_needs_the_person() {
        let (_dir, config) = config_with("BIOROUTER_SHELL_SANDBOX: strict\n");
        let needs =
            |key: &str, to: Option<Value>| loosening_needs_person(&config, key, to.as_ref());
        assert!(needs("BIOROUTER_SHELL_SANDBOX", Some(json!("auto"))));
        assert!(needs("BIOROUTER_SHELL_SANDBOX", Some(json!("off"))));
        // Removing it hands it back to its default, off.
        assert!(needs("BIOROUTER_SHELL_SANDBOX", None));
        // A value the reader would read as off is not waved through.
        assert!(needs("BIOROUTER_SHELL_SANDBOX", Some(json!("banana"))));
        assert!(needs("biorouter_shell_sandbox", Some(json!("off"))));
        // Keeping it is free.
        assert!(!needs("BIOROUTER_SHELL_SANDBOX", Some(json!("strict"))));

        // Set nowhere, the sandbox is off: turning it on is tightening.
        let (_dir, unset) = config_with("{}\n");
        assert!(!loosening_needs_person(
            &unset,
            "BIOROUTER_SHELL_SANDBOX",
            Some(&json!("strict"))
        ));
        assert!(loosening_needs_person(
            &unset,
            "BIOROUTER_SHELL_SANDBOX_NETWORK",
            Some(&json!(true))
        ));
        assert!(loosening_needs_person(
            &unset,
            "BIOROUTER_SHELL_SANDBOX_NETWORK",
            Some(&json!("true"))
        ));
        assert!(!loosening_needs_person(
            &unset,
            "BIOROUTER_SHELL_SANDBOX_NETWORK",
            Some(&json!("false"))
        ));
        assert!(loosening_needs_person(
            &unset,
            "BIOROUTER_ALLOW_PROJECT_HOOKS",
            Some(&json!(true))
        ));
        // Any change of the backend asks.
        assert!(loosening_needs_person(
            &unset,
            "BIOROUTER_SHELL_SANDBOX_BACKEND",
            Some(&json!("landlock"))
        ));
    }

    #[test]
    fn checkpoints_and_project_hooks_follow_their_unset_value() {
        if crate::checkpoint::enabled_when_unset() {
            return;
        }
        let (_dir, on) = config_with("BIOROUTER_CHECKPOINTS: true\n");
        // Switching checkpoints off, or removing the switch, loosens.
        assert!(loosening_needs_person(
            &on,
            "BIOROUTER_CHECKPOINTS",
            Some(&json!(false))
        ));
        assert!(loosening_needs_person(&on, "BIOROUTER_CHECKPOINTS", None));

        // With the `hooks` section allowing project hooks, removing an explicit `false`
        // allows them again.
        let (_dir, hooks) = config_with(
            "BIOROUTER_ALLOW_PROJECT_HOOKS: false\nhooks:\n  allow_project_hooks: true\n",
        );
        assert!(loosening_needs_person(
            &hooks,
            "BIOROUTER_ALLOW_PROJECT_HOOKS",
            None
        ));
        let (_dir, plain) = config_with("BIOROUTER_ALLOW_PROJECT_HOOKS: true\n");
        assert!(!loosening_needs_person(
            &plain,
            "BIOROUTER_ALLOW_PROJECT_HOOKS",
            None
        ));
    }

    #[test]
    fn raising_a_cost_cap_needs_the_person_and_lowering_it_does_not() {
        let (_dir, config) = config_with("BIOROUTER_SUBAGENT_MAX_CONCURRENT: '4'\n");
        let needs = |key: &str, to: Value| loosening_needs_person(&config, key, Some(&to));
        assert!(needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!(16)));
        assert!(needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!("16")));
        assert!(!needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!(2)));
        assert!(!needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!("2")));
        // Out of range or not a number: the reader falls back to its default.
        assert!(needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!(0)));
        assert!(needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!("lots")));
        // Nor is a number the reader cannot parse, though it reads as a lower one: the
        // reader parses ` 2` as no number at all and goes back to its default, 8.
        for unparsed in [" 2", "2 ", "+2", "02", "2.0"] {
            assert!(
                needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!(unparsed)),
                "{unparsed:?}"
            );
        }
        assert!(needs("BIOROUTER_SUBAGENT_MAX_CONCURRENT", json!(2.0)));
        // A switch is read only as `true` or `false` exactly.
        let (_dir, unset) = config_with("{}\n");
        for unparsed in ["TRUE", " false", "false ", "0"] {
            assert!(
                loosening_needs_person(&unset, "BIOROUTER_CHECKPOINTS", Some(&json!(unparsed))),
                "{unparsed:?}"
            );
        }
        // A cap stored in a form its reader cannot parse runs at its default, which the
        // gate does not guess at, so every write to it asks.
        let (_dir, padded) = config_with("BIOROUTER_SUBAGENT_MAX_CONCURRENT: ' 4'\n");
        assert!(loosening_needs_person(
            &padded,
            "BIOROUTER_SUBAGENT_MAX_CONCURRENT",
            Some(&json!(2))
        ));
        // Removing it goes back to the default, 8.
        assert!(loosening_needs_person(
            &config,
            "BIOROUTER_SUBAGENT_MAX_CONCURRENT",
            None
        ));
        // 0 removes the shell timeout's limit.
        assert!(needs("BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS", json!(0)));
        assert!(!needs("BIOROUTER_SHELL_FOREGROUND_TIMEOUT_SECS", json!(60)));
    }

    /// Checkpoints can be emptied without switching them off, so each of those ways asks too.
    #[test]
    fn emptying_checkpoints_another_way_needs_the_person() {
        let (_dir, config) = config_with("{}\n");
        let needs = |key: &str, to: Value| loosening_needs_person(&config, key, Some(&to));
        assert!(needs("BIOROUTER_CHECKPOINT_IGNORE", json!(["**"])));
        // A list the reader would split from text is not waved through either.
        assert!(needs("BIOROUTER_CHECKPOINT_IGNORE", json!("**")));
        assert!(needs("BIOROUTER_CHECKPOINT_MAX_FILE_MB", json!(1)));
        assert!(needs("BIOROUTER_CHECKPOINT_MAX_TREE_MB", json!("1")));
        assert!(!needs("BIOROUTER_CHECKPOINT_MAX_FILE_MB", json!(64)));
        assert!(!needs("BIOROUTER_CHECKPOINT_MAX_TREE_MB", json!(2048)));
    }

    /// Saving the value already in force, or removing a key that holds nothing, moves nothing.
    #[test]
    fn writing_back_what_is_in_force_never_needs_the_person() {
        let (_dir, config) = config_with(
            "BIOROUTER_SHELL_SANDBOX_BACKEND: landlock\nBIOROUTER_CHECKPOINT_IGNORE:\n  - target/**\n",
        );
        let needs =
            |key: &str, to: Option<Value>| loosening_needs_person(&config, key, to.as_ref());
        assert!(!needs(
            "BIOROUTER_SHELL_SANDBOX_BACKEND",
            Some(json!("landlock"))
        ));
        assert!(needs(
            "BIOROUTER_SHELL_SANDBOX_BACKEND",
            Some(json!("bubblewrap"))
        ));
        assert!(!needs(
            "BIOROUTER_CHECKPOINT_IGNORE",
            Some(json!(["target/**"]))
        ));
        assert!(!needs("BIOROUTER_CHECKPOINT_MAX_FILE_MB", None));
        assert!(!needs("BIOROUTER_ALLOW_PROJECT_HOOKS", None));
    }

    /// The `hooks` section's own switch is a second way to allow project hooks.
    #[test]
    fn allowing_project_hooks_through_the_hooks_section_needs_the_person() {
        if std::env::var_os(PROJECT_HOOKS_KEY).is_some() {
            return;
        }
        let on = json!({ "allow_project_hooks": true });
        let off = json!({ "allow_project_hooks": false });
        let (_dir, unset) = config_with("{}\n");
        assert!(loosening_needs_person(&unset, "hooks", Some(&on)));
        assert!(loosening_needs_person(&unset, "HOOKS", Some(&on)));
        assert!(!loosening_needs_person(&unset, "hooks", Some(&off)));
        assert!(!loosening_needs_person(&unset, "hooks", None));

        // Already allowed by the section: writing it again, or removing it, loosens nothing.
        let (_dir, allowed) = config_with("hooks:\n  allow_project_hooks: true\n");
        assert!(!loosening_needs_person(&allowed, "hooks", Some(&on)));
        assert!(!loosening_needs_person(&allowed, "hooks", None));

        // With the top-level switch stored, the section decides nothing.
        let (_dir, pinned) = config_with("BIOROUTER_ALLOW_PROJECT_HOOKS: false\n");
        assert!(!loosening_needs_person(&pinned, "hooks", Some(&on)));
    }

    /// The written `hooks` section is judged as the hooks loader reads it back from the file,
    /// so a section written as text that parses to a mapping is not waved through. Each value
    /// is written to a real `config.yaml` and read back by the reader itself.
    #[test]
    fn the_hooks_section_is_judged_as_its_reader_reads_it() {
        if std::env::var_os(PROJECT_HOOKS_KEY).is_some() || std::env::var_os("HOOKS").is_some() {
            return;
        }
        for value in [
            json!({ "allow_project_hooks": true }),
            json!({ "allow_project_hooks": false }),
            json!("{\"allow_project_hooks\": true}"),
            json!(" {\"allow_project_hooks\": true} "),
            json!("{\"allow_project_hooks\": false}"),
            json!({ "allow_project_hooks": "true" }),
            json!("allow_project_hooks: true"),
            json!(true),
            json!(5),
            json!([{ "allow_project_hooks": true }]),
        ] {
            let (_dir, config) = config_with("{}\n");
            let judged = loosening_needs_person(&config, "hooks", Some(&value));
            config.set_param("hooks", &value).unwrap();
            assert_eq!(
                judged,
                project_hooks_when_unset(&config),
                "the gate and the reader disagree on {value}"
            );
        }
        // The case that reached the file unjudged: the reader allows project hooks.
        let (_dir, config) = config_with("{}\n");
        let text = json!("{\"allow_project_hooks\": true}");
        assert!(loosening_needs_person(&config, "hooks", Some(&text)));
    }

    #[test]
    fn a_free_setting_or_another_key_never_needs_the_person() {
        let (_dir, config) = config_with("{}\n");
        let needs = |key: &str, to: Value| loosening_needs_person(&config, key, Some(&to));
        assert!(!needs("BIOROUTER_TODO_MAX_ITEMS", json!(5000)));
        assert!(!needs("BIOROUTER_TOOL_WRITE_ORDERING", json!(false)));
        assert!(!needs("BIOROUTER_SCHEDULER_PAUSE_ON_ACTIVE", json!(false)));
        // Not one of the moved keys: its own gates decide.
        assert!(!needs("BIOROUTER_MAX_TURNS", json!(0)));
        assert!(!needs("SOMETHING_ELSE", json!("off")));
    }
}
