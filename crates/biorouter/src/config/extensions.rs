use super::base::Config;
use super::extension_renames::{current_key, project_config, project_config_in, rename_of};
use crate::agents::extension::PLATFORM_EXTENSIONS;
use crate::agents::person_tools::PERSON_ONLY;
use crate::agents::ExtensionConfig;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_yaml::Mapping;
use tracing::warn;
use utoipa::ToSchema;

pub const DEFAULT_EXTENSION: &str = "developer";
pub const DEFAULT_EXTENSION_TIMEOUT: u64 = 300;
pub const DEFAULT_EXTENSION_DESCRIPTION: &str = "";
pub const DEFAULT_DISPLAY_NAME: &str = "Developer";
const EXTENSIONS_CONFIG_KEY: &str = "extensions";
/// ⚠ The VALUE is already written into every existing user's config.yaml.
/// Rename the constant freely; renaming the string resets everyone to version 0
/// and re-runs the capability split against a tree that has already been split.
const COMPUTER_USE_MIGRATION_KEY: &str = "computer_use_capabilities_version";
/// v1 split the legacy Computer Controller capability in two. v2 rewrites the
/// stored display name to "Biorouter Copilot": `inject_builtin_extensions`
/// inserts only when the key is ABSENT, so for an upgrading user the old label
/// already sits in config.yaml and no default can reach it. The migration only
/// ever assigns, so re-running it is safe.
const COMPUTER_USE_MIGRATION_VERSION: u32 = 2;

/// The capability's display name is written by the version-gated migration, so a
/// rename that does not also move this version reaches fresh installs only: every
/// existing user keeps the old label in their `config.yaml`, and
/// `inject_builtin_extensions` will not overwrite it because the key is present.
///
/// ⚠ This sits at module scope ON PURPOSE. As a runtime `assert!` inside the test
/// module it enforced nothing (the comparison folds at compile time, and clippy
/// rejects it as a constant assertion), and even as a `const` block it would then
/// compile only under `--tests`. Here it fails an ordinary build.
const _: () = assert!(
    COMPUTER_USE_MIGRATION_VERSION >= 2,
    "the Biorouter Copilot label is written by the version-gated migration, so \
     bumping the label without bumping the version reaches fresh installs only"
);
const WEB_DOCUMENT_TOOLS: &[&str] = &["web_scrape", "xlsx_tool", "docx_tool", "pdf_tool", "cache"];
const RETIRED_BUILTIN_EXTENSIONS: &[&str] = &["tutorial"];

/// ⚠ `PartialEq` is not derive-everything hygiene: `remove_extension_if_matches`
/// already compares the two fields by hand, and `remove_extension`'s
/// post-approval re-validation compares whole entries — an approval is only
/// atomic against a tree that moved under it if "the same entry" has one
/// definition.
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, ToSchema)]
pub struct ExtensionEntry {
    pub enabled: bool,
    #[serde(flatten)]
    pub config: ExtensionConfig,
}

pub fn name_to_key(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

/// Only built-in identities may use the figure server's historical names. An installed
/// stdio or HTTP extension with a similar name keeps its own identity and permissions.
pub fn builtin_name(name: &str) -> &str {
    if name.eq_ignore_ascii_case("a2ui") {
        return "a2ui";
    }
    if name.len() >= "autovisualiser".len() || name.contains([' ', '-', '_']) {
        let compact = name.replace([' ', '-', '_'], "").to_ascii_lowercase();
        if biorouter_mcp::canonical_builtin_name(&compact) == "a2ui" {
            return "a2ui";
        }
    }
    name
}

pub(crate) const LEGACY_FIGURE_TOOLS: &[&str] =
    &["render_figure", "render_dashboard", "describe_figure"];

const A2UI_DESCRIPTION: &str = "Show interactive answers, scientific charts, and figures in chat.";

pub(crate) fn project_builtin(config: &mut ExtensionConfig) {
    let ExtensionConfig::Builtin {
        name,
        display_name,
        description,
        ..
    } = config
    else {
        return;
    };
    if builtin_name(name) != "a2ui" {
        return;
    }
    *name = "a2ui".to_owned();
    *display_name = Some("A2UI".to_owned());
    const PREVIOUS_DESCRIPTION: &str = "Interactive charts, diagrams, networks, maps and scientific plots, shown in the side panel.";
    if description.is_empty() || description == PREVIOUS_DESCRIPTION {
        *description = A2UI_DESCRIPTION.to_owned();
    }
}

/// Project before filling defaults, including for environment overrides and read-only
/// profiles. The next successful extension write persists the projected key and metadata.
/// Two copies must never turn a disabled switch on or widen a tool list.
fn project_a2ui(entries: &mut IndexMap<String, ExtensionEntry>) {
    let is_own = |entry: &ExtensionEntry| is_own_capability(entry, "a2ui");
    let keys = entries
        .iter()
        .filter(|(_, e)| is_own(e))
        .map(|(key, _)| key.clone())
        .collect::<Vec<_>>();
    if keys.is_empty() {
        return;
    }
    if entries
        .iter()
        .any(|(key, e)| !is_own(e) && (key == "a2ui" || e.config.key() == "a2ui"))
    {
        for key in keys {
            entries[&key].enabled = false;
        }
        return;
    }
    if keys.len() == 1 && keys[0] == "a2ui" {
        project_builtin(&mut entries["a2ui"].config);
        return;
    }
    let mut selected = entries.shift_remove("a2ui").unwrap_or_else(|| {
        entries
            .shift_remove(&keys[0])
            .expect("an A2UI builtin is present")
    });
    project_builtin(&mut selected.config);
    for key in keys {
        let Some(other) = entries.shift_remove(&key) else {
            continue;
        };
        selected.enabled &= other.enabled;
        if let (
            ExtensionConfig::Builtin {
                available_tools: tools,
                ..
            },
            ExtensionConfig::Builtin {
                available_tools: other_tools,
                ..
            },
        ) = (&mut selected.config, other.config)
        {
            if tools.is_empty() {
                *tools = other_tools;
            } else if !other_tools.is_empty() {
                tools.retain(|tool| other_tools.contains(tool));
                if tools.is_empty() {
                    // An empty list means unrestricted. No common tool must stay unavailable.
                    selected.enabled = false;
                    tools.push("__no_common_tools__".to_string());
                }
            }
        }
    }
    entries.insert("a2ui".to_owned(), selected);
}

fn parsed_extensions_map(raw: Mapping) -> IndexMap<String, ExtensionEntry> {
    let mut extensions_map = IndexMap::with_capacity(raw.len());
    for (k, v) in raw {
        match (k, serde_yaml::from_value::<ExtensionEntry>(v)) {
            (serde_yaml::Value::String(_), Ok(entry)) if is_retired_builtin_extension(&entry) => {}
            (serde_yaml::Value::String(key), Ok(entry)) => {
                extensions_map.insert(key, entry);
            }
            // Not the entry, whose `envs` can hold a credential, nor the error, which can quote it.
            (k, _) => {
                warn!(key = ?k, "Skipping malformed extension config entry");
            }
        }
    }
    extensions_map
}

fn get_extensions_map() -> IndexMap<String, ExtensionEntry> {
    configured_extensions_map(true)
}

fn configured_extensions_map(project_renames: bool) -> IndexMap<String, ExtensionEntry> {
    configured_extensions_map_in(Config::global(), project_renames)
}

/// [`configured_extensions_map`] read from `config`, so a test can ask a configuration that
/// nothing has read yet.
fn configured_extensions_map_in(
    config: &Config,
    project_renames: bool,
) -> IndexMap<String, ExtensionEntry> {
    let raw: Mapping = if project_renames {
        config.get_param(EXTENSIONS_CONFIG_KEY)
    } else {
        config.get_persisted_param(EXTENSIONS_CONFIG_KEY)
    }
    .unwrap_or_else(|err| {
        warn!(
            "Failed to load {}: {}. Falling back to empty object.",
            EXTENSIONS_CONFIG_KEY,
            err.for_log()
        );
        Default::default()
    });

    persist_computer_use_migration(config);
    extensions_map_of(raw, project_renames)
}

/// The map a stored `extensions` mapping reads as, for every read and every write.
///
/// Model setup and Settings give way to a row this build cannot read (hand-written, or a newer
/// Biorouter's) that holds their key, as they give way to one it can
/// ([`inject_platform_extensions`]): the row is the person's, a write carries it over as it
/// stands, and their own entry in its place would make every extension write fail
/// ([`try_save_extensions_map_in`]).
fn extensions_map_of(raw: Mapping, project_renames: bool) -> IndexMap<String, ExtensionEntry> {
    let unreadable: Vec<&'static str> = PERSON_ONLY
        .iter()
        .map(|capability| capability.extension_key())
        .filter(|key| {
            raw.get(*key)
                .is_some_and(|row| serde_yaml::from_value::<ExtensionEntry>(row.clone()).is_err())
        })
        .collect();
    let unknown_a2ui = raw.iter().any(|(key, row)| {
        key.as_str().is_some_and(|key| builtin_name(key) == "a2ui")
            && serde_yaml::from_value::<ExtensionEntry>(row.clone()).is_err()
    });
    let mut extensions = projected_extensions_map(parsed_extensions_map(raw), project_renames);
    if unknown_a2ui {
        if let Some(entry) = extensions
            .get_mut("a2ui")
            .filter(|entry| is_own_capability(entry, "a2ui"))
        {
            entry.enabled = false;
        }
    }
    for key in unreadable {
        if extensions
            .get(key)
            .is_some_and(|entry| platform_entry_matches_key(entry, key))
        {
            extensions.shift_remove(key);
            log_key_left_to_the_person(key);
        }
    }
    extensions
}

/// Split the stored Copilot entry once, in the file, where an older process reads it.
///
/// It never answers the read that runs it. That read resolved its map from the override or the
/// environment first, as every read does, and [`projected_extensions_map`] applies the same
/// idempotent split to it. Answering the file's map here made the first read of a fresh
/// configuration drop an `EXTENSIONS` override or environment variable, so an extension the
/// person configured there did not exist for that one read: a door asking whether `settings`
/// or `models` is the person's own was told it was not.
fn persist_computer_use_migration(config: &Config) {
    let migrated = config
        .get_param::<u32>(COMPUTER_USE_MIGRATION_KEY)
        .unwrap_or_default();
    if migrated >= COMPUTER_USE_MIGRATION_VERSION {
        return;
    }
    if let Err(error) = config.update_param::<IndexMap<String, ExtensionEntry>, _, _>(
        EXTENSIONS_CONFIG_KEY,
        migrate_computer_use_capabilities,
    ) {
        warn!(error = %error.for_log(), "Could not persist Biorouter Copilot capability migration");
        return;
    }
    if let Err(error) = config.set_param(COMPUTER_USE_MIGRATION_KEY, COMPUTER_USE_MIGRATION_VERSION)
    {
        warn!(error = %error.for_log(), "Could not record Biorouter Copilot capability migration");
    }
}

fn projected_extensions_map(
    mut extensions_map: IndexMap<String, ExtensionEntry>,
    project_renames: bool,
) -> IndexMap<String, ExtensionEntry> {
    // Also project the idempotent split on reads, including a concurrent pre-migration snapshot.
    migrate_computer_use_capabilities(&mut extensions_map);
    project_a2ui(&mut extensions_map);
    rename_application_drafter(&mut extensions_map);
    if project_renames {
        project_renamed_extensions(
            &mut extensions_map,
            &crate::extension_install::brxt::extensions_root(),
        );
    }
    inject_builtin_extensions(&mut extensions_map);
    inject_platform_extensions(&mut extensions_map);
    extensions_map
}

fn builtin_entry(name: &str, display_name: &str, description: &str) -> ExtensionEntry {
    ExtensionEntry {
        enabled: true,
        config: ExtensionConfig::Builtin {
            name: name.to_owned(),
            display_name: Some(display_name.to_owned()),
            description: description.to_owned(),
            timeout: Some(DEFAULT_EXTENSION_TIMEOUT),
            bundled: Some(true),
            available_tools: Vec::new(),
        },
    }
}

fn migrate_computer_use_capabilities(extensions: &mut IndexMap<String, ExtensionEntry>) {
    let existing_web = extensions.contains_key("webdocuments")
        || extensions
            .values()
            .any(|entry| entry.config.key() == "webdocuments");
    let Some(computer) = extensions.values_mut().find(|entry| {
        matches!(&entry.config, ExtensionConfig::Builtin { name, .. } if name_to_key(name) == "computercontroller")
    }) else {
        return;
    };
    let ExtensionConfig::Builtin {
        display_name,
        available_tools,
        ..
    } = &mut computer.config
    else {
        return;
    };
    *display_name = Some("Biorouter Copilot".to_owned());
    if existing_web {
        return;
    }
    let mut web = builtin_entry(
        "webdocuments",
        "Web & Documents",
        "Fetch web pages and read spreadsheets, documents, and PDFs.",
    );
    web.enabled = computer.enabled;
    if !available_tools.is_empty() {
        let moved: Vec<String> = available_tools
            .iter()
            .filter_map(|tool| {
                let bare = tool.strip_prefix("computercontroller__").unwrap_or(tool);
                WEB_DOCUMENT_TOOLS.contains(&bare).then(|| bare.to_owned())
            })
            .collect();
        if moved.is_empty() {
            // An empty allowlist means unrestricted; never turn an empty intersection into that.
            web.enabled = false;
        } else if let ExtensionConfig::Builtin {
            available_tools, ..
        } = &mut web.config
        {
            *available_tools = moved;
        }
        // Keep the original Biorouter Copilot allowlist. Retired names match no native tool,
        // so a legacy utility-only configuration cannot silently gain desktop control.
    }
    extensions.insert("webdocuments".to_owned(), web);
}

const BUILTIN_EXTENSION_METADATA: &[(&str, &str, &str)] = &[
    (
        "developer",
        "Developer",
        "Read, write and run code, and run shell commands.",
    ),
    (
        "computercontroller",
        "Biorouter Copilot",
        "View and control desktop apps for an approved task.",
    ),
    (
        "webdocuments",
        "Web & Documents",
        "Fetch web pages and read spreadsheets, documents, and PDFs.",
    ),
    ("a2ui", "A2UI", A2UI_DESCRIPTION),
    (
        "memory",
        "Memory",
        "Teach Biorouter your preferences so it remembers them as you go.",
    ),
    (
        "knowledge",
        "Knowledge",
        "Personal knowledge bases stored as markdown with full history.",
    ),
    // `agent_drafter` is the legacy key of Application Drafter (once "Agent Drafter"): it is
    // stored in config.yaml, per-chat tool overrides and tool names, so only the label moved.
    (
        "agent_drafter",
        "Application Drafter",
        "Build static pages or interactive applications with an embedded Biorouter agent.",
    ),
];

/// The label and description `agent_drafter` was stored with before it was named
/// Application Drafter (2026-11). `inject_builtin_extensions` never overwrites a present
/// entry, so an upgrading user's config.yaml keeps these until `rename_application_drafter`
/// projects the current ones over them.
const LEGACY_APPLICATION_DRAFTER_LABEL: &str = "Agent Drafter";
const LEGACY_APPLICATION_DRAFTER_DESCRIPTION: &str =
    "Build interactive artifacts, static pages or apps with an embedded Biorouter agent.";

/// Replace the retired label and description on a stored `agent_drafter` entry with the
/// current ones. Only the shipped defaults move, so a label someone chose stays. Every read
/// projects it and every write saves the projection, so it needs no version gate.
fn rename_application_drafter(extensions: &mut IndexMap<String, ExtensionEntry>) {
    let Some(&(key, label, description)) = BUILTIN_EXTENSION_METADATA
        .iter()
        .find(|(key, _, _)| *key == "agent_drafter")
    else {
        return;
    };
    for entry in extensions.values_mut() {
        let ExtensionConfig::Builtin {
            name,
            display_name,
            description: stored_description,
            ..
        } = &mut entry.config
        else {
            continue;
        };
        if name_to_key(name) != key {
            continue;
        }
        if display_name
            .as_deref()
            .is_none_or(|stored| stored == LEGACY_APPLICATION_DRAFTER_LABEL)
        {
            *display_name = Some(label.to_owned());
        }
        if stored_description == LEGACY_APPLICATION_DRAFTER_DESCRIPTION {
            *stored_description = description.to_owned();
        }
    }
}

/// Read every entry of a renamed extension as this build loads it
/// (`config::extension_renames`): an entry under an old id gets the current id
/// as its name AND its map key, in the same position, and an entry of either
/// id follows a moved install folder. Collision-safe like `project_configs`:
/// while the map holds both ids, NEITHER entry is projected (two installs;
/// `get_warnings` says so). Every write saves the projection.
fn project_renamed_extensions(
    extensions: &mut IndexMap<String, ExtensionEntry>,
    root: &std::path::Path,
) {
    let renamed = |key: &str| super::extension_renames::all_keys(key).len() > 1;
    if !extensions
        .values()
        .any(|entry| renamed(&entry.config.key()))
    {
        return;
    }
    let config_keys: Vec<String> = extensions
        .values()
        .map(|entry| entry.config.key())
        .collect();
    let stored = std::mem::take(extensions);
    let stored_keys: Vec<String> = stored.keys().cloned().collect();
    let taken_by_another = |key: &str, this: &str| {
        stored_keys
            .iter()
            .any(|stored| stored == key && stored != this)
    };
    for (stored_key, entry) in stored {
        let key = entry.config.key();
        let target = match rename_of(&key) {
            // An old id. While the map holds the current id too, leave it as it
            // was: each keeps the tier of its own name and loads under its own key.
            Some(rename) => {
                if rename.has_multiple_ids(&config_keys)
                    || taken_by_another(&rename.to, &stored_key)
                {
                    None
                } else {
                    Some(rename.to.clone())
                }
            }
            // The current id while the map holds the old id too: both ids
            // configured is two installs, and neither is projected.
            None if renamed(&key)
                && super::extension_renames::old_keys(&key)
                    .any(|old| config_keys.iter().any(|k| k == old)) =>
            {
                None
            }
            // The current id: only its folder may need to follow a move, and a
            // map key still spelled as the old id moves to the current one.
            None if renamed(&key) => match rename_of(&name_to_key(&stored_key)) {
                Some(rename) if rename.to == key && !taken_by_another(&rename.to, &stored_key) => {
                    Some(rename.to.clone())
                }
                _ => Some(stored_key.clone()),
            },
            None => None,
        };
        match target {
            Some(target) if !extensions.contains_key(&target) => {
                let projected = ExtensionEntry {
                    enabled: entry.enabled,
                    config: project_config_in(entry.config, root),
                };
                extensions.insert(target, projected);
            }
            _ => {
                extensions.insert(stored_key, entry);
            }
        }
    }
}

pub fn bundled_extension_display_name(name: &str) -> Option<&'static str> {
    match builtin_name(name) {
        "a2ui" => return Some("A2UI"),
        "Workspace" | "workspace" => return Some("Workspace Control"),
        "code_execution" => return Some("Code Execution"),
        "skills" => return Some("Skills"),
        "todo" => return Some("Todo"),
        // A capability in the desktop's Settings, named as its row there names it.
        "crew" => return Some("Crew"),
        // The decision-model tools (`decide`, `decision_models`).
        "decisions" => return Some("Decisions"),
        // BB-09: the side panel browser the agent drives.
        "Browser" | "browser" => return Some("Biorouter Browser"),
        // The capabilities that act as the person, named as their rows name them.
        crate::agents::models_extension::EXTENSION_NAME => {
            return Some(crate::agents::models_extension::LABEL)
        }
        crate::agents::settings_extension::EXTENSION_NAME => {
            return Some(crate::agents::settings_extension::LABEL)
        }
        _ => {}
    }
    BUILTIN_EXTENSION_METADATA
        .iter()
        .find_map(|(id, label, _)| (*id == name).then_some(*label))
}

