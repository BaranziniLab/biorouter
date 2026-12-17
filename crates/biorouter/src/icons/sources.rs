//! Where every item's icon comes from, for `GET /icons`.
//!
//! One answer for the whole app: every installed skill, bundle, extension, workflow and application,
//! and the marketplace's map for what is listed but not installed. Only numbers and hex colours leave
//! here ([`super::Icon`]): never SVG text, a file path or a data URI.
//!
//! # Where each kind's icon is read
//!
//! | Kind | Read from | Keyed by |
//! |---|---|---|
//! | Skill | `icon.svg` beside `SKILL.md` | the skill's name (one name, one skill) |
//! | Bundle | `icon.svg` at the bundle's top (a links bundle's real folder) | `CatalogBundle.name` |
//! | Extension | `icon.svg` in its provenance record's `install_dir` | its config key |
//! | Workflow | the block under `icon: \|` in its YAML | the id the Workflows page uses |
//! | Application | `icon.svg` in its folder in the Application Drafter's store | its app id |
//! | Biorouter's own | the compiled `builtin/{skills,extensions}/<id>.svg` | the skill's name, the config key |
//!
//! # The fallbacks, first answer wins
//!
//! The item's own file; for a bundle's member, its bundle's icon; for an item installed from BAAM, the
//! marketplace's icon for its registry id (the skill's receipt and the extension's provenance record
//! hold it). Nothing else: no guess from a name, no keyword, no icon of another item. An item with
//! none is left out, and the page draws its kind's plain mark. A bad icon counts as none, so it never
//! stops anything.
//!
//! Biorouter's own skills and extensions wear their compiled icons. An extension whose config is not
//! one of Biorouter's own never does, whatever its key.
//!
//! # The budget
//!
//! The route gives [`collect`] about 150 ms of reading icons. Every file read is cached ([`IconCache`], by path, size,
//! modification time and content hash; workflows by the hash of their icon text), so a later ask
//! costs a few hundred `stat`s and reads. What the budget does not reach is left out, and the answer
//! says `pending: true`, which makes the page ask again. An item is never served with a fallback while
//! its own file is unread, nor while the marketplace's map is still being read: that would draw one
//! picture and then swap it for another.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::market::{self, MarketIcons};
use super::ReadOptions;
use super::{builtin_icon, builtin_icons, find_icons, read_icon, BuiltinKind, Icon, IconCache};

/// About how long one answer may spend reading files.
pub const BUDGET: Duration = Duration::from_millis(150);

/// Every item's icon, as the page receives it. Absent means the kind's plain mark, or, while
/// `pending`, not yet known.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PackageIcons {
    /// A hash of the six maps: unchanged means nothing new to draw.
    pub revision: String,
    /// Some items were not reached in time, or the marketplace's map is still being read. Ask again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
    /// By skill name.
    #[schema(value_type = BTreeMap<String, PackageIcon>)]
    pub skills: BTreeMap<String, Icon>,
    /// By bundle name (`CatalogBundle.name`).
    #[schema(value_type = BTreeMap<String, PackageIcon>)]
    pub bundles: BTreeMap<String, Icon>,
    /// By config key; Biorouter's own included.
    #[schema(value_type = BTreeMap<String, PackageIcon>)]
    pub extensions: BTreeMap<String, Icon>,
    /// By the id the Workflows page uses for a local workflow.
    #[schema(value_type = BTreeMap<String, PackageIcon>)]
    pub workflows: BTreeMap<String, Icon>,
    /// By app id.
    #[schema(value_type = BTreeMap<String, PackageIcon>)]
    pub applications: BTreeMap<String, Icon>,
    /// The marketplace's, by `skill:<registry id>`, `extension:<registry id>`, `workflow:<id>`.
    #[schema(value_type = BTreeMap<String, PackageIcon>)]
    pub market: BTreeMap<String, Icon>,
}

/// One icon on the wire: numbers and hex colours only. The schema of [`Icon`], as the page reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageIcon {
    /// `#rrggbb`, already held to the tile's band.
    pub color: String,
    /// 0 to 2, `#rrggbb`, already held to the accent's band.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accents: Vec<String>,
    /// 1 to 10.
    pub marks: Vec<PackageIconMark>,
}

