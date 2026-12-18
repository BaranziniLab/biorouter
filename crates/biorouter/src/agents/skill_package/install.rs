//! Atomic install and removal.
//!
//! # Why staging, and not "write the files"
//!
//! A package is many files across many directories. Writing them in place means
//! a failure halfway through — a full disk, a permission error, a process
//! killed — leaves a directory that *looks* like an installed package, is
//! missing components, and shadows whatever was there before. The catalog would
//! then serve it, the model would load half of it, and nothing would say so.
//!
//! So the whole package is written to a sibling staging directory, verified,
//! and swapped in with two renames. Both renames are within one directory on
//! one filesystem, which is where `rename` is atomic. A failure before the swap
//! leaves the previous install untouched; a failure between the renames puts it
//! back.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use super::backup::{self, BackupReason, VersionDigest};
use super::lease::{self, Contention};
use super::receipt::{self, FolderScan, Receipt, ReceiptShape, UpdatesMode};
use super::{ImportKind, ImportPlan};
use crate::agents::skill_catalog::{self, PackageSummary, PACKAGE_RECORD_FILE};
use crate::agents::skills_extension::SkillsClient;
use crate::config::paths::Paths;

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPackage {
    pub id: String,
    pub display_name: String,
    pub kind: ImportKind,
    /// Component skill names, in the order they were installed.
    pub skills: Vec<String>,
    pub entry_point: Option<String>,
    #[schema(value_type = String)]
    pub directory: PathBuf,
    /// True when this replaced an existing install of the same id.
    pub replaced: bool,
    /// The catalog generation after the refresh, so a caller can tell whether
    /// it is looking at an inventory that already includes this.
    pub catalog_generation: u64,
    /// One fixed sentence when an item this install added shows the plain
    /// mark ([`ImportPlan::icon_note`]), absent when every icon is fine. The
    /// install toast shows it, and nothing else repeats it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_note: Option<String>,
}

/// The record written at a package's root, and read back by
/// [`skill_catalog::SkillCatalog::scan`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PackageRecord {
    id: String,
    display_name: String,
    version: Option<String>,
    source_url: Option<String>,
    source_ref: Option<String>,
    resolved_commit: Option<String>,
    installer: Option<String>,
    installed_at: Option<String>,
    entry_point: Option<String>,
    groups: std::collections::BTreeMap<String, Vec<String>>,
    /// Common parent of every component directory, relative to this package.
    skills_path: Option<String>,
    /// Component names, so a re-import of an exported package round-trips.
    components: Vec<RecordComponent>,
}

#[derive(Debug, Clone, Serialize)]
struct RecordComponent {
    name: String,
    directory: String,
}

/// The skills root packages are installed into.
pub fn install_root() -> PathBuf {
    crate::agents::skills_extension::skills_root(&Paths::config_dir())
}

/// Why [`install`] would refuse `plan` into `root` as shadowing something
/// Biorouter ships — the very verdict it reaches, from the same guard — or
/// `None`.
///
/// For a caller that must decide what to tell the user before it installs
/// anything. The CLI's "already installed — re-run with `--force`" advice ran
/// ahead of [`refuse_shipped`], so over a shipped name it recommended a flag
/// that [`install`] then refused (QA-D F10). Asking this instead of re-deriving
/// the rule keeps the advice and the guard from disagreeing. Read-only: the
/// guard itself stays the single choke point on both [`install`] and
/// [`remove_dropping_choices`].
pub fn shipped_refusal(plan: &ImportPlan, root: &Path) -> Option<String> {
    refuse_shipped(&install_root(), root, &plan.id)
}

/// Write `plan` into `root`, atomically, and refresh the catalog.
///
/// Refuses a plan that still carries an unanswered [`ImportPlan::ambiguity`] —
/// the whole point of that field is that somebody has to answer it, and an
/// installer that quietly picked one of the answers would be the flattening
/// this module exists to remove.
///
/// A person's door: it waits up to 10 seconds for an update in flight, and a
/// folder it replaces in Biorouter's own skills root is kept as a backup
/// (reason `replaced`), so a reinstall over anything there can be undone.
pub fn install(plan: &ImportPlan, root: &Path) -> Result<InstalledPackage> {
    let seeded = install_root();
    let options = InstallOptions {
        backup: (root == seeded).then_some(BackupReason::Replaced),
        ..InstallOptions::person()
    };
    install_in(&seeded, Payload::Plan(plan), root, &options)
}

/// What [`install_in`] writes.
#[derive(Debug, Clone)]
pub enum Payload<'a> {
    /// Every install and update: the plan's bytes, staged.
    Plan(&'a ImportPlan),
    /// A restore: the backup tree itself, by its name relative to the backup
    /// root, renamed back whole (symbolic links and modes kept).
    Backup(String),
    /// A receipt written in place, nothing else changed: adoption of a folder
    /// that already holds the current release, a filled-in declared version,
    /// stopping or resuming automatic updates, or keeping a person's copy.
    Receipt(Box<Receipt>),
}

/// What an install folder held when a caller looked at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderState {
    pub receipt: Option<Receipt>,
    pub scan: FolderScan,
}

impl FolderState {
    /// Read `folder`'s receipt (by listing) and walk its files.
    pub fn of(folder: &Path) -> Result<Self> {
        Ok(Self {
            receipt: receipt::read(folder).valid(),
            scan: FolderScan::of(folder)?,
        })
    }
}

/// What the destination must still be once the lease is held.
#[derive(Debug, Clone, PartialEq, Eq)]
// Built once per write and passed by reference; never stored in bulk.
#[allow(clippy::large_enum_variant)]
pub enum Expect {
    /// Today's doors, and a restore.
    Anything,
    /// Installing a replacement: nothing may be there.
    Absent,
    /// An update: this receipt, these files.
    Receipt(FolderState),
    /// An adoption: no valid receipt, and the files the check compared.
    Unmanaged(FolderScan),
}

/// How [`install_in`] behaves beyond writing the payload.
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub expect: Expect,
    /// Keep the replaced tree as a backup, and why.
    pub backup: Option<BackupReason>,
    /// Skip at once when the lease is held (the background engine), or wait
    /// (a person's door).
    pub contention: Contention,
    /// The registry id a backup records when the replaced tree has no valid
    /// receipt of its own (an adoption, or a reinstall over a folder named
    /// like a BAAM id).
    pub registry_hint: Option<String>,
    /// Asked immediately before the folder moves: a chat turn running then
    /// refuses the swap ([`InstallRefusal::TurnRunning`]). Only a run nobody
    /// asked for sets it; a person's own door moves the folder at once.
    pub turns: Option<Turns>,
}

