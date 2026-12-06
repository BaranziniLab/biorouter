//! The declarations channel: item data a released app needs from the catalog,
//! published beside `registry.json` as `declarations.json`.
//!
//! `registry.json` cannot grow a field: registry v2 is parsed with
//! `deny_unknown_fields` (`crate::marketplace`), so one new key there makes
//! every released app reject the live registry. Three fields travel here
//! instead, each with its own accessor below:
//!
//! - `extensions.<id>.min_biorouter`, the catalog version floor
//!   ([`min_biorouter`]). It comes from the loaded document and is used only to
//!   refuse before download; the bundle's own manifest check stays
//!   authoritative.
//! - `tool_kinds`, which tools of an exact extension version only read
//!   ([`tool_kind_rows`]). Rows come from the embedded copy and the loaded
//!   document; the caller adds the install snapshot.
//! - `credentials`, credential stores and token commands
//!   ([`credential_rows`]), parsed by the guard's own parser
//!   (`biorouter_mcp::secret_guard::declared`) so the two crates cannot
//!   disagree. Each load that stands is declared to the guard of this process
//!   ([`refresh`] calls `declared::declare_credentials`), whose set in force is
//!   the embedded rows, the last good copy and every row declared since, and
//!   only grows while the process runs. The guard reads each row's stores; a
//!   token command is parsed with its row and refuses nothing. So a row added
//!   live applies from the next tool call, a row later removed from the
//!   catalog keeps applying until the process ends (the next process starts
//!   from the copies on disk), and a row that shipped in a release is never
//!   lost before the next release.
//! - `skills`, the release of every BAAM skill: its version, the SHA-256 of
//!   its one release asset, its kind, its status and, for a superseded skill,
//!   what replaces it ([`skill_release`]). The address is never read from the
//!   document: it is derived from the id ([`skill_release_address`]), and a
//!   row naming any other address is dropped. The skill update engine
//!   (`agents::skill_package::update`) acts only on a live copy it fetched in
//!   the last 25 hours ([`current_load`]); a last good or embedded copy is shown
//!   but never acted on. A malformed `skills` value drops the skill rows and
//!   nothing else, so the credential rows never depend on it.
//!
//! The reader is tolerant where the registry is strict. Unknown fields are
//! ignored; a row whose known fields fail the floors is dropped alone and
//! logged once; a `format` above 1 refuses the document, so the last good copy
//! stands. The loaded document is the live one if it parses, else the last
//! good copy, else the embedded one. A process that has loaded nothing reads
//! the last good copy once, synchronously and with a bound, at first use, and
//! falls back to the embedded copy. The daemon starts one background fetch
//! when it starts ([`spawn_refresh`]), and `load_marketplace_catalog` fetches
//! it beside the registry; no request path waits on the network for it.
//!
//! The floors are held identical to the BAAM build check by the shared case
//! table, `landing/scripts/lib/declarations-cases.json`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::SystemTime;

use biorouter_mcp::secret_guard::declared::{self, CredentialRow, DocumentRefusal};
use serde_json::{Map, Value};

use crate::config::paths::Paths;
use crate::marketplace::{
    load_sibling_document, read_last_good, MarketplaceCatalogSource, RegistryFetcher,
    ReqwestRegistryFetcher, UnreachableFetcher,
};

pub use declared::{EMBEDDED_DECLARATIONS, LAST_GOOD_SUBPATH, MAX_DECLARATIONS_BYTES};

/// Where the BAAM page publishes the declarations, beside `registry.json`.
pub const DECLARATIONS_URL: &str = "https://biorouter.ucsf.edu/declarations.json";
pub const MAX_TOOLS_PER_ROW: usize = 512;
pub const MAX_TOOL_NAME_CHARS: usize = 128;
pub const MAX_EXACT_VERSION_CHARS: usize = 64;
pub const MAX_SKILL_ROWS: usize = 4096;
pub const MAX_COMPONENTS_PER_BUNDLE: usize = 512;
/// Where every BAAM skill release lives. The tag is `skill-<id>` and the asset
/// `<id>.zip`; nothing else is ever downloaded as a BAAM skill update.
pub const SKILL_RELEASES: &str =
    "https://github.com/BaranziniLab/biorouter-skills/releases/download";

