//! The canonical skill catalog: **one** enumeration of the skill roots, **one**
//! discovery pass over them, and **one** composition of machine-wide with
//! per-session enablement.
//!
//! # Why this module exists (#113)
//!
//! Before it, three surfaces answered "which skills exist?" independently and
//! disagreed:
//!
//! * the backend scanned seven root kinds, including
//!   `~/.config/biorouter/extensions/<name>/skills`;
//! * the desktop renderer scanned **three** (`skillUtils.ts`'s `ALL_SKILL_DIRS`),
//!   so a skill bundled inside an installed extension was active for the model
//!   and invisible in the picker;
//! * the CLI scanned the backend's roots, and was therefore right — which is how
//!   `biorouter skill list` could show a skill the GUI had no row for.
//!
//! A second scanner with a different root list is not a bug you fix once; the
//! lists drift again the next time a root is added. So the roots are enumerated
//! **here**, [`SkillsClient::get_default_skill_directories`] delegates to
//! [`roots`], and the renderer is served this catalog over HTTP instead of
//! walking the filesystem itself.
//!
//! [`SkillsClient::get_default_skill_directories`]: super::skills_extension::SkillsClient::get_default_skill_directories
//!
//! # Why the catalog is refreshable, and what that fixes
//!
//! `SkillsClient` used to discover skills **in its constructor** and hold the
//! result for the life of the process. A skill installed afterwards was
//! therefore not in that client's map, so no amount of UI toggling could make
//! it loadable — the third root cause in #113, and the one that reads as "the
//! toggle does nothing" rather than as staleness.
//!
//! The catalog here is a process-global snapshot that every `SkillsClient`
//! reads through, so refreshing it reaches **every live conversation at once**
//! rather than only the one that triggered the install.
//!
//! Staleness is decided by two cheap tests, in this order:
//!
//! 1. the **root set** — recomputed on every read, because `Paths::config_dir`
//!    resolves `BIOROUTER_PATH_ROOT` at call time and a newly installed
//!    extension adds a root;
//! 2. the **modification time of every watched path** — each root, every bundle
//!    directory, each component parent, every package record, and every
//!    skill's and bundle's `PROVENANCE.md` path. Creating `<bundle>/<child>/`
//!    bumps the component parent; editing only an authoritative package record
//!    bumps neither directory; a `PROVENANCE.md` dropped into a skill's own
//!    folder bumps only that folder, so its path is watched whether or not it
//!    exists yet.
//!
//! ⚠ **mtime has one-second granularity on some filesystems**, so a write in
//! the same second as the scan can be missed. That window is closed for every
//! change Biorouter makes itself: the importer, the session route and the
//! refresh route all call [`invalidate`]. It stays open only for a write by
//! *another process* — a `biorouter skill install` from a terminal — which the
//! interface's explicit refresh covers. Do not replace the explicit
//! invalidations with "the mtime check will catch it".

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::session_skills::{OverrideMatch, SessionSkillOverride};
use super::skill_bundles::{self, BundleManifest, ChoiceIndex, SessionWrite, SwitchTarget};
use super::skill_credits::SkillCredit;
use super::skill_package::update::BaamSummary;
use super::skill_redirects::{CarriedChoice, Expanded, Redirects};
use super::skills_extension::{self, Skill};
use crate::config::paths::Paths;
use crate::marketplace_credits::CreditOrigin;

/// Which of the five kinds of root a skill came from.
///
/// ⚠ A **unit-variant** enum carrying no data, with the extension name held
/// beside it in [`SkillSource`] rather than inside an `Extension { .. }`
/// variant. The variant form is the more natural Rust, and it generates an
/// internally-tagged object that `serde(flatten)` and `utoipa` disagree about —
/// the spec emits an `allOf` the TypeScript client cannot narrow. A flat struct
/// crosses the wire unambiguously, which matters more here than the tidier
/// type, because this shape IS the contract the picker renders from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum SkillSourceKind {
    /// `~/.claude/skills` — shared with other agents.
    ClaudeHome,
    /// `~/.config/agents/skills` — the portable cross-agent location.
    AgentsHome,
    /// `~/.config/biorouter/skills` — where Biorouter installs.
    Biorouter,
    /// `~/.config/biorouter/extensions/<extension>/skills` — skills that ship
    /// inside an installed extension bundle.
    Extension,
    /// `<cwd>/.claude/skills`, `<cwd>/.biorouter/skills`, `<cwd>/.agents/skills`.
    Project,
}

/// Where a skill came from, as the interface shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillSource {
    pub kind: SkillSourceKind,
    /// The extension's directory name, when `kind` is `extension`.
    pub extension: Option<String>,
    /// A short human label for the "where from" chip — the extension's name
    /// when it has one, else the root's own.
    pub label: String,
}

impl SkillSource {
    pub fn new(kind: SkillSourceKind, extension: Option<String>) -> Self {
        let label = match (&kind, &extension) {
            (SkillSourceKind::Extension, Some(extension)) => extension.clone(),
            (SkillSourceKind::ClaudeHome, _) => "Claude".to_string(),
            (SkillSourceKind::AgentsHome, _) => "Agents".to_string(),
            (SkillSourceKind::Biorouter, _) | (SkillSourceKind::Extension, None) => {
                "Biorouter".to_string()
            }
            (SkillSourceKind::Project, _) => "Project".to_string(),
        };
        Self {
            kind,
            extension,
            label,
        }
    }
}

/// One directory skills are discovered under, with its provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillRoot {
    #[schema(value_type = String)]
    pub path: PathBuf,
    pub source: SkillSource,
}

/// Every directory skills are discovered under, in override order (later wins).
///
/// This is the **single** definition of that list. Adding a root means editing
/// this function and nothing else: the backend extension, the CLI and the
/// desktop interface all reach it from here.
pub fn roots() -> Vec<SkillRoot> {
    let mut roots = Vec::new();

    // `Paths::home_dir`, not `dirs::home_dir`: the latter ignores the
    // environment on Windows, so a relocated home silently did not apply there
    // and this function kept reading the real profile's `.claude/skills`.
    if let Some(home) = crate::config::paths::Paths::home_dir() {
        roots.push(SkillRoot {
            path: home.join(".claude/skills"),
            source: SkillSource::new(SkillSourceKind::ClaudeHome, None),
        });
        roots.push(SkillRoot {
            path: home.join(".config/agents/skills"),
            source: SkillSource::new(SkillSourceKind::AgentsHome, None),
        });
    }

    roots.push(SkillRoot {
        path: crate::agents::skills_extension::skills_root(&Paths::config_dir()),
        source: SkillSource::new(SkillSourceKind::Biorouter, None),
    });

    // Skills bundled inside installed `.brxt` extensions. Sorted, so the
    // override order between two extensions that ship the same skill name is
    // stable rather than whatever order the filesystem hands back.
    let extensions_dir = Paths::config_dir().join("extensions");
    if let Ok(entries) = std::fs::read_dir(&extensions_dir) {
        let mut extension_roots: Vec<SkillRoot> = entries
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| {
                let skills_subdir = entry.path().join("skills");
                if !skills_subdir.is_dir() {
                    return None;
                }
                let extension = entry.file_name().to_string_lossy().to_string();
                Some(SkillRoot {
                    path: skills_subdir,
                    source: SkillSource::new(SkillSourceKind::Extension, Some(extension)),
                })
            })
            .collect();
        extension_roots.sort_by(|a, b| a.path.cmp(&b.path));
        roots.extend(extension_roots);
    }

    if let Ok(working_dir) = std::env::current_dir() {
        for relative in [".claude/skills", ".biorouter/skills", ".agents/skills"] {
            roots.push(SkillRoot {
                path: working_dir.join(relative),
                source: SkillSource::new(SkillSourceKind::Project, None),
            });
        }
    }

    without_repeats(roots)
}

/// `roots` without a root whose real folder is already listed: the first one
/// keeps its place and its source. Started from the home folder,
/// `<cwd>/.claude/skills` IS `~/.claude/skills`, and reading it again last
/// labelled every Claude skill "Project" and let it beat Biorouter's own
/// folder for a shared name. A root that does not exist is compared by its
/// path as written.
pub(crate) fn without_repeats(roots: Vec<SkillRoot>) -> Vec<SkillRoot> {
    let mut seen: Vec<PathBuf> = Vec::new();
    roots
        .into_iter()
        .filter(|root| {
            let real = skill_bundles::real_path(&root.path);
            if seen
                .iter()
                .any(|known| skill_bundles::same_path(known, &real))
            {
                return false;
            }
            seen.push(real);
            true
        })
        .collect()
}

/// [`roots`] as a path → provenance lookup, so a caller projecting many skills
/// pays for the root walk (a `read_dir` of the extensions directory and a
/// `current_dir`) once instead of once per skill.
pub fn root_sources() -> HashMap<PathBuf, SkillSource> {
    root_sources_of(&roots())
}

fn root_sources_of(roots: &[SkillRoot]) -> HashMap<PathBuf, SkillSource> {
    roots
        .iter()
        .map(|root| (root.path.clone(), root.source.clone()))
        .collect()
}

/// The provenance of one discovered skill's `source_root`.
///
/// ⚠ **An unknown root reads as [`SkillSourceKind::Biorouter`]**, and that
/// fallback is the reason this is a shared function rather than one copy per
/// caller: [`SkillCatalog::source_of`] has always answered that way, and a
/// second spelling of it would be free to answer differently. In production the
/// fallback is unreachable — every `source_root` a skill carries came from
/// [`roots`] — so it only ever decides what a test fixture over a temporary
/// directory looks like.
pub fn source_in(sources: &HashMap<PathBuf, SkillSource>, source_root: &Path) -> SkillSource {
    sources
        .get(source_root)
        .cloned()
        .unwrap_or_else(|| SkillSource::new(SkillSourceKind::Biorouter, None))
}

/// How one session deviates from the machine-wide answer for a given skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum SessionState {
    /// No per-chat opinion; the machine-wide answer stands.
    Default,
    /// Enabled for this chat even though machine-wide disabled.
    Added,
    /// Disabled for this chat even though machine-wide enabled.
    Removed,
}

/// The composed enablement of one catalog entry, with every input kept
/// separate so the interface can explain *why* a switch is where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillState {
    /// `skills-config.json` (`disabled[]`) says this is on. A bundle child is
    /// off when either its own name or its bundle's name is listed.
    pub machine_enabled: bool,
    /// This conversation's deviation.
    pub session: SessionState,
    /// The deviation was written against the BUNDLE's name, not this skill's.
    /// Lets the interface explain a member's switch instead of leaving it
    /// looking arbitrary.
    pub session_via_bundle: bool,
    /// A shipped **Context** the user switched off in Settings → Contexts. Such
    /// a skill is hidden from the catalog of a chat with no per-chat choice about
    /// it, but stays loadable by exact name; see
    /// `skills_extension::hidden_contexts_in`. A per-chat `add` still turns it on
    /// in that chat (`compose_state`).
    pub hidden_context: bool,
    /// What the model actually sees: the composition of the three above.
    pub effective: bool,
}

