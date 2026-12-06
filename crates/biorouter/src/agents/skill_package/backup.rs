//! Backups of replaced skill folders (docs/extensions/skill-updates.md, "Backups").
//!
//! A backup is `<backup root>/<install id>/<UTC timestamp>-<reason>/`, holding
//! the replaced tree as it was under `tree/` and a small `backup.json` beside
//! it, written last. The backup root is `skill-backups` beside the skills
//! root's real location, so keeping a backup is a rename on one file system,
//! and it sits outside every skill root, so discovery never reads it.
//!
//! Everything that names a backup uses its path relative to the backup root
//! (`superpowers/20261205T180000Z-update`), so a moved skills root leaves the
//! names valid.
//!
//! Each install id keeps two pools of three, with no age limit: **routine**
//! backups (a tree that matched its receipt's files, an unedited BAAM release
//! that can be downloaded again) and **a person's copies** (everything else).
//! A run of routine updates can therefore never push out the copy a person
//! changed.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

/// The folder name of the backup root, beside the skills root.
pub const BACKUP_ROOT_NAME: &str = "skill-backups";
/// The newest backups each pool keeps.
pub const KEEP_PER_POOL: usize = 3;
/// Where a backup's tree sits inside its folder.
pub const TREE: &str = "tree";
/// The metadata file beside the tree.
pub const META_FILE: &str = "backup.json";

/// Why a tree was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum BackupReason {
    /// An automatic or requested update replaced an unedited release.
    Update,
    /// A folder without a receipt was updated on the adoption evidence.
    Adopted,
    /// A superseded skill was replaced by its redirect stub.
    Switch,
    /// A person updated over a copy they had changed.
    Changed,
    /// A restore replaced what was there.
    Restore,
    /// A person reinstalled over a folder in Biorouter's skills root.
    Replaced,
}

impl BackupReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Adopted => "adopted",
            Self::Switch => "switch",
            Self::Changed => "changed",
            Self::Restore => "restore",
            Self::Replaced => "replaced",
        }
    }
}

/// A version and archive digest, either side of a replacement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VersionDigest {
    pub version: Option<String>,
    pub sha256: Option<String>,
}

/// `backup.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupMeta {
    pub reason: BackupReason,
    #[serde(default)]
    pub from: VersionDigest,
    #[serde(default)]
    pub to: VersionDigest,
    /// From the replaced tree's valid receipt, or the adoption evidence.
    pub registry_id: Option<String>,
    /// The tree matched its receipt's files when it was kept.
    pub routine: bool,
    pub time: String,
}

/// One backup, as Settings and the CLI list it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntry {
    /// Relative to the backup root: `<install id>/<timestamp>-<reason>`.
    pub name: String,
    pub meta: BackupMeta,
    /// Bytes on disk, symbolic links counted as their own size.
    pub size: u64,
}

/// The backup root for a skills root: `skill-backups` beside its real
/// location.
pub fn backup_root(skills_root: &Path) -> PathBuf {
    let real = std::fs::canonicalize(skills_root).unwrap_or_else(|_| skills_root.to_path_buf());
    real.parent()
        .map(|parent| parent.join(BACKUP_ROOT_NAME))
        .unwrap_or_else(|| skills_root.join("..").join(BACKUP_ROOT_NAME))
}

/// The folder of a named backup, refusing a name that leaves the root.
pub fn folder_of(backup_root: &Path, name: &str) -> Result<PathBuf> {
    let mut parts = name.split('/');
    let (Some(id), Some(stamp), None) = (parts.next(), parts.next(), parts.next()) else {
        bail!("`{name}` is not a backup name");
    };
    let plain = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !plain(id) || !plain(stamp) || stamp.starts_with('.') {
        bail!("`{name}` is not a backup name");
    }
    Ok(backup_root.join(id).join(stamp))
}

/// A new, unused backup folder name for `id`.
pub fn new_name(backup_root: &Path, id: &str, reason: BackupReason) -> String {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let base = format!("{stamp}-{}", reason.as_str());
    let mut candidate = base.clone();
    let mut n = 2;
    while backup_root.join(id).join(&candidate).exists() {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    format!("{id}/{candidate}")
}

/// Write `backup.json` into a backup folder, last.
pub fn write_meta(folder: &Path, meta: &BackupMeta) -> Result<()> {
    let path = folder.join(META_FILE);
    std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(meta)?))
        .with_context(|| format!("writing {}", path.display()))
}

/// Read a backup's metadata.
pub fn read_meta(folder: &Path) -> Option<BackupMeta> {
    let bytes = std::fs::read(folder.join(META_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Every complete backup of `id`, newest first.
pub fn list(backup_root: &Path, id: &str) -> Vec<BackupEntry> {
    let dir = backup_root.join(id);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<BackupEntry> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if name.starts_with('.') {
                return None;
            }
            let folder = entry.path();
            let meta = read_meta(&folder)?;
            if !folder.join(TREE).is_dir() {
                return None;
            }
            Some(BackupEntry {
                name: format!("{id}/{name}"),
                size: tree_size(&folder.join(TREE)),
                meta,
            })
        })
        .collect();
    // Timestamps sort as text; the name breaks a tie in one second.
    out.sort_by(|a, b| b.meta.time.cmp(&a.meta.time).then(b.name.cmp(&a.name)));
    out
}

/// Every install id with at least one backup folder.
pub fn ids(backup_root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(backup_root) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|name| !name.starts_with('.'))
        .collect();
    ids.sort();
    ids
}