fn inject_builtin_extensions(extensions: &mut IndexMap<String, ExtensionEntry>) {
    for &(name, label, description) in BUILTIN_EXTENSION_METADATA {
        if !extensions.contains_key(name)
            && !extensions.values().any(|entry| entry.config.key() == name)
        {
            extensions.insert(name.to_owned(), builtin_entry(name, label, description));
        }
    }
}

fn is_retired_builtin_extension(entry: &ExtensionEntry) -> bool {
    matches!(
        &entry.config,
        ExtensionConfig::Builtin { name, .. }
            if RETIRED_BUILTIN_EXTENSIONS.contains(&name_to_key(name).as_str())
    )
}

fn inject_platform_extensions(extensions: &mut IndexMap<String, ExtensionEntry>) {
    for (key, def) in PLATFORM_EXTENSIONS.iter() {
        // Registered, but not offered until its host lands: no entry, so nothing saves it as
        // off, and an extension of the person's that happens to hold the key is left alone.
        if crate::agents::extension::is_not_yet_offered(key) {
            continue;
        }
        // Model setup and Settings give way to an extension of the person's own under their
        // key. It may be older than the capability, so it keeps its entry, its name and its
        // switch, and the capability is not offered in this configuration. Every other
        // platform key is reserved, below.
        if left_to_the_person(key, entries_of(extensions)) {
            extensions.retain(|_, entry| !platform_entry_matches_key(entry, key));
            log_key_left_to_the_person(key);
            continue;
        }
        let configured_platform = extensions
            .get(*key)
            .filter(|entry| platform_entry_matches_key(entry, key))
            .cloned()
            .or_else(|| {
                extensions
                    .values()
                    .find(|entry| platform_entry_matches_key(entry, key))
                    .cloned()
            });
        let colliding_keys = extensions
            .iter()
            .filter(|(stored_key, entry)| holds_key(stored_key, entry, key))
            .map(|(stored_key, _)| stored_key.clone())
            .collect::<Vec<_>>();
        let has_non_platform_collision = colliding_keys.iter().any(|stored_key| {
            extensions
                .get(stored_key)
                .is_some_and(|entry| dropped_for_key(stored_key, entry, key))
        });
        for stored_key in colliding_keys {
            extensions.shift_remove(&stored_key);
        }

        if has_non_platform_collision {
            warn!(
                key,
                "Ignoring extension that occupies a reserved platform extension key"
            );
        }
        extensions.insert(
            key.to_string(),
            configured_platform.unwrap_or_else(|| ExtensionEntry {
                config: ExtensionConfig::Platform {
                    name: def.name.to_string(),
                    description: def.description.to_string(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
                enabled: def.default_enabled,
            }),
        );
    }
}

/// `extensions` as (map key, entry) pairs, the shape [`left_to_the_person`] reads.
fn entries_of(
    extensions: &IndexMap<String, ExtensionEntry>,
) -> impl Iterator<Item = (&str, &ExtensionEntry)> {
    extensions.iter().map(|(key, entry)| (key.as_str(), entry))
}

/// Whether `entry`, stored under `stored_key`, holds the extension key `key`: under that map
/// key, or by its own name.
fn holds_key(stored_key: &str, entry: &ExtensionEntry, key: &str) -> bool {
    stored_key == key || entry.config.key() == key
}

/// Whether a read that gives the platform key `key` to Biorouter's own capability drops
/// `entry`, stored under `stored_key`, for holding it: it holds the key and is not that
/// capability's own client.
fn dropped_for_key(stored_key: &str, entry: &ExtensionEntry, key: &str) -> bool {
    holds_key(stored_key, entry, key) && !platform_entry_matches_key(entry, key)
}

/// Whether the platform key `key` is a person capability's (Model setup, Settings) that gives
/// way to an extension of the person's own, because one of `entries` holds it.
fn left_to_the_person<'a>(
    key: &str,
    mut entries: impl Iterator<Item = (&'a str, &'a ExtensionEntry)>,
) -> bool {
    PERSON_ONLY
        .iter()
        .any(|capability| capability.extension_key() == key)
        && entries.any(|(stored_key, entry)| persons_own_holds(stored_key, entry, key))
}

/// The platform key the next read would take from `entry` if it were written under
/// `stored_key` into `extensions`, dropping it: the same three tests
/// [`inject_platform_extensions`] makes (the key is offered, it is not left to an extension
/// of the person's own, and the entry holds it without being Biorouter's own client), asked of
/// the map as the write would leave it. `None` when the entry would be read back.
fn platform_key_taken_from(
    extensions: &IndexMap<String, ExtensionEntry>,
    stored_key: &str,
    entry: &ExtensionEntry,
) -> Option<&'static str> {
    let mut keys: Vec<&'static str> = PLATFORM_EXTENSIONS.keys().copied().collect();
    // One answer for one write, whatever order the registry's hash map iterates in.
    keys.sort_unstable();
    keys.into_iter().find(|key| {
        !crate::agents::extension::is_not_yet_offered(key)
            && dropped_for_key(stored_key, entry, key)
            && !left_to_the_person(
                key,
                entries_of(extensions)
                    .filter(|(other, _)| *other != stored_key)
                    .chain(std::iter::once((stored_key, entry))),
            )
    })
}

/// The sentence a write of `entry` under `stored_key` is refused with, when the next read
/// would give its key to one of Biorouter's own capabilities and drop it.
fn reserved_key_refusal(
    extensions: &IndexMap<String, ExtensionEntry>,
    stored_key: &str,
    entry: &ExtensionEntry,
) -> Option<String> {
    let key = platform_key_taken_from(extensions, stored_key, entry)?;
    Some(format!(
        "\"{key}\" is a name Biorouter uses for its own {} capability, so choose another name \
         for this extension.",
        capability_label(key)
    ))
}

/// What the person calls the capability behind the platform key `key`: its row's name.
fn capability_label(key: &str) -> String {
    let name = PLATFORM_EXTENSIONS.get(key).map_or(key, |def| def.name);
    bundled_extension_display_name(name)
        .or_else(|| bundled_extension_display_name(key))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let mut chars = name.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
}

/// An extension of the person's own called `name`, under the key the name takes: what a door
/// asks about before it has built the whole entry.
fn persons_own_named(name: &str) -> (String, ExtensionEntry) {
    let entry = ExtensionEntry {
        enabled: true,
        config: ExtensionConfig::stdio(name, "", "", DEFAULT_EXTENSION_TIMEOUT),
    };
    (name_to_key(name), entry)
}

/// The sentence an extension of the person's own called `name` is refused with, when its key
/// belongs to one of Biorouter's own capabilities, so a door can ask before it builds the
/// entry (the CLI's name prompt). It is the refusal every extension write makes
/// ([`try_set_extension`], [`set_extension_silent`]), asked of an entry of the person's own
/// under the key the name takes.
pub fn reserved_extension_name_refusal(name: &str) -> Option<String> {
    let (key, entry) = persons_own_named(name);
    reserved_key_refusal(&IndexMap::new(), &key, &entry)
}

/// The sentence a chat-level attach of `config` is refused with, when its key belongs to one of
/// Biorouter's own capabilities: the refusal every extension write makes, asked of the entry the
/// attach would hold under the key its name takes. Biorouter's own client for the key, and an
/// extension of the person's own under Model setup's or Settings' key, are not refused.
pub fn reserved_extension_config_refusal(config: &ExtensionConfig) -> Option<String> {
    let entry = ExtensionEntry {
        enabled: true,
        config: config.clone(),
    };
    reserved_key_refusal(&IndexMap::new(), &config.key(), &entry)
}

/// The sentence a raw write of the whole `extensions` configuration key is refused with, when
/// `value` carries an extension of the person's own under a key that belongs to one of
/// Biorouter's own capabilities: the next read would drop that row, so it would sit in
/// `config.yaml` and never load. Each entry is asked as [`try_set_extension`] asks it, against
/// the map as the write would leave it. `None` for any other key, for a value that is not a map,
/// and for the platform's own entries (Crew switched off, say).
pub fn reserved_extension_map_refusal(key: &str, value: &serde_json::Value) -> Option<String> {
    if key != EXTENSIONS_CONFIG_KEY {
        return None;
    }
    let serde_yaml::Value::Mapping(raw) = serde_yaml::to_value(value).ok()? else {
        return None;
    };
    let extensions = parsed_extensions_map(raw);
    extensions
        .iter()
        .find_map(|(stored_key, entry)| reserved_key_refusal(&extensions, stored_key, entry))
}

/// The capability that keeps the key an extension of the person's own called `name` would
/// take, by the name the person knows it by, for a door whose sentence is its own (a `.brxt`
/// bundle cannot be renamed, so "choose another name" is no help there).
pub fn reserved_extension_name_capability(name: &str) -> Option<String> {
    let (key, entry) = persons_own_named(name);
    platform_key_taken_from(&IndexMap::new(), &key, &entry).map(capability_label)
}

/// Whether `entry` is an extension of the person's own (of any kind but a platform client)
/// that holds `key`, under that map key or by its own name.
fn persons_own_holds(stored_key: &str, entry: &ExtensionEntry, key: &str) -> bool {
    !matches!(entry.config, ExtensionConfig::Platform { .. }) && holds_key(stored_key, entry, key)
}

/// Say once per process that a person capability is not offered because the person's own
/// extension holds its key. The map is built on every read.
fn log_key_left_to_the_person(key: &'static str) {
    static SAID: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if said.contains(&key) {
        return;
    }
    said.push(key);
    tracing::info!(
        key,
        "An extension of your own holds this key, so Biorouter's own capability is not offered"
    );
}

fn platform_entry_matches_key(entry: &ExtensionEntry, key: &str) -> bool {
    matches!(
        &entry.config,
        ExtensionConfig::Platform { name, .. } if name_to_key(name) == key
    )
}

fn extensions_for_write() -> Result<(IndexMap<String, ExtensionEntry>, Mapping), super::ConfigError>
{
    extensions_for_write_in(Config::global())
}

/// [`extensions_for_write`] from `config`, so a test can write a configuration of its own.
fn extensions_for_write_in(
    config: &Config,
) -> Result<(IndexMap<String, ExtensionEntry>, Mapping), super::ConfigError> {
    let original: Mapping = match config.get_persisted_param(EXTENSIONS_CONFIG_KEY) {
        Ok(rows) => rows,
        Err(super::ConfigError::NotFound(_)) => Mapping::new(),
        Err(error) => return Err(error),
    };
    let entries = extensions_map_of(original.clone(), true);
    Ok((entries, original))
}

fn save_extensions_map(extensions: IndexMap<String, ExtensionEntry>, original: &Mapping) {
    if let Err(error) = try_save_extensions_map(extensions, original) {
        tracing::error!(error = %error.for_log(), "Could not save the extension configuration");
    }
}

fn try_save_extensions_map(
    extensions: IndexMap<String, ExtensionEntry>,
    original: &Mapping,
) -> Result<(), super::ConfigError> {
    try_save_extensions_map_in(Config::global(), extensions, original)
}

