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
        })
    }

    /// The catalog version floor declared for an extension id.
    pub fn min_biorouter(&self, id: &str) -> Option<&semver::Version> {
        self.extensions.get(id)?.min_biorouter.as_ref()
    }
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
        },
        None => DeclarationsLoad {
            declarations: Arc::clone(embedded),
            source: MarketplaceCatalogSource::Embedded,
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
            source,
        },
        Err(refusal) => {
            tracing::error!("the embedded declarations.json is not loaded: {refusal}");
            DeclarationsLoad {
                declarations: Arc::new(Declarations::default()),
                source: MarketplaceCatalogSource::Embedded,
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
    if let Some(current) = LOADED
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
    {
        return Arc::clone(&current.declarations);
    }
    let first = first_use_from(&Paths::in_state_dir(LAST_GOOD_SUBPATH), &EMBEDDED);
    let mut slot = LOADED
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Another thread may have installed a document meanwhile; it stands.
    Arc::clone(&slot.get_or_insert(first).declarations)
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
