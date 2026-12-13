//! The one map of extension ids Biorouter has renamed, `from` -> `to`.
//!
//! An extension's id is the `name_to_key` key of its config entry's name. It is
//! the prefix of every tool it offers (`gptr__r`), the key of its config entry,
//! the folder it is installed in and the key of its provenance record. Renaming
//! one therefore reaches stores that Biorouter does not own as current state:
//! saved chats keep their roster as configs, workflows and recipes name
//! extensions, transcripts and skills name tools, and `permission.yaml`, hooks
//! and managed policy name tools too.
//!
//! Single installs keep the legacy name in durable config and saved rosters
//! so older programs can enforce their exact-name decisions. Newer programs
//! project the name on read. Positive permission aliases additionally require
//! the saved, running and configured implementations to agree. Startup leaves
//! package paths and dependency environments in place.
//!
//! All IDs of a renamed private extension are in the compiled private set.
//! For families with multiple historical IDs, the privacy resolver also
//! checks authoritative registry decisions on the directly declared family's
//! other spellings. The map supplies identities for that check. The registry
//! supplies the classification, and receipt lookups still use exact keys.
//!
//! ⚠ **One file, three readers.** `extension_renames.json` beside this file is
//! the table. This module reads it with `include_str!`; the BAAM generator
//! reads it from disk; the desktop app keeps a mirror in
//! `ui/desktop/src/utils/extensionRenames.ts`, pinned to the JSON by
//! `extensionRenames.test.ts`. Edit the JSON and the mirror together.
//!
//! A row is never removed: an old transcript, workflow or permission names the
//! old id for as long as it exists.
//!
//! ⚠ **Both ids configured is two extensions, not one renamed.** When
//! `config.yaml` holds an entry of each id of a rename (the conflict the start
//! move refuses to touch: two installs), nothing is resolved: [`current_key`],
//! [`current_tool_name`], [`tool_name_aliases`], [`project_config`] and
//! [`project_configs`] answer for the exact name they are given, so a call, an
//! allow or a workflow written for `gptragent` never reaches the `gptr`
//! install, and the reverse. A RESTRICTION fails closed instead: a deny, an
//! ask, a required confirmation or a hook's block is judged under
//! [`tool_name_spellings`], every id of the rename, so a second install never
//! lifts one. A roster that holds both ids is read the same way
//! ([`project_configs_in`]), and so is a chat that loads both
//! (`ExtensionManager::add_extension_with_origin`) and a name matched against a
//! list that holds both ([`current_key_beside`], a spawn's extension lists).
//! The person is told once, by `config::get_warnings`
//! ([`both_ids_configured_notice`]) for `config.yaml`, and by [`held_notices`]
//! for a chat whose own roster holds both. The pure readers of the map
//! ([`rename_of`], [`old_keys`], [`all_keys`], [`project_config_in`],
//! [`tool_name_spellings`]) do not look at the configuration.

use std::borrow::Cow;
use std::path::Path;
use std::sync::LazyLock;

use serde::Deserialize;

use crate::agents::ExtensionConfig;

/// The table, compiled in. A malformed file fails `the_table_parses` in CI,
/// so the empty fallback in [`renames`] is never reached by a shipped build.
pub const RENAMES_JSON: &str = include_str!("extension_renames.json");

/// The only table version this build reads.
pub const RENAMES_VERSION: u32 = 1;

/// One rename. Both names are already `name_to_key` keys.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionRename {
    /// The id the extension had before. Never reused for anything else.
    pub from: String,
    /// The id it has now.
    pub to: String,
    /// Additional historical ids of this same extension.
    #[serde(default)]
    pub previous_ids: Vec<String>,
    /// Why, for a person reading the file. Not read by code.
    #[serde(default)]
    pub note: Option<String>,
}

impl ExtensionRename {
    fn old_ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.from.as_str()).chain(self.previous_ids.iter().map(String::as_str))
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.to.as_str()).chain(self.old_ids())
    }

    pub fn contains(&self, key: &str) -> bool {
        self.ids().any(|id| id == key)
    }

    pub fn has_multiple_ids(&self, keys: &[String]) -> bool {
        self.ids()
            .filter(|id| keys.iter().any(|key| key.as_str() == *id))
            .take(2)
            .count()
            == 2
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameTable {
    version: u32,
    renames: Vec<ExtensionRename>,
}

fn parse(text: &str) -> Result<Vec<ExtensionRename>, String> {
    let table: RenameTable = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if table.version != RENAMES_VERSION {
        return Err(format!(
            "extension rename table version {} is not {RENAMES_VERSION}",
            table.version
        ));
    }
    validate(&table.renames)?;
    Ok(table.renames)
}

/// A name both reductions leave unchanged: `name_to_key` (whitespace stripped,
/// lowercased) and the extension manager's `normalize` (which also replaces
/// anything outside `[A-Za-z0-9_-]`). Only such a name can be a config key, a
/// tool prefix and a folder name at once.
fn is_stable_key(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn validate(renames: &[ExtensionRename]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for rename in renames {
        for id in rename.ids() {
            if !is_stable_key(id) {
                return Err(format!("`{id}` is not a stable extension key"));
            }
            if !seen.insert(id) {
                return Err(format!(
                    "`{id}` appears more than once in the extension rename table"
                ));
            }
        }
    }
    Ok(())
}

static RENAMES: LazyLock<Vec<ExtensionRename>> = LazyLock::new(|| match parse(RENAMES_JSON) {
    Ok(renames) => renames,
    Err(error) => {
        tracing::error!(%error, "the compiled extension rename table is invalid; no old id resolves");
        Vec::new()
    }
});

/// Every rename, in table order.
pub fn renames() -> &'static [ExtensionRename] {
    RENAMES.as_slice()
}

/// The rename whose old id is `key`, if `key` is an old id.
pub fn rename_of(key: &str) -> Option<&'static ExtensionRename> {
    renames()
        .iter()
        .find(|rename| rename.old_ids().any(|id| id == key))
}

