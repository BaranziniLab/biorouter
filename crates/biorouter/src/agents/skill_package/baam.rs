//! Where a BAAM install comes from, and the evidence an older one carries.
//!
//! [`BaamOrigin`] rides on an [`ImportPlan`] from the door that verified it to
//! the receipt `install_in` writes. It is set two ways:
//!
//! 1. **By registry id** ([`plan_for_registry_id`]): the registry row's address
//!    must be the pinned one for the id, the asset is downloaded from it, and
//!    its SHA-256 is compared with the declarations row before the archive is
//!    opened. A person's install whose digest does not match yet (the lag
//!    between a release and BAAM's redeploy) goes ahead with `declaredVersion:
//!    null`; no automatic path ever accepts a mismatch.
//! 2. **By digest** ([`recognise_by_digest`]): any other door's archive whose
//!    SHA-256 equals the digest published for the plan's own id.
//!
//! The BAAM marker ([`folder_marker`]) is the adoption evidence for a folder
//! installed before receipts existed. A folder from a release older than the
//! marker carries none; its evidence is its whole file tree matching one BAAM
//! published ([`LegacyTrees`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::{bail, Context, Result};

use super::receipt::{
    now_rfc3339, plan_digests, Door, Receipt, ReceiptShape, Selection, UpdatesMode, RECEIPT_FORMAT,
    RECEIPT_SOURCE,
};
use super::{ImportKind, ImportPlan};
use crate::agents::skill_catalog::PACKAGE_RECORD_FILE;
use crate::agents::skills_extension::SkillsClient;
use crate::marketplace_declarations::{
    skill_release_address, Declarations, SkillRelease, SkillReleaseKind,
};

/// Where a planned install came from, carried to its receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaamOrigin {
    pub registry_id: String,
    pub shape: ReceiptShape,
    pub component: Option<String>,
    pub selection: Option<Selection>,
    /// The SHA-256 of the release asset the plan was built from, when it was
    /// checked against a published one.
    pub archive_sha256: Option<String>,
    /// The version BAAM declared for that digest, or `None` in the lag window.
    pub declared_version: Option<String>,
    pub door: Door,
    pub updates: UpdatesMode,
}

impl BaamOrigin {
    /// The origin of a whole release.
    pub fn release(
        registry_id: &str,
        kind: ImportKind,
        archive_sha256: Option<String>,
        declared_version: Option<String>,
        door: Door,
    ) -> Self {
        Self {
            registry_id: registry_id.to_owned(),
            shape: match kind {
                ImportKind::Bundle => ReceiptShape::Bundle,
                ImportKind::Single => ReceiptShape::Single,
            },
            component: None,
            selection: None,
            archive_sha256,
            declared_version,
            door,
            updates: UpdatesMode::Auto,
        }
    }
}

/// The receipt a staged plan gets. `skill_versions` is read from staging.
pub fn receipt_for(
    plan: &ImportPlan,
    origin: &BaamOrigin,
    skill_versions: BTreeMap<String, Option<String>>,
) -> Receipt {
    Receipt {
        format: RECEIPT_FORMAT,
        source: RECEIPT_SOURCE.to_owned(),
        install_id: plan.id.clone(),
        registry_id: origin.registry_id.clone(),
        shape: origin.shape,
        component: origin.component.clone(),
        selection: origin.selection.clone(),
        download: skill_release_address(&origin.registry_id),
        archive_sha256: origin.archive_sha256.clone(),
        declared_version: origin.declared_version.clone(),
        skill_versions,
        files: plan_digests(&plan.files),
        installed_at: now_rfc3339(),
        door: origin.door,
        updates: origin.updates,
    }
}

/// Attach a verified BAAM origin to `plan` when `archive_sha256` is the digest
/// the declarations publish for the plan's own id. Returns whether it did.
///
/// Used by every door that did not name a registry id: Add Skill by URL or
/// `.zip`, `biorouter skill install` and `importSkillPackage`.
pub fn recognise_by_digest(
    plan: &mut ImportPlan,
    archive_sha256: &str,
    declarations: &Declarations,
    door: Door,
) -> bool {
    let Some(release) = declarations.skill_release(&plan.id) else {
        return false;
    };
    if release.sha256 != archive_sha256 || !kind_matches(release.kind, plan.kind) {
        return false;
    }
    apply_release(plan, release, Some(archive_sha256.to_owned()), true, door);
    true
}

fn kind_matches(kind: SkillReleaseKind, plan: ImportKind) -> bool {
    matches!(
        (kind, plan),
        (SkillReleaseKind::Bundle, ImportKind::Bundle)
            | (SkillReleaseKind::Skill, ImportKind::Single)
    )
}

/// Set a BAAM origin for a plan built from `release`'s asset. `verified` says
/// the asset's digest matched the published one.
pub fn apply_release(
    plan: &mut ImportPlan,
    release: &SkillRelease,
    archive_sha256: Option<String>,
    verified: bool,
    door: Door,
) {
    let declared = verified.then(|| release.version.to_string());
    if plan.kind == ImportKind::Bundle {
        if let Some(version) = &declared {
            plan.version = Some(version.clone());
        }
    }
    plan.source.installer = Some("marketplace".to_owned());
    plan.source.url = Some(skill_release_address(&release.id));
    plan.baam = Some(BaamOrigin::release(
        &release.id,
        plan.kind,
        archive_sha256,
        declared,
        door,
    ));
}

