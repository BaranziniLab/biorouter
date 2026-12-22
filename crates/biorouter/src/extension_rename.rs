//! Storage compatibility for renamed extensions. Current clients project the
//! runtime id, while shared configuration retains the id understood by older
//! readers. Startup reconciles identity records under the package lease. It
//! preserves installation directories and never builds package environments.
//!
//! The separately invoked journaled migration is available to tooling that
//! can establish that all participating clients understand the new id.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};

use crate::agents::ExtensionConfig;
use crate::config::extension_renames::{self, project_config_in, ExtensionRename};
use crate::config::extensions::{name_to_key, ExtensionEntry};
use crate::config::paths::Paths;
use crate::config::Config;
use crate::privacy::provenance::ExtensionProvenance;

/// `<config>/extension-renames/`, where a move in progress keeps its journal.
pub const JOURNAL_DIR: &str = "extension-renames";
const EXTENSIONS_CONFIG_KEY: &str = "extensions";
const JOURNAL_VERSION: u32 = 1;
/// How often a contended install lock is asked for before the move waits for
/// the next start, and the pause between asks (`Run::lock`).
const LOCK_ATTEMPTS: u32 = 20;
const LOCK_RETRY_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// The name an installer gives a bundle whose manifest declares
/// `manifest_name`: the current id when the manifest names an old one
/// (`gptragent` and `GptrAgent` both install as `gptr`), and the manifest's
/// own spelling otherwise (`CDWAgent` stays `CDWAgent`).
pub fn installed_name(manifest_name: &str) -> String {
    match extension_renames::rename_of(&name_to_key(manifest_name)) {
        Some(rename) => rename.to.clone(),
        None => manifest_name.to_owned(),
    }
}

/// Whether a bundle declaring `manifest_name` is the extension a registry row
/// names `expected`. Every id the extension has had counts, so a row that still
/// says `gptragent` accepts a bundle that says `gptr`, and the reverse.
pub fn is_same_extension(manifest_name: &str, expected: &str) -> bool {
    let expected = name_to_key(expected);
    let bundled = name_to_key(manifest_name);
    extension_renames::all_keys(&expected).contains(&bundled.as_str())
}

/// The provenance record that makes a renamed extension's CURRENT id private in
/// a build that predates the rename, when nothing else records where it came
/// from.
///
/// ⚠ **Why it exists.** Only a marketplace install records provenance. A local
/// install (`biorouter extension install ./gptragent.brxt`, a double-clicked
/// bundle, the desktop's file install) records none, and it is private only by
/// name. Once its config says `gptr` (moved at start, installed under the
/// current id, or written back through the projection), a build that shares
/// this config folder but predates the rename (a lagging terminal CLI, an older
/// desktop beside a newer one) knows neither `gptr` in its compiled set nor any
/// record, and classifies it Public. Every build since DR-23 unions the
/// registry ids of the records found by an entry's key, so a record keyed `gptr`
/// naming the OLD id, which every such build has in its set, keeps it private
/// there. A record can only raise a tier, so a stray one costs nothing.
///
/// gptr, the example above, is public since owner decision 63 (2026-12-05), so
/// its record now matters only to a build from before that decision, which
/// still compiles `gptragent` as private. The rule is unchanged for every
/// renamed extension that is private today.
///
/// No `source_url`: it is not a marketplace install, and a marketplace delete
/// (`marketplace_installs_for_registry_id`) must not take it for one.
fn identity_record(rename: &ExtensionRename, install_dir: Option<&Path>) -> ExtensionProvenance {
    ExtensionProvenance {
        install_id: None,
        registry_id: rename.from.clone(),
        install_dir: install_dir.map(|dir| dir.display().to_string()),
        source_url: None,
        bundle_sha256: None,
        recorded_at: Some(chrono::Utc::now().to_rfc3339()),
        ..Default::default()
    }
}

/// The folder a `uv run --directory <folder>` config runs from, as written.
fn directory_arg(config: &ExtensionConfig) -> Option<&str> {
    let args = args_of(config);
    args.iter()
        .position(|arg| arg == "--directory")
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
}

// The older classifier joins a normalized receipt id to its exact private-name set.
fn older_reader_recognizes(registry_id: &str, rename: &ExtensionRename) -> bool {
    let key = name_to_key(registry_id);
    key == rename.from
        || (!rename.previous_ids.is_empty()
            && rename.contains(&key)
            && rename
                .ids()
                .all(|id| !crate::privacy::extensions::is_registry_private(id)))
}

/// Record [`identity_record`] for `config` when it is an entry of a renamed
/// extension's current id that no record names yet: none keyed by the current
/// id, and none keyed by the old id that an older build would find through
/// this config's folder (that one moves with the start migration). Returns
/// whether a record was written.
pub fn record_identity_if_missing(
    records: &dyn ProvenanceRecords,
    config: &ExtensionConfig,
) -> std::io::Result<bool> {
    if matches!(
        config,
        ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. }
    ) {
        return Ok(false);
    }
    let key = config.key();
    let Some(rename) = extension_renames::old_keys(&key)
        .next()
        .and_then(extension_renames::rename_of)
    else {
        return Ok(false);
    };
    if let Some(existing) = records.get(&key) {
        if older_reader_recognizes(&existing.registry_id, rename) {
            return Ok(false);
        }
        return Err(std::io::Error::other(
            "The current extension id already has conflicting provenance",
        ));
    }
    let folder = directory_arg(config);
    // An older build joins a record to an entry by its key or by an argument
    // EQUAL to the record's folder, so this is the string test it makes.
    let old_record_finds_it = records.get(&rename.from).is_some_and(|old| {
        older_reader_recognizes(&old.registry_id, rename)
            && folder.is_some()
            && old.install_dir.as_deref() == folder
    });
    if old_record_finds_it {
        return Ok(false);
    }
    records.record(&key, identity_record(rename, folder.map(Path::new)))?;
    Ok(true)
}

/// A manifest can use a historical spelling only when it identifies one installation.
pub fn check_package_target(target: &str, declared: &str) -> anyhow::Result<()> {
    let key = name_to_key(target);
    let exact = key == name_to_key(declared);
    let rename = extension_renames::rename_touching(&key);
    if let Some(rename) = rename.filter(|rename| !exact || !rename.previous_ids.is_empty()) {
        let ids = extension_renames::raw_configured_keys()?;
        anyhow::ensure!(
            !rename.has_multiple_ids(&ids),
            "Multiple names for this extension are separately configured. This bundle cannot replace the other installation."
        );
    }
    anyhow::ensure!(
        exact || is_same_extension(target, declared),
        "The bundle names a different extension."
    );
    Ok(())
}

/// A current-id store entry is still visible to an older client. Keep its privacy receipt
/// recognizable to that reader when a marketplace reinstall replaces the existing receipt.
pub fn check_marketplace_identity(name: &str, registry_id: &str) -> anyhow::Result<()> {
    let key = name_to_key(name);
    if let Some(rename) = extension_renames::renames().iter().find(|r| r.to == key) {
        if !older_reader_recognizes(registry_id, rename)
            && crate::config::extensions::entry_for_removal(&key)?.is_some()
        {
            anyhow::bail!("This marketplace identity cannot preserve the privacy of an existing {key} configuration for older clients.");
        }
    }
    Ok(())
}

pub(crate) const SURVIVORS_KEY: &str = "extension_rename_survivors";
pub(crate) type Survivors = std::collections::BTreeMap<String, String>;

pub(crate) fn survivors(values: &Mapping) -> Result<Survivors, serde_yaml::Error> {
    let mut selected: Survivors = values
        .get(SURVIVORS_KEY)
        .cloned()
        .map(serde_yaml::from_value)
        .transpose()?
        .unwrap_or_default();
    let rows = values
        .get(EXTENSIONS_CONFIG_KEY)
        .and_then(Value::as_mapping);
    selected.retain(|_, id| {
        rows.is_some_and(|rows| {
            rows.values().any(|row| {
                row.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name_to_key(name) == *id)
            })
        })
    });
    Ok(selected)
}

pub(crate) fn surviving_id(rename: &ExtensionRename) -> Option<String> {
    Config::global()
        .get_persisted_param::<Survivors>(SURVIVORS_KEY)
        .ok()?
        .remove(&rename.to)
}

/// Preserve the durable spelling of a family install whose displayed id was projected.
pub(crate) fn restore_projected_family_ids(
    outgoing: &mut Mapping,
    original: &Mapping,
) -> std::io::Result<()> {
    for rename in extension_renames::renames()
        .iter()
        .filter(|rename| !rename.previous_ids.is_empty())
    {
        let Some(installed) = extension_renames::single_persisted_installation(rename, original)
        else {
            continue;
        };
        if installed.key() == rename.to {
            continue;
        }
        let Some((stored_key, _)) = original.iter().find(|(_, row)| {
            row.get("name").and_then(Value::as_str) == Some(installed.name().as_str())
        }) else {
            continue;
        };
        let current_key = Value::from(rename.to.as_str());
        if !outgoing.contains_key(&current_key) {
            continue;
        }
        if outgoing.contains_key(stored_key) && stored_key != &current_key {
            return Err(std::io::Error::other(
                "The stored extension key is occupied",
            ));
        }
        let mut current = outgoing.remove(&current_key).expect("the key is present");
        let row = current
            .as_mapping_mut()
            .ok_or_else(|| std::io::Error::other("Invalid extension row"))?;
        if row.get("name").and_then(Value::as_str) != Some(rename.to.as_str()) {
            return Err(std::io::Error::other(
                "The projected extension key is occupied",
            ));
        }
        row.insert(Value::from("name"), Value::from(installed.name()));
        outgoing.insert(stored_key.clone(), current);
    }
    Ok(())
}