/// One skill, as the interface and the model both see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSkill {
    /// Frontmatter `name` — the identifier every enablement surface keys on.
    pub name: String,
    pub description: String,
    /// Root-relative logical path, `/`-separated on every platform
    /// (`superpowers/brainstorming`). What `biorouter skill list` prints.
    pub slug: String,
    #[schema(value_type = String)]
    pub directory: PathBuf,
    #[schema(value_type = String)]
    pub source_root: PathBuf,
    pub source: SkillSource,
    /// The bundle directory this skill sits in, when it is a bundle member.
    pub bundle: Option<String>,
    /// Shipped with Biorouter, so the interface offers no Delete for it.
    pub builtin: bool,
    pub state: SkillState,
    /// This skill is a redirect stub: its `metadata.status` says
    /// `superseded_by:<target>`, and this is the target as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    /// The installed skill or bundle the stub resolves to here. While it is
    /// set, `state` is that replacement's, so the two rows move together, and
    /// every write naming this skill is saved under the replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    /// Choices saved under this old name that now decide `replacement`: what
    /// the interface's one-line "moved" notice reports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<CarriedChoice>,
    /// The bundles switched off machine-wide that keep this skill off
    /// machine-wide, because a skill that moved into it sat in one of them
    /// ([`Redirects::bundles_keeping_off`]). A machine-wide switch cannot turn
    /// it on while they are off, and must say so rather than flip back; a
    /// chat's own choice still can. Reported on the live skill's row only,
    /// not on an old name's row that mirrors it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_off_by: Vec<String>,
    /// `metadata.origin` in the skill's front matter, when it is one of the
    /// four (`skill_credits`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CreditOrigin>,
    /// `metadata.credit`: the credit line, in the BAAM page's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    /// `metadata.curated_by`, when the file states a curator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curated_by: Option<String>,
    /// The item's `PROVENANCE.md`, when it is a regular file: the skill's own
    /// folder, else, for a bundle member, the bundle's. What the interface's
    /// "Show provenance" opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub credits_file: Option<PathBuf>,
    /// Where this skill came from in BAAM and where its updates stand, when
    /// its own folder carries a BAAM receipt (a single skill, or a component
    /// installed on its own). A bundle member's summary is on its bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baam: Option<BaamSummary>,
    /// The exact text a switch for this skill saves, in `add`, `remove` and
    /// `disabled[]`. The bare name, except a member named after its bundle
    /// folder, which saves `<bundle>/<name>` (`skill_bundles`).
    #[serde(default)]
    pub choice: String,
    /// The command that loads this skill in a chat: `/name`, or
    /// `/<bundle>:<name>` when a command or workflow holds the name. Null when
    /// the name cannot be typed.
    #[serde(default)]
    pub slash: Option<String>,
    /// What Remove would delete.
    #[serde(default)]
    pub removal: Removal,
}

/// What Remove would delete for one catalog row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum Removal {
    /// The folder and everything in it.
    #[default]
    Folder,
    /// The link in the skills folder only; the folder it points to stays.
    Link,
    /// Nothing: no Remove is offered (a shipped skill, an extension's, a
    /// bundle member, a links bundle, a plugin checkout).
    None,
}

/// A bundle's switch, worked out from its members (old-name stubs do not
/// count).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum SwitchState {
    #[default]
    On,
    Off,
    Some,
}

/// A directory of skills installed and removed as one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogBundle {
    /// The bundle directory name. This is the identifier `skills-config.json`
    /// lists to disable the whole bundle.
    pub name: String,
    /// The package's own display name when a manifest supplied one, else the
    /// directory name.
    pub display_name: String,
    #[schema(value_type = String)]
    pub directory: PathBuf,
    #[schema(value_type = String)]
    pub source_root: PathBuf,
    pub source: SkillSource,
    /// Member skill names, sorted.
    pub skills: Vec<String>,
    /// The importer's record, when this bundle was installed as a package.
    pub package: Option<PackageSummary>,
    /// Shipped with Biorouter, so the interface offers no Delete for it.
    ///
    /// ⚠ **The bundle needs its own answer**, because `CatalogSkill.builtin`
    /// gates the Delete on a *skill* row and a bundle row is a different
    /// control over a different directory.
    ///
    /// ⚠ **This is defence in depth, not the live fix, and saying otherwise
    /// invites someone to delete the real one.** Today the only shipped bundle
    /// is a Context, and `pickerBundles` strips Contexts before `SkillsView`
    /// renders a row at all, so this flag cannot fire on it. What actually
    /// closed the "delete succeeds, toast confirms, next startup rewrites it"
    /// regression on every surface is `skill_package::refuse_shipped`, which
    /// `biorouter skill remove` bypassed entirely while the interface gate held.
    /// This field earns its place for the case the filter does not cover: a
    /// bundle that is seeded but not a Context, should one ever ship.
    pub builtin: bool,
    pub state: SkillState,
    /// The bundles switched off machine-wide that keep this whole bundle off
    /// machine-wide, because a skill that moved into it sat in one of them:
    /// `CatalogSkill::kept_off_by`, for a bundle that replaced a skill.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_off_by: Vec<String>,
    /// The origin its members' front matter agrees on ([`agreed_credit`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<CreditOrigin>,
    /// The credit line its members' front matter agrees on. Absent when they
    /// differ, as in a bundle with components written for Biorouter: the
    /// interface then uses the BAAM catalog's line for the bundle's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    /// The curator line its members agree on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curated_by: Option<String>,
    /// The bundle folder's `PROVENANCE.md`, when it is a regular file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub credits_file: Option<PathBuf>,
    /// Where this bundle came from in BAAM and where its updates stand, when
    /// its folder carries a BAAM receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baam: Option<BaamSummary>,
    /// The exact text a switch for the whole bundle saves: the bare id, or
    /// `<id>/` for a links bundle, whose members keep their bare names.
    #[serde(default)]
    pub choice: String,
    /// The plugin manifest's description, else the description of the member
    /// named after the bundle or of the package's entry point. Safe for a
    /// model.
    #[serde(default)]
    pub description: Option<String>,
    /// The first sentence of the bundle folder's `README.md`, read only when
    /// there is no description. For the person's screen only: no model path
    /// reads it.
    #[serde(default)]
    pub summary: Option<String>,
    /// On when every member is on, off when none is.
    #[serde(default)]
    pub switch_state: SwitchState,
    /// What Remove would delete.
    #[serde(default)]
    pub removal: Removal,
}

/// The part of an installed package's record the interface needs. The full
/// record lives beside the skills as `biorouter-package.json`; see
/// `crate::agents::skill_package`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PackageSummary {
    pub id: String,
    pub display_name: String,
    pub version: Option<String>,
    pub source_url: Option<String>,
    pub source_ref: Option<String>,
    pub resolved_commit: Option<String>,
    pub installer: Option<String>,
    pub installed_at: Option<String>,
    /// The router/entry-point skill a manifest declared, by frontmatter name.
    pub entry_point: Option<String>,
    /// Optional named groups, e.g. `core` / `on-demand`.
    #[serde(default)]
    #[schema(value_type = Object, additional_properties)]
    pub groups: BTreeMap<String, Vec<String>>,
}

/// The file an installed package writes at its bundle root. Read here rather
/// than in the importer so that a bundle a *previous* Biorouter version
/// installed, or a user assembled by hand, still appears — just without a
/// package record.
pub const PACKAGE_RECORD_FILE: &str = "biorouter-package.json";

#[derive(Deserialize)]
struct PackageComponentDirectory {
    name: String,
    directory: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PackageComponentDiscovery {
    Legacy,
    Invalid,
    Valid(Vec<PackageComponentSkillFile>),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PackageComponentSkillFile {
    pub name: String,
    pub path: PathBuf,
}

/// Exact component entry points declared by a package record.  This is the
/// bounded alternative to recursively searching an imported repository.
pub(crate) fn package_component_skill_files(bundle_dir: &Path) -> PackageComponentDiscovery {
    let record_path = bundle_dir.join(PACKAGE_RECORD_FILE);
    match std::fs::symlink_metadata(&record_path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return PackageComponentDiscovery::Legacy;
        }
        Err(_) => return PackageComponentDiscovery::Invalid,
    }
    let Ok(raw) = std::fs::read_to_string(&record_path) else {
        return PackageComponentDiscovery::Invalid;
    };
    let Ok(record) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return PackageComponentDiscovery::Invalid;
    };
    let Some(record) = record.as_object() else {
        return PackageComponentDiscovery::Invalid;
    };
    let Some(raw_components) = record.get("components") else {
        return PackageComponentDiscovery::Legacy;
    };
    let Ok(components) =
        serde_json::from_value::<Vec<PackageComponentDirectory>>(raw_components.clone())
    else {
        return PackageComponentDiscovery::Invalid;
    };
    if components.is_empty() {
        return PackageComponentDiscovery::Invalid;
    }

    let Ok(canonical_bundle) = std::fs::canonicalize(bundle_dir) else {
        return PackageComponentDiscovery::Invalid;
    };
    let mut skill_files = Vec::with_capacity(components.len());
    let mut names = HashSet::new();
    let mut directories = HashSet::new();
    for component in components {
        if component.name.is_empty()
            || !names.insert(component.name.clone())
            || component.directory.contains('\\')
            || !directories.insert(component.directory.clone())
        {
            return PackageComponentDiscovery::Invalid;
        }
        let relative = Path::new(&component.directory);
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return PackageComponentDiscovery::Invalid;
        }
        let skill_file = bundle_dir.join(relative).join("SKILL.md");
        let Ok(canonical_skill) = std::fs::canonicalize(&skill_file) else {
            return PackageComponentDiscovery::Invalid;
        };
        if !canonical_skill.starts_with(&canonical_bundle) || !canonical_skill.is_file() {
            return PackageComponentDiscovery::Invalid;
        }
        skill_files.push(PackageComponentSkillFile {
            name: component.name,
            path: skill_file,
        });
    }
    PackageComponentDiscovery::Valid(skill_files)
}

/// A complete answer to "what skills does this machine have, and which are on".
#[derive(Debug, Clone)]
pub struct SkillCatalog {
    /// Bumped on every rescan. The interface uses it to notice it is holding a
    /// stale answer without diffing the whole catalog.
    pub generation: u64,
    pub roots: Vec<SkillRoot>,
    /// Discovery keyed by frontmatter name, exactly as the extension loads it.
    /// `Arc` so a `SkillsClient` can hold the map across an await without
    /// pinning the whole snapshot or copying every skill body.
    skills: Arc<HashMap<String, Skill>>,
    /// Physical source root plus bundle directory name → provenance and members.
    bundles: BTreeMap<(PathBuf, String), BundleRecord>,
    /// Source per root path, for attributing a skill to where it came from.
    root_sources: HashMap<PathBuf, SkillSource>,
    /// Each skill's own folder's `PROVENANCE.md`, by frontmatter name, looked
    /// up once per scan.
    credits_files: HashMap<String, PathBuf>,
    /// (path, mtime) pairs whose change means this snapshot is stale.
    watched: Vec<(PathBuf, Option<SystemTime>)>,
    /// The BAAM summary of each receipt-bearing folder in Biorouter's own
    /// root, by folder path, read once per scan.
    baam: HashMap<PathBuf, BaamSummary>,
}

#[derive(Debug, Clone)]
struct BundleRecord {
    directory: PathBuf,
    source_root: PathBuf,
    /// The member named after the bundle (or the package's entry point)
    /// first, then A to Z.
    members: Vec<String>,
    package: Option<PackageSummary>,
    /// The bundle folder's `PROVENANCE.md`, looked up once per scan.
    credits_file: Option<PathBuf>,
    kind: BundleKind,
    manifest: Option<BundleManifest>,
    choice: String,
    description: Option<String>,
    summary: Option<String>,
}

/// How a bundle was found (`docs/extensions/skill-catalog.md`, "Bundles").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BundleKind {
    /// An installed package: its record names the members.
    Package,
    /// A plugin folder: a manifest and `skills/<x>/SKILL.md`.
    Plugin,
    /// A folder of skill folders.
    Folder,
    /// Links in a skills root into one folder.
    Links,
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// The file every item folder of the BAAM skills repository carries from
/// format 2 on: the item's human-readable provenance and credits record.
pub const CREDITS_RECORD_FILE: &str = "PROVENANCE.md";

/// `<folder>/PROVENANCE.md` when it is a regular file. A symbolic link is not
/// one: the side panel refuses to preview a link, so offering it would offer
/// an action that fails.
fn credits_record_in(folder: &Path) -> Option<PathBuf> {
    let path = folder.join(CREDITS_RECORD_FILE);
    std::fs::symlink_metadata(&path)
        .ok()
        .filter(|meta| meta.file_type().is_file())
        .map(|_| path)
}

/// The credit a bundle's members agree on: every member that states a credit
/// states the same origin, line and curator, and at least one states one.
/// `None` when they differ or none states one, so a bundle never shows one
/// component's credit as the whole bundle's.
fn agreed_credit<'a>(members: impl Iterator<Item = &'a Skill>) -> Option<SkillCredit> {
    let mut agreed: Option<SkillCredit> = None;
    for member in members {
        let Some(credit) = member.metadata.credit.as_ref() else {
            continue;
        };
        match &agreed {
            None => agreed = Some(credit.clone()),
            Some(seen) if seen == credit => {}
            Some(_) => return None,
        }
    }
    agreed
}