/// What a tool does, as a tool kinds row declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolKind {
    Read,
    Consequential,
}

/// The tool kinds of one exact extension version. A `read` holds only for
/// that version and that bundle digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolKindRow {
    pub id: String,
    pub version: String,
    pub bundle_sha256: Option<String>,
    pub tools: BTreeMap<String, ToolKind>,
}

/// Whether a BAAM skill release is one skill or a bundle of several.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillReleaseKind {
    Skill,
    Bundle,
}

/// Where a BAAM skill stands in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillReleaseStatus {
    Active,
    Superseded,
    Retired,
}

/// What replaces a superseded skill: another BAAM skill, or a skill Biorouter
/// ships (`builtin:<name>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillReplacement {
    Catalog(String),
    Builtin(String),
}

impl SkillReplacement {
    /// The form the document writes it in.
    pub fn as_declared(&self) -> String {
        match self {
            Self::Catalog(id) => id.clone(),
            Self::Builtin(name) => format!("builtin:{name}"),
        }
    }
}

/// One BAAM skill release, as the declarations document states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRelease {
    pub id: String,
    pub version: semver::Version,
    /// The SHA-256 of the asset at [`skill_release_address`], lowercase hex.
    pub sha256: String,
    pub kind: SkillReleaseKind,
    pub status: SkillReleaseStatus,
    /// Set only while `status` is [`SkillReleaseStatus::Superseded`].
    pub replacement: Option<SkillReplacement>,
    /// A bundle's component names, sorted; empty for a skill.
    pub components: Vec<String>,
}

impl SkillRelease {
    /// The one address this release is downloaded from.
    pub fn address(&self) -> String {
        skill_release_address(&self.id)
    }
}

/// A BAAM skill id: the catalog id rule.
pub fn is_skill_release_id(id: &str) -> bool {
    declared::is_catalog_id(id)
}

/// The one address a BAAM skill's release asset is downloaded from, built from
/// the id alone. `landing/scripts/lib/declarations.mjs` builds the same string
/// and the shared case table holds the two together.
pub fn skill_release_address(id: &str) -> String {
    format!("{SKILL_RELEASES}/skill-{id}/{id}.zip")
}

/// What the catalog declares about one extension id.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtensionDeclaration {
    pub min_biorouter: Option<semver::Version>,
}

/// One declarations document, every row that passed the floors.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Declarations {
    pub extensions: BTreeMap<String, ExtensionDeclaration>,
    pub tool_kinds: Vec<ToolKindRow>,
    pub credentials: Vec<CredentialRow>,
    pub skills: BTreeMap<String, SkillRelease>,
}

impl Declarations {
    /// Parse a document. A document the app cannot load at all (too large, not
    /// JSON, a newer format, a known field of the wrong type) is an error, so
    /// the caller keeps what it had; a bad row is dropped on its own.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, DocumentRefusal> {
        let document = declared::parse_document(bytes)?;
        Ok(Self {
            extensions: extension_entries(&document),
            tool_kinds: tool_kind_rows_of(&document),
            credentials: declared::credential_rows(&document),
            skills: skill_rows_of(&document),
        })
    }

    /// The catalog version floor declared for an extension id.
    pub fn min_biorouter(&self, id: &str) -> Option<&semver::Version> {
        self.extensions.get(id)?.min_biorouter.as_ref()
    }

    /// The release declared for a BAAM skill id.
    pub fn skill_release(&self, id: &str) -> Option<&SkillRelease> {
        self.skills.get(id)
    }
}