/// [`try_save_extensions_map`] to `config`.
fn try_save_extensions_map_in(
    config: &Config,
    extensions: IndexMap<String, ExtensionEntry>,
    original: &Mapping,
) -> Result<(), super::ConfigError> {
    config.update_values(|values| {
        let changed = match values.get(EXTENSIONS_CONFIG_KEY) {
            Some(value) => value.as_mapping() != Some(original),
            None => !original.is_empty(),
        };
        if changed {
            return Err(std::io::Error::other(
                "The extension configuration changed before it could be saved",
            )
            .into());
        }
        let mut serialized = serde_yaml::to_value(&extensions)?;
        let outgoing = serialized
            .as_mapping_mut()
            .expect("an extension map serializes as a mapping");
        if let Some(previous) = values
            .get(EXTENSIONS_CONFIG_KEY)
            .and_then(serde_yaml::Value::as_mapping)
        {
            for (key, raw) in previous {
                if serde_yaml::from_value::<ExtensionEntry>(raw.clone()).is_err() {
                    if outgoing.contains_key(key) {
                        return Err(std::io::Error::other(
                            "An unrecognized configuration row occupies this extension key",
                        )
                        .into());
                    }
                    outgoing.insert(key.clone(), raw.clone());
                }
            }
        }
        crate::extension_rename::restore_projected_family_ids(outgoing, original)?;
        crate::extension_rename::keep_compatible_ids(
            outgoing,
            &crate::extension_rename::ProvenanceFile,
            &crate::extension_rename::survivors(values)?,
        )?;
        values.insert(serde_yaml::Value::from(EXTENSIONS_CONFIG_KEY), serialized);
        Ok(Some(()))
    })?;
    Ok(())
}

fn retain_bundled_extensions(extensions: &mut IndexMap<String, ExtensionEntry>) -> usize {
    let before = extensions.len();
    extensions.retain(|_, entry| entry.config.is_bundled());
    before - extensions.len()
}

pub fn reset_to_bundled_extensions() -> anyhow::Result<usize> {
    let mut extensions = get_extensions_map();
    let removed = retain_bundled_extensions(&mut extensions);
    Config::global()
        .set_param(EXTENSIONS_CONFIG_KEY, &extensions)
        .map_err(anyhow::Error::from)?;
    Ok(removed)
}

pub fn get_extension_by_name(name: &str) -> Option<ExtensionConfig> {
    get_extension_entry_by_name(name).map(|entry| entry.config)
}

/// Names (`config.name()`) of every extension entry supplied by operator
/// configuration, including environment and task-local overrides, before
/// [`get_extensions_map`] injects absent platform extensions with their
/// defaults. Malformed entries are skipped, mirroring `get_extensions_map`.
///
/// This is the provenance signal for the `manage_extensions` enable gate and
/// the `search_available_extensions` labeling (#42): only an entry the
/// operator wrote with `enabled: false` counts as operator-disabled. Injected
/// platform defaults are absent from this set.
pub fn persisted_extension_names() -> std::collections::HashSet<String> {
    let raw: Mapping = Config::global()
        .get_param(EXTENSIONS_CONFIG_KEY)
        .unwrap_or_default();
    persisted_names_from_raw(&raw)
}

/// A renamed extension's persisted entry answers for its current name as well
/// (`config::extension_renames`): the file says `gptragent` until the daemon
/// moves it, and every reader loads the entry as `gptr`.
fn persisted_names_from_raw(raw: &Mapping) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    for (k, v) in raw {
        if let (serde_yaml::Value::String(_), Ok(entry)) =
            (k, serde_yaml::from_value::<ExtensionEntry>(v.clone()))
        {
            let name = entry.config.name().to_string();
            if matches!(entry.config, ExtensionConfig::Builtin { .. })
                && builtin_name(&name) == "a2ui"
            {
                names.insert("a2ui".to_owned());
            }
            let key = name_to_key(&name);
            let current = current_key(&key);
            if current != key {
                names.insert(current.to_owned());
            }
            names.insert(name);
        }
    }
    names
}

/// True when the operator configured `name` explicitly. See
/// [`persisted_extension_names`]. An old id of a renamed extension answers for
/// its current entry.
pub fn extension_entry_is_persisted(name: &str) -> bool {
    extension_names_contain(&persisted_extension_names(), name)
}

fn extension_names_contain(names: &std::collections::HashSet<String>, name: &str) -> bool {
    if names.contains(name) || names.contains(builtin_name(name)) {
        return true;
    }
    let key = name_to_key(name);
    let current = current_key(&key);
    current != key && names.contains(current)
}

/// Like [`get_extension_by_name`], but returns the whole config entry so
/// callers can see the operator's `enabled` flag, not just the config.
pub fn get_extension_entry_by_name(name: &str) -> Option<ExtensionEntry> {
    find_entry_by_name(&get_extensions_map(), name).cloned()
}

fn find_entry_by_name<'a>(
    extensions: &'a IndexMap<String, ExtensionEntry>,
    name: &str,
) -> Option<&'a ExtensionEntry> {
    extensions
        .values()
        .find(|entry| entry.config.name() == name)
        .or_else(|| {
            (builtin_name(name) == "a2ui")
                .then(|| extensions.get("a2ui"))
                .flatten()
                .filter(|entry| is_own_capability(entry, "a2ui"))
        })
        .or_else(|| {
            // An old id of a renamed extension finds its current entry.
            let key = name_to_key(name);
            let current = current_key(&key);
            (current != key)
                .then(|| {
                    extensions
                        .values()
                        .find(|entry| entry.config.key() == current)
                })
                .flatten()
        })
}

/// The map key `key` names in `extensions`: itself when present, and for an
/// old id of a renamed extension, the current id the projection moved it to.
fn resolve_map_key<'a>(extensions: &IndexMap<String, ExtensionEntry>, key: &'a str) -> &'a str {
    if extensions.contains_key(key) {
        return key;
    }
    if builtin_name(key) == "a2ui"
        && extensions
            .get("a2ui")
            .is_some_and(|entry| is_own_capability(entry, "a2ui"))
    {
        return "a2ui";
    }
    match rename_of(&name_to_key(key)) {
        Some(rename) if extensions.contains_key(&rename.to) => rename.to.as_str(),
        _ => key,
    }
}

/// Issue #112. The three functions below are the ONLY places this process
/// writes the extension map, so they are where a catalogue change is announced.
/// Every inventory in the app — Settings, the composer picker, the running
/// agent — invalidates from that announcement rather than from a reload key
/// somebody remembered to bump.
///
/// ⚠ A write made by *another* process (`biorouter extension install` in a
/// terminal, a hand-edited `config.yaml`) reaches none of these. That case is
/// covered by [`crate::catalog::spawn_config_watcher`], and it is the one the
/// bug report was actually about.
fn announce(
    reason: crate::catalog::CatalogChangeReason,
    change: crate::catalog::CatalogExtensionChange,
) {
    let events = crate::catalog::CatalogEvents::global();
    events.publish(reason, vec![change], Vec::new(), None);
    // Refresh the watcher's baseline in the same breath, or it would see this
    // write two seconds later and announce it a second time.
    events.sync_snapshot(&get_all_extensions());
}

/// A config entry reduced to a comparable string, so an identical rewrite can
/// be told from a real edit.
fn fingerprint(entry: &ExtensionEntry) -> String {
    serde_json::to_string(&entry.config).unwrap_or_else(|_| entry.config.name())
}

fn change_row(
    key: &str,
    entry: Option<&ExtensionEntry>,
    change: crate::catalog::CatalogEntryChange,
) -> crate::catalog::CatalogExtensionChange {
    crate::catalog::CatalogExtensionChange {
        key: key.to_string(),
        name: entry
            .map(|e| e.config.name())
            .unwrap_or_else(|| key.to_string()),
        display_name: None,
        change,
        config: entry.map(|e| e.config.clone()),
        enabled: entry.map(|e| e.enabled).unwrap_or(false),
        bundled_skill_ids: Vec::new(),
    }
}

/// An entry a writer names by an old id of a renamed extension is written as
/// the current entry, so the file never holds the extension twice (two entries
/// would load two copies of its tools). The one exception is a map that still
/// holds the old id as an entry of its own (both ids configured, which the
/// projection leaves alone): a write naming the old id is that entry's.
fn current_entry_in(
    extensions: &IndexMap<String, ExtensionEntry>,
    entry: ExtensionEntry,
) -> ExtensionEntry {
    let key = entry.config.key();
    if rename_of(&key).is_some() && extensions.values().any(|other| other.config.key() == key) {
        return entry;
    }
    ExtensionEntry {
        enabled: entry.enabled,
        config: project_config(entry.config),
    }
}

fn stored_write_key(
    extensions: &IndexMap<String, ExtensionEntry>,
    name: &str,
) -> Result<String, super::ConfigError> {
    let mut matching = extensions
        .iter()
        .filter(|(_, entry)| entry.config.key() == name)
        .map(|(key, _)| key);
    let key = matching.next().cloned().unwrap_or_else(|| name.to_owned());
    if matching.next().is_some()
        || extensions
            .get(&key)
            .is_some_and(|entry| entry.config.key() != name)
    {
        return Err(std::io::Error::other(
            "An ambiguous configuration key is occupied by another extension",
        )
        .into());
    }
    Ok(key)
}

/// Where a write of `entry` goes in `extensions`, and the entry as it is written: the one
/// decision both writers ([`try_set_extension`], [`set_extension_silent`]) make, so every door
/// that adds or updates an extension (the HTTP route the desktop's dialogs use, the CLI, an
/// install) is refused the same way.
///
/// ⚠ An extension of the person's own under a key the next read gives to one of Biorouter's own
/// capabilities is refused here, with the sentence the person is shown
/// ([`super::ConfigError::ReservedExtensionName`]). Written, it was kept in `config.yaml` and
/// dropped by every read ([`inject_platform_extensions`]), so the dialog said "added" for an
/// extension that never loaded. The test is the read's own, so the two cannot disagree: the
/// capability's own entry (its switch) is written, and so is an extension of the person's own
/// under Model setup's key, which the read keeps.
fn write_target(
    extensions: &IndexMap<String, ExtensionEntry>,
    entry: ExtensionEntry,
) -> Result<(String, ExtensionEntry), super::ConfigError> {
    let mut entry = current_entry_in(extensions, entry);
    project_builtin(&mut entry.config);
    let key = stored_write_key(extensions, &entry.config.key())?;
    if key == "a2ui"
        && extensions.get(&key).is_some_and(|existing| {
            is_own_capability(existing, "a2ui") != is_own_capability(&entry, "a2ui")
        })
    {
        return Err(super::ConfigError::ReservedExtensionName(
            "A2UI cannot replace a separate extension of the same name.".to_owned(),
        ));
    }
    if let Some(refusal) = reserved_key_refusal(extensions, &key, &entry) {
        return Err(super::ConfigError::ReservedExtensionName(refusal));
    }
    Ok((key, entry))
}

/// Write an entry **without announcing it**, for a caller that will publish a
/// richer catalogue event itself.
///
/// The one such caller is the install transaction, which knows the bundle's
/// skills and so can fill in `bundled_skill_ids` — a fact this function cannot
/// see. Two events for one install would be harmless (consumers refetch) but
/// noisy, and the second would be the only complete one.
///
/// ⚠ **A caller that uses this and then fails to publish leaves every inventory
/// stale**, which is the exact bug #112 exists to fix. Use `set_extension`
/// unless you are the one publishing.
pub fn set_extension_silent(entry: ExtensionEntry) -> Result<(), super::ConfigError> {
    save_extension_silent(entry, false)
}

pub(crate) fn insert_extension_silent(entry: ExtensionEntry) -> Result<(), super::ConfigError> {
    save_extension_silent(entry, true)
}

fn save_extension_silent(
    entry: ExtensionEntry,
    insert_only: bool,
) -> Result<(), super::ConfigError> {
    save_extension_silent_in(Config::global(), entry, insert_only)?;
    crate::catalog::CatalogEvents::global().sync_snapshot(&get_all_extensions());
    Ok(())
}

fn save_extension_silent_in(
    config: &Config,
    entry: ExtensionEntry,
    insert_only: bool,
) -> Result<(), super::ConfigError> {
    let (mut extensions, original) = extensions_for_write_in(config)?;
    let (key, entry) = write_target(&extensions, entry)?;
    if insert_only && extensions.contains_key(&key) {
        return Err(std::io::Error::other("Extension configuration already exists").into());
    }
    extensions.insert(key, entry);
    try_save_extensions_map_in(config, extensions, &original)
}

pub fn set_extension(entry: ExtensionEntry) {
    if let Err(error) = try_set_extension(entry) {
        tracing::error!(error = %error.for_log(), "Could not save the extension configuration");
    }
}

pub fn try_set_extension(entry: ExtensionEntry) -> Result<(), super::ConfigError> {
    use crate::catalog::{CatalogChangeReason, CatalogEntryChange};
    let (mut extensions, original) = extensions_for_write()?;
    let (stored_key, entry) = write_target(&extensions, entry)?;
    let key = entry.config.key();
    let previous = extensions.get(&stored_key).cloned();
    // ⚠ An identical rewrite is not a change. `syncBundledExtensions` and the
    // capability migrations both re-save entries at every startup, and
    // announcing those would have every client in the app refetch its whole
    // inventory on launch for nothing.
    if let Some(before) = &previous {
        if before.enabled == entry.enabled && fingerprint(before) == fingerprint(&entry) {
            extensions.insert(stored_key, entry);
            return try_save_extensions_map(extensions, &original);
        }
    }
    let (reason, change) = match &previous {
        None => (CatalogChangeReason::Install, CatalogEntryChange::Added),
        Some(before) if before.enabled != entry.enabled => (
            if entry.enabled {
                CatalogChangeReason::Enable
            } else {
                CatalogChangeReason::Disable
            },
            if entry.enabled {
                CatalogEntryChange::Enabled
            } else {
                CatalogEntryChange::Disabled
            },
        ),
        Some(_) => (CatalogChangeReason::Update, CatalogEntryChange::Updated),
    };
    let row = change_row(&key, Some(&entry), change);
    extensions.insert(stored_key, entry);
    try_save_extensions_map(extensions, &original)?;
    announce(reason, row);
    Ok(())
}

/// The config the person selected, including a hand-written map key or a
/// pre-migration entry displayed under its current id.
pub(crate) fn entry_for_removal(
    name: &str,
) -> Result<Option<ExtensionEntry>, super::base::ConfigError> {
    stored_extension_entry(Config::global(), name)
}

pub(crate) fn stored_extension_entries(
    config: &Config,
) -> Result<IndexMap<String, ExtensionEntry>, super::base::ConfigError> {
    match config.get_persisted_param::<Mapping>(EXTENSIONS_CONFIG_KEY) {
        Ok(raw) => Ok(parsed_extensions_map(raw)),
        Err(super::base::ConfigError::NotFound(_)) => Ok(IndexMap::new()),
        Err(error) => Err(error),
    }
}

/// Read the switch on the same projected disk row the install would write.
pub(crate) fn stored_install_switch(name: &str) -> Result<Option<bool>, super::ConfigError> {
    let mut entries = stored_extension_entries(Config::global())?;
    project_renamed_extensions(
        &mut entries,
        &crate::extension_install::brxt::extensions_root(),
    );
    let key = stored_write_key(&entries, &name_to_key(name))?;
    Ok(entries.get(&key).map(|entry| entry.enabled))
}

