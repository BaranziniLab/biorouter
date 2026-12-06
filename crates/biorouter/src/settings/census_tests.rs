//! Censuses 1, 2, 3, 6, 7 and 8: the registry is complete, it covers every key the code
//! reads, it never offers a capability or destination key, sensitive entries are never
//! plainly direct, no entry names a secret, and no built-in skill names a registry id.
//! Census 5 is `golden_tiers.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use super::registry::{registry, Area, Class, Rule, Store, Tier, ValueType};
use super::unregistered::{unregistered_reason, UNREGISTERED_CONFIG_KEYS};

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crate sits in crates/")
        .to_path_buf()
}

#[test]
fn registry_parses_and_every_entry_is_complete() {
    let registry = registry();
    let problems = registry.problems();
    assert!(
        problems.is_empty(),
        "settings/registry.json has {} problem(s):\n{}",
        problems.len(),
        problems.join("\n")
    );
    // Every area the map names is populated, the hidden one included.
    for area in [
        Area::Appearance,
        Area::Layout,
        Area::Display,
        Area::General,
        Area::Approvals,
        Area::Safety,
        Area::Capabilities,
        Area::Contexts,
        Area::AppSdk,
        Area::Dictation,
        Area::Dictionary,
        Area::Usage,
        Area::Privacy,
        Area::ThisChat,
        Area::Terminal,
        Area::Advanced,
        Area::Elsewhere,
    ] {
        assert!(
            registry.area_info(area).is_some(),
            "area {} is not in the area list",
            area.as_str()
        );
    }
    assert_eq!(registry.areas.len(), 17, "sixteen areas and the hidden one");
}

/// The registry's JSON round-trips through the typed structs with nothing lost, so a field
/// the structs do not know cannot hide in it.
#[test]
fn the_registry_round_trips_through_its_types() {
    let source: Value = serde_json::from_str(super::registry::REGISTRY_JSON).expect("json");
    let typed = serde_json::to_value(registry()).expect("serialize");
    let mut differing: Vec<String> = ["version", "areas", "groups", "sections"]
        .into_iter()
        .filter(|key| source[key] != typed[key])
        .map(str::to_string)
        .collect();
    let empty = Vec::new();
    let source_settings = source["settings"].as_array().unwrap_or(&empty);
    let typed_settings = typed["settings"].as_array().unwrap_or(&empty);
    if source_settings.len() != typed_settings.len() {
        differing.push("the number of settings".into());
    }
    for (written, read) in source_settings.iter().zip(typed_settings) {
        if written != read {
            differing.push(format!(
                "{}:\n  written {written}\n  read    {read}",
                written["id"]
            ));
        }
    }
    assert!(
        differing.is_empty(),
        "registry.json holds something its types drop:\n{}",
        differing.join("\n")
    );
}

/// The nine Contexts switches are exactly the shipped contexts, under the key the switch
/// writes.
#[test]
fn the_contexts_entries_are_the_shipped_contexts() {
    let registry = registry();
    let registered: BTreeSet<&str> = registry
        .entries_in(Area::Contexts)
        .filter_map(|entry| match &entry.store {
            Store::Config { key } if key.starts_with("context_") => Some(key.as_str()),
            _ => None,
        })
        .collect();
    let shipped: BTreeSet<String> = crate::agents::skills_extension::context_ids()
        .map(crate::agents::skills_extension::context_config_key)
        .collect();
    let shipped: BTreeSet<&str> = shipped.iter().map(String::as_str).collect();
    assert_eq!(registered, shipped);
}

/// The two dictionary settings and the two dictation history switches are registered by
/// their stored field names.
#[test]
fn the_dictation_records_fields_are_registered() {
    let registry = registry();
    let registered = |record: &str| -> BTreeSet<String> {
        registry
            .settings
            .iter()
            .filter_map(|entry| match &entry.store {
                Store::Record {
                    record: name,
                    field,
                    ..
                } if name == record => Some(field.clone()),
                _ => None,
            })
            .collect()
    };
    let fields_of = |value: Value| -> BTreeSet<String> {
        value
            .as_object()
            .expect("a settings struct serializes to an object")
            .keys()
            .cloned()
            .collect()
    };
    let dictionary = fields_of(
        serde_json::to_value(biorouter_dictation::store::schema::StoreSettings::default())
            .expect("serialize"),
    );
    assert_eq!(
        dictionary,
        registered("dictionary"),
        "dictionary.json settings"
    );
    let history = fields_of(
        serde_json::to_value(biorouter_dictation::history::schema::HistorySettings::default())
            .expect("serialize"),
    );
    assert_eq!(
        history,
        registered("dictation_history"),
        "dictation history settings"
    );
}

