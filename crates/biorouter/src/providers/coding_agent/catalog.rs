//! The model list a coding-agent CLI offers, shared by every picker.
//!
//! The vendor CLI is the authority on which models an account may use: Codex
//! answers `model/list` from its app server, and the list moves with the CLI's
//! version and with the account. Biorouter used to answer from a table in the
//! source, which went stale the day a vendor shipped a model. This module reads
//! the CLI's own answer once and shares it.
//!
//! It knows nothing about either vendor. A provider passes a [`CatalogQuery`]
//! (which binary, which profile, its own default and its bundled list) and a
//! reader that produces a [`ReaderOutcome`]; this module decides when the reader
//! runs and what a caller gets while it does.
//!
//! **The key.** [`CatalogKey`] is the canonical path of the binary plus its
//! [`BinaryStamp`] (size, modification time, and on Unix the device, inode and
//! status-change time, on Windows the creation time), read with `stat` on every
//! read. Measured before this was written (2026-12-05, throwaway installs): an
//! in-place `npm install -g` of a newer Codex or Claude Code changed the inode,
//! size and times of the resolved file, and a symlink swap changed the canonical
//! path. Every read ALSO asks the CLI for its `--version` line
//! ([`super::discovery::version_line`], 2 s bound) and compares it as opaque
//! text, because the resolved Codex file is a Node shim and the native binary it
//! runs lives in another package. A version request that fails is "cannot
//! tell", and the key alone decides.
//!
//! **What a read returns** ([`read`]):
//!
//! | the read finds | result |
//! |---|---|
//! | an entry for this key and version line, under [`FRESH_FOR`] old | `cached` at once, with `refreshing` during a manual refresh and `did_not_answer` after a failed check |
//! | the same, older | `cached` at once, `refreshing`, one refresh behind it |
//! | no entry for this key or line | joins or starts the refresh and waits up to the caller's bound (3 s for pickers, 15 s otherwise); in time `live`, else `previous` or `bundled` with reason `refreshing` |
//! | the refresh failed or came back empty | `previous`, else `bundled`, reason `did_not_answer` |
//! | the refresh found the CLI signed out | `previous`, else `bundled`, reason `signed_out`; never stored |
//! | a refresh for this key and line did not list, under [`NOT_LISTED_FOR`] ago | that same answer, at once, with no refresh started (the version request still runs) |
//!
//! **A refresh that did not list is remembered.** Signed out, refused or failed
//! leaves no list to store, so without a memory every read and every status
//! poll would start another child: a CLI with no `model/list`, or one that
//! stays silent, is never current, and a stale entry whose account signed out
//! would be refreshed on every read and still served as signed in. So the last
//! such outcome is kept in memory (never on disk) per key and version line for
//! [`NOT_LISTED_FOR`], and reads inside that window answer from it. Signed out
//! and refused also mark the entry stale, so it is served as `previous` with
//! the reason, never as `cached`. A forced refresh, a listing, a turn's own
//! list, an update, a failed turn ([`invalidate_for`]) and a sign-in the status
//! probe saw after it ([`observed_signed_in`]) each end it.
//!
//! **Single flight.** One version request and one refresh per key at a time,
//! each in its own task, so eight concurrent pickers spawn one child and a
//! caller that stops waiting does not cancel the refresh.
//!
//! **Disk copy.** The last signed-in entry per provider and profile is kept at
//! `<state>/provider-catalogs/coding-agents/<provider>.json` (a profile as
//! `<provider>_at_<profile id>.json`), so a fresh daemon or a `biorouter
//! configure` process starts from it and validates it like any other entry. It
//! holds the key, the version line, when it was read and the model rows: never
//! anything about the account.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use futures::future::{BoxFuture, FutureExt, Shared};
use serde::{Deserialize, Serialize};

use super::discovery::{self, CodingAgentKind};

/// The longest a picker or the catalog route waits for a refresh before it
/// shows the previous or bundled list.
pub const PICKER_WAIT: Duration = Duration::from_secs(3);
/// The whole of one refresh: the sign-in probe plus the vendor's listing.
pub const REFRESH_BOUND: Duration = Duration::from_secs(15);
/// How long a validated entry is served without a refresh behind it. Covers
/// account-side changes that need no CLI update.
pub const FRESH_FOR: Duration = Duration::from_secs(15 * 60);
/// How long a refresh that did not list (signed out, refused, failed) answers
/// for its key and version line before the CLI is asked again.
pub const NOT_LISTED_FOR: Duration = Duration::from_secs(60);
/// The bound on one `--version` request (measured 0.01 to 0.12 s).
#[cfg(not(test))]
pub const VERSION_BOUND: Duration = Duration::from_secs(2);
/// Unit tests start hundreds of fake CLIs at once on a loaded machine, where a
/// fake's `--version` has missed 2 s; no test relies on this bound firing.
#[cfg(test)]
pub const VERSION_BOUND: Duration = Duration::from_secs(10);

const DISK_FORMAT: u32 = 1;
const DISK_FOLDER: &str = "provider-catalogs/coding-agents";

tokio::task_local! {
    static WAIT_BOUND: Duration;
    static FORCE_REFRESH: bool;
}

/// Run `future` with reads that wait at most [`PICKER_WAIT`] for a refresh.
///
/// Picker routes wrap their provider call in it; `biorouter configure` and the
/// update action do not, and wait for the refresh's own bound.
pub async fn with_picker_wait<F: Future>(future: F) -> F::Output {
    WAIT_BOUND.scope(PICKER_WAIT, future).await
}

/// Run `future` with reads that wait at most `bound`. A test seam.
#[doc(hidden)]
pub async fn with_wait<F: Future>(bound: Duration, future: F) -> F::Output {
    WAIT_BOUND.scope(bound, future).await
}

/// Run `future` with reads that ask the CLI again even when the entry for
/// this binary and version is fresh. The catalog route's `?refresh=true`, a
/// person's explicit request; a refresh already running is joined.
pub async fn with_forced_refresh<F: Future>(future: F) -> F::Output {
    FORCE_REFRESH.scope(true, future).await
}

fn forced_refresh() -> bool {
    FORCE_REFRESH.try_with(|forced| *forced).unwrap_or(false)
}

fn wait_bound() -> Duration {
    WAIT_BOUND.try_with(|bound| *bound).unwrap_or(REFRESH_BOUND)
}

/// What `stat` says about the resolved binary. No spawn.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryStamp {
    pub size: u64,
    #[serde(default)]
    pub modified: Option<(u64, u32)>,
    #[serde(default)]
    pub device: Option<u64>,
    #[serde(default)]
    pub inode: Option<u64>,
    /// Status-change time on Unix, seconds and nanoseconds.
    #[serde(default)]
    pub changed: Option<(i64, i64)>,
    /// Creation time on Windows.
    #[serde(default)]
    pub created: Option<(u64, u32)>,
}

fn since_epoch(time: std::io::Result<SystemTime>) -> Option<(u64, u32)> {
    let time = time.ok()?;
    let since = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some((since.as_secs(), since.subsec_nanos()))
}

impl BinaryStamp {
    pub fn read(path: &Path) -> std::io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        #[cfg(unix)]
        let (device, inode, changed) = {
            use std::os::unix::fs::MetadataExt;
            (
                Some(meta.dev()),
                Some(meta.ino()),
                Some((meta.ctime(), meta.ctime_nsec())),
            )
        };
        #[cfg(not(unix))]
        let (device, inode, changed) = (None, None, None);
        let created = if cfg!(windows) {
            since_epoch(meta.created())
        } else {
            None
        };
        Ok(Self {
            size: meta.len(),
            modified: since_epoch(meta.modified()),
            device,
            inode,
            changed,
            created,
        })
    }
}

/// Which binary, as which profile, in which state on disk.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogKey {
    pub kind: CodingAgentKind,
    #[serde(default)]
    pub profile_home: Option<PathBuf>,
    /// The canonical path: a symlink swap moves it.
    pub exe: PathBuf,
    pub stamp: BinaryStamp,
}