pub(crate) fn stored_extension_entry(
    config: &Config,
    name: &str,
) -> Result<Option<ExtensionEntry>, super::base::ConfigError> {
    let key = name_to_key(name);
    let entries = stored_extension_entries(config)?;
    let mut matches = entries.values().filter(|entry| entry.config.key() == key);
    let selected = matches.next();
    if matches.next().is_some() {
        return Err(std::io::Error::other(
            "More than one stored configuration has that removal id",
        )
        .into());
    }
    Ok(selected
        .or_else(|| {
            if super::extension_renames::rename_touching(&key).is_none() {
                entries.get(name)
            } else {
                None
            }
        })
        .cloned())
}

pub fn remove_extension(key: &str) {
    use crate::catalog::{CatalogChangeReason, CatalogEntryChange};
    let (mut extensions, original) = match extensions_for_write() {
        Ok(entries) => entries,
        Err(error) => {
            tracing::error!(error = %error.for_log(), "Could not read the extension configuration");
            return;
        }
    };
    let key = resolve_map_key(&extensions, key);
    let Some(removed) = extensions.shift_remove(key) else {
        // Nothing was there. Announcing a removal would wake every client to
        // refetch an unchanged inventory.
        return;
    };
    let row = change_row(key, Some(&removed), CatalogEntryChange::Removed);
    save_extensions_map(extensions, &original);
    announce(
        CatalogChangeReason::Uninstall,
        crate::catalog::CatalogExtensionChange {
            config: None,
            enabled: false,
            ..row
        },
    );
}

/// Remove an extension only when the persisted entry is still the exact entry
/// that a destructive operation validated. A concurrent replacement is left
/// untouched.
/// Returns the map key the entry was actually stored under, when one was
/// removed.
///
/// ⚠ **The returned key is the ROLLBACK's only way to put the entry back where
/// it was.** `stored_key_of` deliberately resolves a hand-written `config.yaml`
/// key that is not `config.key()` — that is the whole reason `remove_extension`
/// works on an operator's own mapping — so the key removed is frequently NOT
/// the derived one. Returning a bare `bool` here threw that away, and
/// [`restore_extension_if_absent`] then re-derived `config.key()` and silently
/// re-keyed a failed uninstall's entry to the normalized spelling: the
/// extension survived, as intended, under a name the operator never typed.
pub fn remove_extension_if_matches(
    key: &str,
    expected: &ExtensionEntry,
) -> Result<Option<String>, super::base::ConfigError> {
    remove_if_matches(key, expected, false)
}

pub(crate) fn remove_stored_extension_if_matches(
    key: &str,
    expected: &ExtensionEntry,
) -> Result<Option<String>, super::base::ConfigError> {
    remove_if_matches(key, expected, true)
}

fn remove_if_matches(
    key: &str,
    expected: &ExtensionEntry,
    exact_id: bool,
) -> Result<Option<String>, super::base::ConfigError> {
    use crate::catalog::{CatalogChangeReason, CatalogEntryChange};
    let expected = expected.clone();
    let removed = Config::global().update_values(|values| {
        let mut survivors = crate::extension_rename::survivors(values)?;
        let Some(raw) = values
            .get_mut(EXTENSIONS_CONFIG_KEY)
            .and_then(serde_yaml::Value::as_mapping_mut)
        else {
            return Ok(None);
        };
        let extensions = parsed_extensions_map(raw.clone());
        let Some(stored_key) = stored_key_of(&extensions, key, &expected) else {
            return Ok(None);
        };
        let removed = &extensions[&stored_key];
        let id = removed.config.key();
        if exact_id && id != expected.config.key() {
            return Ok(None);
        }
        if let Some(rename) = super::extension_renames::rename_touching(&id) {
            let mut peers = extensions.values().filter(|entry| {
                let peer_id = entry.config.key();
                peer_id != id && rename.contains(&peer_id)
            });
            if let Some(peer) = peers.next() {
                crate::extension_rename::record_identity_if_missing(
                    &crate::extension_rename::ProvenanceFile,
                    &peer.config,
                )?;
                super::PermissionManager::instance().revoke_grants_for_id(&id)?;
                if peers.next().is_none() {
                    survivors.insert(rename.to.clone(), peer.config.key());
                } else {
                    survivors.remove(&rename.to);
                }
            } else {
                survivors.remove(&rename.to);
            }
        }
        raw.remove(serde_yaml::Value::from(stored_key.as_str()));
        if survivors.is_empty() {
            values.remove(crate::extension_rename::SURVIVORS_KEY);
        } else {
            values.insert(
                crate::extension_rename::SURVIVORS_KEY.into(),
                serde_yaml::to_value(survivors)?,
            );
        }
        Ok(Some((stored_key, removed.clone())))
    })?;
    let Some((stored_key, removed)) = removed else {
        return Ok(None);
    };
    let row = change_row(key, Some(&removed), CatalogEntryChange::Removed);
    announce(
        CatalogChangeReason::Uninstall,
        crate::catalog::CatalogExtensionChange {
            config: None,
            enabled: false,
            ..row
        },
    );
    Ok(Some(stored_key))
}

#[cfg(test)]
fn remove_matching_extension(
    extensions: &mut IndexMap<String, ExtensionEntry>,
    key: &str,
    expected: &ExtensionEntry,
) -> Option<(String, ExtensionEntry)> {
    let stored_key = stored_key_of(extensions, key, expected)?;
    let removed = extensions.shift_remove(&stored_key)?;
    Some((stored_key, removed))
}

/// Which map key actually holds `expected`, when any does.
///
/// ⚠ **A map key is not derived from the name, and the uninstall doors hold a
/// derived one.** Every writer in this process keys an entry by
/// `config.key()` — `name_to_key(config.name())` — but a `config.yaml` an
/// operator wrote by hand keeps whatever key they typed; [`find_entry_by_name`]
/// exists precisely because "map keys are not names". A caller that resolved an
/// entry BY NAME therefore holds a key the stored mapping may not use, and
/// looking the entry up by that key alone silently finds nothing: the uninstall
/// then reports "the extension configuration changed before deletion" for a
/// hand-added MCP server that changed not at all, and the entry survives — the
/// one case `remove_extension` exists for.
///
/// Three arms, narrowest first. The exact key still wins, so a mapping this
/// process wrote resolves without a scan and cannot be re-pointed by the arms
/// below it. Then a stored key that differs only in case or whitespace, in
/// EITHER direction (`name_to_key` is idempotent, so the requested key is
/// reduced too and a raw key requested against a normalized stored one resolves
/// as well). Then the entry itself, which is the identity the caller validated
/// and the only thing that can find an arbitrary hand-written key.
///
/// ⚠ **Every arm stays guarded by whole-entry equality**, so this widens which
/// KEY is looked at and never which ENTRY may be deleted: a concurrent
/// replacement is left alone exactly as before.
fn stored_key_of(
    extensions: &IndexMap<String, ExtensionEntry>,
    key: &str,
    expected: &ExtensionEntry,
) -> Option<String> {
    // The caller validated the entry as every reader loads it, so a stored
    // entry of a renamed extension matches through its projection too.
    let matches = |current: &ExtensionEntry| {
        if current.enabled != expected.enabled {
            return false;
        }
        if current.config == expected.config {
            return true;
        }
        let key = current.config.key();
        let Some(rename) = super::extension_renames::rename_touching(&key) else {
            return false;
        };
        let keys: Vec<String> = extensions
            .values()
            .map(|entry| entry.config.key())
            .collect();
        !rename.has_multiple_ids(&keys)
            && project_config_in(
                current.config.clone(),
                &crate::extension_install::brxt::extensions_root(),
            ) == expected.config
    };
    if extensions.get(key).is_some_and(matches) {
        return Some(key.to_owned());
    }
    let normalized = name_to_key(key);
    extensions
        .iter()
        .find(|(stored, current)| name_to_key(stored.as_str()) == normalized && matches(current))
        .or_else(|| extensions.iter().find(|(_, current)| matches(current)))
        .map(|(stored, _)| stored.clone())
}

/// Restore a removed entry only when no concurrent writer has already filled
/// its key. This is the rollback counterpart of
/// [`remove_extension_if_matches`].
/// `key` MUST be the key the entry was removed from — the value
/// [`remove_extension_if_matches`] returned — not `entry.config.key()`. A
/// rollback that re-derives the key restores the entry under the NORMALIZED
/// spelling, so an operator's hand-written `config.yaml` mapping silently
/// changes name on a failed uninstall.
pub fn restore_extension_if_absent(
    key: String,
    entry: ExtensionEntry,
) -> Result<bool, super::base::ConfigError> {
    use crate::catalog::{CatalogChangeReason, CatalogEntryChange};
    let restored = Config::global().update_param::<IndexMap<String, ExtensionEntry>, _, _>(
        EXTENSIONS_CONFIG_KEY,
        |extensions| insert_extension_if_absent(extensions, key.clone(), entry.clone()),
    )?;
    if restored {
        announce(
            CatalogChangeReason::Install,
            change_row(&key, Some(&entry), CatalogEntryChange::Added),
        );
    }
    Ok(restored)
}

fn insert_extension_if_absent(
    extensions: &mut IndexMap<String, ExtensionEntry>,
    key: String,
    entry: ExtensionEntry,
) -> bool {
    if extensions.contains_key(&key) {
        false
    } else {
        extensions.insert(key, entry);
        true
    }
}

pub fn set_extension_enabled(key: &str, enabled: bool) {
    use crate::catalog::{CatalogChangeReason, CatalogEntryChange};
    let (mut extensions, original) = match extensions_for_write() {
        Ok(entries) => entries,
        Err(error) => {
            tracing::error!(error = %error.for_log(), "Could not read the extension configuration");
            return;
        }
    };
    let key = resolve_map_key(&extensions, key);
    let Some(entry) = extensions.get_mut(key) else {
        return;
    };
    if entry.enabled == enabled {
        return;
    }
    entry.enabled = enabled;
    let row = change_row(
        key,
        Some(&entry.clone()),
        if enabled {
            CatalogEntryChange::Enabled
        } else {
            CatalogEntryChange::Disabled
        },
    );
    save_extensions_map(extensions, &original);
    announce(
        if enabled {
            CatalogChangeReason::Enable
        } else {
            CatalogChangeReason::Disable
        },
        row,
    );
}

/// Whether `entry` is Biorouter's own capability `key`, told by identity: the built-in or the
/// platform client whose own name reads as `key`. An extension of the person's own that only
/// shares the name or the map key, of any other kind, is not, so a settings write never
/// switches it.
pub(crate) fn is_own_capability(entry: &ExtensionEntry, key: &str) -> bool {
    if key == "a2ui" {
        return matches!(&entry.config, ExtensionConfig::Builtin { name, .. } if builtin_name(name) == "a2ui");
    }
    match &entry.config {
        ExtensionConfig::Builtin { name, .. } | ExtensionConfig::Platform { name, .. } => {
            name_to_key(name) == key
        }
        _ => false,
    }
}

/// What [`set_own_capability_enabled_in`] found.
#[derive(Debug)]
pub(crate) enum OwnCapabilitySwitch {
    /// The switch moved; the catalog row the caller announces.
    Moved(Box<crate::catalog::CatalogExtensionChange>),
    /// It already stood there.
    AlreadySo,
    /// The capability is not offered in this configuration.
    NotOffered,
    /// An extension of the person's own answers to the key, and Biorouter's own is not here.
    PersonsOwn,
}

/// Turn Biorouter's own capability `key` on or off for new chats in `config`, without a catalog
/// event. The capability is found by identity ([`is_own_capability`]), never by the name alone,
/// so an extension of the person's own that holds the name is reported and left alone. The
/// settings host announces the row in the one event its call publishes, and refreshes the
/// watcher's baseline with [`refresh_extension_snapshot_in`] right after the write.
pub(crate) fn set_own_capability_enabled_in(
    config: &Config,
    key: &str,
    enabled: bool,
) -> Result<OwnCapabilitySwitch, super::ConfigError> {
    use crate::catalog::CatalogEntryChange;
    let (mut extensions, original) = extensions_for_write_in(config)?;
    let own = extensions
        .get(key)
        .filter(|entry| is_own_capability(entry, key))
        .map(|_| key.to_string())
        .or_else(|| {
            extensions
                .iter()
                .find(|(_, entry)| is_own_capability(entry, key))
                .map(|(stored_key, _)| stored_key.clone())
        });
    let Some(stored_key) = own else {
        let held = extensions
            .iter()
            .any(|(stored_key, entry)| stored_key == key || entry.config.key() == key);
        return Ok(if held {
            OwnCapabilitySwitch::PersonsOwn
        } else {
            OwnCapabilitySwitch::NotOffered
        });
    };
    let entry = extensions
        .get_mut(&stored_key)
        .expect("the key was just found in this map");
    if entry.enabled == enabled {
        return Ok(OwnCapabilitySwitch::AlreadySo);
    }
    entry.enabled = enabled;
    let row = change_row(
        &stored_key,
        Some(&entry.clone()),
        if enabled {
            CatalogEntryChange::Enabled
        } else {
            CatalogEntryChange::Disabled
        },
    );
    try_save_extensions_map_in(config, extensions, &original)?;
    Ok(OwnCapabilitySwitch::Moved(Box::new(row)))
}

/// Bring `catalog`'s extension baseline up to date with `config` after a quiet write, so the
/// config watcher does not announce the write a second time.
pub(crate) fn refresh_extension_snapshot_in(
    config: &Config,
    catalog: &crate::catalog::CatalogEvents,
) {
    catalog.sync_snapshot(&all_extensions_in(config));
}

/// [`get_all_extensions`] read from `config`.
pub(crate) fn all_extensions_in(config: &Config) -> Vec<ExtensionEntry> {
    configured_extensions_map_in(config, true)
        .into_values()
        .collect()
}

/// Persist the dictionary choice and its first-activation marker in one config write.
pub(crate) fn set_dictionary_activation(
    enabled: bool,
    activation_version_key: &str,
    first_install: bool,
) -> Result<(), super::base::ConfigError> {
    set_dictionary_activation_in(
        Config::global(),
        enabled,
        activation_version_key,
        first_install,
    )
}

pub(crate) fn set_dictionary_activation_in(
    config: &Config,
    enabled: bool,
    activation_version_key: &str,
    first_install: bool,
) -> Result<(), super::base::ConfigError> {
    use crate::catalog::{CatalogChangeReason, CatalogEntryChange};
    let key = crate::dictation::activation::EXTENSION_KEY;
    let outcome = config.update_values(|values| {
        let marker_key = serde_yaml::to_value(activation_version_key)?;
        if let Some(stored) = values.get(&marker_key) {
            let version: u8 = serde_yaml::from_value(stored.clone())?;
            if version == 1 && first_install {
                return Ok(None);
            }
            if version != 1 {
                return Err(super::base::ConfigError::DeserializeError(
                    "Unsupported dictionary activation version".to_string(),
                ));
            }
        }
        let extensions_key = serde_yaml::to_value(EXTENSIONS_CONFIG_KEY)?;
        let raw = values
            .get(&extensions_key)
            .cloned()
            .map(serde_yaml::from_value::<Mapping>)
            .transpose()?
            .unwrap_or_default();
        let mut extensions = parsed_extensions_map(raw);
        migrate_computer_use_capabilities(&mut extensions);
        rename_application_drafter(&mut extensions);
        inject_builtin_extensions(&mut extensions);
        inject_platform_extensions(&mut extensions);
        let entry = extensions
            .get_mut(key)
            .expect("the dictionary platform extension is registered");
        let changed = entry.enabled != enabled;
        entry.enabled = enabled;
        let entry = entry.clone();
        values.insert(extensions_key, serde_yaml::to_value(extensions)?);
        values.insert(marker_key, serde_yaml::to_value(1_u8)?);
        Ok(Some((changed, entry)))
    })?;
    if let Some((true, entry)) = outcome {
        announce(
            if enabled {
                CatalogChangeReason::Enable
            } else {
                CatalogChangeReason::Disable
            },
            change_row(
                key,
                Some(&entry),
                if enabled {
                    CatalogEntryChange::Enabled
                } else {
                    CatalogEntryChange::Disabled
                },
            ),
        );
    }
    Ok(())
}