impl InstallOptions {
    /// A person's door: anything may be there, no backup, wait for the lease.
    pub fn person() -> Self {
        Self {
            expect: Expect::Anything,
            backup: None,
            contention: Contention::PERSON,
            registry_hint: None,
            turns: None,
        }
    }
}

/// Whether a chat turn is running now, as far as the process asking can see:
/// the daemon's own turns, or a terminal session's own.
#[derive(Clone)]
pub struct Turns(Arc<dyn Fn() -> bool + Send + Sync>);

impl Turns {
    pub fn new(running: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(running))
    }

    pub fn running(&self) -> bool {
        (self.0)()
    }
}

impl std::fmt::Debug for Turns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Turns")
    }
}

/// Why [`install_in`] or [`remove_in`] left the destination as it was. Raised
/// as an `anyhow` error a caller can downcast.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InstallRefusal {
    #[error("`{0}` changed since Biorouter checked it, so it was left as it is")]
    Changed(String),
    #[error("`{0}` is no longer installed, so it was not put back")]
    Gone(String),
    #[error("`{0}` is already there, so it was left as it is")]
    Present(String),
    #[error("a chat turn is running, so `{0}` was left as it is")]
    TurnRunning(String),
}

/// A removal refused before anything was touched, because the folder is not
/// Biorouter's to delete ([`removal_refusal`]). Raised as an `anyhow` error a
/// door can downcast: the HTTP route answers it with 409, never as "not
/// found", and its text is the sentence a person reads.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct RemovalRefusal(pub String);

/// [`install`] against an explicit seeded root, with its options stated.
///
/// The one function that takes the per-install-id lease for a write
/// (`lease.rs`): installs, updates, switches, restores and in-place receipt
/// writes all come here, and nothing calls it while holding the lease. Under
/// the lease it repairs whatever a killed process left for this id, checks
/// [`InstallOptions::expect`], stages, swaps the new tree in, and only then
/// moves the old one into a backup, so a complete copy is in the root at every
/// moment.
///
/// Split out with the seeded root as an argument for the same reason
/// [`refuse_shipped`] takes it: a test can then hold both halves without
/// setting `BIOROUTER_PATH_ROOT`, whose process-global reach makes a test of it
/// order-dependent on everything else in the binary.
pub(crate) fn install_in(
    seeded_root: &Path,
    payload: Payload<'_>,
    root: &Path,
    options: &InstallOptions,
) -> Result<InstalledPackage> {
    let id = match &payload {
        Payload::Plan(plan) => {
            if let Some(ambiguity) = &plan.ambiguity {
                bail!(
                    "this import needs an answer before it can be installed: {}",
                    ambiguity.reason
                );
            }
            if plan.components.is_empty() {
                bail!("nothing selected to install");
            }
            plan.id.clone()
        }
        Payload::Backup(name) => name
            .split('/')
            .next()
            .and_then(super::sanitize_package_id)
            .ok_or_else(|| anyhow::anyhow!("`{name}` is not a backup name"))?,
        Payload::Receipt(receipt) => receipt.install_id.clone(),
    };
    // ⚠ **The same guard as `remove`, and it has to be here too.** Installing
    // over a shipped name renames the seeded directory aside and deletes it,
    // and then three things compound: the next `ensure_builtin_skills` writes
    // `SKILL.md` back *inside* the user's package, producing a hybrid; the
    // Delete control is hidden because `builtin` now reads true; and `remove`
    // REFUSES it. A guard on one side of the pair turns a shadowing bug into
    // something the user cannot uninstall by any means.
    if let Some(refusal) = refuse_shipped(seeded_root, root, &id) {
        bail!(refusal);
    }

    std::fs::create_dir_all(root)
        .with_context(|| format!("creating the skills directory {}", root.display()))?;
    let _lease = lease::acquire(root, &id, options.contention)?;
    let backups = backup::backup_root(root);
    repair_id(root, &backups, &id);

    let destination = root.join(&id);
    check_expectation(&id, &destination, &options.expect)?;

    match payload {
        Payload::Plan(plan) => install_plan(plan, root, &backups, options),
        Payload::Backup(name) => restore_backup(&name, &id, root, &backups, options),
        Payload::Receipt(receipt) => {
            if let Some(reason) = receipt.refusal(&id) {
                bail!("not a receipt Biorouter can write for `{id}` ({reason})");
            }
            if !destination.is_dir() {
                bail!(InstallRefusal::Gone(id));
            }
            match receipt::read(&destination) {
                receipt::ReceiptRead::Absent => receipt::write_new(&destination, &receipt)?,
                receipt::ReceiptRead::Valid(_) => receipt::replace(&destination, &receipt)?,
                receipt::ReceiptRead::Invalid(reason) => {
                    bail!("`{id}` holds a receipt Biorouter cannot read ({reason}), so it was left as it is")
                }
            }
            let catalog = skill_catalog::refresh();
            Ok(InstalledPackage {
                id: id.clone(),
                display_name: id.clone(),
                kind: match receipt.shape {
                    ReceiptShape::Bundle => ImportKind::Bundle,
                    _ => ImportKind::Single,
                },
                skills: receipt.skill_versions.keys().cloned().collect(),
                entry_point: None,
                directory: destination,
                replaced: false,
                catalog_generation: catalog.generation,
                icon_note: None,
            })
        }
    }
}

fn check_expectation(id: &str, destination: &Path, expect: &Expect) -> Result<()> {
    let present = std::fs::symlink_metadata(destination).is_ok();
    match expect {
        Expect::Anything => Ok(()),
        Expect::Absent if present => bail!(InstallRefusal::Present(id.to_owned())),
        Expect::Absent => Ok(()),
        Expect::Receipt(_) | Expect::Unmanaged(_) if !present => {
            bail!(InstallRefusal::Gone(id.to_owned()))
        }
        Expect::Receipt(seen) => {
            let now = FolderState::of(destination)?;
            if seen.receipt.is_none() || now != *seen {
                bail!(InstallRefusal::Changed(id.to_owned()));
            }
            Ok(())
        }
        Expect::Unmanaged(seen) => {
            let changed = !matches!(receipt::read(destination), receipt::ReceiptRead::Absent)
                || FolderScan::of(destination)? != *seen;
            if changed {
                bail!(InstallRefusal::Changed(id.to_owned()));
            }
            Ok(())
        }
    }
}