// ---------------------------------------------------------------------------- census 2

static PARAM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"\b(?:get_param|get_persisted_param|set_param)\s*(?:::\s*<[^"(]*>)?\s*\(\s*"([A-Za-z0-9_\.]+)""#,
    )
    .expect("param pattern")
});
static ENV: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"\benv::var(?:_os)?\s*\(\s*"([A-Za-z0-9_]+)""#).expect("env pattern")
});
static CONST: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"const\s+[A-Z0-9_]+\s*:\s*&(?:'static\s+)?str\s*=\s*"((?:BIOROUTER_|LLAMACPP_|OLLAMA_|SMART_APPROVE_|SECURITY_|PERMISSION_)[A-Z0-9_]+)""#,
    )
    .expect("const pattern")
});
static MACRO: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"config_value!\(\s*([A-Z0-9_]+)").expect("macro pattern"));
/// Environment reads in Biorouter's own namespaces; everything else (HOME, PATH) is the
/// platform's.
static OWN_NAMESPACE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(BIOROUTER_|LLAMACPP_|OLLAMA_|SMART_APPROVE_|SECURITY_|PERMISSION_|CLAUDE_THINKING_|OSV_)")
        .expect("namespace pattern")
});

/// Source with every `#[cfg(test)]` item removed, so test-only keys are not counted.
fn without_test_items(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0;
    while let Some(found) = source
        .get(cursor..)
        .and_then(|rest| rest.find("#[cfg(test)]"))
    {
        let start = cursor + found;
        out.push_str(source.get(cursor..start).unwrap_or_default());
        let mut position = start + "#[cfg(test)]".len();
        // The item ends at its first `;` (a `use` or `mod x;`) or its matching `}`.
        let Some(offset) = source
            .get(position..)
            .and_then(|rest| rest.find(['{', ';']))
        else {
            cursor = source.len();
            break;
        };
        position += offset;
        if bytes[position] == b';' {
            cursor = position + 1;
            continue;
        }
        let mut depth = 0usize;
        while position < bytes.len() {
            match bytes[position] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        position += 1;
                        break;
                    }
                }
                b'"' => {
                    position += 1;
                    while position < bytes.len() && bytes[position] != b'"' {
                        if bytes[position] == b'\\' {
                            position += 1;
                        }
                        position += 1;
                    }
                }
                _ => {}
            }
            position += 1;
        }
        cursor = position.min(source.len());
    }
    if cursor < source.len() {
        out.push_str(source.get(cursor..).unwrap_or_default());
    }
    out
}

fn is_test_file(name: &str) -> bool {
    matches!(name, "tests.rs" | "test_sandbox.rs" | "build.rs")
        || name.ends_with("_tests.rs")
        || name.ends_with("_test.rs")
        || name.starts_with("test_")
        || name.starts_with("tests_")
}

fn walk_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                "target" | "tests" | "benches" | "examples" | "scenario_tests"
            ) {
                continue;
            }
            walk_sources(&path, out);
        } else if name.ends_with(".rs") && !is_test_file(&name) {
            out.push(path);
        }
    }
}

/// Every configuration and Biorouter environment key the workspace's non-test code reads,
/// with the first file that reads it.
fn keys_the_code_reads() -> BTreeMap<String, String> {
    let crates = crates_dir();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates)
        .expect("crates/ is readable")
        .flatten()
    {
        walk_sources(&entry.path().join("src"), &mut files);
    }
    files.sort();
    assert!(files.len() > 100, "the scan found {} files", files.len());
    let mut keys = BTreeMap::new();
    for file in files {
        let Ok(source) = std::fs::read_to_string(&file) else {
            continue;
        };
        let source = without_test_items(&source);
        let shown = file
            .strip_prefix(&crates)
            .unwrap_or(&file)
            .display()
            .to_string();
        let mut found = |key: &str| {
            keys.entry(key.to_string()).or_insert_with(|| shown.clone());
        };
        for capture in PARAM.captures_iter(&source) {
            found(&capture[1]);
        }
        for capture in ENV.captures_iter(&source) {
            if OWN_NAMESPACE.is_match(&capture[1]) {
                found(&capture[1]);
            }
        }
        for capture in CONST.captures_iter(&source) {
            found(&capture[1]);
        }
        for capture in MACRO.captures_iter(&source) {
            found(&capture[1]);
        }
    }
    keys
}