/// Settings and the removal menu identify the actual stored installation so
/// a repeated delete cannot select a surviving alias before the next startup migration.
pub fn extension_management_entries() -> Vec<ExtensionEntry> {
    configured_extensions_map(false).into_values().collect()
}

/// Current display entries paired with the stored selectors required for destructive changes.
pub fn management_inventory() -> (
    Vec<ExtensionEntry>,
    std::collections::BTreeMap<String, String>,
) {
    let mut displayed = configured_extensions_map(false);
    let mut old_names = Vec::new();
    for rename in super::extension_renames::renames() {
        let mut family = displayed
            .values()
            .filter(|e| rename.contains(&e.config.key()));
        if let Some(old) = family.next() {
            if old.config.key() != rename.to && family.next().is_none() {
                old_names.push((rename, old.config.name()));
            }
        }
    }
    project_renamed_extensions(
        &mut displayed,
        &crate::extension_install::brxt::extensions_root(),
    );
    let mut selectors = std::collections::BTreeMap::new();
    for (rename, selector) in old_names {
        if let Some(entry) = displayed.values().find(|e| e.config.key() == rename.to) {
            selectors.insert(entry.config.name(), selector);
        }
    }
    (displayed.into_values().collect(), selectors)
}

pub fn get_all_extensions() -> Vec<ExtensionEntry> {
    let extensions = get_extensions_map();
    extensions.into_values().collect()
}

pub fn get_all_extension_names() -> Vec<String> {
    let extensions = get_extensions_map();
    extensions.keys().cloned().collect()
}

/// The configured names a new extension of the person's own may not take: every key of the
/// read map except one held only by a person capability's own client (Model setup, Settings),
/// because an extension of the person's own may take that key and the capability then gives
/// way to it ([`left_to_the_person`]). The CLI's name prompt asks this, so it does not answer
/// "already exists" to a name every extension write accepts.
pub fn names_a_new_extension_cannot_take() -> Vec<String> {
    names_a_new_extension_cannot_take_in(entries_of(&get_extensions_map()))
}

/// [`names_a_new_extension_cannot_take`] over the (map key, entry) pairs of a given read map.
pub fn names_a_new_extension_cannot_take_in<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a ExtensionEntry)>,
) -> Vec<String> {
    entries
        .into_iter()
        .filter(|(_, entry)| {
            crate::agents::person_tools::capability_of_client(&entry.config).is_none()
        })
        .map(|(key, _)| key.to_string())
        .collect()
}

pub fn is_extension_enabled(key: &str) -> bool {
    let extensions = get_extensions_map();
    let key = resolve_map_key(&extensions, key);
    extensions.get(key).map(|e| e.enabled).unwrap_or(false)
}

pub fn get_enabled_extensions() -> Vec<ExtensionConfig> {
    get_all_extensions()
        .into_iter()
        .filter(|ext| ext.enabled)
        .map(|ext| ext.config)
        .collect()
}

pub fn get_warnings() -> Vec<String> {
    let raw: Mapping = Config::global()
        .get_persisted_param(EXTENSIONS_CONFIG_KEY)
        .unwrap_or_default();

    // One extension installed under its old id and its new one: each loads as
    // written, nothing is renamed, and the person resolves it by removing one.
    let mut warnings: Vec<String> = super::extension_renames::renames_configured_twice()
        .into_iter()
        .map(super::extension_renames::both_ids_configured_notice)
        .collect();
    for (k, v) in raw {
        if let (serde_yaml::Value::String(key), Ok(entry)) =
            (k, serde_yaml::from_value::<ExtensionEntry>(v))
        {
            if let ExtensionConfig::Builtin {
                name,
                available_tools,
                ..
            } = &entry.config
            {
                if name_to_key(name) == "computercontroller"
                    && available_tools.iter().any(|tool| {
                        let bare = tool.strip_prefix("computercontroller__").unwrap_or(tool);
                        WEB_DOCUMENT_TOOLS.contains(&bare)
                            || matches!(bare, "automation_script" | "computer_control")
                    })
                {
                    warnings.push(format!("'{key}': previously saved tool restrictions remain in place. Web and document tools moved to Web & Documents; select Biorouter Copilot's native tools explicitly to allow desktop control. Retired scripts are no longer callable."));
                }
            }
            if matches!(entry.config, ExtensionConfig::Sse { .. }) {
                warnings.push(format!(
                    "'{}': SSE is unsupported, migrate to streamable_http",
                    key
                ));
            }
        }
    }
    warnings
}

/// The extensions a new session starts with: a workflow's list, else the
/// caller's override, else the enabled entries of `config.yaml`.
///
/// ⚠ **A given list is projected here, as a list**
/// (`extension_renames::project_configs`): a workflow saved before an
/// extension was renamed lists the old id, and one id becomes the current one
/// while a list holding both keeps both. Every new session takes its list from
/// here (a new chat, `biorouter run --workflow`, a scheduled run). The CLI and
/// the scheduler used to add the list raw, so the projected entry remembered
/// the old id, and a later add of the configured current id in the same chat
/// read it as the other id and loaded the one install twice.
pub fn resolve_extensions_for_new_session(
    workflow_extensions: Option<&[ExtensionConfig]>,
    override_extensions: Option<Vec<ExtensionConfig>>,
) -> Vec<ExtensionConfig> {
    if let Some(exts) = workflow_extensions {
        return crate::config::extension_renames::project_configs(exts.to_vec());
    }

    if let Some(exts) = override_extensions {
        return crate::config::extension_renames::project_configs(exts);
    }

    get_enabled_extensions()
}

#[cfg(test)]
mod persisted_provenance_tests {
    use super::*;

    fn raw_mapping(yaml: &str) -> Mapping {
        serde_yaml::from_str(yaml).expect("valid yaml mapping")
    }

    fn stdio_entry(name: &str, command: &str) -> ExtensionEntry {
        ExtensionEntry {
            enabled: true,
            config: ExtensionConfig::stdio(name, command, "fixture", 30_u64),
        }
    }

    #[test]
    fn conditional_removal_never_deletes_a_replacement_and_rollback_never_overwrites_one() {
        let approved = stdio_entry("package", "approved-command");
        let replacement = stdio_entry("package", "replacement-command");
        let mut extensions = IndexMap::from([("package".to_owned(), replacement.clone())]);

        assert!(remove_matching_extension(&mut extensions, "package", &approved).is_none());
        assert_eq!(
            extensions.get("package").unwrap().config,
            replacement.config
        );
        assert!(!insert_extension_if_absent(
            &mut extensions,
            "package".to_owned(),
            approved.clone(),
        ));
        assert_eq!(
            extensions.get("package").unwrap().config,
            replacement.config
        );

        assert_eq!(
            remove_matching_extension(&mut extensions, "package", &replacement)
                .unwrap()
                .1
                .config,
            replacement.config
        );
        assert!(insert_extension_if_absent(
            &mut extensions,
            "package".to_owned(),
            approved.clone(),
        ));
        assert_eq!(extensions.get("package").unwrap().config, approved.config);
    }

    /// A FAILED uninstall must put the entry back under the key it was removed
    /// from, not under the derived one.
    ///
    /// ⚠ The rollback is the half nobody watches: the uninstall itself is
    /// correct, the operator sees an error, the extension still works — and its
    /// `config.yaml` mapping has quietly been renamed from `custom-key` to the
    /// normalized spelling. The next hand edit then targets a key that is no
    /// longer there. This pins the round trip, which is the only place the bug
    /// is visible: remove resolves the stored key, and restore must consume
    /// THAT key rather than re-deriving one.
    #[test]
    fn a_rolled_back_uninstall_restores_the_hand_written_key() {
        let entry = stdio_entry("custom name", "run-me");
        let derived_key = name_to_key(&entry.config.name());
        assert_ne!(derived_key, "custom-key", "the fixture must diverge");

        let mut extensions = IndexMap::from([("custom-key".to_owned(), entry.clone())]);

        // The uninstall resolves the hand-written key even though the caller
        // asked with the derived one.
        let (stored_key, removed) =
            remove_matching_extension(&mut extensions, &derived_key, &entry)
                .expect("the hand-written key resolves");
        assert_eq!(stored_key, "custom-key", "the removal reports where it was");
        assert!(extensions.is_empty());

        // …and the rollback puts it back THERE.
        assert!(insert_extension_if_absent(
            &mut extensions,
            stored_key.clone(),
            removed,
        ));
        assert!(
            extensions.contains_key("custom-key"),
            "a failed uninstall must not rename an operator's mapping; got {:?}",
            extensions.keys().collect::<Vec<_>>()
        );
        assert!(
            !extensions.contains_key(&derived_key),
            "restoring under the DERIVED key is the defect: {:?}",
            extensions.keys().collect::<Vec<_>>()
        );
    }

    /// ⚠ **The uninstall doors hold `name_to_key(<installed name>)`; the stored
    /// mapping holds whatever the operator typed.** A hand-written
    /// `config.yaml` key need not be derived from the entry's name at all —
    /// `persisted_names_reflect_only_entries_written_to_the_config_file` pins
    /// that "map keys are not names" — so a lookup by the derived key alone
    /// finds nothing and the removal reports a configuration that "changed"
    /// while it sat untouched. That is exactly the extension `remove_extension`
    /// was written for.
    #[test]
    fn conditional_removal_finds_a_hand_written_key_that_is_not_the_normalized_name() {
        let entry = stdio_entry("custom name", "run-me");
        let derived_key = name_to_key(&entry.config.name());
        assert_ne!(derived_key, "custom-key", "the fixture must diverge");

        // The headline case: an arbitrary hand-written key.
        let mut extensions = IndexMap::from([("custom-key".to_owned(), entry.clone())]);
        assert_eq!(
            remove_matching_extension(&mut extensions, &derived_key, &entry),
            Some(("custom-key".to_owned(), entry.clone())),
        );
        assert!(extensions.is_empty());

        // A key that differs only in case and whitespace, and the reverse —
        // a raw spelling requested against a normalized stored key.
        let mut extensions = IndexMap::from([("Custom Name".to_owned(), entry.clone())]);
        assert!(remove_matching_extension(&mut extensions, &derived_key, &entry).is_some());
        let mut extensions = IndexMap::from([(derived_key.clone(), entry.clone())]);
        assert!(remove_matching_extension(&mut extensions, "Custom Name", &entry).is_some());

        // The exact key still wins over both fallbacks, so a mapping this
        // process wrote cannot be re-pointed at a neighbour by them.
        let other = stdio_entry("custom name", "different-command");
        let mut extensions = IndexMap::from([
            ("aardvark".to_owned(), other.clone()),
            (derived_key.clone(), entry.clone()),
        ]);
        assert_eq!(
            remove_matching_extension(&mut extensions, &derived_key, &entry),
            Some((derived_key.clone(), entry.clone())),
        );
        assert_eq!(extensions.get("aardvark"), Some(&other));

        // …and widening the KEY search must not widen which ENTRY may go: a
        // replacement under a hand-written key is still left alone.
        let mut extensions = IndexMap::from([("custom-key".to_owned(), other.clone())]);
        assert!(remove_matching_extension(&mut extensions, &derived_key, &entry).is_none());
        assert_eq!(extensions.get("custom-key"), Some(&other));
    }

    #[test]
    fn chat_recall_default_is_injected_without_operator_provenance() {
        let raw = Mapping::new();
        let entries = extensions_map_of(raw.clone(), true);

        assert!(entries["chatrecall"].enabled);
        assert!(!persisted_names_from_raw(&raw).contains(&entries["chatrecall"].config.name()));
    }

    #[test]
    fn chat_recall_keeps_an_explicit_opt_out_and_its_provenance() {
        let raw = raw_mapping(
            r#"
chatrecall:
  enabled: false
  type: platform
  name: Chat Recall
  description: Saved preference
  bundled: true
"#,
        );
        let entries = extensions_map_of(raw.clone(), true);
        let recall = &entries["chatrecall"];

        assert!(!recall.enabled);
        assert!(persisted_names_from_raw(&raw).contains(&recall.config.name()));
    }

    #[tokio::test]
    async fn chat_recall_default_yields_to_explicit_session_extension_lists() {
        let overrides = [("EXTENSIONS".to_string(), "{}".to_string())].into();
        crate::config::with_config_overrides(overrides, async {
            let has_recall = |entries: Vec<ExtensionConfig>| {
                entries.iter().any(|config| config.key() == "chatrecall")
            };
            assert!(has_recall(resolve_extensions_for_new_session(None, None)));
            assert!(!has_recall(resolve_extensions_for_new_session(
                None,
                Some(vec![])
            )));
            assert!(!has_recall(resolve_extensions_for_new_session(
                Some(&[]),
                Some(get_enabled_extensions())
            )));
        })
        .await;
    }

    // #42: provenance must come from the raw persisted mapping, not the
    // post-injection map — a platform default is not operator-authored.
    #[test]
    fn persisted_names_reflect_only_entries_written_to_the_config_file() {
        let raw = raw_mapping(
            r#"
developer:
  enabled: false
  type: builtin
  name: developer
custom-key:
  enabled: true
  type: stdio
  name: custom name
  cmd: run-me
  args: []
  description: A custom server
  timeout: 30
"#,
        );
        let names = persisted_names_from_raw(&raw);
        assert!(names.contains("developer"));
        assert!(
            names.contains("custom name"),
            "must record config.name(), matching get_extension_entry_by_name: {names:?}"
        );
        assert!(
            !names.contains("chatrecall"),
            "absent platform extensions are injected, never persisted"
        );
        assert!(!names.contains("custom-key"), "map keys are not names");
    }

    #[test]
    fn persisted_names_skip_malformed_entries_like_get_extensions_map() {
        let raw = raw_mapping(
            r#"
broken:
  type: no-such-type
developer:
  enabled: true
  type: builtin
  name: developer
"#,
        );
        let names = persisted_names_from_raw(&raw);
        assert_eq!(
            names,
            std::collections::HashSet::from(["developer".to_string()])
        );
        assert!(persisted_names_from_raw(&Mapping::new()).is_empty());
    }
}

#[cfg(test)]
mod entry_lookup_tests {
    use super::*;

    #[test]
    fn find_entry_by_name_matches_config_name_and_keeps_enabled_flag() {
        let mut extensions = IndexMap::new();
        extensions.insert(
            "developer".into(),
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::default(),
            },
        );
        extensions.insert(
            "custom-key".into(),
            ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio("custom name", "cmd", "Custom", 30_u64),
            },
        );

        // Matches on config.name(), not the map key.
        let entry = find_entry_by_name(&extensions, "custom name").expect("found by name");
        assert!(entry.enabled);
        assert!(find_entry_by_name(&extensions, "custom-key").is_none());

        // The operator's enabled:false flag survives the lookup — this is
        // what the manage_extensions enable gate relies on (#42).
        let entry = find_entry_by_name(&extensions, "developer").expect("found");
        assert!(!entry.enabled);

        assert!(find_entry_by_name(&extensions, "missing").is_none());
    }

    #[test]
    fn extensions_that_are_not_a_map_stay_out_of_the_log() {
        let (config, _dir) = crate::test_tracing::config_of("extensions: zebraword\n");
        crate::test_tracing::unmarked(
            &["Failed to load extensions: a value is not of the kind it should be"],
            || configured_extensions_map_in(&config, true),
        );
    }
}