impl CatalogKey {
    pub fn read(
        kind: CodingAgentKind,
        exe: &Path,
        profile_home: Option<&Path>,
    ) -> std::io::Result<Self> {
        let exe = std::fs::canonicalize(exe)?;
        let stamp = BinaryStamp::read(&exe)?;
        Ok(Self {
            kind,
            profile_home: profile_home.map(Path::to_path_buf),
            exe,
            stamp,
        })
    }
}

/// One model the CLI offers, in the shape every surface shares.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    /// The id sent to the CLI.
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    /// Other names the CLI listed for the same id. Used only to find a typed
    /// alias's row; a typed alias is still sent as typed.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// The CLI marks this row as its own default.
    #[serde(default)]
    pub cli_default: bool,
    /// The CLI names a newer model for this one. The row stays listed and is
    /// only marked older.
    #[serde(default)]
    pub upgrade: Option<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    #[serde(default)]
    pub efforts: Vec<String>,
}

impl CatalogModel {
    /// Does this row answer to `name`, as its id or as one of its aliases?
    pub fn answers_to(&self, name: &str) -> bool {
        self.id == name || self.aliases.iter().any(|alias| alias == name)
    }
}

/// One signed-in answer, as stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub key: CatalogKey,
    /// The `--version` line the answer was read under; empty when the version
    /// request could not tell.
    pub version_line: String,
    pub fetched_at: SystemTime,
    pub models: Vec<CatalogModel>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSource {
    /// Read from the CLI during this request.
    Live,
    /// A validated entry for this binary and version.
    Cached,
    /// The last signed-in answer, recorded under another key or version.
    Previous,
    /// Biorouter's built-in list.
    Bundled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogReason {
    /// A refresh is running; the next read has its answer.
    Refreshing,
    /// The CLI did not answer, answered with nothing, or refused.
    DidNotAnswer,
    /// The CLI is not signed in.
    SignedOut,
    /// The CLI's list lacks Biorouter's default, so the CLI's default leads.
    OwnerDefaultNotOffered,
}

/// What a read returns. The desktop and the CLI word `reason` themselves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogRead {
    /// In picker order: see [`ordered`].
    pub models: Vec<CatalogModel>,
    pub source: CatalogSource,
    #[serde(default)]
    pub reason: Option<CatalogReason>,
    /// `false` when the refresh found the CLI signed out, `true` for a list
    /// that came from a signed-in answer, `None` when nothing says either.
    #[serde(default)]
    pub signed_in: Option<bool>,
    /// A refresh is running behind this answer.
    #[serde(default)]
    pub refreshing: bool,
    #[serde(default)]
    pub version_line: Option<String>,
    /// Biorouter's default for this provider.
    #[serde(default)]
    pub owner_default: Option<String>,
    /// The id the CLI marks as its own default, when the list says.
    #[serde(default)]
    pub cli_default: Option<String>,
    /// A one-line reason the CLI's account cannot be used (an API-key sign-in),
    /// written by the provider. Never CLI output.
    #[serde(default)]
    pub detail: Option<String>,
}

impl CatalogRead {
    pub fn ids(&self) -> Vec<String> {
        self.models.iter().map(|model| model.id.clone()).collect()
    }

    /// The refresh found an account the provider refuses to use.
    pub fn refused(&self) -> Option<&str> {
        match (self.source, self.reason) {
            (
                CatalogSource::Previous | CatalogSource::Bundled,
                Some(CatalogReason::DidNotAnswer),
            ) => self.detail.as_deref(),
            _ => None,
        }
    }
}

/// What a provider's reader found.
#[derive(Clone, Debug)]
pub enum ReaderOutcome {
    /// The signed-in account's list, in the CLI's order.
    Listed(Vec<CatalogModel>),
    /// The CLI is not signed in. Never stored.
    SignedOut,
    /// The CLI is signed in to an account the provider refuses (an API key),
    /// with the provider's sentence. Never stored.
    Refused(String),
    /// The CLI did not answer, or answered with nothing usable.
    Failed(String),
}

/// What [`read`] needs to know, besides how to read.
#[derive(Clone, Debug)]
pub struct CatalogQuery {
    pub kind: CodingAgentKind,
    /// The binary as resolved for a turn.
    pub exe: PathBuf,
    pub profile_home: Option<PathBuf>,
    /// Biorouter's default for this provider.
    pub owner_default: Option<String>,
    /// Biorouter's built-in list, served when the CLI has never answered.
    pub bundled: Vec<CatalogModel>,
}

#[derive(Clone)]
enum RefreshResult {
    Listed(Arc<CatalogEntry>),
    NotListed(NotListed),
}

/// A refresh that found no list to store.
#[derive(Clone, Debug, PartialEq, Eq)]
enum NotListed {
    SignedOut,
    Refused(String),
    Failed,
}

/// The last refresh that did not list, for one key and version line.
#[derive(Clone, Debug)]
struct Remembered {
    key: CatalogKey,
    /// Empty when the version request could not tell.
    version_line: String,
    outcome: NotListed,
    at: Instant,
}

impl Remembered {
    /// Does this still answer for `key` under `line`?
    fn answers_for(&self, key: &CatalogKey, line: Option<&str>) -> bool {
        self.at.elapsed() < NOT_LISTED_FOR
            && self.key == *key
            && line.is_none_or(|line| self.version_line.is_empty() || self.version_line == line)
    }
}

type VersionFlight = Shared<BoxFuture<'static, Option<String>>>;
type RefreshFlight = Shared<BoxFuture<'static, RefreshResult>>;

#[derive(Default)]
struct Slot {
    disk_loaded: bool,
    /// The last signed-in answer, whatever key it was read under.
    entry: Option<Arc<CatalogEntry>>,
    /// The entry must not be served as `cached` again (an update, or a turn
    /// that failed on its account or its model). It is still `previous`.
    invalidated: bool,
    version: Option<(CatalogKey, VersionFlight)>,
    refresh: Option<(CatalogKey, RefreshFlight)>,
    /// The version line last validated for a key, for write-through.
    validated: Option<(CatalogKey, String)>,
    /// The last refresh that did not list; see the module header.
    not_listed: Option<Remembered>,
}

fn slots() -> &'static Mutex<HashMap<PathBuf, Slot>> {
    static SLOTS: OnceLock<Mutex<HashMap<PathBuf, Slot>>> = OnceLock::new();
    SLOTS.get_or_init(Default::default)
}

fn updating() -> &'static Mutex<HashSet<CodingAgentKind>> {
    static UPDATING: OnceLock<Mutex<HashSet<CodingAgentKind>>> = OnceLock::new();
    UPDATING.get_or_init(Default::default)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The disk copy's file for one provider and profile.
///
/// A profile's home is `<profiles>/native/<id>`, so its id names the file: an
/// alias can be renamed, the id cannot. Anything outside `[A-Za-z0-9-_.]`
/// becomes `_`, so no file name is ever built from free text.
pub fn disk_path(kind: CodingAgentKind, profile_home: Option<&Path>) -> PathBuf {
    let mut name = kind.provider_id().to_string();
    if let Some(home) = profile_home {
        let id = home
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let id: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        name.push_str("_at_");
        name.push_str(if id.is_empty() { "profile" } else { &id });
    }
    name.push_str(".json");
    crate::config::paths::Paths::in_state_dir(DISK_FOLDER).join(name)
}

#[derive(Serialize, Deserialize)]
struct DiskCopy {
    version: u32,
    entry: CatalogEntry,
}

fn load_disk(path: &Path, kind: CodingAgentKind) -> Option<Arc<CatalogEntry>> {
    let bytes = std::fs::read(path).ok()?;
    let copy: DiskCopy = serde_json::from_slice(&bytes).ok()?;
    (copy.version == DISK_FORMAT && copy.entry.key.kind == kind && !copy.entry.models.is_empty())
        .then(|| Arc::new(copy.entry))
}

