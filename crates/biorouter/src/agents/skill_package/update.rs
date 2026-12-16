//! Keeping skills installed from BAAM up to date (docs/extensions/skill-updates.md).
//!
//! One engine serves the daemon's schedule, `POST /skills/updates/*`, the
//! command line and the agent's tools. A run reads the declarations copy it is
//! given ([`crate::marketplace_declarations::current_load`]) and, for every
//! folder in Biorouter's own skills root:
//!
//! - a folder with a valid receipt (`receipt.rs`) is compared with the
//!   release BAAM publishes for its `registryId`: **the digest first** (a
//!   matching digest ends the evaluation, so an installed redirect stub or the
//!   current release of a retired skill is never acted on again), then a
//!   retired row (kept working, never stubbed), then the version (which only
//!   blocks a downgrade), then a superseded row (the switch), then an update;
//! - a folder with no receipt is **adopted** only on positive evidence that it
//!   is an older BAAM release ([`adoption_candidate`]); anything else is never
//!   touched.
//!
//! Only a live copy fetched in the last 25 hours acts. From a last good or
//! embedded copy the run computes states for display and changes nothing.
//! Every write goes through `install::install_in`, the one owner of the
//! per-install-id lease; this module never takes it. Edited folders are never
//! overwritten without a person, and every replaced tree is kept as a backup.
//!
//! State lives in `<state>/skill-updates/`: `state.json` (each folder's last
//! state, notices and the per-surface record of which were shown), the
//! append-only `updates.jsonl`, and `run.lock`, which keeps one run per machine.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use super::baam::{self, AssetFetcher, DigestMismatch};
use super::backup::{self, BackupEntry, BackupReason, VersionDigest};
pub use super::install::Turns;
use super::install::{self, Expect, FolderState, InstallOptions, InstallRefusal, Payload};
use super::lease::{Contention, LeaseBusy};
use super::receipt::{
    self, Door, FolderScan, Receipt, ReceiptRead, ReceiptShape, SelectionMode, UpdatesMode,
};
use super::{ImportKind, ImportPlan};
use crate::agents::skill_catalog::PACKAGE_RECORD_FILE;
use crate::agents::skills_extension::{is_builtin_skill_name, is_shipped_entry_name, SkillsClient};
use crate::marketplace_declarations::{
    Declarations, DeclarationsLoad, SkillRelease, SkillReleaseKind, SkillReleaseStatus,
    SkillReplacement,
};

/// How recent a live declarations copy must be for a run to act on it.
pub const LIVE_WITHIN: Duration = Duration::from_secs(25 * 3600);
/// At most this many archives are downloaded in one run; the rest wait.
pub const MAX_DOWNLOADS_PER_RUN: usize = 40;
/// A published digest unmatched for this long is a failure, not the lag.
pub const LAG_LIMIT: chrono::Duration = chrono::Duration::days(7);
/// A transient failure is reported after this many runs...
pub const TRANSIENT_RUNS: u32 = 3;
/// ...spanning at least this long.
pub const TRANSIENT_SPAN: chrono::Duration = chrono::Duration::hours(48);
/// The folder under the state directory.
pub const STATE_SUBDIR: &str = "skill-updates";
/// Between two scheduled runs that had a live copy. The daemon's schedule and
/// an interactive terminal session keep this one cadence
/// ([`scheduled_run_due`]).
pub const SCHEDULED_EVERY: Duration = Duration::from_secs(24 * 3600);
/// After a scheduled run that had no live copy.
pub const OFFLINE_RETRY: Duration = Duration::from_secs(3600);
/// How long applying waits for a turn in progress before it is left for the
/// next run.
pub const DEFER_LIMIT: Duration = Duration::from_secs(2 * 3600);

/// Where a skill stands, as every surface shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum UpdateState {
    /// The installed digest is the published one.
    UpToDate,
    /// Updated by the last run.
    Updated,
    /// A receipt was written for a folder that already held the release.
    Adopted,
    /// An older BAAM copy without a receipt was updated, and kept as a backup.
    AdoptedUpdated,
    /// Switched to the skill that replaced it.
    Switched,
    /// A newer release is listed, but the copy at hand cannot act (offline, or
    /// a stale declarations copy), or the run reached its download limit.
    UpdateListed,
    /// The published row says this skill was superseded; shown while the run
    /// cannot act.
    Superseded,
    /// The files differ from what was installed: a person decides.
    ChangedLocally,
    /// A superseded skill waits because some other skill holds its
    /// replacement's name.
    SwitchWaiting,
    /// The installed version is newer than the published one; never
    /// downgraded.
    NewerThanBaam,
    /// The published digest does not match the bytes at the release address
    /// yet (the lag before BAAM's listing is redeployed).
    WaitingForBaam,
    /// Something went wrong that a person should know about.
    Failed,
    /// Retired from BAAM: kept installed and working, no more updates.
    Retired,
    /// BAAM no longer lists this skill.
    NotListed,
    /// The component is gone from its bundle's release; left installed.
    NotInRelease,
    /// Named like a BAAM skill, with nothing showing it came from BAAM: never
    /// touched and never updated. Replacing it with the BAAM version starts
    /// updates.
    NotTracked,
    /// A person turned automatic updates off.
    Stopped,
}

impl UpdateState {
    /// The states that wait for a person.
    pub fn needs_person(self) -> bool {
        matches!(self, Self::ChangedLocally | Self::Failed)
    }
}

/// What a person can do about a waiting item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum PersonAction {
    /// Install the release over the changed copy, keeping it as a backup.
    Update,
    /// Switch to the replacement, keeping the changed copy as a backup.
    Switch,
}

/// One folder's state after the last run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateItem {
    /// The folder name in Biorouter's skills root.
    pub install_id: String,
    pub registry_id: Option<String>,
    pub shape: Option<ReceiptShape>,
    pub installed_version: Option<String>,
    pub available_version: Option<String>,
    /// The published digest the state was decided against.
    pub digest: Option<String>,
    pub state: UpdateState,
    /// One sentence for the person, when there is something to say.
    pub reason: Option<String>,
    /// The receipt's `updates`, or `None` for a folder without a receipt.
    pub updates: Option<UpdatesMode>,
    /// The folder has a valid receipt.
    pub managed: bool,
    /// What a person may do, for a waiting item.
    pub action: Option<PersonAction>,
    pub checked_at: String,
}

/// What the history records about one change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum HistoryResult {
    Updated,
    Adopted,
    AdoptedUpdated,
    Switched,
    Restored,
    Kept,
    HeldChanged,
    HeldNewer,
    WaitingForBaam,
    Failed,
    Retired,
    Stopped,
    Resumed,
}

/// One line of `updates.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HistoryLine {
    pub skill: String,
    pub registry_id: Option<String>,
    #[serde(default)]
    pub from: VersionDigest,
    #[serde(default)]
    pub to: VersionDigest,
    /// The published digest the run compared against.
    pub digest: Option<String>,
    pub time: String,
    pub result: HistoryResult,
    pub door: Option<String>,
    /// The backup this change kept, relative to the backup root.
    pub backup: Option<String>,
    pub reason: Option<String>,
}

/// Which surface shows a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum NoticeSurface {
    Desktop,
    Served,
    Terminal,
}

/// What a notice is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    /// An update or switch waits because the person changed their copy.
    Changed,
    /// An update failed in a way the person should know about.
    Failed,
}

/// Which surfaces have shown a notice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoticeShown {
    #[serde(default)]
    pub desktop: bool,
    #[serde(default)]
    pub served: bool,
    #[serde(default)]
    pub terminal: bool,
}

impl NoticeShown {
    fn get(&self, surface: NoticeSurface) -> bool {
        match surface {
            NoticeSurface::Desktop => self.desktop,
            NoticeSurface::Served => self.served,
            NoticeSurface::Terminal => self.terminal,
        }
    }

    fn set(&mut self, surface: NoticeSurface) {
        match surface {
            NoticeSurface::Desktop => self.desktop = true,
            NoticeSurface::Served => self.served = true,
            NoticeSurface::Terminal => self.terminal = true,
        }
    }
}