#[test]
fn every_config_key_the_code_reads_is_registered() {
    let registered = registry().config_keys();
    let read = keys_the_code_reads();
    let missing: Vec<String> = read
        .iter()
        .filter(|(key, _)| !registered.contains(key.as_str()) && unregistered_reason(key).is_none())
        .map(|(key, file)| format!("{key} (read in {file})"))
        .collect();
    assert!(
        missing.is_empty(),
        "keys the code reads that are neither in settings/registry.json nor in \
         UNREGISTERED_CONFIG_KEYS with a reason:\n{}",
        missing.join("\n")
    );

    // A key is registered or left out, never both.
    let both: Vec<&str> = registered
        .iter()
        .copied()
        .filter(|key| unregistered_reason(key).is_some())
        .collect();
    assert!(both.is_empty(), "registered and also left out: {both:?}");

    // Every row of the left-out list still names something the code reads.
    let stale: Vec<&str> = UNREGISTERED_CONFIG_KEYS
        .iter()
        .map(|(pattern, _)| *pattern)
        .filter(|pattern| {
            !read.keys().any(|key| match pattern.strip_suffix('*') {
                Some(prefix) => key.starts_with(prefix),
                None => key == pattern,
            })
        })
        .collect();
    assert!(
        stale.is_empty(),
        "UNREGISTERED_CONFIG_KEYS rows nothing reads: {stale:?}"
    );
}

#[test]
fn the_scan_skips_test_items() {
    let source = "fn a() { get_param(\"KEPT\"); }\n#[cfg(test)]\nmod tests { fn b() { get_param(\"DROPPED\"); let s = \"}\"; } }\nfn c() {}";
    let kept = without_test_items(source);
    assert!(kept.contains("KEPT"));
    assert!(!kept.contains("DROPPED"));
    assert!(kept.contains("fn c()"));
    let turbofish = r#"config.get_param::<Vec<SuccessCheck>>("BIOROUTER_DONE_GATE_CHECKS")"#;
    assert_eq!(
        PARAM
            .captures(turbofish)
            .map(|c| c[1].to_string())
            .as_deref(),
        Some("BIOROUTER_DONE_GATE_CHECKS")
    );
}

// ---------------------------------------------------------------------------- census 3

/// Writing a capability or destination key is a person's act at the HTTP door, so no entry
/// the agent could set reads one: such an entry is the person's or refused.
#[test]
fn capability_and_destination_keys_are_never_written_by_settings() {
    let mut offenders = Vec::new();
    for entry in &registry().settings {
        let Some(key) = entry.store.config_key() else {
            continue;
        };
        let capability = crate::privacy::is_capability_key(key);
        let destination = crate::providers::destination_keys::is_destination_key(key);
        if !(capability || destination) {
            continue;
        }
        let tier = entry.static_tier(&Value::Null, &Value::Null);
        if !matches!(tier, Tier::Person | Tier::Refused | Tier::Delegated) {
            offenders.push(format!("{} reads {key} and is {tier:?}", entry.id));
        }
    }
    assert!(offenders.is_empty(), "{offenders:?}");
}

// ---------------------------------------------------------------------------- census 6

/// O-3: built-in capability defaults are direct both ways although some are class P, $ or X.
const DIRECT_BY_OWNER_DECISION: &[&str] = &[
    "capabilities.developer",
    "capabilities.computercontroller",
    "capabilities.browser",
    "capabilities.code_execution",
    "capabilities.extensionmanager",
    "capabilities.agent_drafter",
    "capabilities.workspace",
    "capabilities.crew",
    "capabilities.decisions",
    "capabilities.chatrecall",
];

#[test]
fn p_dollar_x_d_entries_are_never_plainly_direct() {
    let mut offenders = Vec::new();
    for entry in &registry().settings {
        if !entry.class.is_sensitive() {
            continue;
        }
        if entry.rule == Rule::Direct && !DIRECT_BY_OWNER_DECISION.contains(&entry.id.as_str()) {
            offenders.push(format!(
                "{} is class {} with rule direct",
                entry.id,
                entry.class.letter()
            ));
        }
        if entry.class == Class::Destructive && entry.is_settable() {
            offenders.push(format!("{} is destructive and settable", entry.id));
        }
    }
    // The allowlist holds only what it must.
    for id in DIRECT_BY_OWNER_DECISION {
        let entry = registry().entry(id).expect("an O-3 entry exists");
        assert!(
            entry.class.is_sensitive(),
            "{id} no longer needs the O-3 allowlist"
        );
        assert_eq!(entry.area, Area::Capabilities);
    }
    assert!(offenders.is_empty(), "{offenders:?}");
}