fn write_disk(path: &Path, entry: &CatalogEntry) {
    let copy = DiskCopy {
        version: DISK_FORMAT,
        entry: entry.clone(),
    };
    let result = serde_json::to_vec_pretty(&copy)
        .map_err(std::io::Error::other)
        .and_then(|bytes| atomic_write(path, &bytes));
    if let Err(error) = result {
        tracing::debug!("could not save the coding-agent model list: {error}");
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("catalog path has no parent"))?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file_mut().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn ensure_loaded(slot: &mut Slot, path: &Path, kind: CodingAgentKind) {
    if !slot.disk_loaded {
        slot.disk_loaded = true;
        if slot.entry.is_none() {
            slot.entry = load_disk(path, kind);
        }
    }
}

/// Put `owner_default` first when the list holds it; otherwise the CLI's own
/// default leads. The rest keep the CLI's order. Returns whether the owner's
/// default was in the list (always true for a list without one).
pub fn ordered(models: &[CatalogModel], owner_default: Option<&str>) -> (Vec<CatalogModel>, bool) {
    let mut models = models.to_vec();
    let lead = owner_default
        .and_then(|wanted| models.iter().position(|model| model.id == wanted))
        .map(|at| (at, true))
        .or_else(|| {
            models
                .iter()
                .position(|model| model.cli_default)
                .map(|at| (at, owner_default.is_none()))
        });
    let offered = match lead {
        Some((at, offered)) => {
            let row = models.remove(at);
            models.insert(0, row);
            offered
        }
        None => owner_default.is_none(),
    };
    (models, offered)
}

fn shape(
    query: &CatalogQuery,
    models: &[CatalogModel],
    source: CatalogSource,
    reason: Option<CatalogReason>,
) -> CatalogRead {
    let (models, offered) = ordered(models, query.owner_default.as_deref());
    let reason = match (reason, source) {
        (None, CatalogSource::Live | CatalogSource::Cached | CatalogSource::Previous)
            if !offered =>
        {
            Some(CatalogReason::OwnerDefaultNotOffered)
        }
        (reason, _) => reason,
    };
    let cli_default = models
        .iter()
        .find(|model| model.cli_default)
        .map(|model| model.id.clone());
    CatalogRead {
        models,
        source,
        reason,
        signed_in: None,
        refreshing: false,
        version_line: None,
        owner_default: query.owner_default.clone(),
        cli_default,
        detail: None,
    }
}

fn fallback(
    query: &CatalogQuery,
    previous: Option<&CatalogEntry>,
    reason: CatalogReason,
) -> CatalogRead {
    match previous {
        Some(entry) => {
            let mut read = shape(query, &entry.models, CatalogSource::Previous, None);
            // `previous` keeps a not-offered note only when nothing else is
            // being said about it.
            read.reason = Some(reason);
            read.signed_in = Some(true);
            read.version_line = Some(entry.version_line.clone()).filter(|line| !line.is_empty());
            read
        }
        None => shape(query, &query.bundled, CatalogSource::Bundled, Some(reason)),
    }
}

/// What a read says for a refresh that did not list, whether it just ran or
/// is remembered: the same answer either way.
fn not_listed_read(
    query: &CatalogQuery,
    previous: Option<&CatalogEntry>,
    outcome: &NotListed,
    line: Option<String>,
) -> CatalogRead {
    let mut read = match outcome {
        NotListed::SignedOut => {
            let mut read = fallback(query, previous, CatalogReason::SignedOut);
            read.signed_in = Some(false);
            read
        }
        NotListed::Refused(detail) => {
            let mut read = fallback(query, previous, CatalogReason::DidNotAnswer);
            read.detail = Some(detail.clone());
            read
        }
        NotListed::Failed => fallback(query, previous, CatalogReason::DidNotAnswer),
    };
    read.version_line = line;
    read
}

fn is_fresh(entry: &CatalogEntry) -> bool {
    SystemTime::now()
        .duration_since(entry.fetched_at)
        .map(|age| age < FRESH_FOR)
        .unwrap_or(true)
}

fn version_flight(path: &Path, key: &CatalogKey) -> VersionFlight {
    let mut slots = lock(slots());
    let slot = slots.entry(path.to_path_buf()).or_default();
    if let Some((flying, flight)) = &slot.version {
        if flying == key {
            return flight.clone();
        }
    }
    let (kind, exe, home) = (key.kind, key.exe.clone(), key.profile_home.clone());
    let (path_owned, key_owned) = (path.to_path_buf(), key.clone());
    let flight = async move {
        let line = discovery::version_line(kind, &exe, home.as_deref(), VERSION_BOUND).await;
        let mut slots = lock(self::slots());
        if let Some(slot) = slots.get_mut(&path_owned) {
            if slot
                .version
                .as_ref()
                .is_some_and(|(flying, _)| *flying == key_owned)
            {
                slot.version = None;
            }
            if let Some(line) = &line {
                slot.validated = Some((key_owned, line.clone()));
            }
        }
        line
    }
    .boxed()
    .shared();
    slot.version = Some((key.clone(), flight.clone()));
    // Driven by its own task, so a caller that stops waiting cannot stall it.
    tokio::spawn(flight.clone());
    flight
}

fn refresh_flight<Fut>(
    path: &Path,
    key: &CatalogKey,
    version_line: Option<String>,
    reader: impl FnOnce() -> Fut,
) -> RefreshFlight
where
    Fut: Future<Output = ReaderOutcome> + Send + 'static,
{
    // Built before the lock (a reader must never run under it); dropped
    // unpolled when this read joins a flight that is already running.
    let reading = reader();
    let mut slots = lock(slots());
    let slot = slots.entry(path.to_path_buf()).or_default();
    if let Some((flying, flight)) = &slot.refresh {
        if flying == key {
            return flight.clone();
        }
    }
    let (path_owned, key_owned) = (path.to_path_buf(), key.clone());
    let flight = async move {
        let outcome = match tokio::time::timeout(REFRESH_BOUND, reading).await {
            Ok(outcome) => outcome,
            Err(_) => ReaderOutcome::Failed("timed out".into()),
        };
        let version_line = version_line.unwrap_or_default();
        let result = match outcome {
            ReaderOutcome::Listed(models) if !models.is_empty() => {
                RefreshResult::Listed(Arc::new(CatalogEntry {
                    key: key_owned.clone(),
                    version_line: version_line.clone(),
                    fetched_at: SystemTime::now(),
                    models,
                }))
            }
            ReaderOutcome::Listed(_) => RefreshResult::NotListed(NotListed::Failed),
            ReaderOutcome::SignedOut => RefreshResult::NotListed(NotListed::SignedOut),
            ReaderOutcome::Refused(detail) => RefreshResult::NotListed(NotListed::Refused(detail)),
            // The detail can be the CLI's own error output.
            ReaderOutcome::Failed(_) => {
                tracing::debug!(
                    kind = ?key_owned.kind,
                    "the coding-agent CLI did not list its models"
                );
                RefreshResult::NotListed(NotListed::Failed)
            }
        };
        let store = {
            let mut slots = lock(self::slots());
            let slot = slots.entry(path_owned.clone()).or_default();
            if slot
                .refresh
                .as_ref()
                .is_some_and(|(flying, _)| *flying == key_owned)
            {
                slot.refresh = None;
            }
            match &result {
                // An update that started while this ran owns the next answer.
                _ if is_updating(key_owned.kind) => None,
                RefreshResult::Listed(entry) => {
                    slot.entry = Some(entry.clone());
                    slot.invalidated = false;
                    slot.not_listed = None;
                    Some(entry.clone())
                }
                RefreshResult::NotListed(outcome) => {
                    // The stored list is no longer the signed-in account's:
                    // it is `previous` from now on, never `cached`.
                    if matches!(outcome, NotListed::SignedOut | NotListed::Refused(_)) {
                        slot.invalidated = true;
                    }
                    slot.not_listed = Some(Remembered {
                        key: key_owned.clone(),
                        version_line,
                        outcome: outcome.clone(),
                        at: Instant::now(),
                    });
                    None
                }
            }
        };
        if let Some(entry) = store {
            write_disk(&path_owned, &entry);
        }
        result
    }
    .boxed()
    .shared();
    slot.refresh = Some((key.clone(), flight.clone()));
    tokio::spawn(flight.clone());
    flight
}

fn is_updating(kind: CodingAgentKind) -> bool {
    lock(updating()).contains(&kind)
}

/// Read the CLI's model list for `query`, running `reader` only when this read
/// starts a refresh. See the module header for what comes back when.
pub async fn read<R, Fut>(query: &CatalogQuery, reader: R) -> CatalogRead
where
    R: FnOnce() -> Fut,
    Fut: Future<Output = ReaderOutcome> + Send + 'static,
{
    let path = disk_path(query.kind, query.profile_home.as_deref());
    let previous = || {
        let mut slots = lock(slots());
        let slot = slots.entry(path.clone()).or_default();
        ensure_loaded(slot, &path, query.kind);
        slot.entry.clone()
    };

    let key = match CatalogKey::read(query.kind, &query.exe, query.profile_home.as_deref()) {
        Ok(key) => key,
        Err(_) => return fallback(query, previous().as_deref(), CatalogReason::DidNotAnswer),
    };

    // During an update nothing is spawned against a half-written install.
    if is_updating(query.kind) {
        let entry = previous();
        let mut read = match entry.as_deref() {
            Some(entry) if entry.key == key => {
                let mut read = shape(query, &entry.models, CatalogSource::Cached, None);
                read.signed_in = Some(true);
                read
            }
            entry => fallback(query, entry, CatalogReason::Refreshing),
        };
        read.reason = Some(CatalogReason::Refreshing);
        read.refreshing = true;
        return read;
    }

    previous();
    let line = version_flight(&path, &key).await;

    let forced = forced_refresh();
    let (entry, invalidated, remembered, refreshing) = {
        let mut slots = lock(slots());
        let slot = slots.entry(path.clone()).or_default();
        // A manual refresh can outlast the picker's wait even with a fresh
        // cache hit. Follow-up reads must keep reporting that work in progress.
        let refreshing = slot
            .refresh
            .as_ref()
            .is_some_and(|(flying, _)| flying == &key);
        let remembered = slot
            .not_listed
            .clone()
            .filter(|remembered| !forced && remembered.answers_for(&key, line.as_deref()));
        (slot.entry.clone(), slot.invalidated, remembered, refreshing)
    };

    // A refresh for this key and line found the account signed out or
    // refused, moments ago: say so again rather than ask again.
    if let Some(remembered) = &remembered {
        if remembered.outcome != NotListed::Failed {
            let mut read = not_listed_read(query, entry.as_deref(), &remembered.outcome, line);
            read.refreshing = refreshing;
            return read;
        }
    }

    let hit = entry.as_deref().filter(|entry| {
        !forced
            && !invalidated
            && entry.key == key
            && line
                .as_deref()
                .is_none_or(|line| entry.version_line.is_empty() || entry.version_line == line)
    });

    if let Some(entry) = hit {
        let mut read = shape(query, &entry.models, CatalogSource::Cached, None);
        read.signed_in = Some(true);
        read.version_line = line
            .clone()
            .or_else(|| Some(entry.version_line.clone()).filter(|line| !line.is_empty()));
        // A stale entry whose last refresh failed is served as it is until
        // the failure is [`NOT_LISTED_FOR`] old; then it is asked again.
        if refreshing {
            read.refreshing = true;
        } else if remembered.is_some() {
            // Keep the usable list, but let a picker following a slow manual
            // refresh distinguish failure from a successful unchanged list.
            read.reason = Some(CatalogReason::DidNotAnswer);
        } else if !is_fresh(entry) {
            // Driven by its own task: nothing here waits for it.
            let _behind = refresh_flight(&path, &key, line, reader);
            read.refreshing = true;
        }
        return read;
    }

    // The CLI failed for this key and line moments ago: no new child, and no
    // wait for one.
    if let Some(remembered) = &remembered {
        let mut read = not_listed_read(query, entry.as_deref(), &remembered.outcome, line);
        read.refreshing = refreshing;
        return read;
    }

    let flight = refresh_flight(&path, &key, line.clone(), reader);
    match tokio::time::timeout(wait_bound(), flight).await {
        Ok(RefreshResult::Listed(entry)) => {
            let mut read = shape(query, &entry.models, CatalogSource::Live, None);
            read.signed_in = Some(true);
            read.version_line = line;
            read
        }
        Ok(RefreshResult::NotListed(outcome)) => {
            not_listed_read(query, entry.as_deref(), &outcome, line)
        }
        Err(_) => {
            let mut read = fallback(query, entry.as_deref(), CatalogReason::Refreshing);
            read.refreshing = true;
            read.version_line = line;
            read
        }
    }
}

/// The models recorded for this binary and profile, if the entry was read
/// under its current key. No spawn and no version request: used where a turn
/// needs a row (effort, a failure's hint) and must not wait.
pub fn cached_models(
    kind: CodingAgentKind,
    exe: &Path,
    profile_home: Option<&Path>,
) -> Option<Vec<CatalogModel>> {
    let key = CatalogKey::read(kind, exe, profile_home).ok()?;
    let path = disk_path(kind, profile_home);
    let mut slots = lock(slots());
    let slot = slots.entry(path.clone()).or_default();
    ensure_loaded(slot, &path, kind);
    slot.entry
        .as_ref()
        .filter(|entry| entry.key == key)
        .map(|entry| entry.models.clone())
}

/// Does the entry for this binary and profile still answer for it: read under
/// its current key, not marked stale, and recorded under `version_line` when
/// that is known? No spawn. `GET /coding_agents/status` asks it with the
/// version its own probe read, and starts a refresh behind its answer only
/// when this says no.
pub fn is_current(
    kind: CodingAgentKind,
    exe: &Path,
    profile_home: Option<&Path>,
    version_line: Option<&str>,
) -> bool {
    let Ok(key) = CatalogKey::read(kind, exe, profile_home) else {
        return false;
    };
    let path = disk_path(kind, profile_home);
    let mut slots = lock(slots());
    let slot = slots.entry(path.clone()).or_default();
    ensure_loaded(slot, &path, kind);
    entry_is_current(slot, &key, version_line)
}

fn entry_is_current(slot: &Slot, key: &CatalogKey, version_line: Option<&str>) -> bool {
    !slot.invalidated
        && slot.entry.as_ref().is_some_and(|entry| {
            entry.key == *key
                && version_line
                    .is_none_or(|line| entry.version_line.is_empty() || entry.version_line == line)
        })
}

/// Should `GET /coding_agents/status` start a refresh behind its answer? Only
/// when the entry is not current ([`is_current`]) AND no refresh for this key
/// and version line failed, was refused or found the CLI signed out in the last
/// [`NOT_LISTED_FOR`]: a CLI with no `model/list`, or a silent one, is never
/// current, and without the second half every status request started another
/// child. No spawn. `false` while an update runs or when the binary cannot be
/// read, since a read would start nothing then either.
pub fn needs_refresh(
    kind: CodingAgentKind,
    exe: &Path,
    profile_home: Option<&Path>,
    version_line: Option<&str>,
) -> bool {
    if is_updating(kind) {
        return false;
    }
    let Ok(key) = CatalogKey::read(kind, exe, profile_home) else {
        return false;
    };
    let path = disk_path(kind, profile_home);
    let mut slots = lock(slots());
    let slot = slots.entry(path.clone()).or_default();
    ensure_loaded(slot, &path, kind);
    let remembered = slot
        .not_listed
        .as_ref()
        .is_some_and(|remembered| remembered.answers_for(&key, version_line));
    !entry_is_current(slot, &key, version_line) && !remembered
}

/// A sign-in probe that started at `since` found this CLI signed in to a
/// subscription. A signed-out answer remembered from before then is over, so
/// the next read asks the CLI again. The status route calls it, which is how a
/// person's "Check again" after signing in shows the account's list at once.
pub fn observed_signed_in(kind: CodingAgentKind, profile_home: Option<&Path>, since: Instant) {
    let path = disk_path(kind, profile_home);
    let mut slots = lock(slots());
    if let Some(slot) = slots.get_mut(&path) {
        if slot.not_listed.as_ref().is_some_and(|remembered| {
            remembered.outcome == NotListed::SignedOut && remembered.at < since
        }) {
            slot.not_listed = None;
        }
    }
}

/// A turn's own `model/list` answer, from an account check that passed, stored
/// under this binary's key with the version line last validated for it. With
/// no validated line for this exact key it writes nothing.
pub fn write_through(
    kind: CodingAgentKind,
    exe: &Path,
    profile_home: Option<&Path>,
    models: Vec<CatalogModel>,
) {
    if models.is_empty() || is_updating(kind) {
        return;
    }
    let Ok(key) = CatalogKey::read(kind, exe, profile_home) else {
        return;
    };
    let path = disk_path(kind, profile_home);
    let entry = {
        let mut slots = lock(slots());
        let slot = slots.entry(path.clone()).or_default();
        let Some((validated, line)) = &slot.validated else {
            return;
        };
        if *validated != key {
            return;
        }
        let entry = Arc::new(CatalogEntry {
            key,
            version_line: line.clone(),
            fetched_at: SystemTime::now(),
            models,
        });
        slot.entry = Some(entry.clone());
        slot.invalidated = false;
        slot.not_listed = None;
        entry
    };
    write_disk(&path, &entry);
}

/// The next read of this binary and profile refreshes. The entry stays as the
/// `previous` list. Called when a turn fails on its account or its model.
pub fn invalidate_for(kind: CodingAgentKind, profile_home: Option<&Path>) {
    let path = disk_path(kind, profile_home);
    let mut slots = lock(slots());
    let slot = slots.entry(path.clone()).or_default();
    // Loaded first, so a disk copy read later is not served as fresh.
    ensure_loaded(slot, &path, kind);
    slot.invalidated = true;
    slot.not_listed = None;
}

/// Every entry of `kind`, every profile, refreshes on its next read.
pub fn invalidate_kind(kind: CodingAgentKind) {
    let folder = crate::config::paths::Paths::in_state_dir(DISK_FOLDER);
    let mut slots = lock(slots());
    for (path, slot) in slots.iter_mut() {
        let named = path.parent() == Some(folder.as_path())
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name == format!("{}.json", kind.provider_id())
                        || name.starts_with(&format!("{}_at_", kind.provider_id()))
                });
        let held = slot
            .entry
            .as_ref()
            .is_some_and(|entry| entry.key.kind == kind);
        if named || held {
            slot.invalidated = true;
            slot.not_listed = None;
        }
    }
}