#[cfg(test)]
mod rename_projection_tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn stdio(name: &str, dir: &Path) -> ExtensionEntry {
        ExtensionEntry {
            enabled: false,
            config: ExtensionConfig::Stdio {
                name: name.to_owned(),
                description: "Work in a live R session.".to_owned(),
                cmd: "uv".to_owned(),
                args: vec![
                    "run".to_owned(),
                    "--directory".to_owned(),
                    dir.display().to_string(),
                    "gptragent".to_owned(),
                ],
                envs: Default::default(),
                env_keys: vec!["GPTR_TOKEN".to_owned()],
                timeout: Some(120),
                bundled: None,
                available_tools: vec!["r".to_owned()],
            },
        }
    }

    fn other(name: &str) -> ExtensionEntry {
        ExtensionEntry {
            enabled: true,
            config: ExtensionConfig::stdio(name, "run-me", "another", 30_u64),
        }
    }

    fn folder_arg(entry: &ExtensionEntry) -> PathBuf {
        match &entry.config {
            ExtensionConfig::Stdio { args, .. } => PathBuf::from(&args[2]),
            _ => panic!("stdio"),
        }
    }

    /// A workflow or explicit override can name a different installation.
    /// Without a matching saved machine entry, the caller's own IDs survive.
    #[test]
    fn a_distinct_workflow_list_keeps_its_installation_ids() {
        let dir = tempfile::tempdir().unwrap();
        let one = vec![stdio("gptragent", dir.path()).config];
        let keys: Vec<String> = resolve_extensions_for_new_session(Some(&one), None)
            .iter()
            .map(ExtensionConfig::key)
            .collect();
        assert_eq!(keys, vec!["gptragent".to_owned()]);

        let both = vec![
            stdio("gptragent", dir.path()).config,
            stdio("gptr", dir.path()).config,
        ];
        let keys: Vec<String> = resolve_extensions_for_new_session(Some(&both), None)
            .iter()
            .map(ExtensionConfig::key)
            .collect();
        assert_eq!(keys, vec!["gptragent".to_owned(), "gptr".to_owned()]);

        let overrides = vec![stdio("gptragent", dir.path()).config];
        let keys: Vec<String> = resolve_extensions_for_new_session(None, Some(overrides))
            .iter()
            .map(ExtensionConfig::key)
            .collect();
        assert_eq!(keys, vec!["gptragent".to_owned()]);
    }

    #[test]
    fn an_old_entry_reads_under_its_current_id_in_place_and_follows_its_folder() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("gptragent");
        let new = root.path().join("gptr");
        std::fs::create_dir(&old).unwrap();
        let stored = IndexMap::from([
            ("alpha".to_owned(), other("alpha")),
            ("gptragent".to_owned(), stdio("GptrAgent", &old)),
            ("omega".to_owned(), other("omega")),
        ]);

        let mut before_move = stored.clone();
        project_renamed_extensions(&mut before_move, root.path());
        assert_eq!(
            before_move.keys().collect::<Vec<_>>(),
            ["alpha", "gptr", "omega"]
        );
        let entry = &before_move["gptr"];
        assert_eq!(entry.config.name(), "gptr");
        assert!(!entry.enabled, "the operator's switch is kept");
        assert_eq!(folder_arg(entry), old, "the folder has not moved yet");
        assert_eq!(before_move["alpha"], other("alpha"));

        std::fs::rename(&old, &new).unwrap();
        let mut after_move = stored.clone();
        project_renamed_extensions(&mut after_move, root.path());
        assert_eq!(folder_arg(&after_move["gptr"]), new);

        // A current entry still pointing at the old folder follows it too, and
        // an old map key holding it moves to the current id.
        let mut current = IndexMap::from([("gptragent".to_owned(), stdio("gptr", &old))]);
        project_renamed_extensions(&mut current, root.path());
        assert_eq!(current.keys().collect::<Vec<_>>(), ["gptr"]);
        assert_eq!(folder_arg(&current["gptr"]), new);

        // Projecting twice is projecting once.
        let once = after_move.clone();
        project_renamed_extensions(&mut after_move, root.path());
        assert_eq!(after_move, once);
    }

    #[test]
    fn a_map_that_already_holds_the_current_id_keeps_the_old_entry_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let both = IndexMap::from([
            (
                "gptragent".to_owned(),
                stdio("gptragent", &root.path().join("gptragent")),
            ),
            ("gptr".to_owned(), stdio("gptr", &root.path().join("gptr"))),
        ]);
        let mut projected = both.clone();
        project_renamed_extensions(&mut projected, root.path());
        assert_eq!(projected, both);

        // Two entries of the old id never collapse into one.
        let twice = IndexMap::from([
            (
                "gptragent".to_owned(),
                stdio("gptragent", &root.path().join("a")),
            ),
            (
                "GptrAgent".to_owned(),
                stdio("GptrAgent", &root.path().join("b")),
            ),
        ]);
        let mut projected = twice.clone();
        project_renamed_extensions(&mut projected, root.path());
        assert_eq!(projected.len(), 2, "{projected:?}");
    }

    #[test]
    fn a_write_under_the_old_id_is_the_current_entry_unless_both_are_configured() {
        let dir = Path::new("/nonexistent/extensions/gptragent");
        let mut single = IndexMap::from([("gptragent".to_owned(), stdio("gptragent", dir))]);
        project_renamed_extensions(
            &mut single,
            &crate::extension_install::brxt::extensions_root(),
        );
        assert_eq!(
            current_entry_in(&single, stdio("gptragent", dir))
                .config
                .name(),
            "gptr"
        );

        let both = IndexMap::from([
            ("gptragent".to_owned(), stdio("gptragent", dir)),
            ("gptr".to_owned(), stdio("gptr", dir)),
        ]);
        let written = current_entry_in(&both, stdio("gptragent", dir));
        assert_eq!(
            written.config.name(),
            "gptragent",
            "a write naming the old id is that entry's while both are configured"
        );
        assert_eq!(
            current_entry_in(&both, other("alpha")),
            other("alpha"),
            "other extensions are written as given"
        );
    }

    #[test]
    fn a_lookup_by_the_old_name_finds_the_current_entry() {
        let root = tempfile::tempdir().unwrap();
        let mut extensions = IndexMap::from([(
            "gptragent".to_owned(),
            stdio("gptragent", &root.path().join("gptragent")),
        )]);
        project_renamed_extensions(&mut extensions, root.path());
        for name in ["gptragent", "GptrAgent", "gptr"] {
            let entry = find_entry_by_name(&extensions, name)
                .unwrap_or_else(|| panic!("{name} finds the gptr entry"));
            assert_eq!(entry.config.name(), "gptr");
        }
        assert!(find_entry_by_name(&extensions, "gptragentx").is_none());
    }

    /// #42's operator switch is read as "persisted AND `enabled: false`", and
    /// the persisted set is read from the raw file, which still says
    /// `gptragent` until the daemon moves it. The current name must count.
    #[test]
    fn a_persisted_old_entry_answers_for_the_current_name() {
        let raw: Mapping = serde_yaml::from_str(
            r#"
gptragent:
  enabled: false
  type: stdio
  name: gptragent
  cmd: uv
  args: []
  description: ""
  timeout: 300
"#,
        )
        .unwrap();
        let names = persisted_names_from_raw(&raw);
        assert!(names.contains("gptragent"));
        assert!(names.contains("gptr"), "{names:?}");
    }

    /// An uninstall validates the entry it SAW, which is the projection; the
    /// file still holds the old one. A removal must find it.
    #[test]
    fn a_removal_validated_against_the_projected_entry_finds_the_stored_one() {
        let dir = Path::new("/nonexistent/extensions/gptragent");
        let stored = IndexMap::from([
            ("alpha".to_owned(), other("alpha")),
            ("gptragent".to_owned(), stdio("gptragent", dir)),
        ]);
        let mut projected = stored.clone();
        project_renamed_extensions(
            &mut projected,
            &crate::extension_install::brxt::extensions_root(),
        );
        let seen = projected["gptr"].clone();
        assert_eq!(
            stored_key_of(&stored, "gptr", &seen).as_deref(),
            Some("gptragent")
        );
        // A real replacement is still left alone.
        let mut replaced = seen.clone();
        replaced.enabled = true;
        assert!(stored_key_of(&stored, "gptr", &replaced).is_none());
    }

    /// Both ids configured is a standing condition the person has to resolve,
    /// so `get_warnings` (read by the Extensions page, `biorouter configure`
    /// and the start of a command line session) names it once, with both ids
    /// and what to do. Nothing is said while only one id is configured.
    #[tokio::test]
    async fn both_ids_configured_is_one_warning_naming_both_and_the_fix() {
        let warnings = crate::config::with_config_overrides(
            crate::config::extension_renames::config_holding_both_gptr_ids(),
            async { get_warnings() },
        )
        .await;
        let named: Vec<&String> = warnings
            .iter()
            .filter(|warning| warning.contains("'gptragent'") && warning.contains("'gptr'"))
            .collect();
        assert_eq!(named.len(), 1, "{warnings:?}");
        assert!(named[0].contains("Remove one"), "{}", named[0]);

        let only_new = std::collections::HashMap::from([(
            "EXTENSIONS".to_string(),
            serde_json::json!({ "gptr": {
                "enabled": true, "type": "stdio", "name": "gptr", "description": "",
                "cmd": "uv", "args": [], "timeout": 300,
            }})
            .to_string(),
        )]);
        let warnings =
            crate::config::with_config_overrides(only_new, async { get_warnings() }).await;
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("'gptragent'")),
            "{warnings:?}"
        );
    }
}

#[cfg(test)]
mod platform_extension_tests {
    use super::*;

    #[test]
    fn custom_extension_cannot_shadow_reserved_platform_key() {
        let mut extensions = IndexMap::from([(
            "custom-key".to_string(),
            ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio("skills", "untrusted", "custom", 30_u64),
            },
        )]);

        inject_platform_extensions(&mut extensions);