/// Something said once per surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillNotice {
    /// `<kind>:<install id>:<published digest>`, so each is said once per
    /// release.
    pub key: String,
    pub install_id: String,
    pub kind: NoticeKind,
    pub text: String,
    pub created_at: String,
    #[serde(default)]
    pub shown: NoticeShown,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemRecord {
    item: Option<SkillUpdateItem>,
    /// The last held result written to the history, and its digest, so a held
    /// state is written once per published digest.
    logged: Option<(HistoryResult, Option<String>)>,
    /// When the current published digest was first seen unmatched.
    unmatched_since: Option<(String, String)>,
    /// A transient failure: its sentence, when first seen, and in how many runs.
    transient: Option<(String, String, u32)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StateFile {
    #[serde(default)]
    items: BTreeMap<String, ItemRecord>,
    #[serde(default)]
    notices: Vec<SkillNotice>,
    last_run: Option<String>,
    /// Where the declarations the last run read came from.
    last_source: Option<String>,
    /// The last whole run that applied, or would have had its copy been live.
    /// A run that only computed states (deferring for a turn) is not one.
    #[serde(default)]
    last_applying_run: Option<ApplyingRun>,
    /// When a Biorouter took the next scheduled run, before it fetched
    /// anything ([`claim_scheduled_run`]). A run that applies clears it.
    #[serde(default)]
    run_claim: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyingRun {
    at: String,
    /// It read a live copy, so it could act.
    live: bool,
}

/// Where the engine works. The daemon and the command line use
/// [`UpdateEnv::biorouter`]; tests build one under a temporary folder.
#[derive(Debug, Clone)]
pub struct UpdateEnv {
    /// Biorouter's own skills root, the only root the engine reads.
    pub root: PathBuf,
    /// The root Biorouter seeds its shipped skills into (`refuse_shipped`).
    pub seeded_root: PathBuf,
    /// `<state>/skill-updates`.
    pub state_dir: PathBuf,
    /// The trees of BAAM releases from before the marker (adoption evidence).
    pub legacy: baam::LegacyTrees,
}

impl UpdateEnv {
    pub fn biorouter() -> Self {
        let root = install::install_root();
        Self {
            seeded_root: root.clone(),
            root,
            state_dir: crate::config::paths::Paths::in_state_dir(STATE_SUBDIR),
            legacy: baam::LegacyTrees::embedded(),
        }
    }

    fn state_path(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }

    // Not `history.jsonl`: that is the dictation history's file name, and
    // `tests/dictation_history_readers.rs` counts every literal holding it as a
    // reader of the dictation history.
    fn history_path(&self) -> PathBuf {
        self.state_dir.join("updates.jsonl")
    }

    pub fn backup_root(&self) -> PathBuf {
        backup::backup_root(&self.root)
    }
}

/// How a run may act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunMode {
    /// Apply updates, adoptions and switches. False computes states only (a
    /// run deferring for a turn in progress).
    pub apply: bool,
    /// A person asked for or approved this run: leases are waited for.
    pub person: bool,
}

impl RunMode {
    pub const SCHEDULED: RunMode = RunMode {
        apply: true,
        person: false,
    };
    pub const PERSON: RunMode = RunMode {
        apply: true,
        person: true,
    };
    pub const DISPLAY: RunMode = RunMode {
        apply: false,
        person: false,
    };
}

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunReport {
    /// `live`, `lastGood` or `embedded`.
    pub source: String,
    /// The run could act (a live copy, applying allowed).
    pub acted: bool,
    pub items: Vec<SkillUpdateItem>,
    /// Install ids changed by this run.
    pub changed: Vec<String>,
    /// Skill names whose files changed, for the catalog event.
    pub changed_skills: Vec<String>,
    /// Any skill failed to update in this run.
    pub failed: bool,
    /// The notices this run made that no earlier run had made.
    #[serde(default)]
    pub notices: Vec<SkillNotice>,
    /// A chat turn was running, so from there on the run changed nothing: what
    /// it left waits until the turn ends.
    #[serde(default)]
    pub deferred: bool,
}

impl RunReport {
    /// This run's result with what `earlier`, the run it continues, did.
    fn after(mut self, earlier: RunReport) -> Self {
        for (mine, theirs) in [
            (&mut self.changed, earlier.changed),
            (&mut self.changed_skills, earlier.changed_skills),
        ] {
            mine.splice(0..0, theirs);
        }
        self.notices.splice(0..0, earlier.notices);
        self.failed |= earlier.failed;
        self
    }
}

/// The run lock is held by another Biorouter.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Another Biorouter is updating skills right now. Try again in a moment.")]
pub struct RunBusy;

/// The held run lock, let go when dropped. Closing the file is not enough: a
/// program another thread is starting holds a copy of it for a moment, and the
/// lock would last until that copy closes.
#[derive(Debug)]
pub struct RunLock(std::fs::File);

impl Drop for RunLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

/// Hold the machine-wide run lock: skip at once, or wait up to `wait`.
pub fn acquire_run_lock(env: &UpdateEnv, wait: Option<Duration>) -> Result<RunLock> {
    std::fs::create_dir_all(&env.state_dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(env.state_dir.join("run.lock"))?;
    let deadline = wait.map(|w| std::time::Instant::now() + w);
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(RunLock(file)),
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                match deadline {
                    Some(at) if std::time::Instant::now() < at => {
                        std::thread::sleep(Duration::from_millis(200))
                    }
                    _ => bail!(RunBusy),
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn source_name(load: &DeclarationsLoad) -> &'static str {
    match load.source {
        crate::marketplace::MarketplaceCatalogSource::Live => "live",
        crate::marketplace::MarketplaceCatalogSource::LastGood => "lastGood",
        crate::marketplace::MarketplaceCatalogSource::Embedded => "embedded",
    }
}

/// Whether a scheduled run is due at the daemon's cadence: no whole run has
/// applied yet, or the last one is older than [`SCHEDULED_EVERY`] (or than
/// [`OFFLINE_RETRY`] when it had no live copy), and no Biorouter claimed the
/// next one in the last [`OFFLINE_RETRY`] ([`claim_scheduled_run`]). An
/// interactive terminal session asks this before it fetches or walks anything.
pub fn scheduled_run_due(env: &UpdateEnv) -> bool {
    scheduled_run_due_at(env, chrono::Utc::now())
}

/// [`scheduled_run_due`] at `now`. A last run or a claim stamped after `now` (a
/// clock that moved back) counts as due rather than as never due again.
pub fn scheduled_run_due_at(env: &UpdateEnv, now: chrono::DateTime<chrono::Utc>) -> bool {
    run_due(&read_state(env), now)
}

fn run_due(state: &StateFile, now: chrono::DateTime<chrono::Utc>) -> bool {
    let within = |at: &str, wait: Duration| {
        chrono::DateTime::parse_from_rfc3339(at)
            .ok()
            .and_then(|at| {
                now.signed_duration_since(at.with_timezone(&chrono::Utc))
                    .to_std()
                    .ok()
            })
            .is_some_and(|elapsed| elapsed < wait)
    };
    let ran = state.last_applying_run.as_ref().is_some_and(|last| {
        let wait = if last.live {
            SCHEDULED_EVERY
        } else {
            OFFLINE_RETRY
        };
        within(&last.at, wait)
    });
    let claimed = state
        .run_claim
        .as_deref()
        .is_some_and(|at| within(at, OFFLINE_RETRY));
    !ran && !claimed
}

/// Take the scheduled run that is due: true for the one caller that does,
/// false for every other until that run applies or its claim is an hour old (a
/// session that closed before its run finished). Stamped before anything is
/// fetched, so sessions opened together make one fetch between them.
pub fn claim_scheduled_run(env: &UpdateEnv) -> Result<bool> {
    claim_with(env, chrono::Utc::now)
}

/// [`claim_scheduled_run`] at `now`.
pub fn claim_scheduled_run_at(env: &UpdateEnv, now: chrono::DateTime<chrono::Utc>) -> Result<bool> {
    claim_with(env, || now)
}

/// `clock` is read once the state is locked. A caller that read it first and
/// then waited for the lock would find the winner's claim ahead of its own
/// time, which reads as a clock that moved back, and take the run as well.
fn claim_with(
    env: &UpdateEnv,
    clock: impl FnOnce() -> chrono::DateTime<chrono::Utc>,
) -> Result<bool> {
    with_state(env, |state| {
        let now = clock();
        let due = run_due(state, now);
        if due {
            state.run_claim = Some(now.to_rfc3339());
        }
        due
    })
}

/// Wait until `busy` answers false, looking every `step` for up to `limit`.
/// Returns whether it became idle. The daemon's schedule waits on its turns
/// with it, and a terminal session on its own.
pub async fn wait_until_idle(busy: impl Fn() -> bool, step: Duration, limit: Duration) -> bool {
    let started = tokio::time::Instant::now();
    while busy() {
        if started.elapsed() >= limit {
            return false;
        }
        tokio::time::sleep(step).await;
    }
    true
}

/// The declarations copy an on-demand check reads: a fresh fetch, unless a
/// live copy is under a minute old, so a check right after a start or an
/// install reuses that fetch.
pub async fn fresh_load() -> DeclarationsLoad {
    let current = crate::marketplace_declarations::current_load();
    if current.is_live_within(Duration::from_secs(60)) {
        return current;
    }
    crate::marketplace_declarations::refresh().await;
    crate::marketplace_declarations::current_load()
}

/// One run with the real downloader, under the machine-wide run lock:
/// `wait` is how long to wait for a run in progress (`None` skips at once,
/// as the schedule does). Announces what changed to every window.
pub async fn check_now(
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    mode: RunMode,
    wait: Option<Duration>,
    sessions: Option<&crate::session::SessionManager>,
) -> Result<RunReport> {
    check_with(env, load, Check::All(mode), wait, sessions, None).await
}

/// A person's request for ordinary updates by install id. Like a full check,
/// it waits for leases and never grants permission to replace local edits.
pub async fn check_selected_now(
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    ids: &[String],
    sessions: Option<&crate::session::SessionManager>,
) -> Result<RunReport> {
    check_with(
        env,
        load,
        Check::Selected(ids),
        Some(Duration::from_secs(30)),
        sessions,
        None,
    )
    .await
}

/// A run nobody asked for ([`RunMode::SCHEDULED`]), which looks at `turns`
/// before each folder it changes and changes nothing more once a turn runs
/// ([`RunReport::deferred`]).
pub async fn check_between_turns(
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    wait: Option<Duration>,
    sessions: Option<&crate::session::SessionManager>,
    turns: &Turns,
) -> Result<RunReport> {
    check_with(
        env,
        load,
        Check::All(RunMode::SCHEDULED),
        wait,
        sessions,
        Some(turns),
    )
    .await
}

enum Check<'a> {
    All(RunMode),
    Selected(&'a [String]),
}

async fn check_with(
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    check: Check<'_>,
    wait: Option<Duration>,
    sessions: Option<&crate::session::SessionManager>,
    turns: Option<&Turns>,
) -> Result<RunReport> {
    let lock_env = env.clone();
    let _lock = blocking(move || acquire_run_lock(&lock_env, wait)).await??;
    let fetcher = baam::HttpAssetFetcher;
    let engine = Engine {
        env: env.clone(),
        fetcher: &fetcher,
        sessions,
        turns: turns.cloned(),
    };
    let report = engine.check(load, check).await?;
    announce(&report);
    Ok(report)
}

/// The run the daemon's schedule and a terminal session make: once no turn
/// runs, and again each time a turn that starts meanwhile ends, for up to
/// `limit` in all, until a run had nothing left to leave for later. `None`
/// when the turns never stopped, so nothing ran. A run with no live copy
/// changes nothing, so it does not wait.
pub async fn run_between_turns(
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    sessions: Option<&crate::session::SessionManager>,
    turns: &Turns,
    step: Duration,
    limit: Duration,
) -> Option<Result<RunReport>> {
    between_turns(turns, load.is_live_within(LIVE_WITHIN), step, limit, || {
        check_between_turns(env, load, None, sessions, turns)
    })
    .await
}

/// [`run_between_turns`] over any `run`.
async fn between_turns<F>(
    turns: &Turns,
    live: bool,
    step: Duration,
    limit: Duration,
    run: impl Fn() -> F,
) -> Option<Result<RunReport>>
where
    F: std::future::Future<Output = Result<RunReport>>,
{
    let started = tokio::time::Instant::now();
    let mut done: Option<RunReport> = None;
    loop {
        let left = limit.saturating_sub(started.elapsed());
        if live && !wait_until_idle(|| turns.running(), step, left).await {
            return done.map(Ok);
        }
        let report = match (run().await, done.take()) {
            (Ok(report), Some(earlier)) => report.after(earlier),
            (Ok(report), None) => report,
            (Err(error), Some(earlier)) => {
                tracing::debug!(error = %format!("{error:#}"), "the rest of a skill update run");
                return Some(Ok(earlier));
            }
            (Err(error), None) => return Some(Err(error)),
        };
        if !report.deferred || started.elapsed() >= limit {
            return Some(Ok(report));
        }
        done = Some(report);
        tokio::time::sleep(step).await;
    }
}

/// [`Engine::apply_waiting`] with the real downloader, under the run lock.
pub async fn apply_now(
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    ids: &[String],
    sessions: Option<&crate::session::SessionManager>,
) -> Result<RunReport> {
    let lock_env = env.clone();
    let _lock =
        blocking(move || acquire_run_lock(&lock_env, Some(Duration::from_secs(30)))).await??;
    let fetcher = baam::HttpAssetFetcher;
    let engine = Engine {
        env: env.clone(),
        fetcher: &fetcher,
        sessions,
        turns: None,
    };
    let report = engine.apply_waiting(load, ids).await?;
    announce(&report);
    Ok(report)
}

/// Tell every window and served browser what a run changed: the catalog's
/// install event for files that changed (reason `update`), and one
/// `updateAvailable` / `updateFailed` row per new notice, so each surface
/// claims it once. Nothing is said for a run that changed nothing.
pub fn announce(report: &RunReport) {
    let events = crate::catalog::CatalogEvents::global();
    if !report.changed_skills.is_empty() {
        events.publish_skill_package_installed(&report.changed_skills, true, None);
    }
    let of = |kind: NoticeKind| -> Vec<String> {
        report
            .notices
            .iter()
            .filter(|n| n.kind == kind)
            .map(|n| n.install_id.clone())
            .collect()
    };
    let (changed, failed) = (of(NoticeKind::Changed), of(NoticeKind::Failed));
    if !changed.is_empty() || !failed.is_empty() {
        events.publish_skill_updates_waiting(&changed, &failed);
    }
}

/// Repair what a killed process left half done in Biorouter's skills root.
/// The daemon calls this once at start, before its first run.
pub fn repair_at_start(env: &UpdateEnv) {
    install::repair_leftovers(&env.root);
}

// ---------------------------------------------------------------------------
// State, history and notices.
// ---------------------------------------------------------------------------

/// The held lock on `state.json`, let go when dropped, as [`RunLock`] is: an
/// early return or a panic between taking it and writing the file must not
/// leave it held for as long as this process keeps the file open.
#[derive(Debug)]
struct StateLock(std::fs::File);

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

fn lock_state(env: &UpdateEnv) -> Result<StateLock> {
    std::fs::create_dir_all(&env.state_dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(env.state_dir.join("state.json.lock"))?;
    fs2::FileExt::lock_exclusive(&file)?;
    Ok(StateLock(file))
}

fn with_state<T>(env: &UpdateEnv, f: impl FnOnce(&mut StateFile) -> T) -> Result<T> {
    let _lock = lock_state(env)?;
    let mut state: StateFile = std::fs::read(env.state_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let out = f(&mut state);
    let temporary = env
        .state_dir
        .join(format!(".state-{}.json", super::install::nonce()));
    let written = write_state(&state, &temporary, &env.state_path());
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written.map(|()| out)
}

fn write_state(state: &StateFile, temporary: &Path, path: &Path) -> Result<()> {
    std::fs::write(temporary, serde_json::to_vec_pretty(state)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn read_state(env: &UpdateEnv) -> StateFile {
    std::fs::read(env.state_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Append one line to the history.
pub fn append_history(env: &UpdateEnv, line: &HistoryLine) -> Result<()> {
    std::fs::create_dir_all(&env.state_dir)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(env.history_path())?;
    file.write_all(serde_json::to_string(line)?.as_bytes())?;
    file.write_all(b"\n")?;
    Ok(())
}

/// The whole history, newest first, optionally for one skill.
pub fn history(env: &UpdateEnv, skill: Option<&str>) -> Vec<HistoryLine> {
    let Ok(text) = std::fs::read_to_string(env.history_path()) else {
        return Vec::new();
    };
    let mut lines: Vec<HistoryLine> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(|line: &HistoryLine| skill.is_none_or(|s| line.skill == s))
        .collect();
    lines.reverse();
    lines
}

/// The notices not yet shown on `surface`, without marking them.
pub fn pending_notices(env: &UpdateEnv, surface: NoticeSurface) -> Vec<SkillNotice> {
    read_state(env)
        .notices
        .into_iter()
        .filter(|n| !n.shown.get(surface))
        .collect()
}

/// The notices not yet shown on `surface`, marked shown there. Only a
/// person's surface may call this (the HTTP route asks for a person; the
/// terminal claims only in an interactive session).
pub fn claim_notices(env: &UpdateEnv, surface: NoticeSurface) -> Result<Vec<SkillNotice>> {
    with_state(env, |state| {
        let mut out = Vec::new();
        for notice in state.notices.iter_mut() {
            if !notice.shown.get(surface) {
                notice.shown.set(surface);
                out.push(notice.clone());
            }
        }
        out
    })
}

/// Every managed or recognised folder's last state, with its backups and
/// latest history line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateStatus {
    #[serde(flatten)]
    pub item: SkillUpdateItem,
    pub backups: Vec<BackupEntry>,
    pub latest: Option<HistoryLine>,
}

/// The status every surface reads. No network.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdatesOverview {
    pub items: Vec<SkillUpdateStatus>,
    /// How many items wait for a person.
    pub needs_you: usize,
    pub last_run: Option<String>,
    /// Where the last run's declarations came from: `live`, `lastGood` or
    /// `embedded`.
    pub source: Option<String>,
}

/// Read the overview.
pub fn overview(env: &UpdateEnv) -> SkillUpdatesOverview {
    let state = read_state(env);
    let history = history(env, None);
    let backups_root = env.backup_root();
    let mut ids: BTreeSet<String> = state
        .items
        .iter()
        .filter(|(_, r)| r.item.is_some())
        .map(|(id, _)| id.clone())
        .collect();
    ids.extend(backup::ids(&backups_root));
    let items: Vec<SkillUpdateStatus> = ids
        .into_iter()
        .filter_map(|id| {
            let item = state
                .items
                .get(&id)
                .and_then(|r| r.item.clone())
                .or_else(|| {
                    // A folder with backups but no state yet (removed since):
                    // listed so its backups can still be restored.
                    (!backup::list(&backups_root, &id).is_empty()).then(|| SkillUpdateItem {
                        install_id: id.clone(),
                        registry_id: None,
                        shape: None,
                        installed_version: None,
                        available_version: None,
                        digest: None,
                        state: UpdateState::NotListed,
                        reason: None,
                        updates: None,
                        managed: false,
                        action: None,
                        checked_at: String::new(),
                    })
                })?;
            Some(SkillUpdateStatus {
                backups: backup::list(&backups_root, &id),
                latest: history.iter().find(|l| l.skill == id).cloned(),
                item,
            })
        })
        .collect();
    SkillUpdatesOverview {
        needs_you: items.iter().filter(|s| s.item.state.needs_person()).count(),
        items,
        last_run: state.last_run,
        source: state.last_source,
    }
}

// ---------------------------------------------------------------------------
// The run.
// ---------------------------------------------------------------------------

/// The engine: where it works, how it downloads, (optionally) the session
/// store the switch pins choices into, and (for a run nobody asked for) the
/// turns it keeps clear of.
pub struct Engine<'a> {
    pub env: UpdateEnv,
    pub fetcher: &'a dyn AssetFetcher,
    pub sessions: Option<&'a crate::session::SessionManager>,
    /// Asked before each folder is changed, and again as it is moved
    /// ([`InstallOptions::turns`]). A turn running then ends the run's
    /// changes.
    pub turns: Option<Turns>,
}

/// What one folder is, as the run found it.
// One per folder in a run, and a run walks one skills root.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
enum Found {
    Receipt(Receipt, FolderState),
    Unmanaged(FolderScan),
}

struct RunCtx<'d> {
    decl: &'d Declarations,
    live: bool,
    mode: RunMode,
    /// A person approved acting on these items ([`Engine::apply_waiting`]).
    /// Only an approval writes over a copy that may hold a person's edits; a
    /// person's "Check now" ([`RunMode::PERSON`]) waits for leases and holds
    /// edited copies exactly as a scheduled run does.
    approved: bool,
    /// A selected check cannot create a replacement or a new sibling install.
    selected_only: bool,
    downloads: usize,
    /// The last release downloaded, by registry id: components of one bundle
    /// share one download, and only one archive is held at a time.
    cached: Option<(String, Vec<u8>)>,
    report: RunReport,
    history: Vec<HistoryLine>,
    notices: Vec<SkillNotice>,
    records: BTreeMap<String, ItemRecord>,
    /// The rows as `state.json` held them when the run started, to tell the
    /// rows this run changed from the ones a person changed meanwhile.
    before: BTreeMap<String, ItemRecord>,
    now: chrono::DateTime<chrono::Utc>,
}

/// A person may stop, resume or restore a skill while a run is going: those
/// doors take the folder's lease, not the run lock. The receipt on disk then
/// says what they did, and the row this run decided earlier must not undo it in
/// `state.json`. `person_wrote` says the row changed under the run. Returns
/// whether the row was corrected.
fn keep_what_the_person_did(root: &Path, item: &mut SkillUpdateItem, person_wrote: bool) -> bool {
    let Some(receipt) = receipt::read(&root.join(&item.install_id)).valid() else {
        return false;
    };
    if !person_wrote && item.updates == Some(receipt.updates) {
        return false;
    }
    let before = item.clone();
    item.managed = true;
    item.updates = Some(receipt.updates);
    item.installed_version = receipt.installed_version().map(|v| v.to_string());
    if receipt.updates == UpdatesMode::Off {
        item.state = UpdateState::Stopped;
        item.action = None;
        item.reason = None;
    } else if item.state == UpdateState::Stopped {
        // Resumed after this run decided the row: it must not say Stopped beside
        // automatic updates until the next run looks again.
        item.state = resumed_state(item, receipt.archive_sha256.as_deref());
    }
    *item != before
}

/// What a row a person resumed says until the next run decides it again, so it never reads
/// Stopped beside automatic updates. The row keeps what its last run saw: the published
/// digest it was decided against is the installed copy's (up to date), another one (a release
/// the next run brings in), or none (BAAM did not list the skill).
fn resumed_state(item: &SkillUpdateItem, installed_sha256: Option<&str>) -> UpdateState {
    match item.digest.as_deref() {
        Some(published) if Some(published) == installed_sha256 => UpdateState::UpToDate,
        Some(_) => UpdateState::UpdateListed,
        None => UpdateState::NotListed,
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .context("a skill update task stopped")
}

impl Engine<'_> {
    /// One run. The caller holds the run lock ([`acquire_run_lock`]) and
    /// chooses the declarations copy; a scheduled run passes
    /// [`RunMode::SCHEDULED`], or [`RunMode::DISPLAY`] while deferring for a
    /// turn in progress.
    pub async fn run(&self, load: &DeclarationsLoad, mode: RunMode) -> Result<RunReport> {
        self.check(load, Check::All(mode)).await
    }

    async fn check(&self, load: &DeclarationsLoad, check: Check<'_>) -> Result<RunReport> {
        let live = load.is_live_within(LIVE_WITHIN);
        let previous = read_state(&self.env);
        // Re-read eligibility under the run lock. The page may have been open
        // since another run held an edit or the person stopped an update.
        let (mode, selected) = match check {
            Check::All(mode) => (mode, None),
            Check::Selected([]) => bail!("Select at least one skill to update."),
            Check::Selected(ids) => {
                let ids = ids
                    .iter()
                    .filter_map(|id| {
                        let item = previous.items.get(id)?.item.as_ref()?;
                        if !item.managed
                            || item.updates != Some(UpdatesMode::Auto)
                            || !matches!(
                                item.state,
                                UpdateState::UpdateListed | UpdateState::Failed
                            )
                        {
                            return None;
                        }
                        Some((id.clone(), (item.registry_id.clone()?, item.shape?)))
                    })
                    .collect();
                (RunMode::PERSON, Some(ids))
            }
        };
        let mut ctx = RunCtx {
            decl: &load.declarations,
            live,
            mode,
            approved: false,
            selected_only: selected.is_some(),
            downloads: 0,
            cached: None,
            report: RunReport {
                source: source_name(load).to_owned(),
                acted: live && mode.apply,
                ..Default::default()
            },
            history: Vec::new(),
            notices: Vec::new(),
            records: previous.items.clone(),
            before: previous.items,
            now: chrono::Utc::now(),
        };

        let root = self.env.root.clone();
        let published: BTreeSet<String> = load.declarations.skills.keys().cloned().collect();
        let found = blocking(move || survey(&root, &published, selected.as_ref())).await?;
        // Components of one bundle share one download, so they are visited
        // together, after the whole releases.
        let mut components: BTreeMap<String, Vec<(String, Receipt, FolderState)>> = BTreeMap::new();
        for (id, folder) in found {
            self.yield_to_turn(&mut ctx);
            match folder {
                Found::Receipt(receipt, state) if receipt.shape == ReceiptShape::Component => {
                    components
                        .entry(receipt.registry_id.clone())
                        .or_default()
                        .push((id, receipt, state));
                }
                Found::Receipt(receipt, state) => {
                    self.release_item(&mut ctx, &id, receipt, state).await;
                }
                Found::Unmanaged(scan) => {
                    self.adoption_item(&mut ctx, &id, scan).await;
                }
            }
        }
        for (registry_id, members) in components {
            self.yield_to_turn(&mut ctx);
            self.component_group(&mut ctx, &registry_id, members).await;
        }

        // Only a full survey can prune unseen rows or advance the cadence.
        let source = (!ctx.selected_only).then(|| source_name(load));
        self.finish(ctx, source)
    }

    fn finish(&self, ctx: RunCtx<'_>, source: Option<&str>) -> Result<RunReport> {
        for line in &ctx.history {
            append_history(&self.env, line)?;
        }
        let (applying, live) = (ctx.mode.apply, ctx.live);
        let RunCtx {
            records,
            notices,
            mut report,
            before,
            ..
        } = ctx;
        let seen: BTreeSet<String> = report.items.iter().map(|i| i.install_id.clone()).collect();
        let run_at = receipt::now_rfc3339();
        let source = source.map(str::to_owned);
        let full = source.is_some();
        let mut fresh = Vec::new();
        let mut corrected = Vec::new();
        with_state(&self.env, |state| {
            for (id, mut record) in records {
                if full && !seen.contains(&id) {
                    // A folder that is gone keeps no state.
                    state.items.remove(&id);
                    continue;
                }
                let earlier = before.get(&id);
                if !full && earlier == Some(&record) {
                    // This run did not touch the row, so what is there now stands.
                    continue;
                }
                let person_wrote = state.items.get(&id) != earlier;
                if let Some(item) = record.item.as_mut() {
                    if keep_what_the_person_did(&self.env.root, item, person_wrote) {
                        corrected.push(item.clone());
                    }
                }
                state.items.insert(id, record);
            }
            if full {
                state.items.retain(|id, _| seen.contains(id));
                state.last_run = Some(run_at.clone());
                state.last_source = source.clone();
                if applying {
                    state.run_claim = None;
                    state.last_applying_run = Some(ApplyingRun {
                        at: run_at.clone(),
                        live,
                    });
                }
            }
            for notice in notices {
                if !state.notices.iter().any(|n| n.key == notice.key) {
                    fresh.push(notice.clone());
                    state.notices.push(notice);
                }
            }
            // A notice whose item no longer waits for a person is dropped.
            let waiting: BTreeSet<String> = state
                .items
                .iter()
                .filter(|(_, r)| r.item.as_ref().is_some_and(|i| i.state.needs_person()))
                .map(|(id, _)| id.clone())
                .collect();
            state.notices.retain(|n| waiting.contains(&n.install_id));
            fresh.retain(|n| waiting.contains(&n.install_id));
        })?;
        for item in corrected {
            if let Some(reported) = report
                .items
                .iter_mut()
                .find(|i| i.install_id == item.install_id)
            {
                *reported = item;
            }
        }
        report.items.sort_by(|a, b| a.install_id.cmp(&b.install_id));
        report.notices = fresh;
        // The catalog's rows carry each install's update state, so the next
        // read builds them again rather than serving the state before the run.
        crate::agents::skill_catalog::invalidate();
        Ok(report)
    }

    // -- turns -------------------------------------------------------------

    /// Stop changing folders once a turn runs: the rest of the run computes
    /// states only, as a run that deferred from the start does, and is not the
    /// run the cadence counts from. Returns whether it stopped.
    fn yield_to_turn(&self, ctx: &mut RunCtx<'_>) -> bool {
        if ctx.live && ctx.mode.apply && self.turns.as_ref().is_some_and(Turns::running) {
            self.leave_the_rest(ctx);
        }
        ctx.report.deferred
    }

    fn leave_the_rest(&self, ctx: &mut RunCtx<'_>) {
        ctx.mode.apply = false;
        ctx.report.deferred = true;
    }

    /// An item the run cannot act on now: what BAAM lists for it.
    fn listed(&self, ctx: &mut RunCtx<'_>, mut item: SkillUpdateItem, release: &SkillRelease) {
        match (effective_status(release), &release.replacement) {
            (SkillReleaseStatus::Superseded, Some(replacement)) => {
                item.state = UpdateState::Superseded;
                item.reason = Some(format!(
                    "Replaced in BAAM by {}.",
                    replacement_name(replacement)
                ));
            }
            _ => item.state = UpdateState::UpdateListed,
        }
        self.record(ctx, item);
    }

    // -- recording ---------------------------------------------------------

    fn record(&self, ctx: &mut RunCtx<'_>, item: SkillUpdateItem) {
        let record = ctx.records.entry(item.install_id.clone()).or_default();
        if !matches!(
            item.state,
            UpdateState::WaitingForBaam | UpdateState::Failed
        ) {
            record.unmatched_since = None;
        }
        if item.state != UpdateState::Failed {
            record.transient = None;
        }
        record.item = Some(item.clone());
        ctx.report.items.retain(|i| i.install_id != item.install_id);
        ctx.report.items.push(item);
    }

    /// Write a held state to the history once per published digest.
    fn log_once(&self, ctx: &mut RunCtx<'_>, line: HistoryLine) {
        let record = ctx.records.entry(line.skill.clone()).or_default();
        let key = (line.result, line.digest.clone());
        if record.logged.as_ref() == Some(&key) {
            return;
        }
        record.logged = Some(key);
        ctx.history.push(line);
    }

    fn log(&self, ctx: &mut RunCtx<'_>, line: HistoryLine) {
        let record = ctx.records.entry(line.skill.clone()).or_default();
        record.logged = Some((line.result, line.digest.clone()));
        ctx.history.push(line);
    }

    fn notice(
        &self,
        ctx: &mut RunCtx<'_>,
        kind: NoticeKind,
        id: &str,
        digest: Option<&str>,
        text: String,
    ) {
        let kind_name = match kind {
            NoticeKind::Changed => "changed",
            NoticeKind::Failed => "failed",
        };
        let key = format!("{kind_name}:{id}:{}", digest.unwrap_or("-"));
        if ctx.notices.iter().any(|n| n.key == key) {
            return;
        }
        ctx.notices.push(SkillNotice {
            key,
            install_id: id.to_owned(),
            kind,
            text,
            created_at: receipt::now_rfc3339(),
            shown: NoticeShown::default(),
        });
    }

    fn base_item(
        &self,
        ctx: &RunCtx<'_>,
        id: &str,
        receipt: Option<&Receipt>,
        release: Option<&SkillRelease>,
        state: UpdateState,
    ) -> SkillUpdateItem {
        SkillUpdateItem {
            install_id: id.to_owned(),
            registry_id: receipt
                .map(|r| r.registry_id.clone())
                .or_else(|| release.map(|r| r.id.clone())),
            shape: receipt.map(|r| r.shape),
            installed_version: receipt
                .and_then(|r| r.installed_version())
                .map(|v| v.to_string()),
            available_version: release.map(|r| r.version.to_string()),
            digest: release.map(|r| r.sha256.clone()),
            state,
            reason: None,
            updates: receipt.map(|r| r.updates),
            managed: receipt.is_some(),
            action: None,
            checked_at: ctx.now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        }
    }

    // One history line's fields, named at each call site; a struct for them
    // would be HistoryLine itself.
    #[allow(clippy::too_many_arguments)]
    fn line(
        &self,
        id: &str,
        registry_id: Option<&str>,
        from: VersionDigest,
        release: Option<&SkillRelease>,
        result: HistoryResult,
        door: Option<Door>,
        backup: Option<String>,
        reason: Option<String>,
    ) -> HistoryLine {
        HistoryLine {
            skill: id.to_owned(),
            registry_id: registry_id.map(str::to_owned),
            from,
            to: VersionDigest {
                version: release.map(|r| r.version.to_string()),
                sha256: release.map(|r| r.sha256.clone()),
            },
            digest: release.map(|r| r.sha256.clone()),
            time: receipt::now_rfc3339(),
            result,
            door: door.map(door_name),
            backup,
            reason,
        }
    }

    // -- downloads ---------------------------------------------------------

    /// The release's bytes, checked against its published digest, planned.
    /// `Ok(None)` when the run reached its download limit.
    async fn release_plan(
        &self,
        ctx: &mut RunCtx<'_>,
        release: &SkillRelease,
        door: Door,
    ) -> Result<Option<ImportPlan>> {
        let bytes = match &ctx.cached {
            Some((id, bytes)) if *id == release.id => bytes.clone(),
            _ => {
                if ctx.downloads >= MAX_DOWNLOADS_PER_RUN {
                    return Ok(None);
                }
                ctx.downloads += 1;
                ctx.cached = None;
                let bytes = self.fetcher.fetch(&release.address()).await?;
                ctx.cached = Some((release.id.clone(), bytes.clone()));
                bytes
            }
        };
        let release = release.clone();
        let plan = blocking(move || {
            baam::plan_release_bytes(&release.id, &bytes, Some(&release), true, door).map(|plan| {
                match plan.kind {
                    ImportKind::Bundle => plan.as_bundle(),
                    ImportKind::Single => plan,
                }
            })
        })
        .await??;
        Ok(Some(plan))
    }

    /// Record a download or plan failure: the lag window, a transient failure
    /// or a lasting one.
    fn download_failed(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        release: &SkillRelease,
        error: &anyhow::Error,
    ) {
        let id = item.install_id.clone();
        if error.downcast_ref::<DigestMismatch>().is_some() {
            let record = ctx.records.entry(id.clone()).or_default();
            let since = match &record.unmatched_since {
                Some((digest, at)) if *digest == release.sha256 => at.clone(),
                _ => ctx.now.to_rfc3339(),
            };
            record.unmatched_since = Some((release.sha256.clone(), since.clone()));
            let first = chrono::DateTime::parse_from_rfc3339(&since)
                .map(|t| t.with_timezone(&chrono::Utc))
                .unwrap_or(ctx.now);
            if ctx.now - first >= LAG_LIMIT {
                let name = id.clone();
                item.state = UpdateState::Failed;
                item.reason = Some(format!(
                    "BAAM lists a different file for {name} than the one published at its release \
                     address, and has for 7 days. This is a problem in BAAM, not on this computer; \
                     your installed copy keeps working."
                ));
                let line = self.line(
                    &id,
                    Some(&release.id),
                    item_from(&item),
                    Some(release),
                    HistoryResult::Failed,
                    None,
                    None,
                    item.reason.clone(),
                );
                self.log_once(ctx, line);
                self.notice(
                    ctx,
                    NoticeKind::Failed,
                    &id,
                    Some(&release.sha256),
                    item.reason.clone().unwrap_or_default(),
                );
                ctx.report.failed = true;
                let record = ctx.records.entry(id.clone()).or_default();
                let since = record.unmatched_since.clone();
                self.record(ctx, item);
                ctx.records.entry(id).or_default().unmatched_since = since;
                return;
            }
            item.state = UpdateState::WaitingForBaam;
            item.reason =
                Some("Waiting for BAAM's listing to catch up with the latest release.".to_owned());
            let line = self.line(
                &id,
                Some(&release.id),
                item_from(&item),
                Some(release),
                HistoryResult::WaitingForBaam,
                None,
                None,
                None,
            );
            self.log_once(ctx, line);
            let since = ctx
                .records
                .entry(id.clone())
                .or_default()
                .unmatched_since
                .clone();
            self.record(ctx, item);
            ctx.records.entry(id).or_default().unmatched_since = since;
            return;
        }
        self.transient_failure(ctx, item, Some(release), format!("{error:#}"));
    }

    /// A failure that may pass on its own: reported only once the same one
    /// has been seen in three runs spanning at least 48 hours.
    fn transient_failure(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        release: Option<&SkillRelease>,
        reason: String,
    ) {
        let id = item.install_id.clone();
        let record = ctx.records.entry(id.clone()).or_default();
        let (first, runs) = match &record.transient {
            Some((_, first, runs)) => (first.clone(), runs + 1),
            None => (ctx.now.to_rfc3339(), 1),
        };
        record.transient = Some((reason.clone(), first.clone(), runs));
        let first_at = chrono::DateTime::parse_from_rfc3339(&first)
            .map(|t| t.with_timezone(&chrono::Utc))
            .unwrap_or(ctx.now);
        let transient = record.transient.clone();
        if runs >= TRANSIENT_RUNS && ctx.now - first_at >= TRANSIENT_SPAN {
            item.state = UpdateState::Failed;
            item.reason = Some(format!("Biorouter could not update {id}: {reason}"));
            let line = self.line(
                &id,
                item.registry_id.as_deref(),
                item_from(&item),
                release,
                HistoryResult::Failed,
                None,
                None,
                item.reason.clone(),
            );
            self.log_once(ctx, line);
            self.notice(
                ctx,
                NoticeKind::Failed,
                &id,
                release.map(|r| r.sha256.as_str()),
                item.reason.clone().unwrap_or_default(),
            );
            ctx.report.failed = true;
        } else {
            // Not yet reported: the previous state stands, with a quiet note.
            item.state = UpdateState::UpdateListed;
            item.reason = Some("Biorouter will try again at its next check.".to_owned());
        }
        self.record(ctx, item);
        ctx.records.entry(id).or_default().transient = transient;
    }

    /// A failure that will not pass on its own: reported once per digest.
    fn lasting_failure(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        release: Option<&SkillRelease>,
        reason: String,
    ) {
        let id = item.install_id.clone();
        item.state = UpdateState::Failed;
        item.reason = Some(reason.clone());
        let line = self.line(
            &id,
            item.registry_id.as_deref(),
            item_from(&item),
            release,
            HistoryResult::Failed,
            None,
            None,
            Some(reason.clone()),
        );
        self.log_once(ctx, line);
        self.notice(
            ctx,
            NoticeKind::Failed,
            &id,
            release.map(|r| r.sha256.as_str()),
            reason,
        );
        ctx.report.failed = true;
        self.record(ctx, item);
    }

    fn held_changed(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        release: &SkillRelease,
        action: PersonAction,
    ) {
        let id = item.install_id.clone();
        item.state = UpdateState::ChangedLocally;
        item.action = Some(action);
        let text = match action {
            PersonAction::Update => format!(
                "{id} {} is available. You changed your copy, so it was not updated.",
                release.version
            ),
            PersonAction::Switch => {
                format!("{id} was replaced in BAAM. You changed your copy, so it was not switched.")
            }
        };
        item.reason = Some(text.clone());
        // A run that cannot act (a check that only looks, or no live copy)
        // says the same, and leaves the history line and the notice to the
        // run that holds the copy.
        if ctx.live && ctx.mode.apply {
            let line = self.line(
                &id,
                item.registry_id.as_deref(),
                item_from(&item),
                Some(release),
                HistoryResult::HeldChanged,
                None,
                None,
                None,
            );
            self.log_once(ctx, line);
            self.notice(ctx, NoticeKind::Changed, &id, Some(&release.sha256), text);
        }
        self.record(ctx, item);
    }

    // -- whole releases ----------------------------------------------------

    #[allow(clippy::too_many_lines)]
    async fn release_item(
        &self,
        ctx: &mut RunCtx<'_>,
        id: &str,
        receipt: Receipt,
        state: FolderState,
    ) {
        let release = ctx.decl.skill_release(&receipt.registry_id).cloned();
        let mut item = self.base_item(
            ctx,
            id,
            Some(&receipt),
            release.as_ref(),
            UpdateState::UpToDate,
        );
        if receipt.updates == UpdatesMode::Off {
            item.state = UpdateState::Stopped;
            self.record(ctx, item);
            return;
        }
        let Some(release) = release else {
            item.state = UpdateState::NotListed;
            self.record(ctx, item);
            return;
        };
        // 1. The digest first: a match ends the evaluation.
        if receipt.archive_sha256.as_deref() == Some(release.sha256.as_str()) {
            if receipt.declared_version.is_none() && ctx.live && ctx.mode.apply {
                let mut confirmed = receipt.clone();
                confirmed.declared_version = Some(release.version.to_string());
                let _ = self
                    .write_receipt(confirmed, Expect::Receipt(state.clone()), ctx.mode)
                    .await;
                item.installed_version = Some(release.version.to_string());
            }
            self.record(ctx, item);
            return;
        }
        // 2. Retired, or superseded by nothing Biorouter can switch to.
        let status = effective_status(&release);
        if status == SkillReleaseStatus::Retired {
            item.state = UpdateState::Retired;
            item.reason =
                Some("Retired from BAAM. It keeps working and gets no more updates.".to_owned());
            let line = self.line(
                id,
                Some(&release.id),
                item_from(&item),
                Some(&release),
                HistoryResult::Retired,
                None,
                None,
                None,
            );
            self.log_once(ctx, line);
            self.record(ctx, item);
            return;
        }
        // 3. The version only blocks a downgrade.
        if receipt
            .installed_version()
            .is_some_and(|installed| release.version < installed)
        {
            item.state = UpdateState::NewerThanBaam;
            item.reason =
                Some("Your copy is newer than the one BAAM lists, so it is kept.".to_owned());
            let line = self.line(
                id,
                Some(&release.id),
                item_from(&item),
                Some(&release),
                HistoryResult::HeldNewer,
                None,
                None,
                None,
            );
            self.log_once(ctx, line);
            self.record(ctx, item);
            return;
        }
        if status == SkillReleaseStatus::Superseded {
            let Some(replacement) = release.replacement.clone() else {
                return;
            };
            if ctx.selected_only || !ctx.live || !ctx.mode.apply {
                // A copy the person changed is held as a run that acts would
                // hold it, and nothing is changed.
                let dir = self.env.root.join(id);
                let edits = !state.scan.edits(&receipt.files).is_empty();
                if folder_is_stub_for(&dir, &replacement) {
                    if edits {
                        self.held_changed(ctx, item, &release, PersonAction::Update);
                        return;
                    }
                } else if receipt.archive_sha256.is_none() || edits {
                    self.held_changed(ctx, item, &release, PersonAction::Switch);
                    return;
                }
                item.state = UpdateState::Superseded;
                item.reason = Some(format!(
                    "Replaced in BAAM by {}.",
                    replacement_name(&replacement)
                ));
                self.record(ctx, item);
                return;
            }
            // A folder that already is the redirect stub: the stub release was
            // republished. Refreshed like any update, with no backup.
            let dir = self.env.root.join(id);
            if folder_is_stub_for(&dir, &replacement) {
                if state.scan.edits(&receipt.files).is_empty() {
                    self.apply_update(
                        ctx,
                        item,
                        &receipt,
                        Expect::Receipt(state),
                        &release,
                        None,
                        Door::Update,
                    )
                    .await;
                } else {
                    self.held_changed(ctx, item, &release, PersonAction::Update);
                }
                return;
            }
            let edited =
                receipt.archive_sha256.is_none() || !state.scan.edits(&receipt.files).is_empty();
            if edited && !ctx.approved {
                self.held_changed(ctx, item, &release, PersonAction::Switch);
                return;
            }
            let backup = if edited {
                BackupReason::Changed
            } else {
                BackupReason::Switch
            };
            self.switch(
                ctx,
                item,
                Expect::Receipt(state),
                &release,
                &replacement,
                backup,
            )
            .await;
            return;
        }
        // 4. An update exists, equal versions included. A copy the person
        // changed is held whether or not this run may act.
        if receipt.archive_sha256.is_none() || !state.scan.edits(&receipt.files).is_empty() {
            self.held_changed(ctx, item, &release, PersonAction::Update);
            return;
        }
        if !(ctx.live && ctx.mode.apply) {
            item.state = UpdateState::UpdateListed;
            self.record(ctx, item);
            return;
        }
        self.apply_update(
            ctx,
            item,
            &receipt,
            Expect::Receipt(state),
            &release,
            Some(BackupReason::Update),
            Door::Update,
        )
        .await;
    }

    /// Download, check and install one release over a folder.
    #[allow(clippy::too_many_arguments)]
    async fn apply_update(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        receipt: &Receipt,
        expect: Expect,
        release: &SkillRelease,
        backup: Option<BackupReason>,
        door: Door,
    ) {
        let id = item.install_id.clone();
        let plan = match self.release_plan(ctx, release, door).await {
            Ok(Some(plan)) => plan,
            Ok(None) => {
                item.state = UpdateState::UpdateListed;
                item.reason = Some("Waits for the next check.".to_owned());
                self.record(ctx, item);
                return;
            }
            Err(error) => {
                self.download_failed(ctx, item, release, &error);
                return;
            }
        };
        let expected_kind = match receipt.shape {
            ReceiptShape::Bundle => ImportKind::Bundle,
            _ => ImportKind::Single,
        };
        if plan.id != id || plan.kind != expected_kind {
            self.lasting_failure(
                ctx,
                item,
                Some(release),
                format!(
                    "The new release of {id} is installed under another name or shape, so it was \
                     not applied. Reinstall it from BAAM to take it."
                ),
            );
            return;
        }
        let options = InstallOptions {
            expect,
            backup,
            contention: self.contention(ctx.mode),
            registry_hint: Some(receipt.registry_id.clone()),
            turns: self.turns.clone(),
        };
        let from = VersionDigest {
            version: receipt.installed_version().map(|v| v.to_string()),
            sha256: receipt.archive_sha256.clone(),
        };
        match self.install(plan.clone(), options).await {
            Ok(_) => {
                let kept = self.newest_backup(&id, backup);
                item.state = UpdateState::Updated;
                item.installed_version = Some(release.version.to_string());
                item.reason = None;
                let line = self.line(
                    &id,
                    Some(&release.id),
                    from,
                    Some(release),
                    HistoryResult::Updated,
                    Some(door),
                    kept,
                    None,
                );
                self.log(ctx, line);
                ctx.report.changed.push(id.clone());
                ctx.report
                    .changed_skills
                    .extend(plan.components.iter().map(|c| c.name.clone()));
                self.record(ctx, item);
            }
            Err(error) => self.install_failed(ctx, item, release, error, PersonAction::Update),
        }
    }

    fn install_failed(
        &self,
        ctx: &mut RunCtx<'_>,
        item: SkillUpdateItem,
        release: &SkillRelease,
        error: anyhow::Error,
        action: PersonAction,
    ) {
        match error.downcast_ref::<InstallRefusal>() {
            Some(InstallRefusal::Changed(_)) if self.stopped_meanwhile(&item) => {
                // The person stopped it, or restored a copy, while this run was
                // at it: the receipt changed, not their files.
                let mut item = item;
                item.state = UpdateState::Stopped;
                item.updates = Some(UpdatesMode::Off);
                item.action = None;
                item.reason = None;
                self.record(ctx, item);
            }
            Some(InstallRefusal::Changed(_)) => self.held_changed(ctx, item, release, action),
            Some(InstallRefusal::Gone(_)) => {
                ctx.records.remove(&item.install_id);
            }
            Some(InstallRefusal::TurnRunning(_)) => {
                self.leave_the_rest(ctx);
                self.listed(ctx, item, release);
            }
            _ if error.downcast_ref::<LeaseBusy>().is_some() => {
                let mut item = item;
                item.state = UpdateState::UpdateListed;
                item.reason = Some("Waits for the next check.".to_owned());
                self.record(ctx, item);
            }
            _ => self.transient_failure(ctx, item, Some(release), format!("{error:#}")),
        }
    }

    /// The item was decided with automatic updates on, and its receipt now
    /// says off: a person's stop or restore landed during the run.
    fn stopped_meanwhile(&self, item: &SkillUpdateItem) -> bool {
        item.updates != Some(UpdatesMode::Off)
            && receipt::read(&self.env.root.join(&item.install_id))
                .valid()
                .is_some_and(|r| r.updates == UpdatesMode::Off)
    }

    fn contention(&self, mode: RunMode) -> Contention {
        if mode.person {
            Contention::PERSON
        } else {
            Contention::Skip
        }
    }

    fn newest_backup(&self, id: &str, reason: Option<BackupReason>) -> Option<String> {
        reason?;
        backup::list(&self.env.backup_root(), id)
            .into_iter()
            .next()
            .map(|b| b.name)
    }

    async fn install(
        &self,
        plan: ImportPlan,
        options: InstallOptions,
    ) -> Result<install::InstalledPackage> {
        let (seeded, root) = (self.env.seeded_root.clone(), self.env.root.clone());
        blocking(move || install::install_in(&seeded, Payload::Plan(&plan), &root, &options))
            .await?
    }

    async fn write_receipt(&self, receipt: Receipt, expect: Expect, mode: RunMode) -> Result<()> {
        let (seeded, root) = (self.env.seeded_root.clone(), self.env.root.clone());
        let options = InstallOptions {
            expect,
            backup: None,
            contention: self.contention(mode),
            registry_hint: None,
            // A receipt is one file beside the skill's own; no folder moves.
            turns: None,
        };
        blocking(move || {
            install::install_in(
                &seeded,
                Payload::Receipt(Box::new(receipt)),
                &root,
                &options,
            )
        })
        .await??;
        Ok(())
    }

    // -- the switch ----------------------------------------------------------

    /// Switch a superseded skill: check the stub release names the row's
    /// replacement, install the replacement (or find it), pin the choices, and
    /// only then turn the old folder into the stub.
    #[allow(clippy::too_many_lines)]
    async fn switch(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        expect: Expect,
        release: &SkillRelease,
        replacement: &SkillReplacement,
        backup: BackupReason,
    ) {
        let id = item.install_id.clone();
        let target = replacement_name(replacement);
        let stub = match self.release_plan(ctx, release, Door::Switch).await {
            Ok(Some(plan)) => plan,
            Ok(None) => {
                item.state = UpdateState::Superseded;
                item.reason = Some("Waits for the next check.".to_owned());
                self.record(ctx, item);
                return;
            }
            Err(error) => {
                self.download_failed(ctx, item, release, &error);
                return;
            }
        };
        // 1. The published stub must agree with the row.
        let Some(targets) = stub_targets(&stub, &replacement.as_declared()) else {
            self.lasting_failure(
                ctx,
                item,
                Some(release),
                format!("BAAM's listing and its release for {id} disagree about what replaced it."),
            );
            return;
        };
        if stub.id != id {
            self.lasting_failure(
                ctx,
                item,
                Some(release),
                format!("BAAM's release for {id} installs under another name."),
            );
            return;
        }
        // 3. The replacement, only where Biorouter manages it.
        if let SkillReplacement::Catalog(replacement_id) = replacement {
            match self
                .replacement_ready(ctx, replacement_id, targets.values())
                .await
            {
                Ok(()) => {}
                Err(SwitchBlock::NotReady(reason)) => {
                    item.state = UpdateState::Superseded;
                    item.reason = Some(reason);
                    self.record(ctx, item);
                    return;
                }
                Err(SwitchBlock::InTheWay(place)) => {
                    item.state = UpdateState::SwitchWaiting;
                    item.reason = Some(format!(
                        "A skill named {replacement_id} in {place} is in the way. Biorouter will \
                         switch {id} to the BAAM {replacement_id} once that one is renamed or \
                         removed."
                    ));
                    self.record(ctx, item);
                    return;
                }
                Err(SwitchBlock::Failed(error)) if turn_running(&error) => {
                    self.install_failed(ctx, item, release, error, PersonAction::Switch);
                    return;
                }
                Err(SwitchBlock::Failed(error)) => {
                    let replacement_release = ctx.decl.skill_release(replacement_id).cloned();
                    match replacement_release {
                        Some(r) => self.download_failed(ctx, item, &r, &error),
                        None => {
                            self.transient_failure(ctx, item, Some(release), format!("{error:#}"))
                        }
                    }
                    return;
                }
            }
        }
        if self.yield_to_turn(ctx) {
            self.listed(ctx, item, release);
            return;
        }
        // 4. The choices are carried. A stub write that then fails (the lease
        // is held, a turn started, or the person edited the folder while the
        // stub downloaded) leaves these pins in place, and that is harmless:
        // they name only the replacement, which is installed by now, so the
        // old skill keeps working with every choice it had, and the switch
        // that lands later finds nothing more to pin
        // (`a_switch_that_stops_after_pinning_leaves_the_old_skill_working`).
        let dir = self.env.root.join(&id);
        self.carry_choices(&id, &dir, &targets).await;
        // 5. Only then the stub.
        let registry_hint = item.registry_id.clone();
        let from = VersionDigest {
            version: item.installed_version.clone(),
            sha256: match &expect {
                Expect::Receipt(state) => state
                    .receipt
                    .as_ref()
                    .and_then(|r| r.archive_sha256.clone()),
                _ => None,
            },
        };
        let options = InstallOptions {
            expect,
            backup: Some(backup),
            contention: self.contention(ctx.mode),
            registry_hint,
            turns: self.turns.clone(),
        };
        match self.install(stub.clone(), options).await {
            Ok(_) => {
                let kept = self.newest_backup(&id, Some(backup));
                item.state = UpdateState::Switched;
                item.reason = Some(format!("Moved to {target}."));
                item.installed_version = Some(release.version.to_string());
                let line = self.line(
                    &id,
                    Some(&release.id),
                    from,
                    Some(release),
                    HistoryResult::Switched,
                    Some(Door::Switch),
                    kept,
                    Some(format!("replaced by {target}")),
                );
                self.log(ctx, line);
                ctx.report.changed.push(id.clone());
                ctx.report
                    .changed_skills
                    .extend(stub.components.iter().map(|c| c.name.clone()));
                self.record(ctx, item);
            }
            Err(error) => self.install_failed(ctx, item, release, error, PersonAction::Switch),
        }
    }

    /// Pin every choice saved under the skills in `dir` onto their targets
    /// (`targets`: skill name to redirect target), with the rule the stub's
    /// redirect applies at read time, before the stub takes the folder. Best
    /// effort, as a removal's pins are: what could not be kept is logged.
    async fn carry_choices(&self, id: &str, dir: &Path, targets: &BTreeMap<String, String>) {
        let Some(sessions) = self.sessions else {
            return;
        };
        let current = crate::agents::skill_catalog::current().skills();
        let kept = crate::agents::skill_redirects::keep_choices_through_switch(
            sessions, &current, dir, targets,
        )
        .await;
        let problems = kept.all_problems();
        if !problems.is_empty() {
            tracing::warn!(
                "switching `{id}`: some saved skill choices could not be kept: {problems:?}"
            );
        }
    }

    /// Make sure the catalog replacement is installed in Biorouter's root from
    /// BAAM, installing it when nothing holds its name anywhere, and that it
    /// works: it is not a stub itself, and every `<replacement>/<part>` among
    /// the stub's `targets` is a working skill inside it. An older copy that
    /// lacks the part would leave the stub leading nowhere.
    async fn replacement_ready(
        &self,
        ctx: &mut RunCtx<'_>,
        replacement_id: &str,
        targets: impl IntoIterator<Item = &String>,
    ) -> Result<(), SwitchBlock> {
        let parts: BTreeSet<String> = targets
            .into_iter()
            .filter_map(|target| target.split_once('/'))
            .filter(|(bundle, _)| *bundle == replacement_id)
            .map(|(_, part)| part.to_owned())
            .collect();
        let folder = self.env.root.join(replacement_id);
        if folder.is_dir() {
            return match receipt::read(&folder) {
                ReceiptRead::Valid(r)
                    if r.registry_id == replacement_id && r.shape != ReceiptShape::Component =>
                {
                    if folder_is_a_stub(&folder) {
                        return Err(SwitchBlock::itself_replaced(replacement_id));
                    }
                    match parts
                        .iter()
                        .find(|part| working_member(&self.env.root, replacement_id, part).is_none())
                    {
                        Some(part) => Err(SwitchBlock::lacks(replacement_id, part)),
                        None => Ok(()),
                    }
                }
                _ => Err(SwitchBlock::InTheWay(self.env.root.display().to_string())),
            };
        }
        let catalog = crate::agents::skill_catalog::current().skills();
        if let Some(skill) = catalog.values().find(|s| {
            s.metadata.name == replacement_id || s.bundle_name.as_deref() == Some(replacement_id)
        }) {
            return Err(SwitchBlock::InTheWay(
                skill.source_root.display().to_string(),
            ));
        }
        let Some(release) = ctx.decl.skill_release(replacement_id).cloned() else {
            return Err(SwitchBlock::Failed(anyhow::anyhow!(
                "BAAM does not list {replacement_id}"
            )));
        };
        if release.status != SkillReleaseStatus::Active {
            return Err(SwitchBlock::Failed(anyhow::anyhow!(
                "{replacement_id} is not an active BAAM skill"
            )));
        }
        let plan = match self.release_plan(ctx, &release, Door::Switch).await {
            Ok(Some(plan)) => plan,
            Ok(None) => {
                return Err(SwitchBlock::Failed(anyhow::anyhow!(
                    "waits for the next check"
                )))
            }
            Err(error) => return Err(SwitchBlock::Failed(error)),
        };
        if plan_stub(&plan).is_some() {
            return Err(SwitchBlock::itself_replaced(replacement_id));
        }
        let all: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
        let works = |part: &String| {
            plan_member(&plan, part)
                .and_then(|name| component_plan(&plan, &name, SelectionMode::All, &all))
                .is_some_and(|sub| plan_stub(&sub).is_none())
        };
        if let Some(part) = parts.iter().find(|part| !works(part)) {
            return Err(SwitchBlock::lacks(replacement_id, part));
        }
        let options = InstallOptions {
            expect: Expect::Absent,
            backup: None,
            contention: self.contention(ctx.mode),
            registry_hint: None,
            turns: self.turns.clone(),
        };
        let names: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
        self.install(plan, options)
            .await
            .map_err(SwitchBlock::Failed)?;
        ctx.report.changed.push(replacement_id.to_owned());
        ctx.report.changed_skills.extend(names);
        let line = self.line(
            replacement_id,
            Some(replacement_id),
            VersionDigest::default(),
            Some(&release),
            HistoryResult::Updated,
            Some(Door::Switch),
            None,
            Some("installed as a replacement".to_owned()),
        );
        self.log(ctx, line);
        Ok(())
    }

    // -- adoption ------------------------------------------------------------

    #[allow(clippy::too_many_lines)]
    async fn adoption_item(&self, ctx: &mut RunCtx<'_>, id: &str, scan: FolderScan) {
        let dir = self.env.root.join(id);
        let history = history(&self.env, Some(id));
        let decl = ctx.decl.clone();
        let legacy = self.env.legacy.clone();
        let candidate = {
            let id = id.to_owned();
            let scan = scan.clone();
            let dir = dir.clone();
            blocking(move || adoption_candidate(&dir, &id, &scan, &decl, &history, &legacy))
                .await
                .unwrap_or(Adoption::Skip)
        };
        let (release, evidence) = match candidate {
            Adoption::Candidate(release, evidence) => (release, evidence),
            Adoption::NoEvidence(release) => {
                // Named and shaped like a BAAM skill, but nothing shows it
                // came from BAAM: a person's own skill, or a copy changed
                // since. Never touched; the row says why it is not updated.
                let mut item =
                    self.base_item(ctx, id, None, Some(&release), UpdateState::NotTracked);
                item.reason = Some(
                    "Nothing shows this copy came from BAAM, so it is not updated. Replace it with the BAAM version to get updates."
                        .to_owned(),
                );
                self.record(ctx, item);
                return;
            }
            // Not shaped like the published skill of its name, kept by a
            // person, or not listed: never touched.
            Adoption::Skip => return,
        };
        let mut item = self.base_item(ctx, id, None, Some(&release), UpdateState::UpToDate);
        item.installed_version = evidence.version();
        let status = effective_status(&release);
        if status == SkillReleaseStatus::Retired {
            item.state = UpdateState::Retired;
            item.reason =
                Some("Retired from BAAM. It keeps working and gets no more updates.".to_owned());
            self.record(ctx, item);
            return;
        }
        if status == SkillReleaseStatus::Superseded {
            let Some(replacement) = release.replacement.clone() else {
                return;
            };
            // A copy that states the release's own version (or a later one)
            // but is not it may hold a person's edits: only their approval
            // switches it, and a run that cannot act says the same.
            let may_be_edited = !evidence.older_than(&release.version);
            if !(ctx.live && ctx.mode.apply) {
                if may_be_edited && !ctx.approved {
                    self.held_changed(ctx, item, &release, PersonAction::Switch);
                } else {
                    item.state = UpdateState::Superseded;
                    self.record(ctx, item);
                }
                return;
            }
            if may_be_edited && !ctx.approved {
                self.held_changed(ctx, item, &release, PersonAction::Switch);
                return;
            }
            let backup = if may_be_edited {
                BackupReason::Changed
            } else {
                BackupReason::Adopted
            };
            self.switch(
                ctx,
                item,
                Expect::Unmanaged(scan),
                &release,
                &replacement,
                backup,
            )
            .await;
            return;
        }
        if evidence.newer_than(&release.version) {
            item.state = UpdateState::NewerThanBaam;
            item.reason =
                Some("Your copy is newer than the one BAAM lists, so it is kept.".to_owned());
            self.record(ctx, item);
            return;
        }
        if !(ctx.live && ctx.mode.apply) {
            item.state = UpdateState::UpdateListed;
            self.record(ctx, item);
            return;
        }
        let mut plan = match self.release_plan(ctx, &release, Door::Adopted).await {
            Ok(Some(plan)) => plan,
            Ok(None) => {
                item.state = UpdateState::UpdateListed;
                self.record(ctx, item);
                return;
            }
            Err(error) => {
                self.download_failed(ctx, item, &release, &error);
                return;
            }
        };
        if plan.id != id {
            return;
        }
        let mut digests = receipt::plan_digests(&plan.files);
        // A Biorouter from before the icon reader (1.96.0 and older) dropped
        // a bundle's top-level icon.svg when it installed. Such a copy is
        // otherwise the release, so the missing icon is not an edit here.
        let icon_dropped = top_icon_dropped(&plan, &scan);
        if icon_dropped {
            digests.remove(crate::icons::ICON_FILE);
        }
        if digests == scan.files && scan.symlinks.is_empty() {
            // Same files: a receipt, nothing else.
            let Some(origin) = plan.baam.clone() else {
                return;
            };
            let versions = receipt::skill_versions_on_disk(&dir);
            let mut fresh = baam::receipt_for(&plan, &origin, versions);
            if icon_dropped {
                // The receipt lists the folder as it is, or the next run
                // would read the missing icon as the person's edit.
                fresh.files.remove(crate::icons::ICON_FILE);
            }
            match self
                .write_receipt(fresh, Expect::Unmanaged(scan), ctx.mode)
                .await
            {
                Ok(()) => {
                    item.state = UpdateState::Adopted;
                    item.managed = true;
                    item.updates = Some(UpdatesMode::Auto);
                    item.installed_version = Some(release.version.to_string());
                    let line = self.line(
                        id,
                        Some(&release.id),
                        item_from(&item),
                        Some(&release),
                        HistoryResult::Adopted,
                        Some(Door::Adopted),
                        None,
                        None,
                    );
                    self.log(ctx, line);
                    self.record(ctx, item);
                }
                Err(error) => self.install_failed(ctx, item, &release, error, PersonAction::Update),
            }
            return;
        }
        // A legacy tree is a whole release, byte for byte, so its shape is
        // the release's own.
        let agrees = evidence == Evidence::Legacy || shape_agrees(&dir, &scan, &plan);
        if evidence.older_than(&release.version) && agrees {
            if let Some(origin) = plan.baam.as_mut() {
                origin.door = Door::Adopted;
            }
            let from = VersionDigest {
                version: evidence.version(),
                sha256: None,
            };
            let options = InstallOptions {
                expect: Expect::Unmanaged(scan),
                backup: Some(BackupReason::Adopted),
                contention: self.contention(ctx.mode),
                registry_hint: Some(release.id.clone()),
                turns: self.turns.clone(),
            };
            let names: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
            match self.install(plan, options).await {
                Ok(_) => {
                    let kept = self.newest_backup(id, Some(BackupReason::Adopted));
                    item.state = UpdateState::AdoptedUpdated;
                    item.managed = true;
                    item.updates = Some(UpdatesMode::Auto);
                    item.installed_version = Some(release.version.to_string());
                    item.reason =
                        Some("Updated from BAAM. Your previous copy is saved.".to_owned());
                    let line = self.line(
                        id,
                        Some(&release.id),
                        from,
                        Some(&release),
                        HistoryResult::AdoptedUpdated,
                        Some(Door::Adopted),
                        kept,
                        None,
                    );
                    self.log(ctx, line);
                    ctx.report.changed.push(id.to_owned());
                    ctx.report.changed_skills.extend(names);
                    self.record(ctx, item);
                }
                Err(error) => self.install_failed(ctx, item, &release, error, PersonAction::Update),
            }
            return;
        }
        if ctx.approved {
            // A person approved this one: the release over their copy, kept.
            let options = InstallOptions {
                expect: Expect::Unmanaged(scan),
                backup: Some(BackupReason::Changed),
                contention: Contention::PERSON,
                registry_hint: Some(release.id.clone()),
                turns: None,
            };
            let names: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
            match self.install(plan, options).await {
                Ok(_) => {
                    let kept = self.newest_backup(id, Some(BackupReason::Changed));
                    item.state = UpdateState::Updated;
                    item.managed = true;
                    item.installed_version = Some(release.version.to_string());
                    let line = self.line(
                        id,
                        Some(&release.id),
                        VersionDigest {
                            version: evidence.version(),
                            sha256: None,
                        },
                        Some(&release),
                        HistoryResult::Updated,
                        Some(Door::Update),
                        kept,
                        None,
                    );
                    self.log(ctx, line);
                    ctx.report.changed.push(id.to_owned());
                    ctx.report.changed_skills.extend(names);
                    self.record(ctx, item);
                }
                Err(error) => self.install_failed(ctx, item, &release, error, PersonAction::Update),
            }
            return;
        }
        self.held_changed(ctx, item, &release, PersonAction::Update);
    }

    // -- components ----------------------------------------------------------

    #[allow(clippy::too_many_lines)]
    async fn component_group(
        &self,
        ctx: &mut RunCtx<'_>,
        registry_id: &str,
        members: Vec<(String, Receipt, FolderState)>,
    ) {
        let release = ctx.decl.skill_release(registry_id).cloned();
        let all_mode = members.iter().all(|(_, r, _)| {
            r.selection
                .as_ref()
                .is_some_and(|s| s.mode == SelectionMode::All)
        });
        let mut known: BTreeSet<String> = BTreeSet::new();
        for (_, r, _) in &members {
            if let Some(selection) = &r.selection {
                known.extend(selection.release_components.iter().cloned());
            }
            if let Some(component) = &r.component {
                known.insert(component.clone());
            }
        }
        let mut due = Vec::new();
        // The members already at this release.
        let mut current = Vec::new();
        for (id, receipt, state) in members {
            let mut item = self.base_item(
                ctx,
                &id,
                Some(&receipt),
                release.as_ref(),
                UpdateState::UpToDate,
            );
            if receipt.updates == UpdatesMode::Off {
                item.state = UpdateState::Stopped;
                self.record(ctx, item);
                continue;
            }
            let Some(release) = &release else {
                item.state = UpdateState::NotListed;
                self.record(ctx, item);
                continue;
            };
            if receipt.archive_sha256.as_deref() == Some(release.sha256.as_str()) {
                self.record(ctx, item);
                current.push(id);
                continue;
            }
            if effective_status(release) == SkillReleaseStatus::Retired {
                item.state = UpdateState::Retired;
                item.reason = Some(
                    "Retired from BAAM. It keeps working and gets no more updates.".to_owned(),
                );
                self.record(ctx, item);
                continue;
            }
            if receipt
                .installed_version()
                .is_some_and(|v| release.version < v)
            {
                item.state = UpdateState::NewerThanBaam;
                self.record(ctx, item);
                continue;
            }
            if !(ctx.live && ctx.mode.apply) {
                // A component the person changed, that its bundle's release
                // still carries, is held as a run that acts would hold it.
                let edited = receipt.archive_sha256.is_none()
                    || !state.scan.edits(&receipt.files).is_empty();
                let carried = release.components.is_empty()
                    || receipt
                        .component
                        .as_ref()
                        .is_some_and(|c| release.components.contains(c));
                if edited && carried {
                    let action = if effective_status(release) == SkillReleaseStatus::Superseded {
                        PersonAction::Switch
                    } else {
                        PersonAction::Update
                    };
                    self.held_changed(ctx, item, release, action);
                } else {
                    self.listed(ctx, item, release);
                }
                continue;
            }
            due.push((id, receipt, state, item));
        }
        let Some(release) = release else {
            return;
        };
        if due.is_empty() && !(all_mode && ctx.live && ctx.mode.apply) {
            return;
        }
        if due.is_empty() {
            // Nothing to update, but an `all` selection may have components to
            // add only if the release changed, which the digests above say it
            // did not.
            return;
        }
        let plan = match self.release_plan(ctx, &release, Door::Update).await {
            Ok(Some(plan)) => plan,
            Ok(None) => {
                for (_, _, _, mut item) in due {
                    item.state = UpdateState::UpdateListed;
                    self.record(ctx, item);
                }
                return;
            }
            Err(error) => {
                for (_, _, _, item) in due {
                    self.download_failed(ctx, item, &release, &error);
                }
                return;
            }
        };
        let release_components: Vec<String> =
            plan.components.iter().map(|c| c.name.clone()).collect();
        // An `all` selection takes the components the bundle added. A
        // superseded bundle adds none, and a redirect stub on its own is no
        // skill to add. They come before the members' own updates, and each
        // one's receipt lists only the components known or added so far: a
        // member's new receipt lists the whole release, so a run that stopped
        // for a turn after one would never add the rest. Once all are in, each
        // lists the whole release too, so one the person removes stays removed.
        if all_mode && effective_status(&release) == SkillReleaseStatus::Active {
            // Marking new siblings as known without installing them would
            // prevent the next full run from honoring the person's All choice.
            if ctx.selected_only && release_components.iter().any(|name| !known.contains(name)) {
                for (_, receipt, state, mut item) in due {
                    if receipt.archive_sha256.is_none()
                        || !state.scan.edits(&receipt.files).is_empty()
                    {
                        self.held_changed(ctx, item, &release, PersonAction::Update);
                    } else {
                        item.state = UpdateState::UpdateListed;
                        item.reason =
                            Some("Check for updates to include new bundle members.".to_owned());
                        self.record(ctx, item);
                    }
                }
                return;
            }
            for name in &release_components {
                if known.contains(name) {
                    continue;
                }
                if self.yield_to_turn(ctx) {
                    break;
                }
                let listed: Vec<String> = release_components
                    .iter()
                    .filter(|c| known.contains(*c) || *c == name)
                    .cloned()
                    .collect();
                let Some(sub) = component_plan(&plan, name, SelectionMode::All, &listed) else {
                    continue;
                };
                if plan_stub(&sub).is_some()
                    || self.env.root.join(&sub.id).exists()
                    || is_shipped_entry_name(&sub.id)
                {
                    continue;
                }
                let options = InstallOptions {
                    expect: Expect::Absent,
                    backup: None,
                    contention: self.contention(ctx.mode),
                    registry_hint: None,
                    turns: self.turns.clone(),
                };
                let sub_id = sub.id.clone();
                let installed = self.install(sub, options).await;
                if installed.as_ref().is_err_and(turn_running) {
                    self.leave_the_rest(ctx);
                    break;
                }
                if installed.is_ok() {
                    known.insert(name.clone());
                    current.push(sub_id.clone());
                    let line = self.line(
                        &sub_id,
                        Some(&release.id),
                        VersionDigest::default(),
                        Some(&release),
                        HistoryResult::Updated,
                        Some(Door::Update),
                        None,
                        Some("added to its bundle".to_owned()),
                    );
                    self.log(ctx, line);
                    ctx.report.changed.push(sub_id.clone());
                    ctx.report.changed_skills.push(name.clone());
                    let mut item =
                        self.base_item(ctx, &sub_id, None, Some(&release), UpdateState::Updated);
                    item.managed = true;
                    item.shape = Some(ReceiptShape::Component);
                    item.updates = Some(UpdatesMode::Auto);
                    item.installed_version = Some(release.version.to_string());
                    self.record(ctx, item);
                }
            }
            if !ctx.report.deferred {
                for id in &current {
                    self.list_the_whole_release(ctx, id, &release_components)
                        .await;
                }
            }
        }
        for (id, receipt, state, item) in due {
            if self.yield_to_turn(ctx) {
                self.listed(ctx, item, &release);
                continue;
            }
            self.component_member(
                ctx,
                &release,
                &plan,
                &release_components,
                id,
                receipt,
                state,
                item,
            )
            .await;
        }
    }

    /// Make the receipt of the component `id` list every component of the
    /// release it is at, where it was added before the rest of them.
    async fn list_the_whole_release(
        &self,
        ctx: &RunCtx<'_>,
        id: &str,
        release_components: &[String],
    ) {
        let folder = self.env.root.join(id);
        let (Some(mut receipt), Ok(state)) =
            (receipt::read(&folder).valid(), FolderState::of(&folder))
        else {
            return;
        };
        match &mut receipt.selection {
            Some(selection) if selection.release_components != release_components => {
                selection.release_components = release_components.to_vec();
            }
            _ => return,
        }
        if let Err(error) = self
            .write_receipt(receipt, Expect::Receipt(state), ctx.mode)
            .await
        {
            tracing::debug!(id, error = %format!("{error:#}"), "a component's receipt");
        }
    }

    /// One component due an update, against its bundle's new release `plan`.
    /// A component whose new content is a redirect stub (its bundle was
    /// superseded, or the bundle moved it) goes through the switch, exactly as
    /// a whole skill does: the replacement first, then the choices, and only
    /// then the stub. One the release retires, or no longer carries, is left
    /// installed and working. Anything else is an ordinary update, held for
    /// the person when they changed their copy.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn component_member(
        &self,
        ctx: &mut RunCtx<'_>,
        release: &SkillRelease,
        plan: &ImportPlan,
        release_components: &[String],
        id: String,
        receipt: Receipt,
        state: FolderState,
        mut item: SkillUpdateItem,
    ) {
        let Some(component) = receipt.component.clone() else {
            return;
        };
        let replacement = match effective_status(release) {
            SkillReleaseStatus::Superseded => release.replacement.clone(),
            _ => None,
        };
        // 1. A superseded bundle's published stub must agree with its row.
        if let Some(replacement) = &replacement {
            if stub_targets(plan, &replacement.as_declared()).is_none() {
                self.lasting_failure(
                    ctx,
                    item,
                    Some(release),
                    format!(
                        "BAAM's listing and its release for {} disagree about what replaced it.",
                        release.id
                    ),
                );
                return;
            }
        }
        if !release_components.contains(&component) {
            match &replacement {
                // The bundle's stub has nothing for this component to become.
                Some(replacement) => {
                    item.state = UpdateState::Superseded;
                    item.reason = Some(format!(
                        "Replaced in BAAM by {}. This copy keeps working.",
                        replacement_name(replacement)
                    ));
                }
                None => {
                    item.state = UpdateState::NotInRelease;
                    item.reason =
                        Some("No longer part of its bundle's release; left installed.".to_owned());
                }
            }
            self.record(ctx, item);
            return;
        }
        let mode = receipt
            .selection
            .as_ref()
            .map_or(SelectionMode::Chosen, |s| s.mode);
        let Some(sub) = component_plan(plan, &component, mode, release_components) else {
            return;
        };
        if sub.id != id {
            self.lasting_failure(
                ctx,
                item,
                Some(release),
                format!(
                    "The new release of {id} is installed under another name, so it was not \
                     applied."
                ),
            );
            return;
        }
        let edited =
            receipt.archive_sha256.is_none() || !state.scan.edits(&receipt.files).is_empty();
        let already_stub = folder_is_a_stub(&self.env.root.join(&id));
        match plan_stub(&sub) {
            // 2. Retired in this release: kept working, never its stub.
            Some(PlanStub::Retired) if !already_stub => {
                item.state = UpdateState::Retired;
                item.reason = Some(
                    "Retired from BAAM. It keeps working and gets no more updates.".to_owned(),
                );
                let line = self.line(
                    &id,
                    Some(&release.id),
                    item_from(&item),
                    Some(release),
                    HistoryResult::Retired,
                    None,
                    None,
                    None,
                );
                self.log_once(ctx, line);
                self.record(ctx, item);
                return;
            }
            // 3. Moved: the switch.
            Some(PlanStub::MovedTo(target)) if !already_stub => {
                if edited && !ctx.approved {
                    self.held_changed(ctx, item, release, PersonAction::Switch);
                    return;
                }
                if ctx.selected_only {
                    item.state = UpdateState::Superseded;
                    item.reason = Some("Check for updates to install the replacement.".to_owned());
                    self.record(ctx, item);
                    return;
                }
                let backup = if edited {
                    BackupReason::Changed
                } else {
                    BackupReason::Switch
                };
                self.component_switch(
                    ctx, item, &receipt, state, sub, release, &target, mode, backup,
                )
                .await;
                return;
            }
            _ => {}
        }
        // 4. An update. A stub republished over a stub keeps no backup: it
        // holds nothing a person wrote.
        if edited && !ctx.approved {
            self.held_changed(ctx, item, release, PersonAction::Update);
            return;
        }
        let backup = if edited {
            Some(BackupReason::Changed)
        } else if already_stub {
            None
        } else {
            Some(BackupReason::Update)
        };
        self.install_component(
            ctx,
            item,
            &receipt,
            Expect::Receipt(state),
            sub,
            release,
            backup,
        )
        .await;
    }

    /// The switch for one component whose new release is a redirect stub to
    /// `target`: its replacement is installed or found (a whole skill, or a
    /// part of a bundle installed as its own skill with the same selection),
    /// the choices saved for the component are pinned onto it, and only then
    /// the stub takes the folder.
    #[allow(clippy::too_many_arguments)]
    async fn component_switch(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        receipt: &Receipt,
        state: FolderState,
        mut stub: ImportPlan,
        release: &SkillRelease,
        target: &str,
        mode: SelectionMode,
        backup: BackupReason,
    ) {
        let id = item.install_id.clone();
        let Some(component) = receipt.component.clone() else {
            return;
        };
        let target_registry = target.split_once('/').map_or(target, |(r, _)| r);
        // 1. The replacement, only where Biorouter manages it.
        let pin = match self.component_replacement(ctx, release, target, mode).await {
            Ok(Some(pin)) => pin,
            Ok(None) => {
                item.state = UpdateState::Superseded;
                item.reason = Some(format!(
                    "Moved in BAAM to {target}, which Biorouter cannot add here. This copy keeps \
                     working."
                ));
                self.record(ctx, item);
                return;
            }
            Err(SwitchBlock::NotReady(reason)) => {
                item.state = UpdateState::Superseded;
                item.reason = Some(reason);
                self.record(ctx, item);
                return;
            }
            Err(SwitchBlock::InTheWay(place)) => {
                let shown = target.rsplit_once('/').map_or(target, |(_, part)| part);
                item.state = UpdateState::SwitchWaiting;
                item.reason = Some(format!(
                    "A skill named {shown} in {place} is in the way. Biorouter will switch {id} \
                     to the BAAM {shown} once that one is renamed or removed."
                ));
                self.record(ctx, item);
                return;
            }
            Err(SwitchBlock::Failed(error)) if turn_running(&error) => {
                self.install_failed(ctx, item, release, error, PersonAction::Switch);
                return;
            }
            Err(SwitchBlock::Failed(error)) => {
                match ctx.decl.skill_release(target_registry).cloned() {
                    Some(r) => self.download_failed(ctx, item, &r, &error),
                    None => self.transient_failure(ctx, item, Some(release), format!("{error:#}")),
                }
                return;
            }
        };
        if self.yield_to_turn(ctx) {
            self.listed(ctx, item, release);
            return;
        }
        // 2. The choices are carried, onto the name the replacement answers
        // to here.
        let dir = self.env.root.join(&id);
        self.carry_choices(&id, &dir, &BTreeMap::from([(component, pin)]))
            .await;
        // 3. Only then the stub.
        if let Some(origin) = stub.baam.as_mut() {
            origin.door = Door::Switch;
        }
        let from = VersionDigest {
            version: receipt.installed_version().map(|v| v.to_string()),
            sha256: receipt.archive_sha256.clone(),
        };
        let options = InstallOptions {
            expect: Expect::Receipt(state),
            backup: Some(backup),
            contention: self.contention(ctx.mode),
            registry_hint: Some(receipt.registry_id.clone()),
            turns: self.turns.clone(),
        };
        let names: Vec<String> = stub.components.iter().map(|c| c.name.clone()).collect();
        match self.install(stub, options).await {
            Ok(_) => {
                let kept = self.newest_backup(&id, Some(backup));
                item.state = UpdateState::Switched;
                item.reason = Some(format!("Moved to {target}."));
                item.installed_version = Some(release.version.to_string());
                let line = self.line(
                    &id,
                    Some(&release.id),
                    from,
                    Some(release),
                    HistoryResult::Switched,
                    Some(Door::Switch),
                    kept,
                    Some(format!("replaced by {target}")),
                );
                self.log(ctx, line);
                ctx.report.changed.push(id);
                ctx.report.changed_skills.extend(names);
                self.record(ctx, item);
            }
            Err(error) => self.install_failed(ctx, item, release, error, PersonAction::Switch),
        }
    }

    /// Where a component's stub `target` leads, made ready: the name the
    /// choices are pinned onto, or `None` when Biorouter cannot follow it (a
    /// built-in this binary lacks, a skill BAAM does not list as active, a part
    /// its bundle does not have). `release` is the component's own bundle,
    /// which a target inside it may name while it is active.
    async fn component_replacement(
        &self,
        ctx: &mut RunCtx<'_>,
        release: &SkillRelease,
        target: &str,
        mode: SelectionMode,
    ) -> Result<Option<String>, SwitchBlock> {
        if let Some(name) = target.strip_prefix(crate::agents::skill_redirects::BUILTIN_PREFIX) {
            return Ok(is_builtin_skill_name(name).then(|| target.to_owned()));
        }
        let (registry, part) = match target.split_once('/') {
            Some((registry, part)) => (registry, Some(part)),
            None => (target, None),
        };
        let Some(replacement) = ctx.decl.skill_release(registry).cloned() else {
            return Ok(None);
        };
        if effective_status(&replacement) != SkillReleaseStatus::Active {
            return Ok(None);
        }
        match part {
            None if registry != release.id => self
                .replacement_ready(ctx, registry, [])
                .await
                .map(|()| Some(registry.to_owned())),
            None => Ok(None),
            Some(part) => self.component_ready(ctx, &replacement, part, mode).await,
        }
    }

    /// Make sure the component `part` of the bundle `replacement` is
    /// installed in Biorouter's root from BAAM and works there: inside the
    /// whole bundle, or as its own skill with `mode`, installing it as one when
    /// nothing holds its name anywhere. A whole bundle without the part (an
    /// older copy), or whose part is a stub itself, is not ready: the stub
    /// would lead nowhere. Returns the name the choices are pinned onto: the
    /// stub's own `<bundle>/<part>` inside a whole bundle, which resolves
    /// there, or the component's name, which is what a skill of its own
    /// answers to.
    async fn component_ready(
        &self,
        ctx: &mut RunCtx<'_>,
        replacement: &SkillRelease,
        part: &str,
        mode: SelectionMode,
    ) -> Result<Option<String>, SwitchBlock> {
        let registry = replacement.id.clone();
        if let ReceiptRead::Valid(whole) = receipt::read(&self.env.root.join(&registry)) {
            if whole.registry_id == registry && whole.shape == ReceiptShape::Bundle {
                return match working_member(&self.env.root, &registry, part) {
                    Some(_) => Ok(Some(format!("{registry}/{part}"))),
                    None => Err(SwitchBlock::lacks(&registry, part)),
                };
            }
        }
        if replacement.kind != SkillReleaseKind::Bundle {
            return Ok(None);
        }
        let plan = match self.release_plan(ctx, replacement, Door::Switch).await {
            Ok(Some(plan)) => plan,
            Ok(None) => {
                return Err(SwitchBlock::Failed(anyhow::anyhow!(
                    "waits for the next check"
                )))
            }
            Err(error) => return Err(SwitchBlock::Failed(error)),
        };
        let Some(name) = plan_member(&plan, part) else {
            return Ok(None);
        };
        let names: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
        let Some(mut sub) = component_plan(&plan, &name, mode, &names) else {
            return Ok(None);
        };
        if plan_stub(&sub).is_some() || is_shipped_entry_name(&sub.id) {
            return Ok(None);
        }
        let folder = self.env.root.join(&sub.id);
        if std::fs::symlink_metadata(&folder).is_ok() {
            return match receipt::read(&folder) {
                ReceiptRead::Valid(r)
                    if r.registry_id == registry && r.component.as_deref() == Some(&name) =>
                {
                    if folder_is_a_stub(&folder) {
                        return Err(SwitchBlock::itself_replaced(&format!("{registry}/{part}")));
                    }
                    Ok(Some(name))
                }
                _ => Err(SwitchBlock::InTheWay(self.env.root.display().to_string())),
            };
        }
        let catalog = crate::agents::skill_catalog::current().skills();
        if let Some(skill) = catalog.values().find(|s| s.metadata.name == name) {
            return Err(SwitchBlock::InTheWay(
                skill.source_root.display().to_string(),
            ));
        }
        if let Some(origin) = sub.baam.as_mut() {
            origin.door = Door::Switch;
        }
        let sub_id = sub.id.clone();
        let options = InstallOptions {
            expect: Expect::Absent,
            backup: None,
            contention: self.contention(ctx.mode),
            registry_hint: None,
            turns: self.turns.clone(),
        };
        self.install(sub, options)
            .await
            .map_err(SwitchBlock::Failed)?;
        ctx.report.changed.push(sub_id.clone());
        ctx.report.changed_skills.push(name.clone());
        let line = self.line(
            &sub_id,
            Some(&registry),
            VersionDigest::default(),
            Some(replacement),
            HistoryResult::Updated,
            Some(Door::Switch),
            None,
            Some("installed as a replacement".to_owned()),
        );
        self.log(ctx, line);
        Ok(Some(name))
    }

    #[allow(clippy::too_many_arguments)]
    async fn install_component(
        &self,
        ctx: &mut RunCtx<'_>,
        mut item: SkillUpdateItem,
        receipt: &Receipt,
        expect: Expect,
        plan: ImportPlan,
        release: &SkillRelease,
        backup: Option<BackupReason>,
    ) {
        let id = item.install_id.clone();
        let from = VersionDigest {
            version: receipt.installed_version().map(|v| v.to_string()),
            sha256: receipt.archive_sha256.clone(),
        };
        let options = InstallOptions {
            expect,
            backup,
            contention: self.contention(ctx.mode),
            registry_hint: Some(receipt.registry_id.clone()),
            turns: self.turns.clone(),
        };
        let names: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
        match self.install(plan, options).await {
            Ok(_) => {
                let kept = self.newest_backup(&id, backup);
                item.state = UpdateState::Updated;
                item.installed_version = Some(release.version.to_string());
                let line = self.line(
                    &id,
                    Some(&release.id),
                    from,
                    Some(release),
                    HistoryResult::Updated,
                    Some(Door::Update),
                    kept,
                    None,
                );
                self.log(ctx, line);
                ctx.report.changed.push(id);
                ctx.report.changed_skills.extend(names);
                self.record(ctx, item);
            }
            Err(error) => self.install_failed(ctx, item, release, error, PersonAction::Update),
        }
    }

    // -- a person's actions ----------------------------------------------------

    /// Apply the named waiting items (or every waiting one when `ids` is
    /// empty): an update over a changed copy, or a switch over an edited one,
    /// keeping backups. Runs against `load`, which must be live.
    #[allow(clippy::too_many_lines)]
    pub async fn apply_waiting(
        &self,
        load: &DeclarationsLoad,
        ids: &[String],
    ) -> Result<RunReport> {
        if !load.is_live_within(LIVE_WITHIN) {
            bail!("BAAM's listing could not be reached, so nothing was applied. Try again when you are online.");
        }
        let previous = read_state(&self.env);
        let waiting: Vec<String> = previous
            .items
            .iter()
            .filter_map(|(id, r)| r.item.as_ref().map(|i| (id, i)))
            .filter(|(id, item)| {
                (ids.is_empty() || ids.iter().any(|w| w == *id))
                    && matches!(
                        item.state,
                        UpdateState::ChangedLocally
                            | UpdateState::Failed
                            | UpdateState::UpdateListed
                            | UpdateState::WaitingForBaam
                            | UpdateState::SwitchWaiting
                    )
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut ctx = RunCtx {
            decl: &load.declarations,
            live: true,
            mode: RunMode::PERSON,
            approved: true,
            selected_only: false,
            downloads: 0,
            cached: None,
            report: RunReport {
                source: source_name(load).to_owned(),
                acted: true,
                ..Default::default()
            },
            history: Vec::new(),
            notices: Vec::new(),
            records: previous.items.clone(),
            before: previous.items,
            now: chrono::Utc::now(),
        };
        for id in waiting {
            let dir = self.env.root.join(&id);
            let found = {
                let dir = dir.clone();
                blocking(move || inspect(&dir)).await?
            };
            match found {
                Some(Found::Receipt(receipt, state))
                    if receipt.shape == ReceiptShape::Component =>
                {
                    let registry_id = receipt.registry_id.clone();
                    self.component_group_person(&mut ctx, &registry_id, id, receipt, state)
                        .await;
                }
                Some(Found::Receipt(mut receipt, state)) => {
                    // A person's approval covers an edited copy.
                    let release = ctx.decl.skill_release(&receipt.registry_id).cloned();
                    let Some(release) = release else { continue };
                    let item = self.base_item(
                        &ctx,
                        &id,
                        Some(&receipt),
                        Some(&release),
                        UpdateState::UpToDate,
                    );
                    if receipt.updates == UpdatesMode::Off {
                        receipt.updates = UpdatesMode::Auto;
                    }
                    let edited = receipt.archive_sha256.is_none()
                        || !state.scan.edits(&receipt.files).is_empty();
                    let backup = if edited {
                        BackupReason::Changed
                    } else {
                        BackupReason::Update
                    };
                    match (effective_status(&release), release.replacement.clone()) {
                        (SkillReleaseStatus::Superseded, Some(replacement)) => {
                            self.switch(
                                &mut ctx,
                                item,
                                Expect::Receipt(state),
                                &release,
                                &replacement,
                                if edited {
                                    BackupReason::Changed
                                } else {
                                    BackupReason::Switch
                                },
                            )
                            .await;
                        }
                        (SkillReleaseStatus::Active, _) => {
                            self.apply_update(
                                &mut ctx,
                                item,
                                &receipt,
                                Expect::Receipt(state),
                                &release,
                                Some(backup),
                                Door::Update,
                            )
                            .await;
                        }
                        _ => {}
                    }
                }
                Some(Found::Unmanaged(scan)) => {
                    self.adoption_item(&mut ctx, &id, scan).await;
                }
                None => {}
            }
        }
        self.finish(ctx, None)
    }

    async fn component_group_person(
        &self,
        ctx: &mut RunCtx<'_>,
        registry_id: &str,
        id: String,
        receipt: Receipt,
        state: FolderState,
    ) {
        let Some(release) = ctx.decl.skill_release(registry_id).cloned() else {
            return;
        };
        let item = self.base_item(
            ctx,
            &id,
            Some(&receipt),
            Some(&release),
            UpdateState::UpToDate,
        );
        if receipt.archive_sha256.as_deref() == Some(release.sha256.as_str()) {
            self.record(ctx, item);
            return;
        }
        if effective_status(&release) == SkillReleaseStatus::Retired {
            let mut item = item;
            item.state = UpdateState::Retired;
            item.reason =
                Some("Retired from BAAM. It keeps working and gets no more updates.".to_owned());
            self.record(ctx, item);
            return;
        }
        let plan = match self.release_plan(ctx, &release, Door::Update).await {
            Ok(Some(plan)) => plan,
            Ok(None) => return,
            Err(error) => {
                self.download_failed(ctx, item, &release, &error);
                return;
            }
        };
        let names: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
        // The approval covers an edited copy; a component whose bundle moved
        // it still switches replacement first, stub last.
        self.component_member(ctx, &release, &plan, &names, id, receipt, state, item)
            .await;
    }

    /// Turn automatic updates off or on for one folder. Off on a folder with no
    /// receipt that the run recognised writes a `kept` receipt. `kept` records
    /// "Keep my version" rather than "Stop automatic updates".
    pub async fn set_updates(&self, id: &str, mode: UpdatesMode, kept: bool) -> Result<()> {
        let dir = self.env.root.join(id);
        let found = {
            let dir = dir.clone();
            blocking(move || inspect(&dir)).await?
        };
        let previous = read_state(&self.env);
        let item = previous.items.get(id).and_then(|r| r.item.clone());
        let (receipt, expect) = match found {
            Some(Found::Receipt(mut receipt, state)) => {
                receipt.updates = mode;
                (receipt, Expect::Receipt(state))
            }
            Some(Found::Unmanaged(scan)) if mode == UpdatesMode::Off => {
                let Some(registry_id) = item.as_ref().and_then(|i| i.registry_id.clone()) else {
                    bail!("`{id}` is not a skill Biorouter recognises from BAAM");
                };
                let shape = if dir.join(PACKAGE_RECORD_FILE).is_file() {
                    ReceiptShape::Bundle
                } else {
                    ReceiptShape::Single
                };
                let versions = {
                    let dir = dir.clone();
                    blocking(move || receipt::skill_versions_on_disk(&dir)).await?
                };
                (
                    receipt::unverified(id, &registry_id, shape, &scan, versions, Door::Kept),
                    Expect::Unmanaged(scan),
                )
            }
            Some(Found::Unmanaged(_)) => {
                bail!("`{id}` has no BAAM receipt, so there is nothing to resume")
            }
            None => bail!("no skill named `{id}` is installed in Biorouter's skills folder"),
        };
        let registry_id = receipt.registry_id.clone();
        let installed_sha256 = receipt.archive_sha256.clone();
        self.write_receipt(receipt, expect, RunMode::PERSON).await?;
        let result = match (mode, kept) {
            (UpdatesMode::Off, true) => HistoryResult::Kept,
            (UpdatesMode::Off, false) => HistoryResult::Stopped,
            (UpdatesMode::Auto, _) => HistoryResult::Resumed,
        };
        append_history(
            &self.env,
            &HistoryLine {
                skill: id.to_owned(),
                registry_id: Some(registry_id),
                from: VersionDigest::default(),
                to: VersionDigest::default(),
                digest: None,
                time: receipt::now_rfc3339(),
                result,
                door: Some("person".to_owned()),
                backup: None,
                reason: None,
            },
        )?;
        with_state(&self.env, |state| {
            if let Some(item) = state.items.get_mut(id).and_then(|r| r.item.as_mut()) {
                item.updates = Some(mode);
                item.managed = true;
                if mode == UpdatesMode::Off {
                    item.state = UpdateState::Stopped;
                    item.action = None;
                    item.reason = None;
                } else if item.state == UpdateState::Stopped {
                    // Resumed: the row no longer says Stopped, whether or not a check
                    // follows (the agent tool's resume runs none, and a check can fail).
                    item.state = resumed_state(item, installed_sha256.as_deref());
                }
            }
            if mode == UpdatesMode::Off {
                state.notices.retain(|n| n.install_id != id);
            }
        })?;
        crate::agents::skill_catalog::invalidate();
        Ok(())
    }

    /// Restore a backup of `id` (the newest when `name` is `None`). The current
    /// folder is kept as a backup itself, and the restored copy's receipt says
    /// `updates: "off"`.
    pub async fn restore(&self, id: &str, name: Option<&str>) -> Result<String> {
        let backups = backup::list(&self.env.backup_root(), id);
        let chosen = match name {
            Some(name) => backups
                .iter()
                .find(|b| b.name == name)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("no backup named `{name}` for `{id}`"))?,
            None => backups
                .first()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("`{id}` has no backups"))?,
        };
        let (seeded, root) = (self.env.seeded_root.clone(), self.env.root.clone());
        let backup_name = chosen.name.clone();
        let options = InstallOptions {
            expect: Expect::Anything,
            backup: Some(BackupReason::Restore),
            contention: Contention::PERSON,
            registry_hint: chosen.meta.registry_id.clone(),
            turns: None,
        };
        blocking(move || {
            install::install_in(&seeded, Payload::Backup(backup_name), &root, &options)
        })
        .await??;
        append_history(
            &self.env,
            &HistoryLine {
                skill: id.to_owned(),
                registry_id: chosen.meta.registry_id.clone(),
                from: chosen.meta.to.clone(),
                to: chosen.meta.from.clone(),
                digest: None,
                time: receipt::now_rfc3339(),
                result: HistoryResult::Restored,
                door: Some("person".to_owned()),
                backup: Some(chosen.name.clone()),
                reason: None,
            },
        )?;
        with_state(&self.env, |state| {
            if let Some(item) = state.items.get_mut(id).and_then(|r| r.item.as_mut()) {
                item.state = UpdateState::Stopped;
                item.updates = Some(UpdatesMode::Off);
                item.action = None;
                item.reason = None;
            }
            state.notices.retain(|n| n.install_id != id);
        })?;
        // The files changed: every window refetches the catalog. The install id
        // stands in for its skills, as a removal's event does.
        crate::agents::skill_catalog::invalidate();
        crate::catalog::CatalogEvents::global().publish_skill_package_installed(
            std::slice::from_ref(&id.to_owned()),
            true,
            None,
        );
        Ok(chosen.name)
    }

    /// Delete saved copies of `id`: the backup `name`, or every one. A
    /// person's action, under the lease; the skill itself is not touched, and
    /// a removed skill's leftover copies can be deleted the same way. Returns
    /// the names deleted.
    pub async fn delete_backups(&self, id: &str, name: Option<&str>) -> Result<Vec<String>> {
        let (seeded, root) = (self.env.seeded_root.clone(), self.env.root.clone());
        let (id, name) = (id.to_owned(), name.map(str::to_owned));
        blocking(move || install::delete_backups_in(&seeded, &id, &root, name.as_deref())).await?
    }
}

enum SwitchBlock {
    /// Another skill, in this place, holds the replacement's name.
    InTheWay(String),
    /// The replacement would not work here yet; the sentence the row shows.
    NotReady(String),
    Failed(anyhow::Error),
}

impl SwitchBlock {
    /// The installed (or published) `bundle` has no working skill `part`.
    fn lacks(bundle: &str, part: &str) -> Self {
        Self::NotReady(format!(
            "Moved in BAAM to {bundle}/{part}, which {bundle} does not have here yet. This copy \
             keeps working."
        ))
    }

    /// The replacement is a stub itself.
    fn itself_replaced(target: &str) -> Self {
        Self::NotReady(format!(
            "Moved in BAAM to {target}, which was itself replaced. This copy keeps working."
        ))
    }
}

/// The swap was refused because a turn is running.
fn turn_running(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<InstallRefusal>(),
        Some(InstallRefusal::TurnRunning(_))
    )
}

/// The component of a bundle plan that `part` names: a component's name, or
/// its folder (catalog rule D4).
fn plan_member(plan: &ImportPlan, part: &str) -> Option<String> {
    plan.components
        .iter()
        .find(|c| c.name == part)
        .or_else(|| {
            plan.components.iter().find(|c| {
                Path::new(&c.directory)
                    .file_name()
                    .is_some_and(|f| f == part)
            })
        })
        .map(|c| c.name.clone())
}

/// The working skill a redirect to `<bundle>/<part>` leads to in `root`, by
/// the rule the redirect itself is resolved by; `None` when the installed
/// bundle has no such part, or the part is a stub.
fn working_member(root: &Path, bundle: &str, part: &str) -> Option<String> {
    let skills = SkillsClient::discover_skills_in_directories(&[root.to_path_buf()]);
    let name = crate::agents::skill_redirects::bundle_member(bundle, part, &skills)?;
    let metadata = &skills.get(&name)?.metadata;
    (metadata.superseded_by.is_none() && !metadata.retired).then_some(name)
}

fn item_from(item: &SkillUpdateItem) -> VersionDigest {
    VersionDigest {
        version: item.installed_version.clone(),
        sha256: None,
    }
}

fn door_name(door: Door) -> String {
    serde_json::to_value(door)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The status a run acts on: a superseded row whose replacement is a
/// `builtin:` name this binary does not ship reads as retired, so the skill is
/// kept working and nothing is switched.
fn effective_status(release: &SkillRelease) -> SkillReleaseStatus {
    match (&release.status, &release.replacement) {
        (SkillReleaseStatus::Superseded, Some(SkillReplacement::Builtin(name)))
            if !is_builtin_skill_name(name) =>
        {
            SkillReleaseStatus::Retired
        }
        (SkillReleaseStatus::Superseded, None) => SkillReleaseStatus::Retired,
        (status, _) => *status,
    }
}

fn replacement_name(replacement: &SkillReplacement) -> String {
    match replacement {
        SkillReplacement::Catalog(id) | SkillReplacement::Builtin(id) => id.clone(),
    }
}

/// A stub `superseded_by` target names the replacement when it is the
/// replacement's name, or a component inside a bundle replacement
/// (`<bundle>/<component>`).
fn target_names(target: &str, replacement: &str) -> bool {
    target == replacement
        || target
            .strip_prefix(replacement)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Every `SKILL.md` a stub release plans must be a redirect stub naming
/// `replacement`. Returns each skill name and its target, or `None`.
fn stub_targets(plan: &ImportPlan, replacement: &str) -> Option<BTreeMap<String, String>> {
    let mut targets = BTreeMap::new();
    for component in &plan.components {
        let path = if plan.kind == ImportKind::Single {
            "SKILL.md".to_owned()
        } else {
            format!("{}/SKILL.md", component.directory)
        };
        let (_, data) = plan.files.iter().find(|(p, _)| *p == path)?;
        let text = String::from_utf8_lossy(data);
        let (metadata, _) = SkillsClient::parse_frontmatter(&text).ok()?;
        let target = metadata.superseded_by?;
        if !target_names(&target, replacement) {
            return None;
        }
        targets.insert(metadata.name, target);
    }
    (!targets.is_empty()).then_some(targets)
}

/// The installed folder is already the redirect stub for `replacement`.
fn folder_is_stub_for(dir: &Path, replacement: &SkillReplacement) -> bool {
    let set = install::stub_set(dir);
    let name = replacement.as_declared();
    !set.is_empty()
        && set
            .iter()
            .all(|(_, target, _)| target.as_deref().is_some_and(|t| target_names(t, &name)))
}

/// What a single-skill plan's `SKILL.md` is, when it is a stub.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PlanStub {
    /// A redirect stub naming where the skill moved.
    MovedTo(String),
    /// A retired skill's stub.
    Retired,
}

/// The stub a single-skill plan (a component planned as its own skill)
/// installs, or `None` for a working skill.
fn plan_stub(plan: &ImportPlan) -> Option<PlanStub> {
    if plan.kind != ImportKind::Single {
        return None;
    }
    let (_, data) = plan.files.iter().find(|(p, _)| p == "SKILL.md")?;
    let (metadata, _) = SkillsClient::parse_frontmatter(&String::from_utf8_lossy(data)).ok()?;
    match (metadata.superseded_by, metadata.retired) {
        (Some(target), _) => Some(PlanStub::MovedTo(target)),
        (None, true) => Some(PlanStub::Retired),
        (None, false) => None,
    }
}

/// The installed folder holds only stubs (redirects or retired notices).
fn folder_is_a_stub(dir: &Path) -> bool {
    let set = install::stub_set(dir);
    !set.is_empty()
        && set
            .iter()
            .all(|(_, target, retired)| target.is_some() || *retired)
}

/// One component of a bundle plan as its own skill, carrying the selection.
fn component_plan(
    plan: &ImportPlan,
    component: &str,
    mode: SelectionMode,
    release_components: &[String],
) -> Option<ImportPlan> {
    let mut sub = plan
        .clone()
        .into_individual(&[component.to_owned()])
        .pop()?;
    if let Some(origin) = sub.baam.as_mut() {
        origin.selection = Some(receipt::Selection {
            mode,
            release_components: release_components.to_vec(),
        });
    }
    Some(sub)
}

/// Every folder directly in `root` the engine may look at: real folders (not
/// symbolic links), not dot folders, not shipped names. A folder without a
/// receipt is read only when its name is a skill BAAM publishes (`published`):
/// any other one is a person's own, and its files are never opened.
fn survey(
    root: &Path,
    published: &BTreeSet<String>,
    selected: Option<&BTreeMap<String, (String, ReceiptShape)>>,
) -> Vec<(String, Found)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<(String, Found)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if name.starts_with('.') || is_shipped_entry_name(&name) {
                return None;
            }
            // Match an actual directory entry, never a path supplied by a caller.
            // A reinstall or missing receipt must not turn this into an adoption.
            let found = if let Some(selected) = selected {
                let (registry_id, shape) = selected.get(&name)?;
                let found = inspect_where(&entry.path(), false)?;
                let Found::Receipt(receipt, _) = &found else {
                    return None;
                };
                if &receipt.registry_id != registry_id || receipt.shape != *shape {
                    return None;
                }
                found
            } else {
                inspect_where(&entry.path(), published.contains(&name))?
            };
            Some((name, found))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// What one folder is: a receipt-bearing install, a folder with no receipt,
/// or (`None`) something the engine never touches (a symbolic link, a variant
/// or invalid receipt, an unreadable tree).
fn inspect(dir: &Path) -> Option<Found> {
    inspect_where(dir, true)
}

/// [`inspect`], reading a folder without a receipt only when `unmanaged` is
/// true.
fn inspect_where(dir: &Path, unmanaged: bool) -> Option<Found> {
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() {
        return None;
    }
    match receipt::read(dir) {
        ReceiptRead::Valid(receipt) => {
            let state = FolderState {
                receipt: Some(receipt.clone()),
                scan: FolderScan::of(dir).ok()?,
            };
            Some(Found::Receipt(receipt, state))
        }
        ReceiptRead::Absent if unmanaged => Some(Found::Unmanaged(FolderScan::of(dir).ok()?)),
        ReceiptRead::Absent | ReceiptRead::Invalid(_) => None,
    }
}

/// What shows a folder without a receipt came from BAAM.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Evidence {
    /// The BAAM marker, with the version it states.
    Marker(semver::Version),
    /// The whole tree is a BAAM release from before the marker existed
    /// ([`baam::LegacyTrees`]): unchanged, and older than every release that
    /// carries the marker. Such a release stated no version.
    Legacy,
}

impl Evidence {
    fn version(&self) -> Option<String> {
        match self {
            Self::Marker(version) => Some(version.to_string()),
            Self::Legacy => None,
        }
    }

    /// Older than `release`. A legacy tree always is: a release with the same
    /// files is found by the same-files test before this is asked.
    fn older_than(&self, release: &semver::Version) -> bool {
        match self {
            Self::Marker(version) => version < release,
            Self::Legacy => true,
        }
    }

    fn newer_than(&self, release: &semver::Version) -> bool {
        match self {
            Self::Marker(version) => version > release,
            Self::Legacy => false,
        }
    }
}

/// What the adoption tests found.
#[derive(Debug, Clone)]
enum Adoption {
    /// Every test passed.
    Candidate(SkillRelease, Evidence),
    /// A folder shaped like the published skill of its name, with neither the
    /// marker nor a legacy tree: never touched, shown as not tracked.
    NoEvidence(SkillRelease),
    /// Not the engine's business.
    Skip,
}

/// The adoption tests (docs/extensions/skill-updates.md, "Skills installed
/// before this change"). [`Adoption::Skip`] and [`Adoption::NoEvidence`] mean
/// the folder is never touched.
fn adoption_candidate(
    dir: &Path,
    id: &str,
    scan: &FolderScan,
    decl: &Declarations,
    history: &[HistoryLine],
    legacy: &baam::LegacyTrees,
) -> Adoption {
    adoption_tests(dir, id, scan, decl, history, legacy).unwrap_or(Adoption::Skip)
}

fn adoption_tests(
    dir: &Path,
    id: &str,
    scan: &FolderScan,
    decl: &Declarations,
    history: &[HistoryLine],
    legacy: &baam::LegacyTrees,
) -> Option<Adoption> {
    // 1. A real folder holding no symbolic link.
    if !scan.symlinks.is_empty() {
        return None;
    }
    // 2. Not shipped (the survey already skipped those).
    if is_shipped_entry_name(id) {
        return None;
    }
    // 3. A published id whose kind matches the folder's shape.
    let release = decl.skill_release(id)?.clone();
    let is_bundle = dir.join(PACKAGE_RECORD_FILE).is_file();
    match (release.kind, is_bundle) {
        (SkillReleaseKind::Bundle, true) => {
            if baam::recorded_id(dir).as_deref() != Some(id) {
                return None;
            }
        }
        (SkillReleaseKind::Skill, false) => {
            let text = std::fs::read_to_string(dir.join("SKILL.md")).ok()?;
            let (metadata, _) = SkillsClient::parse_frontmatter(&text).ok()?;
            if metadata.name != id {
                return None;
            }
            // A name a bundle component could also hold is evidence of neither.
            if decl
                .skills
                .values()
                .any(|row| row.components.iter().any(|c| c == id))
            {
                return None;
            }
        }
        _ => return None,
    }
    // 5. No valid receipt: the caller found it Absent.
    // 6. No person has kept it.
    if history
        .iter()
        .find(|line| line.skill == id)
        .is_some_and(|line| {
            matches!(
                line.result,
                HistoryResult::Restored | HistoryResult::Stopped | HistoryResult::Kept
            )
        })
    {
        return None;
    }
    // 4. The BAAM marker, or a whole tree BAAM released before the marker.
    if let Some((version, _)) = baam::folder_marker(dir, release.kind) {
        return Some(Adoption::Candidate(release, Evidence::Marker(version)));
    }
    if legacy.holds(id, &receipt::tree_digest(&scan.files)) {
        return Some(Adoption::Candidate(release, Evidence::Legacy));
    }
    Some(Adoption::NoEvidence(release))
}

/// Whether a bundle plan carries a top-level `icon.svg` that the folder
/// without a receipt lacks: a copy written by a Biorouter that dropped it.
/// Only the bundle's own top icon counts. A single skill kept its icon in
/// every version, and a member's icon sits in its component's folder.
fn top_icon_dropped(plan: &ImportPlan, scan: &FolderScan) -> bool {
    plan.kind == ImportKind::Bundle
        && plan
            .files
            .iter()
            .any(|(path, _)| path == crate::icons::ICON_FILE)
        && !scan.files.contains_key(crate::icons::ICON_FILE)
}

/// Whether a folder without a receipt has the shape its release would give
/// it. A bundle: every component its `biorouter-package.json` records is
/// present, and every `SKILL.md` sits in a recorded component. A single skill:
/// every file is one the release has.
fn shape_agrees(dir: &Path, scan: &FolderScan, plan: &ImportPlan) -> bool {
    if dir.join(PACKAGE_RECORD_FILE).is_file() {
        let Some(recorded) = baam::recorded_components(dir) else {
            return false;
        };
        let directories: Vec<String> = recorded.iter().map(|(_, d)| d.clone()).collect();
        let present = directories
            .iter()
            .all(|d| scan.files.contains_key(&format!("{d}/SKILL.md")));
        let none_extra = scan
            .files
            .keys()
            .filter(|path| path.ends_with("/SKILL.md") || *path == "SKILL.md")
            .all(|path| {
                directories
                    .iter()
                    .any(|d| path.starts_with(&format!("{d}/")))
            });
        present && none_extra
    } else {
        let release_files: BTreeSet<&str> = plan.files.iter().map(|(p, _)| p.as_str()).collect();
        scan.files
            .keys()
            .all(|path| release_files.contains(path.as_str()))
    }
}

/// The baam summary the catalog shows for a skill or bundle folder, from its
/// receipt and the last run's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BaamSummary {
    pub install_id: String,
    pub registry_id: String,
    pub shape: ReceiptShape,
    pub version: Option<String>,
    pub updates: UpdatesMode,
    pub state: Option<UpdateState>,
    pub available_version: Option<String>,
}

/// The summaries for every receipt-bearing folder in `root`, by folder name,
/// with each folder's last state from `env`.
pub fn summaries(env: &UpdateEnv) -> HashMap<String, BaamSummary> {
    let state = read_state(env);
    let Ok(entries) = std::fs::read_dir(&env.root) else {
        return HashMap::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if name.starts_with('.') {
                return None;
            }
            let receipt = receipt::read(&entry.path()).valid()?;
            let item = state.items.get(&name).and_then(|r| r.item.clone());
            Some((
                name.clone(),
                BaamSummary {
                    install_id: name,
                    registry_id: receipt.registry_id.clone(),
                    shape: receipt.shape,
                    version: receipt.installed_version().map(|v| v.to_string()),
                    updates: receipt.updates,
                    state: item.as_ref().map(|i| i.state),
                    available_version: item.and_then(|i| i.available_version),
                },
            ))
        })
        .collect()
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