/// Downloads a release asset. The daemon uses [`HttpAssetFetcher`]; tests use
/// a fake so nothing reaches the network.
#[async_trait::async_trait]
pub trait AssetFetcher: Send + Sync {
    /// The bytes at `url`, within the importer's byte cap.
    async fn fetch(&self, url: &str) -> Result<Vec<u8>>;
}

/// The importer's own client, pinned to BAAM release addresses.
pub struct HttpAssetFetcher;

#[async_trait::async_trait]
impl AssetFetcher for HttpAssetFetcher {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        if !url.starts_with(crate::marketplace_declarations::SKILL_RELEASES) {
            bail!("{url} is not a BAAM skill release address");
        }
        super::source::download_bytes(url).await
    }
}

/// The plan for one release asset's bytes. `expected` is the published digest;
/// a mismatch is an error when `require_match`, and an unverified plan when not
/// (a person's install in the lag window).
pub fn plan_release_bytes(
    id: &str,
    bytes: &[u8],
    release: Option<&SkillRelease>,
    require_match: bool,
    door: Door,
) -> Result<ImportPlan> {
    let digest = super::receipt::sha256_hex(bytes);
    let verified = release.is_some_and(|release| release.sha256 == digest);
    if require_match && !verified {
        bail!(DigestMismatch {
            id: id.to_owned(),
            published: release.map(|r| r.sha256.clone()),
            found: digest,
        });
    }
    let (entries, wrapper) = if verified {
        super::source::read_verified(bytes, &digest)?
    } else {
        super::source::read_checked(bytes)?
    };
    let mut id_hints = vec![id.to_owned()];
    if let Some(wrapper) = wrapper {
        id_hints.push(wrapper);
    }
    let mut plan = super::plan_from_entries(
        entries,
        &id_hints,
        super::SourceProvenance {
            url: Some(skill_release_address(id)),
            installer: Some("marketplace".to_owned()),
            ..Default::default()
        },
    )?;
    if plan.id != id {
        bail!(
            "the BAAM release for `{id}` plans as `{}`, so it was not installed",
            plan.id
        );
    }
    match release {
        Some(release) => apply_release(&mut plan, release, Some(digest), verified, door),
        None => {
            plan.baam = Some(BaamOrigin::release(id, plan.kind, Some(digest), None, door));
        }
    }
    if !verified {
        if let Some(origin) = plan.baam.as_mut() {
            origin.declared_version = None;
        }
    }
    Ok(plan)
}

/// The published digest and the downloaded one differ.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the release of `{id}` does not match the SHA-256 BAAM lists for it")]
pub struct DigestMismatch {
    pub id: String,
    pub published: Option<String>,
    pub found: String,
}

/// The plan for a registry id, from its pinned address. Refuses a registry row
/// whose address is any other. Reads the declarations copy that
/// `load_marketplace_catalog` just refreshed; it never fetches them again.
pub async fn plan_for_registry_id(id: &str, door: Door) -> Result<ImportPlan> {
    let loaded = crate::marketplace::load_marketplace_catalog()
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let descriptor = loaded
        .catalog
        .resolve_skill_for_install(id)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    plan_for_registry_row(
        id,
        descriptor.download_url.as_str(),
        &HttpAssetFetcher,
        &crate::marketplace_declarations::current_load().declarations,
        door,
    )
    .await
}

/// [`plan_for_registry_id`] with its inputs stated, for tests.
pub async fn plan_for_registry_row(
    id: &str,
    registry_download: &str,
    fetcher: &dyn AssetFetcher,
    declarations: &Declarations,
    door: Door,
) -> Result<ImportPlan> {
    let pinned = skill_release_address(id);
    if registry_download != pinned {
        bail!(
            "BAAM lists `{id}` at {registry_download}, not at its release address {pinned}, so it \
             was not installed"
        );
    }
    let bytes = fetcher.fetch(&pinned).await?;
    let release = declarations.skill_release(id).cloned();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        plan_release_bytes(&id, &bytes, release.as_ref(), false, door)
    })
    .await
    .context("planning the BAAM release")?
}