fn skill_rows_of(document: &Map<String, Value>) -> BTreeMap<String, SkillRelease> {
    let Some(value) = document.get("skills") else {
        return BTreeMap::new();
    };
    let Value::Object(rows) = value else {
        declared::log_dropped_once("skills", "*", "skills");
        return BTreeMap::new();
    };
    if rows.len() > MAX_SKILL_ROWS {
        declared::log_dropped_once("skills", "*", "skill_rows");
        return BTreeMap::new();
    }
    let mut kept: BTreeMap<String, SkillRelease> = rows
        .iter()
        .filter_map(|(id, row)| match skill_row(id, row) {
            Ok(release) => Some((id.clone(), release)),
            Err(reason) => {
                declared::log_dropped_once("skills", id, reason);
                None
            }
        })
        .collect();
    // A replacement must be something a person can switch to: an active row of
    // this same document, or a skill Biorouter ships. Anything else reads as
    // retired, so the skill stays installed and nothing is switched.
    let active: std::collections::BTreeSet<String> = kept
        .values()
        .filter(|release| release.status == SkillReleaseStatus::Active)
        .map(|release| release.id.clone())
        .collect();
    for release in kept.values_mut() {
        if let Some(SkillReplacement::Catalog(target)) = &release.replacement {
            if !active.contains(target) {
                declared::log_dropped_once("skills", &release.id, "replacement-target");
                release.status = SkillReleaseStatus::Retired;
                release.replacement = None;
            }
        }
    }
    kept
}

fn skill_replacement(value: &str) -> Option<SkillReplacement> {
    match value.strip_prefix("builtin:") {
        Some(name) if declared::is_catalog_id(name) => {
            Some(SkillReplacement::Builtin(name.to_owned()))
        }
        Some(_) => None,
        None if declared::is_catalog_id(value) => Some(SkillReplacement::Catalog(value.to_owned())),
        None => None,
    }
}

/// One `skills` row, judged in the case table's order: id, entry, version,
/// sha256, kind, status, replacement, components, download. Unknown fields are
/// ignored.
pub fn skill_row(id: &str, value: &Value) -> Result<SkillRelease, &'static str> {
    if !declared::is_catalog_id(id) {
        return Err("id");
    }
    let Value::Object(row) = value else {
        return Err("entry");
    };
    let version = match row.get("version") {
        Some(Value::String(version)) if is_plain_version(version) => {
            semver::Version::parse(version).map_err(|_| "version")?
        }
        _ => return Err("version"),
    };
    let sha256 = match row.get("sha256") {
        Some(Value::String(digest)) if is_sha256(digest) => digest.clone(),
        _ => return Err("sha256"),
    };
    let kind = match row.get("kind").and_then(Value::as_str) {
        Some("skill") => SkillReleaseKind::Skill,
        Some("bundle") => SkillReleaseKind::Bundle,
        _ => return Err("kind"),
    };
    let status = match row.get("status").and_then(Value::as_str) {
        Some("active") => SkillReleaseStatus::Active,
        Some("superseded") => SkillReleaseStatus::Superseded,
        Some("retired") => SkillReleaseStatus::Retired,
        _ => return Err("status"),
    };
    let replacement = match (status, row.get("replacement")) {
        (SkillReleaseStatus::Superseded, Some(Value::String(target))) if target != id => {
            Some(skill_replacement(target).ok_or("replacement")?)
        }
        (SkillReleaseStatus::Superseded, _) => return Err("replacement"),
        (_, None) => None,
        (_, Some(_)) => return Err("replacement"),
    };
    let components = match (kind, row.get("components")) {
        (SkillReleaseKind::Bundle, Some(Value::Array(names)))
            if names.len() <= MAX_COMPONENTS_PER_BUNDLE =>
        {
            let mut out = Vec::with_capacity(names.len());
            for name in names {
                match name.as_str() {
                    Some(name) if declared::is_catalog_id(name) => out.push(name.to_owned()),
                    _ => return Err("components"),
                }
            }
            out.sort();
            out.dedup();
            out
        }
        (SkillReleaseKind::Bundle, _) => return Err("components"),
        (SkillReleaseKind::Skill, None) => Vec::new(),
        (SkillReleaseKind::Skill, Some(_)) => return Err("components"),
    };
    match row.get("download") {
        None => {}
        Some(Value::String(address)) if *address == skill_release_address(id) => {}
        Some(_) => return Err("download"),
    }
    Ok(SkillRelease {
        id: id.to_owned(),
        version,
        sha256,
        kind,
        status,
        replacement,
        components,
    })
}

fn extension_entries(document: &Map<String, Value>) -> BTreeMap<String, ExtensionDeclaration> {
    let Some(Value::Object(entries)) = document.get("extensions") else {
        return BTreeMap::new();
    };
    entries
        .iter()
        .filter_map(|(id, entry)| match extension_entry(id, entry) {
            Ok(declaration) => Some((id.clone(), declaration)),
            Err(reason) => {
                declared::log_dropped_once("extensions", id, reason);
                None
            }
        })
        .collect()
}