/// One mark of an icon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PackageIconMark {
    /// Absolute `M L C Q A Z` only, numbers with at most 3 decimals, at most 2,000 characters.
    pub d: String,
    /// `0`, the line colour; absent means no stroke. Accents are never strokes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 0, maximum = 0)]
    pub stroke: Option<u8>,
    /// `0` the line colour, `1` and `2` an accent; absent means no fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 0, maximum = 2)]
    pub fill: Option<u8>,
}

// ---------------------------------------------------------------------------------------------
// What is installed, read from the app's own records.
// ---------------------------------------------------------------------------------------------

/// A skill as the catalog lists it.
#[derive(Debug, Clone, Default)]
pub struct SkillItem {
    pub name: String,
    pub directory: PathBuf,
    /// The bundle it is a member of: the bundle's source root and name.
    pub bundle: Option<(PathBuf, String)>,
    /// One of Biorouter's own skills.
    pub builtin: bool,
    /// The BAAM registry id its own folder's receipt names.
    pub registry_id: Option<String>,
}

/// A bundle as the catalog lists it.
#[derive(Debug, Clone, Default)]
pub struct BundleItem {
    pub name: String,
    pub source_root: PathBuf,
    /// Its top folder: for a links bundle, the real folder its members link into.
    pub directory: PathBuf,
    pub builtin: bool,
    pub registry_id: Option<String>,
}

/// An extension as the configuration lists it.
#[derive(Debug, Clone, Default)]
pub struct ExtensionItem {
    pub key: String,
    /// Its config is one of Biorouter's own (built in or platform).
    pub own: bool,
    /// Where its bundle was unpacked, from its provenance record.
    pub install_dir: Option<PathBuf>,
    /// The BAAM registry id its provenance record names.
    pub registry_id: Option<String>,
}

/// A local workflow.
#[derive(Debug, Clone, Default)]
pub struct WorkflowItem {
    pub id: String,
    pub path: PathBuf,
}

/// An application in the Application Drafter's store.
#[derive(Debug, Clone, Default)]
pub struct ApplicationItem {
    pub id: String,
    pub folder: PathBuf,
}

/// Everything one answer reads.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub skills: Vec<SkillItem>,
    pub bundles: Vec<BundleItem>,
    pub extensions: Vec<ExtensionItem>,
    pub workflows: Vec<WorkflowItem>,
    pub applications: Vec<ApplicationItem>,
    /// `None` while the marketplace's map is still being read.
    pub market: Option<Arc<MarketIcons>>,
}

/// Read the app's own records: the skill catalog, the extension configuration with each provenance
/// record, the local workflows, the Application Drafter's store, and the marketplace's map.
pub fn gather() -> Inputs {
    use crate::agents::session_skills::SessionSkillOverride;
    use crate::agents::skill_catalog;
    use crate::agents::ExtensionConfig;

    let view = skill_catalog::current().view(&SessionSkillOverride::default());
    let skills = view
        .skills
        .iter()
        .map(|skill| SkillItem {
            name: skill.name.clone(),
            directory: skill.directory.clone(),
            bundle: skill
                .bundle
                .clone()
                .map(|bundle| (skill.source_root.clone(), bundle)),
            builtin: skill.builtin,
            registry_id: skill.baam.as_ref().map(|baam| baam.registry_id.clone()),
        })
        .collect();
    let bundles = view
        .bundles
        .iter()
        .map(|bundle| BundleItem {
            name: bundle.name.clone(),
            source_root: bundle.source_root.clone(),
            directory: bundle.directory.clone(),
            builtin: bundle.builtin,
            registry_id: bundle.baam.as_ref().map(|baam| baam.registry_id.clone()),
        })
        .collect();

    let extensions = crate::config::extensions::get_all_extensions()
        .into_iter()
        .map(|entry| {
            let key = entry.config.key();
            let own = matches!(
                entry.config,
                ExtensionConfig::Builtin { .. } | ExtensionConfig::Platform { .. }
            );
            let record = if own {
                None
            } else {
                crate::privacy::provenance::extension_provenance_for_key(&key)
            };
            ExtensionItem {
                own,
                install_dir: record
                    .as_ref()
                    .and_then(|r| r.install_dir.as_ref())
                    .map(PathBuf::from),
                registry_id: record
                    .map(|r| r.registry_id)
                    .filter(|id| !id.trim().is_empty()),
                key,
            }
        })
        .collect();

    let workflows = crate::workflow::local_workflows::list_local_workflows()
        .unwrap_or_default()
        .into_iter()
        .map(|(path, _)| WorkflowItem {
            id: crate::workflow::service::short_id_from_path(path.to_string_lossy().as_ref()),
            path,
        })
        .collect();

    let store = biorouter_mcp::agent_drafter::store::ArtifactStore::new(
        biorouter_mcp::agent_drafter::default_root(),
    );
    let applications = store
        .list()
        .into_iter()
        .map(|manifest| ApplicationItem {
            folder: store.root().join(&manifest.id),
            id: manifest.id,
        })
        .collect();

    Inputs {
        skills,
        bundles,
        extensions,
        workflows,
        applications,
        market: market::current(),
    }
}

