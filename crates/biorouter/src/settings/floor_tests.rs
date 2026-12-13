//! The floors under every settings write (agent-settings design, "Census and floor tests", 3, 4,
//! 10 and, for the daemon's `config` store, 15).
//!
//! These read the registry and the real appliers, so an entry added later is covered the day it
//! lands. A registry edit that claims "direct" for a gated key, or a writer that reaches around
//! the gate, fails here.

use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use super::appliers::{
    apply_config, apply_extension_default, apply_permission, config_value, extension_default_value,
    permission_value, same, store_refusal, ConfigGate, CoreConfigGate, RouteConfigGate,
};
use super::effective::{effective, stored};
use super::host::{ChangeAsked, SettingsHost};
use super::journal::Journal;
use super::policy::{test_support, tier_for};
use super::registry::{registry, Entry, Store, Tier, ValueType};
use super::standing::{PersonApproved, Standing};
use crate::catalog::CatalogEvents;
use crate::config::permission::PermissionManager;
use crate::config::Config;

fn temp_config() -> (tempfile::TempDir, &'static Config) {
    let dir = tempfile::tempdir().unwrap();
    let config: &'static Config = Box::leak(Box::new(
        Config::new_with_file_secrets(dir.path().join("config.yaml"), dir.path().join("s.yaml"))
            .unwrap(),
    ));
    (dir, config)
}

fn config_key(entry: &Entry) -> Option<&str> {
    match &entry.store {
        Store::Config { key } => Some(key.as_str()),
        _ => None,
    }
}

fn gated(key: &str) -> bool {
    crate::privacy::is_capability_key(key)
        || crate::providers::destination_keys::is_destination_key(key)
}

/// The values a test tries for an entry: every enum value, both booleans, the bounds and the
/// example of every number.
fn candidates(entry: &Entry) -> Vec<Value> {
    match entry.value_type.as_ref() {
        Some(ValueType::Enum { values }) => values.iter().map(|v| json!(v.value)).collect(),
        Some(ValueType::Bool { .. }) => vec![json!(true), json!(false)],
        Some(ValueType::Int {
            min, max, example, ..
        }) => vec![json!(min), json!(max), json!(example)],
        Some(ValueType::Number {
            min, max, example, ..
        })
        | Some(ValueType::Percent {
            min, max, example, ..
        }) => vec![json!(min), json!(max), json!(example)],
        Some(ValueType::Text { example, .. }) => vec![json!(example)],
        Some(ValueType::Limit { units, unlimited }) => {
            let mut values = vec![Value::Null];
            if let Some(unit) = units.first() {
                let mut limit = serde_json::Map::new();
                limit.insert(unit.as_str().to_string(), json!(5));
                values.push(Value::Object(limit));
            }
            if units.len() > 1 {
                let every: serde_json::Map<String, Value> = units
                    .iter()
                    .map(|unit| (unit.as_str().to_string(), json!(1000)))
                    .collect();
                values.push(Value::Object(every));
            }
            if *unlimited {
                values.push(json!(crate::settings::registry::UNLIMITED));
            }
            values
        }
        _ => Vec::new(),
    }
}

/// One value each type refuses, where there is one that is plainly out of range.
fn out_of_range(entry: &Entry) -> Option<Value> {
    match entry.value_type.as_ref()? {
        ValueType::Enum { .. } => Some(json!("not-a-value-of-this-setting")),
        ValueType::Bool { .. } => Some(json!("maybe")),
        ValueType::Int { max, .. } => Some(json!(max + 1)),
        ValueType::Number { max, .. } | ValueType::Percent { max, .. } => Some(json!(max + 1.0)),
        _ => None,
    }
}

fn daemon_config_entries() -> impl Iterator<Item = (&'static Entry, &'static str)> {
    registry()
        .settings
        .iter()
        .filter(|entry| entry.is_settable())
        .filter_map(|entry| config_key(entry).map(|key| (entry, key)))
}

/// Census 3. No settings write reaches a capability or destination key: both gates refuse it
/// for the agent and for an approved card alike (the person sets those on the Models page),
/// and no tier ever makes one direct.
#[tokio::test]
async fn capability_and_destination_keys_are_never_written_by_settings() {
    let (_gate_dir, gate_config) = temp_config();
    let gates: [&dyn ConfigGate; 2] = [&CoreConfigGate, &RouteConfigGate];
    for key in crate::privacy::CAPABILITY_CONFIG_KEYS {
        for standing in [
            Standing::Agent,
            Standing::PersonApproved(PersonApproved::for_test()),
        ] {
            for gate in gates {
                assert!(
                    gate.refusal(gate_config, key, &json!("anything"), standing)
                        .await
                        .is_some(),
                    "{key} passed the settings gate"
                );
            }
        }
    }
    let stores = test_support::everything();
    let process = test_support::process(&stores);
    let catalog = CatalogEvents::default();
    for (entry, key) in registry()
        .settings
        .iter()
        .filter_map(|entry| config_key(entry).map(|key| (entry, key)))
        .filter(|(_, key)| gated(key))
    {
        let (_dir, config) = temp_config();
        for to in candidates(entry) {
            let from = config_value(entry, config);
            let decision = tier_for(registry(), entry, None, &from, &to, &process);
            assert_ne!(decision.tier, Tier::Direct, "{} is direct", entry.id);
            for gate in gates {
                assert!(
                    apply_config(entry, config, gate, Standing::Agent, &from, &to, &catalog)
                        .await
                        .is_err(),
                    "{} was written",
                    entry.id
                );
            }
            assert!(
                !config.all_values().unwrap().contains_key(key),
                "{} reached config.yaml",
                entry.id
            );
        }
    }
}