/// Bundles are derived from the discovery result rather than from a
/// second directory walk, so a bundle can never contain a member the
/// extension would not load (unparseable frontmatter, a shadowed name).
fn bundles_of(skills: &HashMap<String, Skill>) -> BTreeMap<(PathBuf, String), BundleRecord> {
    let mut bundles: BTreeMap<(PathBuf, String), BundleRecord> = BTreeMap::new();
    for skill in skills.values() {
        let Some(bundle_name) = skill.bundle_name.clone() else {
            continue;
        };
        let links = skill.links_bundle_dir.is_some();
        let directory = skill
            .links_bundle_dir
            .clone()
            .unwrap_or_else(|| skill.source_root.join(&bundle_name));
        let key = (skill.source_root.clone(), bundle_name);
        let entry = bundles.entry(key).or_insert_with(|| {
            // A links folder is the person's own: nothing in it is read
            // but the evidence and the manifest.
            let package = if links {
                None
            } else {
                read_package_record(&directory)
            };
            let kind = if links {
                BundleKind::Links
            } else if package.is_some() {
                BundleKind::Package
            } else if is_plugin_folder(&directory) {
                BundleKind::Plugin
            } else {
                BundleKind::Folder
            };
            let manifest = matches!(kind, BundleKind::Links | BundleKind::Plugin)
                .then(|| skill_bundles::read_bundle_manifest(&directory))
                .flatten();
            BundleRecord {
                package,
                credits_file: if links {
                    None
                } else {
                    credits_record_in(&directory)
                },
                directory,
                source_root: skill.source_root.clone(),
                members: Vec::new(),
                kind,
                manifest,
                choice: skill.bundle_choice().unwrap_or_default(),
                description: None,
                summary: None,
            }
        });
        entry.members.push(skill.metadata.name.clone());
    }
    for ((_, id), record) in bundles.iter_mut() {
        record.members.sort();
        record.members.dedup();
        let lead = if record.members.contains(id) {
            Some(id.clone())
        } else {
            record
                .package
                .as_ref()
                .and_then(|package| package.entry_point.clone())
                .filter(|entry| record.members.contains(entry))
        };
        if let Some(lead) = &lead {
            record.members.retain(|member| member != lead);
            record.members.insert(0, lead.clone());
        }
        record.description = record
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.description.clone())
            .or_else(|| {
                let lead = skills.get(lead.as_ref()?)?;
                (!lead.metadata.description.trim().is_empty())
                    .then(|| lead.metadata.description.clone())
            });
        // For the person only, and only when nothing else describes it.
        if record.description.is_none() && record.kind != BundleKind::Links {
            record.summary = skill_bundles::readme_sentence(&record.directory);
        }
    }
    bundles
}

/// Every path whose change makes a snapshot stale, with when it last changed.
fn watched_by(
    roots: &[SkillRoot],
    existing: &[PathBuf],
    skills: &HashMap<String, Skill>,
    bundles: &BTreeMap<(PathBuf, String), BundleRecord>,
) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut watched: Vec<PathBuf> = roots.iter().map(|root| root.path.clone()).collect();
    watched.extend(bundles.values().map(|record| record.directory.clone()));
    watched.extend(
        bundles
            .values()
            .map(|record| record.directory.join(PACKAGE_RECORD_FILE)),
    );
    for root in existing {
        if let Ok(entries) = std::fs::read_dir(root) {
            watched.extend(entries.flatten().filter_map(|entry| {
                let record = entry.path().join(PACKAGE_RECORD_FILE);
                std::fs::symlink_metadata(&record).ok().map(|_| record)
            }));
        }
    }
    watched.extend(
        skills
            .values()
            .filter_map(|skill| skill.directory.parent().map(Path::to_path_buf)),
    );
    // Each item's `PROVENANCE.md`, watched by its own path as the package
    // records are. A record dropped by hand into a skill's own folder bumps
    // that folder's mtime, which nothing above watches (only its parent), so
    // the catalog went on offering no "Show provenance" until something
    // else changed. A path that appears or disappears is a change at any
    // mtime granularity.
    watched.extend(
        skills
            .values()
            .map(|skill| skill.directory.join(CREDITS_RECORD_FILE)),
    );
    watched.extend(
        bundles
            .values()
            .map(|record| record.directory.join(CREDITS_RECORD_FILE)),
    );
    // A links folder and its evidence, present or not, for every link: adding
    // or removing a manifest or a namesake regroups at once.
    for skill in skills.values() {
        if let Some(parent) = skill_bundles::link_parent(&skill.directory) {
            watched.extend(skill_bundles::evidence_paths(&parent));
        }
    }
    for record in bundles.values() {
        match record.kind {
            BundleKind::Links => watched.extend(skill_bundles::evidence_paths(&record.directory)),
            BundleKind::Plugin => watched.extend(
                skill_bundles::PLUGIN_MANIFESTS
                    .iter()
                    .map(|relative| record.directory.join(relative)),
            ),
            BundleKind::Package | BundleKind::Folder => {}
        }
    }
    watched.sort();
    watched.dedup();
    watched
        .into_iter()
        .map(|path| {
            let mtime = std::fs::metadata(&path)
                .ok()
                .and_then(|m| m.modified().ok());
            (path, mtime)
        })
        .collect()
}

impl SkillCatalog {
    /// Scan the given roots. Public so a test can build a catalog over a
    /// temporary tree without touching the process-global one.
    pub fn scan(roots: Vec<SkillRoot>, generation: u64) -> Self {
        let existing: Vec<PathBuf> = roots
            .iter()
            .filter(|root| root.path.exists())
            .map(|root| root.path.clone())
            .collect();

        let mut skills = skills_extension::SkillsClient::discover_skills_in_directories(&existing);
        skills_extension::add_missing_shipped_skills(&mut skills);

        let root_sources = root_sources_of(&roots);

        let bundles = bundles_of(&skills);
        let watched = watched_by(&roots, &existing, &skills, &bundles);

        let credits_files = skills
            .iter()
            .filter_map(|(name, skill)| {
                credits_record_in(&skill.directory).map(|path| (name.clone(), path))
            })
            .collect();

        let update_env = crate::agents::skill_package::update::UpdateEnv::biorouter();
        let baam = crate::agents::skill_package::update::summaries(&update_env)
            .into_iter()
            .map(|(id, summary)| (update_env.root.join(id), summary))
            .collect();

        Self {
            generation,
            roots,
            skills: Arc::new(skills),
            bundles,
            root_sources,
            credits_files,
            watched,
            baam,
        }
    }

    /// Discovery as the extension consumes it — keyed by frontmatter name.
    pub fn skills(&self) -> Arc<HashMap<String, Skill>> {
        Arc::clone(&self.skills)
    }

    /// Would a fresh scan differ from this snapshot? See the module header for
    /// the two tests and the one-second window the second of them leaves open.
    fn is_stale(&self, current_roots: &[SkillRoot]) -> bool {
        if current_roots != self.roots.as_slice() {
            return true;
        }
        self.watched.iter().any(|(path, seen)| {
            let now = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
            now != *seen
        })
    }

    fn source_of(&self, source_root: &Path) -> SkillSource {
        source_in(&self.root_sources, source_root)
    }

    /// The catalog as one conversation sees it.
    ///
    /// `over` is that conversation's persisted override
    /// (`workspace_skills/v1`); pass [`SessionSkillOverride::default`] for the
    /// machine-wide view.
    pub fn view(&self, over: &SessionSkillOverride) -> CatalogView {
        let composition = Composition::new(
            &self.skills,
            &skills_extension::disabled_skill_names(),
            skills_extension::hidden_context_names(),
            over,
        );
        // Read once per view: the person's workflow commands, which hold a
        // name before a skill does.
        let workflows: HashSet<String> = crate::slash_commands::list_commands()
            .into_iter()
            .map(|mapping| mapping.command.trim_start_matches('/').to_lowercase())
            .collect();
        let taken = |word: &str| {
            word.eq_ignore_ascii_case("crew")
                || crate::slash_commands::is_reserved_workflow_command(word)
                || workflows.contains(&word.to_lowercase())
        };

        let mut skills: Vec<CatalogSkill> = self
            .skills
            .values()
            .map(|skill| self.skill_row(skill, &composition, &taken))
            .collect();
        skills.sort_by(|a, b| a.name.cmp(&b.name));

        let bundles: Vec<CatalogBundle> = self
            .bundles
            .iter()
            .map(|((_, name), record)| self.bundle_row(name, record, &composition))
            .collect();

        CatalogView {
            generation: self.generation,
            roots: self.roots.clone(),
            skills,
            bundles,
        }
    }

    /// One skill as a view lists it. `taken` says which `/` words already mean something else.
    fn skill_row(
        &self,
        skill: &Skill,
        composition: &Composition,
        taken: &dyn Fn(&str) -> bool,
    ) -> CatalogSkill {
        let name = &skill.metadata.name;
        let state = composition.state(name, skill.bundle_name.as_deref());
        let credit = skill.metadata.credit.clone().unwrap_or_default();
        // The skill's own record, else its bundle's: a bundle's
        // components share the one PROVENANCE.md at the bundle root.
        let credits_file = self.credits_files.get(name).cloned().or_else(|| {
            let bundle = skill.bundle_name.as_ref()?;
            self.bundles
                .get(&(skill.source_root.clone(), bundle.clone()))?
                .credits_file
                .clone()
        });
        let source = self.source_of(&skill.source_root);
        let builtin = skills_extension::is_builtin_skill_name(name);
        let removal =
            if builtin || shipped_by_extension(&source).is_some() || skill.bundle_name.is_some() {
                Removal::None
            } else if is_link(&skill.directory) {
                Removal::Link
            } else {
                Removal::Folder
            };
        CatalogSkill {
            name: name.clone(),
            description: skill.metadata.description.clone(),
            slug: slug_of(&skill.directory, &skill.source_root),
            directory: skill.directory.clone(),
            source_root: skill.source_root.clone(),
            source,
            bundle: skill.bundle_name.clone(),
            builtin,
            choice: skill.choice(),
            slash: skill_bundles::slash_for(name, skill.bundle_name.as_deref(), taken),
            removal,
            state,
            superseded_by: skill.metadata.superseded_by.clone(),
            replacement: composition
                .redirects()
                .replacement_of(name)
                .map(|replacement| replacement.name.clone()),
            carried: composition.carried(name),
            kept_off_by: composition.kept_off_by(name),
            origin: credit.origin,
            credit: credit.credit,
            curated_by: credit.curated_by,
            credits_file,
            baam: self.baam.get(&skill.directory).cloned(),
        }
    }

    /// One bundle as a view lists it.
    fn bundle_row(
        &self,
        name: &str,
        record: &BundleRecord,
        composition: &Composition,
    ) -> CatalogBundle {
        let state = composition.bundle_state(&record.choice);
        let live: Vec<bool> = record
            .members
            .iter()
            .filter_map(|member| self.skills.get(member))
            .filter(|member| {
                member.source_root == record.source_root
                    && member.bundle_name.as_deref() == Some(name)
                    && !member.is_stub()
            })
            .map(|member| {
                composition
                    .state(&member.metadata.name, Some(name))
                    .effective
            })
            .collect();
        let switch_state = match (live.iter().all(|on| *on), live.iter().any(|on| *on)) {
            (true, _) => SwitchState::On,
            (false, false) => SwitchState::Off,
            (false, true) => SwitchState::Some,
        };
        let source = self.source_of(&record.source_root);
        let builtin = name == skills_extension::KNOWLEDGE_BUNDLE;
        let removal = if builtin
            || shipped_by_extension(&source).is_some()
            || record.kind == BundleKind::Links
            || (record.kind == BundleKind::Plugin && source.kind != SkillSourceKind::Biorouter)
        {
            Removal::None
        } else if is_link(&record.directory) {
            Removal::Link
        } else {
            Removal::Folder
        };
        let credit = agreed_credit(
            record
                .members
                .iter()
                .filter_map(|member| self.skills.get(member))
                .filter(|member| {
                    member.source_root == record.source_root
                        && member.bundle_name.as_deref() == Some(name)
                }),
        )
        .unwrap_or_default();
        CatalogBundle {
            name: name.to_string(),
            display_name: record
                .package
                .as_ref()
                .map(|p| p.display_name.clone())
                .or_else(|| record.manifest.as_ref()?.display_name.clone())
                .unwrap_or_else(|| name.to_string()),
            directory: record.directory.clone(),
            source_root: record.source_root.clone(),
            source,
            choice: record.choice.clone(),
            description: record.description.clone(),
            summary: record.summary.clone(),
            switch_state,
            removal,
            skills: record.members.clone(),
            package: record.package.clone(),
            // ⚠ `== KNOWLEDGE_BUNDLE`, not `is_shipped_entry_name`.
            // That predicate also answers yes for the nine shipped
            // SKILL names, and this is a bundle: a user package whose
            // directory happens to be called `knowledge-lint` would
            // read as built-in, lose its Delete control, and be refused
            // by `refuse_shipped` — the same false-positive class the
            // predicate's own test rules out one level down.
            builtin,
            state,
            kept_off_by: composition.kept_off_by(name),
            origin: credit.origin,
            credit: credit.credit,
            curated_by: credit.curated_by,
            credits_file: record.credits_file.clone(),
            baam: self.baam.get(&record.directory).cloned(),
        }
    }