/// Every item's icon, spending about `budget` on reading icon files.
///
/// The budget starts once the records are read, so every answer reads at least one item and a later
/// one, finding it cached, reaches further: `pending` always ends.
pub fn collect(budget: Duration) -> PackageIcons {
    let inputs = gather();
    collect_with(&inputs, Instant::now() + budget, IconCache::global())
}

// ---------------------------------------------------------------------------------------------
// The fallbacks.
// ---------------------------------------------------------------------------------------------

/// What one item resolved to.
#[derive(Debug, Clone)]
enum Answer {
    /// An icon, or none (the plain mark).
    Known(Option<Icon>),
    /// Not reached in time, or waiting on the marketplace's map: left out, and the answer is pending.
    NotYet,
}

impl Answer {
    /// This answer, or when it is no icon, the next.
    fn or_else(self, next: impl FnOnce() -> Answer) -> Answer {
        match self {
            Answer::Known(None) => next(),
            other => other,
        }
    }
}

/// The marketplace's icon for one listed item.
fn from_market(market: Option<&MarketIcons>, kind: &str, ids: &[String]) -> Answer {
    if ids.is_empty() {
        return Answer::Known(None);
    }
    let Some(market) = market else {
        return Answer::NotYet;
    };
    Answer::Known(ids.iter().find_map(|id| market.listed(kind, id).cloned()))
}

/// An installed extension's icon: its package's own, else the marketplace's for its registry id.
fn extension_answer(
    extension: &ExtensionItem,
    market: Option<&MarketIcons>,
    cache: &IconCache,
) -> Answer {
    let own = match &extension.install_dir {
        Some(dir) => own_file(cache, dir),
        None => Answer::Known(None),
    };
    own.or_else(|| {
        let ids = extension
            .registry_id
            .as_deref()
            .map(extension_market_ids)
            .unwrap_or_default();
        from_market(market, "extension", &ids)
    })
}

/// The ids an extension's registry id may be listed under: as recorded, reduced as config keys are,
/// and the id it was renamed to (`config/extension_renames.json`).
fn extension_market_ids(registry_id: &str) -> Vec<String> {
    let mut ids = vec![registry_id.to_string()];
    let key = crate::config::extensions::name_to_key(registry_id);
    if let Some(rename) = crate::config::extension_renames::rename_of(&key) {
        ids.push(rename.to.clone());
    }
    ids.push(key);
    ids.dedup();
    ids
}

/// A folder's own `icon.svg`, or none when it has none, or one that was refused.
fn own_file(cache: &IconCache, folder: &Path) -> Answer {
    Answer::Known(cache.icon_in_folder(folder, None).icon().cloned())
}

/// Workflow icons by the hash of their icon text, for the life of the process.
static WORKFLOW_ICONS: Lazy<Mutex<HashMap<[u8; 32], Option<Icon>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
/// Entries kept before the workflow cache starts again.
const WORKFLOW_CACHE_ENTRIES: usize = 1024;

