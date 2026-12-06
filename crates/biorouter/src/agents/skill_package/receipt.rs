//! The receipt a BAAM install leaves in its folder (docs/extensions/skill-updates.md).
//!
//! A receipt is `.biorouter-receipt.json` at the root of an install folder: the
//! bundle folder for a bundle, the skill's own folder for a single skill or a
//! component installed on its own. It links the folder to one release of one
//! BAAM skill (`registryId`), names the file digests the importer wrote, and
//! says whether a person turned automatic updates off. Nothing but a receipt
//! lets the update engine touch a folder (apart from the adoption evidence in
//! `update.rs`), and a folder without one is never updated.
//!
//! # Why it cannot be forged by a package
//!
//! macOS and Windows fold case, and APFS also ignores Unicode normalisation, so
//! a package's `.Biorouter-Receipt.json` would be the same file as the
//! receipt. Three rules close it:
//!
//! - **Strip by folded name.** The planner drops any archive entry whose last
//!   segment, after NFKC and lowercasing, is the receipt's name
//!   ([`is_receipt_name`]), at any depth.
//! - **Write it new.** [`write_new`] creates the file with `create_new`, so a
//!   variant that reached staging fails the install instead of being written
//!   over under its own spelling.
//! - **Read it by listing.** [`read`] lists the folder and accepts only the
//!   entry whose name is byte for byte [`RECEIPT_FILE`]; a folder holding any
//!   other spelling has no valid receipt.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::agents::skill_catalog::PACKAGE_RECORD_FILE;
use crate::marketplace_declarations::skill_release_address;

/// The receipt's one name.
pub const RECEIPT_FILE: &str = ".biorouter-receipt.json";
/// The receipt format this build writes and reads.
pub const RECEIPT_FORMAT: u32 = 1;
/// The only `source` this build writes.
pub const RECEIPT_SOURCE: &str = "baam";

/// How the install folder relates to its release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReceiptShape {
    /// The whole bundle, at `<root>/<registryId>/`.
    Bundle,
    /// One skill release, at `<root>/<registryId>/`.
    Single,
    /// One component of a bundle installed as its own skill.
    Component,
}

/// Whether a component install took every component or a chosen few.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum SelectionMode {
    All,
    Chosen,
}

/// The choice a component install made, replayed by every update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub mode: SelectionMode,
    /// The bundle's components in the release that was installed, so an update
    /// can tell a component the bundle added from one the person removed.
    pub release_components: Vec<String>,
}

/// Which door wrote the receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum Door {
    /// The HTTP install route, from the desktop or a served browser.
    Settings,
    Agent,
    Cli,
    Update,
    Switch,
    Adopted,
    Kept,
    Restore,
}

/// Whether the engine may update this folder on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum UpdatesMode {
    Auto,
    Off,
}

/// Format 1 of the receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub format: u32,
    pub source: String,
    pub install_id: String,
    pub registry_id: String,
    pub shape: ReceiptShape,
    pub component: Option<String>,
    pub selection: Option<Selection>,
    pub download: String,
    /// `None` only for a restored or kept copy that never came from a release
    /// Biorouter checked.
    pub archive_sha256: Option<String>,
    /// The version BAAM declared for `archive_sha256`, or `None` when the
    /// published digest did not match at install (the lag window).
    pub declared_version: Option<String>,
    /// What each installed SKILL.md states in `metadata.version`.
    #[serde(default)]
    pub skill_versions: BTreeMap<String, Option<String>>,
    /// Every path the importer wrote, relative to the folder, to its SHA-256.
    /// The receipt and `biorouter-package.json` are never listed.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    pub installed_at: String,
    pub door: Door,
    pub updates: UpdatesMode,
}

impl Receipt {
    /// The installed version the update rule compares with: the declared
    /// version, else the highest version any SKILL.md states.
    pub fn installed_version(&self) -> Option<semver::Version> {
        if let Some(version) = self
            .declared_version
            .as_deref()
            .and_then(|v| semver::Version::parse(v).ok())
        {
            return Some(version);
        }
        self.skill_versions
            .values()
            .flatten()
            .filter_map(|v| semver::Version::parse(v).ok())
            .max()
    }

    /// Why this receipt does not describe the folder named `folder`, or `None`
    /// when it is valid: format 1, source baam, `installId` the folder's name,
    /// the pinned address for `registryId`, and a shape whose fields agree.
    pub fn refusal(&self, folder: &str) -> Option<&'static str> {
        if self.format != RECEIPT_FORMAT {
            return Some("format");
        }
        if self.source != RECEIPT_SOURCE {
            return Some("source");
        }
        if self.install_id != folder {
            return Some("installId");
        }
        if !crate::marketplace_declarations::is_skill_release_id(&self.registry_id) {
            return Some("registryId");
        }
        if self.download != skill_release_address(&self.registry_id) {
            return Some("download");
        }
        match self.shape {
            ReceiptShape::Bundle | ReceiptShape::Single => {
                if self.install_id != self.registry_id
                    || self.component.is_some()
                    || self.selection.is_some()
                {
                    return Some("shape");
                }
            }
            ReceiptShape::Component => {
                if self.component.is_none() || self.selection.is_none() {
                    return Some("shape");
                }
            }
        }
        if let Some(digest) = &self.archive_sha256 {
            if !is_sha256(digest) {
                return Some("archiveSha256");
            }
        }
        None
    }
}