    /// The names a write's `add` and `remove` lists are saved under: an old
    /// name becomes its installed replacement, with one notice per old name
    /// (J-P06), and a name both lists reach is settled as a read would settle
    /// it ([`Redirects::choices_for_write`]). Returns `(add, remove, notices)`.
    ///
    /// ⚠ The only write mapping the catalog offers. Mapping the two lists one
    /// at a time is the bug this replaced: `{add: [old-a], remove: [old-b]}`
    /// saved the replacement on, because `SessionSkillOverride::merge` keeps a
    /// name in both lists in `add`.
    pub fn choices_for_write(
        &self,
        add: &[String],
        remove: &[String],
    ) -> (Vec<String>, Vec<String>, Vec<String>) {
        Redirects::from_skills(&self.skills).choices_for_write(add, remove)
    }

    /// The saved spelling of every skill and bundle in this snapshot.
    pub fn choice_index(&self) -> ChoiceIndex {
        ChoiceIndex::new(&self.skills)
    }

    /// The per-chat write for a request whose `add` and `remove` hold
    /// choices, as `POST /skills/session` sends them: an old name is first
    /// saved under its replacement (J-P06), then a bundle switch clears its
    /// members' own entries ([`ChoiceIndex::session_write`]). A name nothing
    /// installed answers to is saved as it came, as it always was. Returns the
    /// write and one notice per old name.
    pub fn session_switches(
        &self,
        add: &[String],
        remove: &[String],
    ) -> (SessionWrite, Vec<String>) {
        let (add, remove, notices) = self.choices_for_write(add, remove);
        let index = self.choice_index();
        Self::switches_with(
            &index,
            &add,
            &remove,
            |text| index.resolve_choice(text),
            notices,
        )
    }

    /// [`Self::session_switches`] for names a model typed (`setSkillEnabled`,
    /// `workspace_set_tools`): a skill's own name first, then a bundle.
    pub fn typed_session_switches(
        &self,
        add: &[String],
        remove: &[String],
    ) -> (SessionWrite, Vec<String>) {
        let (add, remove, notices) = self.choices_for_write(add, remove);
        let index = self.choice_index();
        Self::switches_with(
            &index,
            &add,
            &remove,
            |text| index.resolve_typed(text),
            notices,
        )
    }

    fn switches_with(
        index: &ChoiceIndex,
        add: &[String],
        remove: &[String],
        resolve: impl Fn(&str) -> Option<SwitchTarget>,
        notices: Vec<String>,
    ) -> (SessionWrite, Vec<String>) {
        let mut switches = Vec::new();
        let mut unknown = Vec::new();
        for (list, on) in [(add, true), (remove, false)] {
            for entry in list {
                match resolve(entry) {
                    Some(target) => switches.push((target, on)),
                    None => unknown.push((entry.clone(), on)),
                }
            }
        }
        let mut write = index.session_write(&switches);
        for (entry, on) in unknown {
            if on {
                write.add.push(entry);
            } else {
                write.remove.push(entry);
            }
        }
        (write, notices)
    }

    /// A bundle's description as the catalog gives it (never a README's).
    pub fn bundle_description(&self, source_root: &Path, id: &str) -> Option<String> {
        self.bundles
            .get(&(source_root.to_path_buf(), id.to_string()))?
            .description
            .clone()
    }

    /// The links bundle that the folder `id` in `root` is one link of. Such a
    /// link is never removed on its own: it would look like removing the
    /// bundle and leave the rest.
    ///
    /// The path is compared the way the file system resolves it (case folded
    /// on macOS and Windows), because that is how the removal will find the
    /// folder: `Pen-Mail` must not slip past a check that only knows
    /// `pen-mail`.
    pub fn links_bundle_holding(&self, root: &Path, id: &str) -> Option<String> {
        let target = root.join(id);
        self.skills.values().find_map(|skill| {
            skill.links_bundle_dir.as_ref()?;
            let here = skill_bundles::same_path(&skill.source_root, root)
                && skill_bundles::same_path(&skill.directory, &target);
            here.then(|| skill.bundle_name.clone()).flatten()
        })
    }

    /// The installed extension whose skills folder `root` is, as this
    /// catalog records its roots, or `None`. Every row under such a root has
    /// `removal: none`, and every door refuses to remove a folder there
    /// ([`extension_skill_refusal`]): both ask [`shipped_by_extension`] of the
    /// same record, so the screen and the door cannot disagree.
    pub fn extension_holding(&self, root: &Path) -> Option<String> {
        shipped_by_extension(&self.source_of(root))
    }
}

/// The extension a skills root with this provenance came with, or `None`
/// for any other root. The one test behind a row's `removal: none` for an
/// extension's skill or bundle and the door's refusal
/// ([`SkillCatalog::extension_holding`]).
fn shipped_by_extension(source: &SkillSource) -> Option<String> {
    (source.kind == SkillSourceKind::Extension).then(|| source.label.clone())
}

/// The inputs of [`compose_state`] for one view of a set of skills, with every
/// saved choice under a superseded name carried to its replacement
/// (`skill_redirects`).
///
/// ⚠ **The only way to ask "is this skill on?"**: the catalog view, the
/// model's list and the load test all compose through [`Composition::state`].
/// Calling [`compose_state`] directly with the raw inputs skips the carry, and
/// a chat that switched an old name off would see its replacement on.
pub struct Composition {
    redirects: Redirects,
    expanded: Expanded,
    hidden_contexts: HashSet<String>,
    /// `skills-config.json`'s `disabled[]` in the catalog's spelling, before
    /// any carry.
    machine_disabled: HashSet<String>,
    /// Each skill's and bundle's saved spelling ([`ChoiceIndex`]).
    choices: ChoiceIndex,
}

impl Composition {
    /// Every saved entry is read in the catalog's spelling first
    /// ([`ChoiceIndex::canonical`]): `<id>/` and `<id>/<member>` are accepted
    /// for any kind of bundle, and an entry nothing answers to is kept as it
    /// is.
    pub fn new(
        skills: &HashMap<String, Skill>,
        machine_disabled: &HashSet<String>,
        hidden_contexts: HashSet<String>,
        over: &SessionSkillOverride,
    ) -> Self {
        let redirects = Redirects::from_skills(skills);
        let choices = ChoiceIndex::new(skills);
        let machine_disabled: HashSet<String> = machine_disabled
            .iter()
            .map(|entry| choices.canonical(entry))
            .collect();
        let over = SessionSkillOverride {
            add: over
                .add
                .iter()
                .map(|entry| choices.canonical(entry))
                .collect(),
            remove: over
                .remove
                .iter()
                .map(|entry| choices.canonical(entry))
                .collect(),
        };
        Self {
            expanded: redirects.expand(&over, &machine_disabled),
            hidden_contexts,
            machine_disabled,
            redirects,
            choices,
        }
    }

    /// The composed state of a whole bundle's own switch, by its choice.
    pub fn bundle_state(&self, choice: &str) -> SkillState {
        compose_state(
            choice,
            None,
            &self.expanded.disabled,
            &self.hidden_contexts,
            &self.expanded.over,
        )
    }

    pub fn redirects(&self) -> &Redirects {
        &self.redirects
    }

    /// Each skill's and bundle's saved spelling, for reading a name.
    pub fn choices(&self) -> &ChoiceIndex {
        &self.choices
    }

    /// The composed state of the skill `name` (in `bundle`). A redirect stub
    /// whose replacement is installed reports the replacement's state.
    pub fn state(&self, name: &str, bundle: Option<&str>) -> SkillState {
        let (name, bundle) = match self.redirects.replacement_of(name) {
            Some(replacement) => (replacement.name.as_str(), replacement.bundle.as_deref()),
            None => (name, bundle),
        };
        let (choice, bundle) = self.choices.choice_of(name, bundle);
        compose_state(
            &choice,
            bundle.as_deref(),
            &self.expanded.disabled,
            &self.hidden_contexts,
            &self.expanded.over,
        )
    }

    /// The saved choices under the old name `from` that decide its
    /// replacement ([`Redirects::expand`]).
    pub fn carried(&self, from: &str) -> Vec<CarriedChoice> {
        self.expanded.carried(from)
    }

    /// The bundles off machine-wide that keep the live skill or bundle `name`
    /// off machine-wide through a skill that moved into it
    /// ([`Redirects::bundles_keeping_off`]). Empty for an old name's row: it
    /// mirrors its replacement, whose own row says it.
    pub fn kept_off_by(&self, name: &str) -> Vec<String> {
        if self.redirects.get(name).is_some() {
            return Vec::new();
        }
        self.redirects
            .bundles_keeping_off(name, &self.machine_disabled)
    }
}

/// What every door answers when asked to remove one link of a links bundle.
pub fn links_member_refusal(id: &str, bundle: &str) -> String {
    format!(
        "`{id}` is one of the links of the skill bundle `{bundle}`. Biorouter does not remove one \
         link of a bundle, which would look like removing the bundle. Nothing was removed; to \
         remove the bundle, delete its links in the skills folder yourself. The folder they \
         point to is yours and is never changed."
    )
}

/// A plugin folder: a plugin manifest (`.claude-plugin/plugin.json` or
/// `.codex-plugin/plugin.json`) and neither a `SKILL.md` nor a Biorouter
/// package record at its top, either of which makes it a single skill or a
/// package instead. The one test behind the catalog's plugin bundles and the
/// removal refusal ([`plugin_folder_refusal`]), so the screen's `removal` and
/// what a door does cannot disagree.
pub(crate) fn is_plugin_folder(directory: &Path) -> bool {
    skill_bundles::has_plugin_manifest(directory)
        && !directory.join("SKILL.md").exists()
        && read_package_record(directory).is_none()
}

/// What every door answers when asked to remove a plugin folder outside
/// Biorouter's own skills root: the catalog's `removal: none` for it,
/// enforced. Such a folder is usually someone's checkout, with `.mcp.json`,
/// `.env` and other files a removal would take with it.
pub fn plugin_folder_refusal(id: &str) -> String {
    format!(
        "`{id}` is a plugin folder that Biorouter did not install. It is often a copy of a \
         repository with other files in it, so Biorouter does not delete it. Nothing was \
         removed; to stop using its skills, turn them off, or delete the folder yourself."
    )
}

/// What every door answers when asked to remove a skill or bundle that came
/// with an installed extension: the catalog's `removal: none` for it,
/// enforced. The folder is part of the extension's own install folder.
pub fn extension_skill_refusal(id: &str, extension: &str) -> String {
    format!(
        "`{id}` came with the extension `{extension}`, so Biorouter does not remove it on its \
         own. Nothing was removed; to stop using it, turn it off, or remove the extension \
         instead."
    )
}

/// The serialisable catalog: what `GET /skills/catalog` returns and what the
/// desktop picker renders. There is no second derivation of any of these
/// fields on the interface side — that separation is what #113 removed.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogView {
    pub generation: u64,
    pub roots: Vec<SkillRoot>,
    pub skills: Vec<CatalogSkill>,
    pub bundles: Vec<CatalogBundle>,
}