// ---------------------------------------------------------------------------- census 7

/// Keyboard keys whose configuration name ends in `_KEY`; not credentials.
const KEYBOARD_KEYS: &[&str] = &["BIOROUTER_CLI_NEWLINE_KEY", "BIOROUTER_CLI_DICTATION_KEY"];

fn names_a_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if KEYBOARD_KEYS.contains(&upper.as_str()) {
        return false;
    }
    // A count of tokens is not a token: `MAX_TOKENS`, `PROTECT_TOKENS`, `BYTES_PER_TOKEN`.
    let upper = upper
        .replace("_TOKENS", "_COUNT")
        .replace("_PER_TOKEN", "_PER_UNIT");
    upper.ends_with("_KEY")
        || upper.ends_with("KEY")
        || upper.contains("_TOKEN")
        || upper.ends_with("TOKEN")
        || upper.contains("SECRET")
        || upper.contains("PASSWORD")
        || upper.contains("API_KEY")
}

#[test]
fn no_descriptor_names_a_secret() {
    let mut offenders = Vec::new();
    for entry in &registry().settings {
        let names: Vec<&str> = match &entry.store {
            Store::Config { key } | Store::Env { key } | Store::ExtensionDefault { key } => {
                vec![key]
            }
            Store::Record { field, key, .. } => {
                let mut names = vec![field.as_str()];
                names.extend(key.as_deref());
                names
            }
            Store::AppWindow { key, field, .. } => {
                let mut names = vec![key.as_str()];
                names.extend(field.as_deref());
                names
            }
            Store::Main { field, .. } => vec![field],
            Store::Chat { field } => vec![field],
            Store::Permission { .. } | Store::Pointer { .. } | Store::Action => vec![],
        };
        if !names.iter().any(|name| names_a_secret(name)) {
            continue;
        }
        // Only a person's entry with no value the model could read may name one.
        let allowed = entry.rule == Rule::Person
            && entry.value_type.is_none()
            && entry.default.is_none()
            && entry.sensitive_value;
        if !allowed {
            offenders.push(entry.id.clone());
        }
    }
    assert!(
        offenders.is_empty(),
        "entries naming a secret: {offenders:?}"
    );
    // The check sees the shapes it exists for.
    assert!(names_a_secret("OPENAI_API_KEY"));
    assert!(names_a_secret("LLAMACPP_HF_TOKEN"));
    assert!(names_a_secret("externalBiorouterd.secret"));
    assert!(!names_a_secret("BIOROUTER_CLI_NEWLINE_KEY"));
    assert!(!names_a_secret("BIOROUTER_AUTO_COMPACT_MAX_TOKENS"));
    assert!(!names_a_secret("BIOROUTER_COMPACT_BYTES_PER_TOKEN"));
    assert!(names_a_secret("GITHUB_TOKEN"));
}

// ---------------------------------------------------------------------------- census 8

#[test]
fn no_registry_id_appears_in_a_builtin_skill() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agents/builtin_skills");
    let mut files = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir)
            .expect("builtin_skills is readable")
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    walk(&root, &mut files);
    assert!(
        !files.is_empty(),
        "no built-in skills found under {}",
        root.display()
    );
    let ids: Vec<&str> = registry().settings.iter().map(|e| e.id.as_str()).collect();
    let mut offenders = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for id in &ids {
            if text.contains(id) {
                offenders.push(format!("{} names {id}", file.display()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "a built-in skill names a registry id; ids are read through settings__read, never \
         copied: {offenders:?}"
    );
}

// ---------------------------------------------------------------------------- shapes

/// A percent is shown as Settings shows it and stored as the owner stores it.
#[test]
fn a_percent_round_trips_between_shown_and_stored() {
    let entry = registry()
        .entry("contexts.auto_compaction")
        .expect("default auto-compaction");
    assert!(matches!(entry.value_type, Some(ValueType::Percent { .. })));
    let stored = super::effective::stored(entry, serde_json::json!(80));
    assert_eq!(stored, serde_json::json!(0.8));
    assert_eq!(
        super::effective::shown(entry, stored),
        serde_json::json!(80)
    );
}