fn is_sha256(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A name folded the way the receipt name is compared: NFKC, then Unicode
/// lowercase.
fn folded(name: &str) -> String {
    name.nfkc().collect::<String>().to_lowercase()
}

/// True when `name` (one path segment) is the receipt's name in any case or
/// normalisation.
pub fn is_receipt_name(name: &str) -> bool {
    folded(name) == RECEIPT_FILE
}

/// True when the last segment of `path` is the receipt's name in any spelling.
pub fn path_is_receipt(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(is_receipt_name)
}

/// What [`read`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
// Read once per folder and consumed at once; never stored in bulk.
#[allow(clippy::large_enum_variant)]
pub enum ReceiptRead {
    /// No entry of that name in any spelling.
    Absent,
    /// A receipt the folder can be managed by.
    Valid(Receipt),
    /// A variant spelling, an unreadable file, or a receipt that does not
    /// describe this folder. The folder is never touched.
    Invalid(&'static str),
}

impl ReceiptRead {
    pub fn valid(self) -> Option<Receipt> {
        match self {
            Self::Valid(receipt) => Some(receipt),
            _ => None,
        }
    }
}

/// Read the receipt of an install folder, by listing it.
pub fn read(folder: &Path) -> ReceiptRead {
    let Some(name) = folder.file_name().and_then(|n| n.to_str()) else {
        return ReceiptRead::Invalid("folder");
    };
    read_as(folder, name)
}

/// [`read`] for a tree that will be installed as `name` but sits elsewhere
/// now (a restore's staging folder).
pub fn read_as(folder: &Path, name: &str) -> ReceiptRead {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return ReceiptRead::Absent;
    };
    let mut exact = false;
    for entry in entries.flatten() {
        let entry_name = entry.file_name();
        let Some(entry_name) = entry_name.to_str() else {
            continue;
        };
        if !is_receipt_name(entry_name) {
            continue;
        }
        if entry_name != RECEIPT_FILE {
            return ReceiptRead::Invalid("variant");
        }
        exact = true;
    }
    if !exact {
        return ReceiptRead::Absent;
    }
    let path = folder.join(RECEIPT_FILE);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        _ => return ReceiptRead::Invalid("not a file"),
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return ReceiptRead::Invalid("unreadable");
    };
    if bytes.len() > 4 * 1024 * 1024 {
        return ReceiptRead::Invalid("too large");
    }
    let Ok(receipt) = serde_json::from_slice::<Receipt>(&bytes) else {
        return ReceiptRead::Invalid("json");
    };
    match receipt.refusal(name) {
        None => ReceiptRead::Valid(receipt),
        Some(reason) => ReceiptRead::Invalid(reason),
    }
}

/// Write `receipt` into `folder` as a new file. Fails when any file of that
/// name already exists, in this spelling or one the file system folds to it.
pub fn write_new(folder: &Path, receipt: &Receipt) -> Result<()> {
    let path = folder.join(RECEIPT_FILE);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("writing the BAAM receipt {}", path.display()))?;
    file.write_all(serde_json::to_string_pretty(receipt)?.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all().ok();
    Ok(())
}

/// Replace the receipt of a folder Biorouter holds the lease for. Written to a
/// sibling file and renamed over it, so a crash leaves the old one or the new.
pub fn replace(folder: &Path, receipt: &Receipt) -> Result<()> {
    let temporary = folder.join(format!(".br-receipt-{}", super::install::nonce()));
    std::fs::write(
        &temporary,
        format!("{}\n", serde_json::to_string_pretty(receipt)?),
    )
    .with_context(|| format!("writing {}", temporary.display()))?;
    std::fs::rename(&temporary, folder.join(RECEIPT_FILE)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })?;
    Ok(())
}