/// The id an extension known as `key` has now: `to` for an old id, `key`
/// itself otherwise, and `key` itself while both ids are configured
/// ([`both_ids_configured`]). `key` must already be a `name_to_key` key.
pub fn current_key(key: &str) -> &str {
    match rename_of(key) {
        Some(rename) if !both_ids_configured(rename) => rename.to.as_str(),
        _ => key,
    }
}

/// [`current_key`] for a name read against a list that holds the keys `held`
/// (a chat's roster, a spawn's inherited extensions): `key` itself while
/// `held` holds both ids of its rename, as while `config.yaml` does, so in a
/// list of two installs each id names its own entry and never the other's.
/// `held` holds keys in the form `key` is in.
pub fn current_key_beside<'a>(key: &'a str, held: &[String]) -> &'a str {
    match rename_touching(key) {
        Some(rename) if rename.has_multiple_ids(held) => key,
        _ => current_key(key),
    }
}

/// Whether `config.yaml` holds an entry of each id of `rename`: one extension
/// installed twice, under its old id and its new one. Read from the raw file
/// (each entry's `name`, as `name_to_key` reduces it), never through the
/// extension map's projection, which reads this module.
pub fn both_ids_configured(rename: &ExtensionRename) -> bool {
    let keys = configured_keys();
    rename.has_multiple_ids(&keys)
}

/// Every rename whose two ids are both configured ([`both_ids_configured`]).
pub fn renames_configured_twice() -> Vec<&'static ExtensionRename> {
    let keys = configured_keys();
    renames()
        .iter()
        .filter(|rename| rename.has_multiple_ids(&keys))
        .collect()
}

/// The one notice for [`both_ids_configured`], which `config::get_warnings`
/// gives to the Extensions page, `biorouter configure` and the start of a
/// command line session, and which [`held_notices`] gives a chat whose own
/// roster holds both ids (on its load results, and at the start of a command
/// line session).
pub fn both_ids_configured_notice(rename: &ExtensionRename) -> String {
    if rename.previous_ids.is_empty() {
        return format!(
            "'{from}' and '{to}' are both configured: one extension installed twice, under its old \
             id and its new one. Remove one to finish the rename. Until then each loads under its \
             own id and keeps its own tool names, and a deny or an ask written for either one's \
             tools applies to both.",
            from = rename.from,
            to = rename.to,
        );
    }
    let ids = rename.ids().collect::<Vec<_>>().join(", ");
    format!(
        "Multiple installations are configured for {ids}. Each keeps its own tool names and approvals. A deny or ask applies to all spellings. Remove unwanted installations to finish the rename."
    )
}

/// The notice for a chat's or a workflow's own list that holds both ids of
/// `rename` while `config.yaml` holds one: the Extensions page has nothing to
/// remove. Positive decisions stay with the exact installation selected in
/// this roster, while restrictions apply across the historical spellings.
pub fn both_ids_in_list_notice(rename: &ExtensionRename) -> String {
    if rename.previous_ids.is_empty() {
        return format!("This chat or workflow lists both '{}' and '{}'. Each installation keeps its own tool names and approvals. A restriction for either spelling applies to both. Remove the unwanted entry from this chat or workflow to finish the rename.", rename.from, rename.to);
    }
    let ids = rename.ids().collect::<Vec<_>>().join(", ");
    format!("This chat or workflow lists multiple installations for {ids}. Each keeps its own tool names and approvals. A restriction applies to all spellings. Remove unwanted entries to finish the rename.")
}

/// The person's notice for every rename whose two ids `configs` holds (a
/// chat's roster, a workflow), each paired with the index of the config of
/// the OLD id, which carries it: one notice per rename. The text is
/// [`both_ids_configured_notice`] while `config.yaml` holds both, else
/// [`both_ids_in_list_notice`]. `Agent::load_extensions_from_session` puts it
/// on that config's load result, which the desktop and the browser show once
/// beside the load report, and the command line prints it at session start
/// (unless `config::get_warnings` already printed the `config.yaml` one).
///
/// Given when a chat's roster is loaded and when a command line session
/// starts. A chat that comes to hold both ids LATER (an add of the other id
/// to a running chat, a scheduled run) gets no person-facing notice; the
/// daemon logs it once (`ExtensionManager::notice_both_ids_held`).
pub fn held_notices(configs: &[ExtensionConfig]) -> Vec<(usize, String)> {
    let keys: Vec<String> = configs.iter().map(ExtensionConfig::key).collect();
    renames()
        .iter()
        .filter(|rename| rename.has_multiple_ids(&keys))
        .filter_map(|rename| {
            keys.iter()
                .position(|key| rename.old_ids().any(|id| id == key))
                .or_else(|| keys.iter().position(|key| key == &rename.to))
                .map(|index| {
                    let notice = if both_ids_configured(rename) {
                        both_ids_configured_notice(rename)
                    } else {
                        both_ids_in_list_notice(rename)
                    };
                    (index, notice)
                })
        })
        .collect()
}