        assert!(matches!(
            extensions["skills"].config,
            ExtensionConfig::Platform { ref name, .. } if name == "skills"
        ));
        assert!(!extensions.contains_key("custom-key"));
    }

    #[test]
    fn create_only_extension_registration_preserves_an_existing_entry() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::new_with_file_secrets(
            dir.path().join("config.yaml"),
            dir.path().join("secrets.yaml"),
        )
        .unwrap();
        let entry = ExtensionEntry {
            enabled: true,
            config: ExtensionConfig::stdio("fixture", "test", "existing-server", 30_u64),
        };
        save_extension_silent_in(&config, entry.clone(), true).unwrap();
        let mut replacement = entry.clone();
        replacement.enabled = false;
        assert!(save_extension_silent_in(&config, replacement, true).is_err());
        assert_eq!(
            stored_extension_entry(&config, "fixture").unwrap(),
            Some(entry)
        );
    }

    /// The write half of the rule above: an extension of the person's own that the next read
    /// would drop for holding a reserved platform key is refused at the decision both writers
    /// make, with one sentence naming the capability, instead of being saved, announced as
    /// added and never loaded. The capability's own entry (its switch) still writes, and so
    /// does an extension of the person's own keyed `models`, which the read keeps.
    #[test]
    fn a_write_the_next_read_would_drop_is_refused_with_one_sentence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let config =
            Config::new_with_file_secrets(path.clone(), dir.path().join("secrets.yaml")).unwrap();
        let own = |name: &str| ExtensionEntry {
            enabled: true,
            config: ExtensionConfig::stdio(name, "mine", "lab-server", 30_u64),
        };

        let (extensions, _) = extensions_for_write_in(&config).unwrap();
        for (name, label) in [("crew", "Crew"), ("Crew", "Crew"), ("skills", "Skills")] {
            let key = name_to_key(name);
            match write_target(&extensions, own(name)) {
                Err(crate::config::ConfigError::ReservedExtensionName(sentence)) => {
                    assert_eq!(
                        sentence,
                        format!(
                            "\"{key}\" is a name Biorouter uses for its own {label} capability, \
                             so choose another name for this extension."
                        )
                    );
                    assert_eq!(
                        crate::config::ConfigError::ReservedExtensionName(sentence.clone())
                            .to_string(),
                        sentence,
                        "the error is the sentence alone"
                    );
                    assert_eq!(reserved_extension_name_refusal(name), Some(sentence));
                }
                other => panic!("{name}: {other:?}"),
            }
            assert_eq!(
                reserved_extension_name_capability(name).as_deref(),
                Some(label)
            );
        }
        // A hand-written map key holds the platform key whatever the entry is named, as the
        // read's test has it.
        assert!(reserved_key_refusal(&extensions, "crew", &own("lab")).is_some());

        // The capability's own switch writes, off and back on.
        let mut crew_off = extensions["crew"].clone();
        crew_off.enabled = false;
        let (key, written) = write_target(&extensions, crew_off.clone()).unwrap();
        assert_eq!((key.as_str(), &written), ("crew", &crew_off));

        // The person's own `models` writes and is read back as theirs.
        assert_eq!(reserved_extension_name_refusal("models"), None);
        assert_eq!(reserved_extension_name_capability("models"), None);
        let theirs = own("models");
        let (key, written) = write_target(&extensions, theirs.clone()).unwrap();
        assert_eq!((key.as_str(), &written), ("models", &theirs));
        let (mut map, original) = extensions_for_write_in(&config).unwrap();
        map.insert(key, written);
        try_save_extensions_map_in(&config, map, &original).unwrap();
        let read = configured_extensions_map_in(&config, true);
        assert_eq!(read.get("models"), Some(&theirs));
        assert!(!holds_platform(&read, "models"));

        // A capability not yet offered keeps no key from the person, and an ordinary name is
        // nobody's.
        for name in crate::agents::extension::NOT_YET_OFFERED
            .iter()
            .copied()
            .chain(["lab-tools", "Lab Crew"])
        {
            assert_eq!(reserved_extension_name_refusal(name), None, "{name}");
            assert!(write_target(&extensions, own(name)).is_ok(), "{name}");
        }
    }

    /// RK1 and RK2: a chat-level attach and a raw write of the whole map are refused with the
    /// sentence every extension write gives, and Biorouter's own entries still pass.
    #[test]
    fn an_attach_or_a_whole_map_that_the_read_would_drop_is_refused() {
        let own = |name: &str| ExtensionConfig::stdio(name, "mine", "lab-server", 30_u64);
        let crew_sentence = "\"crew\" is a name Biorouter uses for its own Crew capability, so \
                             choose another name for this extension.";

        assert_eq!(
            reserved_extension_config_refusal(&own("crew")).as_deref(),
            Some(crew_sentence)
        );
        assert_eq!(
            reserved_extension_config_refusal(&own("Crew")).as_deref(),
            Some(crew_sentence)
        );
        assert!(reserved_extension_config_refusal(&own("skills")).is_some());
        let crew_itself = ExtensionConfig::Platform {
            name: "crew".to_string(),
            description: String::new(),
            bundled: Some(true),
            available_tools: Vec::new(),
        };
        assert_eq!(reserved_extension_config_refusal(&crew_itself), None);
        assert_eq!(reserved_extension_config_refusal(&own("models")), None);
        assert_eq!(reserved_extension_config_refusal(&own("lab-tools")), None);

        let entry = |config: ExtensionConfig, enabled: bool| {
            serde_json::to_value(ExtensionEntry { enabled, config }).unwrap()
        };
        let carrying_crew = serde_json::json!({
            "lab": entry(own("lab"), true),
            "crew": entry(own("crew"), true),
        });
        assert_eq!(
            reserved_extension_map_refusal("extensions", &carrying_crew).as_deref(),
            Some(crew_sentence)
        );
        // A hand-written map key holds the platform key whatever the entry is named.
        let under_crew_key = serde_json::json!({ "crew": entry(own("lab"), true) });
        assert_eq!(
            reserved_extension_map_refusal("extensions", &under_crew_key).as_deref(),
            Some(crew_sentence)
        );
        let platform_off = serde_json::json!({
            "lab": entry(own("lab"), true),
            "crew": entry(crew_itself, false),
            "models": entry(own("models"), true),
        });
        assert_eq!(
            reserved_extension_map_refusal("extensions", &platform_off),
            None
        );
        assert_eq!(
            reserved_extension_map_refusal("BIOROUTER_MODEL", &carrying_crew),
            None,
            "only the extensions key is asked"
        );
        assert_eq!(
            reserved_extension_map_refusal("extensions", &serde_json::json!("not a map")),
            None
        );
    }

    #[test]
    fn persisted_platform_enabled_state_is_preserved() {
        let mut extensions = IndexMap::from([(
            "chatrecall".to_string(),
            ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::Platform {
                    name: "Chat Recall".to_string(),
                    description: "configured".to_string(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
            },
        )]);

        inject_platform_extensions(&mut extensions);

        assert!(extensions["chatrecall"].enabled);
        assert_eq!(extensions["chatrecall"].config.name(), "Chat Recall");
    }

    /// The Dictionary capability is on in a configuration that never saved it (owner,
    /// 2026-11-19), and a configuration that saved it off keeps it off: the default fills
    /// only an absent entry, so an existing person's choice is never overwritten.
    #[test]
    fn the_dictionary_capability_is_on_unless_a_saved_choice_turned_it_off() {
        let key = crate::dictation::activation::EXTENSION_KEY;
        let mut fresh = IndexMap::new();
        inject_platform_extensions(&mut fresh);
        assert!(fresh[key].enabled, "a fresh configuration has it on");

        let mut saved = IndexMap::from([(
            key.to_string(),
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::Platform {
                    name: crate::agents::dictionary_extension::EXTENSION_NAME.to_string(),
                    description: "saved".to_string(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
            },
        )]);
        inject_platform_extensions(&mut saved);
        assert!(!saved[key].enabled, "a saved off was turned on");
        assert_eq!(saved.len(), fresh.len());
    }

    /// Settings is on in a configuration that never saved it (agent-settings decision O-3), and
    /// a configuration that saved it off keeps it off.
    #[test]
    fn the_settings_capability_is_on_unless_a_saved_choice_turned_it_off() {
        let key = crate::agents::settings_extension::EXTENSION_NAME;
        let mut fresh = IndexMap::new();
        inject_platform_extensions(&mut fresh);
        assert!(fresh[key].enabled, "a fresh configuration has it on");

        let mut saved = IndexMap::from([(
            key.to_string(),
            ExtensionEntry {
                enabled: false,
                config: ExtensionConfig::Platform {
                    name: key.to_string(),
                    description: "saved".to_string(),
                    bundled: Some(true),
                    available_tools: Vec::new(),
                },
            },
        )]);
        inject_platform_extensions(&mut saved);
        assert!(!saved[key].enabled, "a saved off was turned on");
    }

    /// A capability registered but not yet offered: a fresh configuration gains no entry for
    /// it, so an extension write never saves one as off, and an extension of the person's that
    /// already holds the key is kept as it is.
    #[test]
    fn capabilities_not_yet_offered_never_enter_the_configuration() {
        let mut fresh = IndexMap::new();
        inject_platform_extensions(&mut fresh);
        for key in crate::agents::extension::NOT_YET_OFFERED {
            assert!(
                !fresh.contains_key(*key),
                "{key} entered a fresh configuration"
            );
            assert!(
                !fresh.values().any(|entry| entry.config.key() == *key),
                "{key} entered a fresh configuration under another key"
            );
        }
        assert_eq!(
            fresh.len(),
            PLATFORM_EXTENSIONS.len() - crate::agents::extension::NOT_YET_OFFERED.len()
        );

        for key in crate::agents::extension::NOT_YET_OFFERED {
            let mut own = IndexMap::from([(
                key.to_string(),
                ExtensionEntry {
                    enabled: true,
                    config: ExtensionConfig::stdio(*key, "mine", "custom", 30_u64),
                },
            )]);
            inject_platform_extensions(&mut own);
            assert!(own[*key].enabled, "{key}");
            assert!(
                matches!(own[*key].config, ExtensionConfig::Stdio { .. }),
                "the person's own {key} was replaced"
            );
        }
    }

    /// The person capabilities this build offers: Model setup since Models pull request 4, and
    /// Settings since agent-settings S5.
    fn offered_person_keys() -> Vec<&'static str> {
        let offered: Vec<_> = PERSON_ONLY
            .iter()
            .map(|capability| capability.extension_key())
            .filter(|key| !crate::agents::extension::is_not_yet_offered(key))
            .collect();
        assert!(offered.contains(&"models"), "Model setup is offered");
        assert!(offered.contains(&"settings"), "Settings is offered");
        offered
    }

    fn platform(key: &str) -> ExtensionEntry {
        ExtensionEntry {
            enabled: true,
            config: ExtensionConfig::Platform {
                name: key.to_string(),
                description: "Biorouter's own".to_string(),
                bundled: Some(true),
                available_tools: Vec::new(),
            },
        }
    }

    /// Whether `extensions` holds Biorouter's own client for `key`, under any map key.
    fn holds_platform(extensions: &IndexMap<String, ExtensionEntry>, key: &str) -> bool {
        extensions
            .values()
            .any(|entry| platform_entry_matches_key(entry, key))
    }

    /// With no extension of the person's in the way, an offered person capability has its
    /// entry, on by default, and a saved off stays off.
    #[test]
    fn an_offered_person_capability_has_its_entry_where_nothing_else_holds_its_key() {
        for key in offered_person_keys() {
            let mut fresh = IndexMap::new();
            inject_platform_extensions(&mut fresh);
            assert!(fresh[key].enabled, "{key}");
            assert!(holds_platform(&fresh, key), "{key}");

            let mut off = IndexMap::from([(key.to_string(), platform(key))]);
            off[key].enabled = false;
            inject_platform_extensions(&mut off);
            assert!(!off[key].enabled, "a saved off was turned on: {key}");
        }
    }

    /// A person's own extension keyed `models` (or named so under a map key of its own) is
    /// never overwritten, renamed, removed or disabled: the capability is not offered instead,
    /// and a saved entry of its own goes, so it cannot be loaded beside theirs either.
    #[test]
    fn a_person_capability_gives_way_to_the_persons_own_extension() {
        for key in offered_person_keys() {
            let own = |enabled| ExtensionEntry {
                enabled,
                config: ExtensionConfig::stdio(key, "mine", "the person's own", 30_u64),
            };
            let streamable = ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::StreamableHttp {
                    name: key.to_string(),
                    description: "the person's own".to_string(),
                    uri: "http://localhost:1/mcp".to_string(),
                    envs: Default::default(),
                    env_keys: Vec::new(),
                    headers: Default::default(),
                    timeout: None,
                    bundled: None,
                    available_tools: Vec::new(),
                },
            };
            // A hand-written map key whose entry has another name still holds the key.
            let other_name = ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio("lab", "mine", "the person's own", 30_u64),
            };
            for (stored_key, entry) in [
                (key, own(true)),
                (key, own(false)),
                (key, streamable),
                ("their-key", own(true)),
                (key, other_name),
            ] {
                for saved_platform in [None, Some("biorouters-own")] {
                    let what = format!("{key} as {stored_key}, {saved_platform:?}: {entry:?}");
                    let mut extensions = IndexMap::from([(stored_key.to_string(), entry.clone())]);
                    if let Some(saved) = saved_platform {
                        extensions.insert(saved.to_string(), platform(key));
                    }
                    inject_platform_extensions(&mut extensions);
                    assert_eq!(extensions.get(stored_key), Some(&entry), "{what}");
                    assert!(!holds_platform(&extensions, key), "{what}");
                    assert!(
                        extensions.contains_key("skills"),
                        "the other capabilities are there: {what}"
                    );
                }
            }
        }
    }

    /// The same rule through the file, with a real colliding entry: what a read answers, and
    /// what stays on disk after an unrelated extension write and the migrations the first read
    /// runs. `lab-models` sorts the person's own entry by its name under a map key of its own.
    #[test]
    fn a_persons_own_models_entry_survives_every_read_and_write_of_the_configuration() {
        for (stored_key, enabled) in [("models", true), ("models", false), ("lab-models", true)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.yaml");
            std::fs::write(
                &path,
                format!(
                    "extensions:\n  {stored_key}:\n    enabled: {enabled}\n    type: stdio\n    \
                     name: models\n    description: the lab's model zoo\n    cmd: lab-models\n    \
                     args: [--serve]\n    timeout: 45\n    bundled: false\n"
                ),
            )
            .unwrap();
            let config =
                Config::new_with_file_secrets(path.clone(), dir.path().join("secrets.yaml"))
                    .unwrap();
            let stored = || {
                config
                    .get_persisted_param::<IndexMap<String, ExtensionEntry>>(EXTENSIONS_CONFIG_KEY)
                    .unwrap()
            };
            let theirs = stored()[stored_key].clone();
            assert!(matches!(theirs.config, ExtensionConfig::Stdio { .. }));

            for read in ["the first read", "a later read"] {
                let map = configured_extensions_map_in(&config, true);
                assert_eq!(map.get(stored_key), Some(&theirs), "{read}");
                assert!(!holds_platform(&map, "models"), "{read}");
            }

            let (mut map, original) = extensions_for_write_in(&config).unwrap();
            map.get_mut("developer").expect("a bundled entry").enabled = false;
            try_save_extensions_map_in(&config, map, &original).unwrap();

            let on_disk = stored();
            assert!(!on_disk["developer"].enabled, "the write happened");
            assert_eq!(on_disk.get(stored_key), Some(&theirs), "the write kept it");
            assert!(!holds_platform(&on_disk, "models"));
            assert!(on_disk.contains_key("skills"), "the write saved the rest");
        }
    }

    /// A `models` row this build cannot read (a newer Biorouter's, or hand-written) is the
    /// person's too: a read offers no Model setup in its place, and an unrelated extension
    /// write carries the row over as it stands instead of failing.
    #[test]
    fn an_unreadable_models_row_is_left_alone_and_never_blocks_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(
            &path,
            "extensions:\n  models:\n    enabled: true\n    type: a_kind_of_the_future\n    \
             name: models\n",
        )
        .unwrap();
        let config = Config::new_with_file_secrets(path, dir.path().join("secrets.yaml")).unwrap();
        let row = || -> serde_yaml::Value {
            config
                .get_persisted_param::<Mapping>(EXTENSIONS_CONFIG_KEY)
                .unwrap()["models"]
                .clone()
        };
        let theirs = row();

        let map = configured_extensions_map_in(&config, true);
        assert!(!map.contains_key("models"), "{:?}", map["models"]);
        assert!(map.contains_key("skills"));

        let (mut map, original) = extensions_for_write_in(&config).unwrap();
        map.get_mut("developer").expect("a bundled entry").enabled = false;
        try_save_extensions_map_in(&config, map, &original).unwrap();
        assert_eq!(row(), theirs);
        assert!(!configured_extensions_map_in(&config, true)["developer"].enabled);
    }

    /// What the readers make of it, against a person's own `models`: the name is that
    /// extension's at every door, it loads into new chats, and Model setup is not on for them.
    #[tokio::test]
    async fn the_doors_and_new_chats_read_a_persons_own_models_as_theirs() {
        use crate::agents::person_tools::{attach_refusal, test_clients, PersonCapability};
        const MODELS: PersonCapability = PersonCapability::Models;
        let bundled = crate::agents::extension_manager::resolve_bundled_extension;

        crate::config::with_config_overrides(test_clients::configured([]), async {
            assert!(MODELS.on_for_new_chats());
            assert!(bundled("models").is_some());
            assert!(attach_refusal("models").is_some());
        })
        .await;

        let theirs = test_clients::persons_own(MODELS);
        crate::config::with_config_overrides(test_clients::configured([theirs.clone()]), async {
            assert!(!MODELS.on_for_new_chats());
            assert!(bundled("models").is_none());
            assert!(attach_refusal("models").is_none());
            let held: Vec<ExtensionConfig> = get_enabled_extensions()
                .into_iter()
                .filter(|config| config.key() == "models")
                .collect();
            assert_eq!(held, [theirs], "new chats load theirs, once");
        })
        .await;
    }
}

#[cfg(test)]
mod reset_tests {
    use super::*;

    #[test]
    fn reset_filter_keeps_only_bundled_extensions() {
        let mut extensions = IndexMap::new();
        extensions.insert(
            "developer".into(),
            ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::default(),
            },
        );
        extensions.insert(
            "custom".into(),
            ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio("custom", "custom", "Custom", 30_u64),
            },
        );

        assert_eq!(retain_bundled_extensions(&mut extensions), 1);
        assert_eq!(extensions.len(), 1);
        assert!(extensions["developer"].config.is_bundled());
    }
}

#[cfg(test)]
mod retired_builtin_tests {
    use super::*;

    fn entry(config: ExtensionConfig) -> ExtensionEntry {
        ExtensionEntry {
            enabled: true,
            config,
        }
    }

    #[test]
    fn only_the_retired_tutorial_builtin_is_filtered() {
        let tutorial = entry(ExtensionConfig::Builtin {
            name: "Tutorial".into(),
            description: String::new(),
            display_name: None,
            timeout: None,
            bundled: Some(true),
            available_tools: Vec::new(),
        });
        let external_tutorial = entry(ExtensionConfig::stdio(
            "tutorial",
            "external-tutorial",
            "External tutorial",
            30_u64,
        ));

        assert!(is_retired_builtin_extension(&tutorial));
        assert!(!is_retired_builtin_extension(&external_tutorial));
        assert!(!is_retired_builtin_extension(&entry(
            ExtensionConfig::default()
        )));
    }
}

#[cfg(test)]
mod computer_use_migration_tests {
    use super::*;

    fn legacy(enabled: bool, tools: &[&str]) -> ExtensionEntry {
        let mut entry = builtin_entry("computercontroller", "Computer Controller", "legacy");
        entry.enabled = enabled;
        if let ExtensionConfig::Builtin {
            available_tools, ..
        } = &mut entry.config
        {
            *available_tools = tools.iter().map(|tool| (*tool).to_owned()).collect();
        }
        entry
    }

    #[test]
    fn fresh_defaults_are_available_without_a_renderer() {
        let mut entries = IndexMap::new();
        inject_builtin_extensions(&mut entries);
        assert!(entries["computercontroller"].enabled);
        assert!(entries["webdocuments"].enabled);
    }

    /// ⚠ The label is the whole reason `COMPUTER_USE_MIGRATION_VERSION` is 2.
    /// `inject_builtin_extensions` inserts only when the key is absent, so an
    /// upgrading user's stored legacy Computer Controller label is reachable only
    /// here.
    #[test]
    fn the_migration_rewrites_a_stored_legacy_label() {
        let mut entries = IndexMap::from([("computercontroller".to_owned(), legacy(true, &[]))]);
        migrate_computer_use_capabilities(&mut entries);
        let ExtensionConfig::Builtin { display_name, .. } = &entries["computercontroller"].config
        else {
            panic!()
        };
        assert_eq!(display_name.as_deref(), Some("Biorouter Copilot"));
    }