/// Keep the newest [`KEEP_PER_POOL`] of each pool for `id`; delete the rest.
/// Returns the names deleted.
pub fn prune(backup_root: &Path, id: &str) -> Vec<String> {
    let all = list(backup_root, id);
    let mut routine = 0;
    let mut person = 0;
    let mut deleted = Vec::new();
    for entry in all {
        let count = if entry.meta.routine {
            &mut routine
        } else {
            &mut person
        };
        *count += 1;
        if *count > KEEP_PER_POOL {
            if let Ok(folder) = folder_of(backup_root, &entry.name) {
                if std::fs::remove_dir_all(&folder).is_ok() {
                    deleted.push(entry.name);
                }
            }
        }
    }
    deleted
}

/// Delete all but the newest routine backup of `id`, to make room for a copy.
pub fn prune_routine_to_one(backup_root: &Path, id: &str) {
    for entry in list(backup_root, id)
        .into_iter()
        .filter(|e| e.meta.routine)
        .skip(1)
    {
        if let Ok(folder) = folder_of(backup_root, &entry.name) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| tree_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// True when two existing paths are on one file system.
pub fn same_device(a: &Path, b: &Path) -> bool {
    if other_device::forced() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev(),
            _ => true,
        }
    }
    #[cfg(not(unix))]
    {
        // Without a volume serial number in std, two paths on one drive letter
        // are taken to be one volume; a skills root that is itself a mount
        // point there falls back to the copy path at rename time.
        let root = |p: &Path| {
            std::fs::canonicalize(p)
                .ok()
                .and_then(|p| p.components().next().map(|c| c.as_os_str().to_owned()))
        };
        root(a) == root(b)
    }
}

/// Lets a test take the cross-device path (`install::copy_backup_first`) on one
/// disk. Never forced outside tests.
pub(super) mod other_device {
    #[cfg(test)]
    thread_local! {
        static FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Treat every pair of paths as two file systems on this thread, until
    /// called again with `false`.
    #[cfg(test)]
    pub fn force(on: bool) {
        FORCED.with(|forced| forced.set(on));
    }

    #[cfg(test)]
    pub(super) fn forced() -> bool {
        FORCED.with(std::cell::Cell::get)
    }

    #[cfg(not(test))]
    pub(super) fn forced() -> bool {
        false
    }
}

/// Copy a tree, keeping symbolic links as links and file modes, to a path that
/// must not exist yet.
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(from)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, to)?;
        #[cfg(windows)]
        {
            if from.is_dir() {
                std::os::windows::fs::symlink_dir(&target, to)?;
            } else {
                std::os::windows::fs::symlink_file(&target, to)?;
            }
        }
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir(to).with_context(|| format!("creating {}", to.display()))?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        std::fs::set_permissions(to, meta.permissions()).ok();
        return Ok(());
    }
    std::fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
    std::fs::set_permissions(to, meta.permissions()).ok();
    Ok(())
}

/// Move a tree to a path on possibly another file system: a rename, or a copy
/// that keeps links and modes followed by deleting the source.
pub fn move_tree(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_tree(from, to).inspect_err(|_| {
                let _ = std::fs::remove_dir_all(to);
            })?;
            std::fs::remove_dir_all(from).with_context(|| format!("removing {}", from.display()))
        }
    }
}

/// An intent file: a swap that will move `.br-replaced-*` into a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Intent {
    /// The `.br-replaced-<id>-<nonce>` folder name in the skills root.
    pub replaced: String,
    /// The backup name it moves to.
    pub backup: String,
    pub meta: BackupMeta,
}

/// Write an intent file for `id` and sync it. Returns its path.
pub fn write_intent(backup_root: &Path, id: &str, intent: &Intent) -> Result<PathBuf> {
    use std::io::Write;
    let dir = backup_root.join(id);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!(".intent-{}.json", super::install::nonce()));
    let mut file = std::fs::File::create(&path)?;
    file.write_all(serde_json::to_string(intent)?.as_bytes())?;
    file.sync_all().ok();
    Ok(path)
}

/// Every intent file of `id`, with its contents.
pub fn intents(backup_root: &Path, id: &str) -> Vec<(PathBuf, Intent)> {
    let Ok(entries) = std::fs::read_dir(backup_root.join(id)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(".intent-") && n.ends_with(".json"))
        })
        .filter_map(|e| {
            let intent = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
            Some((e.path(), intent))
        })
        .collect()
}

/// Move a replaced tree into its backup and write its metadata, as an intent
/// file describes.
pub fn finish_intent(skills_root: &Path, backup_root: &Path, path: &Path, intent: &Intent) {
    let replaced = skills_root.join(&intent.replaced);
    if let Ok(folder) = folder_of(backup_root, &intent.backup) {
        let tree = folder.join(TREE);
        if replaced.is_dir() && !tree.exists() {
            if std::fs::create_dir_all(&folder).is_ok() && move_tree(&replaced, &tree).is_ok() {
                let _ = write_meta(&folder, &intent.meta);
            }
        } else if tree.is_dir() && read_meta(&folder).is_none() {
            let _ = write_meta(&folder, &intent.meta);
        }
    }
    let _ = std::fs::remove_file(path);
}