/// The `name_to_key` key of every entry `config.yaml` holds, enabled or not.
fn configured_keys() -> Vec<String> {
    crate::config::Config::global()
        .get_param::<serde_yaml::Mapping>("extensions")
        .map(|rows| stored_keys(&rows))
        .unwrap_or_default()
}

pub(crate) fn raw_configured_keys() -> Result<Vec<String>, crate::config::ConfigError> {
    let raw: serde_yaml::Mapping =
        match crate::config::Config::global().get_persisted_param("extensions") {
            Ok(raw) => raw,
            Err(crate::config::ConfigError::NotFound(_)) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
    Ok(stored_keys(&raw))
}

fn stored_keys(raw: &serde_yaml::Mapping) -> Vec<String> {
    raw.values()
        .filter_map(|entry| entry.get("name").and_then(serde_yaml::Value::as_str))
        .map(crate::config::extensions::name_to_key)
        .collect()
}

/// Whether a name whose prefix (or key) is `key` belongs to a rename whose two
/// ids are both configured, so nothing about it is renamed.
fn held(key: &str) -> bool {
    rename_touching(key).is_some_and(both_ids_configured)
}

/// The old ids of the extension whose current id is `key` (empty when it was
/// never renamed).
pub fn old_keys(key: &str) -> impl Iterator<Item = &'static str> + '_ {
    renames()
        .iter()
        .filter(move |rename| rename.to == key)
        .flat_map(ExtensionRename::old_ids)
}

/// Every id the extension known as `key` has had: its current id first, then
/// its old ids. One element for an extension that was never renamed.
pub fn all_keys(key: &str) -> Vec<&str> {
    let current = current_key(key);
    let mut keys = vec![current];
    for old in old_keys(current) {
        keys.push(old);
    }
    keys
}

pub(crate) fn family_keys(key: &str) -> Vec<&str> {
    rename_touching(key).map_or_else(|| vec![key], |rename| rename.ids().collect())
}

/// The prefix and the rest of a prefixed tool name, split at the FIRST `__`.
fn split_tool_name(name: &str) -> Option<(&str, &str)> {
    name.split_once("__")
}

/// The name a tool has now: `gptragent__r` becomes `gptr__r`. A name whose
/// prefix was never renamed, or that has no `__`, comes back unchanged, and so
/// does every name while both ids of its rename are configured
/// ([`both_ids_configured`]).
pub fn current_tool_name(name: &str) -> Cow<'_, str> {
    match split_tool_name(name) {
        Some((prefix, rest)) => match rename_of(prefix) {
            Some(rename) if !both_ids_configured(rename) => {
                Cow::Owned(format!("{}__{rest}", rename.to))
            }
            _ => Cow::Borrowed(name),
        },
        None => Cow::Borrowed(name),
    }
}

/// Every name a stored rule may have used for the tool `name`: its current
/// name first, then each old spelling. For a tool of an extension that was
/// never renamed, just `name`.
///
/// This is what a judge of tool names (a permission, a hook matcher, a managed
/// policy rule) tests for an ALLOW, so a rule written before a rename keeps
/// applying after it. While both ids are configured, just `name`: the two
/// spellings are two installs' tools, and one install's allow never judges the
/// other's. A restriction is judged under [`tool_name_spellings`] instead,
/// which keeps both spellings in that state.
pub fn tool_name_aliases(name: &str) -> Vec<Cow<'_, str>> {
    let Some((id, tool)) = split_tool_name(name) else {
        return vec![Cow::Borrowed(name)];
    };
    let Some(rename) = rename_touching(id) else {
        return vec![Cow::Borrowed(name)];
    };
    let proven = APPROVAL_IDENTITIES
        .try_with(|ids| ids.contains(&rename.to.as_str()))
        .unwrap_or(false);
    if !rename.previous_ids.is_empty() {
        if id != rename.to {
            return vec![Cow::Borrowed(name)];
        }
        let durable_key = crate::config::Config::global()
            .get_persisted_param("extensions")
            .ok()
            .and_then(|rows| single_persisted_installation(rename, &rows))
            .map(|known| known.key());
        return durable_key
            .filter(|key| {
                APPROVAL_IDENTITIES
                    .try_with(|ids| ids.contains(&key.as_str()))
                    .unwrap_or(false)
            })
            .map(|key| Cow::Owned(format!("{key}__{tool}")))
            .into_iter()
            .collect();
    }
    if let Some(survivor) = crate::extension_rename::surviving_id(rename) {
        let stored = raw_configured_keys().unwrap_or_default();
        if !rename.has_multiple_ids(&stored) {
            if id == survivor {
                return vec![Cow::Borrowed(name)];
            }
            return if proven {
                vec![Cow::Owned(format!("{survivor}__{tool}"))]
            } else {
                Vec::new()
            };
        }
    }
    if proven {
        vec![
            Cow::Owned(format!("{}__{tool}", rename.to)),
            Cow::Owned(format!("{}__{tool}", rename.from)),
        ]
    } else {
        vec![Cow::Borrowed(name)]
    }
}

tokio::task_local! {
    pub(crate) static APPROVAL_IDENTITIES: Vec<&'static str>;
}