fn install_plan(
    plan: &ImportPlan,
    root: &Path,
    backups: &Path,
    options: &InstallOptions,
) -> Result<InstalledPackage> {
    let nonce = nonce();
    let staging = root.join(format!(".br-import-{}-{nonce}", plan.id));
    let destination = root.join(&plan.id);

    // Anything from here to the swap cleans up after itself.
    let components = match stage(plan, &staging) {
        Ok(components) => components,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    // J-P06: a live skill under a name an installed redirect stub carries
    // would give that name two meanings, and change what every choice saved
    // for it decides. Updating the package that holds the stub is not this.
    if let Some(refusal) = crate::agents::skill_redirects::stub_collision(
        &components,
        &skill_catalog::current().skills(),
        &destination,
    ) {
        let _ = std::fs::remove_dir_all(&staging);
        bail!(refusal);
    }

    let to = plan.baam.as_ref().map(|origin| VersionDigest {
        version: origin.declared_version.clone(),
        sha256: origin.archive_sha256.clone(),
    });
    let replaced = match swap_in(
        root,
        backups,
        &plan.id,
        &staging,
        options,
        to.unwrap_or_default(),
    ) {
        Ok(replaced) => replaced,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
    };

    let catalog = skill_catalog::refresh();
    Ok(InstalledPackage {
        id: plan.id.clone(),
        display_name: plan.display_name.clone(),
        kind: plan.kind,
        skills: plan.components.iter().map(|c| c.name.clone()).collect(),
        entry_point: plan.entry_point.clone(),
        directory: destination,
        replaced,
        catalog_generation: catalog.generation,
        icon_note: plan.icon_note().map(str::to_owned),
    })
}

/// Put a backup's tree back into the root, under the lease
/// ([`Payload::Backup`]). The tree keeps every file, link and mode it had; its
/// receipt is set to `updates: "off"` (or written, from `backup.json`'s
/// registry id, when it had none), so the engine leaves the person's choice
/// standing.
///
/// ⚠ **The backup is copied, never moved, and deleted only after the swap.**
/// Staging lives at `.br-import-<id>-*`, which `repair_id` deletes, so a tree
/// moved there was lost whenever the process died mid-restore or the move back
/// failed. A copy leaves the backup whole at every moment: the worst a crash
/// does is leave the backup in place beside the restored folder.
fn restore_backup(
    name: &str,
    id: &str,
    root: &Path,
    backups: &Path,
    options: &InstallOptions,
) -> Result<InstalledPackage> {
    let folder = backup::folder_of(backups, name)?;
    let Some(meta) = backup::read_meta(&folder) else {
        bail!("no backup named `{name}`");
    };
    let tree = folder.join(backup::TREE);
    if !tree.is_dir() {
        bail!("no backup named `{name}`");
    }
    let staging = root.join(format!(".br-import-{id}-{}", nonce()));
    let copied = backup::copy_tree(&tree, &staging)
        .with_context(|| format!("copying the backup `{name}` back"))
        .and_then(|()| {
            // What landed is what the backup holds, or nothing is swapped.
            let (Ok(landed), Ok(kept)) = (FolderScan::of(&staging), FolderScan::of(&tree)) else {
                bail!("the backup `{name}` could not be read back");
            };
            if landed != kept {
                bail!("the backup `{name}` did not copy back whole");
            }
            Ok(())
        });
    if let Err(error) = copied {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    if fail_point::hit(fail_point::AFTER_RESTORE_STAGED) {
        // A test stops here as if the process died: only the staging is left.
        bail!("stopped after staging a restore");
    }
    let put_back = |error: anyhow::Error| -> anyhow::Error {
        let _ = std::fs::remove_dir_all(&staging);
        error
    };

    let staged = match restored_receipt(&staging, id, &meta) {
        Ok(()) => staged_components(&staging),
        Err(error) => return Err(put_back(error)),
    };
    let components = match staged {
        Ok(components) => components,
        Err(error) => return Err(put_back(error)),
    };
    let destination = root.join(id);
    if let Some(refusal) = crate::agents::skill_redirects::stub_collision(
        &components,
        &skill_catalog::current().skills(),
        &destination,
    ) {
        return Err(put_back(anyhow::anyhow!(refusal)));
    }
    let to = VersionDigest {
        version: meta.from.version.clone(),
        sha256: meta.from.sha256.clone(),
    };
    let replaced = match swap_in(root, backups, id, &staging, options, to) {
        Ok(replaced) => replaced,
        Err(error) => return Err(put_back(error)),
    };
    let _ = std::fs::remove_dir_all(&folder);
    let catalog = skill_catalog::refresh();
    let skills = components.into_iter().map(|(name, _)| name).collect();
    Ok(InstalledPackage {
        id: id.to_owned(),
        display_name: id.to_owned(),
        kind: if destination.join(PACKAGE_RECORD_FILE).is_file() {
            ImportKind::Bundle
        } else {
            ImportKind::Single
        },
        skills,
        entry_point: None,
        directory: destination,
        replaced,
        catalog_generation: catalog.generation,
        icon_note: None,
    })
}

/// Points a test can stop [`install_in`] at, as if the process died there.
/// Never hit outside tests.
pub(super) mod fail_point {
    pub const AFTER_RESTORE_STAGED: u8 = 1;

    #[cfg(test)]
    thread_local! {
        static ARMED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    }

    /// Stop at `point` once, on this thread.
    #[cfg(test)]
    pub fn arm(point: u8) {
        ARMED.with(|armed| armed.set(point));
    }

    #[cfg(test)]
    pub(super) fn hit(point: u8) -> bool {
        ARMED.with(|armed| {
            let hit = armed.get() == point;
            if hit {
                armed.set(0);
            }
            hit
        })
    }

    #[cfg(not(test))]
    pub(super) fn hit(_point: u8) -> bool {
        false
    }
}

/// Leave a restored tree with a receipt that keeps the engine away.
fn restored_receipt(staging: &Path, id: &str, meta: &backup::BackupMeta) -> Result<()> {
    match receipt::read_as(staging, id) {
        receipt::ReceiptRead::Valid(mut kept) => {
            kept.updates = UpdatesMode::Off;
            receipt::replace(staging, &kept)
        }
        receipt::ReceiptRead::Invalid(reason) => {
            bail!("the backup holds a receipt Biorouter cannot read ({reason})")
        }
        receipt::ReceiptRead::Absent => {
            let Some(registry_id) = &meta.registry_id else {
                return Ok(());
            };
            let shape = if staging.join(PACKAGE_RECORD_FILE).is_file() {
                ReceiptShape::Bundle
            } else {
                ReceiptShape::Single
            };
            if registry_id != id {
                return Ok(());
            }
            let fresh = receipt::unverified(
                id,
                registry_id,
                shape,
                &FolderScan::of(staging)?,
                receipt::skill_versions_on_disk(staging),
                receipt::Door::Restore,
            );
            receipt::write_new(staging, &fresh)
        }
    }
}

/// Each skill a staged tree holds, read from disk: the package record's
/// components for a bundle, the root `SKILL.md` for a single skill. Returns
/// each name and whether it is a stub.
fn staged_components(staging: &Path) -> Result<Vec<(String, bool)>> {
    let files: Vec<PathBuf> = match super::baam::recorded_components(staging) {
        Some(components) if staging.join(PACKAGE_RECORD_FILE).is_file() => components
            .into_iter()
            .map(|(_, directory)| staging.join(directory).join("SKILL.md"))
            .collect(),
        _ => vec![staging.join("SKILL.md")],
    };
    let mut out = Vec::new();
    for path in files {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok((metadata, _)) = SkillsClient::parse_frontmatter(&content) else {
            continue;
        };
        let is_stub = metadata.superseded_by.is_some() || metadata.retired;
        out.push((metadata.name, is_stub));
    }
    Ok(out)
}

/// Swap `staging` in as `<root>/<id>`, keeping the replaced tree as a backup
/// when [`InstallOptions::backup`] says so. Returns whether a tree was
/// replaced.
///
/// The order always leaves a complete copy in the root: an intent file is
/// written and synced, the destination moves to `.br-replaced-<id>-<nonce>`
/// beside it, staging moves into place, and only then does the replaced tree
/// move into the backup (its `backup.json` last) and the intent go. A kill
/// anywhere in between is finished by [`repair_id`]. When the backup root is
/// on another file system, the destination is copied into the backup and
/// checked before anything moves.
///
/// The last look at [`InstallOptions::turns`] is here, after everything slow
/// (the download, the staging, a copied backup) and right before the first
/// rename, so a turn that starts while an update is being prepared still finds
/// the folder it had.
#[allow(clippy::too_many_lines)]
fn swap_in(
    root: &Path,
    backups: &Path,
    id: &str,
    staging: &Path,
    options: &InstallOptions,
    to: VersionDigest,
) -> Result<bool> {
    let destination = root.join(id);
    let replaced = std::fs::symlink_metadata(&destination).is_ok();
    let nonce = nonce();
    let replaced_name = format!(".br-replaced-{id}-{nonce}");
    let replaced_dir = root.join(&replaced_name);

    // The backup this swap keeps, decided before anything moves.
    let mut pending: Option<(String, backup::BackupMeta, bool)> = None;
    if let (true, Some(reason)) = (replaced, options.backup) {
        std::fs::create_dir_all(backups)
            .with_context(|| format!("creating {}", backups.display()))?;
        let state = FolderState::of(&destination)?;
        let routine = state
            .receipt
            .as_ref()
            .is_some_and(|r| r.archive_sha256.is_some() && state.scan.edits(&r.files).is_empty());
        let meta = backup::BackupMeta {
            reason,
            from: VersionDigest {
                version: state
                    .receipt
                    .as_ref()
                    .and_then(|r| r.installed_version())
                    .map(|v| v.to_string()),
                sha256: state
                    .receipt
                    .as_ref()
                    .and_then(|r| r.archive_sha256.clone()),
            },
            to,
            registry_id: state
                .receipt
                .as_ref()
                .map(|r| r.registry_id.clone())
                .or_else(|| options.registry_hint.clone()),
            routine,
            time: receipt::now_rfc3339(),
        };
        let name = backup::new_name(backups, id, reason);
        let copied = if backup::same_device(root, backups) {
            false
        } else {
            copy_backup_first(backups, &name, &destination, &state.scan, &meta)?;
            true
        };
        pending = Some((name, meta, copied));
    }

    let intent = match &pending {
        Some((name, meta, false)) => Some(backup::write_intent(
            backups,
            id,
            &backup::Intent {
                replaced: replaced_name.clone(),
                backup: name.clone(),
                meta: meta.clone(),
            },
        )?),
        _ => None,
    };
    let drop_intent = || {
        if let Some(path) = &intent {
            let _ = std::fs::remove_file(path);
        }
    };

    if options.turns.as_ref().is_some_and(Turns::running) {
        drop_intent();
        if let Some((name, _, true)) = &pending {
            if let Ok(folder) = backup::folder_of(backups, name) {
                let _ = std::fs::remove_dir_all(folder);
            }
        }
        bail!(InstallRefusal::TurnRunning(id.to_owned()));
    }
    if replaced {
        if let Err(error) = std::fs::rename(&destination, &replaced_dir) {
            drop_intent();
            bail!("could not move the existing `{id}` aside, so it was left untouched: {error}");
        }
    }
    if let Err(error) = std::fs::rename(staging, &destination) {
        // Put the previous install back before reporting. Leaving it under its
        // temporary name would read to every surface as an uninstall.
        if replaced {
            let _ = std::fs::rename(&replaced_dir, &destination);
        }
        drop_intent();
        bail!("could not install `{id}`: {error}");
    }
    if !replaced {
        drop_intent();
        return Ok(false);
    }
    match pending {
        Some((name, meta, false)) => {
            let folder = backup::folder_of(backups, &name)?;
            let moved = std::fs::create_dir_all(&folder)
                .and_then(|()| std::fs::rename(&replaced_dir, folder.join(backup::TREE)));
            if let Err(error) = moved {
                // Undo the swap: the new tree out, the old one back in.
                let _ = std::fs::rename(&destination, staging);
                let _ = std::fs::rename(&replaced_dir, &destination);
                let _ = std::fs::remove_dir_all(&folder);
                drop_intent();
                bail!("could not keep a backup of `{id}`, so it was left as it was: {error}");
            }
            backup::write_meta(&folder, &meta)?;
            drop_intent();
        }
        _ => {
            let _ = std::fs::remove_dir_all(&replaced_dir);
        }
    }
    backup::prune(backups, id);
    Ok(true)
}

/// Copy `destination` into a backup before a cross-device swap, and check the
/// copy against the digests just computed. A copy that fails for space prunes
/// the routine pool down to its newest one and tries once more; a person's
/// copy is never deleted to make room.
fn copy_backup_first(
    backups: &Path,
    name: &str,
    destination: &Path,
    scan: &FolderScan,
    meta: &backup::BackupMeta,
) -> Result<()> {
    let folder = backup::folder_of(backups, name)?;
    let attempt = || -> Result<()> {
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder)?;
        backup::copy_tree(destination, &folder.join(backup::TREE))?;
        if FolderScan::of(&folder.join(backup::TREE))? != *scan {
            bail!("the backup copy does not match the folder it was copied from");
        }
        backup::write_meta(&folder, meta)
    };
    if attempt().is_ok() {
        return Ok(());
    }
    let id = name.split('/').next().unwrap_or_default();
    backup::prune_routine_to_one(backups, id);
    attempt().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&folder);
    })
}