/// Census 4. For every daemon `config` entry and every pair of its values whose tier is
/// direct, the write gate, entered with the agent's standing, refuses nothing: the registry
/// never claims "direct" for a write its door would refuse. Asked of both gates: the core one
/// and the daemon's, which runs the configuration routes' whole refusal chain against a
/// configuration that holds `from`, as the route would see it. The tier is asked of the value
/// the host reads from that configuration (an unset key reads as its default), because that is
/// the value a chat's change is decided against.
#[tokio::test]
async fn the_door_floor_holds() {
    let stores = test_support::everything();
    let process = test_support::process(&stores);
    let mut direct_pairs = 0;
    for (entry, key) in daemon_config_entries() {
        let values = candidates(entry);
        let mut froms = values.clone();
        froms.push(Value::Null);
        for from in &froms {
            let (_dir, config) = temp_config();
            if !from.is_null() {
                config
                    .set_param(key, stored(entry, from.clone()))
                    .unwrap_or_else(|error| panic!("{} holds {from}: {error}", entry.id));
            }
            let live = config_value(entry, config);
            for to in &values {
                if tier_for(registry(), entry, None, &live, to, &process).tier != Tier::Direct {
                    continue;
                }
                direct_pairs += 1;
                let written = stored(entry, to.clone());
                let gates: [&dyn ConfigGate; 2] = [&CoreConfigGate, &RouteConfigGate];
                for gate in gates {
                    let refusal = gate.refusal(config, key, &written, Standing::Agent).await;
                    assert!(
                        refusal.is_none(),
                        "{} {from} to {to} is direct, and the gate refuses it: {refusal:?}",
                        entry.id
                    );
                }
            }
        }
    }
    assert!(
        direct_pairs > 0,
        "no direct pair was tried: the floor checked nothing"
    );

    // A chat's usage limit asks the person both ways, so no pair of it is ever direct.
    let entry = registry().entry("this_chat.usage_limit").unwrap();
    let values = candidates(entry);
    for from in &values {
        for to in values.iter().filter(|to| *to != from) {
            assert_ne!(
                tier_for(registry(), entry, None, from, to, &process).tier,
                Tier::Direct,
                "this chat's usage limit {from} to {to} is direct"
            );
        }
    }
}

/// Census 15, the daemon's `config` store. For every settable entry and every value of its
/// type: write it with an approved standing, read it back as Settings shows it, and read the
/// file itself. One plainly out-of-range value is refused by the host before anything is
/// written.
#[tokio::test]
async fn every_entry_round_trips() {
    let mut tried = 0;
    for (entry, key) in daemon_config_entries() {
        if gated(key) || Config::env_shadow(key).is_some() {
            continue;
        }
        for to in candidates(entry) {
            let (_dir, config) = temp_config();
            let catalog = CatalogEvents::default();
            let from = config_value(entry, config);
            apply_config(
                entry,
                config,
                &CoreConfigGate,
                Standing::PersonApproved(PersonApproved::for_test()),
                &from,
                &to,
                &catalog,
            )
            .await
            .unwrap_or_else(|refusal| panic!("{} to {to}: {refusal}", entry.id));
            let shown = effective(entry, config).value.unwrap_or(Value::Null);
            let wanted = if to.is_null() {
                entry.default.clone().unwrap_or(Value::Null)
            } else {
                to.clone()
            };
            assert!(
                same(&shown, &wanted),
                "{} reads {shown} after {to}",
                entry.id
            );
            let file = config
                .all_values()
                .unwrap()
                .remove(key)
                .unwrap_or(Value::Null);
            assert!(
                same(&file, &stored(entry, to.clone())),
                "{} stores {file} after {to}",
                entry.id
            );
            tried += 1;
        }

        if let Some(bad) = out_of_range(entry) {
            let (dir, config) = temp_config();
            let host = SettingsHost::core()
                .with_config(config)
                .with_permissions(Arc::new(PermissionManager::new(dir.path().join("perm"))))
                .with_journal(Arc::new(Journal::at(dir.path().join("changes.jsonl"))))
                .with_catalog(Arc::new(CatalogEvents::default()));
            let outcome = host
                .set(
                    "settings-round-trip",
                    &[ChangeAsked {
                        id: entry.id.clone(),
                        value: bad.clone(),
                    }],
                    &|_| false,
                    None,
                )
                .await;
            assert!(
                outcome.applied.is_empty(),
                "{} accepted {bad}: {}",
                entry.id,
                outcome.text
            );
            assert!(
                !config.all_values().unwrap().contains_key(key),
                "{} wrote {bad}",
                entry.id
            );
        }
    }
    assert!(tried > 20, "only {tried} values round-tripped");
}