pub(crate) fn approval_identities(
    session: &crate::session::Session,
    live: &[ExtensionConfig],
) -> Vec<&'static str> {
    use crate::session::extension_data::{EnabledExtensionsState, ExtensionState};
    let Some(saved) = session
        .extension_data
        .get_extension_state(
            EnabledExtensionsState::EXTENSION_NAME,
            EnabledExtensionsState::VERSION,
        )
        .and_then(|value| serde_json::from_value::<EnabledExtensionsState>(value.clone()).ok())
    else {
        return Vec::new();
    };
    let Ok(configured) =
        crate::config::Config::global().get_persisted_param::<serde_yaml::Mapping>("extensions")
    else {
        return Vec::new();
    };
    let mut identities = Vec::new();
    for rename in renames() {
        let Some(known) = single_persisted_installation(rename, &configured) else {
            continue;
        };
        if roster_proves_installation(rename, &saved.extensions, live, &known) {
            if rename.previous_ids.is_empty() {
                identities.push(rename.to.as_str());
            } else {
                let durable = known.key();
                identities.extend(rename.ids().filter(|id| *id == durable));
            }
        }
    }
    identities
}

pub(crate) fn current_family_proof(current: &str) -> Option<bool> {
    APPROVAL_IDENTITIES
        .try_with(|ids| {
            rename_touching(current)
                .filter(|rename| !rename.previous_ids.is_empty())
                .map_or_else(
                    || ids.contains(&current),
                    |rename| rename.ids().any(|id| ids.contains(&id)),
                )
        })
        .ok()
}

pub(crate) fn single_persisted_installation(
    rename: &ExtensionRename,
    rows: &serde_yaml::Mapping,
) -> Option<ExtensionConfig> {
    let is_family = |name: &str| {
        let key = crate::config::extensions::name_to_key(name);
        rename.contains(&key)
    };
    let mut result = None;
    for (key, raw) in rows {
        let owns_key = key.as_str().is_some_and(is_family);
        let claims_name = raw
            .get("name")
            .and_then(serde_yaml::Value::as_str)
            .is_some_and(is_family);
        if owns_key || claims_name {
            if !claims_name || result.is_some() {
                return None;
            }
            let entry: crate::config::ExtensionEntry = serde_yaml::from_value(raw.clone()).ok()?;
            result = Some(entry.config);
        }
    }
    result
}

fn roster_proves_installation(
    rename: &ExtensionRename,
    saved: &[ExtensionConfig],
    live: &[ExtensionConfig],
    known: &ExtensionConfig,
) -> bool {
    single_install(saved, rename)
        .zip(single_install(live, rename))
        .is_some_and(|(saved, live)| {
            same_installation(saved, live) && same_installation(live, known)
        })
}

fn single_install<'a>(
    configs: &'a [ExtensionConfig],
    rename: &ExtensionRename,
) -> Option<&'a ExtensionConfig> {
    let mut candidates = configs.iter().filter(|entry| {
        let key = entry.key();
        rename.contains(&key)
    });
    let one = candidates.next()?;
    candidates.next().is_none().then_some(one)
}

pub(crate) fn same_installation(left: &ExtensionConfig, right: &ExtensionConfig) -> bool {
    fn normalize_name(mut config: ExtensionConfig) -> ExtensionConfig {
        let Some(rename) = rename_of(&config.key()) else {
            return config;
        };
        let name = match &mut config {
            ExtensionConfig::Stdio { name, .. }
            | ExtensionConfig::Sse { name, .. }
            | ExtensionConfig::StreamableHttp { name, .. }
            | ExtensionConfig::Frontend { name, .. }
            | ExtensionConfig::InlinePython { name, .. } => name,
            ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. } => return config,
        };
        name.clone_from(&rename.to);
        config
    }

    normalize_name(left.clone()) == normalize_name(right.clone())
}

/// Every spelling the tool `name` has under any id of its rename, whatever
/// `config.yaml` holds: `name` first, then the same tool under each other id.
/// For a tool of an extension that was never renamed, just `name`.
///
/// ⚠ **What a judge of a RESTRICTION tests** (a deny, an ask, a required
/// confirmation, a hook's block). While both ids are configured
/// ([`both_ids_configured`]) [`tool_name_aliases`] gives the exact name only,
/// so a deny written for `gptragent__r` before the rename, which judged
/// `gptr__r` after the start move, would stop judging it the day an older
/// build installs `gptragent` again. A restriction therefore judges every
/// spelling in that state too (it fails closed), and only an allow is held to
/// its exact name.
pub fn tool_name_spellings(name: &str) -> Vec<Cow<'_, str>> {
    let mut spellings = vec![Cow::Borrowed(name)];
    // A2UI replaced a bundled renderer, not an installed package. A restriction must
    // follow the renderer across that boundary, but never transfer an affirmative grant.
    let prefix = split_tool_name(name).map_or(name, |(id, _)| id);
    if biorouter_mcp::canonical_builtin_name(prefix) == "a2ui" {
        let suffix = name.strip_prefix(prefix).unwrap_or_default();
        for id in ["a2ui", "autovisualiser", "autovisualizer"] {
            if prefix != id {
                spellings.push(Cow::Owned(format!("{id}{suffix}")));
            }
        }
    }
    if let Some((prefix, rest)) = split_tool_name(name) {
        if let Some(rename) = rename_touching(prefix) {
            for id in rename.ids() {
                if id != prefix {
                    spellings.push(Cow::Owned(format!("{id}__{rest}")));
                }
            }
        }
    }
    spellings
}