/// Keep the original serialized id while older applications share this file.
/// Only the name changes. The existing launch path and custom mapping keys remain usable.
pub(crate) fn keep_compatible_ids(
    rows: &mut Mapping,
    records: &dyn ProvenanceRecords,
    survivors: &Survivors,
) -> std::io::Result<bool> {
    let mut changed = false;
    for rename in extension_renames::renames() {
        if !rename.previous_ids.is_empty() {
            continue;
        }
        let mut current = Vec::new();
        let mut old = false;
        for (key, row) in rows.iter() {
            let Ok(entry) = serde_yaml::from_value::<ExtensionEntry>(row.clone()) else {
                continue;
            };
            let id = entry.config.key();
            old |= id == rename.from;
            if id == rename.to {
                current.push(key.clone());
            }
        }
        if current.is_empty() {
            continue;
        }
        if old || current.len() != 1 || survivors.get(&rename.to) == Some(&rename.to) {
            for key in &current {
                let entry: ExtensionEntry = serde_yaml::from_value(rows[key].clone())
                    .map_err(|error| std::io::Error::other(crate::logging::yaml_error(&error)))?;
                record_identity_if_missing(records, &entry.config)?;
            }
            continue;
        }
        let key = &current[0];
        let old_key = Value::String(rename.from.clone());
        let rekey = key.as_str() == Some(rename.to.as_str());
        if rekey && rows.contains_key(&old_key) {
            return Err(std::io::Error::other(
                "The legacy extension key is occupied",
            ));
        }
        let row = rows
            .get_mut(key)
            .and_then(Value::as_mapping_mut)
            .ok_or_else(|| std::io::Error::other("Invalid extension row"))?;
        row.insert(Value::from("name"), Value::from(rename.from.as_str()));
        if rekey {
            let row = rows.remove(key).expect("the inspected row is present");
            rows.insert(old_key, row);
        }
        changed = true;
    }
    Ok(changed)
}

/// Where the move of one rename got to. Recorded in the journal after each
/// step; the steps themselves decide from what they find on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The journal is on disk; nothing has moved yet.
    Journaled,
    /// The provenance record is under the new id as well.
    ProvenanceCopied,
    /// The install folder is under the new id.
    FolderMoved,
    /// `config.yaml` names the new id.
    ConfigWritten,
    /// The record under the old id is gone.
    OldRecordRetired,
}

impl Phase {
    /// Every phase, in order.
    pub const ALL: [Phase; 5] = [
        Phase::Journaled,
        Phase::ProvenanceCopied,
        Phase::FolderMoved,
        Phase::ConfigWritten,
        Phase::OldRecordRetired,
    ];
}

/// What one start did for one rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameOutcome {
    /// Nothing names the old id.
    NothingToDo,
    /// The move is complete.
    Migrated,
    /// An install of either id holds its lock. Retried at the next start.
    Contended,
    /// Both ids are in use, or something else points into the old folder.
    /// Nothing was changed; both names stay private by name.
    Conflict(String),
    /// [`migrate_stopping_after`] stopped here, as a crash would.
    Stopped(Phase),
    /// A step failed. Everything before it stands, and the next start retries.
    Failed {
        reached: Option<Phase>,
        error: String,
    },
}

/// The provenance store, as the move uses it. The file store in production
/// ([`ProvenanceFile`]); an in-memory one in tests.
pub trait ProvenanceRecords {
    /// The record keyed `key`, if any.
    fn get(&self, key: &str) -> Option<ExtensionProvenance>;
    /// Record `record` under `key`. A record without an `install_id` is given
    /// a fresh one.
    fn record(&self, key: &str, record: ExtensionProvenance) -> std::io::Result<()>;
    /// Remove the record keyed `key` while it is still exactly `expected`.
    fn remove_if_matches(&self, key: &str, expected: &ExtensionProvenance)
        -> std::io::Result<bool>;
}

/// `extension-provenance.json`, through [`crate::privacy::provenance`].
pub struct ProvenanceFile;

impl ProvenanceRecords for ProvenanceFile {
    fn get(&self, key: &str) -> Option<ExtensionProvenance> {
        crate::privacy::provenance::extension_provenance_for_key(key)
    }

    fn record(&self, key: &str, record: ExtensionProvenance) -> std::io::Result<()> {
        crate::privacy::provenance::record(key, record)
    }

    fn remove_if_matches(
        &self,
        key: &str,
        expected: &ExtensionProvenance,
    ) -> std::io::Result<bool> {
        crate::privacy::provenance::remove_extension_provenance_if_matches(key, expected)
    }
}

/// Everything the move reads and writes. [`MigrationEnv::global`] in
/// production; temporary directories and an in-memory record store in tests.
pub struct MigrationEnv<'a> {
    pub config: &'a Config,
    /// `<config>/extensions`.
    pub extensions_root: PathBuf,
    /// `<config>/extension-renames`.
    pub journal_dir: PathBuf,
    /// `<config>/extension-install-locks`, shared with the install transaction.
    pub lock_dir: PathBuf,
    pub provenance: &'a dyn ProvenanceRecords,
    /// An explicitly administered move may supply a post-move callback.
    pub resync: &'a dyn Fn(&Path),
}

impl MigrationEnv<'static> {
    /// The real stores of this process.
    pub fn global() -> Self {
        Self {
            config: Config::global(),
            extensions_root: crate::extension_install::brxt::extensions_root(),
            journal_dir: Paths::in_config_dir(JOURNAL_DIR),
            lock_dir: crate::extension_install::transaction::install_lock_root(),
            provenance: &ProvenanceFile,
            resync: &|_| {},
        }
    }
}

/// Reconcile persisted ids while preserving executable locations shared with older clients.
pub fn migrate_on_start() {
    let configured = match extension_renames::raw_configured_keys() {
        Ok(keys) => keys,
        Err(error) => {
            tracing::warn!(
                error = error.for_log(),
                "Could not read persisted extension ids"
            );
            return;
        }
    };
    let env = MigrationEnv::global();
    let mut leases = Vec::new();
    let mut interrupted = Vec::new();
    for rename in extension_renames::renames() {
        if !rename.previous_ids.is_empty() {
            continue;
        }
        let job = Move::new(&env, rename);
        let journal = read_journal(&job.journal_path).filter(|journal| {
            journal.version == JOURNAL_VERSION
                && journal.from == rename.from
                && journal.to == rename.to
                && Path::new(&journal.old_dir) == job.old_dir
                && Path::new(&journal.new_dir) == job.new_dir
        });
        if !configured.contains(&rename.to) && journal.is_none() {
            continue;
        }
        match crate::extension_install::transaction::acquire_package_lease(&rename.to) {
            Ok(lease) => leases.push(lease),
            Err(error) => {
                tracing::warn!(%error, "Deferred extension identity reconciliation");
                return;
            }
        }
        if journal.is_some_and(|entry| entry.phase >= Phase::ProvenanceCopied)
            && matches!(std::fs::symlink_metadata(&job.old_dir), Err(ref error) if error.kind() == std::io::ErrorKind::NotFound)
            && std::fs::symlink_metadata(&job.new_dir).is_ok_and(|entry| entry.is_dir())
        {
            interrupted.push(job);
        }
    }
    if leases.is_empty() {
        return;
    }
    let result = Config::global().update_values(|values| {
        let survivors = survivors(values)?;
        let Some(rows) = values
            .get_mut(EXTENSIONS_CONFIG_KEY)
            .and_then(Value::as_mapping_mut)
        else {
            return Ok(None);
        };
        let mut changed = keep_compatible_ids(rows, &ProvenanceFile, &survivors)?;
        // Older candidates may have stopped after the on-disk move but before publishing its path.
        // Carry only that journal's exact installer --directory pair into the legacy-readable row.
        for job in &interrupted {
            let candidates: Vec<_> = rows
                .iter()
                .filter_map(|(key, row)| {
                    let entry = serde_yaml::from_value::<ExtensionEntry>(row.clone()).ok()?;
                    [job.rename.from.as_str(), job.rename.to.as_str()]
                        .contains(&entry.config.key().as_str())
                        .then_some(key.clone())
                })
                .collect();
            let [key] = candidates.as_slice() else {
                continue;
            };
            let Some(args) = rows
                .get_mut(key)
                .and_then(|row| row.get_mut("args"))
                .and_then(Value::as_sequence_mut)
            else {
                continue;
            };
            if let Some(i) = args.windows(2).position(|pair| {
                pair[0].as_str() == Some("--directory")
                    && pair[1]
                        .as_str()
                        .is_some_and(|arg| Path::new(arg) == job.old_dir)
            }) {
                args[i + 1] = Value::String(job.new_dir.display().to_string());
                changed = true;
            }
        }
        Ok(changed.then_some(()))
    });
    if let Err(error) = result {
        tracing::error!(
            error = error.for_log(),
            "Could not establish compatible extension identities"
        );
    }
}

/// The move for every rename in the table, on `env`.
pub fn migrate(env: &MigrationEnv<'_>) -> Vec<(&'static ExtensionRename, RenameOutcome)> {
    extension_renames::renames()
        .iter()
        .map(|rename| (rename, migrate_one(env, rename, None)))
        .collect()
}