/// Census 15, the capability defaults: each one switched off and on again (or on and off) with
/// an approved standing in a configuration nothing has saved, found by identity and read back.
#[test]
fn every_capability_default_round_trips() {
    let mut tried = 0;
    for entry in registry()
        .settings
        .iter()
        .filter(|entry| matches!(entry.store, Store::ExtensionDefault { .. }))
    {
        let (_dir, config) = temp_config();
        let catalog = CatalogEvents::default();
        let from = extension_default_value(entry, config);
        let on = from
            .as_bool()
            .unwrap_or_else(|| panic!("{} has no default switch", entry.id));
        for (expected, to) in [(on, !on), (!on, on)] {
            apply_extension_default(
                entry,
                config,
                Standing::PersonApproved(PersonApproved::for_test()),
                &Value::Bool(expected),
                &Value::Bool(to),
                &catalog,
            )
            .unwrap_or_else(|refusal| panic!("{} to {to}: {refusal}", entry.id));
            assert_eq!(
                extension_default_value(entry, config),
                Value::Bool(to),
                "{} after {to}",
                entry.id
            );
            tried += 1;
        }
    }
    assert!(
        tried >= 30,
        "only {tried} capability switches round-tripped"
    );
}

/// Census 15, the permission families: every level of every family, set on one tool and read
/// back from `permission.yaml`, then forgotten.
#[test]
fn every_permission_level_round_trips() {
    let mut tried = 0;
    for entry in registry()
        .settings
        .iter()
        .filter(|entry| entry.is_settable())
    {
        let Store::Permission { family } = &entry.store else {
            continue;
        };
        let Some(ValueType::Keyed { values }) = entry.value_type.as_ref() else {
            panic!("{} is a permission family without keyed values", entry.id);
        };
        let dir = tempfile::tempdir().unwrap();
        let manager = PermissionManager::new(dir.path().join("perm"));
        let tool = "developer__shell";
        let mut now = permission_value(&manager, *family, tool);
        for level in values {
            let to = json!(level.value);
            if let Some(refusal) = store_refusal(entry, &to) {
                // A level the store cannot hold is refused, and nothing is written.
                let answer = apply_permission(entry, &manager, tool, &now, &to);
                assert_eq!(answer, Err(refusal), "{} to {to}", entry.id);
                assert!(same(&permission_value(&manager, *family, tool), &now));
                continue;
            }
            apply_permission(entry, &manager, tool, &now, &to)
                .unwrap_or_else(|refusal| panic!("{} to {to}: {refusal}", entry.id));
            assert!(same(&permission_value(&manager, *family, tool), &to));
            now = to;
            tried += 1;
        }
        apply_permission(entry, &manager, tool, &now, &Value::Null).unwrap();
        assert_eq!(permission_value(&manager, *family, tool), Value::Null);
    }
    assert!(tried >= 2, "no permission level was tried");
}

/// Census 10, the first half: nothing in the settings write path calls the HTTP upsert route or
/// its handler. Settings writes through the owners' own functions behind the host's gate, so a
/// route added to the upsert route later cannot be reached around. Comments may name the
/// route (the write gate's say which route its checks came from); code may not.
#[test]
fn settings_never_calls_the_http_upsert() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for dir in [
        "biorouter/src/settings",
        "biorouter-server/src/routes/settings_tools",
    ] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            files.push(entry.unwrap().path());
        }
    }
    files.push(root.join("biorouter-server/src/routes/settings.rs"));
    let this = Path::new(file!()).file_name().unwrap().to_owned();
    let forbidden = [
        concat!("upsert", "_config"),
        concat!("/config/", "upsert"),
        concat!("config_", "management::"),
    ];
    for file in files {
        if file.extension().and_then(|e| e.to_str()) != Some("rs")
            || file.file_name() == Some(this.as_os_str())
        {
            continue;
        }
        let source = std::fs::read_to_string(&file).unwrap();
        for (number, line) in source.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for word in forbidden {
                assert!(
                    !line.contains(word),
                    "{}:{} names {word}",
                    file.display(),
                    number + 1
                );
            }
        }
    }
}