/// The rename an extension known as `key` belongs to, under either of its ids.
pub fn rename_touching(key: &str) -> Option<&'static ExtensionRename> {
    rename_of(key).or_else(|| renames().iter().find(|rename| rename.to == key))
}

/// Whether the install folder of `rename` has moved under `root`: the old
/// folder is gone and the new one is a directory. Before the move, and after a
/// move that failed or never ran, a stored path into the old folder is still
/// the right path, so it is left alone.
pub fn folder_moved(root: &Path, rename: &ExtensionRename) -> bool {
    let old_gone = matches!(
        std::fs::symlink_metadata(root.join(&rename.from)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    old_gone && root.join(&rename.to).is_dir()
}

/// A config read from any store (`config.yaml`, a saved chat's roster, a
/// workflow, a subagent's profile), as this build loads it.
///
/// An extension whose key is an old id gets its current id as its name, so its
/// tools carry the current prefix. For a stdio config of either id, an argument
/// that names the old install folder as a path (the `uv run --directory <dir>`
/// that every installer writes; a trailing separator is the same path) becomes
/// the new folder once [`folder_moved`] says the move happened. Anything else is returned unchanged: built-in and
/// platform extensions are never renamed through this map, and an argument
/// that only resembles the folder is never rewritten.
///
/// `root` is the extensions folder (`extension_install::brxt::extensions_root()`
/// in production; a temporary directory in tests).
pub fn project_config_in(mut config: ExtensionConfig, root: &Path) -> ExtensionConfig {
    let key = config.key();
    let Some(rename) = rename_touching(&key) else {
        return config;
    };
    let rename_name = key != rename.to;
    let old_dir = root.join(&rename.from);
    let new_dir = root.join(&rename.to).display().to_string();
    let moved = rename.previous_ids.is_empty() && folder_moved(root, rename);
    match &mut config {
        ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. } => {}
        ExtensionConfig::Stdio { name, args, .. } => {
            if rename_name {
                *name = rename.to.clone();
            }
            if moved {
                // As a path, not as a string: `<root>/gptragent/` is the same
                // folder, and the start migration judges it the same way.
                for arg in args.iter_mut() {
                    if Path::new(arg.as_str()) == old_dir {
                        arg.clone_from(&new_dir);
                    }
                }
            }
        }
        ExtensionConfig::Sse { name, .. }
        | ExtensionConfig::StreamableHttp { name, .. }
        | ExtensionConfig::Frontend { name, .. }
        | ExtensionConfig::InlinePython { name, .. } => {
            if rename_name {
                *name = rename.to.clone();
            }
        }
    }
    config
}

/// [`project_config_in`] against the real extensions folder, except while both
/// ids of the config's rename are configured ([`both_ids_configured`]), when
/// the config is returned exactly as given.
pub fn project_config(config: ExtensionConfig) -> ExtensionConfig {
    if held(&config.key()) {
        return config;
    }
    project_config_in(config, &crate::extension_install::brxt::extensions_root())
}

/// A saved or workflow config may name a different endpoint from the machine install.
pub(crate) fn project_declared_config(config: ExtensionConfig) -> ExtensionConfig {
    if matches_single_machine_install(&config) {
        project_config(config)
    } else {
        config
    }
}

pub(crate) fn matches_single_machine_install(config: &ExtensionConfig) -> bool {
    let Some(rename) = rename_touching(&config.key()) else {
        return false;
    };
    let known = crate::config::Config::global()
        .get_persisted_param("extensions")
        .ok()
        .and_then(|rows| single_persisted_installation(rename, &rows));
    known
        .as_ref()
        .is_some_and(|known| same_installation(config, known))
}

/// [`project_config_in`] over a whole roster, without ever producing two
/// configs with one key: when the roster holds both ids of a rename, neither is
/// projected (both stay as written, each keeps the tier of its own name, and
/// the extension manager loads them under their own keys).
pub fn project_configs_in(configs: Vec<ExtensionConfig>, root: &Path) -> Vec<ExtensionConfig> {
    let keys: Vec<String> = configs.iter().map(ExtensionConfig::key).collect();
    configs
        .into_iter()
        .map(|config| match rename_touching(&config.key()) {
            Some(rename) if rename.has_multiple_ids(&keys) => config,
            _ => project_config_in(config, root),
        })
        .collect()
}

/// [`project_configs_in`] against the real extensions folder, leaving every
/// config of a rename whose two ids are configured exactly as given.
pub fn project_configs(configs: Vec<ExtensionConfig>) -> Vec<ExtensionConfig> {
    let keys: Vec<String> = configs.iter().map(ExtensionConfig::key).collect();
    configs
        .into_iter()
        .map(|config| match rename_touching(&config.key()) {
            Some(rename) if both_ids_configured(rename) || (rename.has_multiple_ids(&keys)) => {
                config
            }
            _ => project_declared_config(config),
        })
        .collect()
}

/// Config overrides (for [`crate::config::with_config_overrides`]) under which
/// `config.yaml` holds both ids of the gptr rename, each its own install: the
/// state the start move refuses to touch.
#[cfg(test)]
pub(crate) fn config_holding_both_gptr_ids() -> std::collections::HashMap<String, String> {
    let entry = |name: &str| {
        serde_json::json!({
            "enabled": true,
            "type": "stdio",
            "name": name,
            "description": "",
            "cmd": "uv",
            "args": ["run", "--directory", format!("/biorouter-test/extensions/{name}"), name],
            "timeout": 300,
        })
    };
    let extensions = serde_json::json!({ "gptragent": entry("gptragent"), "gptr": entry("gptr") });
    std::collections::HashMap::from([("EXTENSIONS".to_string(), extensions.to_string())])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension::Envs;
    use crate::config::extensions::name_to_key;
    use std::path::PathBuf;

    /// Both ids configured is two extensions, not one renamed: every name means
    /// its own entry. No config is projected, no tool name or extension name is
    /// rewritten, and a rule for one spelling does not judge the other, so a
    /// call, a permission or a workflow written for `gptragent` never reaches
    /// the `gptr` install. The same reads outside that state still resolve.
    #[tokio::test]
    async fn with_both_ids_configured_nothing_is_renamed() {
        let old = stdio("gptragent", Path::new("/x/gptragent"), "gptragent");
        let new = stdio("gptr", Path::new("/x/gptr"), "gptr");
        crate::config::with_config_overrides(config_holding_both_gptr_ids(), async {
            assert_eq!(current_tool_name("gptragent__r"), "gptragent__r");
            assert_eq!(current_key("gptragent"), "gptragent");
            let aliases: Vec<String> = tool_name_aliases("gptr__r")
                .into_iter()
                .map(Cow::into_owned)
                .collect();
            assert_eq!(aliases, vec!["gptr__r"]);
            assert_eq!(project_config(old.clone()), old);
            assert_eq!(project_configs(vec![old.clone()]), vec![old.clone()]);
            assert_eq!(project_configs(vec![new.clone()]), vec![new.clone()]);
        })
        .await;
        // Outside that state the same reads resolve, as before.
        assert_eq!(current_tool_name("gptragent__r"), "gptr__r");
        assert_eq!(current_key("gptragent"), "gptr");
        assert_eq!(project_config(old).key(), "gptr");
    }

    /// A chat whose own roster holds both ids, while `config.yaml` holds
    /// neither, gets the person's notice once, on the old id's config, in
    /// either order, worded for the chat or workflow that lists both (the
    /// Extensions page has nothing to remove). A roster of one id gets none.
    #[test]
    fn a_roster_holding_both_ids_carries_one_notice_on_the_old_id() {
        let old = stdio("gptragent", Path::new("/x/gptragent"), "gptragent");
        let new = stdio("gptr", Path::new("/x/gptr"), "gptr");
        let other = stdio("cdwagent", Path::new("/x/cdwagent"), "cdwagent");
        for roster in [
            vec![other.clone(), old.clone(), new.clone()],
            vec![new.clone(), other.clone(), old.clone()],
        ] {
            let notices = held_notices(&roster);
            assert_eq!(notices.len(), 1, "{notices:?}");
            let (index, notice) = &notices[0];
            assert_eq!(roster[*index].key(), "gptragent");
            assert!(notice.contains("'gptragent' and 'gptr'"), "{notice}");
            assert!(
                notice.contains("This chat or workflow lists both"),
                "{notice}"
            );
            assert!(notice.contains("own tool names and approvals"), "{notice}");
            assert!(notice.contains("Remove the unwanted entry"), "{notice}");
            assert!(!notice.contains("are both configured"), "{notice}");
        }
        assert!(held_notices(&[old.clone(), other.clone()]).is_empty());
        assert!(held_notices(&[new]).is_empty());
    }

    /// While `config.yaml` holds both ids too, a roster's notice is the
    /// `config.yaml` one, which the command line has already printed (it
    /// prints a roster's notice only when `config.yaml` did not say it).
    #[tokio::test]
    async fn a_roster_notice_is_the_config_notice_while_config_holds_both() {
        let old = stdio("gptragent", Path::new("/x/gptragent"), "gptragent");
        let new = stdio("gptr", Path::new("/x/gptr"), "gptr");
        crate::config::with_config_overrides(config_holding_both_gptr_ids(), async {
            let notices = held_notices(&[old.clone(), new.clone()]);
            assert_eq!(notices.len(), 1, "{notices:?}");
            assert_eq!(
                notices[0].1,
                both_ids_configured_notice(rename_of("gptragent").unwrap())
            );
        })
        .await;
    }

    /// A restriction's spellings ignore the configuration: every id of the
    /// tool's rename, the given name first.
    #[tokio::test]
    async fn a_restriction_judges_every_spelling_even_while_both_ids_are_configured() {
        let owned = |name: &str| -> Vec<String> {
            tool_name_spellings(name)
                .into_iter()
                .map(Cow::into_owned)
                .collect()
        };
        assert_eq!(owned("gptr__r"), vec!["gptr__r", "gptragent__r"]);
        assert_eq!(owned("gptragent__r"), vec!["gptragent__r", "gptr__r"]);
        assert_eq!(owned("developer__shell"), vec!["developer__shell"]);
        assert_eq!(owned("gptr"), vec!["gptr"]);
        assert_eq!(
            owned("autovisualizer__図__μm"),
            vec![
                "autovisualizer__図__μm",
                "a2ui__図__μm",
                "autovisualiser__図__μm"
            ]
        );
        crate::config::with_config_overrides(config_holding_both_gptr_ids(), async {
            assert_eq!(owned("gptr__r"), vec!["gptr__r", "gptragent__r"]);
        })
        .await;
    }

    fn stdio(name: &str, dir: &Path, entry_point: &str) -> ExtensionConfig {
        ExtensionConfig::Stdio {
            name: name.to_string(),
            description: String::new(),
            cmd: "uv".to_string(),
            args: vec![
                "run".to_string(),
                "--directory".to_string(),
                dir.display().to_string(),
                entry_point.to_string(),
            ],
            envs: Envs::default(),
            env_keys: Vec::new(),
            timeout: Some(300),
            bundled: None,
            available_tools: Vec::new(),
        }
    }

    fn args_of(config: &ExtensionConfig) -> Vec<String> {
        match config {
            ExtensionConfig::Stdio { args, .. } => args.clone(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn an_old_config_loads_under_the_new_id_and_follows_a_moved_folder() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("gptragent");
        let new = root.path().join("gptr");
        std::fs::create_dir(&old).unwrap();

        // Before the move: renamed, and still pointed at the folder that exists.
        let before = project_config_in(stdio("GptrAgent", &old, "gptragent"), root.path());
        assert_eq!(before.key(), "gptr");
        assert_eq!(args_of(&before)[2], old.display().to_string());
        assert_eq!(
            args_of(&before)[3],
            "gptragent",
            "the entry point is the bundle's own"
        );

        // After the move: the folder argument follows it, under either id.
        std::fs::rename(&old, &new).unwrap();
        for name in ["gptragent", "gptr"] {
            let after = project_config_in(stdio(name, &old, "gptragent"), root.path());
            assert_eq!(after.key(), "gptr");
            assert_eq!(args_of(&after)[2], new.display().to_string());
        }

        // An argument that only resembles the old folder is never touched.
        let elsewhere = root.path().join("gptragent-copy");
        let kept = project_config_in(stdio("gptragent", &elsewhere, "gptragent"), root.path());
        assert_eq!(args_of(&kept)[2], elsewhere.display().to_string());

        // An extension that was never renamed is returned as it was.
        let other = stdio("bioroffice", &root.path().join("bioroffice"), "bioroffice");
        assert_eq!(project_config_in(other.clone(), root.path()), other);
    }

    /// The folder argument is compared as a path, as the start migration
    /// compares it: a spelling with a trailing separator names the same folder,
    /// and a projection that compared strings would leave it pointing at the
    /// folder the migration had just moved away.
    #[test]
    fn a_folder_argument_with_a_trailing_separator_follows_the_move_too() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("gptragent");
        let new = root.path().join("gptr");
        std::fs::create_dir(&new).unwrap();
        let trailing = PathBuf::from(format!("{}{}", old.display(), std::path::MAIN_SEPARATOR));
        let after = project_config_in(stdio("gptragent", &trailing, "gptragent"), root.path());
        assert_eq!(args_of(&after)[2], new.display().to_string());
    }

    #[test]
    fn a_roster_that_already_holds_the_new_id_keeps_its_old_entry_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let old = stdio("gptragent", &root.path().join("gptragent"), "gptragent");
        let new = stdio("gptr", &root.path().join("gptr"), "gptr");
        let projected = project_configs_in(vec![old.clone(), new.clone()], root.path());
        assert_eq!(projected, vec![old, new]);
    }

    #[test]
    fn the_table_parses() {
        let renames = parse(RENAMES_JSON).expect("extension_renames.json must parse and validate");
        assert_eq!(renames.len(), 26);
        assert!(renames.contains(&permanent_gptr_rename()));
    }

    /// The table stated once where a person reviews it. A row is never removed.
    fn permanent_gptr_rename() -> ExtensionRename {
        ExtensionRename {
            from: "gptragent".into(),
            previous_ids: Vec::new(),
            to: "gptr".into(),
            note: Some(
                "gptr Agent's extension id, renamed with the owner's approval on 2026-11-28. \
                 The BAAM registry id stays gptragent."
                    .into(),
            ),
        }
    }

    #[test]
    fn every_name_survives_both_key_reductions() {
        for rename in renames() {
            for name in rename.ids() {
                assert_eq!(name_to_key(name), name);
                assert!(is_stable_key(name), "{name}");
            }
        }
    }

    #[test]
    fn a_malformed_table_is_refused() {
        let bad = [
            r#"{"version":2,"renames":[]}"#,
            r#"{"version":1,"renames":[{"from":"a","to":"a"}]}"#,
            r#"{"version":1,"renames":[{"from":"a","to":"b"},{"from":"a","to":"c"}]}"#,
            r#"{"version":1,"renames":[{"from":"a","to":"c"},{"from":"b","to":"c"}]}"#,
            r#"{"version":1,"renames":[{"from":"a","to":"b"},{"from":"b","to":"c"}]}"#,
            r#"{"version":1,"renames":[{"from":"Gptr Agent","to":"gptr"}]}"#,
            r#"{"version":1,"renames":[{"from":"a","to":"b","extra":1}]}"#,
            r#"{"version":1,"renames":[{"from":"a","to":"b","previous_ids":["c","a"]}]}"#,
            r#"{"version":1,"renames":[{"from":"a","to":"b","previous_ids":["c"]},{"from":"c","to":"d"}]}"#,
        ];
        for text in bad {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn keys_resolve_one_way_and_list_every_name() {
        assert_eq!(current_key("gptragent"), "gptr");
        assert_eq!(current_key("gptr"), "gptr");
        assert_eq!(current_key("developer"), "developer");
        assert_eq!(all_keys("gptragent"), vec!["gptr", "gptragent"]);
        assert_eq!(all_keys("gptr"), vec!["gptr", "gptragent"]);
        assert_eq!(all_keys("developer"), vec!["developer"]);
    }

    #[test]
    fn repeated_entries_under_one_spelling_are_not_distinct_extension_ids() {
        let rename = rename_of("chemoinformatics").unwrap();
        for id in rename.ids() {
            assert!(!rename.has_multiple_ids(&[id.to_owned(), id.to_owned()]));
        }
        assert!(rename.has_multiple_ids(&[
            "chemoinformaticsagent".to_owned(),
            "chemoinformaticsagent".to_owned(),
            "chemoinformatics".to_owned(),
        ]));
    }

    #[test]
    fn chemoinformatics_projects_each_historical_id_without_moving_its_path() {
        let root = tempfile::tempdir().unwrap();
        let old = stdio(
            "chemoinformaticsagent",
            &root.path().join("chemoinformatics"),
            "notes",
        );
        let intermediate = stdio(
            "chemoinformatics",
            &root.path().join("chemoinformatics"),
            "notes",
        );
        let current = stdio(
            "chemoinformatics-tools",
            &root.path().join("chemoinformatics-tools"),
            "notes",
        );
        for one in [&old, &intermediate] {
            let projected = project_configs_in(vec![one.clone()], root.path());
            assert_eq!(projected[0].key(), "chemoinformatics-tools");
            assert_eq!(args_of(&projected[0]), args_of(one));
        }
        for pair in [
            vec![old.clone(), intermediate.clone()],
            vec![current.clone(), intermediate.clone()],
            vec![current, old],
        ] {
            assert_eq!(project_configs_in(pair.clone(), root.path()), pair);
            assert_eq!(held_notices(&pair).len(), 1);
        }
        assert_eq!(
            tool_name_spellings("chemoinformatics-tools__notes"),
            [
                "chemoinformatics-tools__notes",
                "chemoinformaticsagent__notes",
                "chemoinformatics__notes",
            ],
        );
    }

    #[test]
    fn one_persisted_installation_requires_an_unambiguous_complete_row() {
        let rename = rename_of("gptragent").unwrap();
        let mut rows = serde_yaml::Mapping::new();
        let config = ExtensionConfig::stdio("gptr", "fixture-notes", "", 30u64);
        let entry = crate::config::ExtensionEntry {
            enabled: true,
            config: config.clone(),
        };
        rows.insert("gptr".into(), serde_yaml::to_value(entry).unwrap());
        assert_eq!(single_persisted_installation(rename, &rows), Some(config));
        rows.insert("gptragent".into(), "unknown row".into());
        assert_eq!(single_persisted_installation(rename, &rows), None);
    }

    #[test]
    fn a_tool_name_is_renamed_only_at_its_prefix() {
        assert_eq!(current_tool_name("gptragent__r"), "gptr__r");
        assert_eq!(current_tool_name("gptragent__a__b"), "gptr__a__b");
        assert_eq!(current_tool_name("gptr__r"), "gptr__r");
        assert_eq!(current_tool_name("gptragentx__r"), "gptragentx__r");
        assert_eq!(current_tool_name("x__gptragent__r"), "x__gptragent__r");
        assert_eq!(current_tool_name("gptragent"), "gptragent");
        assert_eq!(current_tool_name("r"), "r");
    }

    #[test]
    fn an_affirmative_alias_needs_one_saved_live_and_configured_implementation() {
        let rename = rename_touching("gptr").unwrap();
        let old = ExtensionConfig::stdio("gptragent", "fixture-notes", "", 30u64);
        let current = ExtensionConfig::stdio("gptr", "fixture-notes", "", 30u64);
        let other = ExtensionConfig::stdio("gptr", "fixture-other", "", 30u64);
        assert!(roster_proves_installation(
            rename,
            std::slice::from_ref(&old),
            std::slice::from_ref(&current),
            &old
        ));
        assert!(!roster_proves_installation(
            rename,
            &[old.clone(), other.clone()],
            std::slice::from_ref(&other),
            &old
        ));
        assert!(!roster_proves_installation(
            rename,
            std::slice::from_ref(&old),
            &[current, other.clone()],
            &old
        ));
        assert!(!roster_proves_installation(
            rename,
            std::slice::from_ref(&other),
            std::slice::from_ref(&other),
            &old
        ));
        assert_eq!(tool_name_spellings("gptr__read").len(), 2);
    }

    #[test]
    fn a_judge_tests_every_spelling_of_a_tool() {
        assert_eq!(tool_name_aliases("gptr__r"), vec!["gptr__r"]);
        APPROVAL_IDENTITIES.sync_scope(vec!["gptr"], || {
            let names = |name: &str| -> Vec<String> {
                tool_name_aliases(name)
                    .into_iter()
                    .map(Cow::into_owned)
                    .collect()
            };
            assert_eq!(names("gptr__r"), vec!["gptr__r", "gptragent__r"]);
            assert_eq!(names("gptragent__r"), vec!["gptr__r", "gptragent__r"]);
            assert_eq!(names("developer__shell"), vec!["developer__shell"]);
            assert_eq!(names("shell"), vec!["shell"]);
        });
    }
}