/// While held, reads of `kind` spawn nothing and serve the current entry with
/// `refreshing`. Dropping it invalidates every entry of the kind.
pub struct UpdateGuard {
    kind: CodingAgentKind,
}

impl Drop for UpdateGuard {
    fn drop(&mut self) {
        lock(updating()).remove(&self.kind);
        invalidate_kind(self.kind);
    }
}

/// Claim the update of `kind`; `None` when one is already running.
///
/// The guard is built only after the claim succeeded and the lock is released:
/// a guard built eagerly (`then_some`) and dropped on the busy path would run
/// its `Drop` while this lock is held, which deadlocks, and would end the
/// running update's claim.
pub fn begin_update(kind: CodingAgentKind) -> Option<UpdateGuard> {
    let claimed = lock(updating()).insert(kind);
    claimed.then(|| UpdateGuard { kind })
}

/// Make the entry for this provider and profile look `by` older. A test seam
/// for the stale path, scoped to one slot so tests running in parallel do not
/// age each other's entries.
#[doc(hidden)]
pub fn age_entries_for_tests(kind: CodingAgentKind, profile_home: Option<&Path>, by: Duration) {
    if let Some(slot) = lock(slots()).get_mut(&disk_path(kind, profile_home)) {
        if let Some(entry) = &slot.entry {
            let mut aged = (**entry).clone();
            aged.fetched_at = aged
                .fetched_at
                .checked_sub(by)
                .unwrap_or(SystemTime::UNIX_EPOCH);
            slot.entry = Some(Arc::new(aged));
        }
    }
}