/// Finish or undo whatever a killed process left for `id` in `root`. Called
/// under the lease by [`install_in`], [`remove_in`] and [`repair_leftovers`].
///
/// - `.br-import-<id>-*`, unfinished staging, is deleted: until a swap
///   completes, the old tree is at the destination or in `.br-replaced-*`.
/// - `.br-replaced-<id>-*`: with the destination missing, the newest is renamed
///   back (a swap killed between its two renames). With the destination
///   present, one an intent file names is moved into its backup, and any other
///   is deleted, as before this change.
/// - `.br-removing-<id>-*` is deleted: a removal a person asked for.
fn repair_id(root: &Path, backups: &Path, id: &str) {
    let leftovers = leftovers_of(root, id);
    for (kind, path, _) in &leftovers {
        if matches!(kind, Leftover::Import | Leftover::Removing) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
    let mut replaced: Vec<(PathBuf, u128)> = leftovers
        .into_iter()
        .filter(|(kind, _, _)| *kind == Leftover::Replaced)
        .map(|(_, path, nonce)| (path, nonce))
        .collect();
    replaced.sort_by_key(|(_, nonce)| std::cmp::Reverse(*nonce));
    let destination = root.join(id);
    let intents = backup::intents(backups, id);
    if std::fs::symlink_metadata(&destination).is_err() {
        if let Some((newest, _)) = replaced.first() {
            if std::fs::rename(newest, &destination).is_ok() {
                let newest_name = newest.file_name().and_then(|n| n.to_str()).unwrap_or("");
                for (path, intent) in &intents {
                    if intent.replaced == newest_name {
                        let _ = std::fs::remove_file(path);
                    }
                }
                replaced.remove(0);
            }
        }
    }
    let intents = backup::intents(backups, id);
    for (path, _) in &replaced {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        match intents.iter().find(|(_, intent)| intent.replaced == name) {
            Some((intent_path, intent)) => {
                backup::finish_intent(root, backups, intent_path, intent)
            }
            None => {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
    // An intent whose `.br-replaced-*` already moved: write the metadata it
    // carried, or drop it.
    for (path, intent) in backup::intents(backups, id) {
        backup::finish_intent(root, backups, &path, &intent);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leftover {
    Import,
    Replaced,
    Removing,
}

/// The `.br-*` folders a swap or removal of `id` leaves, with their nonce.
fn leftovers_of(root: &Path, id: &str) -> Vec<(Leftover, PathBuf, u128)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            let (kind, leftover_id, nonce) = parse_leftover(&name)?;
            (leftover_id == id).then(|| (kind, entry.path(), nonce))
        })
        .collect()
}

/// `.br-<kind>-<id>-<hex nonce>`, split.
fn parse_leftover(name: &str) -> Option<(Leftover, &str, u128)> {
    let (kind, rest) = if let Some(rest) = name.strip_prefix(".br-import-") {
        (Leftover::Import, rest)
    } else if let Some(rest) = name.strip_prefix(".br-replaced-") {
        (Leftover::Replaced, rest)
    } else if let Some(rest) = name.strip_prefix(".br-removing-") {
        (Leftover::Removing, rest)
    } else {
        return None;
    };
    let (id, nonce) = rest.rsplit_once('-')?;
    if id.is_empty() || nonce.is_empty() || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((kind, id, u128::from_str_radix(nonce, 16).ok()?))
}

/// Repair every id that has a `.br-*` folder in `root` or an intent file in
/// its backup root, each under its own lease, skipping ids whose lease is
/// held. Run once at daemon start and at the start of the command line's own
/// run, so a skill a crash left only in `.br-replaced-*` is back under its own
/// name before the catalog is read for long. Also prunes any id over its
/// backup limit.
pub fn repair_leftovers(root: &Path) {
    let backups = backup::backup_root(root);
    let mut ids = std::collections::BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if let Some((_, id, _)) = parse_leftover(name) {
                    ids.insert(id.to_owned());
                }
            }
        }
    }
    for id in backup::ids(&backups) {
        if !backup::intents(&backups, &id).is_empty() {
            ids.insert(id.clone());
        }
        backup::prune(&backups, &id);
    }
    for id in ids {
        let Ok(_lease) = lease::acquire(root, &id, Contention::Skip) else {
            continue;
        };
        repair_id(root, &backups, &id);
    }
}