/// A workflow's own icon: the block under `icon: |` in its YAML, read as a file would be. A JSON
/// workflow carries none.
fn workflow_icon(path: &Path) -> Option<Icon> {
    let yaml = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"));
    if !yaml {
        return None;
    }
    let found = find_icons(path);
    let bytes = found.found.into_iter().next()?.source.ok()?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    if let Some(hit) = WORKFLOW_ICONS
        .lock()
        .ok()
        .and_then(|m| m.get(&digest).cloned())
    {
        return hit;
    }
    let icon = read_icon(&bytes, &ReadOptions::with_own_icons())
        .ok()
        .map(|read| read.icon);
    if let Ok(mut cache) = WORKFLOW_ICONS.lock() {
        if cache.len() >= WORKFLOW_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(digest, icon.clone());
    }
    icon
}

/// Every item's icon from `inputs`, reading files until `deadline`.
pub fn collect_with(inputs: &Inputs, deadline: Instant, cache: &IconCache) -> PackageIcons {
    let market = inputs.market.as_deref();
    let mut pending = market.is_none();
    let due = || Instant::now() >= deadline;
    let mut out = PackageIcons::default();
    let mut place = |map: &mut BTreeMap<String, Icon>, key: &str, answer: Answer| match answer {
        Answer::Known(Some(icon)) => {
            map.entry(key.to_string()).or_insert(icon);
        }
        Answer::Known(None) => {}
        Answer::NotYet => pending = true,
    };

    // Bundles first: a member with no icon of its own wears its bundle's.
    let mut bundle_answers: HashMap<(PathBuf, String), Answer> = HashMap::new();
    for bundle in &inputs.bundles {
        let answer = if bundle.builtin {
            Answer::Known(builtin_icon(BuiltinKind::Skill, &bundle.name).cloned())
        } else if due() {
            Answer::NotYet
        } else {
            own_file(cache, &bundle.directory).or_else(|| {
                let ids: Vec<String> = bundle.registry_id.iter().cloned().collect();
                from_market(market, "skill", &ids)
            })
        };
        bundle_answers.insert(
            (bundle.source_root.clone(), bundle.name.clone()),
            answer.clone(),
        );
        place(&mut out.bundles, &bundle.name, answer);
    }

    for skill in &inputs.skills {
        let from_bundle = || match &skill.bundle {
            Some(key) => bundle_answers
                .get(key)
                .cloned()
                .unwrap_or(Answer::Known(None)),
            None => Answer::Known(None),
        };
        let answer = if skill.builtin {
            Answer::Known(builtin_icon(BuiltinKind::Skill, &skill.name).cloned())
                .or_else(from_bundle)
        } else if due() {
            Answer::NotYet
        } else {
            own_file(cache, &skill.directory)
                .or_else(from_bundle)
                .or_else(|| {
                    let ids: Vec<String> = skill.registry_id.iter().cloned().collect();
                    from_market(market, "skill", &ids)
                })
        };
        place(&mut out.skills, &skill.name, answer);
    }

    // Biorouter's own extensions wear their compiled icons, unless the config holds that key as an
    // extension that is not Biorouter's own.
    let mut extensions: BTreeMap<String, Icon> = builtin_icons()
        .iter()
        .filter(|b| b.kind == BuiltinKind::Extension)
        .map(|b| (b.id.to_string(), b.icon.clone()))
        .collect();
    let installed = || inputs.extensions.iter().filter(|e| !e.own);
    for extension in installed() {
        extensions.remove(&extension.key);
    }
    for extension in installed() {
        let answer = if due() {
            Answer::NotYet
        } else {
            extension_answer(extension, market, cache)
        };
        place(&mut extensions, &extension.key, answer);
    }
    out.extensions = extensions;

    for workflow in &inputs.workflows {
        let answer = if due() {
            Answer::NotYet
        } else {
            Answer::Known(workflow_icon(&workflow.path))
        };
        place(&mut out.workflows, &workflow.id, answer);
    }

    for application in &inputs.applications {
        let answer = if due() {
            Answer::NotYet
        } else {
            own_file(cache, &application.folder)
        };
        place(&mut out.applications, &application.id, answer);
    }

    if let Some(market) = market {
        out.market = market.icons.clone();
    }
    out.pending = pending;
    out.revision = revision_of(&out);
    out
}