/// Make the remembered refresh that did not list for this provider and
/// profile look `by` older. A test seam for the end of [`NOT_LISTED_FOR`],
/// scoped to one slot like [`age_entries_for_tests`].
#[doc(hidden)]
pub fn age_not_listed_for_tests(kind: CodingAgentKind, profile_home: Option<&Path>, by: Duration) {
    if let Some(slot) = lock(slots()).get_mut(&disk_path(kind, profile_home)) {
        if let Some(remembered) = slot.not_listed.take() {
            // An instant that cannot go back that far is as good as expired.
            slot.not_listed = remembered
                .at
                .checked_sub(by)
                .map(|at| Remembered { at, ..remembered });
        }
    }
}

/// Forget everything in memory, as a fresh process would. A test seam.
#[doc(hidden)]
pub fn forget_memory_for_tests() {
    lock(slots()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, cli_default: bool) -> CatalogModel {
        CatalogModel {
            id: id.into(),
            display_name: None,
            aliases: Vec::new(),
            cli_default,
            upgrade: None,
            default_effort: None,
            efforts: Vec::new(),
        }
    }

    fn ids(models: &[CatalogModel]) -> Vec<&str> {
        models.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn the_owner_default_leads_even_when_the_cli_marks_another() {
        let list = [
            model("astra", true),
            model("terra", false),
            model("sol", false),
        ];
        let (models, offered) = ordered(&list, Some("sol"));
        assert!(offered);
        assert_eq!(ids(&models), ["sol", "astra", "terra"]);
    }

    #[test]
    fn without_the_owner_default_the_cli_default_leads() {
        let list = [
            model("terra", false),
            model("astra", true),
            model("luna", false),
        ];
        let (models, offered) = ordered(&list, Some("sol"));
        assert!(!offered);
        assert_eq!(ids(&models), ["astra", "terra", "luna"]);
    }

    #[test]
    fn with_no_default_anywhere_the_cli_order_stands() {
        let list = [model("terra", false), model("luna", false)];
        let (models, offered) = ordered(&list, Some("sol"));
        assert!(!offered);
        assert_eq!(ids(&models), ["terra", "luna"]);
        let (models, offered) = ordered(&list, None);
        assert!(offered);
        assert_eq!(ids(&models), ["terra", "luna"]);
    }

    #[test]
    fn a_profile_file_is_named_by_its_id_and_never_by_free_text() {
        let plain = disk_path(CodingAgentKind::Codex, None);
        assert_eq!(plain.file_name().unwrap(), "codex.json");
        let profile = disk_path(
            CodingAgentKind::Codex,
            Some(Path::new("/x/native/0b6c-uuid")),
        );
        assert_eq!(profile.file_name().unwrap(), "codex_at_0b6c-uuid.json");
        let odd = disk_path(
            CodingAgentKind::ClaudeCode,
            Some(Path::new("/x/native/a b;c")),
        );
        assert_eq!(odd.file_name().unwrap(), "claude_code_at_a_b_c.json");
    }

    #[test]
    fn a_stored_row_never_carries_account_fields() {
        let entry = CatalogEntry {
            key: CatalogKey {
                kind: CodingAgentKind::Codex,
                profile_home: None,
                exe: PathBuf::from("/bin/codex"),
                stamp: BinaryStamp {
                    size: 1,
                    modified: None,
                    device: None,
                    inode: None,
                    changed: None,
                    created: None,
                },
            },
            version_line: "codex-cli 0.174.0".into(),
            fetched_at: SystemTime::UNIX_EPOCH,
            models: vec![model("gpt-6.2-sol", true)],
        };
        let text = serde_json::to_string(&DiskCopy {
            version: DISK_FORMAT,
            entry,
        })
        .unwrap();
        for word in ["email", "account", "organization", "plan"] {
            assert!(!text.contains(word), "{word} in {text}");
        }
    }

    #[cfg(unix)]
    mod with_a_fake_cli {
        use super::super::super::test_support::write_script;
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// A shell script answering `--version` from a side file and counting
        /// each version request in another.
        ///
        /// ⚠ These tests use the Claude Code kind and the update tests use
        /// Codex: an update marks every entry of its kind stale and makes reads
        /// of the kind wait, process-wide, so the two must never share a kind
        /// while they run in parallel.
        struct Fake {
            _dir: tempfile::TempDir,
            exe: PathBuf,
            version: PathBuf,
            calls: PathBuf,
            profile: PathBuf,
        }

        impl Fake {
            fn new(version: &str) -> Self {
                let dir = tempfile::tempdir().unwrap();
                let exe = dir.path().join("codex");
                let side = dir.path().join("version.txt");
                let calls = dir.path().join("calls.txt");
                std::fs::write(&side, version).unwrap();
                write_script(
                    &exe,
                    &format!(
                        "#!/bin/sh\necho v >> '{}'\ncat '{}'\n",
                        calls.display(),
                        side.display()
                    ),
                );
                // A distinct profile home per fake, so no two tests share a slot.
                let profile = dir.path().join("native").join(format!(
                    "p{}",
                    std::process::id() as u64 * 1000
                        + COUNTER.fetch_add(1, Ordering::SeqCst) as u64
                ));
                Self {
                    exe,
                    version: side,
                    calls,
                    profile,
                    _dir: dir,
                }
            }

            fn query(&self) -> CatalogQuery {
                CatalogQuery {
                    kind: CodingAgentKind::ClaudeCode,
                    exe: self.exe.clone(),
                    profile_home: Some(self.profile.clone()),
                    owner_default: Some("sol".into()),
                    bundled: vec![model("sol", false), model("astra", false)],
                }
            }

            fn version_requests(&self) -> usize {
                std::fs::read_to_string(&self.calls)
                    .map(|text| text.lines().count())
                    .unwrap_or(0)
            }
        }

        static COUNTER: AtomicUsize = AtomicUsize::new(0);

        fn listed(
            count: Arc<AtomicUsize>,
            models: Vec<CatalogModel>,
        ) -> impl FnOnce() -> BoxFuture<'static, ReaderOutcome> {
            move || {
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    ReaderOutcome::Listed(models)
                }
                .boxed()
            }
        }

        #[tokio::test]
        async fn a_fresh_hit_lists_nothing_and_asks_the_version_once() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            let first = read(
                &fake.query(),
                listed(count.clone(), vec![model("astra", true)]),
            )
            .await;
            assert_eq!(first.source, CatalogSource::Live);
            assert_eq!(first.reason, Some(CatalogReason::OwnerDefaultNotOffered));
            assert_eq!(first.version_line.as_deref(), Some("codex-cli 1.0.0"));
            let before = fake.version_requests();
            let second = read(&fake.query(), listed(count.clone(), vec![])).await;
            assert_eq!(second.source, CatalogSource::Cached);
            assert_eq!(count.load(Ordering::SeqCst), 1);
            assert_eq!(fake.version_requests(), before + 1);
        }

        #[tokio::test]
        async fn a_changed_version_line_alone_is_a_miss() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("sol", true)]),
            )
            .await;
            // Same file, same stamp: only the line the CLI prints changes.
            std::fs::write(&fake.version, "codex-cli 2.0.0\n").unwrap();
            let read2 = read(
                &fake.query(),
                listed(
                    count.clone(),
                    vec![model("sol", true), model("nova", false)],
                ),
            )
            .await;
            assert_eq!(read2.source, CatalogSource::Live);
            assert_eq!(ids(&read2.models), ["sol", "nova"]);
            assert_eq!(count.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn a_changed_stamp_alone_is_a_miss() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("sol", true)]),
            )
            .await;
            // Rewrite the binary the way an in-place npm install does: a new
            // file, same version line.
            let text = std::fs::read_to_string(&fake.exe).unwrap();
            write_script(&fake.exe, &format!("{text}# reinstalled\n"));
            let again = read(
                &fake.query(),
                listed(count.clone(), vec![model("sol", true)]),
            )
            .await;
            assert_eq!(again.source, CatalogSource::Live);
            assert_eq!(count.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn a_symlink_swap_is_a_miss() {
            let old = Fake::new("codex-cli 1.0.0\n");
            let new = Fake::new("codex-cli 1.0.0\n");
            let link_dir = tempfile::tempdir().unwrap();
            let link = link_dir.path().join("codex");
            std::os::unix::fs::symlink(&old.exe, &link).unwrap();
            let mut query = old.query();
            query.exe = link.clone();
            let count = Arc::new(AtomicUsize::new(0));
            read(&query, listed(count.clone(), vec![model("sol", true)])).await;
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&new.exe, &link).unwrap();
            let again = read(&query, listed(count.clone(), vec![model("sol", true)])).await;
            assert_eq!(again.source, CatalogSource::Live);
            assert_eq!(count.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn a_stale_entry_is_served_at_once_with_one_refresh_behind_it() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("sol", true)]),
            )
            .await;
            age_entries_for_tests(
                CodingAgentKind::ClaudeCode,
                Some(&fake.profile),
                FRESH_FOR + Duration::from_secs(1),
            );
            let stale = read(
                &fake.query(),
                listed(
                    count.clone(),
                    vec![model("sol", true), model("nova", false)],
                ),
            )
            .await;
            assert_eq!(stale.source, CatalogSource::Cached);
            assert!(stale.refreshing);
            assert_eq!(ids(&stale.models), ["sol"]);
            tokio::time::sleep(Duration::from_millis(400)).await;
            let next = read(&fake.query(), listed(count.clone(), vec![])).await;
            assert_eq!(next.source, CatalogSource::Cached);
            assert_eq!(ids(&next.models), ["sol", "nova"]);
            assert_eq!(count.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn eight_concurrent_reads_share_one_listing_and_one_version_request() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            let query = fake.query();
            let reads = (0..8).map(|_| {
                let query = query.clone();
                let count = count.clone();
                async move { read(&query, listed(count, vec![model("sol", true)])).await }
            });
            let results = futures::future::join_all(reads).await;
            assert!(results.iter().all(|r| r.source == CatalogSource::Live));
            assert_eq!(count.load(Ordering::SeqCst), 1);
            assert_eq!(fake.version_requests(), 1);
        }

        #[tokio::test]
        async fn a_signed_out_answer_is_never_stored() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let out = read(&fake.query(), || async { ReaderOutcome::SignedOut }).await;
            assert_eq!(out.source, CatalogSource::Bundled);
            assert_eq!(out.reason, Some(CatalogReason::SignedOut));
            assert_eq!(out.signed_in, Some(false));
            assert_eq!(ids(&out.models), ["sol", "astra"]);
            assert!(!disk_path(CodingAgentKind::ClaudeCode, Some(&fake.profile)).exists());
            // A later signed-in answer is stored, and a later signed-out one
            // falls back to it rather than to the bundled list.
            invalidate_for(CodingAgentKind::ClaudeCode, Some(&fake.profile));
            let count = Arc::new(AtomicUsize::new(0));
            read(&fake.query(), listed(count, vec![model("nova", true)])).await;
            invalidate_for(CodingAgentKind::ClaudeCode, Some(&fake.profile));
            let out = read(&fake.query(), || async { ReaderOutcome::SignedOut }).await;
            assert_eq!(out.source, CatalogSource::Previous);
            assert_eq!(out.reason, Some(CatalogReason::SignedOut));
            assert_eq!(ids(&out.models), ["nova"]);
        }

        #[tokio::test]
        async fn a_slow_refresh_shows_the_bundled_list_within_the_wait() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let out = with_wait(Duration::from_millis(200), async {
                read(&fake.query(), || async {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    ReaderOutcome::Listed(vec![model("nova", true)])
                })
                .await
            })
            .await;
            // Only the wait running out gives this: a read that waited for the
            // reader would be `Live`. (No clock check: the fake's `--version`
            // comes first and a loaded machine makes it slow.)
            assert_eq!(out.source, CatalogSource::Bundled);
            assert_eq!(out.reason, Some(CatalogReason::Refreshing));
            assert!(out.refreshing);
            // The refresh went on behind it: the next read serves its answer,
            // `Cached` once it finished, `Live` if it joined it still running.
            // A signed-out answer is never stored, so "nova" can only be that.
            tokio::time::sleep(Duration::from_millis(900)).await;
            let next = read(&fake.query(), || async { ReaderOutcome::SignedOut }).await;
            assert!(
                matches!(next.source, CatalogSource::Cached | CatalogSource::Live),
                "{:?}",
                next.source
            );
            assert_eq!(ids(&next.models), ["nova"]);
        }

        #[tokio::test]
        async fn a_fresh_process_starts_from_the_disk_copy_and_validates_it() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("nova", true)]),
            )
            .await;
            let path = disk_path(CodingAgentKind::ClaudeCode, Some(&fake.profile));
            assert!(path.exists());
            lock(slots()).remove(&path);
            let again = read(&fake.query(), listed(count.clone(), vec![])).await;
            assert_eq!(again.source, CatalogSource::Cached);
            assert_eq!(count.load(Ordering::SeqCst), 1);
            let _ = std::fs::remove_file(path);
        }

        #[tokio::test]
        async fn write_through_needs_a_validated_line_for_the_same_key() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            write_through(
                CodingAgentKind::ClaudeCode,
                &fake.exe,
                Some(&fake.profile),
                vec![model("nova", true)],
            );
            assert!(
                cached_models(CodingAgentKind::ClaudeCode, &fake.exe, Some(&fake.profile))
                    .is_none()
            );
            let count = Arc::new(AtomicUsize::new(0));
            read(&fake.query(), listed(count, vec![model("sol", true)])).await;
            write_through(
                CodingAgentKind::ClaudeCode,
                &fake.exe,
                Some(&fake.profile),
                vec![model("nova", true)],
            );
            let cached =
                cached_models(CodingAgentKind::ClaudeCode, &fake.exe, Some(&fake.profile)).unwrap();
            assert_eq!(ids(&cached), ["nova"]);
            let _ =
                std::fs::remove_file(disk_path(CodingAgentKind::ClaudeCode, Some(&fake.profile)));
        }

        /// `?refresh=true`: a fresh entry is asked again, and the answer is live.
        #[tokio::test]
        async fn a_forced_refresh_asks_the_cli_again() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("sol", true)]),
            )
            .await;
            let again = with_forced_refresh(read(
                &fake.query(),
                listed(
                    count.clone(),
                    vec![model("sol", true), model("nova", false)],
                ),
            ))
            .await;
            assert_eq!(again.source, CatalogSource::Live);
            assert_eq!(ids(&again.models), ["sol", "nova"]);
            assert_eq!(count.load(Ordering::SeqCst), 2);
            let _ =
                std::fs::remove_file(disk_path(CodingAgentKind::ClaudeCode, Some(&fake.profile)));
        }

        #[tokio::test]
        async fn a_picker_can_follow_a_slow_manual_refresh_even_with_a_fresh_cache() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let query = fake.query();
            read(&query, || async {
                ReaderOutcome::Listed(vec![model("sol", true)])
            })
            .await;
            let (release, pending) = tokio::sync::oneshot::channel::<()>();
            let first = with_wait(
                Duration::from_millis(10),
                with_forced_refresh(read(&query, || async move {
                    pending.await.unwrap();
                    ReaderOutcome::Listed(vec![model("sol", false), model("nova", true)])
                })),
            )
            .await;
            assert!(first.refreshing);
            let follow_up = read(&query, || async { panic!("already refreshing") }).await;
            assert!(follow_up.refreshing);
            assert_eq!(ids(&follow_up.models), ["sol"]);
            release.send(()).unwrap();
            let path = disk_path(query.kind, query.profile_home.as_deref());
            let flight = lock(slots()).get(&path).unwrap().refresh.clone();
            if let Some((_, flight)) = flight {
                flight.await;
            }
            let updated = read(&query, || async { panic!("already listed") }).await;
            assert!(!updated.refreshing);
            assert_eq!(ids(&updated.models), ["sol", "nova"]);
            let _ = std::fs::remove_file(path);
        }

        #[tokio::test]
        async fn a_failed_manual_refresh_keeps_the_list_and_reports_the_failure() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let query = fake.query();
            read(&query, || async {
                ReaderOutcome::Listed(vec![model("sol", true)])
            })
            .await;
            let failed = with_forced_refresh(read(&query, || async {
                ReaderOutcome::Failed("no response".into())
            }))
            .await;
            assert_eq!(failed.reason, Some(CatalogReason::DidNotAnswer));
            let next = read(&query, || async { panic!("failure is remembered") }).await;
            assert_eq!(next.source, CatalogSource::Cached);
            assert_eq!(next.reason, Some(CatalogReason::DidNotAnswer));
            assert!(!next.refreshing);
            assert_eq!(ids(&next.models), ["sol"]);
            let _ = std::fs::remove_file(disk_path(query.kind, query.profile_home.as_deref()));
        }

        /// What the status route asks before it starts a refresh: only an
        /// entry for this key, this version and not marked stale answers yes.
        #[tokio::test]
        async fn is_current_follows_the_key_the_version_and_invalidation() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let kind = CodingAgentKind::ClaudeCode;
            let profile = Some(fake.profile.as_path());
            assert!(!is_current(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));
            let count = Arc::new(AtomicUsize::new(0));
            read(&fake.query(), listed(count, vec![model("sol", true)])).await;
            let calls = fake.version_requests();
            assert!(is_current(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));
            assert!(is_current(kind, &fake.exe, profile, None));
            assert!(!is_current(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 2.0.0")
            ));
            assert_eq!(fake.version_requests(), calls, "is_current spawns nothing");
            invalidate_for(kind, profile);
            assert!(!is_current(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));
            let _ = std::fs::remove_file(disk_path(kind, profile));
        }

        /// A reader that counts its runs and answers `outcome`.
        fn answering(
            count: Arc<AtomicUsize>,
            outcome: ReaderOutcome,
        ) -> impl FnOnce() -> BoxFuture<'static, ReaderOutcome> {
            move || {
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    outcome
                }
                .boxed()
            }
        }

        /// Review finding (a): a stale entry whose account has signed out. The
        /// refresh behind the stale read finds the CLI signed out; every later
        /// read inside the window must say so, from the last sign-in's list,
        /// and start nothing. Before the fix the sign-out was dropped, the
        /// entry stayed `cached` and signed in, and each read started another
        /// refresh.
        #[tokio::test]
        async fn a_stale_entry_whose_account_signed_out_says_so_and_asks_once() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let kind = CodingAgentKind::ClaudeCode;
            let profile = Some(fake.profile.as_path());
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("nova", true)]),
            )
            .await;
            age_entries_for_tests(
                CodingAgentKind::ClaudeCode,
                Some(&fake.profile),
                FRESH_FOR + Duration::from_secs(1),
            );
            let stale = read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::SignedOut),
            )
            .await;
            assert_eq!(stale.source, CatalogSource::Cached);
            assert!(stale.refreshing);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(count.load(Ordering::SeqCst), 2);

            for _ in 0..3 {
                let out = read(
                    &fake.query(),
                    answering(count.clone(), ReaderOutcome::SignedOut),
                )
                .await;
                assert_eq!(out.source, CatalogSource::Previous);
                assert_eq!(out.reason, Some(CatalogReason::SignedOut));
                assert_eq!(out.signed_in, Some(false));
                assert!(!out.refreshing);
                assert_eq!(ids(&out.models), ["nova"]);
            }
            assert_eq!(
                count.load(Ordering::SeqCst),
                2,
                "no refresh inside the window"
            );
            assert!(!needs_refresh(kind, &fake.exe, profile, None));

            // Once the window is over the CLI is asked again.
            age_not_listed_for_tests(kind, profile, NOT_LISTED_FOR + Duration::from_secs(1));
            let again = read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::SignedOut),
            )
            .await;
            assert_eq!(again.reason, Some(CatalogReason::SignedOut));
            assert_eq!(count.load(Ordering::SeqCst), 3);
            let _ = std::fs::remove_file(disk_path(kind, profile));
        }

        /// Review finding (a), the refused half: an account the provider
        /// refuses is reported from the stale entry's next read, with the
        /// provider's sentence, and `refused()` sees it.
        #[tokio::test]
        async fn a_stale_entry_whose_account_is_refused_says_why() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("nova", true)]),
            )
            .await;
            age_entries_for_tests(
                CodingAgentKind::ClaudeCode,
                Some(&fake.profile),
                FRESH_FOR + Duration::from_secs(1),
            );
            read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::Refused("an API key".into())),
            )
            .await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            let out = read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::Refused("an API key".into())),
            )
            .await;
            assert_eq!(out.source, CatalogSource::Previous);
            assert_eq!(out.reason, Some(CatalogReason::DidNotAnswer));
            assert_eq!(out.refused(), Some("an API key"));
            assert_eq!(count.load(Ordering::SeqCst), 2);
            let _ =
                std::fs::remove_file(disk_path(CodingAgentKind::ClaudeCode, Some(&fake.profile)));
        }

        /// Review finding (b): a CLI that never lists (an old one with no
        /// `model/list`, or a silent one) is never current. Inside the window
        /// a read answers at once from the remembered failure without starting
        /// or waiting for a child, and the status route's question says no.
        #[tokio::test]
        async fn a_cli_that_does_not_list_is_asked_once_per_window() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let kind = CodingAgentKind::ClaudeCode;
            let profile = Some(fake.profile.as_path());
            let count = Arc::new(AtomicUsize::new(0));
            assert!(needs_refresh(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));
            let first = read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::Failed("no model/list".into())),
            )
            .await;
            assert_eq!(first.source, CatalogSource::Bundled);
            assert_eq!(first.reason, Some(CatalogReason::DidNotAnswer));
            assert!(!needs_refresh(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));
            assert!(!is_current(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));

            // A reader that would hang: a read that started it would wait the
            // whole bound and count it.
            let slow = Arc::new(AtomicUsize::new(0));
            let reads = (0..3).map(|_| {
                let slow = slow.clone();
                let query = fake.query();
                async move {
                    with_wait(Duration::from_secs(30), async {
                        read(&query, move || async move {
                            slow.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_secs(60)).await;
                            ReaderOutcome::Failed("silent".into())
                        })
                        .await
                    })
                    .await
                }
            });
            let started = std::time::Instant::now();
            let results = futures::future::join_all(reads).await;
            assert!(started.elapsed() < Duration::from_secs(25));
            for out in results {
                assert_eq!(out.source, CatalogSource::Bundled);
                assert_eq!(out.reason, Some(CatalogReason::DidNotAnswer));
                assert!(!out.refreshing);
            }
            assert_eq!(slow.load(Ordering::SeqCst), 0);

            // Another version line is another question.
            assert!(needs_refresh(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 2.0.0")
            ));

            age_not_listed_for_tests(kind, profile, NOT_LISTED_FOR + Duration::from_secs(1));
            assert!(needs_refresh(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));
            let later = read(
                &fake.query(),
                answering(
                    count.clone(),
                    ReaderOutcome::Listed(vec![model("sol", true)]),
                ),
            )
            .await;
            assert_eq!(later.source, CatalogSource::Live);
            assert_eq!(count.load(Ordering::SeqCst), 2);
            assert!(!needs_refresh(
                kind,
                &fake.exe,
                profile,
                Some("codex-cli 1.0.0")
            ));
            let _ = std::fs::remove_file(disk_path(kind, profile));
        }

        /// A stale entry whose refresh failed is still this binary's list: it
        /// is served as `cached`, with no new refresh until the failure is a
        /// window old.
        #[tokio::test]
        async fn a_stale_entry_whose_refresh_failed_is_served_without_a_new_child() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                listed(count.clone(), vec![model("nova", true)]),
            )
            .await;
            age_entries_for_tests(
                CodingAgentKind::ClaudeCode,
                Some(&fake.profile),
                FRESH_FOR + Duration::from_secs(1),
            );
            read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::Failed("timed out".into())),
            )
            .await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            let out = read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::Failed("timed out".into())),
            )
            .await;
            assert_eq!(out.source, CatalogSource::Cached);
            assert_eq!(out.signed_in, Some(true));
            assert!(!out.refreshing);
            assert_eq!(ids(&out.models), ["nova"]);
            assert_eq!(count.load(Ordering::SeqCst), 2);
            let _ =
                std::fs::remove_file(disk_path(CodingAgentKind::ClaudeCode, Some(&fake.profile)));
        }

        /// A person who signs in and presses "Check again": the status probe
        /// saw the sign-in after the remembered sign-out, so the sign-out ends
        /// and the next read asks the CLI. A probe that started before the
        /// sign-out was recorded ends nothing.
        #[tokio::test]
        async fn a_sign_in_the_status_probe_saw_ends_a_remembered_sign_out() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let kind = CodingAgentKind::ClaudeCode;
            let profile = Some(fake.profile.as_path());
            let count = Arc::new(AtomicUsize::new(0));
            let before = Instant::now();
            read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::SignedOut),
            )
            .await;
            assert!(!needs_refresh(kind, &fake.exe, profile, None));
            observed_signed_in(kind, profile, before);
            assert!(!needs_refresh(kind, &fake.exe, profile, None));
            observed_signed_in(kind, profile, Instant::now());
            assert!(needs_refresh(kind, &fake.exe, profile, None));
            let out = read(
                &fake.query(),
                answering(
                    count.clone(),
                    ReaderOutcome::Listed(vec![model("sol", true)]),
                ),
            )
            .await;
            assert_eq!(out.source, CatalogSource::Live);
            assert_eq!(out.signed_in, Some(true));
            assert_eq!(count.load(Ordering::SeqCst), 2);
            let _ = std::fs::remove_file(disk_path(kind, profile));
        }

        /// The person's explicit `?refresh=true` asks the CLI even inside the
        /// window; a failed turn ([`invalidate_for`]) ends the window too.
        #[tokio::test]
        async fn a_forced_refresh_or_a_failed_turn_ends_a_remembered_failure() {
            let fake = Fake::new("codex-cli 1.0.0\n");
            let count = Arc::new(AtomicUsize::new(0));
            read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::Failed("silent".into())),
            )
            .await;
            let forced = with_forced_refresh(read(
                &fake.query(),
                answering(count.clone(), ReaderOutcome::Failed("silent".into())),
            ))
            .await;
            assert_eq!(forced.reason, Some(CatalogReason::DidNotAnswer));
            assert_eq!(count.load(Ordering::SeqCst), 2);
            invalidate_for(CodingAgentKind::ClaudeCode, Some(&fake.profile));
            let out = read(
                &fake.query(),
                answering(
                    count.clone(),
                    ReaderOutcome::Listed(vec![model("sol", true)]),
                ),
            )
            .await;
            assert_eq!(out.source, CatalogSource::Live);
            assert_eq!(count.load(Ordering::SeqCst), 3);
            let _ =
                std::fs::remove_file(disk_path(CodingAgentKind::ClaudeCode, Some(&fake.profile)));
        }
    }
}