/// Write the package into `staging` and verify what landed. Returns each
/// component's name and whether it is a stub (`skill_redirects`).
fn stage(plan: &ImportPlan, staging: &Path) -> Result<Vec<(String, bool)>> {
    std::fs::create_dir_all(staging).with_context(|| format!("creating {}", staging.display()))?;

    if plan.kind == ImportKind::Bundle {
        for component in &plan.components {
            let safe = super::archive::safe_entry_name(&component.directory)?;
            if safe != component.directory {
                bail!("unsafe component directory: {}", component.directory);
            }
        }
    }

    for (relative, data) in &plan.files {
        // Re-checked here rather than trusted from the plan: this is the last
        // point before bytes reach the filesystem, and a plan can be built by
        // any caller.
        let safe = super::archive::safe_entry_name(relative)?;
        let target = staging.join(&safe);
        if !target.starts_with(staging) {
            bail!("unsafe archive entry path: {relative}");
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        std::fs::write(&target, data).with_context(|| format!("writing {}", target.display()))?;
    }

    // Verify from DISK, not from the plan. What matters is that the tree the
    // catalog will scan actually holds a loadable skill at every path the
    // package claims.
    let mut staged = Vec::with_capacity(plan.components.len());
    for component in &plan.components {
        let skill_md = if plan.kind == ImportKind::Single {
            staging.join("SKILL.md")
        } else {
            staging.join(&component.directory).join("SKILL.md")
        };
        let content = std::fs::read_to_string(&skill_md).with_context(|| {
            format!(
                "`{}` was declared but no SKILL.md was written for it",
                component.name
            )
        })?;
        let (metadata, _) = SkillsClient::parse_frontmatter(&content).map_err(|_| {
            anyhow::anyhow!("`{}` has no valid SKILL.md frontmatter", component.name)
        })?;
        if metadata.name != component.name {
            bail!(
                "`{}` was installed but declares the name `{}`",
                component.name,
                metadata.name
            );
        }
        let is_stub = metadata.superseded_by.is_some() || metadata.retired;
        staged.push((metadata.name, is_stub));
    }

    if plan.kind == ImportKind::Bundle {
        let record = PackageRecord {
            id: plan.id.clone(),
            display_name: plan.display_name.clone(),
            version: plan.version.clone(),
            source_url: plan.source.url.clone(),
            source_ref: plan.source.reference.clone(),
            resolved_commit: plan.source.resolved_commit.clone(),
            installer: plan.source.installer.clone(),
            installed_at: Some(chrono::Utc::now().to_rfc3339()),
            entry_point: plan.entry_point.clone(),
            groups: plan.groups.clone(),
            skills_path: common_component_root(&plan.components),
            components: plan
                .components
                .iter()
                .map(|c| RecordComponent {
                    name: c.name.clone(),
                    directory: c.directory.clone(),
                })
                .collect(),
        };
        std::fs::write(
            staging.join(PACKAGE_RECORD_FILE),
            serde_json::to_string_pretty(&record)?,
        )
        .context("writing the package record")?;
    }

    // The receipt last, created new, inside staging: it lands in the same
    // swap as the files it describes, and a variant spelling that somehow
    // reached staging fails the install instead of being written over.
    if let Some(origin) = &plan.baam {
        let versions = super::baam::staged_versions(staging, plan);
        receipt::write_new(staging, &super::baam::receipt_for(plan, origin, versions))?;
    }

    Ok(staged)
}

fn common_component_root(components: &[super::PlannedSkill]) -> Option<String> {
    let mut parents = components.iter().map(|component| {
        component
            .directory
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent)
    });
    let first = parents.next()?;
    parents
        .all(|parent| parent == first)
        .then(|| first.to_string())
}