/// The lowercase hex SHA-256 of some bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The lowercase hex SHA-256 of a file, read in pieces so a large file is
/// never held in memory whole.
pub fn sha256_of_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("reading {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// One digest for a whole file tree: the SHA-256 of `<path>\t<sha256>\n` for
/// every file, in path order. `scripts/write-skill-legacy-trees.py` computes
/// the same digest from the biorouter-skills history.
pub fn tree_digest(files: &BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    for (path, digest) in files {
        hasher.update(path.as_bytes());
        hasher.update(b"\t");
        hasher.update(digest.as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

/// The digests a plan's files will have once written, keyed by their path in
/// the install folder. The receipt, the package record and files tools make on
/// their own ([`is_tool_made`]) are never listed: a release that ships a
/// `__pycache__/*.pyc` or a `.DS_Store` still installs it, but a [`FolderScan`]
/// never sees it, so listing it would read as an edit the moment a tool
/// removed or rewrote it, and hold every later update.
pub fn plan_digests(files: &[(String, Vec<u8>)]) -> BTreeMap<String, String> {
    files
        .iter()
        .filter(|(path, _)| !is_untracked(path) && !is_tool_made(path))
        .map(|(path, data)| (path.clone(), sha256_hex(data)))
        .collect()
}

/// Files the importer rewrites on every install, never compared.
fn is_untracked(path: &str) -> bool {
    path_is_receipt(path) || path == PACKAGE_RECORD_FILE
}

/// Files tools write on their own, which never count as a person's edit.
pub fn is_tool_made(path: &str) -> bool {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    leaf == ".DS_Store"
        || leaf.starts_with("._")
        || leaf.eq_ignore_ascii_case("Thumbs.db")
        || leaf.eq_ignore_ascii_case("desktop.ini")
        || leaf.ends_with(".pyc")
        || path
            .split('/')
            .any(|segment| segment == "__pycache__" || segment == ".ipynb_checkpoints")
        || leaf.starts_with(".br-receipt-")
}

/// One walk of an install folder, without following symbolic links.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderScan {
    /// Every regular file, relative path to SHA-256, minus the receipt, the
    /// package record and files tools make on their own.
    pub files: BTreeMap<String, String>,
    /// Relative paths of symbolic links found anywhere.
    pub symlinks: Vec<String>,
}

impl FolderScan {
    /// Walk `folder`.
    pub fn of(folder: &Path) -> Result<Self> {
        let mut scan = FolderScan::default();
        walk(folder, folder, &mut scan)?;
        Ok(scan)
    }

    /// The paths that differ from `expected`: a listed file changed or missing,
    /// a file not listed, or a symbolic link. Empty when the folder holds
    /// exactly what the receipt recorded. A listed file tools make on their own
    /// is never compared, because the walk never records one.
    pub fn edits(&self, expected: &BTreeMap<String, String>) -> Vec<String> {
        let mut out: Vec<String> = self.symlinks.clone();
        for (path, digest) in expected {
            if is_untracked(path) || is_tool_made(path) {
                continue;
            }
            if self.files.get(path) != Some(digest) {
                out.push(path.clone());
            }
        }
        for path in self.files.keys() {
            if !expected.contains_key(path) {
                out.push(path.clone());
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

fn walk(root: &Path, dir: &Path, scan: &mut FolderScan) -> Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        let relative = relative_path(root, &path);
        let meta = std::fs::symlink_metadata(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        if meta.file_type().is_symlink() {
            scan.symlinks.push(relative);
        } else if meta.is_dir() {
            walk(root, &path, scan)?;
        } else if meta.is_file() {
            if is_untracked(&relative) || is_tool_made(&relative) {
                continue;
            }
            scan.files.insert(relative, sha256_of_file(&path)?);
        }
    }
    Ok(())
}

fn relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// What each `SKILL.md` in a folder states in `metadata.version`, by skill
/// name: the root one for a single skill, each recorded component's for a
/// bundle.
pub fn skill_versions_on_disk(folder: &Path) -> BTreeMap<String, Option<String>> {
    let files: Vec<PathBuf> = match super::baam::recorded_components(folder) {
        Some(components) if folder.join(PACKAGE_RECORD_FILE).is_file() => components
            .into_iter()
            .map(|(_, directory)| folder.join(directory).join("SKILL.md"))
            .collect(),
        _ => vec![folder.join("SKILL.md")],
    };
    files
        .into_iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            let (metadata, _) =
                crate::agents::skills_extension::SkillsClient::parse_frontmatter(&text).ok()?;
            let version = super::baam::frontmatter(&text)
                .and_then(crate::agents::skill_credits::skill_version_in_frontmatter);
            Some((metadata.name, version))
        })
        .collect()
}

/// A receipt for a folder that never came from a release Biorouter checked:
/// a restored copy that had none (`door: "restore"`) or a person's copy they
/// chose to keep (`door: "kept"`). Written with `updates: "off"`, and after
/// **Resume automatic updates** it is never applied over automatically.
pub fn unverified(
    install_id: &str,
    registry_id: &str,
    shape: ReceiptShape,
    scan: &FolderScan,
    skill_versions: BTreeMap<String, Option<String>>,
    door: Door,
) -> Receipt {
    Receipt {
        format: RECEIPT_FORMAT,
        source: RECEIPT_SOURCE.to_owned(),
        install_id: install_id.to_owned(),
        registry_id: registry_id.to_owned(),
        shape,
        component: None,
        selection: None,
        download: skill_release_address(registry_id),
        archive_sha256: None,
        declared_version: None,
        skill_versions,
        files: scan.files.clone(),
        installed_at: now_rfc3339(),
        door,
        updates: UpdatesMode::Off,
    }
}

/// The UTC time now, as receipts and the history write it.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod tests;