/// The one composition rule, shared by the model-facing filter and the
/// interface's switches. Callers reach it through [`Composition::state`],
/// which first carries saved choices under superseded names.
///
/// ⚠ **`skills_extension` calls this too** — its
/// `SkillsClient::is_skill_enabled_for_session` is a thin wrapper over
/// `compose_state(..).effective`, and that is not tidiness. Two hand-written
/// copies of a precedence rule is exactly how a switch comes to disagree with
/// what the model sees, which is the class of bug #113 catalogues. There is one
/// copy, and both surfaces read it.
///
/// The order: this chat's own choice first, then the machine-wide answer. A
/// Context switched off in Settings → Contexts is part of the machine-wide
/// answer, so it only decides a chat that has no opinion of its own: a per-chat
/// `add` turns a Settings-off Context on in that chat, and a per-chat `remove`
/// turns a Settings-on one off (owner ruling 2026-11-13: Contexts take per-chat
/// switches in both directions, the precedence skills and extensions already
/// had). `hidden_context` is still reported on its own, so the interface can say
/// where the machine-wide answer came from.
///
/// ⚠ It used to test the hidden Context **before** the session, so a per-chat
/// grant could not put back a Context switched off in Settings. That made the
/// composer's per-chat Context switch a control that moved and changed nothing
/// in one direction. A hidden Context stays loadable by exact name either way
/// (`SkillsClient::handle_load_skill` passes no hidden set), so the old order
/// never kept a Context away from the model; it only kept it out of the list.
pub(crate) fn compose_state(
    name: &str,
    bundle: Option<&str>,
    machine_disabled: &HashSet<String>,
    hidden_contexts: &HashSet<String>,
    over: &SessionSkillOverride,
) -> SkillState {
    let machine_enabled = !machine_disabled.contains(name)
        && !bundle.is_some_and(|bundle| machine_disabled.contains(bundle));
    // ⚠ Two keys, exactly as above. A Context row may name a whole bundle
    // (`skills_extension::context_ids`), and a member carries its own `name:` —
    // so a one-key test would leave the switch moving and the members visible.
    let hidden_context = hidden_contexts.contains(name)
        || bundle.is_some_and(|bundle| hidden_contexts.contains(bundle));

    let (session, via_bundle) = match over.resolve(name, bundle) {
        OverrideMatch::Added { via_bundle } => (SessionState::Added, via_bundle),
        OverrideMatch::Removed { via_bundle } => (SessionState::Removed, via_bundle),
        OverrideMatch::None => (SessionState::Default, false),
    };

    let effective = match session {
        SessionState::Added => true,
        SessionState::Removed => false,
        SessionState::Default => machine_enabled && !hidden_context,
    };

    SkillState {
        machine_enabled,
        session,
        session_via_bundle: via_bundle,
        hidden_context,
        effective,
    }
}

/// A slug is a LOGICAL identifier, not a path, so its separator is `/` on every
/// platform. Same rule, and the same reasoning, as
/// `biorouter-cli`'s `slug_from_relative_path`: a `\` separator prints a slug
/// the user cannot type back.
fn slug_of(directory: &Path, source_root: &Path) -> String {
    directory
        .strip_prefix(source_root)
        .unwrap_or(directory)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn read_package_record(bundle_dir: &Path) -> Option<PackageSummary> {
    let raw = std::fs::read_to_string(bundle_dir.join(PACKAGE_RECORD_FILE)).ok()?;
    serde_json::from_str(&raw).ok()
}

// ---------------------------------------------------------------------------
// The process-global snapshot.
// ---------------------------------------------------------------------------

struct CatalogCell {
    snapshot: Option<Arc<SkillCatalog>>,
    generation: u64,
}

fn cell() -> &'static Mutex<CatalogCell> {
    static CELL: OnceLock<Mutex<CatalogCell>> = OnceLock::new();
    CELL.get_or_init(|| {
        Mutex::new(CatalogCell {
            snapshot: None,
            generation: 0,
        })
    })
}

/// The current catalog, rescanning only if it has gone stale.
///
/// Every `SkillsClient` reads through this, so a refresh reaches every live
/// conversation rather than only the one that asked.
pub fn current() -> Arc<SkillCatalog> {
    let roots = roots();
    let mut guard = cell().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(snapshot) = guard.snapshot.as_ref() {
        if !snapshot.is_stale(&roots) {
            return Arc::clone(snapshot);
        }
    }
    guard.generation += 1;
    let generation = guard.generation;
    let scanned = Arc::new(SkillCatalog::scan(roots, generation));
    guard.snapshot = Some(Arc::clone(&scanned));
    scanned
}

/// Rescan unconditionally and publish the result.
///
/// This is what an install calls. Prefer it over [`invalidate`] when the caller
/// wants the new catalog back — for example to report how many skills a package
/// added.
pub fn refresh() -> Arc<SkillCatalog> {
    let roots = roots();
    let mut guard = cell().lock().unwrap_or_else(|e| e.into_inner());
    guard.generation += 1;
    let generation = guard.generation;
    let scanned = Arc::new(SkillCatalog::scan(roots, generation));
    guard.snapshot = Some(Arc::clone(&scanned));
    scanned
}