/// One `extensions` entry, judged in the case table's order: id, entry,
/// min_biorouter. Unknown fields are ignored.
pub fn extension_entry(id: &str, entry: &Value) -> Result<ExtensionDeclaration, &'static str> {
    if !declared::is_catalog_id(id) {
        return Err("id");
    }
    let Value::Object(entry) = entry else {
        return Err("entry");
    };
    let min_biorouter = match entry.get("min_biorouter") {
        None => None,
        Some(Value::String(version)) if is_plain_version(version) => {
            Some(semver::Version::parse(version).map_err(|_| "min_biorouter")?)
        }
        Some(_) => return Err("min_biorouter"),
    };
    Ok(ExtensionDeclaration { min_biorouter })
}

fn tool_kind_rows_of(document: &Map<String, Value>) -> Vec<ToolKindRow> {
    let Some(Value::Array(rows)) = document.get("tool_kinds") else {
        return Vec::new();
    };
    rows.iter()
        .enumerate()
        .filter_map(|(index, value)| match tool_kind_row(value) {
            Ok(row) => Some(row),
            Err(reason) => {
                declared::log_dropped_once("tool_kinds", &declared::row_key(value, index), reason);
                None
            }
        })
        .collect()
}

/// One tool kinds row, judged in the case table's order: row, id, version,
/// tools, bundle_sha256. Unknown fields are ignored.
pub fn tool_kind_row(value: &Value) -> Result<ToolKindRow, &'static str> {
    let Value::Object(row) = value else {
        return Err("row");
    };
    let id = match row.get("id") {
        Some(Value::String(id)) if declared::is_catalog_id(id) => id.clone(),
        _ => return Err("id"),
    };
    let version = match row.get("version") {
        Some(Value::String(version)) if is_exact_version(version) => version.clone(),
        _ => return Err("version"),
    };
    let Some(Value::Object(entries)) = row.get("tools") else {
        return Err("tools");
    };
    if entries.is_empty() || entries.len() > MAX_TOOLS_PER_ROW {
        return Err("tools");
    }
    let mut tools = BTreeMap::new();
    for (name, kind) in entries {
        if !is_tool_name(name) {
            return Err("tools");
        }
        let kind = match kind.as_str() {
            Some("read") => ToolKind::Read,
            Some("consequential") => ToolKind::Consequential,
            _ => return Err("tools"),
        };
        tools.insert(name.clone(), kind);
    }
    let bundle_sha256 = match row.get("bundle_sha256") {
        None => None,
        Some(Value::String(digest)) if is_sha256(digest) => Some(digest.clone()),
        Some(_) => return Err("bundle_sha256"),
    };
    if bundle_sha256.is_none() && tools.values().any(|kind| *kind == ToolKind::Read) {
        return Err("bundle_sha256");
    }
    Ok(ToolKindRow {
        id,
        version,
        bundle_sha256,
        tools,
    })
}

/// A tool name: 1 to 128 characters of `[A-Za-z0-9._-]`, starting with a
/// letter or digit, and no `__` (the separator between an extension's key and
/// its tool's name).
fn is_tool_name(name: &str) -> bool {
    name.len() <= MAX_TOOL_NAME_CHARS
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !name.contains("__")
}

fn is_sha256(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// One numeric part of a plain version: `0`, or 1 to 9 digits with no
/// leading zero.
fn is_number_part(part: &str) -> bool {
    part == "0"
        || (!part.is_empty()
            && part.len() <= 9
            && !part.starts_with('0')
            && part.bytes().all(|b| b.is_ascii_digit()))
}

/// `MAJOR.MINOR.PATCH`, each part 1 to 9 digits with no leading zero, no
/// prefix, no pre-release and no build: the form `min_biorouter` takes.
pub fn is_plain_version(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| is_number_part(part))
}