/// Remove an installed package (or single skill) by its directory name.
///
/// Renamed aside first and then deleted, so the directory disappears from the
/// catalog's view in one step rather than emptying out under a scan in flight.
///
/// ⚠ **Crate-private on purpose, and named for what it drops: a door removes
/// through [`remove_keeping_choices`].** A plain removal of a redirect stub
/// switches back on what a chat had switched off under the old name (J-P06), so
/// no other crate can reach this, and `only_the_removal_door_calls_the_plain_remove`
/// (`skill_package/tests.rs`) holds this crate to the same rule. The name is
/// unique so that census can find every use, however it is imported.
pub(crate) fn remove_dropping_choices(
    id: &str,
    root: &Path,
    expect: Option<&StubSet>,
) -> Result<PackageSummary> {
    remove_in(&install_root(), id, root, expect)
}

/// The names a folder's `SKILL.md` files carry, each with its stub status
/// (`superseded_by` target, retired), read from disk. What a removal's pins
/// were computed from, re-checked under the lease.
pub type StubSet = std::collections::BTreeSet<(String, Option<String>, bool)>;

/// Read a folder's [`StubSet`], without following symbolic links.
pub fn stub_set(directory: &Path) -> StubSet {
    fn walk(dir: &Path, depth: usize, out: &mut StubSet) {
        if depth > 8 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                walk(&path, depth + 1, out);
            } else if kind.is_file() && entry.file_name() == "SKILL.md" {
                if let Some((metadata, _)) = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|text| SkillsClient::parse_frontmatter(&text).ok())
                {
                    out.insert((metadata.name, metadata.superseded_by, metadata.retired));
                }
            }
        }
    }
    let mut out = StubSet::new();
    walk(directory, 0, &mut out);
    out
}

/// [`remove_dropping_choices`], first pinning every saved choice a redirect stub inside the
/// package was carrying onto the replacement it decided (J-P06,
/// `skill_redirects::keep_choices_through_removal`), in every chat and in
/// `skills-config.json`. `before` is the catalog as the caller sees it now.
///
/// Every door that removes a package goes through this: Settings, the CLI and
/// `removeSkillPackage`. A stub's redirect is the only record that a choice
/// saved for the old name decides its replacement, so deleting the stub
/// without this would switch back on what a chat had switched off.
///
/// The pins are written before the package is removed, so a removal that then
/// fails leaves them in place, where they decide what the redirect already
/// decided.
///
/// The pins are async writes to the session store, so they cannot run under
/// the blocking per-id lease. Instead the removal passes the [`StubSet`] the
/// pins were computed from, and [`remove_in`] re-checks it under the lease: an
/// update or switch that landed in between answers `Changed`, the pins are
/// computed again for what is there now, and the removal is tried once more.
pub async fn remove_keeping_choices(
    id: &str,
    root: &Path,
    before: &std::collections::HashMap<String, crate::agents::skills_extension::Skill>,
    session_manager: &crate::session::SessionManager,
) -> Result<(PackageSummary, crate::agents::skill_redirects::KeptChoices)> {
    let sanitized = super::sanitize_package_id(id)
        .ok_or_else(|| anyhow::anyhow!("`{id}` is not a valid package name"))?;
    // Before the pins below: a refused removal writes nothing.
    if let Some(refusal) = removal_refusal(root, &sanitized) {
        bail!(RemovalRefusal(refusal));
    }
    let directory = root.join(&sanitized);
    let mut catalog = before.clone();
    let mut attempt = 0;
    loop {
        attempt += 1;
        let seen = stub_set(&directory);
        let kept =
            if directory.is_dir() && refuse_shipped(&install_root(), root, &sanitized).is_none() {
                let after = crate::agents::skill_redirects::without_directory(&catalog, &directory);
                crate::agents::skill_redirects::keep_choices_through_removal(
                    session_manager,
                    &catalog,
                    &after,
                )
                .await
            } else {
                Default::default()
            };
        let problems = kept.all_problems();
        if !problems.is_empty() {
            tracing::warn!(
                "removing `{sanitized}`: some saved skill choices could not be kept: {problems:?}"
            );
        }
        let (name, at) = (sanitized.clone(), root.to_path_buf());
        let removed =
            tokio::task::spawn_blocking(move || remove_dropping_choices(&name, &at, Some(&seen)))
                .await
                .context("removing the skill package")?;
        match removed {
            Ok(summary) => return Ok((summary, kept)),
            Err(error)
                if attempt < 2
                    && matches!(
                        error.downcast_ref::<InstallRefusal>(),
                        Some(InstallRefusal::Changed(_))
                    ) =>
            {
                catalog = (*skill_catalog::current().skills()).clone();
            }
            Err(error)
                if matches!(
                    error.downcast_ref::<InstallRefusal>(),
                    Some(InstallRefusal::Changed(_))
                ) =>
            {
                bail!("Biorouter is updating `{sanitized}`; try again in a moment.")
            }
            Err(error) => return Err(error),
        }
    }
}