/// Drop the cached snapshot so the next [`current`] rescans.
///
/// The entry point for anything that changes skills on disk and does not need
/// the result — notably an extension install, which changes the **root set**
/// (see [`roots`]) as well as its contents.
pub fn invalidate() {
    let mut guard = cell().lock().unwrap_or_else(|e| e.into_inner());
    guard.snapshot = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn write_skill(root: &Path, relative: &str, name: &str, description: &str) {
        let dir = root.join(relative);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\nBody.\n"),
        )
        .unwrap();
    }

    fn root_at(path: &Path, source: SkillSource) -> SkillRoot {
        SkillRoot {
            path: path.to_path_buf(),
            source,
        }
    }

    fn biorouter_root() -> SkillSource {
        SkillSource::new(SkillSourceKind::Biorouter, None)
    }

    /// ⚠ **`compose_state`'s bundle arm, tested where it lives.**
    ///
    /// The model-facing list (`SkillsClient::enabled_skill_entries`) reads this
    /// same function, but the load path (`is_skill_enabled_for_session`) passes
    /// an empty hidden set, so a test of that path says nothing about this arm.
    /// An earlier draft tested only that one and claimed both: delete the
    /// `|| bundle.is_some_and(...)` clause below and every `CatalogSkill` row for
    /// a bundle member reports `hiddenContext: false, effective: true`, which is
    /// the answer the INTERFACE renders, with the whole suite green.
    #[test]
    fn a_hidden_context_that_names_a_bundle_hides_the_bundles_members() {
        let none = SessionSkillOverride::default();
        let machine = HashSet::new();
        let hidden = HashSet::from(["knowledge-bases".to_string()]);

        let member = compose_state(
            "knowledge-lint",
            Some("knowledge-bases"),
            &machine,
            &hidden,
            &none,
        );
        assert!(member.hidden_context, "the member escaped its bundle's row");
        assert!(!member.effective);
        // The switch is a Context, not a machine-wide disable: the member is
        // still ENABLED, just not surfaced. Conflating the two is what would
        // make `handle_load_skill` refuse a skill the system prompt asks for.
        assert!(member.machine_enabled);

        // The bundle row itself, which `view()` composes with `bundle: None`.
        let row = compose_state("knowledge-bases", None, &machine, &hidden, &none);
        assert!(row.hidden_context && !row.effective);

        // A member of some other bundle is untouched, and so is a skill that
        // merely carries the same name with no bundle on it.
        assert!(
            !compose_state(
                "brainstorming",
                Some("superpowers"),
                &machine,
                &hidden,
                &none
            )
            .hidden_context
        );
        assert!(!compose_state("knowledge-lint", None, &machine, &hidden, &none).hidden_context);
    }

    /// Owner ruling 2026-11-13: a chat's own choice decides a Context in BOTH
    /// directions, as it does for every other skill. Settings → Contexts is the
    /// machine-wide answer, and it decides only a chat with no opinion.
    ///
    /// ⚠ This test replaced one that pinned the opposite order (a per-chat grant
    /// could not put back a Context switched off in Settings). Under that order
    /// the composer's per-chat switch moved and changed nothing.
    #[test]
    fn settings_off_and_a_per_chat_add_is_effective() {
        let machine = HashSet::new();
        let hidden = HashSet::from(["knowledge-bases".to_string()]);

        // Granted by the bundle's name, which is what the composer's Knowledge
        // row writes, and by a member's own name.
        for grant in ["knowledge-bases", "knowledge-lint"] {
            let granted = SessionSkillOverride {
                add: vec![grant.to_string()],
                ..Default::default()
            };
            let member = compose_state(
                "knowledge-lint",
                Some("knowledge-bases"),
                &machine,
                &hidden,
                &granted,
            );
            assert_eq!(member.session, SessionState::Added, "{grant}");
            assert!(
                member.effective,
                "a per-chat add of {grant} lost to Settings"
            );
            // Still reported, so the interface can say where the machine-wide
            // answer came from.
            assert!(member.hidden_context, "{grant}");
        }

        // The bundle row the composer reads its switch from.
        let granted = SessionSkillOverride {
            add: vec!["knowledge-bases".to_string()],
            ..Default::default()
        };
        let row = compose_state("knowledge-bases", None, &machine, &hidden, &granted);
        assert!(row.effective && row.hidden_context);

        // A plain skill-named Context, switched off in Settings and on here.
        let hidden = HashSet::from(["about-biorouter".to_string()]);
        let granted = SessionSkillOverride {
            add: vec!["about-biorouter".to_string()],
            ..Default::default()
        };
        assert!(compose_state("about-biorouter", None, &machine, &hidden, &granted).effective);

        // No opinion in this chat: Settings decides, and it says off.
        let none = SessionSkillOverride::default();
        assert!(!compose_state("about-biorouter", None, &machine, &hidden, &none).effective);
    }

    #[test]
    fn settings_on_and_a_per_chat_remove_is_not_effective() {
        let machine = HashSet::new();
        let nothing_hidden = HashSet::new();

        let removed = SessionSkillOverride {
            remove: vec!["knowledge-bases".to_string()],
            ..Default::default()
        };
        let member = compose_state(
            "knowledge-lint",
            Some("knowledge-bases"),
            &machine,
            &nothing_hidden,
            &removed,
        );
        assert_eq!(member.session, SessionState::Removed);
        assert!(member.session_via_bundle);
        assert!(!member.effective && !member.hidden_context);
        assert!(
            !compose_state("knowledge-bases", None, &machine, &nothing_hidden, &removed).effective
        );

        let removed = SessionSkillOverride {
            remove: vec!["office-word".to_string()],
            ..Default::default()
        };
        assert!(!compose_state("office-word", None, &machine, &nothing_hidden, &removed).effective);
        // Another chat, with no opinion, keeps the Settings answer.
        let none = SessionSkillOverride::default();
        assert!(compose_state("office-word", None, &machine, &nothing_hidden, &none).effective);
    }

    /// The bundles a temporary root actually contains.
    ///
    /// ⚠ **`add_missing_shipped_skills` injects the shipped skills into every
    /// scan**, and since they became a bundle that injection contributes a
    /// `KNOWLEDGE_BUNDLE` row over a directory the temp root does not have. It
    /// is the right behaviour — the in-memory fallback must place a skill where
    /// the seeder would have — but it means `view.bundles[0]` no longer names
    /// what a test wrote. Index by name, not by position.
    fn authored_bundles(view: &CatalogView) -> Vec<&CatalogBundle> {
        view.bundles
            .iter()
            .filter(|bundle| bundle.name != skills_extension::KNOWLEDGE_BUNDLE)
            .collect()
    }

    #[test]
    fn a_bundle_is_derived_from_discovery_not_from_a_second_walk() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "solo", "solo", "A single skill");
        write_skill(&root, "pack/alpha", "alpha", "First");
        write_skill(&root, "pack/beta", "beta", "Second");
        // Unparseable frontmatter: the extension will not load it, so the
        // bundle must not claim it either.
        let broken = root.join("pack/broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("SKILL.md"), "no frontmatter here").unwrap();

        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);
        let view = catalog.view(&SessionSkillOverride::default());

        let bundles = authored_bundles(&view);
        assert_eq!(bundles.len(), 1);
        assert_eq!(bundles[0].name, "pack");
        assert_eq!(bundles[0].skills, vec!["alpha", "beta"]);
        assert!(view.skills.iter().any(|s| s.name == "solo"));
        assert!(!view.skills.iter().any(|s| s.name == "broken"));
    }

    fn write_credited_skill(root: &Path, relative: &str, name: &str, origin: &str, credit: &str) {
        let dir = root.join(relative);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: d\nmetadata:\n  version: \"1.0.0\"\n  origin: \"{origin}\"\n  credit: \"{credit}\"\n  curated_by: \"Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.\"\n---\n\nBody.\n"
            ),
        )
        .unwrap();
    }

    const MADE: &str = "Made by the Baranzini Lab (Wanjun Gu, UCSF).";
    const FROM: &str =
        "From bioSkills by GPTomics (MIT), packaged for Biorouter by the Baranzini Lab.";

    #[test]
    fn a_skills_front_matter_credit_and_record_reach_its_row() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_credited_skill(&root, "solo", "solo", "in-house", MADE);
        fs::write(
            root.join("solo").join(CREDITS_RECORD_FILE),
            "# Provenance\n",
        )
        .unwrap();
        write_skill(&root, "plain", "plain", "No credit");

        let view = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1)
            .view(&SessionSkillOverride::default());
        let solo = view.skills.iter().find(|s| s.name == "solo").unwrap();
        assert_eq!(solo.origin, Some(CreditOrigin::InHouse));
        assert_eq!(solo.credit.as_deref(), Some(MADE));
        assert_eq!(
            solo.curated_by.as_deref(),
            Some("Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.")
        );
        assert_eq!(
            solo.credits_file.as_deref(),
            Some(root.join("solo").join(CREDITS_RECORD_FILE).as_path())
        );

        let plain = view.skills.iter().find(|s| s.name == "plain").unwrap();
        assert_eq!((plain.origin, plain.credit.as_ref()), (None, None));
        assert_eq!(plain.credits_file, None);
        // Absent fields are not serialized, so an unchanged skill's JSON is unchanged.
        let json = serde_json::to_value(plain).unwrap();
        for key in ["origin", "credit", "curatedBy", "creditsFile"] {
            assert!(json.get(key).is_none(), "{key}");
        }
        assert_eq!(
            serde_json::to_value(solo).unwrap()["origin"],
            serde_json::json!("in-house")
        );
    }

    #[test]
    fn a_bundle_states_the_credit_its_members_agree_on_and_its_own_record() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_credited_skill(&root, "agree/one", "agree-one", "third-party", FROM);
        write_credited_skill(&root, "agree/two", "agree-two", "third-party", FROM);
        write_skill(&root, "agree/three", "agree-three", "Says nothing");
        fs::write(
            root.join("agree").join(CREDITS_RECORD_FILE),
            "# Provenance\n",
        )
        .unwrap();
        write_credited_skill(&root, "mixed/copied", "mixed-copied", "third-party", FROM);
        write_credited_skill(&root, "mixed/ours", "mixed-ours", "in-house", MADE);

        let view = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1)
            .view(&SessionSkillOverride::default());
        let bundle = |name: &str| view.bundles.iter().find(|b| b.name == name).unwrap();

        let agree = bundle("agree");
        assert_eq!(agree.origin, Some(CreditOrigin::ThirdParty));
        assert_eq!(agree.credit.as_deref(), Some(FROM));
        let record = root.join("agree").join(CREDITS_RECORD_FILE);
        assert_eq!(agree.credits_file.as_deref(), Some(record.as_path()));
        // A member with no record of its own points at its bundle's.
        let member = view
            .skills
            .iter()
            .find(|s| s.name == "agree-three")
            .unwrap();
        assert_eq!(member.credits_file.as_deref(), Some(record.as_path()));
        assert_eq!(member.credit, None, "the member's own file states nothing");

        // Components that differ: the bundle states no credit of its own.
        let mixed = bundle("mixed");
        assert_eq!((mixed.origin, mixed.credit.as_ref()), (None, None));
        assert_eq!(mixed.credits_file, None);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_record_is_not_offered() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "linked", "linked", "A skill");
        let elsewhere = temp.path().join("elsewhere.md");
        fs::write(&elsewhere, "# Provenance\n").unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("linked").join(CREDITS_RECORD_FILE))
            .unwrap();
        let view = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1)
            .view(&SessionSkillOverride::default());
        let linked = view.skills.iter().find(|s| s.name == "linked").unwrap();
        assert_eq!(linked.credits_file, None);
    }

    /// #575's live check: a `PROVENANCE.md` dropped by hand into an installed
    /// skill's own folder lit up "Show provenance" only after something else
    /// changed the skills root. Writing a file into `<root>/<skill>/` bumps that
    /// folder's mtime and no watched one, so the snapshot never went stale. No
    /// sleep: the record's path appearing is the change, at any mtime
    /// granularity.
    #[test]
    fn a_record_added_to_a_skills_own_folder_makes_the_snapshot_stale() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "solo", "solo", "A skill");
        write_skill(&root, "pack/member", "member", "A bundled skill");
        let roots = vec![root_at(&root, biorouter_root())];
        let credits_file_of = |catalog: &SkillCatalog, name: &str| {
            catalog
                .view(&SessionSkillOverride::default())
                .skills
                .into_iter()
                .find(|s| s.name == name)
                .unwrap()
                .credits_file
        };

        for (relative, name) in [("solo", "solo"), ("pack/member", "member")] {
            let catalog = SkillCatalog::scan(roots.clone(), 1);
            assert_eq!(credits_file_of(&catalog, name), None, "{name}");
            assert!(!catalog.is_stale(&roots), "{name}");

            let record = root.join(relative).join(CREDITS_RECORD_FILE);
            fs::write(&record, "# Provenance\n").unwrap();
            assert!(catalog.is_stale(&roots), "{name}: a record was added");

            let rescanned = SkillCatalog::scan(roots.clone(), 2);
            assert_eq!(
                credits_file_of(&rescanned, name).as_deref(),
                Some(record.as_path()),
                "{name}"
            );
            assert!(!rescanned.is_stale(&roots), "{name}");

            fs::remove_file(&record).unwrap();
            assert!(rescanned.is_stale(&roots), "{name}: the record was removed");
        }
    }

    /// The same for a package's own record at the bundle root, which a member
    /// with none of its own points at. The bundle folder's mtime is watched
    /// already; the path itself closes the one-second window on filesystems
    /// that keep mtimes to the second. Unix only: setting a folder's mtime
    /// through `File::open` needs a directory handle Windows does not hand out.
    #[cfg(unix)]
    #[test]
    fn a_record_added_to_a_bundle_folder_makes_the_snapshot_stale() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "pack/member", "member", "A bundled skill");
        let roots = vec![root_at(&root, biorouter_root())];
        let catalog = SkillCatalog::scan(roots.clone(), 1);
        assert!(!catalog.is_stale(&roots));

        let record = root.join("pack").join(CREDITS_RECORD_FILE);
        fs::write(&record, "# Provenance\n").unwrap();
        // Hold the bundle folder's mtime where the scan saw it, so only the
        // record's own path can report the change.
        let seen = catalog
            .watched
            .iter()
            .find(|(path, _)| path == &root.join("pack"))
            .and_then(|(_, mtime)| *mtime)
            .unwrap();
        fs::File::open(root.join("pack"))
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(seen))
            .unwrap();
        assert!(catalog.is_stale(&roots));

        let view = SkillCatalog::scan(roots.clone(), 2).view(&SessionSkillOverride::default());
        let bundle = view.bundles.iter().find(|b| b.name == "pack").unwrap();
        assert_eq!(bundle.credits_file.as_deref(), Some(record.as_path()));
    }

    #[test]
    fn a_slug_is_slash_separated_and_root_relative() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "pack/alpha", "alpha", "First");

        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);
        let view = catalog.view(&SessionSkillOverride::default());
        let alpha = view.skills.iter().find(|s| s.name == "alpha").unwrap();
        assert_eq!(alpha.slug, "pack/alpha");
        assert_eq!(alpha.bundle.as_deref(), Some("pack"));
    }

    /// The defect in #113's root cause 2, stated as a test: a skill that lives
    /// under an installed extension is a first-class catalog entry and says so.
    #[test]
    fn an_extension_bundled_skill_is_attributed_to_its_extension() {
        let temp = TempDir::new().unwrap();
        let user = temp.path().join("skills");
        let extension = temp.path().join("extensions/Paperworks/skills");
        write_skill(&user, "mine", "mine", "User skill");
        write_skill(&extension, "word", "word", "Write a document");

        let catalog = SkillCatalog::scan(
            vec![
                root_at(&user, biorouter_root()),
                root_at(
                    &extension,
                    SkillSource::new(SkillSourceKind::Extension, Some("Paperworks".to_string())),
                ),
            ],
            1,
        );
        let view = catalog.view(&SessionSkillOverride::default());
        let word = view.skills.iter().find(|s| s.name == "word").unwrap();
        assert_eq!(word.source.kind, SkillSourceKind::Extension);
        assert_eq!(word.source.extension.as_deref(), Some("Paperworks"));
        assert_eq!(word.source.label, "Paperworks");
    }

    /// An extension's skill and bundle offer no Remove, and the record the
    /// door's refusal reads (`extension_holding`) names the same extension
    /// for the same root and nothing for the person's own root: one test
    /// behind both, so the screen and the door cannot disagree
    /// (`an_extensions_skill_is_never_removed_by_the_skills_door` in
    /// `skill_package/tests.rs`).
    #[test]
    fn an_extensions_rows_offer_no_removal_and_name_the_extension_for_the_door() {
        let temp = TempDir::new().unwrap();
        let user = temp.path().join("skills");
        let extension = temp.path().join("extensions/Paperworks/skills");
        write_skill(&user, "mine", "mine", "User skill");
        write_skill(&user, "kit/kit-a", "kit-a", "User bundle member");
        write_skill(&extension, "word", "word", "Write a document");
        write_skill(&extension, "sheets/sheets-a", "sheets-a", "Bundle member");

        let catalog = SkillCatalog::scan(
            vec![
                root_at(&user, biorouter_root()),
                root_at(
                    &extension,
                    SkillSource::new(SkillSourceKind::Extension, Some("Paperworks".to_string())),
                ),
            ],
            1,
        );
        let view = catalog.view(&SessionSkillOverride::default());
        let removal_of = |name: &str| view.skills.iter().find(|s| s.name == name).unwrap().removal;
        assert_eq!(removal_of("word"), Removal::None);
        assert_eq!(removal_of("mine"), Removal::Folder);
        let bundle = |name: &str| {
            view.bundles
                .iter()
                .find(|b| b.name == name)
                .unwrap()
                .removal
        };
        assert_eq!(bundle("sheets"), Removal::None);
        assert_eq!(bundle("kit"), Removal::Folder);

        assert_eq!(
            catalog.extension_holding(&extension).as_deref(),
            Some("Paperworks")
        );
        assert_eq!(catalog.extension_holding(&user), None);
        assert_eq!(
            catalog.extension_holding(&temp.path().join("not-a-root")),
            None
        );
    }

    #[test]
    fn a_session_override_composes_over_the_machine_answer() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "alpha", "alpha", "First");
        write_skill(&root, "beta", "beta", "Second");

        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);
        let over = SessionSkillOverride {
            add: vec![],
            remove: vec!["beta".to_string()],
        };
        let view = catalog.view(&over);

        let alpha = view.skills.iter().find(|s| s.name == "alpha").unwrap();
        assert_eq!(alpha.state.session, SessionState::Default);
        assert!(alpha.state.effective);

        let beta = view.skills.iter().find(|s| s.name == "beta").unwrap();
        assert_eq!(beta.state.session, SessionState::Removed);
        assert!(
            beta.state.machine_enabled,
            "machine-wide state is unchanged"
        );
        assert!(!beta.state.effective, "but this chat does not see it");
    }

    #[test]
    fn a_package_record_beside_the_skills_is_read_into_the_bundle() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "hyperframes/hyperframes", "hyperframes", "Router");
        write_skill(&root, "hyperframes/media-use", "media-use", "Media");
        fs::write(
            root.join("hyperframes").join(PACKAGE_RECORD_FILE),
            serde_json::json!({
                "id": "hyperframes",
                "displayName": "HyperFrames",
                "version": "0.8.12",
                "entryPoint": "hyperframes",
            })
            .to_string(),
        )
        .unwrap();

        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);
        let view = catalog.view(&SessionSkillOverride::default());
        let bundle = authored_bundles(&view)[0];
        assert_eq!(bundle.name, "hyperframes");
        assert_eq!(bundle.display_name, "HyperFrames");
        let package = bundle.package.as_ref().expect("package record read");
        assert_eq!(package.version.as_deref(), Some("0.8.12"));
        assert_eq!(package.entry_point.as_deref(), Some("hyperframes"));
        // A member that shares the package's own name is the router, and it
        // keeps that name — no prefix is added as a grouping mechanism (#115).
        assert!(bundle.skills.contains(&"media-use".to_string()));
        assert!(bundle.skills.contains(&"hyperframes".to_string()));
    }

    #[test]
    fn same_named_bundles_keep_physical_ownership_and_metadata_separate() {
        let temp = TempDir::new().unwrap();
        let first_root = temp.path().join("a/skills");
        let second_root = temp.path().join("z/skills");
        write_skill(&first_root, "pack/alpha", "alpha", "First root");
        write_skill(&second_root, "pack/beta", "beta", "Second root");
        for (root, display_name, source_url) in [
            (&first_root, "First Pack", "https://example.invalid/first"),
            (
                &second_root,
                "Second Pack",
                "https://example.invalid/second",
            ),
        ] {
            fs::write(
                root.join("pack").join(PACKAGE_RECORD_FILE),
                serde_json::json!({
                    "id": "pack",
                    "displayName": display_name,
                    "sourceUrl": source_url,
                })
                .to_string(),
            )
            .unwrap();
        }

        let catalog = SkillCatalog::scan(
            vec![
                root_at(&second_root, biorouter_root()),
                root_at(&first_root, biorouter_root()),
            ],
            1,
        );
        let view = catalog.view(&SessionSkillOverride::default());
        let bundles: Vec<_> = authored_bundles(&view)
            .into_iter()
            .filter(|bundle| bundle.name == "pack")
            .collect();

        assert_eq!(bundles.len(), 2);
        assert_eq!(bundles[0].directory, first_root.join("pack"));
        assert_eq!(bundles[0].source_root, first_root);
        assert_eq!(bundles[0].display_name, "First Pack");
        assert_eq!(
            bundles[0].package.as_ref().unwrap().source_url.as_deref(),
            Some("https://example.invalid/first")
        );
        assert_eq!(bundles[1].directory, second_root.join("pack"));
        assert_eq!(bundles[1].source_root, second_root);
        assert_eq!(bundles[1].display_name, "Second Pack");
        assert_eq!(
            bundles[1].package.as_ref().unwrap().source_url.as_deref(),
            Some("https://example.invalid/second")
        );
    }

    #[test]
    fn package_component_paths_cannot_escape_the_package_root() {
        let temp = TempDir::new().unwrap();
        let bundle = temp.path().join("bundle");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&bundle).unwrap();
        write_skill(temp.path(), "outside", "outside", "Must remain outside");
        fs::write(
            bundle.join(PACKAGE_RECORD_FILE),
            serde_json::json!({
                "components": [{"name": "outside", "directory": "../outside"}],
            })
            .to_string(),
        )
        .unwrap();

        assert_eq!(
            package_component_skill_files(&bundle),
            PackageComponentDiscovery::Invalid,
            "an invalid package record must not fall back to broader discovery"
        );
        assert!(outside.join("SKILL.md").is_file());
    }

    #[test]
    fn package_record_presence_distinguishes_legacy_from_invalid() {
        let temp = TempDir::new().unwrap();
        let bundle = temp.path().join("bundle");
        fs::create_dir_all(&bundle).unwrap();
        assert_eq!(
            package_component_skill_files(&bundle),
            PackageComponentDiscovery::Legacy
        );

        fs::write(
            bundle.join(PACKAGE_RECORD_FILE),
            r#"{"id":"legacy-metadata-only"}"#,
        )
        .unwrap();
        assert_eq!(
            package_component_skill_files(&bundle),
            PackageComponentDiscovery::Legacy
        );

        for non_object_record in ["null", "[]", r#""scalar""#, "1", "true"] {
            fs::write(bundle.join(PACKAGE_RECORD_FILE), non_object_record).unwrap();
            assert_eq!(
                package_component_skill_files(&bundle),
                PackageComponentDiscovery::Invalid,
                "a non-object package record must be invalid: {non_object_record}"
            );
        }

        fs::write(
            bundle.join(PACKAGE_RECORD_FILE),
            r#"{"id":"invalid","components":[]}"#,
        )
        .unwrap();
        assert_eq!(
            package_component_skill_files(&bundle),
            PackageComponentDiscovery::Invalid
        );

        fs::write(
            bundle.join(PACKAGE_RECORD_FILE),
            r#"{"id":"invalid","components":null}"#,
        )
        .unwrap();
        assert_eq!(
            package_component_skill_files(&bundle),
            PackageComponentDiscovery::Invalid
        );

        fs::write(bundle.join(PACKAGE_RECORD_FILE), "{not-json").unwrap();
        assert_eq!(
            package_component_skill_files(&bundle),
            PackageComponentDiscovery::Invalid
        );

        #[cfg(unix)]
        {
            fs::remove_file(bundle.join(PACKAGE_RECORD_FILE)).unwrap();
            std::os::unix::fs::symlink(
                bundle.join("missing-record.json"),
                bundle.join(PACKAGE_RECORD_FILE),
            )
            .unwrap();
            assert_eq!(
                package_component_skill_files(&bundle),
                PackageComponentDiscovery::Invalid
            );
        }
    }

    #[test]
    fn changing_only_the_authoritative_package_record_makes_the_catalog_stale() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        let package = root.join("package");
        write_skill(&root, "package/alpha", "alpha", "First");
        write_skill(&root, "package/beta", "beta", "Second");
        let record = package.join(PACKAGE_RECORD_FILE);
        fs::write(
            &record,
            serde_json::json!({"components": [
                {"name": "alpha", "directory": "alpha"}
            ]})
            .to_string(),
        )
        .unwrap();
        let roots = vec![root_at(&root, biorouter_root())];
        let catalog = SkillCatalog::scan(roots.clone(), 1);
        assert!(!catalog.is_stale(&roots));

        fs::write(
            &record,
            serde_json::json!({"components": [
                {"name": "beta", "directory": "beta"}
            ]})
            .to_string(),
        )
        .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&record)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(SystemTime::now() + std::time::Duration::from_secs(2)),
            )
            .unwrap();

        assert!(catalog.is_stale(&roots));
    }

    #[test]
    fn an_invalid_package_record_is_watched_until_it_is_repaired() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        let package = root.join("package");
        write_skill(&root, "package/alpha", "alpha", "First");
        let record = package.join(PACKAGE_RECORD_FILE);
        fs::write(&record, "{not-json").unwrap();
        let roots = vec![root_at(&root, biorouter_root())];
        let catalog = SkillCatalog::scan(roots.clone(), 1);
        assert!(catalog.skills().get("alpha").is_none());
        assert!(!catalog.is_stale(&roots));

        fs::write(
            &record,
            serde_json::json!({"components": [
                {"name": "alpha", "directory": "alpha"}
            ]})
            .to_string(),
        )
        .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&record)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(SystemTime::now() + std::time::Duration::from_secs(2)),
            )
            .unwrap();

        assert!(catalog.is_stale(&roots));
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_package_record_symlink_is_invalid_and_watched_for_repair() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        let package = root.join("package");
        write_skill(&root, "package/alpha", "alpha", "First");
        let target = package.join("repaired-record.json");
        let record = package.join(PACKAGE_RECORD_FILE);
        std::os::unix::fs::symlink(&target, &record).unwrap();
        let roots = vec![root_at(&root, biorouter_root())];
        let catalog = SkillCatalog::scan(roots.clone(), 1);
        assert!(catalog.skills().get("alpha").is_none());
        assert!(!catalog.is_stale(&roots));

        fs::write(
            target,
            serde_json::json!({"components": [
                {"name": "alpha", "directory": "alpha"}
            ]})
            .to_string(),
        )
        .unwrap();

        assert!(catalog.is_stale(&roots));
    }

    /// A bundle with no record is still a bundle. The importer is not a
    /// precondition for the two-level layout that predates it.
    #[test]
    fn a_hand_assembled_bundle_has_no_package_record_and_still_appears() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "pack/alpha", "alpha", "First");

        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);
        let view = catalog.view(&SessionSkillOverride::default());
        assert_eq!(authored_bundles(&view)[0].display_name, "pack");
        assert!(authored_bundles(&view)[0].package.is_none());
    }

    #[test]
    fn a_new_bundle_member_makes_the_snapshot_stale() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "pack/alpha", "alpha", "First");
        let roots = vec![root_at(&root, biorouter_root())];

        let catalog = SkillCatalog::scan(roots.clone(), 1);
        assert!(!catalog.is_stale(&roots));

        // Creating `<bundle>/<child>/` bumps the BUNDLE's mtime, not the
        // root's — which is why bundle directories are watched too.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write_skill(&root, "pack/beta", "beta", "Second");
        assert!(catalog.is_stale(&roots));
    }

    #[test]
    fn an_added_root_makes_the_snapshot_stale_even_with_no_file_change() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "alpha", "alpha", "First");
        let roots = vec![root_at(&root, biorouter_root())];
        let catalog = SkillCatalog::scan(roots.clone(), 1);

        let extension = temp.path().join("extensions/New/skills");
        fs::create_dir_all(&extension).unwrap();
        let wider = vec![
            root_at(&root, biorouter_root()),
            root_at(
                &extension,
                SkillSource::new(SkillSourceKind::Extension, Some("New".to_string())),
            ),
        ];
        assert!(
            catalog.is_stale(&wider),
            "installing an extension adds a root, and that alone is staleness"
        );
    }

    // -----------------------------------------------------------------------
    // J-P06: superseded and retired names.
    // -----------------------------------------------------------------------

    /// A redirect stub exactly as biorouter-skills' `scripts/lib/stub.mjs`
    /// writes one: the old name, a `Moved:` description, and the catalog
    /// row's status under `metadata`.
    fn write_stub(root: &Path, relative: &str, name: &str, status: &str) {
        let dir = root.join(relative);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: \"Moved: {name} is now part of another skill.\"\n\
                 license: Apache-2.0\nuser-invocable: true\nmetadata:\n  version: \"1.1.0\"\n  \
                 status: \"{status}\"\n---\n\n# {name} has moved\n\nPOINTER-BODY\n"
            ),
        )
        .unwrap();
    }

    /// A bundle whose component `viz-old-tracks` was merged into
    /// `viz-new-tracks`, as W63 merges biomedical components.
    fn merged_bundle(root: &Path) {
        write_skill(root, "viz/new-tracks", "viz-new-tracks", "Genome tracks");
        write_stub(
            root,
            "viz/old-tracks",
            "viz-old-tracks",
            "superseded_by:viz/viz-new-tracks",
        );
    }

    fn row<'a>(view: &'a CatalogView, name: &str) -> &'a CatalogSkill {
        view.skills
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} is in the catalog"))
    }

    fn over(add: &[&str], remove: &[&str]) -> SessionSkillOverride {
        SessionSkillOverride {
            add: add.iter().map(|s| s.to_string()).collect(),
            remove: remove.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// What the interface's one-line notice reads: the stub row names its
    /// replacement and the saved choice that now decides it.
    #[test]
    fn a_stub_row_reports_its_replacement_and_the_choice_it_carries() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        merged_bundle(&root);
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["viz-old-tracks"]));
        let stub = row(&view, "viz-old-tracks");
        assert_eq!(stub.superseded_by.as_deref(), Some("viz/viz-new-tracks"));
        assert_eq!(stub.replacement.as_deref(), Some("viz-new-tracks"));
        assert_eq!(stub.carried, [CarriedChoice::SessionRemoved]);
        let live = row(&view, "viz-new-tracks");
        assert_eq!(live.superseded_by, None);
        assert!(live.carried.is_empty());

        // Serialized, the three fields are absent on an ordinary row, so the
        // wire shape of every other skill is unchanged.
        let json = serde_json::to_value(live).unwrap();
        for field in ["supersededBy", "replacement", "carried", "keptOffBy"] {
            assert!(json.get(field).is_none(), "{field} on an ordinary row");
        }
        let json = serde_json::to_value(stub).unwrap();
        assert_eq!(json["replacement"], "viz-new-tracks");
        assert_eq!(json["carried"], serde_json::json!(["sessionRemoved"]));

        let (stored, removed, notices) =
            catalog.choices_for_write(&["viz-old-tracks".to_string()], &[]);
        assert_eq!(stored, ["viz-new-tracks"]);
        assert!(removed.is_empty());
        assert_eq!(notices.len(), 1);
    }

    /// A chat that switched the old component off must not get its content
    /// back under the new name: dropping a removal fails open.
    #[test]
    fn a_chats_removal_of_a_superseded_component_switches_its_replacement_off() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        merged_bundle(&root);
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["viz-old-tracks"]));
        let replacement = row(&view, "viz-new-tracks");
        assert_eq!(replacement.state.session, SessionState::Removed);
        assert!(
            !replacement.state.effective,
            "the chat's choice for the old name now decides its replacement"
        );
    }

    /// The old name's row shows its replacement's state, so either switch
    /// moves both rows.
    #[test]
    fn a_superseded_stub_row_mirrors_its_replacement() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        merged_bundle(&root);
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["viz-new-tracks"]));
        assert!(
            !row(&view, "viz-old-tracks").state.effective,
            "switching the replacement off switches the old name off with it"
        );
    }

    /// A choice the chat made for the replacement itself is more specific
    /// than one it made under the old name, as a skill's own entry beats its
    /// bundle's.
    #[test]
    fn a_direct_choice_for_the_replacement_beats_one_carried_from_the_old_name() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        merged_bundle(&root);
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&["viz-new-tracks"], &["viz-old-tracks"]));
        assert!(row(&view, "viz-new-tracks").state.effective);
        assert_eq!(
            row(&view, "viz-new-tracks").state.session,
            SessionState::Added
        );
    }

    /// `superseded_by:<bundle>` (metabolic-modeling-cobrapy into
    /// systems-biology): the old name stands for the whole bundle.
    #[test]
    fn a_name_superseded_by_a_whole_bundle_carries_to_every_member() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "systems/flux", "systems-flux", "Flux balance");
        write_skill(&root, "systems/networks", "systems-networks", "Networks");
        write_stub(&root, "cobra-old", "cobra-old", "superseded_by:systems");
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["cobra-old"]));
        for member in ["systems-flux", "systems-networks"] {
            assert!(
                !row(&view, member).state.effective,
                "{member} is off with the old name"
            );
            assert!(row(&view, member).state.session_via_bundle);
        }
    }

    /// `superseded_by:builtin:<name>` (skill-creator into the shipped
    /// develop-biorouter-skill).
    #[test]
    fn a_name_superseded_by_a_builtin_skill_carries_to_it() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_stub(
            &root,
            "creator-old",
            "creator-old",
            "superseded_by:builtin:develop-biorouter-skill",
        );
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["creator-old"]));
        assert!(!row(&view, "develop-biorouter-skill").state.effective);
    }

    /// A merge of a merge: `a` into `b`, then `b` into `c`.
    #[test]
    fn a_chain_of_merges_resolves_to_the_last_replacement() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_stub(&root, "a", "chain-a", "superseded_by:chain-b");
        write_stub(&root, "b", "chain-b", "superseded_by:chain-c");
        write_skill(&root, "c", "chain-c", "Current");
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["chain-a"]));
        assert!(!row(&view, "chain-c").state.effective);
    }

    /// Two stubs that point at each other resolve to nothing and change
    /// nothing else.
    #[test]
    fn a_cycle_of_redirects_resolves_to_nothing() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_stub(&root, "a", "loop-a", "superseded_by:loop-b");
        write_stub(&root, "b", "loop-b", "superseded_by:loop-a");
        write_skill(&root, "c", "bystander", "Unrelated");
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["loop-a"]));
        assert!(!row(&view, "loop-a").state.effective);
        assert!(row(&view, "loop-b").state.effective);
        assert!(row(&view, "bystander").state.effective);
    }

    /// A retired name moved no content, so a choice saved under it decides
    /// nothing but its own pointer.
    #[test]
    fn a_retired_name_never_resolves_to_another_skill() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_stub(&root, "theory-old", "theory-old", "retired");
        write_skill(&root, "econometrics", "econometrics", "Alternative");
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&[], &["theory-old"]));
        assert!(!row(&view, "theory-old").state.effective);
        assert!(row(&view, "econometrics").state.effective);
    }

    /// When the replacement is not installed, the stub is an ordinary
    /// pointer with a switch of its own.
    #[test]
    fn a_stub_whose_replacement_is_missing_keeps_its_own_switch() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_stub(
            &root,
            "single/perturb",
            "single-perturb",
            "superseded_by:crispr/crispr-perturb",
        );
        write_skill(&root, "single/cells", "single-cells", "Cells");
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let on = catalog.view(&SessionSkillOverride::default());
        assert!(row(&on, "single-perturb").state.effective);
        let off = catalog.view(&over(&[], &["single-perturb"]));
        assert!(!row(&off, "single-perturb").state.effective);
        assert!(row(&off, "single-cells").state.effective);
    }

    /// A component that moved to another bundle, as W63 and W77 move
    /// perturb-seq and atlas-mapping.
    fn moved_out(root: &Path) {
        write_skill(root, "single/cells", "single-cells", "Cells");
        write_stub(
            root,
            "single/perturb",
            "single-perturb",
            "superseded_by:crispr/crispr-perturb",
        );
        write_skill(root, "crispr/perturb", "crispr-perturb", "Perturb-seq");
        write_skill(root, "crispr/screens", "crispr-screens", "Screens");
    }

    /// Probes P2c and P7: a chat's choice for the bundle a component sat in
    /// decides the component where it moved, and the stub row says so.
    #[test]
    fn a_chats_choice_for_the_old_bundle_carries_to_a_component_that_moved_out() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        moved_out(&root);
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let off = catalog.view(&over(&[], &["single"]));
        assert!(
            !row(&off, "crispr-perturb").state.effective,
            "switching the old bundle off switches its moved content off"
        );
        assert!(
            !row(&off, "single-perturb").state.effective,
            "the stub mirrors its replacement"
        );
        assert!(row(&off, "crispr-screens").state.effective);
        assert_eq!(
            row(&off, "single-perturb").carried,
            [CarriedChoice::SessionBundleRemoved]
        );

        let on = catalog.view(&over(&["single"], &["crispr"]));
        assert!(
            !row(&on, "crispr-perturb").state.effective,
            "a choice for the replacement's own bundle is more specific"
        );
        assert!(row(&on, "single-perturb").carried.is_empty());
    }

    /// Probe P4: two old names merged into one, switched on and off in one
    /// chat. The removal wins.
    #[test]
    fn a_carried_removal_beats_a_carried_add_in_the_catalog() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        write_skill(&root, "matrix", "expression-matrix", "Expression matrix");
        write_stub(
            &root,
            "tximport",
            "tximport",
            "superseded_by:expression-matrix",
        );
        write_stub(
            &root,
            "count-qc",
            "count-qc",
            "superseded_by:expression-matrix",
        );
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);

        let view = catalog.view(&over(&["tximport"], &["count-qc"]));
        assert!(!row(&view, "expression-matrix").state.effective);
        assert_eq!(
            row(&view, "count-qc").carried,
            [CarriedChoice::SessionRemoved]
        );
        assert!(row(&view, "tximport").carried.is_empty());
    }

    /// The machine-wide list, in a process of its own because it writes
    /// `skills-config.json` under the sandbox root: an old name it lists
    /// switches its replacement off machine-wide, and a chat that granted the
    /// old name gets the replacement back.
    #[test]
    fn a_machine_wide_choice_under_a_superseded_name_carries_to_its_replacement() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let temp = TempDir::new().unwrap();
        let _env = crate::test_sandbox::relocate_path_root(temp.path().to_str().unwrap());
        let root = temp.path().join("skills-here");
        merged_bundle(&root);
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);
        let config = Paths::config_dir();
        fs::create_dir_all(&config).unwrap();

        fs::write(
            config.join("skills-config.json"),
            r#"{"disabled":["viz-old-tracks"]}"#,
        )
        .unwrap();
        let view = catalog.view(&SessionSkillOverride::default());
        assert!(
            !row(&view, "viz-new-tracks").state.machine_enabled,
            "the old name's machine-wide entry now switches its replacement off"
        );

        // The chat silently lost the skill: it had granted the old name while
        // the replacement was switched off machine-wide.
        fs::write(
            config.join("skills-config.json"),
            r#"{"disabled":["viz-new-tracks"]}"#,
        )
        .unwrap();
        let view = catalog.view(&over(&["viz-old-tracks"], &[]));
        assert!(
            row(&view, "viz-new-tracks").state.effective,
            "the chat's grant of the old name carries to its replacement"
        );

        // The bundle a component sat in, switched off machine-wide, switches
        // the component off where it moved; the rest of its new bundle stays.
        let other = temp.path().join("moved-here");
        moved_out(&other);
        let catalog = SkillCatalog::scan(vec![root_at(&other, biorouter_root())], 2);
        fs::write(
            config.join("skills-config.json"),
            r#"{"disabled":["single"]}"#,
        )
        .unwrap();
        let view = catalog.view(&SessionSkillOverride::default());
        assert!(!row(&view, "crispr-perturb").state.machine_enabled);
        assert!(row(&view, "crispr-screens").state.machine_enabled);
        assert_eq!(
            row(&view, "single-perturb").carried,
            [CarriedChoice::MachineBundleDisabled]
        );
        // A chat can still switch the moved component on.
        let view = catalog.view(&over(&["crispr-perturb"], &[]));
        assert!(row(&view, "crispr-perturb").state.effective);
    }

    /// A component that moved out of a bundle switched off machine-wide stays
    /// off machine-wide, and its row names that bundle, so a machine-wide
    /// switch can say why it did not turn on rather than flip back (J-P06). A
    /// whole-bundle replacement says it on the bundle's row. The old name's
    /// row mirrors the state but does not repeat the reason.
    #[test]
    fn a_row_kept_off_by_the_bundle_an_old_name_sat_in_names_it() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let temp = TempDir::new().unwrap();
        let _env = crate::test_sandbox::relocate_path_root(temp.path().to_str().unwrap());
        let root = temp.path().join("skills-here");
        moved_out(&root);
        write_skill(&root, "systems/flux", "systems-flux", "Flux");
        write_stub(
            &root,
            "single/cobra",
            "single-cobra",
            "superseded_by:systems",
        );
        let catalog = SkillCatalog::scan(vec![root_at(&root, biorouter_root())], 1);
        let config = Paths::config_dir();
        fs::create_dir_all(&config).unwrap();

        let view = catalog.view(&SessionSkillOverride::default());
        assert!(row(&view, "crispr-perturb").kept_off_by.is_empty());

        fs::write(
            config.join("skills-config.json"),
            r#"{"disabled":["single","crispr-perturb"]}"#,
        )
        .unwrap();
        let view = catalog.view(&SessionSkillOverride::default());
        let moved = row(&view, "crispr-perturb");
        assert!(!moved.state.machine_enabled);
        assert_eq!(
            moved.kept_off_by,
            ["single"],
            "named even while the skill's own entry also keeps it off: clearing that entry is \
             what a switch does, and the bundle is what is left"
        );
        assert_eq!(
            serde_json::to_value(moved).unwrap()["keptOffBy"],
            serde_json::json!(["single"])
        );
        assert!(row(&view, "single-perturb").kept_off_by.is_empty());
        assert!(row(&view, "crispr-screens").kept_off_by.is_empty());
        let systems = view
            .bundles
            .iter()
            .find(|bundle| bundle.name == "systems")
            .unwrap();
        assert!(!systems.state.machine_enabled);
        assert_eq!(systems.kept_off_by, ["single"]);
    }
}