/// [`migrate`], stopping after `phase` as a crash there would. A test seam: the
/// state it leaves is one the crash table above says runs.
#[doc(hidden)]
pub fn migrate_stopping_after(
    env: &MigrationEnv<'_>,
    phase: Phase,
) -> Vec<(&'static ExtensionRename, RenameOutcome)> {
    extension_renames::renames()
        .iter()
        .map(|rename| (rename, migrate_one(env, rename, Some(phase))))
        .collect()
}

fn migrate_one(
    env: &MigrationEnv<'_>,
    rename: &ExtensionRename,
    stop_after: Option<Phase>,
) -> RenameOutcome {
    if !rename.previous_ids.is_empty() {
        return RenameOutcome::NothingToDo;
    }
    let job = Move::new(env, rename);
    match job.is_needed() {
        Ok(true) => {}
        Ok(false) => return RenameOutcome::NothingToDo,
        Err(error) => {
            return RenameOutcome::Failed {
                reached: None,
                error,
            }
        }
    }
    // Held until this function returns, whatever it returns.
    let _locks = match job.lock() {
        Ok(locks) => locks,
        Err(outcome) => return outcome,
    };
    match job.conflict() {
        Ok(None) => {}
        Ok(Some(reason)) => return RenameOutcome::Conflict(reason),
        Err(error) => {
            return RenameOutcome::Failed {
                reached: None,
                error,
            }
        }
    }
    let mut journal = job.journal();
    let mut reached = None;
    for phase in Phase::ALL {
        if let Err(error) = job
            .step(phase)
            .and_then(|()| job.record_phase(&mut journal, phase))
        {
            return RenameOutcome::Failed { reached, error };
        }
        reached = Some(phase);
        if stop_after == Some(phase) {
            return RenameOutcome::Stopped(phase);
        }
    }
    match std::fs::remove_file(&job.journal_path) {
        Ok(()) => RenameOutcome::Migrated,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => RenameOutcome::Migrated,
        Err(error) => RenameOutcome::Failed {
            reached,
            error: format!("could not remove the rename journal: {error}"),
        },
    }
}

/// One rename's move, on one environment.
struct Move<'e, 'a> {
    env: &'e MigrationEnv<'a>,
    rename: &'e ExtensionRename,
    old_dir: PathBuf,
    new_dir: PathBuf,
    journal_path: PathBuf,
}

impl<'e, 'a> Move<'e, 'a> {
    fn new(env: &'e MigrationEnv<'a>, rename: &'e ExtensionRename) -> Self {
        Self {
            env,
            rename,
            old_dir: env.extensions_root.join(&rename.from),
            new_dir: env.extensions_root.join(&rename.to),
            journal_path: env.journal_dir.join(format!("{}.json", rename.from)),
        }
    }

    /// `config.yaml` as the move judges it. `resolve_spellings` also resolves
    /// every absolute path the entries name, to find one that reaches the old
    /// folder under another spelling; only the conflict check under the locks
    /// asks for it, so the fast exit stats nothing.
    fn view(&self, resolve_spellings: bool) -> Result<ConfigView, String> {
        let values = read_values(self.env.config)
            .map_err(|error| format!("could not read config.yaml: {error}"))?;
        let canonical_old = resolve_spellings
            .then(|| std::fs::canonicalize(&self.old_dir).ok())
            .flatten();
        Ok(view_config(
            &values,
            self.rename,
            &self.old_dir,
            canonical_old.as_deref(),
        ))
    }

    /// Whether the old folder is an install this move carries: it is there,
    /// the new one is not, and a config entry of either id runs from it. A
    /// folder no entry runs from, such as an install parked at its credential
    /// step (its claim names the folder) or what an uninstall left behind
    /// (perhaps with its provenance record), is left where it is: moving it
    /// would only break the claim or carry the leftover under the new id.
    fn folder_moves(&self, view: &ConfigView) -> bool {
        present(&self.old_dir) && !present(&self.new_dir) && view.entries_use_old_folder
    }

    /// Where the extension's folder is once this move is done: the new folder
    /// when it moves or is already there, otherwise wherever its entry runs
    /// from (the old folder included, when nothing moves it).
    fn folder_after_move(&self, view: &ConfigView) -> Option<PathBuf> {
        if present(&self.new_dir) || self.folder_moves(view) {
            return Some(self.new_dir.clone());
        }
        view.directories.first().map(PathBuf::from)
    }

    /// Step 1, the fast exit: whether anything still names the old id. Every
    /// start after the first answers `false` here, without taking a lock.
    fn is_needed(&self) -> Result<bool, String> {
        let view = self.view(false)?;
        Ok(!view.old_entries.is_empty()
            || self.folder_moves(&view)
            || self.env.provenance.get(&self.rename.from).is_some()
            || present(&self.journal_path))
    }

    /// Step 2: both install locks, in sorted order, so a move and an install
    /// of either id never interleave.
    fn lock(&self) -> Result<Vec<std::fs::File>, RenameOutcome> {
        let failed = |error: String| RenameOutcome::Failed {
            reached: None,
            error,
        };
        let mut keys = [self.rename.from.as_str(), self.rename.to.as_str()];
        keys.sort_unstable();
        let mut locks = Vec::with_capacity(keys.len());
        for key in keys {
            let lock = crate::extension_install::transaction::open_install_lock_file_in(
                &self.env.lock_dir,
                key,
            )
            .map_err(|error| failed(format!("could not open the install lock: {error}")))?;
            // A lock this process just released can still read as held for a
            // moment: a child forked between another thread's open and its
            // exec holds a copy of that open file, and with it the `flock`,
            // until the exec closes it (measured: the migration tests read
            // Contended whenever the hook tests spawned commands beside
            // them). So a contended lock is asked again for a short while
            // before the move is left for the next start; an install that
            // really holds it holds it far longer.
            let mut attempts = 0;
            loop {
                match fs2::FileExt::try_lock_exclusive(&lock) {
                    Ok(()) => break,
                    Err(error)
                        if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                    {
                        attempts += 1;
                        if attempts >= LOCK_ATTEMPTS {
                            return Err(RenameOutcome::Contended);
                        }
                        std::thread::sleep(LOCK_RETRY_PAUSE);
                    }
                    Err(error) => {
                        return Err(failed(format!("could not take the install lock: {error}")));
                    }
                }
            }
            locks.push(lock);
        }
        Ok(locks)
    }

    /// Step 3, judged under the locks.
    fn conflict(&self) -> Result<Option<String>, String> {
        let view = self.view(true)?;
        Ok(conflict(
            &view,
            self.rename,
            present(&self.old_dir),
            present(&self.new_dir),
        ))
    }

    /// Step 4: the journal this move left, or a new one.
    fn journal(&self) -> Journal {
        read_journal(&self.journal_path)
            .filter(|journal| journal.from == self.rename.from && journal.to == self.rename.to)
            .unwrap_or_else(|| Journal {
                version: JOURNAL_VERSION,
                from: self.rename.from.clone(),
                to: self.rename.to.clone(),
                old_dir: self.old_dir.display().to_string(),
                new_dir: self.new_dir.display().to_string(),
                phase: Phase::Journaled,
            })
    }

    fn record_phase(&self, journal: &mut Journal, phase: Phase) -> Result<(), String> {
        journal.phase = journal.phase.max(phase);
        write_journal(&self.journal_path, journal)
            .map_err(|error| format!("could not write the rename journal: {error}"))
    }

    /// Steps 4 to 8. Each decides from what it finds, so a step a crash
    /// interrupted, or one a previous start already did, is simply done again.
    fn step(&self, phase: Phase) -> Result<(), String> {
        match phase {
            // The journal itself, which `record_phase` writes.
            Phase::Journaled => Ok(()),
            Phase::ProvenanceCopied => self.copy_record(),
            Phase::FolderMoved => self.move_folder(),
            Phase::ConfigWritten => self.rewrite_config(),
            Phase::OldRecordRetired => self.retire_old_record(),
        }
    }

    /// Step 5. The record under the new id first: from here on the extension
    /// is found by either key, so an older build that knows only the old id
    /// still classifies it through the old record, and this build through
    /// either.
    ///
    /// A local install has no record to copy. It is private by name until
    /// step 7 names it `gptr`, which a build older than the rename does not
    /// know, so it is given the record such a build classifies it by
    /// ([`identity_record`]) before the config says the new id.
    ///
    /// A record already under the new id decides what happens:
    ///
    /// - a marketplace record of the same package (same registry id, with a
    ///   `source_url`): a previous start's copy, or a reinstall since. Kept.
    /// - an identity record (same registry id, no `source_url`), which a
    ///   config write leaves when it cannot tell the old record finds the
    ///   entry (the folder spelled another way), or a local install's own,
    ///   written while it still ran from the old folder: REPLACED by this
    ///   copy, so the marketplace record's `source_url` and digest are not
    ///   lost when step 8 retires it, and the folder is the one the move left.
    /// - a record of another package (another registry id): kept, and step 8
    ///   then keeps the old record too, the only one saying where this
    ///   install came from.
    fn copy_record(&self) -> Result<(), String> {
        let (from, to) = (&self.rename.from, &self.rename.to);
        let view = self.view(false)?;
        let folder = self.folder_after_move(&view);
        let wanted = match self.env.provenance.get(from) {
            Some(old) => moved_record(&old, &self.old_dir, folder.as_deref()),
            None => identity_record(self.rename, folder.as_deref()),
        };
        if !older_reader_recognizes(&wanted.registry_id, self.rename) {
            return Err(
                "The source provenance cannot verify the private identity for an older client"
                    .to_owned(),
            );
        }
        match self.env.provenance.get(to) {
            None => {}
            Some(existing) if existing.registry_id != wanted.registry_id => {
                return Err("The destination provenance belongs to another package".to_owned())
            }
            Some(existing) if existing.source_url.is_some() => return Ok(()),
            Some(existing)
                if existing.source_url == wanted.source_url
                    && existing.bundle_sha256 == wanted.bundle_sha256
                    && existing.install_dir == wanted.install_dir =>
            {
                return Ok(())
            }
            Some(_) => {}
        }
        self.env
            .provenance
            .record(to, wanted)
            .map_err(|error| format!("could not record provenance under `{to}`: {error}"))
    }