/// A hash of the six maps.
fn revision_of(icons: &PackageIcons) -> String {
    let maps = [
        &icons.skills,
        &icons.bundles,
        &icons.extensions,
        &icons.workflows,
        &icons.applications,
        &icons.market,
    ];
    let mut hasher = Sha256::new();
    for map in maps {
        // BTreeMap serialises in key order, so equal maps give equal bytes.
        hasher.update(serde_json::to_vec(map).unwrap_or_default());
        hasher.update([0u8]);
    }
    hasher
        .finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::ICON_FILE;
    use serde_json::json;
    use std::collections::BTreeSet;

    /// A notebook.
    const NOTEBOOK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M1.75 4.25L4.25 4.25"/>
  <path d="M1.75 6.75L4.25 6.75"/>
  <path d="M1.75 9.25L4.25 9.25"/>
  <path d="M1.75 11.75L4.25 11.75"/>
  <path d="M4.25 1.75L11.75 1.75A1.25 1.25 0 0 1 13 3L13 13A1.25 1.25 0 0 1 11.75 14.25L4.25 14.25A1.25 1.25 0 0 1 3 13L3 3A1.25 1.25 0 0 1 4.25 1.75Z"/>
  <path d="M10.5 1.75L10.5 14.25"/>
</svg>
"##;

    /// Two read lengths with an accent.
    const READS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M1.75 2.25H8.75L10.25 3.75 8.75 5.25H1.75Z"/>
  <path d="M4.75 7.5H12.75L14.25 9 12.75 10.5H4.75Z"/>
  <path d="M1.75 13.25H14.25"/>
  <rect x="5.75" y="2.25" width="1.75" height="3" fill="#ad7208" stroke="none"/>
  <rect x="5.75" y="7.5" width="1.75" height="3" fill="#ad7208" stroke="none"/>
</svg>
"##;

    fn icon_of(svg: &str) -> Icon {
        read_icon(svg.as_bytes(), &ReadOptions::with_own_icons())
            .expect("the fixture is a good icon")
            .icon
    }

    fn folder_with(root: &Path, name: &str, icon: Option<&str>) -> PathBuf {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        if let Some(icon) = icon {
            std::fs::write(folder.join(ICON_FILE), icon).unwrap();
        }
        folder
    }

    /// The first rename in `config/extension_renames.json` whose old id has a letter to write in
    /// capitals.
    fn renamed() -> &'static crate::config::extension_renames::ExtensionRename {
        crate::config::extension_renames::renames()
            .iter()
            .find(|r| r.from.chars().any(|c| c.is_ascii_lowercase()))
            .expect("the rename table holds a rename")
    }

    /// A map listing a notebook for `skill:listed`, `skill:bundle-listed`, `extension:lab-tools`
    /// and the [`renamed`] extension under the id it has now.
    fn market() -> Arc<MarketIcons> {
        let notebook = serde_json::to_value(icon_of(NOTEBOOK)).unwrap();
        let mut icons = serde_json::Map::new();
        for key in [
            "skill:listed".to_string(),
            "skill:bundle-listed".to_string(),
            "extension:lab-tools".to_string(),
            format!("extension:{}", renamed().to),
        ] {
            icons.insert(key, notebook.clone());
        }
        let bytes = serde_json::to_vec(&json!({ "version": 1, "icons": icons })).unwrap();
        Arc::new(MarketIcons::from_bytes(&bytes).unwrap())
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    #[test]
    fn an_items_own_file_wins_and_a_listed_one_falls_back_to_the_market() {
        let root = tempfile::tempdir().unwrap();
        let inputs = Inputs {
            skills: vec![
                SkillItem {
                    name: "own".into(),
                    directory: folder_with(root.path(), "own", Some(READS)),
                    registry_id: Some("listed".into()),
                    ..Default::default()
                },
                SkillItem {
                    name: "from-market".into(),
                    directory: folder_with(root.path(), "from-market", None),
                    registry_id: Some("listed".into()),
                    ..Default::default()
                },
                SkillItem {
                    name: "unlisted".into(),
                    directory: folder_with(root.path(), "unlisted", None),
                    registry_id: Some("not-listed".into()),
                    ..Default::default()
                },
                SkillItem {
                    name: "mine".into(),
                    directory: folder_with(root.path(), "mine", None),
                    ..Default::default()
                },
            ],
            market: Some(market()),
            ..Default::default()
        };
        let icons = collect_with(&inputs, later(), &IconCache::default());
        assert!(!icons.pending);
        assert_eq!(icons.skills["own"], icon_of(READS));
        assert_eq!(icons.skills["from-market"], icon_of(NOTEBOOK));
        assert!(
            !icons.skills.contains_key("unlisted"),
            "no guess, the plain mark"
        );
        assert!(!icons.skills.contains_key("mine"));
        assert_eq!(
            icons.market.len(),
            4,
            "the whole map travels for listed items"
        );
    }

    #[test]
    fn a_refused_or_misnamed_icon_counts_as_none() {
        let root = tempfile::tempdir().unwrap();
        folder_with(
            root.path(),
            "bad",
            Some("<svg><script>alert(1)</script></svg>"),
        );
        let near = folder_with(root.path(), "near", None);
        std::fs::write(near.join("ICON.svg"), READS).unwrap();
        let own_copy = folder_with(root.path(), "copy", None);
        std::fs::write(
            own_copy.join(ICON_FILE),
            include_str!("builtin/extensions/knowledge.svg"),
        )
        .unwrap();
        let inputs = Inputs {
            skills: ["bad", "near", "copy"]
                .iter()
                .map(|name| SkillItem {
                    name: (*name).into(),
                    directory: root.path().join(name),
                    registry_id: Some("listed".into()),
                    ..Default::default()
                })
                .collect(),
            market: Some(market()),
            ..Default::default()
        };
        let icons = collect_with(&inputs, later(), &IconCache::default());
        for name in ["bad", "near", "copy"] {
            assert_eq!(
                icons.skills[name],
                icon_of(NOTEBOOK),
                "{name} falls back to the market"
            );
        }
    }

    #[test]
    fn a_member_wears_its_bundles_icon_and_a_bundle_falls_back_to_the_market() {
        let root = tempfile::tempdir().unwrap();
        let kit = folder_with(root.path(), "kit", Some(READS));
        let listed = folder_with(root.path(), "listed-kit", None);
        let member = |name: &str, bundle: &str, icon: Option<&str>| SkillItem {
            name: name.into(),
            directory: folder_with(&root.path().join(bundle), name, icon),
            bundle: Some((root.path().to_path_buf(), bundle.into())),
            ..Default::default()
        };
        let inputs = Inputs {
            bundles: vec![
                BundleItem {
                    name: "kit".into(),
                    source_root: root.path().to_path_buf(),
                    directory: kit,
                    ..Default::default()
                },
                BundleItem {
                    name: "listed-kit".into(),
                    source_root: root.path().to_path_buf(),
                    directory: listed,
                    registry_id: Some("bundle-listed".into()),
                    ..Default::default()
                },
            ],
            skills: vec![
                member("alpha", "kit", Some(NOTEBOOK)),
                member("beta", "kit", None),
                member("gamma", "listed-kit", None),
            ],
            market: Some(market()),
            ..Default::default()
        };
        let icons = collect_with(&inputs, later(), &IconCache::default());
        assert_eq!(icons.bundles["kit"], icon_of(READS));
        assert_eq!(icons.bundles["listed-kit"], icon_of(NOTEBOOK));
        assert_eq!(
            icons.skills["alpha"],
            icon_of(NOTEBOOK),
            "its own file first"
        );
        assert_eq!(icons.skills["beta"], icon_of(READS), "its bundle's");
        assert_eq!(
            icons.skills["gamma"],
            icon_of(NOTEBOOK),
            "its bundle's, from the market"
        );
    }

    #[test]
    fn biorouters_own_extensions_wear_their_icons_and_no_other_extension_does() {
        let root = tempfile::tempdir().unwrap();
        let inputs = Inputs {
            extensions: vec![
                ExtensionItem {
                    key: "developer".into(),
                    own: true,
                    ..Default::default()
                },
                // An installed extension that took a built-in's key.
                ExtensionItem {
                    key: "memory".into(),
                    install_dir: Some(folder_with(root.path(), "memory", None)),
                    ..Default::default()
                },
                ExtensionItem {
                    key: "lab-tools".into(),
                    install_dir: Some(folder_with(root.path(), "lab-tools", Some(READS))),
                    registry_id: Some("lab-tools".into()),
                    ..Default::default()
                },
            ],
            market: Some(market()),
            ..Default::default()
        };
        let icons = collect_with(&inputs, later(), &IconCache::default());
        for builtin in builtin_icons()
            .iter()
            .filter(|b| b.kind == BuiltinKind::Extension)
        {
            if builtin.id == "memory" {
                continue;
            }
            assert_eq!(
                icons.extensions.get(builtin.id),
                Some(&builtin.icon),
                "{}",
                builtin.id
            );
        }
        assert!(!icons.extensions.contains_key("memory"));
        assert_eq!(icons.extensions["lab-tools"], icon_of(READS));
    }

    /// The market lists an extension under the id it has now; a copy installed under the id it had
    /// before its rename (`config/extension_renames.json`), in either spelling, still finds it.
    #[test]
    fn an_extension_installed_under_its_old_id_finds_its_listing() {
        let root = tempfile::tempdir().unwrap();
        let old = &renamed().from;
        let spellings = [old.to_uppercase(), old.clone()];
        let inputs = Inputs {
            extensions: spellings
                .iter()
                .enumerate()
                .map(|(i, registry_id)| ExtensionItem {
                    key: format!("old-{i}"),
                    install_dir: Some(folder_with(root.path(), &format!("old-{i}"), None)),
                    registry_id: Some(registry_id.clone()),
                    ..Default::default()
                })
                .collect(),
            market: Some(market()),
            ..Default::default()
        };
        let icons = collect_with(&inputs, later(), &IconCache::default());
        assert_eq!(
            icons.extensions["old-0"],
            icon_of(NOTEBOOK),
            "{}",
            spellings[0]
        );
        assert_eq!(
            icons.extensions["old-1"],
            icon_of(NOTEBOOK),
            "{}",
            spellings[1]
        );
    }

    #[test]
    fn biorouters_own_skills_and_the_knowledge_bundle_wear_their_icons() {
        let inputs = Inputs {
            skills: vec![SkillItem {
                name: "about-biorouter".into(),
                directory: PathBuf::from("/nonexistent"),
                builtin: true,
                ..Default::default()
            }],
            bundles: vec![BundleItem {
                name: crate::agents::skills_extension::KNOWLEDGE_BUNDLE.into(),
                directory: PathBuf::from("/nonexistent"),
                builtin: true,
                ..Default::default()
            }],
            market: Some(market()),
            ..Default::default()
        };
        let icons = collect_with(&inputs, later(), &IconCache::default());
        assert_eq!(
            Some(&icons.skills["about-biorouter"]),
            builtin_icon(BuiltinKind::Skill, "about-biorouter")
        );
        assert_eq!(
            Some(&icons.bundles["knowledge-bases"]),
            builtin_icon(BuiltinKind::Skill, "knowledge-bases")
        );
    }

    #[test]
    fn workflows_and_applications_read_their_own_icons() {
        let root = tempfile::tempdir().unwrap();
        let indented: String = READS.lines().map(|l| format!("  {l}\n")).collect();
        let with = root.path().join("with.yaml");
        std::fs::write(&with, format!("title: With\nicon: |\n{indented}")).unwrap();
        let flat = root.path().join("flat.yaml");
        std::fs::write(&flat, "title: Flat\nicon: <svg/>\n").unwrap();
        let json = root.path().join("with.json");
        std::fs::write(
            &json,
            format!("{{\"title\": \"J\", \"icon\": {:?}}}", READS),
        )
        .unwrap();
        let inputs = Inputs {
            workflows: vec![
                WorkflowItem {
                    id: "w1".into(),
                    path: with,
                },
                WorkflowItem {
                    id: "w2".into(),
                    path: flat,
                },
                WorkflowItem {
                    id: "w3".into(),
                    path: json,
                },
            ],
            applications: vec![
                ApplicationItem {
                    id: "plate-map".into(),
                    folder: folder_with(root.path(), "plate-map", Some(NOTEBOOK)),
                },
                ApplicationItem {
                    id: "plain".into(),
                    folder: folder_with(root.path(), "plain", None),
                },
            ],
            market: Some(market()),
            ..Default::default()
        };
        let icons = collect_with(&inputs, later(), &IconCache::default());
        assert_eq!(icons.workflows.keys().collect::<Vec<_>>(), ["w1"]);
        assert_eq!(icons.workflows["w1"], icon_of(READS));
        assert_eq!(icons.applications.keys().collect::<Vec<_>>(), ["plate-map"]);
        assert_eq!(icons.applications["plate-map"], icon_of(NOTEBOOK));
    }

    #[test]
    fn what_the_budget_does_not_reach_is_pending_and_never_a_fallback() {
        let root = tempfile::tempdir().unwrap();
        let inputs = Inputs {
            skills: (0..3)
                .map(|i| SkillItem {
                    name: format!("s{i}"),
                    directory: folder_with(root.path(), &format!("s{i}"), Some(READS)),
                    registry_id: Some("listed".into()),
                    ..Default::default()
                })
                .collect(),
            market: Some(market()),
            ..Default::default()
        };
        // Past the deadline: nothing is read, nothing is served from the market in its place.
        let late = collect_with(&inputs, Instant::now(), &IconCache::default());
        assert!(late.pending);
        assert!(late.skills.is_empty(), "{:?}", late.skills.keys());
        // The market's map not read yet: a BAAM item without its own file waits for it.
        let waiting = Inputs {
            skills: vec![SkillItem {
                name: "from-market".into(),
                directory: folder_with(root.path(), "from-market", None),
                registry_id: Some("listed".into()),
                ..Default::default()
            }],
            market: None,
            ..Default::default()
        };
        let early = collect_with(&waiting, later(), &IconCache::default());
        assert!(early.pending);
        assert!(early.skills.is_empty());
        assert!(early.market.is_empty());
        let full = collect_with(&inputs, later(), &IconCache::default());
        assert!(!full.pending);
        assert_eq!(full.skills.len(), 3);
        assert_ne!(full.revision, late.revision);
        assert_eq!(
            full.revision,
            collect_with(&inputs, later(), &IconCache::default()).revision
        );
    }

    /// The schema the API documents is the shape the route serves: every icon this reader can give,
    /// built-in and market, reads back through it unchanged.
    #[test]
    fn the_documented_schema_is_the_served_shape() {
        let mut icons: Vec<Icon> = builtin_icons().iter().map(|b| b.icon.clone()).collect();
        icons.extend(MarketIcons::embedded().unwrap().icons.into_values());
        icons.push(icon_of(READS));
        assert!(icons.len() > 200);
        for icon in icons {
            let served = serde_json::to_value(&icon).unwrap();
            let documented: PackageIcon = serde_json::from_value(served.clone())
                .unwrap_or_else(|e| panic!("{served} is not a PackageIcon: {e}"));
            assert_eq!(serde_json::to_value(documented).unwrap(), served);
        }
        // The answer's fields are the documented ones, and `pending` is absent unless true.
        let (_, schema) = <PackageIcons as utoipa::ToSchema>::schema();
        let schema = serde_json::to_value(schema).unwrap();
        let documented: BTreeSet<String> = schema["properties"]
            .as_object()
            .expect("the schema lists its properties")
            .keys()
            .cloned()
            .collect();
        let served = |icons: PackageIcons| -> BTreeSet<String> {
            serde_json::to_value(icons)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect()
        };
        assert_eq!(documented.len(), 8, "{documented:?}");
        let waiting = served(PackageIcons {
            pending: true,
            ..Default::default()
        });
        assert_eq!(waiting, documented);
        let mut settled = documented.clone();
        assert!(settled.remove("pending"), "{documented:?}");
        assert_eq!(
            served(PackageIcons::default()),
            settled,
            "pending is absent unless true"
        );
    }
}