/// [`remove_dropping_choices`] against an explicit seeded root. See
/// [`install_in`]. Takes the same per-id lease, waiting for an update in
/// flight, so an uninstall and an update never race; with `expect` set, the
/// folder's [`StubSet`] must still be what the caller computed its pins from.
pub(super) fn remove_in(
    seeded_root: &Path,
    id: &str,
    root: &Path,
    expect: Option<&StubSet>,
) -> Result<PackageSummary> {
    let sanitized = super::sanitize_package_id(id)
        .ok_or_else(|| anyhow::anyhow!("`{id}` is not a valid package name"))?;
    if let Some(refusal) = refuse_shipped(seeded_root, root, &sanitized) {
        bail!(refusal);
    }
    // Asked again at the one function that deletes, so no door reaches a
    // plugin checkout by skipping its own check. Before the lease and its
    // repair of leftovers for this id, so a refusal changes nothing.
    if let Some(refusal) = refuse_plugin_folder(seeded_root, root, &sanitized) {
        bail!(RemovalRefusal(refusal));
    }
    let directory = root.join(&sanitized);
    let _lease = if root.is_dir() {
        let lease = lease::acquire(root, &sanitized, Contention::PERSON)?;
        repair_id(root, &backup::backup_root(root), &sanitized);
        Some(lease)
    } else {
        None
    };
    // A link whose folder is gone is still removable: it is the link that
    // goes, never what it pointed to (`remove_dir_all` does not follow it).
    let dangling_link = !directory.is_dir()
        && std::fs::symlink_metadata(&directory).is_ok_and(|meta| meta.file_type().is_symlink());
    if !directory.is_dir() && !dangling_link {
        bail!("no package named `{sanitized}` is installed");
    }
    if let Some(seen) = expect {
        if stub_set(&directory) != *seen {
            bail!(InstallRefusal::Changed(sanitized));
        }
    }

    // A link's record is never read: what it points to is the person's.
    let linked =
        std::fs::symlink_metadata(&directory).is_ok_and(|meta| meta.file_type().is_symlink());
    let summary = (!linked)
        .then(|| std::fs::read_to_string(directory.join(PACKAGE_RECORD_FILE)).ok())
        .flatten()
        .and_then(|raw| serde_json::from_str::<PackageSummary>(&raw).ok())
        .unwrap_or_else(|| PackageSummary {
            id: sanitized.clone(),
            display_name: sanitized.clone(),
            version: None,
            source_url: None,
            source_ref: None,
            resolved_commit: None,
            installer: None,
            installed_at: None,
            entry_point: None,
            groups: Default::default(),
        });

    let condemned = root.join(format!(".br-removing-{sanitized}-{}", nonce()));
    std::fs::rename(&directory, &condemned)
        .with_context(|| format!("removing {}", directory.display()))?;
    std::fs::remove_dir_all(&condemned)
        .with_context(|| format!("removing {}", condemned.display()))?;
    // A removed skill's routine copies go with it, still under the lease
    // (docs/extensions/skill-updates.md, "Backups"): each is an unedited
    // release BAAM can serve again. Copies of the person's own edits stay,
    // listed under the copies of removed skills, until the person deletes
    // them.
    delete_routine_backups(&backup::backup_root(root), &sanitized);

    skill_catalog::refresh();
    Ok(summary)
}

/// Delete saved copies of `id` (docs/extensions/skill-updates.md, "Backups"):
/// the backup named `name`, or every one when `name` is `None`. Under the
/// lease, like every other write to an id, so a restore or an update that is
/// moving a tree into a backup is never cut short. Works whether or not the
/// skill is still installed. Returns the names deleted.
pub(super) fn delete_backups_in(
    seeded_root: &Path,
    id: &str,
    root: &Path,
    name: Option<&str>,
) -> Result<Vec<String>> {
    let sanitized = super::sanitize_package_id(id)
        .ok_or_else(|| anyhow::anyhow!("`{id}` is not a valid package name"))?;
    if let Some(refusal) = refuse_shipped(seeded_root, root, &sanitized) {
        bail!(refusal);
    }
    let backups = backup::backup_root(root);
    if let Some(name) = name {
        // The name must be one of this id's, in the form `list` gives.
        backup::folder_of(&backups, name)?;
        if name.split('/').next() != Some(sanitized.as_str()) {
            bail!("`{name}` is not a saved copy of `{sanitized}`");
        }
    }
    let _lease = if root.is_dir() {
        let lease = lease::acquire(root, &sanitized, Contention::PERSON)?;
        repair_id(root, &backups, &sanitized);
        Some(lease)
    } else {
        None
    };
    if let Some(name) = name {
        if !backup::list(&backups, &sanitized)
            .iter()
            .any(|entry| entry.name == name)
        {
            bail!("no saved copy named `{name}`");
        }
    }
    let deleted = delete_backup_folders(&backups, &sanitized, name);
    if name.is_none() && deleted.is_empty() {
        bail!("`{sanitized}` has no saved copies");
    }
    Ok(deleted)
}

/// Delete the routine backups of `id` (unedited releases an update replaced),
/// keeping everything else: every copy of the person's own edits, and any
/// folder whose `backup.json` cannot be read, which may hold one. Only a folder
/// whose metadata says it is routine is deleted, and the id's own folder in the
/// backup root goes only when it is empty.
/// The caller holds the lease. Returns the names deleted.
fn delete_routine_backups(backups: &Path, id: &str) -> Vec<String> {
    let mut deleted = Vec::new();
    for entry in backup::list(backups, id) {
        if !entry.meta.routine {
            continue;
        }
        if let Ok(folder) = backup::folder_of(backups, &entry.name) {
            if std::fs::remove_dir_all(&folder).is_ok() {
                deleted.push(entry.name);
            }
        }
    }
    let _ = std::fs::remove_dir(backups.join(id));
    deleted
}

/// The saved copies of a person's own edits of `id` in `root`'s backup root:
/// the ones removing the skill keeps (its routine copies go with it).
pub fn edited_copies(id: &str, root: &Path) -> usize {
    let id = super::sanitize_package_id(id).unwrap_or_else(|| id.to_owned());
    backup::list(&backup::backup_root(root), &id)
        .iter()
        .filter(|entry| !entry.meta.routine)
        .count()
}

/// The one line every surface says about copies a removal keeps, or `None`
/// when it keeps none. "Earlier": each copy was taken when an update replaced
/// the person's edits, so edits made since then are not in it, and the removal
/// takes no new copy. The desktop's dialog builds the same words
/// (`SKILLS_COPY.confirmDeleteKeepsEditedCopies`).
pub fn kept_copies_notice(kept: usize) -> Option<String> {
    (kept > 0).then(|| {
        format!(
            "{kept} earlier {} of your edits {} kept; delete {} on the Skills page.",
            if kept == 1 { "copy" } else { "copies" },
            if kept == 1 { "is" } else { "are" },
            if kept == 1 { "it" } else { "them" },
        )
    })
}