    /// Step 6: one rename within one directory.
    fn move_folder(&self) -> Result<(), String> {
        let (old_dir, new_dir) = (&self.old_dir, &self.new_dir);
        if !present(old_dir) {
            return Ok(());
        }
        if !self.folder_moves(&self.view(false)?) {
            tracing::info!(
                folder = %old_dir.display(),
                "left the unused folder of a renamed extension in place; it can be removed"
            );
            return Ok(());
        }
        std::fs::rename(old_dir, new_dir).map_err(|error| {
            format!(
                "could not move {} to {}: {error}",
                old_dir.display(),
                new_dir.display()
            )
        })?;
        crate::agents::skill_catalog::invalidate();
        (self.env.resync)(new_dir);
        Ok(())
    }

    /// Step 7: `config.yaml`, in one write.
    fn rewrite_config(&self) -> Result<(), String> {
        let root = &self.env.extensions_root;
        self.env
            .config
            .edit_values(|values| rewrite_config(values, self.rename, root))
            .map_err(|error| error.to_string())
            .and_then(|rewritten| rewritten)
            .map(|_| ())
            .map_err(|error| format!("could not rewrite config.yaml: {error}"))
    }

    /// Step 8: the old record goes only once the new one stands for the same
    /// package (the same registry id, and a `source_url` whenever the old
    /// record had one), and only while it is still the record found now (a
    /// reinstall since is left alone). Beside another package's record, or an
    /// identity record step 5 could not replace, it stays.
    fn retire_old_record(&self) -> Result<(), String> {
        let (from, to) = (&self.rename.from, &self.rename.to);
        let Some(old) = self.env.provenance.get(from) else {
            return Ok(());
        };
        let Some(new) = self.env.provenance.get(to) else {
            return Ok(());
        };
        if new.registry_id != old.registry_id
            || (old.source_url.is_some() && new.source_url.is_none())
        {
            tracing::info!(
                from = from.as_str(),
                to = to.as_str(),
                "kept the record under the old id: the record under the new id is not its copy"
            );
            return Ok(());
        }
        self.env
            .provenance
            .remove_if_matches(from, &old)
            .map(|_| ())
            .map_err(|error| format!("could not retire the record under `{from}`: {error}"))
    }
}

/// Why the move may not run on this state, or `None` when it may.
fn conflict(
    view: &ConfigView,
    rename: &ExtensionRename,
    old_present: bool,
    new_present: bool,
) -> Option<String> {
    let (from, to) = (&rename.from, &rename.to);
    if !view.old_entries.is_empty() && !view.new_entries.is_empty() {
        return Some(format!("config.yaml configures both `{from}` and `{to}`"));
    }
    if view.old_entries.len() > 1 {
        return Some(format!(
            "config.yaml configures `{from}` more than once ({})",
            view.old_entries.join(", ")
        ));
    }
    if view.new_entries.len() > 1 {
        return Some(format!(
            "config.yaml configures `{to}` more than once ({})",
            view.new_entries.join(", ")
        ));
    }
    if view.new_key_taken {
        return Some(format!(
            "config.yaml holds another extension under the key `{to}`"
        ));
    }
    // The move rewrites an argument that IS the folder, and nothing else.
    if old_present && !new_present && !view.unfollowable_uses_of_old_folder.is_empty() {
        return Some(format!(
            "the `{from}` folder is named by {} in a way the move cannot follow (a path \
             inside it, or the folder under another spelling)",
            view.unfollowable_uses_of_old_folder.join(", ")
        ));
    }
    // Only a folder that would move can break another entry running from it.
    if old_present && !new_present && !view.foreign_uses_of_old_folder.is_empty() {
        return Some(format!(
            "another extension ({}) runs from the `{from}` folder",
            view.foreign_uses_of_old_folder.join(", ")
        ));
    }
    if old_present
        && new_present
        && (!view.old_entries.is_empty()
            || view.new_entry_uses_old_folder
            || !view.unfollowable_uses_of_old_folder.is_empty())
    {
        return Some(format!(
            "both the `{from}` and the `{to}` folders exist, and the configuration still runs \
             from `{from}`"
        ));
    }
    None
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    version: u32,
    from: String,
    to: String,
    old_dir: String,
    new_dir: String,
    phase: Phase,
}

/// What `config.yaml` holds that the move cares about.
#[derive(Debug, Default)]
struct ConfigView {
    /// Map keys of the entries whose config names the old id.
    old_entries: Vec<String>,
    /// Map keys of the entries whose config names the new id.
    new_entries: Vec<String>,
    /// Whether an entry of the new id still runs from the old folder.
    new_entry_uses_old_folder: bool,
    /// Whether an entry of either id has an argument that IS the old folder,
    /// the one shape the move rewrites.
    entries_use_old_folder: bool,
    /// The `--directory` folders the entries of either id run from, as written.
    directories: Vec<String>,
    /// Map keys of entries of OTHER extensions that run from the old folder or
    /// from a path inside it.
    foreign_uses_of_old_folder: Vec<String>,
    /// Map keys of entries of either id that name the old folder in a way the
    /// move cannot rewrite: a path inside it, or the folder itself under
    /// another spelling (a symlinked base, found only when the view was asked
    /// to resolve spellings).
    unfollowable_uses_of_old_folder: Vec<String>,
    /// A map key equal to the new id held by an entry of another extension.
    new_key_taken: bool,
}

/// How a config names the old folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FolderUse {
    None,
    /// An argument that is the folder, as a path. The move rewrites it.
    Exact,
    /// A path inside the folder, or the folder under another spelling. The
    /// move cannot rewrite it, so the config would stop starting.
    Unfollowable,
}

fn folder_use(config: &ExtensionConfig, old_dir: &Path, canonical_old: Option<&Path>) -> FolderUse {
    let cmd = match config {
        ExtensionConfig::Stdio { cmd, .. } => Some(cmd.as_str()),
        _ => None,
    };
    let mut found = FolderUse::None;
    for value in cmd
        .into_iter()
        .chain(args_of(config).iter().map(String::as_str))
    {
        let path = Path::new(value);
        if !path.is_absolute() {
            continue;
        }
        let this = if path == old_dir {
            FolderUse::Exact
        } else if path.starts_with(old_dir)
            || canonical_old.is_some_and(|canonical_old| {
                std::fs::canonicalize(path).is_ok_and(|real| real.starts_with(canonical_old))
            })
        {
            FolderUse::Unfollowable
        } else {
            FolderUse::None
        };
        found = found.max(this);
    }
    found
}

fn view_config(
    values: &Mapping,
    rename: &ExtensionRename,
    old_dir: &Path,
    canonical_old: Option<&Path>,
) -> ConfigView {
    let mut view = ConfigView::default();
    let Some(Value::Mapping(extensions)) = values.get(EXTENSIONS_CONFIG_KEY) else {
        return view;
    };
    for (stored, raw) in extensions {
        let stored = match stored {
            Value::String(stored) => stored.clone(),
            _ => continue,
        };
        if stored == rename.to && serde_yaml::from_value::<ExtensionEntry>(raw.clone()).is_err() {
            view.new_key_taken = true;
        }
        let Ok(entry) = serde_yaml::from_value::<ExtensionEntry>(raw.clone()) else {
            continue;
        };
        let key = entry.config.key();
        // The worse of the config's values: one that names the folder exactly
        // AND one that reaches inside it make the config unfollowable.
        let uses = folder_use(&entry.config, old_dir, canonical_old);
        let uses_old_folder = uses == FolderUse::Exact;
        if key == rename.from || key == rename.to {
            view.entries_use_old_folder |= uses_old_folder;
            if uses == FolderUse::Unfollowable {
                view.unfollowable_uses_of_old_folder.push(stored.clone());
            }
            if let Some(directory) = directory_arg(&entry.config) {
                view.directories.push(directory.to_owned());
            }
        }
        if key == rename.from {
            view.old_entries.push(stored);
        } else if key == rename.to {
            view.new_entry_uses_old_folder |= uses_old_folder;
            view.new_entries.push(stored);
        } else {
            if uses != FolderUse::None {
                view.foreign_uses_of_old_folder.push(stored.clone());
            }
            if stored == rename.to {
                view.new_key_taken = true;
            }
        }
    }
    view
}

fn args_of(config: &ExtensionConfig) -> &[String] {
    match config {
        ExtensionConfig::Stdio { args, .. } => args,
        _ => &[],
    }
}

/// `config.yaml`'s own values, never the environment's. A read through
/// `edit_values` writes nothing, because nothing changes.
fn read_values(config: &Config) -> Result<Mapping, String> {
    config
        .edit_values(|values| values.clone())
        .map_err(|error| error.to_string())
}