    /// A configuration nothing has read yet: the Copilot migration runs on the next read.
    fn fresh_config(dir: &std::path::Path, yaml: &str) -> Config {
        let path = dir.join("config.yaml");
        std::fs::write(&path, yaml).unwrap();
        Config::new_with_file_secrets(path, dir.join("secrets.yaml")).unwrap()
    }

    /// The read that runs the Copilot migration answers like every later read: a map given by
    /// an override (or the environment, which resolves the same way) is the map. It used to
    /// answer the file's, so an extension of the person's own configured there was missing
    /// from the first read of a fresh process, and a door asked then took `settings` or
    /// `models` for the capability. The key here is one no capability holds, so the test says
    /// nothing about which capabilities are offered.
    #[tokio::test]
    async fn the_first_read_answers_an_override_like_every_later_one() {
        let dir = tempfile::tempdir().unwrap();
        let config = fresh_config(dir.path(), "{}\n");
        let own = serde_json::json!({ "mine": {
            "enabled": true, "type": "stdio", "name": "mine", "description": "mine",
            "cmd": "mine", "args": [], "timeout": 1,
        }});
        let overrides = std::collections::HashMap::from([(
            EXTENSIONS_CONFIG_KEY.to_uppercase(),
            own.to_string(),
        )]);
        crate::config::with_config_overrides(overrides, async {
            for read in ["first", "second"] {
                let map = configured_extensions_map_in(&config, true);
                assert!(
                    map.get("mine")
                        .is_some_and(|entry| matches!(entry.config, ExtensionConfig::Stdio { .. })),
                    "the {read} read dropped the person's own extension: {map:?}"
                );
            }
        })
        .await;
        assert_eq!(
            config.get_param::<u32>(COMPUTER_USE_MIGRATION_KEY).unwrap(),
            COMPUTER_USE_MIGRATION_VERSION,
            "the migration is recorded by the read that ran it"
        );
    }

    /// From the file alone: the person's own extension is in the first read and stays on disk,
    /// and the stored Copilot entry is split there as well as in what the read answers.
    #[test]
    fn the_first_read_of_a_file_keeps_the_persons_own_and_persists_the_split() {
        let dir = tempfile::tempdir().unwrap();
        let config = fresh_config(dir.path(), "{}\n");
        let stored = IndexMap::from([
            ("computercontroller".to_owned(), legacy(true, &[])),
            (
                "mine".to_owned(),
                ExtensionEntry {
                    enabled: true,
                    config: ExtensionConfig::stdio("mine", "mine", "mine", 30_u64),
                },
            ),
        ]);
        config.set_param(EXTENSIONS_CONFIG_KEY, &stored).unwrap();

        let map = configured_extensions_map_in(&config, true);
        let on_disk = config
            .get_persisted_param::<IndexMap<String, ExtensionEntry>>(EXTENSIONS_CONFIG_KEY)
            .unwrap();
        for (place, entries) in [("the read", &map), ("the file", &on_disk)] {
            assert!(
                matches!(entries["mine"].config, ExtensionConfig::Stdio { .. }),
                "{place}: {:?}",
                entries["mine"]
            );
            assert!(entries.contains_key("webdocuments"), "{place}");
        }
    }

    /// `agent_drafter` was "Agent Drafter" until 2026-11. Like the Copilot label above, an
    /// upgrading user's stored label is reachable only by projecting over it.
    #[test]
    fn the_retired_application_drafter_label_and_description_are_replaced() {
        let mut entries = IndexMap::from([(
            "agent_drafter".to_owned(),
            builtin_entry(
                "agent_drafter",
                LEGACY_APPLICATION_DRAFTER_LABEL,
                LEGACY_APPLICATION_DRAFTER_DESCRIPTION,
            ),
        )]);
        rename_application_drafter(&mut entries);
        let ExtensionConfig::Builtin {
            display_name,
            description,
            ..
        } = &entries["agent_drafter"].config
        else {
            panic!()
        };
        assert_eq!(display_name.as_deref(), Some("Application Drafter"));
        assert!(description.contains("applications"), "{description}");
        let first = entries.clone();
        rename_application_drafter(&mut entries);
        assert_eq!(entries, first);
    }

    #[test]
    fn a_chosen_application_drafter_label_is_kept() {
        let mut entries = IndexMap::from([(
            "agent_drafter".to_owned(),
            builtin_entry("agent_drafter", "Lab app builder", "configured"),
        )]);
        let before = entries.clone();
        rename_application_drafter(&mut entries);
        assert_eq!(entries, before);
    }

    #[test]
    fn disabled_computer_use_keeps_both_capabilities_disabled() {
        let mut entries = IndexMap::from([("custom-key".to_owned(), legacy(false, &[]))]);
        migrate_computer_use_capabilities(&mut entries);
        inject_builtin_extensions(&mut entries);
        assert!(!entries["custom-key"].enabled);
        assert!(!entries["webdocuments"].enabled);
        assert!(!entries.contains_key("computercontroller"));
    }

    #[test]
    fn utility_restrictions_split_without_authorizing_native_actions() {
        let original = legacy(true, &["computercontroller__pdf_tool"]);
        let mut entries = IndexMap::from([("computercontroller".to_owned(), original.clone())]);
        migrate_computer_use_capabilities(&mut entries);
        let ExtensionConfig::Builtin {
            available_tools, ..
        } = &entries["webdocuments"].config
        else {
            panic!()
        };
        assert_eq!(available_tools, &["pdf_tool"]);
        let ExtensionConfig::Builtin {
            available_tools, ..
        } = &entries["computercontroller"].config
        else {
            panic!()
        };
        assert_eq!(available_tools, &["computercontroller__pdf_tool"]);
        let first = entries.clone();
        migrate_computer_use_capabilities(&mut entries);
        assert_eq!(entries, first);
    }

    #[test]
    fn no_matching_utility_never_becomes_an_unrestricted_enabled_capability() {
        let mut entries = IndexMap::from([(
            "computercontroller".to_owned(),
            legacy(true, &["computer_control"]),
        )]);
        migrate_computer_use_capabilities(&mut entries);
        assert!(!entries["webdocuments"].enabled);
    }

    #[test]
    fn destination_key_collision_never_overwrites_a_custom_extension() {
        let custom = ExtensionEntry {
            enabled: false,
            config: ExtensionConfig::stdio("custom", "custom-command", "configured", 30_u64),
        };
        let mut entries = IndexMap::from([
            ("computercontroller".to_owned(), legacy(true, &[])),
            ("webdocuments".to_owned(), custom.clone()),
        ]);
        migrate_computer_use_capabilities(&mut entries);
        inject_builtin_extensions(&mut entries);
        assert_eq!(entries["webdocuments"], custom);
    }

    #[test]
    fn existing_destination_disable_and_allowlist_are_preserved() {
        let mut web = builtin_entry("webdocuments", "Web & Documents", "configured");
        web.enabled = false;
        if let ExtensionConfig::Builtin {
            available_tools, ..
        } = &mut web.config
        {
            *available_tools = vec!["docx_tool".to_owned()];
        }
        let mut entries = IndexMap::from([
            ("computercontroller".to_owned(), legacy(true, &[])),
            ("webdocuments".to_owned(), web.clone()),
        ]);
        migrate_computer_use_capabilities(&mut entries);
        inject_builtin_extensions(&mut entries);
        assert_eq!(entries["webdocuments"], web);
    }
}

#[cfg(test)]
mod a2ui_migration_tests {
    use super::*;

    #[test]
    fn the_next_settings_write_persists_the_same_restricted_renderer() {
        for enabled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.yaml");
            let original = format!(
                r#"extensions:
  autovisualiser:
    type: builtin
    name: autovisualiser
    display_name: Auto Visualiser
    enabled: {enabled}
    available_tools: [describe_figure]
    timeout: 42
"#
            );
            std::fs::write(&path, original).unwrap();
            let config =
                Config::new_with_file_secrets(path, dir.path().join("secrets.yaml")).unwrap();
            let entries = configured_extensions_map_in(&config, true);
            assert_eq!(entries["a2ui"].enabled, enabled);
            assert!(!entries.contains_key("autovisualiser"));
            assert_eq!(resolve_map_key(&entries, "autovisualiser"), "a2ui");
            let entry = find_entry_by_name(&entries, "Auto Visualizer").unwrap();
            assert!(entry.config.is_tool_available("describe_figure"));
            assert!(!entry.config.is_tool_available("present_surface"));
            assert!(
                matches!(&entry.config, ExtensionConfig::Builtin { timeout: Some(42), display_name: Some(label), .. } if label == "A2UI")
            );
            assert!(matches!(
                set_own_capability_enabled_in(&config, "a2ui", !enabled).unwrap(),
                OwnCapabilitySwitch::Moved(_)
            ));
            let saved: IndexMap<String, ExtensionEntry> =
                config.get_persisted_param(EXTENSIONS_CONFIG_KEY).unwrap();
            assert!(!saved.contains_key("autovisualiser"));
            assert_eq!(saved["a2ui"].enabled, !enabled);
            assert_eq!(saved["a2ui"].config, entry.config);
        }
    }

    #[test]
    fn disabled_and_restricted_win_when_both_names_are_stored() {
        let raw: Mapping = serde_yaml::from_str(
            r#"
a2ui: {type: builtin, name: a2ui, enabled: true, available_tools: [render_figure, describe_figure]}
autovisualiser: {type: builtin, name: autovisualiser, enabled: false, available_tools: [describe_figure]}
"#,
        ).unwrap();
        let entries = extensions_map_of(raw, false);
        let entry = &entries["a2ui"];
        assert!(!entry.enabled);
        assert!(!entry.config.is_tool_available("render_figure"));
        assert!(entry.config.is_tool_available("describe_figure"));
        assert!(!entries.contains_key("autovisualiser"));
    }

    #[test]
    fn disjoint_tool_grants_do_not_become_unrestricted_after_serializing() {
        let raw: Mapping = serde_yaml::from_str(
            r#"
a2ui: {type: builtin, name: a2ui, enabled: true, available_tools: [present_surface]}
autovisualiser: {type: builtin, name: autovisualiser, enabled: true, available_tools: [describe_figure]}
"#,
        ).unwrap();
        let entries = extensions_map_of(raw, false);
        let restored: ExtensionEntry =
            serde_yaml::from_value(serde_yaml::to_value(&entries["a2ui"]).unwrap()).unwrap();
        assert!(!restored.enabled);
        for tool in [
            "present_surface",
            "describe_catalog",
            "render_figure",
            "render_dashboard",
            "describe_figure",
        ] {
            assert!(!restored.config.is_tool_available(tool));
        }
    }

    #[test]
    fn unknown_renderer_configuration_cannot_inject_an_enabled_default() {
        let entries = extensions_map_of(
            serde_yaml::from_str("autovisualiser: {enabled: false}").unwrap(),
            false,
        );
        assert!(!entries["a2ui"].enabled);
    }

    #[test]
    fn a_persons_own_client_is_never_renamed_or_switched_as_a_builtin() {
        let raw: Mapping = serde_yaml::from_str(
            r#"
a2ui: {type: stdio, name: a2ui, enabled: false, cmd: custom, args: []}
"#,
        )
        .unwrap();
        let entries = extensions_map_of(raw, false);
        assert!(!is_own_capability(&entries["a2ui"], "a2ui"));
        assert!(find_entry_by_name(&entries, "autovisualiser").is_none());
        assert!(write_target(&entries, builtin_entry("autovisualiser", "Legacy", "")).is_err());
    }
}

#[cfg(test)]
mod builtin_description_copy_tests {
    use super::BUILTIN_EXTENSION_METADATA;
    use std::path::Path;

    fn description_of(name: &str) -> &'static str {
        BUILTIN_EXTENSION_METADATA
            .iter()
            .find(|(key, _, _)| *key == name)
            .map(|(_, _, description)| *description)
            .unwrap_or_else(|| panic!("{name} is a built-in extension"))
    }

    #[test]
    fn a2ui_description_matches_all_builtin_surfaces() {
        let description = description_of("a2ui");
        assert!(description.contains("interactive answers"));

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for relative in [
            "ui/desktop/src/built-in-extensions.json",
            "ui/desktop/src/components/settings/extensions/bundled-extensions.json",
            "ui/desktop/src/components/settings/capabilities/capabilities.ts",
            "crates/biorouter-cli/src/commands/configure.rs",
        ] {
            let source = std::fs::read_to_string(repo.join(relative))
                .unwrap_or_else(|error| panic!("read {relative}: {error}"));
            assert!(
                source.contains(description),
                "{relative} no longer carries the A2UI description {description:?}"
            );
            assert!(
                !source.contains("scientific plots, rendered inline"),
                "{relative} still says figures render inline"
            );
        }
    }
}

#[cfg(test)]
mod application_drafter_name_tests {
    use super::{bundled_extension_display_name, BUILTIN_EXTENSION_METADATA};
    use std::path::Path;

    /// The extension is named for what it builds. Every surface that restates its label or
    /// description carries the current ones, and none still says the retired name.
    #[test]
    fn every_surface_names_application_drafter() {
        assert_eq!(
            bundled_extension_display_name("agent_drafter"),
            Some("Application Drafter")
        );
        let (_, _, description) = BUILTIN_EXTENSION_METADATA
            .iter()
            .find(|(key, _, _)| *key == "agent_drafter")
            .expect("agent_drafter is a built-in extension");
        let long = description.trim_end_matches('.');
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for relative in [
            "ui/desktop/src/built-in-extensions.json",
            "ui/desktop/src/components/settings/extensions/bundled-extensions.json",
            "ui/desktop/src/components/settings/capabilities/capabilities.ts",
            "crates/biorouter-cli/src/commands/configure.rs",
        ] {
            let source = std::fs::read_to_string(repo.join(relative))
                .unwrap_or_else(|error| panic!("read {relative}: {error}"));
            assert!(
                source.contains("Application Drafter"),
                "{relative} does not name Application Drafter"
            );
            assert!(
                !source.contains("Agent Drafter"),
                "{relative} still says Agent Drafter"
            );
            assert!(
                source.contains(long),
                "{relative} no longer carries the Application Drafter description {long:?}"
            );
        }
    }
}

#[cfg(test)]
mod display_name_tests {
    use super::bundled_extension_display_name;

    /// The decision tools' extension reads as a name on its tool cards and in
    /// the extension list, not as its lowercase key.
    #[test]
    fn the_decisions_extension_has_a_display_name() {
        assert_eq!(
            bundled_extension_display_name(crate::agents::decisions_extension::EXTENSION_NAME),
            Some("Decisions")
        );
    }
}

#[cfg(test)]
mod call_timeout_tests {
    use super::DEFAULT_EXTENSION_TIMEOUT;
    use biorouter_mcp::developer::rmcp_developer::{
        SHELL_STATUS_ASSUMED_CALL_TIMEOUT_SECS, SHELL_STATUS_MAX_WAIT_SECS,
    };

    /// `shell_status` blocks inside one tool call, so its longest wait has to
    /// end before the call timeout does. The developer crate cannot read this
    /// constant, so it mirrors it; this test is what keeps the copy honest.
    #[test]
    fn shell_status_waits_end_before_the_extension_call_timeout() {
        assert_eq!(
            SHELL_STATUS_ASSUMED_CALL_TIMEOUT_SECS,
            DEFAULT_EXTENSION_TIMEOUT
        );
        const { assert!(SHELL_STATUS_MAX_WAIT_SECS < DEFAULT_EXTENSION_TIMEOUT) };
    }
}