/// Delete one backup of `id`, or all of them and the id's folder in the
/// backup root. The caller holds the lease.
fn delete_backup_folders(backups: &Path, id: &str, name: Option<&str>) -> Vec<String> {
    let mut deleted = Vec::new();
    for entry in backup::list(backups, id) {
        if name.is_some_and(|name| name != entry.name) {
            continue;
        }
        if let Ok(folder) = backup::folder_of(backups, &entry.name) {
            if std::fs::remove_dir_all(&folder).is_ok() {
                deleted.push(entry.name);
            }
        }
    }
    if name.is_none() {
        // Half-written backups and finished intents are deleted with them.
        let _ = std::fs::remove_dir_all(backups.join(id));
    }
    deleted
}

/// Why touching `id` under `root` is refused, or `None` to go ahead.
///
/// Called from **both** [`install`] and [`remove_dropping_choices`]. Guarding
/// only one of them is worse than guarding neither: an install that shadows a
/// shipped name then meets a `remove` that refuses it, and nothing can undo it.
///
/// ⚠ **The one choke point, so the refusal lands on every surface.** Both
/// `biorouter skill remove` and deleting from the Skills pane arrive at
/// [`remove_dropping_choices`]. Without this, removing a seeded skill or the
/// knowledge bundle *succeeded*: the directory went, the CLI printed a tick, the toast confirmed
/// it, and the next startup silently rewrote the folder — a control that reports
/// success and reverts, which is regression 1 of #77.
///
/// ⚠ **Scoped to Biorouter's own skills root**, which is the only root the
/// seeder writes. A package a user happens to have named `develop-biorouter`
/// under `~/.claude/skills` is theirs to delete, and refusing that would be this
/// guard reaching past its own reason to exist.
///
/// Takes the seeded root as an argument rather than reading `Paths` itself, so
/// a test can state both halves without setting `BIOROUTER_PATH_ROOT` — a
/// process-global whose use here would make the test order-dependent.
pub(super) fn refuse_shipped(seeded_root: &Path, root: &Path, sanitized: &str) -> Option<String> {
    if root != seeded_root || !crate::agents::skills_extension::is_shipped_entry_name(sanitized) {
        return None;
    }
    Some(format!(
        "`{sanitized}` is the name of something that ships with Biorouter and is rewritten on \
         every start, so this would not last. To turn it off, use Settings -> Chat -> Contexts \
         or `biorouter skill disable {sanitized}`; to install a package of your own, give it \
         another name."
    ))
}

/// Why removing the folder `sanitized` from `root` is refused because it is a
/// plugin folder Biorouter did not install, or `None`.
///
/// The catalog shows such a folder with `removal: none`
/// (`skill_catalog::is_plugin_folder`, outside Biorouter's own root), and
/// this is the same rule where the deleting happens: a screen is not the only
/// door, and the HTTP route takes any skills root by name. Biorouter's own
/// root (`seeded_root`) is compared by real path, so a spelling of it that
/// goes through a link is still Biorouter's.
///
/// Reads only metadata and the package record, never a file a removal would
/// take, and writes nothing.
pub(super) fn refuse_plugin_folder(
    seeded_root: &Path,
    root: &Path,
    sanitized: &str,
) -> Option<String> {
    use crate::agents::skill_bundles::{real_path, same_path};
    let own = same_path(&real_path(root), &real_path(seeded_root));
    (!own && skill_catalog::is_plugin_folder(&root.join(sanitized)))
        .then(|| skill_catalog::plugin_folder_refusal(sanitized))
}

/// Why removing the folder `sanitized` from `root` is refused because it came
/// with an installed extension, or `None`.
///
/// The catalog shows every skill and bundle under an extension's skills root
/// with `removal: none`, and this asks the catalog's own record of that root
/// (`SkillCatalog::extension_holding`), so the screen and the door cannot
/// disagree. Biorouter's own root (`seeded_root`) is never an extension's,
/// compared by real path as [`refuse_plugin_folder`] does. A name with nothing
/// there is left for the removal, which says it is not installed.
pub(super) fn refuse_extension_folder(
    catalog: &skill_catalog::SkillCatalog,
    seeded_root: &Path,
    root: &Path,
    sanitized: &str,
) -> Option<String> {
    use crate::agents::skill_bundles::{real_path, same_path};
    if same_path(&real_path(root), &real_path(seeded_root))
        || std::fs::symlink_metadata(root.join(sanitized)).is_err()
    {
        return None;
    }
    let extension = catalog.extension_holding(root)?;
    Some(skill_catalog::extension_skill_refusal(
        sanitized, &extension,
    ))
}

/// Why removing `id` from the skills root `root` is refused, in the words
/// every door answers with, or `None` when Remove may go ahead: the catalog's
/// `removal: none` for a folder Biorouter does not delete, enforced.
///
/// - a skill or bundle that came with an installed extension
///   ([`refuse_extension_folder`]): it is part of the extension's own
///   install folder;
/// - one link of a links bundle: removing it would look like removing the
///   bundle and leave the rest;
/// - a plugin folder outside Biorouter's own root ([`refuse_plugin_folder`]).
///
/// `id` is read the way the removal reads it ([`super::sanitize_package_id`]),
/// so `Plug` or `plug/` names the same folder as `plug`. Shipped names are
/// [`refuse_shipped`]'s, and an id that is no package name is left for the
/// removal to refuse.
///
/// [`remove_keeping_choices`] asks this before anything else, so every door
/// that removes is held to it; a door asks it first too when it has more to
/// do before removing (the agent's approval card).
pub fn removal_refusal(root: &Path, id: &str) -> Option<String> {
    let sanitized = super::sanitize_package_id(id)?;
    let seeded_root = install_root();
    let catalog = skill_catalog::current();
    if let Some(refusal) = refuse_extension_folder(&catalog, &seeded_root, root, &sanitized) {
        return Some(refusal);
    }
    if let Some(bundle) = catalog.links_bundle_holding(root, &sanitized) {
        return Some(skill_catalog::links_member_refusal(&sanitized, &bundle));
    }
    refuse_plugin_folder(&seeded_root, root, &sanitized)
}

pub(super) fn nonce() -> String {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    // Hex only, so `parse_leftover` can split it from the id; the counter
    // keeps two names made in one clock tick apart.
    let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xfff;
    format!("{nanos:x}{count:03x}")
}