/// The marker a folder in Biorouter's root carries, read as adoption evidence:
/// every SKILL.md (the single skill's, or each component the bundle's
/// `biorouter-package.json` records) states the same plain version and a known
/// origin, the curator line when present is exact, and a `PROVENANCE.md`, when
/// present, is the generated one. Returns that version and the component names.
pub fn folder_marker(
    folder: &Path,
    kind: SkillReleaseKind,
) -> Option<(semver::Version, Vec<String>)> {
    if let Some(text) = read_small(&folder.join("PROVENANCE.md")) {
        if !is_generated_provenance(&text) {
            return None;
        }
    }
    let mut version: Option<semver::Version> = None;
    let mut names = Vec::new();
    let skill_files: Vec<std::path::PathBuf> = match kind {
        SkillReleaseKind::Skill => vec![folder.join("SKILL.md")],
        SkillReleaseKind::Bundle => recorded_components(folder)?
            .into_iter()
            .map(|(_, directory)| folder.join(directory).join("SKILL.md"))
            .collect(),
    };
    if skill_files.is_empty() {
        return None;
    }
    for path in skill_files {
        let text = read_small(&path)?;
        let (metadata, _) = SkillsClient::parse_frontmatter(&text).ok()?;
        let yaml = frontmatter(&text)?;
        let marker = crate::agents::skill_credits::skill_marker_in_frontmatter(yaml)?;
        match &version {
            None => version = Some(marker.version),
            Some(v) if *v == marker.version => {}
            Some(_) => return None,
        }
        names.push(metadata.name);
    }
    Some((version?, names))
}

/// The components a bundle's `biorouter-package.json` records, as (name,
/// directory). `None` when the record is missing or unreadable.
pub fn recorded_components(folder: &Path) -> Option<Vec<(String, String)>> {
    let text = read_small(&folder.join(PACKAGE_RECORD_FILE))?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let components = value.get("components")?.as_array()?;
    components
        .iter()
        .map(|c| {
            let name = c.get("name")?.as_str()?.to_owned();
            let directory = c.get("directory")?.as_str()?.to_owned();
            super::archive::safe_entry_name(&directory).ok()?;
            Some((name, directory))
        })
        .collect()
}

/// The file trees of every BAAM skill release from before the marker existed
/// (2026-11-22), as [`super::receipt::tree_digest`] computes them, by registry
/// id. A folder whose tree is one of these is byte for byte a BAAM release,
/// which is the positive evidence the engine adopts on when there is no
/// marker. The set is closed: every later release carries the marker.
/// Written by `scripts/write-skill-legacy-trees.py` from the biorouter-skills
/// history into `legacy_trees.json`, which is compiled in.
#[derive(Debug, Clone, Default)]
pub struct LegacyTrees(Arc<BTreeMap<String, BTreeSet<String>>>);

const LEGACY_TREES: &str = include_str!("legacy_trees.json");

impl LegacyTrees {
    /// The table compiled into this build.
    pub fn embedded() -> Self {
        static TABLE: OnceLock<LegacyTrees> = OnceLock::new();
        TABLE
            .get_or_init(|| Self::from_json(LEGACY_TREES).unwrap_or_default())
            .clone()
    }

    /// Read a table in the `legacy_trees.json` format.
    pub fn from_json(text: &str) -> Result<Self> {
        #[derive(serde::Deserialize)]
        struct Table {
            format: u32,
            trees: BTreeMap<String, BTreeSet<String>>,
        }
        let table: Table = serde_json::from_str(text).context("reading the legacy tree table")?;
        if table.format != 1 {
            bail!("unknown legacy tree table format {}", table.format);
        }
        Ok(Self(Arc::new(table.trees)))
    }

    /// Whether `tree` is the digest of a pre-marker release of `id`.
    pub fn holds(&self, id: &str, tree: &str) -> bool {
        self.0.get(id).is_some_and(|trees| trees.contains(tree))
    }

    /// Every registry id with at least one tree.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Every tree, by registry id.
    pub fn trees(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .flat_map(|(id, trees)| trees.iter().map(move |t| (id.as_str(), t.as_str())))
    }
}

/// The id a bundle's `biorouter-package.json` records.
pub fn recorded_id(folder: &Path) -> Option<String> {
    let text = read_small(&folder.join(PACKAGE_RECORD_FILE))?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("id")?.as_str().map(str::to_owned)
}

const PROVENANCE_HEADING: &str = "# Provenance and credits: ";
const PROVENANCE_GENERATED: &str =
    "<!-- Generated from catalog.json by scripts/render-readme.mjs. Do not edit by hand. -->";

fn is_generated_provenance(text: &str) -> bool {
    text.lines()
        .next()
        .is_some_and(|line| line.starts_with(PROVENANCE_HEADING))
        && text.contains(PROVENANCE_GENERATED)
}

fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The text between a SKILL.md's two `---` lines.
pub fn frontmatter(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---")?;
    let rest = rest
        .strip_prefix('\n')
        .or_else(|| rest.strip_prefix("\r\n"))?;
    let end = rest.find("\n---")?;
    rest.get(..end)
}

/// What each staged SKILL.md states in `metadata.version`, by skill name.
pub fn staged_versions(staging: &Path, plan: &ImportPlan) -> BTreeMap<String, Option<String>> {
    plan.components
        .iter()
        .map(|component| {
            let path = if plan.kind == ImportKind::Single {
                staging.join("SKILL.md")
            } else {
                staging.join(&component.directory).join("SKILL.md")
            };
            let version = std::fs::read_to_string(path).ok().and_then(|text| {
                frontmatter(&text)
                    .and_then(crate::agents::skill_credits::skill_version_in_frontmatter)
            });
            (component.name.clone(), version)
        })
        .collect()
}

#[cfg(test)]
#[path = "baam_tests.rs"]
mod tests;