fn is_identifier(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// An exact semantic version: a plain version, then an optional pre-release
/// (`-` and dot-separated identifiers, a numeric one with no leading zero) and
/// an optional build (`+` and dot-separated identifiers), at most 64
/// characters. The form a tool kinds row names its version in.
pub fn is_exact_version(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_EXACT_VERSION_CHARS {
        return false;
    }
    let (rest, build) = match value.split_once('+') {
        Some((rest, build)) => (rest, Some(build)),
        None => (value, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    if !is_plain_version(core) {
        return false;
    }
    if let Some(pre) = pre {
        let ids: Vec<&str> = pre.split('.').collect();
        if !ids.iter().all(|id| is_identifier(id)) {
            return false;
        }
        if ids
            .iter()
            .any(|id| id.len() > 1 && id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit()))
        {
            return false;
        }
    }
    build.is_none_or(|build| build.split('.').all(is_identifier))
}

// ---- Loading ----------------------------------------------------------------

/// A loaded document and where it came from.
#[derive(Debug, Clone)]
pub struct DeclarationsLoad {
    pub declarations: Arc<Declarations>,
    pub source: MarketplaceCatalogSource,
    /// When a live copy was fetched; `None` for a last good or embedded copy.
    pub fetched_at: Option<SystemTime>,
}

impl DeclarationsLoad {
    /// A live copy fetched no longer than `within` ago: the only copy the skill
    /// update engine acts on.
    pub fn is_live_within(&self, within: std::time::Duration) -> bool {
        self.source == MarketplaceCatalogSource::Live
            && self.fetched_at.is_some_and(|at| {
                SystemTime::now()
                    .duration_since(at)
                    .map(|age| age <= within)
                    // A fetch time in the future means the clock moved back;
                    // the copy is still the one just fetched.
                    .unwrap_or(true)
            })
    }
}

/// The copy this release embeds, parsed once.
static EMBEDDED: LazyLock<Arc<Declarations>> = LazyLock::new(|| {
    Arc::new(
        Declarations::from_bytes(EMBEDDED_DECLARATIONS).unwrap_or_else(|refusal| {
            tracing::error!("the embedded declarations.json is not loaded: {refusal}");
            Declarations::default()
        }),
    )
});

/// The loaded document, once anything loaded one.
static LOADED: RwLock<Option<DeclarationsLoad>> = RwLock::new(None);

/// The copy a process that has loaded nothing uses: the last good copy, read
/// once synchronously with a bound, else the embedded one. Never the network.
fn first_use_from(cache_path: &Path, embedded: &Arc<Declarations>) -> DeclarationsLoad {
    match read_last_good(cache_path, MAX_DECLARATIONS_BYTES, Declarations::from_bytes) {
        Some(declarations) => DeclarationsLoad {
            declarations: Arc::new(declarations),
            source: MarketplaceCatalogSource::LastGood,
            fetched_at: None,
        },
        None => DeclarationsLoad {
            declarations: Arc::clone(embedded),
            source: MarketplaceCatalogSource::Embedded,
            fetched_at: None,
        },
    }
}

/// The live copy if it parses, else the last good copy, else the embedded one.
async fn load_with(
    fetcher: &dyn RegistryFetcher,
    cache_path: &Path,
    embedded: &[u8],
) -> DeclarationsLoad {
    match load_sibling_document(
        fetcher,
        cache_path,
        MAX_DECLARATIONS_BYTES,
        embedded,
        Declarations::from_bytes,
    )
    .await
    {
        Ok((declarations, source)) => DeclarationsLoad {
            declarations: Arc::new(declarations),
            fetched_at: (source == MarketplaceCatalogSource::Live).then(SystemTime::now),
            source,
        },
        Err(refusal) => {
            tracing::error!("the embedded declarations.json is not loaded: {refusal}");
            DeclarationsLoad {
                declarations: Arc::new(Declarations::default()),
                source: MarketplaceCatalogSource::Embedded,
                fetched_at: None,
            }
        }
    }
}

/// Make `load` the loaded document, unless a live copy already stands and
/// this one is not live: a failed refresh never steps back from a live copy.
/// Returns the document that stands.
fn install(load: DeclarationsLoad) -> DeclarationsLoad {
    let mut slot = LOADED
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let keep = slot.as_ref().is_some_and(|current| {
        current.source == MarketplaceCatalogSource::Live
            && load.source != MarketplaceCatalogSource::Live
    });
    if !keep {
        *slot = Some(load);
    }
    slot.clone().expect("a document was just installed or kept")
}

/// The loaded document, reading the last good copy once at first use.
fn loaded() -> Arc<Declarations> {
    current_load().declarations
}

/// The loaded document with where it came from and when a live copy was
/// fetched, reading the last good copy once at first use.
pub fn current_load() -> DeclarationsLoad {
    if let Some(current) = LOADED
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
    {
        return current.clone();
    }
    let first = first_use_from(&Paths::in_state_dir(LAST_GOOD_SUBPATH), &EMBEDDED);
    let mut slot = LOADED
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Another thread may have installed a document meanwhile; it stands.
    slot.get_or_insert(first).clone()
}

/// Set once the first [`refresh`] of this process has finished, whatever it
/// found, so a caller started beside the daemon can reuse that fetch.
static FIRST_REFRESH: LazyLock<tokio::sync::watch::Sender<bool>> =
    LazyLock::new(|| tokio::sync::watch::channel(false).0);

/// Wait until the first [`refresh`] of this process has finished.
pub async fn first_refresh_done() {
    let mut seen = FIRST_REFRESH.subscribe();
    // An error means the sender is gone, which a static never is.
    let _ = seen.wait_for(|done| *done).await;
}

/// Fetch the published document once, make it the loaded one, and declare
/// its credential rows to the secret guard. Returns where the document that
/// now stands came from.
pub async fn refresh() -> MarketplaceCatalogSource {
    let cache = Paths::in_state_dir(LAST_GOOD_SUBPATH);
    let load = match ReqwestRegistryFetcher::new(DECLARATIONS_URL, MAX_DECLARATIONS_BYTES) {
        Ok(fetcher) => load_with(&fetcher, &cache, EMBEDDED_DECLARATIONS).await,
        // No HTTP client at all: still the last good copy or the embedded one.
        Err(_) => load_with(&UnreachableFetcher, &cache, EMBEDDED_DECLARATIONS).await,
    };
    let standing = install(load);
    declare_loaded(&standing);
    FIRST_REFRESH.send_replace(true);
    standing.source
}

/// Declare a load's credential rows to this process's secret guard, which
/// adds each one the floors accept to the set it applies and rebuilds the
/// guards it has cached. Its set only grows while the process runs.
fn declare_loaded(load: &DeclarationsLoad) {
    declared::declare_credentials(&load.declarations.credentials);
}

/// One background fetch, for the daemon to start as it starts, off every
/// request path.
pub fn spawn_refresh() {
    tokio::spawn(async {
        let source = refresh().await;
        tracing::debug!(?source, "declarations.json loaded");
    });
}

// ---- One accessor per field --------------------------------------------------

/// The catalog version floor declared for an extension id, from the loaded
/// document. Used only to refuse before download.
pub fn min_biorouter(id: &str) -> Option<semver::Version> {
    loaded().min_biorouter(id).cloned()
}

/// The release declared for a BAAM skill id, from the loaded document.
pub fn skill_release(id: &str) -> Option<SkillRelease> {
    loaded().skill_release(id).cloned()
}

/// The tool kinds rows of the embedded copy and of the loaded document, kept
/// apart so the caller can apply its own merge with the install snapshot.
#[derive(Debug, Clone)]
pub struct ToolKindRows {
    pub embedded: Vec<ToolKindRow>,
    pub loaded: Vec<ToolKindRow>,
}

pub fn tool_kind_rows() -> ToolKindRows {
    ToolKindRows {
        embedded: EMBEDDED.tool_kinds.clone(),
        loaded: loaded().tool_kinds.clone(),
    }
}

/// The declared credential rows of the documents: every row the release
/// embedded, plus every row of the loaded document. The guard applies their
/// stores beside its compiled pattern table, with the last good copy and
/// every row declared earlier in this process (`declared::current`).
pub fn credential_rows() -> Vec<CredentialRow> {
    merged_credential_rows(declared::embedded_credential_rows(), &loaded())
}

fn merged_credential_rows(embedded: &[CredentialRow], loaded: &Declarations) -> Vec<CredentialRow> {
    let mut rows = embedded.to_vec();
    for row in &loaded.credentials {
        if !rows.contains(row) {
            rows.push(row.clone());
        }
    }
    rows
}

#[cfg(test)]
mod tests;