fn present(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn read_journal(path: &Path) -> Option<Journal> {
    use std::io::Read;
    const MAX_JOURNAL_BYTES: u64 = 16 * 1024;
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_JOURNAL_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn write_journal(path: &Path, journal: &Journal) -> std::io::Result<()> {
    use std::io::Write;
    let directory = path
        .parent()
        .ok_or_else(|| std::io::Error::other("the journal has no folder"))?;
    std::fs::create_dir_all(directory)?;
    let body = serde_json::to_vec_pretty(journal).map_err(std::io::Error::other)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(&body)?;
    temp.as_file_mut().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Rewrite every entry of the renamed extension in `values` as the projection
/// reads it, under the new id's map key, in the same position. Other entries
/// keep their raw value, a malformed one included. Returns whether anything
/// changed.
fn rewrite_config(
    values: &mut Mapping,
    rename: &ExtensionRename,
    root: &Path,
) -> Result<bool, String> {
    let Some(Value::Mapping(extensions)) = values.get(EXTENSIONS_CONFIG_KEY) else {
        return Ok(false);
    };
    let old_dir = root.join(&rename.from);
    let raw_conflict = view_config(values, rename, &old_dir, None);
    if raw_conflict.new_key_taken
        || (!raw_conflict.old_entries.is_empty() && !raw_conflict.new_entries.is_empty())
    {
        return Err("The destination extension key changed before the configuration write".into());
    }
    let mut rewritten = Mapping::with_capacity(extensions.len());
    let mut changed = false;
    for (stored, raw) in extensions {
        let entry = serde_yaml::from_value::<ExtensionEntry>(raw.clone()).ok();
        let Some(entry) = entry.filter(|entry| {
            let key = entry.config.key();
            key == rename.from || key == rename.to
        }) else {
            rewritten.insert(stored.clone(), raw.clone());
            continue;
        };
        let projected = ExtensionEntry {
            enabled: entry.enabled,
            config: project_config_in(entry.config.clone(), root),
        };
        let target = Value::String(rename.to.clone());
        if projected == entry && *stored == target {
            rewritten.insert(stored.clone(), raw.clone());
            continue;
        }
        changed = true;
        let value = serde_yaml::to_value(&projected).map_err(|error| error.to_string())?;
        rewritten.insert(target, value);
    }
    if changed {
        values.insert(
            Value::String(EXTENSIONS_CONFIG_KEY.to_owned()),
            Value::Mapping(rewritten),
        );
    }
    Ok(changed)
}

/// The record the new id gets: the old one with the folder the extension runs
/// from after the move (`folder`) as its `install_dir` when it recorded the old
/// folder, and no `install_id`, so the store gives it a fresh one. A folder
/// that does not move keeps its recorded path.
///
/// ⚠ **Not the same `install_id`.** The provenance journal resolves which of
/// several upserts is live through `current/<key>` pointers that name an
/// install id, and folds its upserts into a map keyed by install id. One id
/// under two keys would let whichever upsert sorts last hide the other, so the
/// record under the new id could vanish while both exist.
fn moved_record(
    old: &ExtensionProvenance,
    old_dir: &Path,
    folder: Option<&Path>,
) -> ExtensionProvenance {
    let mut record = old.clone();
    record.install_id = None;
    if record.install_dir.as_deref().map(Path::new) == Some(old_dir) {
        if let Some(folder) = folder {
            record.install_dir = Some(folder.display().to_string());
        }
    }
    record
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::extension::Envs;
    use indexmap::IndexMap;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn a_projected_config_write_keeps_the_previous_exact_storage_key_and_id() {
        for id in ["chemoinformaticsagent", "chemoinformatics"] {
            let row = |name| {
                serde_yaml::to_value(serde_json::json!({
                    "enabled": false,
                    "type": "stdio",
                    "name": name,
                    "cmd": "uv",
                    "args": ["run", "--directory", "/tmp/managed-package", "fixture.py"]
                }))
                .unwrap()
            };
            let original = Mapping::from_iter([(Value::from("custom-key"), row(id))]);
            let mut outgoing = Mapping::from_iter([(
                Value::from("chemoinformatics-tools"),
                row("chemoinformatics-tools"),
            )]);
            restore_projected_family_ids(&mut outgoing, &original).unwrap();
            assert_eq!(outgoing, original);
        }
    }

    #[test]
    fn durable_ids_keep_the_exact_launch_and_reserve_every_occupied_key() {
        let rename = extension_renames::rename_of("gptragent").unwrap();
        assert!(older_reader_recognizes("GptrAgent", rename));
        assert!(!older_reader_recognizes("gptragent-1.0.0", rename));
        let records = MemoryRecords::default();
        let config = ExtensionConfig::stdio("gptr", "fixture-notes", "", 30u64);
        let row = serde_yaml::to_value(ExtensionEntry {
            enabled: false,
            config,
        })
        .unwrap();
        let mut rows = Mapping::new();
        rows.insert(Value::from("gptr"), row.clone());
        assert!(keep_compatible_ids(&mut rows, &records, &Survivors::new()).unwrap());
        let saved = &rows["gptragent"];
        assert_eq!(saved["name"], Value::from("gptragent"));
        assert_eq!(saved["cmd"], row["cmd"]);
        assert_eq!(saved["enabled"], Value::Bool(false));
        assert!(!keep_compatible_ids(&mut rows, &records, &Survivors::new()).unwrap());
        let mut blocked = Mapping::new();
        blocked.insert(Value::from("gptragent"), Value::from("unrecognized row"));
        blocked.insert(Value::from("gptr"), row.clone());
        let previous = blocked.clone();
        assert!(keep_compatible_ids(&mut blocked, &records, &Survivors::new()).is_err());
        assert_eq!(blocked, previous);
        let mut both = rows;
        both.insert(Value::from("gptr"), row);
        let previous = both.clone();
        *records.fail_writes.lock().unwrap() = true;
        assert!(keep_compatible_ids(&mut both, &records, &Survivors::new()).is_err());
        assert_eq!(both, previous);
    }

    const OLD_RECORD_ID: &str = "11111111-2222-3333-4444-555555555555";

    #[derive(Default)]
    struct MemoryRecords {
        records: Mutex<HashMap<String, ExtensionProvenance>>,
        fail_writes: Mutex<bool>,
    }

    impl MemoryRecords {
        fn all(&self) -> HashMap<String, ExtensionProvenance> {
            self.records.lock().unwrap().clone()
        }
    }

    impl ProvenanceRecords for MemoryRecords {
        fn get(&self, key: &str) -> Option<ExtensionProvenance> {
            self.records.lock().unwrap().get(key).cloned()
        }

        fn record(&self, key: &str, mut record: ExtensionProvenance) -> std::io::Result<()> {
            if *self.fail_writes.lock().unwrap() {
                return Err(std::io::Error::other("synthetic provenance write failure"));
            }
            if record.install_id.is_none() {
                record.install_id = Some(uuid::Uuid::new_v4().to_string());
            }
            self.records
                .lock()
                .unwrap()
                .insert(name_to_key(key), record);
            Ok(())
        }

        fn remove_if_matches(
            &self,
            key: &str,
            expected: &ExtensionProvenance,
        ) -> std::io::Result<bool> {
            let mut records = self.records.lock().unwrap();
            if records.get(key) == Some(expected) {
                records.remove(key);
                return Ok(true);
            }
            Ok(false)
        }
    }

    struct Fixture {
        dir: tempfile::TempDir,
        config: Config,
        records: MemoryRecords,
        resynced: Mutex<Vec<PathBuf>>,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("extensions")).unwrap();
            let config = Config::new_with_file_secrets(
                dir.path().join("config.yaml"),
                dir.path().join("secrets.yaml"),
            )
            .unwrap();
            Self {
                dir,
                config,
                records: MemoryRecords::default(),
                resynced: Mutex::new(Vec::new()),
            }
        }

        fn root(&self) -> PathBuf {
            self.dir.path().join("extensions")
        }

        fn old_dir(&self) -> PathBuf {
            self.root().join("gptragent")
        }

        fn new_dir(&self) -> PathBuf {
            self.root().join("gptr")
        }

        fn journal(&self) -> PathBuf {
            self.dir.path().join(JOURNAL_DIR).join("gptragent.json")
        }

        fn lock_dir(&self) -> PathBuf {
            self.dir.path().join("extension-install-locks")
        }

        fn stdio(&self, name: &str, dir: &Path) -> ExtensionConfig {
            ExtensionConfig::Stdio {
                name: name.to_owned(),
                description: "Work in a live R session.".to_owned(),
                cmd: "uv".to_owned(),
                args: vec![
                    "run".to_owned(),
                    "--directory".to_owned(),
                    dir.display().to_string(),
                    "gptragent".to_owned(),
                ],
                envs: Envs::new(HashMap::from([(
                    "GPTR_RSCRIPT".to_owned(),
                    "/opt/R/bin/Rscript".to_owned(),
                )])),
                env_keys: vec!["GPTR_TOKEN".to_owned()],
                timeout: Some(120),
                bundled: None,
                available_tools: vec!["sessions".to_owned(), "r".to_owned()],
            }
        }

        fn other(&self, name: &str) -> ExtensionEntry {
            ExtensionEntry {
                enabled: true,
                config: ExtensionConfig::stdio(name, "run-me", "another extension", 30_u64),
            }
        }

        fn write_entries(&self, entries: &[(&str, ExtensionEntry)]) {
            let map: IndexMap<String, ExtensionEntry> = entries
                .iter()
                .map(|(key, entry)| ((*key).to_owned(), entry.clone()))
                .collect();
            self.config.set_param(EXTENSIONS_CONFIG_KEY, &map).unwrap();
        }

        fn entries(&self) -> IndexMap<String, ExtensionEntry> {
            self.config
                .get_param(EXTENSIONS_CONFIG_KEY)
                .unwrap_or_default()
        }

        fn config_bytes(&self) -> Vec<u8> {
            std::fs::read(self.dir.path().join("config.yaml")).unwrap_or_default()
        }

        fn old_record(&self) -> ExtensionProvenance {
            ExtensionProvenance {
                install_id: Some(OLD_RECORD_ID.to_owned()),
                registry_id: "gptragent".to_owned(),
                install_dir: Some(self.old_dir().display().to_string()),
                source_url: Some(
                    "https://github.com/Broccolito/GptrAgent/releases/download/v0.1.2/gptragent.brxt"
                        .to_owned(),
                ),
                bundle_sha256: Some("6de59047".to_owned()),
                recorded_at: Some("2026-11-01T00:00:00Z".to_owned()),
                ..Default::default()
            }
        }

        /// A marketplace install of `gptragent` as an earlier release left it.
        fn install_old(&self) {
            std::fs::create_dir_all(self.old_dir().join(".venv")).unwrap();
            std::fs::write(self.old_dir().join(".venv/marker"), "venv").unwrap();
            self.write_entries(&[
                ("alpha", self.other("alpha")),
                (
                    "gptragent",
                    ExtensionEntry {
                        enabled: false,
                        config: self.stdio("gptragent", &self.old_dir()),
                    },
                ),
                ("omega", self.other("omega")),
            ]);
            self.records
                .records
                .lock()
                .unwrap()
                .insert("gptragent".to_owned(), self.old_record());
        }

        fn run(&self, stop_after: Option<Phase>) -> RenameOutcome {
            let resync = |dir: &Path| self.resynced.lock().unwrap().push(dir.to_path_buf());
            let env = MigrationEnv {
                config: &self.config,
                extensions_root: self.root(),
                journal_dir: self.dir.path().join(JOURNAL_DIR),
                lock_dir: self.lock_dir(),
                provenance: &self.records,
                resync: &resync,
            };
            let rename = extension_renames::rename_of("gptragent").expect("gptragent is renamed");
            migrate_one(&env, rename, stop_after)
        }

        /// The end state every path to completion must reach.
        fn assert_migrated(&self) {
            let entries = self.entries();
            assert_eq!(
                entries.keys().collect::<Vec<_>>(),
                ["alpha", "gptr", "omega"],
                "the entry moved to the new id in place"
            );
            let entry = &entries["gptr"];
            assert!(!entry.enabled, "the operator's switch is kept");
            let ExtensionConfig::Stdio {
                name,
                description,
                args,
                envs,
                env_keys,
                timeout,
                available_tools,
                ..
            } = &entry.config
            else {
                panic!("a stdio entry stays one: {:?}", entry.config)
            };
            assert_eq!(name, "gptr");
            assert_eq!(description, "Work in a live R session.");
            assert_eq!(
                args,
                &[
                    "run".to_owned(),
                    "--directory".to_owned(),
                    self.new_dir().display().to_string(),
                    "gptragent".to_owned(),
                ],
                "the folder follows the move; the entry point is the bundle's own"
            );
            assert_eq!(
                envs.get_env().get("GPTR_RSCRIPT").map(String::as_str),
                Some("/opt/R/bin/Rscript")
            );
            assert_eq!(env_keys, &["GPTR_TOKEN".to_owned()]);
            assert_eq!(*timeout, Some(120));
            assert_eq!(available_tools, &["sessions".to_owned(), "r".to_owned()]);
            assert_eq!(entries["alpha"], self.other("alpha"));
            assert_eq!(entries["omega"], self.other("omega"));

            assert!(!present(&self.old_dir()), "the old folder is gone");
            assert!(
                self.new_dir().join(".venv/marker").is_file(),
                "the folder moved whole, its environment included"
            );

            let records = self.records.all();
            assert_eq!(
                records.keys().collect::<Vec<_>>(),
                ["gptr"],
                "one record, under the new id"
            );
            let record = &records["gptr"];
            assert_eq!(record.registry_id, "gptragent", "registry ids never move");
            assert_eq!(
                record.install_dir.as_deref(),
                Some(self.new_dir().display().to_string().as_str())
            );
            assert_eq!(record.source_url, self.old_record().source_url);
            assert_eq!(record.bundle_sha256, self.old_record().bundle_sha256);
            assert!(record.install_id.is_some());
            assert_ne!(record.install_id.as_deref(), Some(OLD_RECORD_ID));

            assert!(
                !present(&self.journal()),
                "a finished move leaves no journal"
            );
        }

        /// What every reader loads in an intermediate state: the projected
        /// entry runs (its folder exists) and a provenance record still finds
        /// it, by its key or by its folder, so it stays private.
        fn assert_runs_and_stays_private(&self, phase: Phase) {
            let entries = self.entries();
            let touched: Vec<&ExtensionEntry> = entries
                .values()
                .filter(|entry| ["gptr", "gptragent"].contains(&entry.config.key().as_str()))
                .collect();
            assert_eq!(touched.len(), 1, "after {phase:?}: {entries:?}");
            let projected = project_config_in(touched[0].config.clone(), &self.root());
            assert_eq!(projected.key(), "gptr", "after {phase:?}");
            let folder = PathBuf::from(&args_of(&projected)[2]);
            assert!(
                folder.join(".venv/marker").is_file(),
                "after {phase:?} the projected entry runs from {}",
                folder.display()
            );
            let records = self.records.all();
            let found = records.contains_key("gptr")
                || records.values().any(|record| {
                    record.install_dir.as_deref().map(Path::new) == Some(folder.as_path())
                });
            assert!(
                found,
                "after {phase:?} no record finds the entry: {records:?}"
            );
            assert!(
                records
                    .values()
                    .all(|record| record.registry_id == "gptragent"),
                "after {phase:?}"
            );
        }
    }

    #[test]
    fn installers_use_the_current_id_and_keep_every_other_spelling() {
        assert_eq!(installed_name("gptragent"), "gptr");
        assert_eq!(installed_name("GptrAgent"), "gptr");
        assert_eq!(installed_name("gptr"), "gptr");
        assert_eq!(installed_name("CDWAgent"), "cdw");
        assert_eq!(installed_name("spokeagent"), "spoke");
        assert_eq!(installed_name("UnmappedFixture"), "UnmappedFixture");
        assert_eq!(installed_name("gptragentx"), "gptragentx");
    }

    #[test]
    fn a_bundle_matches_a_row_under_any_id_the_extension_has_had() {
        assert!(is_same_extension("gptragent", "gptragent"));
        assert!(is_same_extension("gptr", "gptragent"));
        assert!(is_same_extension("GptrAgent", "gptr"));
        assert!(is_same_extension("CDWAgent", "cdwagent"));
        assert!(!is_same_extension("spokeagent", "gptragent"));
        assert!(!is_same_extension("gptragentx", "gptragent"));
        assert!(!is_same_extension("gptr", "cdwagent"));
    }

    #[test]
    fn a_machine_that_never_had_the_old_id_exits_without_writing() {
        let fixture = Fixture::new();
        fixture.write_entries(&[("alpha", fixture.other("alpha"))]);
        let before = fixture.config_bytes();
        assert_eq!(fixture.run(None), RenameOutcome::NothingToDo);
        assert_eq!(fixture.config_bytes(), before);
        assert!(!present(&fixture.dir.path().join(JOURNAL_DIR)));
        assert!(!present(&fixture.lock_dir()), "a fast exit takes no lock");
        assert!(fixture.resynced.lock().unwrap().is_empty());
    }

    #[test]
    fn an_install_under_the_old_id_moves_whole_and_once() {
        let fixture = Fixture::new();
        fixture.install_old();
        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        fixture.assert_migrated();
        assert_eq!(
            *fixture.resynced.lock().unwrap(),
            vec![fixture.new_dir()],
            "the moved environment is rebuilt in its new folder"
        );

        // Every start after the first: nothing to do, nothing written.
        let before = fixture.config_bytes();
        assert_eq!(fixture.run(None), RenameOutcome::NothingToDo);
        assert_eq!(fixture.config_bytes(), before);
        fixture.assert_migrated();
        assert_eq!(fixture.resynced.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_move_stopped_after_any_step_runs_meanwhile_and_finishes_next_time() {
        for phase in Phase::ALL {
            let fixture = Fixture::new();
            fixture.install_old();
            assert_eq!(fixture.run(Some(phase)), RenameOutcome::Stopped(phase));
            assert!(
                present(&fixture.journal()),
                "after {phase:?} the journal keeps the move open"
            );
            fixture.assert_runs_and_stays_private(phase);

            assert_eq!(
                fixture.run(None),
                RenameOutcome::Migrated,
                "after {phase:?}"
            );
            fixture.assert_migrated();
            assert_eq!(
                fixture.run(None),
                RenameOutcome::NothingToDo,
                "after {phase:?}"
            );
        }
    }

    #[test]
    fn a_failed_record_write_moves_nothing_and_the_next_start_finishes() {
        let fixture = Fixture::new();
        fixture.install_old();
        let before = fixture.config_bytes();
        *fixture.records.fail_writes.lock().unwrap() = true;
        assert!(matches!(
            fixture.run(None),
            RenameOutcome::Failed {
                reached: Some(Phase::Journaled),
                ..
            }
        ));
        assert_eq!(fixture.config_bytes(), before);
        assert!(fixture.old_dir().join(".venv/marker").is_file());
        assert!(!present(&fixture.new_dir()));
        assert_eq!(
            fixture.records.all().keys().collect::<Vec<_>>(),
            ["gptragent"]
        );

        *fixture.records.fail_writes.lock().unwrap() = false;
        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        fixture.assert_migrated();
    }

    /// Both ids in use is not ours to settle: both stay private by name, and
    /// the projection leaves the pair alone.
    #[test]
    fn both_ids_configured_or_both_folders_in_use_change_nothing() {
        let both_entries = Fixture::new();
        both_entries.install_old();
        std::fs::create_dir_all(both_entries.new_dir()).unwrap();
        let mut entries: Vec<(String, ExtensionEntry)> =
            both_entries.entries().into_iter().collect();
        entries.push((
            "gptr".to_owned(),
            ExtensionEntry {
                enabled: true,
                config: both_entries.stdio("gptr", &both_entries.new_dir()),
            },
        ));
        let borrowed: Vec<(&str, ExtensionEntry)> = entries
            .iter()
            .map(|(key, entry)| (key.as_str(), entry.clone()))
            .collect();
        both_entries.write_entries(&borrowed);

        let both_folders = Fixture::new();
        both_folders.install_old();
        std::fs::create_dir_all(both_folders.new_dir()).unwrap();

        let foreign = Fixture::new();
        foreign.install_old();
        let mut entries: Vec<(String, ExtensionEntry)> = foreign.entries().into_iter().collect();
        entries.push((
            "rtools".to_owned(),
            ExtensionEntry {
                enabled: true,
                config: foreign.stdio("R tools", &foreign.old_dir()),
            },
        ));
        let borrowed: Vec<(&str, ExtensionEntry)> = entries
            .iter()
            .map(|(key, entry)| (key.as_str(), entry.clone()))
            .collect();
        foreign.write_entries(&borrowed);

        for (label, fixture) in [
            ("both entries", &both_entries),
            ("both folders", &both_folders),
            ("another entry runs from the folder", &foreign),
        ] {
            let config = fixture.config_bytes();
            let records = fixture.records.all();
            let outcome = fixture.run(None);
            assert!(
                matches!(outcome, RenameOutcome::Conflict(_)),
                "{label}: {outcome:?}"
            );
            assert_eq!(fixture.config_bytes(), config, "{label}");
            assert_eq!(fixture.records.all(), records, "{label}");
            assert!(fixture.old_dir().join(".venv/marker").is_file(), "{label}");
            assert!(!present(&fixture.journal()), "{label}");
            assert!(fixture.resynced.lock().unwrap().is_empty(), "{label}");
        }
    }

    /// A newer bundle installed under the new id before the daemon ever ran
    /// leaves the old folder unused. That is not a conflict: the config and the
    /// record move, and the old folder is left where it is.
    #[test]
    fn an_unused_old_folder_beside_the_new_install_is_left_alone() {
        let fixture = Fixture::new();
        fixture.install_old();
        std::fs::create_dir_all(fixture.new_dir().join(".venv")).unwrap();
        std::fs::write(fixture.new_dir().join(".venv/marker"), "venv").unwrap();
        fixture.write_entries(&[
            ("alpha", fixture.other("alpha")),
            (
                "gptr",
                ExtensionEntry {
                    enabled: false,
                    config: fixture.stdio("gptr", &fixture.new_dir()),
                },
            ),
            ("omega", fixture.other("omega")),
        ]);
        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        assert!(fixture.old_dir().join(".venv/marker").is_file());
        assert_eq!(fixture.records.all().keys().collect::<Vec<_>>(), ["gptr"]);
        assert!(!present(&fixture.journal()));
        assert!(fixture.resynced.lock().unwrap().is_empty());
        assert_eq!(fixture.run(None), RenameOutcome::NothingToDo);
    }

    #[test]
    fn an_install_holding_either_lock_defers_the_move() {
        for key in ["gptr", "gptragent"] {
            let fixture = Fixture::new();
            fixture.install_old();
            let config = fixture.config_bytes();
            let lock = crate::extension_install::transaction::open_install_lock_file_in(
                &fixture.lock_dir(),
                key,
            )
            .unwrap();
            fs2::FileExt::lock_exclusive(&lock).unwrap();

            assert_eq!(fixture.run(None), RenameOutcome::Contended, "{key}");
            assert_eq!(fixture.config_bytes(), config, "{key}");
            assert!(fixture.old_dir().is_dir(), "{key}");
            assert!(!present(&fixture.journal()), "{key}");

            fs2::FileExt::unlock(&lock).unwrap();
            drop(lock);
            assert_eq!(fixture.run(None), RenameOutcome::Migrated, "{key}");
            fixture.assert_migrated();
        }
    }

    /// The private set compiled into every build before the rename: it names
    /// `gptragent` and not `gptr`.
    const SET_BEFORE_THE_RENAME: &[&str] = &["cdwagent", "gptragent", "ucsfomopagent"];

    /// A local install (`biorouter extension install ./gptragent.brxt`, a
    /// double-clicked bundle) records no provenance. Once the move names it
    /// `gptr`, a build that predates the rename and shares this config folder
    /// knows neither `gptr` nor any record, and would offer its tools to a
    /// public model. The move leaves the record such a build classifies it by.
    #[test]
    fn a_record_less_install_is_left_a_record_an_older_build_classifies_it_by() {
        let fixture = Fixture::new();
        fixture.install_old();
        fixture.records.records.lock().unwrap().clear();
        let before = fixture.entries()["gptragent"].config.clone();
        assert_eq!(
            crate::privacy::extensions::tier_with_records(
                SET_BEFORE_THE_RENAME,
                "gptragent",
                Some(&before),
                &HashMap::new()
            ),
            crate::privacy::ProviderTier::Private,
            "before the move an older build is private by name"
        );

        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        let records = fixture.records.all();
        assert_eq!(records.keys().collect::<Vec<_>>(), ["gptr"]);
        let record = &records["gptr"];
        assert_eq!(
            record.registry_id, "gptragent",
            "the id an older build knows"
        );
        assert_eq!(
            record.install_dir.as_deref(),
            Some(fixture.new_dir().display().to_string().as_str())
        );
        assert_eq!(
            record.source_url, None,
            "not a marketplace install: a marketplace delete must not take it for one"
        );

        let after = fixture.entries()["gptr"].config.clone();
        assert_eq!(after.key(), "gptr");
        assert_eq!(
            crate::privacy::extensions::tier_with_records(
                SET_BEFORE_THE_RENAME,
                "gptr",
                Some(&after),
                &records
            ),
            crate::privacy::ProviderTier::Private,
            "an older build classifies the moved install by the record"
        );
        assert_eq!(
            crate::privacy::extensions::tier_with_records(
                SET_BEFORE_THE_RENAME,
                "gptr",
                Some(&after),
                &HashMap::new()
            ),
            crate::privacy::ProviderTier::Public,
            "non-vacuity: without the record the older build reads it as public"
        );
        assert_eq!(fixture.run(None), RenameOutcome::NothingToDo);
    }

    /// The same, for a config written under the current id by an installer or
    /// by a writer that persisted the projection, with no record anywhere.
    #[test]
    fn a_current_id_entry_without_any_record_is_given_one() {
        let fixture = Fixture::new();
        let config = fixture.stdio("gptr", &fixture.new_dir());
        assert!(record_identity_if_missing(&fixture.records, &config).unwrap());
        let records = fixture.records.all();
        assert_eq!(records.keys().collect::<Vec<_>>(), ["gptr"]);
        assert_eq!(records["gptr"].registry_id, "gptragent");
        assert_eq!(
            records["gptr"].install_dir.as_deref(),
            Some(fixture.new_dir().display().to_string().as_str())
        );
        assert_eq!(
            crate::privacy::extensions::tier_with_records(
                SET_BEFORE_THE_RENAME,
                "gptr",
                Some(&config),
                &records
            ),
            crate::privacy::ProviderTier::Private
        );

        // Never a second record, and never over a marketplace record.
        assert!(!record_identity_if_missing(&fixture.records, &config).unwrap());
        let marketplace = Fixture::new();
        marketplace.install_old();
        let moved = marketplace.stdio("gptr", &marketplace.old_dir());
        assert!(!record_identity_if_missing(&marketplace.records, &moved).unwrap());
        assert_eq!(
            marketplace.records.all().keys().collect::<Vec<_>>(),
            ["gptragent"],
            "the old record already finds this folder, and the move carries it over"
        );

        // An extension that was never renamed, or an old-id entry, is not ours.
        for other in [
            fixture.stdio("spokeagent", &fixture.root().join("spokeagent")),
            fixture.stdio("gptragent", &fixture.old_dir()),
        ] {
            let records = MemoryRecords::default();
            assert!(!record_identity_if_missing(&records, &other).unwrap());
            assert!(records.all().is_empty());
        }
    }

    /// An identity record a config write left under the new id (its folder
    /// spelled unlike the marketplace record's, so the write could not tell
    /// the old record found it) stands for the marketplace record. The move
    /// replaces it with that record's copy rather than discarding the
    /// marketplace record: its `source_url` and digest are what
    /// `delete_extension_package` finds the package by.
    #[test]
    fn an_identity_record_under_the_new_id_gives_way_to_the_marketplace_record() {
        let fixture = Fixture::new();
        fixture.install_old();
        let rename = extension_renames::rename_of("gptragent").unwrap();
        let spelled_otherwise = PathBuf::from(format!("{}/", fixture.old_dir().display()));
        fixture
            .records
            .record("gptr", identity_record(rename, Some(&spelled_otherwise)))
            .unwrap();

        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        fixture.assert_migrated();
    }

    /// A local install's identity record, written while the install still ran
    /// from the old folder, follows the folder when the move carries it.
    #[test]
    fn an_identity_record_naming_the_old_folder_follows_the_move() {
        let fixture = Fixture::new();
        fixture.install_old();
        fixture.records.records.lock().unwrap().clear();
        let rename = extension_renames::rename_of("gptragent").unwrap();
        fixture
            .records
            .record("gptr", identity_record(rename, Some(&fixture.old_dir())))
            .unwrap();

        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        let records = fixture.records.all();
        assert_eq!(records.keys().collect::<Vec<_>>(), ["gptr"]);
        assert_eq!(records["gptr"].registry_id, "gptragent");
        assert_eq!(records["gptr"].source_url, None);
        assert_eq!(
            records["gptr"].install_dir.as_deref(),
            Some(fixture.new_dir().display().to_string().as_str())
        );
    }

    /// A record of ANOTHER package under the new id (another registry id) is
    /// not this install's copy, so the record under the old id is kept: it is
    /// the only one that says where this install came from.
    #[test]
    fn the_old_record_stays_beside_another_package_s_record_under_the_new_id() {
        let fixture = Fixture::new();
        fixture.install_old();
        let other_package = ExtensionProvenance {
            install_id: Some("99999999-2222-3333-4444-555555555555".to_owned()),
            registry_id: "gptr".to_owned(),
            install_dir: Some(fixture.new_dir().display().to_string()),
            source_url: Some(
                "https://github.com/Broccolito/gptr/releases/download/bridge-v1.4.0/gptr.brxt"
                    .to_owned(),
            ),
            bundle_sha256: Some("abcdef".to_owned()),
            recorded_at: None,
            ..Default::default()
        };
        fixture
            .records
            .records
            .lock()
            .unwrap()
            .insert("gptr".to_owned(), other_package.clone());

        assert!(matches!(fixture.run(None), RenameOutcome::Failed { .. }));

        let records = fixture.records.all();
        assert_eq!(records.get("gptragent"), Some(&fixture.old_record()));
        assert_eq!(records.get("gptr"), Some(&other_package));
    }

    /// A folder no config entry runs from and no record names is not an
    /// install the move has to carry: an install parked at its credential step
    /// (its claim names this folder), or what an uninstall left behind. It is
    /// left where it is.
    #[test]
    fn a_folder_nothing_runs_from_is_left_where_it_is() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.old_dir().join(".venv")).unwrap();
        fixture.write_entries(&[("alpha", fixture.other("alpha"))]);
        assert_eq!(fixture.run(None), RenameOutcome::NothingToDo);
        assert!(fixture.old_dir().join(".venv").is_dir());
        assert!(!present(&fixture.new_dir()));
        assert!(fixture.records.all().is_empty());

        // An uninstall that left the folder AND its record: the record moves to
        // the new id (registry ids never move) and still names where the
        // folder is; the folder stays.
        let leftover = Fixture::new();
        leftover.install_old();
        leftover.write_entries(&[("alpha", leftover.other("alpha"))]);
        assert_eq!(leftover.run(None), RenameOutcome::Migrated);
        assert!(leftover.old_dir().join(".venv/marker").is_file());
        assert!(!present(&leftover.new_dir()));
        let records = leftover.records.all();
        assert_eq!(records.keys().collect::<Vec<_>>(), ["gptr"]);
        assert_eq!(
            records["gptr"].install_dir.as_deref(),
            Some(leftover.old_dir().display().to_string().as_str())
        );
        assert_eq!(leftover.run(None), RenameOutcome::NothingToDo);
    }

    /// `<root>/gptragent/` is the same folder, and both the move and the
    /// projection follow it.
    #[test]
    fn a_folder_argument_with_a_trailing_separator_moves_with_the_folder() {
        let fixture = Fixture::new();
        fixture.install_old();
        let trailing = PathBuf::from(format!(
            "{}{}",
            fixture.old_dir().display(),
            std::path::MAIN_SEPARATOR
        ));
        fixture.write_entries(&[
            ("alpha", fixture.other("alpha")),
            (
                "gptragent",
                ExtensionEntry {
                    enabled: false,
                    config: fixture.stdio("gptragent", &trailing),
                },
            ),
            ("omega", fixture.other("omega")),
        ]);
        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        fixture.assert_migrated();
    }

    /// The move rewrites only an argument that names the old folder itself.
    /// An entry that runs from a path inside it, or from the folder under
    /// another spelling, would stop starting once the folder moved, so the
    /// move is refused and nothing changes.
    #[test]
    fn an_entry_the_move_could_not_follow_is_a_conflict() {
        let inside = Fixture::new();
        inside.install_old();
        let mut config = inside.stdio("gptragent", &inside.old_dir());
        if let ExtensionConfig::Stdio { cmd, args, .. } = &mut config {
            *cmd = inside
                .old_dir()
                .join(".venv/bin/gptragent")
                .display()
                .to_string();
            args.clear();
        }
        inside.write_entries(&[(
            "gptragent",
            ExtensionEntry {
                enabled: true,
                config,
            },
        )]);
        let mut fixtures = vec![("a path inside the folder", inside)];

        #[cfg(unix)]
        {
            let spelled = Fixture::new();
            spelled.install_old();
            let alias = spelled.dir.path().join("alias");
            std::os::unix::fs::symlink(spelled.root(), &alias).unwrap();
            spelled.write_entries(&[(
                "gptragent",
                ExtensionEntry {
                    enabled: true,
                    config: spelled.stdio("gptragent", &alias.join("gptragent")),
                },
            )]);
            fixtures.push(("the folder under another spelling", spelled));
        }

        for (label, fixture) in &fixtures {
            let config = fixture.config_bytes();
            let records = fixture.records.all();
            let outcome = fixture.run(None);
            assert!(
                matches!(&outcome, RenameOutcome::Conflict(reason) if reason.contains("gptragent")),
                "{label}: {outcome:?}"
            );
            assert_eq!(fixture.config_bytes(), config, "{label}");
            assert_eq!(fixture.records.all(), records, "{label}");
            assert!(fixture.old_dir().join(".venv/marker").is_file(), "{label}");
            assert!(!present(&fixture.new_dir()), "{label}");
        }
    }

    /// A config entry without a folder or a record (hand-written, or a folder
    /// someone deleted) still moves to the new id, and its arguments are left
    /// alone because nothing moved.
    #[test]
    fn a_config_entry_alone_moves_to_the_new_id() {
        let fixture = Fixture::new();
        let elsewhere = fixture.dir.path().join("elsewhere");
        fixture.write_entries(&[(
            "GptrAgent",
            ExtensionEntry {
                enabled: true,
                config: fixture.stdio("GptrAgent", &elsewhere),
            },
        )]);
        assert_eq!(fixture.run(None), RenameOutcome::Migrated);
        let entries = fixture.entries();
        assert_eq!(entries.keys().collect::<Vec<_>>(), ["gptr"]);
        assert_eq!(entries["gptr"].config.name(), "gptr");
        assert_eq!(
            args_of(&entries["gptr"].config)[2],
            elsewhere.display().to_string()
        );
        assert_eq!(fixture.run(None), RenameOutcome::NothingToDo);
    }

    /// Review sec-a r1, Residual B. Whether an older reader recognizes a
    /// receipt's id reads the compiled set and the live authority, as main
    /// does, and no receipt. For a family that lists earlier ids and that
    /// neither the compiled set nor the live authority holds, main recognizes
    /// every id of the family; a private receipt stored at each of those ids
    /// changes none of those answers, so the marketplace identity check
    /// refuses nothing more than main's. The family is read from the compiled
    /// rename table, and the receipts go to a store of the test's own.
    #[tokio::test]
    async fn a_private_receipt_at_a_family_id_changes_nothing_an_older_reader_recognizes() {
        let rename = extension_renames::renames()
            .iter()
            .find(|rename| !rename.previous_ids.is_empty())
            .expect("the compiled rename table holds a rename with earlier ids");
        for id in rename.ids() {
            assert!(
                !crate::privacy::extensions::is_registry_private(id),
                "{id}: this case needs a family neither the compiled set nor the live authority holds"
            );
            assert!(
                older_reader_recognizes(id, rename),
                "{id}: main recognizes every id of such a family"
            );
        }
        let scratch = tempfile::tempdir().unwrap();
        let store = scratch
            .path()
            .join(crate::privacy::provenance::PROVENANCE_FILE);
        crate::privacy::provenance::with_store_at(store, async {
            for id in rename.ids() {
                crate::privacy::provenance::record(
                    id,
                    ExtensionProvenance {
                        registry_id: id.to_owned(),
                        private: true,
                        ..Default::default()
                    },
                )
                .unwrap();
            }
            for id in rename.ids() {
                assert!(
                    crate::privacy::provenance::extension_provenance_for_key(id)
                        .is_some_and(|receipt| receipt.private),
                    "{id}: the test's store holds no private receipt there"
                );
                assert!(
                    older_reader_recognizes(id, rename),
                    "{id}: a private receipt changed what an older reader recognizes"
                );
            }
        })
        .await;
    }
}
