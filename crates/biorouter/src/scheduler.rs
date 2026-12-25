use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::{DateTime, Local, Utc};
use fs2::FileExt as _;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio_cron_scheduler::{job::JobId, Job, JobScheduler as TokioJobScheduler};
use tokio_util::sync::CancellationToken;

use crate::agents::AgentEvent;
use crate::agents::{Agent, SessionConfig};
use crate::config::paths::Paths;
use crate::config::{resolve_extensions_for_new_session, Config};
use crate::conversation::message::Message;
use crate::conversation::Conversation;
use crate::scheduler_trait::SchedulerTrait;
use crate::session::session_manager::SessionType;
use crate::session::{Session, SessionManager};
use crate::workflow::Workflow;

type RunningTasksMap = HashMap<String, CancellationToken>;
type JobsMap = HashMap<String, (JobId, ScheduledJob)>;

fn begin_attempt(job: &mut ScheduledJob, now: DateTime<Utc>) {
    let last_failed_session_id = job
        .last_attempt
        .as_ref()
        .and_then(|attempt| attempt.last_failed_session_id.clone());
    job.last_attempt = Some(ScheduledRunDiagnostics {
        attempted_at: now,
        provider: None,
        model: None,
        session_id: None,
        last_failed_session_id,
        phase: "setup".to_string(),
        failure_kind: None,
    });
}

async fn update_attempt(
    jobs: &Arc<Mutex<JobsMap>>,
    job_id: &str,
    edit: impl FnOnce(&mut ScheduledRunDiagnostics),
) {
    if let Some((_, job)) = jobs.lock().await.get_mut(job_id) {
        if let Some(attempt) = job.last_attempt.as_mut() {
            edit(attempt);
        }
    }
}

/// The substring that marks a scheduler error as *"the run was stopped, it did
/// not fail"*.
///
/// It exists because two independent readers key on this text: `run_now_handler`
/// in `biorouter-server`, which turns a cancelled run into the `CANCELLED`
/// sentinel the desktop schedule view (`ScheduleDetailView.tsx`) branches on,
/// and a human reading `last_error`. Before issue #148B a cancelled run was
/// reported as a *success*, so this string was never produced by anything and
/// the route's branch was dead code.
pub const RUN_CANCELLED_MARKER: &str = "was successfully cancelled";

/// Count of in-progress *interactive* (user-facing) agent turns. While > 0 the
/// scheduler defers scheduled jobs so background work doesn't compete with the
/// user for the provider / rate-limit budget (jcode's "pause when active").
static ACTIVE_INTERACTIVE_TURNS: AtomicUsize = AtomicUsize::new(0);

/// RAII guard marking an interactive turn in progress. Hold it for the lifetime
/// of an interactive reply (e.g. the HTTP `/reply` SSE stream).
pub struct InteractiveTurnGuard;

/// Begin an interactive turn; the returned guard decrements the counter on drop.
pub fn interactive_turn_guard() -> InteractiveTurnGuard {
    ACTIVE_INTERACTIVE_TURNS.fetch_add(1, Ordering::SeqCst);
    InteractiveTurnGuard
}

impl Drop for InteractiveTurnGuard {
    fn drop(&mut self) {
        ACTIVE_INTERACTIVE_TURNS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn interactive_active() -> bool {
    ACTIVE_INTERACTIVE_TURNS.load(Ordering::SeqCst) > 0
}

/// Whether to pause scheduled work while a user is interacting. Default on; set
/// `BIOROUTER_SCHEDULER_PAUSE_ON_ACTIVE` to `0` or `false`, in the environment or in
/// `config.yaml`, to disable.
fn pause_on_active() -> bool {
    !matches!(
        crate::config::Config::global()
            .get_param_text("BIOROUTER_SCHEDULER_PAUSE_ON_ACTIVE")
            .as_deref(),
        Some("0") | Some("false")
    )
}

pub fn get_default_scheduler_storage_path() -> Result<PathBuf, io::Error> {
    let data_dir = Paths::data_dir();
    fs::create_dir_all(&data_dir)?;
    Ok(data_dir.join("schedule.json"))
}

pub fn get_default_scheduled_workflows_dir() -> Result<PathBuf, SchedulerError> {
    let data_dir = Paths::data_dir();
    let workflows_dir = data_dir.join("scheduled_workflows");
    fs::create_dir_all(&workflows_dir).map_err(SchedulerError::StorageError)?;
    Ok(workflows_dir)
}

/// The largest a schedule id may be. Not a security property on its own — the
/// character set below is — but a `format!("{id}.{ext}")` filename still has to
/// fit a filesystem's name limit, and an id nobody can type is an id nobody can
/// manage.
const MAX_SCHEDULE_ID_LEN: usize = 64;

/// A schedule id is a **plain slug**, because it names a file.
///
/// ⚠ **This is a security boundary, not a tidiness rule.** The id is
/// interpolated into a filename under [`get_default_scheduled_workflows_dir`],
/// and `Path::join` *discards its base* when the argument is absolute, while
/// `..` is resolved by the kernel at `fs::copy`. An unvalidated id is therefore
/// an arbitrary-file-write primitive reachable from `POST /schedule/create`:
/// `{"id": "/tmp/pwned"}` wrote `/tmp/pwned.yaml`.
///
/// Shaped after `biorouter_mcp::knowledge::paths::validate_kb_id`, which exists
/// for exactly the same reason, and deliberately a little wider than it: `_` and
/// upper case are allowed because a schedule id is typed by the user in the GUI
/// and derived from a workflow's file stem by
/// `Scheduler::generate_unique_job_id`, so both already occur in the field.
/// What is refused is every character that can leave the directory or change
/// what the name means — `/`, `\`, `.`, `:`, NUL and the rest.
pub fn validate_schedule_id(id: &str) -> Result<(), SchedulerError> {
    if id.is_empty() {
        return Err(SchedulerError::InvalidJobId(
            "schedule id must not be empty".to_string(),
        ));
    }
    if id.len() > MAX_SCHEDULE_ID_LEN {
        return Err(SchedulerError::InvalidJobId(format!(
            "schedule id is longer than {MAX_SCHEDULE_ID_LEN} characters"
        )));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(SchedulerError::InvalidJobId(format!(
            "schedule id '{id}' may only contain letters, digits, '-' and '_'"
        )));
    }
    Ok(())
}

/// The file extension a copied workflow keeps.
///
/// Read off the *source* path, which is caller-supplied too, so it is checked
/// rather than trusted: it is the second value interpolated into the same
/// filename. A file name cannot contain a path separator on any platform we
/// build for, so this cannot traverse — but `:` on Windows names an alternate
/// data stream, and an absurdly long extension is a name-limit failure with a
/// confusing message. Anything unexpected falls back to `yaml`.
fn workflow_copy_extension(original: &Path) -> String {
    original
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| {
            !ext.is_empty() && ext.len() <= 16 && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .unwrap_or("yaml")
        .to_string()
}

/// The 6-field expression the cron engine runs, or why `expression` cannot be
/// scheduled.
///
/// The ONE place both the 5→6 conversion and the validity check live.
/// [`Scheduler::create_cron_task`] builds every job through it, and
/// `platform__manage_schedule` calls it to refuse an unschedulable expression
/// before asking the user to approve it — a card for a schedule that cannot be
/// created spends their attention on nothing. The check is the engine's own
/// parser, so "valid" means exactly what the engine will accept.
pub fn normalize_cron(expression: &str) -> Result<String, SchedulerError> {
    let fields = expression.split_whitespace().count();
    let cron = match fields {
        5 => format!("0 {expression}"),
        6 => expression.to_string(),
        _ => {
            return Err(SchedulerError::CronParseError(format!(
                "Invalid cron expression '{expression}': expected 5 or 6 fields, got {fields}"
            )))
        }
    };
    Job::new_async_tz(cron.as_str(), Local::now().timezone(), |_uuid, _lock| {
        Box::pin(async {})
    })
    .map_err(|e| SchedulerError::CronParseError(e.to_string()))?;
    Ok(cron)
}

/// Where `make_copy` will put the job's own copy of its workflow, and the check
/// that there is something to copy.
///
/// Deliberately does **no** copying: [`Scheduler::add_scheduled_job`] plans the
/// path here and performs the copy only after every refusal has had its say.
fn planned_workflow_copy(job: &ScheduledJob) -> Result<PathBuf, SchedulerError> {
    let original = Path::new(&job.source);
    if !original.is_file() {
        return Err(SchedulerError::WorkflowLoadError(format!(
            "Workflow file not found: {}",
            job.source
        )));
    }
    let scheduled_workflows_dir = get_default_scheduled_workflows_dir()?;
    Ok(scheduled_workflows_dir.join(format!("{}.{}", job.id, workflow_copy_extension(original))))
}

#[derive(Debug)]
pub enum SchedulerError {
    JobIdExists(String),
    /// The id is not a plain slug. See [`validate_schedule_id`] — this is the
    /// arbitrary-file-write refusal, and it maps to a 400, not a 500.
    InvalidJobId(String),
    JobNotFound(String),
    StorageError(io::Error),
    WorkflowLoadError(String),
    AgentSetupError(String),
    PersistError(String),
    CronParseError(String),
    SchedulerInternalError(String),
    AnyhowError(anyhow::Error),
}

impl SchedulerError {
    /// What a log may say of a run that [`Scheduler::run_now_armed`] did not finish.
    ///
    /// The run's own error can quote the chat, a command or what one printed, and so can a panic.
    /// The person who asked for the run is told it, and it is the job's last error. A log, which
    /// every chat shares, gets this.
    pub fn run_failure_for_log(&self) -> String {
        match self {
            SchedulerError::AnyhowError(_) => "if it ran, its last error says why".to_owned(),
            SchedulerError::SchedulerInternalError(_) => "the run ended unexpectedly".to_owned(),
            other => other.to_string(),
        }
    }
}

impl std::fmt::Display for SchedulerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchedulerError::JobIdExists(id) => write!(f, "Job ID '{}' already exists.", id),
            SchedulerError::InvalidJobId(why) => write!(f, "Invalid job ID: {}", why),
            SchedulerError::JobNotFound(id) => write!(f, "Job ID '{}' not found.", id),
            SchedulerError::StorageError(e) => write!(f, "Storage error: {}", e),
            SchedulerError::WorkflowLoadError(e) => write!(f, "Workflow load error: {}", e),
            SchedulerError::AgentSetupError(e) => write!(f, "Agent setup error: {}", e),
            SchedulerError::PersistError(e) => write!(f, "Failed to persist schedules: {}", e),
            SchedulerError::CronParseError(e) => write!(f, "Invalid cron string: {}", e),
            SchedulerError::SchedulerInternalError(e) => {
                write!(f, "Scheduler internal error: {}", e)
            }
            SchedulerError::AnyhowError(e) => write!(f, "Scheduler operation failed: {}", e),
        }
    }
}

impl std::error::Error for SchedulerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SchedulerError::StorageError(e) => Some(e),
            SchedulerError::AnyhowError(e) => Some(e.as_ref()),
            _ => None,
        }
    }
}

impl From<io::Error> for SchedulerError {
    fn from(err: io::Error) -> Self {
        SchedulerError::StorageError(err)
    }
}

impl From<serde_json::Error> for SchedulerError {
    fn from(err: serde_json::Error) -> Self {
        // Several of the log's lines hold this error.
        SchedulerError::PersistError(crate::logging::json_error(&err))
    }
}

impl From<anyhow::Error> for SchedulerError {
    fn from(err: anyhow::Error) -> Self {
        SchedulerError::AnyhowError(err)
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct ScheduledRunDiagnostics {
    pub attempted_at: DateTime<Utc>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub session_id: Option<String>,
    pub last_failed_session_id: Option<String>,
    pub phase: String,
    pub failure_kind: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug, utoipa::ToSchema)]
pub struct ScheduledJob {
    pub id: String,
    pub source: String,
    pub cron: String,
    pub last_run: Option<DateTime<Utc>>,
    #[serde(default)]
    pub currently_running: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub current_session_id: Option<String>,
    #[serde(default)]
    pub process_start_time: Option<DateTime<Utc>>,
    /// Number of times this job has fired. Used to enforce `max_runs`.
    #[serde(default)]
    pub run_count: u32,
    /// Optional cap on total firings. When `Some(n)`, the job auto-pauses once
    /// `run_count` reaches `n` — the bound that keeps `/loop` from running
    /// forever. `None` = unbounded (durable `/schedule` jobs).
    #[serde(default)]
    pub max_runs: Option<u32>,
    /// Issue #56 (§9.3 C2). The chat this schedule was created from, when there
    /// was one — `/loop` and `/schedule` always have one; a workflow scheduled
    /// from the CLI or the schedules route does not.
    ///
    /// A scheduled run resolves its provider from THIS session's recorded
    /// `provider_name` before falling back to the global default (see
    /// [`resolve_scheduled_provider`]). Without it a job created from a chat on
    /// a private model silently runs on the user's commercial default — R5 —
    /// and, once the design's §6.3 rule that a `Scheduled` session inherits its
    /// creator's classification lands, Gate A would refuse the bind on every
    /// tick forever.
    #[serde(default)]
    pub creator_session_id: Option<String>,
    /// The last run's failure, kept ON THE JOB so the schedules UI can show it.
    ///
    /// A cron tick that returns `Err` used to leave nothing behind but a log
    /// line, and a scheduled run mints a fresh session each time, so there was
    /// no surface anywhere that a repeating job had been failing since the day
    /// it was created. Cleared by the next successful run, and by the person's
    /// save or resume when it is a refusal that asks for one
    /// ([`Scheduler::accept_public_model`]).
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_attempt: Option<ScheduledRunDiagnostics>,
    /// Did the scheduler write [`Self::source`] itself, and may it therefore
    /// delete that file when the job goes?
    ///
    /// ⚠ Written by [`Scheduler::add_scheduled_job`] from its `make_copy`
    /// argument and by nothing else — a value supplied at a construction site is
    /// overwritten, so callers pass `None` and let the scheduler answer.
    ///
    /// ⚠ `Option`, not `bool`, and the third state is the whole point. A job
    /// persisted before this field existed deserialises as `None`, and the two
    /// creation paths that produced those rows are indistinguishable from the
    /// row alone: `POST /schedule/create` and `biorouter schedule add` copied the
    /// workflow and own the copy, while a schedule added from a workflow row
    /// points straight at the user's own file. `false` for both would strand
    /// every legacy copy; `true` for both would delete a user's workflow. `None`
    /// says "unrecorded", and [`scheduler_owns_source`] answers it from where the
    /// file actually lives.
    #[serde(default)]
    pub owns_source: Option<bool>,
    /// Issue #56. Could whoever last ARMED this schedule — created it, re-timed
    /// it, resumed it, or scheduled its workflow — reach private work? A run
    /// reads it back ([`scheduled_run_refusal`]).
    ///
    /// Who records it:
    /// * The daemon's schedule routes, from their caller
    ///   (`routes::session_reach::schedule_reach`) — `Some(true)` or `Some(false)`.
    /// * `/loop`, `/schedule` and `platform__manage_schedule`'s `create`, from the
    ///   CHAT that made the schedule, because the schedule acts for that chat and
    ///   `create`'s card promises "on this chat's model": `Some(true)` when that
    ///   chat runs a private model, `None` otherwise (never `Some(false)`, which
    ///   would refuse the schedule once a person moves that chat to a private
    ///   model).
    /// * A person's proof-backed approval of `platform__manage_schedule`'s
    ///   `unpause` — `Some(true)`, exactly as the desktop's Resume button.
    ///
    /// A resume or a re-time leaves it alone where `Some(true)` would do nothing but
    /// stop the next run ([`Scheduler::reach_to_record`]).
    ///
    /// What each value lets a run do:
    /// * `Some(true)` — the person at the keyboard, or a caller or chat on a
    ///   private model. Its runs may bind whatever model they resolve.
    /// * `Some(false)` — a caller that could reach only public work. The routes
    ///   admit such a caller only to a schedule whose runs resolve a PUBLIC model
    ///   at that moment, but a run resolves its model again when it starts. So a
    ///   run that would bind a private model on such a record is refused before
    ///   it starts, and says so in [`Self::last_error`]. Measured before this
    ///   field existed (independent QA, 2026-09-14): with only the daemon secret,
    ///   re-time a schedule made from a public chat to every minute, delete that
    ///   public chat, and the next tick started a new chat on the private default
    ///   with nobody present.
    /// * `None` — nobody who could reach private work is recorded as having armed
    ///   it: a public chat's `/loop`, a CLI with no daemon to ask, the daily
    ///   meditation, or any row written before this field. It runs on the model
    ///   it resolves EXCEPT one: when the chat it was made from no longer gives a
    ///   model (deleted, unreadable, or recording none) and the run would fall
    ///   back to a PRIVATE default ([`RunModelSource::DefaultInPlaceOfCreator`]).
    ///   Deleting a public chat takes nothing but the daemon secret, so without
    ///   that exception the QA chain above needed no arming request at all: one
    ///   `DELETE /sessions/<public creator>` turned every such schedule's runs
    ///   private (independent QA, 2026-09-14, on this branch — ticks created
    ///   `scheduled`/`versa_azure`/`private` chats with an empty `last_error`).
    ///
    /// ⚠ The file is not a boundary, and this does not pretend otherwise: a shell
    /// that can write `schedule.json` can write `true` here, which is the residual
    /// `docs/deployment/programmatic-session-access.md` records.
    ///
    /// Written only by the `_armed` mutations below and by the creating surfaces
    /// named above; every other writer leaves it as it found it.
    #[serde(default)]
    pub armed_with_private_reach: Option<bool>,
    /// Issue #56. Did the person decide that this schedule, which belongs to
    /// private work, runs on a public model from now on?
    ///
    /// `Some(true)` comes from [`Scheduler::accept_public_model`] alone: the
    /// daemon's routes ask for it after a save or a resume that carried the
    /// person's own proof, and it records only when the last run was refused for
    /// this ([`SCHEDULED_RUN_PRIVATE_WORK`]) and the next one would be too. A timer,
    /// a Run now, a chat, an approval card and a caller that states a private model
    /// never record it.
    ///
    /// `None` decides nothing, and such a run is refused. It is what every row
    /// written before this field reads as, and every row an older program wrote
    /// again.
    #[serde(default)]
    pub accepted_public_model: Option<bool>,
}

/// Where the model a scheduled run binds came from — the half of
/// [`resolve_scheduled_provider`]'s answer that [`scheduled_run_refusal`] needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunModelSource {
    /// The chat the schedule was made from records a model, and the run takes it.
    CreatorChat,
    /// The schedule names no chat, so the run takes the configured default — what
    /// it has always done, and what whoever made it chose.
    ConfiguredDefault,
    /// The schedule names a chat that no longer gives a model — deleted,
    /// unreadable, or recording none — so the run takes the configured default in
    /// its place. Nobody chose that model for this schedule: it moved when the
    /// chat went, and deleting a public chat needs nothing but the daemon secret.
    DefaultInPlaceOfCreator,
}

/// What a scheduled run is told when it would bind a private model on the word
/// of a request that could not reach private work — see
/// [`ScheduledJob::armed_with_private_reach`].
///
/// Fixed text. It names no model, chat or schedule: the job's `last_error` is
/// listed by `GET /schedule/list` to any holder of the daemon secret.
pub const SCHEDULED_RUN_NEEDS_PRIVATE_REACH: &str =
    "This run was not started. The model it would run on is private, and this schedule was last \
     created, re-timed or resumed by a request that could not reach private work, so starting it \
     would begin a private chat on that request's word with nobody present. Nothing was run. To \
     run it on this model, resume or re-save the schedule in the desktop app, or from a session \
     running a private model.";

/// What a scheduled run is told when the chat its schedule was made from no
/// longer gives a model, the configured default it would fall back to is
/// private, and nobody who could reach private work armed the schedule — see
/// [`RunModelSource::DefaultInPlaceOfCreator`].
///
/// Fixed text, for the reason [`SCHEDULED_RUN_NEEDS_PRIVATE_REACH`] is: it names
/// no model, chat or schedule.
pub const SCHEDULED_RUN_CREATOR_GONE: &str =
    "This run was not started. The chat this schedule was made from no longer exists, cannot be \
     read, or records no model, so the run would have used the configured default model instead \
     — and that model is private. Nobody who could reach private work chose that model for this \
     schedule, so starting it would begin a private chat with nobody present. Nothing was run. To \
     run it on this model, resume or re-save the schedule in the desktop app, or from a session \
     running a private model.";

/// What a scheduled run is told when its schedule belongs to private work and the
/// model it would run on is public ([`private_work_refusal`]).
///
/// Fixed text, for the reason [`SCHEDULED_RUN_NEEDS_PRIVATE_REACH`] is: it names
/// no model, chat or schedule. It names a pause and a resume because every schedule
/// takes those: the page offers Resume only once a schedule is paused, and its Edit
/// dialog cannot show every time a schedule can have.
pub const SCHEDULED_RUN_PRIVATE_WORK: &str =
    "This run was not started. This schedule belongs to private work, and the model the run would \
     have used is public. Nothing was run. To let it run on a public model from now on, pause it \
     and then resume it on the Scheduler page of the desktop app.";

/// A run [`scheduled_run_refusal`] or [`private_work_refusal`] refused, as the
/// error [`execute_job`] ends with. Its text is the refusal's, word for word, so
/// `last_error` reads exactly as it did.
///
/// A TYPE rather than an `anyhow!` string for one reader: a timer tick that was
/// refused did not run, and must not spend a `/loop`'s `max_runs` budget
/// ([`RunCompletion::uncount`]). Independent QA, 2026-09-14: a `/loop` whose
/// runs were refused climbed `run_count` 0 → 1 → 2, so a hundred refusals would
/// have auto-stopped a loop that never ran once. A string compare would break
/// the day the sentence is reworded; a downcast does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledRunRefused(pub &'static str);

impl std::fmt::Display for ScheduledRunRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ScheduledRunRefused {}

/// Issue #56 — may a run of a schedule armed as `armed_with_private_reach`
/// bind a model of `run_tier`, found as `source`? `None` when it may; the
/// refusal otherwise.
///
/// Pure, so every corner is asserted rather than argued. `enforced` is DR-15's
/// master switch, read by the caller: with tiers off nothing here refuses. A
/// public model is never refused. On a private one:
///
/// | standing      | `CreatorChat` | `ConfiguredDefault` | `DefaultInPlaceOfCreator` |
/// |---------------|---------------|---------------------|---------------------------|
/// | `Some(true)`  | runs          | runs                | runs                      |
/// | `Some(false)` | refused       | refused             | refused                   |
/// | `None`        | runs          | runs                | **refused**               |
///
/// ⚠ **The bottom-right cell is the one that needs no arming request.** A
/// schedule made in a public chat records `None`, and its runs are public while
/// that chat names a public model. Deleting that chat takes only the daemon
/// secret, and the next run fell back to the private default with an empty
/// `last_error` (independent QA, 2026-09-14). A `CreatorChat` run is not in that
/// position: moving a chat onto a private model is the person's act
/// (`TierRaiseNeedsUser`), and session ids are not reissued
/// (`session_id_high_water`), so a creator that still resolves is the chat the
/// schedule was made from, bound by someone who could bind it.
///
/// ⚠ **[`execute_job`] asks it twice, and both are load-bearing.** First with
/// the DECLARED tier of the provider the run resolved
/// (`workflow::privacy::declared_provider_tier`) — the resolution the write gate
/// asked when it admitted the arming request, answerable without credentials,
/// so a refused run constructs nothing. Then with the constructed instance's own
/// `Provider::tier`, before any extension is added or any chat is made, because
/// the two are not guaranteed to agree and the instance is what the bind
/// actually uses.
pub fn scheduled_run_refusal(
    enforced: bool,
    armed_with_private_reach: Option<bool>,
    source: RunModelSource,
    run_tier: crate::privacy::ProviderTier,
) -> Option<&'static str> {
    if !enforced || !run_tier.is_private() {
        return None;
    }
    match (armed_with_private_reach, source) {
        (Some(true), _) => None,
        (Some(false), _) => Some(SCHEDULED_RUN_NEEDS_PRIVATE_REACH),
        (None, RunModelSource::DefaultInPlaceOfCreator) => Some(SCHEDULED_RUN_CREATOR_GONE),
        (None, RunModelSource::CreatorChat | RunModelSource::ConfiguredDefault) => None,
    }
}

/// Issue #56, the other direction: may a run of a schedule that belongs to private
/// work ([`belongs_to_private_work`]) use a model of `run_tier`? `None` when it
/// may; the refusal otherwise.
///
/// A schedule's own chat can go, or stop naming a model, and its runs then take the
/// configured default. When that default is public, what the schedule asks for would
/// be sent to a model nobody chose for it, with nobody present. So the run waits for
/// the person ([`ScheduledJob::accepted_public_model`]).
///
/// [`execute_job`] asks it beside [`scheduled_run_refusal`] and twice for the same
/// reason: first of what is known before a provider is built, where a `run_tier` of
/// `None` is "only the instance can say" and refuses nothing, and then of the
/// instance the bind uses.
pub fn private_work_refusal(
    enforced: bool,
    private_work: bool,
    accepted_public_model: Option<bool>,
    run_tier: Option<crate::privacy::ProviderTier>,
) -> Option<&'static str> {
    let on_a_public_model = run_tier.is_some_and(|tier| !tier.is_private());
    (enforced && private_work && on_a_public_model && accepted_public_model != Some(true))
        .then_some(SCHEDULED_RUN_PRIVATE_WORK)
}

/// DR-33 (design §1.8, §3.7): whether a scheduled run may make its chat public
/// through its workflow's decision models. Only a schedule that records the
/// person's acceptance may (`ScheduledJob::accepted_public_decision_models`,
/// written by a proven arming door with the flag, never from a chat). That
/// record is not built yet: it is a new field on [`ScheduledJob`], whose struct
/// literals live in the CLI and the server too, so it lands with them. Until
/// then every schedule reads as not having accepted it, and a lowering run is
/// refused before anything is sent ([`execute_job`]). That is the safe side:
/// availability, never a disclosure.
const SCHEDULE_RECORDS_NO_PUBLIC_DECISION_ACCEPTANCE: bool = false;

/// May the scheduler delete `job.source` when the job is removed?
///
/// Deleting a schedule used to delete the workflow it was created from. The
/// "Add schedule" button on a workflow row schedules the user's file **in
/// place** ([`Scheduler::schedule_workflow`] passes `make_copy: false`), while
/// `DELETE /schedule/delete/{id}` asked for the workflow to be removed
/// unconditionally — so one click on Delete took the workflow with it, and the
/// row vanished from the workflows page too.
///
/// Two signals, asked in this order:
///
/// 1. **Containment is a floor, not a heuristic.** `make_copy` writes into
///    [`get_default_scheduled_workflows_dir`] and nowhere else, and the
///    destination is *derived* from that directory ([`planned_workflow_copy`]),
///    so a file the scheduler owns is always inside it. Asking first means no
///    answer this function can give ever deletes a file outside the scheduler's
///    own store — the property that has to hold when the record below is absent.
///    A path that fails this test costs at most an orphaned copy; the other
///    direction costs the user their workflow.
/// 2. **Inside the store, the record decides.** `None` — a row written before
///    the record existed — reads as owned, because `make_copy` is the only
///    writer of that directory. An explicit `Some(false)` is still honoured, so
///    a user who schedules a file that happens to live there keeps it.
fn scheduler_owns_source(job: &ScheduledJob) -> bool {
    let Ok(store) = get_default_scheduled_workflows_dir() else {
        return false;
    };
    if !Path::new(&job.source).starts_with(&store) {
        return false;
    }
    job.owns_source.unwrap_or(true)
}

/// Decide, under one lock, whether a fired cron job should actually run, and
/// stamp its start state if so. Returns the run snapshot when the caller should
/// execute. Its `last_run` is the last successful run, suitable as a cursor.
///
/// Skips when the job is gone, paused, still running from a previous firing
/// (overlap guard — a slow run never stacks), or has hit its `max_runs` cap
/// (which also auto-pauses it). On a real run it marks the job running and bumps
/// `run_count`; completion advances `last_run` only after success.
///
/// ⚠ `running_tasks` is taken here, **inside the `jobs` lock**, and that is the
/// whole reason it is a parameter rather than the caller's business (issue
/// #148A). `currently_running` and the cancel token are two halves of one fact
/// published under two independent mutexes: a caller that registered the token
/// after releasing `jobs` left a window in which another task could see
/// `currently_running == true`, reach for the token, and find nothing — a Stop
/// that silently cancelled nothing. Registering costs no `.await`
/// ([`register_running_task`] takes a `std::sync::Mutex`), so there is no reason
/// for the window to exist.
async fn claim_run_slot(
    jobs: &Arc<Mutex<JobsMap>>,
    running_tasks: &Arc<StdMutex<RunningTasksMap>>,
    job_id: &str,
    token: &CancellationToken,
    now: DateTime<Utc>,
) -> RunSlot {
    let mut jobs_guard = jobs.lock().await;
    match jobs_guard.get_mut(job_id) {
        None => RunSlot::Skipped,
        Some((_, job)) if job.paused => RunSlot::Skipped,
        Some((_, job)) if job.currently_running => {
            tracing::info!("Skipping job '{}': previous run still in progress", job_id);
            RunSlot::Skipped
        }
        Some((_, job)) if job.max_runs.is_some_and(|max| job.run_count >= max) => {
            tracing::info!(
                "Job '{}' reached its run cap ({:?}); auto-pausing",
                job_id,
                job.max_runs
            );
            job.paused = true;
            RunSlot::Capped
        }
        // Resource-aware deferral (jcode "ambient" idea): skip this firing (the
        // cron fires again next interval) when the provider is rate-limited or a
        // user is mid-conversation, so background work never competes with the
        // user. Does NOT bump run_count, so the job isn't consumed.
        Some(_) if crate::providers::retry::is_rate_limited() => {
            tracing::info!(
                "Deferring scheduled job '{}': provider rate-limited, backing off",
                job_id
            );
            RunSlot::Skipped
        }
        Some(_) if pause_on_active() && interactive_active() => {
            tracing::info!("Deferring scheduled job '{}': user session active", job_id);
            RunSlot::Skipped
        }
        Some((_, job)) => {
            job.currently_running = true;
            job.process_start_time = Some(now);
            begin_attempt(job, now);
            job.run_count = job.run_count.saturating_add(1);
            let claimed = job.clone();
            register_running_task(running_tasks, job_id, token.clone());
            RunSlot::Claimed(Box::new(claimed))
        }
    }
}

/// What [`claim_run_slot`] decided, and — crucially — what the caller therefore
/// owes the schedule file.
///
/// It used to be an `Option`, and the `None` arm cost a whole-file rewrite on
/// every deferred tick for no change at all. Naming the auto-pause separately is
/// what lets a skip write nothing (issue #140: every needless write is another
/// chance to clobber another process's job).
enum RunSlot {
    /// Run it. Carries the snapshot to execute.
    Claimed(Box<ScheduledJob>),
    /// Do not run: the job hit `max_runs` and was auto-paused. That pause must
    /// reach disk or it does not survive a restart.
    Capped,
    /// Do not run, and nothing changed.
    Skipped,
}

// ---------------------------------------------------------------------------
// Issue #140 — the schedule file is shared, so nobody may rewrite all of it.
//
// `biorouter schedule …` builds its OWN `Scheduler` over the same
// `schedule.json` the daemon already has open, and the daemon's map is loaded
// once, at construction. The old `persist_jobs` serialised that whole map over
// the file, so the last writer silently deleted every job the other one had
// added since — measured: a CLI-created job vanished the moment the GUI's Pause
// button touched an unrelated schedule.
//
// The fix is that a mutation now READS the current file, applies only the change
// it is responsible for, and writes the result back — all under an exclusive
// cross-process lock, and published with a rename so a reader never sees a torn
// file. Two consequences worth stating, because they are the reason this is not
// simply "merge the map in":
//
//  * a mutation publishes FIELDS, not a job. A stale in-memory copy of a job can
//    no longer overwrite another process's `last_run` just because someone
//    pressed Pause.
//  * every field edit is *modify-if-present* ([`edit_job`]). A job another
//    process deleted stays deleted; only [`Scheduler::add_scheduled_job`] ever
//    inserts.
// ---------------------------------------------------------------------------

/// An exclusive, cross-process lock on the schedule file, held for one whole
/// read-modify-write. Same shape as `knowledge::soul`'s reconcile lock.
struct ScheduleFileLock(fs::File);

impl ScheduleFileLock {
    fn acquire(storage_path: &Path) -> Result<Self, io::Error> {
        if let Some(parent) = storage_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // A sidecar rather than the schedule file itself: the write below
        // replaces `schedule.json` by rename, which would drop a lock held on
        // the old inode while another process still believed it held one.
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(schedule_lock_path(storage_path))?;
        file.lock_exclusive()?;
        Ok(Self(file))
    }
}

impl Drop for ScheduleFileLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

fn schedule_lock_path(storage_path: &Path) -> PathBuf {
    let mut name = storage_path
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_else(|| std::ffi::OsString::from("schedule.json"));
    name.push(".lock");
    storage_path.with_file_name(name)
}

/// The schedule file's current contents.
///
/// A missing or empty file is "no jobs yet". **Everything else that cannot be
/// turned into a job list is an error** — an unreadable file and an unparseable
/// one alike — because of what every caller does next: it applies its own change
/// to whatever comes back and writes the result. Handing back an empty list on a
/// parse failure therefore does not "recover", it *publishes* the emptiness:
/// nothing but [`Scheduler::add_scheduled_job`] ever inserts, so the jobs that
/// failed to parse are gone from the file the moment anything else pauses,
/// finishes or starts a run.
///
/// A copy of the unparseable file is kept aside for the operator to repair from,
/// but that copy is a courtesy — the refusal to continue is what protects the
/// data, and the refusal happens whether or not the copy succeeded.
fn read_jobs_file(storage_path: &Path) -> Result<Vec<ScheduledJob>, io::Error> {
    let data = match fs::read_to_string(storage_path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    if data.trim().is_empty() {
        return Ok(Vec::new());
    }
    match serde_json::from_str(&data) {
        Ok(list) => Ok(list),
        Err(e) => {
            // ⚠ A FIXED name, created only if absent. Every reader comes through
            // here — including the reconcile at the top of every cron tick — so
            // a timestamped copy would leave one `schedule.corrupt-<ms>` file per
            // tick beside a file nobody has repaired yet. Not overwriting also
            // means the FIRST corruption is the one kept, which is the one that
            // still has the jobs in it.
            let backup = storage_path.with_extension("corrupt");
            let kept = if backup.exists() {
                format!(
                    "An earlier copy is already at {} and was left alone.",
                    backup.display()
                )
            } else {
                match fs::copy(storage_path, &backup) {
                    Ok(_) => format!("A copy was kept at {}.", backup.display()),
                    Err(copy_error) => format!(
                        "A copy could NOT be kept ({copy_error}), so the file itself is the only \
                         copy — it has been left exactly as it is."
                    ),
                }
            };
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} is not a valid schedule list ({}). Refusing to continue: the next write \
                     would replace it with an empty one. {kept} Repair or delete the file to \
                     resume scheduling.",
                    storage_path.display(),
                    crate::logging::json_error(&e),
                ),
            ))
        }
    }
}

/// Publish `list` by rename, so a concurrent reader sees either the old file or
/// the new one and never a half-written one.
fn write_jobs_file(storage_path: &Path, list: &[ScheduledJob]) -> Result<(), SchedulerError> {
    let data = serde_json::to_string_pretty(list)?;
    let mut tmp_name = storage_path.as_os_str().to_os_string();
    tmp_name.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp_name);
    fs::write(&tmp, data)?;
    fs::rename(&tmp, storage_path)?;
    Ok(())
}

/// Read the schedule file under the same exclusive lock a write takes, on the
/// blocking pool.
///
/// The lock is not decoration: without it a reader can land between
/// [`write_jobs_file`]'s `fs::write` to the temp file and its `fs::rename`, and
/// — more to the point — a reader that skipped the lock would be a second reader
/// of a shared file with its own policy, which is how the two halves of this
/// module drifted apart in the first place ([`Scheduler::load_jobs_from_storage`]
/// used to open the file itself and treat an unparseable one as "no jobs").
async fn read_jobs(storage_path: &Path) -> Result<Vec<ScheduledJob>, SchedulerError> {
    let storage_path = storage_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let _lock = ScheduleFileLock::acquire(&storage_path)?;
        read_jobs_file(&storage_path).map_err(SchedulerError::from)
    })
    .await
    .map_err(|e| SchedulerError::PersistError(e.to_string()))?
}

/// Apply `change` to the on-disk schedule list under the exclusive lock, and
/// hand back whatever `change` returns.
///
/// The whole read-modify-write runs on the blocking pool: `fs2`'s lock blocks,
/// and holding it across an `.await` on the scheduler's runtime is how a cron
/// callback would deadlock with a route handler.
///
/// `change` returns a `Result`, and an `Err` **aborts the write** — the file is
/// left exactly as it was found. That is what lets a caller decide *under the
/// lock* that its change must not happen at all (see
/// [`Scheduler::add_scheduled_job`], whose duplicate-id check has to see the same
/// list the insert would go into, not this process's memory).
async fn persist_change<F, T>(storage_path: &Path, change: F) -> Result<T, SchedulerError>
where
    F: FnOnce(&mut Vec<ScheduledJob>) -> Result<T, SchedulerError> + Send + 'static,
    T: Send + 'static,
{
    let storage_path = storage_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let _lock = ScheduleFileLock::acquire(&storage_path)?;
        let mut list = read_jobs_file(&storage_path)?;
        let value = change(&mut list)?;
        write_jobs_file(&storage_path, &list)?;
        Ok(value)
    })
    .await
    .map_err(|e| SchedulerError::PersistError(e.to_string()))?
}

/// Edit the on-disk row for `id` **if it is still there**, reporting whether it
/// was.
///
/// The no-op arm is the point: this process's copy of a job is not evidence that
/// the job still exists. Re-inserting it would turn "the CLI deleted a job" into
/// "the daemon undid the delete" — the same silent divergence as #140, mirrored.
///
/// ⚠ The returned `bool` is the other half of that fix, and it is load-bearing.
/// Not resurrecting the row is only half a convergence: a daemon that quietly
/// writes nothing still lists the job, still holds its cron entry, and still
/// fires it. `false` means *the file no longer has this job*, and every caller
/// that can act on that must — see [`Scheduler::forget_job`].
#[must_use]
fn edit_job(list: &mut [ScheduledJob], id: &str, edit: impl FnOnce(&mut ScheduledJob)) -> bool {
    match list.iter_mut().find(|job| job.id == id) {
        Some(job) => {
            edit(job);
            true
        }
        None => false,
    }
}

/// Mark a job as started. Only the run-state fields are published.
///
/// Returns the job's authoritative run count *after* this run was counted, or
/// `None` when the file no longer has the job at all.
async fn persist_run_start(
    storage_path: &Path,
    job: &ScheduledJob,
    counts_toward_cap: bool,
) -> Result<Option<u32>, SchedulerError> {
    let id = job.id.clone();
    let started = job.process_start_time;
    let attempt = job.last_attempt.clone();
    persist_change(storage_path, move |list| {
        let mut count = None;
        let found = edit_job(list, &id, |stored| {
            stored.currently_running = true;
            stored.process_start_time = started;
            stored.last_attempt.clone_from(&attempt);
            // Read-modify-write against the FILE, not `max` against this
            // process's copy. `run_count` is a monotonic counter of firings and
            // this process's copy is loaded once, so two processes running the
            // same `/loop` both wrote `max(disk, stale)` and lost every
            // increment the other made — a bounded loop that never reaches its
            // cap. `run_now` passes `counts_toward_cap = false`, because
            // pressing "Run now" has never consumed a `/loop`'s budget.
            if counts_toward_cap {
                stored.run_count = stored.run_count.saturating_add(1);
            }
            count = Some(stored.run_count);
        });
        Ok(if found { count } else { None })
    })
    .await
}

/// Persist the auto-pause `claim_run_slot` applied when a job hit `max_runs`.
///
/// Returns `false` when the file no longer has the job.
async fn persist_auto_pause(storage_path: &Path, job_id: &str) -> Result<bool, SchedulerError> {
    let id = job_id.to_string();
    persist_change(storage_path, move |list| {
        Ok(edit_job(list, &id, |stored| stored.paused = true))
    })
    .await
}

/// What a finished run writes back onto its job.
///
/// Extracted from the two completion sites (the cron callback and `run_now`) so
/// that the rule issue #148B is about — **`last_run` advances only on a real
/// success** — is one testable statement instead of two copies of an `if`.
/// `last_run` is a data cursor for the Meditation job, so advancing it past a
/// run that was killed or refused silently skips an unprocessed window.
#[derive(Clone, Debug)]
struct RunCompletion {
    finished_at: DateTime<Utc>,
    error: Option<String>,
    failure_kind: Option<String>,
    /// Did the run end in a privacy refusal ([`ScheduledRunRefused`]) — refused
    /// before it built anything, or was it ended by a usage limit
    /// ([`ScheduledRunLimited`])? Either gives a counted firing back.
    refused: bool,
    /// Take back the firing this run was counted as — see
    /// [`Self::for_a_counted_run`].
    uncount: bool,
}

/// The kind of a run's failure.
///
/// This is what a log says of it. The error itself can quote the chat, a command or what one
/// printed, so it goes on the job ([`RunCompletion`]), where the person reads it, and in no log.
fn failure_kind(error: &anyhow::Error) -> String {
    if let Some(abort) = error.downcast_ref::<ScheduledTurnFailure>() {
        abort.kind.clone()
    } else if error.downcast_ref::<ScheduledRunLimited>().is_some() {
        "usage_limit".to_string()
    } else if let Some(provider) = error.downcast_ref::<crate::providers::errors::ProviderError>() {
        provider.kind().wire_code().to_string()
    } else {
        "unknown".to_string()
    }
}

impl RunCompletion {
    fn from_result(result: &Result<String>, finished_at: DateTime<Utc>) -> Self {
        Self {
            finished_at,
            error: result.as_ref().err().map(|e| format!("{e:#}")),
            failure_kind: result.as_ref().err().map(failure_kind),
            refused: result.as_ref().err().is_some_and(|e| {
                e.downcast_ref::<ScheduledRunRefused>().is_some()
                    || e.downcast_ref::<ScheduledRunLimited>().is_some()
            }),
            uncount: false,
        }
    }

    /// The completion of a run that was COUNTED toward `max_runs` when it was
    /// claimed — a timer tick, never "Run now" (`persist_run_start`'s
    /// `counts_toward_cap`).
    ///
    /// A refused run did not run, so it gives its firing back. Independent QA,
    /// 2026-09-14: `loop-81832e88` went 0 → 1 → 2 on refusals alone, so a `/loop`
    /// refused a hundred times auto-stopped without ever having run. Only a
    /// [`ScheduledRunRefused`] or a [`ScheduledRunLimited`] is given back (a
    /// usage limit is the person's pause, whenever in the run it lands): a run
    /// that failed after it started — a provider that could not be built, a
    /// turn that errored — spent the firing, as it always has.
    fn for_a_counted_run(mut self, counted: bool) -> Self {
        self.uncount = counted && self.refused;
        self
    }

    fn apply(&self, job: &mut ScheduledJob) {
        job.currently_running = false;
        job.current_session_id = None;
        job.process_start_time = None;
        if self.uncount {
            job.run_count = job.run_count.saturating_sub(1);
        }
        // Issue #56 (§9.3 C2). A failing tick leaves a job-level error the
        // schedules UI can show, instead of only a log line nobody reads — a
        // scheduled run mints a new session each time, so the failure has no
        // other durable home. Cleared by the next run that succeeds.
        job.last_error.clone_from(&self.error);
        if let Some(attempt) = job.last_attempt.as_mut() {
            if self.error.is_some() {
                if attempt.session_id.is_some() {
                    attempt
                        .last_failed_session_id
                        .clone_from(&attempt.session_id);
                }
                attempt.failure_kind.clone_from(&self.failure_kind);
            } else {
                attempt.phase = "completed".to_string();
                attempt.failure_kind = None;
            }
        }
        if self.error.is_none() {
            job.last_run = Some(self.finished_at);
        }
    }
}

/// Record a finished run, in memory and on disk. Never fails the caller: the run
/// is already over, and a persist error must not also lose the in-memory clear.
///
/// Returns `false` when the file no longer has this job — it was deleted while
/// the run was in flight — so the caller can drop it from this process too.
///
/// `counted` is whether the run was counted toward `max_runs` when it started
/// (a timer tick); a refused counted run gives that firing back, in memory and in
/// the file, by the same read-modify-write that counted it.
///
/// ⚠ **The file first, then the flag and the token together, under the `jobs`
/// lock.** `claim_run_slot` publishes `currently_running` and the cancel token
/// as one fact under that lock (#148A), and this retires them the same way. It
/// used to clear the flag before the write and leave the caller to unregister
/// after it, and on a slow disk the next tick fit in between: it saw the job
/// free, claimed it and registered ITS token, and this run's late unregister
/// then removed that token. The newer run was left with no flag and no token,
/// so a Stop could cancel nothing, and the next `sync_with_file` adopted the
/// file's mid-run count, which auto-paused a capped `/loop` that had never run
/// (`a_refused_timer_tick_does_not_spend_a_run`, on Windows CI, 2026-10-18).
/// While the write is in flight the flag still reads running, so a tick skips
/// as it does for any run in progress.
async fn record_run_completion(
    storage_path: &Path,
    jobs: &Arc<Mutex<JobsMap>>,
    running_tasks: &Arc<StdMutex<RunningTasksMap>>,
    job_id: &str,
    result: &Result<String>,
    counted: bool,
) -> bool {
    let completion = RunCompletion::from_result(result, Utc::now()).for_a_counted_run(counted);
    let id = job_id.to_string();
    let for_disk = completion.clone();
    let attempt = jobs
        .lock()
        .await
        .get(job_id)
        .and_then(|(_, job)| job.last_attempt.clone());
    let still_on_disk = match persist_change(storage_path, move |list| {
        Ok(edit_job(list, &id, |stored| {
            stored.last_attempt = attempt;
            for_disk.apply(stored);
        }))
    })
    .await
    {
        Ok(found) => found,
        Err(e) => {
            tracing::error!("Failed to persist job completion for '{}': {}", job_id, e);
            // A failed write is not evidence the job is gone; keep it.
            true
        }
    };
    let mut jobs_guard = jobs.lock().await;
    if let Some((_, job)) = jobs_guard.get_mut(job_id) {
        completion.apply(job);
    }
    unregister_running_task(running_tasks, job_id);
    drop(jobs_guard);
    still_on_disk
}

/// The cancel-token registry is a plain `std::sync::Mutex` on purpose.
///
/// Issue #148A: `run_now` must get from "this job is now marked running" to
/// "a task owns clearing that mark" without a single `.await` in between, or a
/// dropped handler future strands the flag. A `tokio::sync::Mutex` lock is an
/// await point; these critical sections are a `HashMap` insert and a remove, so
/// a blocking lock costs nothing and closes the window.
fn register_running_task(
    tasks: &Arc<StdMutex<RunningTasksMap>>,
    job_id: &str,
    token: CancellationToken,
) {
    tasks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(job_id.to_string(), token);
}

fn unregister_running_task(tasks: &Arc<StdMutex<RunningTasksMap>>, job_id: &str) {
    tasks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(job_id);
}

// ---------------------------------------------------------------------------
// Issue #140 and QA 2026-09-10 F2: the daemon converges on the file, in BOTH
// directions.
//
// `edit_job` refusing to resurrect a deleted row stops the daemon corrupting the
// file. It does nothing about the daemon's own copy. Another process writes the
// same `<data>/schedule.json` — `biorouter schedule …` when it cannot reach the
// daemon (always the case from an agent's shell, whose environment never
// carries the daemon's secret), a terminal session's own `/loop` and
// `/schedule`, a second daemon — while this process's map used to be filled
// exactly once, at construction.
//
// Issue #140 closed the removal half: a job the file no longer has kept being
// listed and FIRED until a restart, burning tokens on a schedule the user had
// deleted. F2 was the addition half, measured: a job `biorouter schedule add`
// wrote while the desktop app ran was in the file (4 jobs) but not in
// `/schedule/list` or `manage_schedule list` (3), could not be deleted through
// either, and would never fire until a restart — after the CLI had printed
// "Scheduled job added".
//
// So [`Scheduler::sync_with_file`] makes this process's map agree with the file
// — jobs added elsewhere are adopted, jobs removed elsewhere are dropped, and a
// job changed elsewhere (paused, re-timed) takes the file's fields — at every
// moment it matters: before a tick decides to run anything, whenever the job
// list is served, before an operation names a job this process has not seen,
// and every couple of seconds in the daemon ([`Scheduler::spawn_file_watcher`]),
// so a job added elsewhere fires even if nobody ever opens a list.
// ---------------------------------------------------------------------------

/// How often the daemon looks at the schedule file for a change it did not
/// make.
///
/// The same shape, and the same reasoning, as `catalog::WATCH_INTERVAL` for
/// `config.yaml` (issue #112): a `stat` every two seconds rather than a
/// filesystem-notification API, because a `stat` costs nothing and behaves
/// identically on macOS, Windows, Linux and the network mounts a data directory
/// sometimes lives on.
const FILE_WATCH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// The longest the watcher goes without a full sync even when the file's size
/// and mtime have not moved — the backstop for a filesystem whose timestamps are
/// too coarse to tell two same-sized writes apart.
const FILE_SYNC_BACKSTOP: std::time::Duration = std::time::Duration::from_secs(60);

/// The longest a running Biorouter takes to notice a schedule another process
/// wrote to the file. Public so a writer that cannot reach the daemon — the CLI
/// — can tell the user exactly this, and no more.
pub const EXTERNAL_CHANGE_PICKUP: std::time::Duration = FILE_SYNC_BACKSTOP;

/// Size and mtime, as one comparable value. `None` when the file is absent,
/// which is itself a state worth noticing.
fn file_stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// A row as this process holds it: the file's fields, with none of the file's
/// run state.
///
/// `currently_running`, `process_start_time` and `current_session_id` describe
/// a run IN THIS PROCESS — the cancel-token registry that makes a run stoppable
/// is per process — so a row read from the file must not import another
/// process's run into this one. That is also BR-38's load-time rule: a flag
/// left behind by a run that no longer exists would make [`claim_run_slot`]'s
/// overlap guard skip the job forever.
fn without_foreign_run_state(mut row: ScheduledJob) -> ScheduledJob {
    row.currently_running = false;
    row.process_start_time = None;
    row.current_session_id = None;
    row
}

/// Is a run of this job in flight in THIS process?
///
/// Either half is enough: `currently_running` is set by a claim under the
/// `jobs` lock, and the cancel token stays registered until the run's
/// completion has been recorded — so together they cover the whole run,
/// including the window after the flag clears and before the completion reaches
/// the file. Asked under the `jobs` lock, the same nesting `claim_run_slot` uses.
fn runs_here(running_tasks: &Arc<StdMutex<RunningTasksMap>>, job: &ScheduledJob) -> bool {
    job.currently_running
        || running_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&job.id)
}

/// What [`Scheduler::sync_with_file`] remembers between runs, behind the lock
/// that serialises it against this process's own schedule writers.
#[derive(Default)]
struct FileSync {
    /// Rows the sync could not take in, and why — so a row whose workflow file
    /// is missing is reported once, not on every sync for as long as it stays.
    refused: HashMap<String, String>,
}

/// Drop `job_id` from this process's map and cancel its cron entry.
///
/// The map removal is what actually stops the job: [`claim_run_slot`]'s `None`
/// arm skips a job it cannot find. Removing the `tokio_cron_scheduler` entry as
/// well is not tidiness — a stale entry keyed on the same job id would fire
/// alongside a later job re-created under that id, and the two would double-run.
async fn forget_job(jobs: &Arc<Mutex<JobsMap>>, tokio_scheduler: &TokioJobScheduler, job_id: &str) {
    let uuid = jobs.lock().await.remove(job_id).map(|(uuid, _)| uuid);
    if let Some(uuid) = uuid {
        if let Err(e) = tokio_scheduler.remove(&uuid).await {
            tracing::warn!(
                "Dropped job '{}' from memory but could not remove its cron entry: {}",
                job_id,
                e
            );
        }
    }
}

/// One firing of a cron job: reconcile against the file, claim a run slot, run
/// it, record what happened.
///
/// A free function rather than the body of the closure in
/// [`Scheduler::create_cron_task`] because it is the whole lifecycle of a
/// scheduled run and reads as one sequence; the closure keeps only the argument
/// clones that a `move` closure has to make per firing.
///
/// `scheduler` is weak because the closure that holds it lives inside the
/// scheduler's own cron engine; a tick that finds its scheduler gone runs
/// nothing.
async fn run_cron_tick(
    task_job_id: String,
    scheduler: std::sync::Weak<Scheduler>,
    current_jobs_arc: Arc<Mutex<JobsMap>>,
    running_tasks: Arc<StdMutex<RunningTasksMap>>,
    local_storage_path: PathBuf,
    cron_handle: TokioJobScheduler,
) {
    // The file is the shared source of truth, and other processes write it.
    // Converge BEFORE claiming a slot: a job the user deleted must not spend a
    // single token, a job they paused elsewhere must not run, and the tick that
    // discovers the deletion is the one that retires the cron entry. A read
    // failure leaves everything alone.
    let Some(owner) = scheduler.upgrade() else {
        return;
    };
    if let Err(e) = owner.sync_with_file().await {
        tracing::warn!(
            "Could not reconcile {} before running '{}': {}",
            local_storage_path.display(),
            task_job_id,
            e
        );
    }
    drop(owner);

    let cancel_token = CancellationToken::new();
    let job_to_execute = match claim_run_slot(
        &current_jobs_arc,
        &running_tasks,
        &task_job_id,
        &cancel_token,
        Utc::now(),
    )
    .await
    {
        // A deferred tick changed nothing, so it writes nothing.
        RunSlot::Skipped => return,
        RunSlot::Capped => {
            match persist_auto_pause(&local_storage_path, &task_job_id).await {
                Ok(true) => {}
                Ok(false) => forget_job(&current_jobs_arc, &cron_handle, &task_job_id).await,
                Err(e) => {
                    tracing::error!("Failed to persist auto-pause for '{}': {}", task_job_id, e);
                }
            }
            return;
        }
        RunSlot::Claimed(job) => *job,
    };

    match persist_run_start(&local_storage_path, &job_to_execute, true).await {
        // The file's count is authoritative — another process may have fired
        // this same `/loop` since our map was loaded — so adopt it, or
        // `claim_run_slot`'s cap check keeps testing a number that is too low to
        // ever reach `max_runs`.
        Ok(Some(count)) => {
            if let Some((_, job)) = current_jobs_arc.lock().await.get_mut(&task_job_id) {
                job.run_count = job.run_count.max(count);
            }
        }
        // Deleted between the reconcile above and now. The run has not started
        // yet, so abandon it rather than burn a turn.
        Ok(None) => {
            unregister_running_task(&running_tasks, &task_job_id);
            forget_job(&current_jobs_arc, &cron_handle, &task_job_id).await;
            return;
        }
        Err(e) => tracing::error!("Failed to persist job status: {}", e),
    }

    // Boxed, as in `run_now_armed`: see `execute_job`'s note on the stack.
    let standing = job_to_execute.armed_with_private_reach;
    let result = Box::pin(execute_job(
        job_to_execute,
        standing,
        current_jobs_arc.clone(),
        task_job_id.clone(),
        cancel_token.clone(),
    ))
    .await;

    // Clears the flag and unregisters the token together, after the file
    // write; see `record_run_completion` for why the order is load-bearing.
    // `true`: this firing was counted toward `max_runs` above, so a refused run
    // gives it back.
    let still_on_disk = record_run_completion(
        &local_storage_path,
        &current_jobs_arc,
        &running_tasks,
        &task_job_id,
        &result,
        true,
    )
    .await;
    if !still_on_disk {
        forget_job(&current_jobs_arc, &cron_handle, &task_job_id).await;
    }

    match result {
        Ok(_) => tracing::info!("Job '{}' completed", task_job_id),
        Err(ref e) => tracing::error!(
            kind = failure_kind(e),
            "Job '{}' failed; its last error says why",
            task_job_id
        ),
    }
}

pub struct Scheduler {
    tokio_scheduler: TokioJobScheduler,
    jobs: Arc<Mutex<JobsMap>>,
    storage_path: PathBuf,
    running_tasks: Arc<StdMutex<RunningTasksMap>>,
    session_manager: Arc<SessionManager>,
    /// Serialises [`Self::sync_with_file`] against this process's own writers of
    /// the fields a sync would overwrite — add, remove, pause, unpause, update.
    ///
    /// ⚠ Without it a sync can land BETWEEN one of those writers' two halves (the
    /// in-memory change and the file publish) and undo the change in memory:
    /// re-adopt a job `remove_scheduled_job` has just taken out of the map but
    /// not yet out of the file — so a schedule the user deleted fires once more —
    /// or put back the `paused = false` a Pause is about to publish. Held across
    /// both halves of every such writer, and across the whole of every sync.
    file_sync: Mutex<FileSync>,
    /// This scheduler, weakly, for the cron closures [`Self::create_cron_task`]
    /// builds: a tick syncs with the file before it claims anything, and the
    /// closure lives inside this scheduler's own cron engine, so a strong handle
    /// there would be a cycle.
    me: std::sync::Weak<Scheduler>,
}

impl Scheduler {
    pub async fn new(
        storage_path: PathBuf,
        session_manager: Arc<SessionManager>,
    ) -> Result<Arc<Self>, SchedulerError> {
        let internal_scheduler = TokioJobScheduler::new()
            .await
            .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;

        let jobs = Arc::new(Mutex::new(HashMap::new()));
        let running_tasks = Arc::new(StdMutex::new(HashMap::new()));

        let arc_self = Arc::new_cyclic(|me| Self {
            tokio_scheduler: internal_scheduler,
            jobs,
            storage_path,
            running_tasks,
            session_manager,
            file_sync: Mutex::new(FileSync::default()),
            me: me.clone(),
        });

        arc_self.load_jobs_from_storage().await;
        arc_self
            .tokio_scheduler
            .start()
            .await
            .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;

        Ok(arc_self)
    }

    /// Make this process's schedule agree with the schedule file.
    ///
    /// The file is the one source of truth several processes share (see the
    /// note above [`FILE_WATCH_INTERVAL`]). This process's map is a cache of it
    /// plus the state of the runs THIS process is making, and this is the one
    /// place the cache is refreshed:
    ///
    /// - a job the file no longer has is dropped, cron entry and all (#140);
    /// - a job the file has and this process does not is adopted, exactly as a
    ///   job loaded at startup is — its workflow must exist and its cron must
    ///   parse, or it is refused (and reported once, not on every sync);
    /// - a job both have takes the file's fields, and a new cron entry when its
    ///   schedule changed — unless this process is running it, in which case
    ///   this process's copy is authoritative until the run has recorded its end,
    ///   and the next sync catches up.
    ///
    /// An error reading the file changes NOTHING and is returned: a read that
    /// failed is not evidence that anything was added or deleted, and the cost of
    /// the two mistakes is not symmetric — forgetting a job the user still has
    /// means their schedule silently stops.
    pub async fn sync_with_file(&self) -> Result<(), SchedulerError> {
        let mut state = self.file_sync.lock().await;
        self.sync_with_file_locked(&mut state, false).await
    }

    /// `startup` is true only for the first sync, at construction, where a row
    /// still carrying run state is a run the last process never finished.
    async fn sync_with_file_locked(
        &self,
        state: &mut FileSync,
        startup: bool,
    ) -> Result<(), SchedulerError> {
        let on_disk = read_jobs(&self.storage_path).await?;
        let on_disk_ids: std::collections::HashSet<String> =
            on_disk.iter().map(|job| job.id.clone()).collect();

        let vanished: Vec<String> = {
            let jobs_guard = self.jobs.lock().await;
            jobs_guard
                .keys()
                .filter(|id| !on_disk_ids.contains(*id))
                .cloned()
                .collect()
        };
        for id in vanished {
            tracing::info!(
                "Schedule '{}' is no longer in {}; dropping it from this process",
                id,
                self.storage_path.display()
            );
            forget_job(&self.jobs, &self.tokio_scheduler, &id).await;
        }
        state.refused.retain(|id, _| on_disk_ids.contains(id));

        for row in on_disk {
            // BR-38: no run survives the process that made it, so at startup a
            // row persisted mid-run is a run that is already gone. Its flags are
            // dropped below for every row; only here are they news.
            if startup
                && (row.currently_running
                    || row.current_session_id.is_some()
                    || row.process_start_time.is_some())
            {
                tracing::warn!(
                    "Resetting stale running state for scheduled job '{}' on load (session {:?} \
                     did not survive restart)",
                    row.id,
                    row.current_session_id
                );
            }
            self.sync_row(without_foreign_run_state(row), state, startup)
                .await;
        }
        Ok(())
    }

    /// Bring one row of the file into this process. See [`Self::sync_with_file`].
    ///
    /// `startup` only quiets the log: at construction every row is new to this
    /// process, and calling each one an adoption would read as another process
    /// having written it.
    async fn sync_row(&self, row: ScheduledJob, state: &mut FileSync, startup: bool) {
        // What this process holds for the id, read once.
        let held = {
            let jobs_guard = self.jobs.lock().await;
            jobs_guard.get(&row.id).map(|(uuid, job)| {
                (
                    *uuid,
                    job.cron != row.cron,
                    runs_here(&self.running_tasks, job),
                )
            })
        };

        let old_entry = match held {
            // A run of ours is in flight: the next sync after it ends catches up.
            Some((_, _, true)) => return,
            // Same schedule: adopt the file's fields, keeping the cron entry.
            // Re-checked under the lock that `claim_run_slot` takes, so a run
            // that started in between keeps its own state.
            Some((uuid, false, false)) => {
                let mut jobs_guard = self.jobs.lock().await;
                if let Some((held_uuid, job)) = jobs_guard.get_mut(&row.id) {
                    if *held_uuid == uuid && !runs_here(&self.running_tasks, job) {
                        *job = row;
                    }
                }
                return;
            }
            // Re-timed elsewhere: a new cron entry replaces this one below.
            Some((uuid, true, false)) => Some(uuid),
            // Added elsewhere.
            None => None,
        };

        // The admission rule `load_jobs_from_storage` has always applied.
        let admitted = if Path::new(&row.source).exists() {
            self.create_cron_task(row.clone())
                .map_err(|e| format!("its cron entry could not be built: {e}"))
        } else {
            Err(format!("its workflow file {} was not found", row.source))
        };
        let task = match admitted {
            Ok(task) => task,
            Err(why) => {
                if state.refused.get(&row.id) != Some(&why) {
                    tracing::warn!(
                        "Not scheduling '{}' from {}: {}",
                        row.id,
                        self.storage_path.display(),
                        why
                    );
                    state.refused.insert(row.id.clone(), why);
                }
                return;
            }
        };
        state.refused.remove(&row.id);

        let new_uuid = match self.tokio_scheduler.add(task).await {
            Ok(uuid) => uuid,
            Err(e) => {
                tracing::error!("Failed to add job '{}' to the scheduler: {}", row.id, e);
                return;
            }
        };

        // Swap the new entry in only if nothing moved while it was being built;
        // otherwise hand it back and let the next sync decide. Either way exactly
        // one cron entry per job survives — a second one keyed on the same id
        // would fire alongside it.
        let retire = {
            let mut jobs_guard = self.jobs.lock().await;
            let unchanged = match (jobs_guard.get(&row.id), old_entry) {
                (None, None) => true,
                (Some((current, job)), Some(old)) => {
                    *current == old && !runs_here(&self.running_tasks, job)
                }
                _ => false,
            };
            if unchanged {
                if !startup {
                    match old_entry {
                        None => tracing::info!(
                            "Adopted schedule '{}' from {}, written by another process",
                            row.id,
                            self.storage_path.display()
                        ),
                        Some(_) => tracing::info!(
                            "Schedule '{}' was re-timed in {} by another process; it now runs \
                             on '{}'",
                            row.id,
                            self.storage_path.display(),
                            row.cron
                        ),
                    }
                }
                jobs_guard.insert(row.id.clone(), (new_uuid, row));
                old_entry
            } else {
                Some(new_uuid)
            }
        };
        if let Some(uuid) = retire {
            if let Err(e) = self.tokio_scheduler.remove(&uuid).await {
                tracing::warn!("Could not remove a superseded cron entry: {}", e);
            }
        }
    }

    /// Sync before looking `id` up, if this process has never heard of it.
    ///
    /// Every operation that names a job — delete, pause, run now, stop — used to
    /// answer "not found" for a job another process had added, because only the
    /// file knew it. That is how `manage_schedule delete` could not remove the
    /// job `biorouter schedule add` had just created (QA 2026-09-10, F2).
    async fn sync_if_unknown(&self, id: &str) {
        if self.jobs.lock().await.contains_key(id) {
            return;
        }
        if let Err(e) = self.sync_with_file().await {
            tracing::warn!(
                "Could not reconcile {} while looking for '{}': {}",
                self.storage_path.display(),
                id,
                e
            );
        }
    }

    /// Keep this process in step with changes other processes make to the
    /// schedule file, for as long as this scheduler lives.
    ///
    /// Started by the daemon — and only by the daemon, which is the one process
    /// meant to run schedules for as long as it is up. It stats the file every
    /// [`FILE_WATCH_INTERVAL`] and syncs when the file changed, or at least every
    /// [`FILE_SYNC_BACKSTOP`]. Without it a job another process adds is adopted
    /// only when something lists schedules or another job's tick happens to run,
    /// so it could miss its own time entirely.
    pub fn spawn_file_watcher(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        self.spawn_file_watcher_every(FILE_WATCH_INTERVAL, FILE_SYNC_BACKSTOP)
    }

    fn spawn_file_watcher_every(
        self: &Arc<Self>,
        interval: std::time::Duration,
        backstop: std::time::Duration,
    ) -> tokio::task::JoinHandle<()> {
        let me = Arc::downgrade(self);
        let path = self.storage_path.clone();
        tokio::spawn(async move {
            // ⚠ No baseline until this watcher's own first sync. Taking the
            // file's stamp when the task starts would adopt, as "already seen",
            // any write that landed after this scheduler loaded the file and
            // before the task first ran — and that write would then wait for
            // the backstop. So the first poll always syncs.
            let mut seen: Option<Option<(u64, std::time::SystemTime)>> = None;
            let mut synced_at = tokio::time::Instant::now();
            let mut reported: Option<String> = None;
            loop {
                tokio::time::sleep(interval).await;
                let Some(scheduler) = me.upgrade() else {
                    return;
                };
                let stamp = file_stamp(&path);
                if seen.as_ref() == Some(&stamp) && synced_at.elapsed() < backstop {
                    continue;
                }
                match scheduler.sync_with_file().await {
                    // The stamp read BEFORE the sync is the one recorded, so a
                    // write that lands during the sync is seen next time.
                    Ok(()) => {
                        seen = Some(stamp);
                        reported = None;
                    }
                    // Retried on the next poll; reported once per distinct
                    // failure, because a corrupt file would otherwise log every
                    // two seconds until someone repairs it.
                    Err(e) => {
                        let text = e.to_string();
                        if reported.as_deref() != Some(text.as_str()) {
                            tracing::warn!("Could not sync with {}: {}", path.display(), text);
                            reported = Some(text);
                        }
                    }
                }
                synced_at = tokio::time::Instant::now();
            }
        })
    }

    fn create_cron_task(&self, job: ScheduledJob) -> Result<Job, SchedulerError> {
        let job_for_task = job.clone();
        let scheduler = self.me.clone();
        let jobs_arc = self.jobs.clone();
        let storage_path = self.storage_path.clone();
        let running_tasks_arc = self.running_tasks.clone();
        // `JobsSchedulerLocked` is a handle, and cloning it clones the handle —
        // the tick needs one so it can retire its own cron entry when the file
        // says the job is gone (see `Scheduler::sync_with_file`).
        let cron_handle = self.tokio_scheduler.clone();

        if job.cron.split_whitespace().count() == 5 {
            tracing::warn!(
                "Job '{}' has legacy 5-field cron '{}', converting to 6-field",
                job.id,
                job.cron
            );
        }
        let cron = normalize_cron(&job.cron)?;

        let local_tz = Local::now().timezone();

        Job::new_async_tz(&cron, local_tz, move |_uuid, _l| {
            tracing::info!("Cron task triggered for job '{}'", job_for_task.id);
            Box::pin(run_cron_tick(
                job_for_task.id.clone(),
                scheduler.clone(),
                jobs_arc.clone(),
                running_tasks_arc.clone(),
                storage_path.clone(),
                cron_handle.clone(),
            ))
        })
        .map_err(|e| SchedulerError::CronParseError(e.to_string()))
    }

    pub async fn add_scheduled_job(
        &self,
        original_job_spec: ScheduledJob,
        make_copy: bool,
    ) -> Result<(), SchedulerError> {
        // ⚠ FIRST, ahead of every other check and long before anything derives a
        // path from it. The id names a file (see [`validate_schedule_id`]), and
        // the copy below used to run before the cron was parsed and before the
        // duplicate guard, so `{"id": "/tmp/pwned"}` landed `/tmp/pwned.yaml`
        // even on the request paths that answered 400 or 409.
        validate_schedule_id(&original_job_spec.id)?;
        // Held to the end: between the file write below and the map insert, a
        // sync would see a row this process does not hold yet and adopt it —
        // and the insert would then leave a second cron entry for the same job.
        let _sync = self.file_sync.lock().await;
        {
            let jobs_guard = self.jobs.lock().await;
            if jobs_guard.contains_key(&original_job_spec.id) {
                return Err(SchedulerError::JobIdExists(original_job_spec.id.clone()));
            }
        }

        let mut stored_job = original_job_spec;
        let job_id = stored_job.id.clone();
        let original_source = stored_job.source.clone();

        // The copy is PLANNED here and PERFORMED at the bottom, once every
        // refusal has had its say.
        //
        // ⚠ The order is the fix, not a tidy-up. `fs::copy` truncates its
        // destination, and the destination is `<id>.<ext>` — so copying before
        // the duplicate guard meant a rejected `add` that merely reused an
        // existing id had already overwritten *that job's* workflow file, and
        // then answered 409 as though nothing had happened.
        let planned_copy = if make_copy {
            Some(planned_workflow_copy(&stored_job)?)
        } else {
            None
        };
        // The scheduler is the authority on ownership, not the caller: whether
        // `source` is a file we wrote is decided right here, by `make_copy`, and
        // whatever the construction site put in the field is overwritten. See
        // [`scheduler_owns_source`] for what the answer is then used for.
        stored_job.owns_source = Some(planned_copy.is_some());
        if let Some(destination) = planned_copy.as_ref() {
            stored_job.source = destination.to_string_lossy().into_owned();
            stored_job.current_session_id = None;
            stored_job.process_start_time = None;
        }

        // Built before the write so an invalid cron is refused without touching
        // the file, and so the write below is the last fallible step that can
        // leave the two out of step.
        //
        // ⚠ It is built from the job as it will be STORED, which is why the
        // source rewrite above happens first — but note that the task itself
        // only ever reads the id and the cron string (`run_cron_tick` re-reads
        // the row), so this cannot bind a stale path.
        let cron_task = self.create_cron_task(stored_job.clone())?;

        // The ONE mutation that inserts. Everything else edits in place, so that
        // a job another process removed is never resurrected (issue #140).
        //
        // ⚠ The duplicate-id check is HERE, inside the lock, and not only in the
        // memory check at the top of this function. The memory check asks "does
        // *this process* know that id", which a daemon that has never seen a
        // CLI-created job answers `false` to — and the old `retain(…); push(…)`
        // then force-replaced the stranger's row, taking its cron, its cursor
        // and (via `make_copy`) its workflow file with it. An `Err` from the
        // closure leaves the file exactly as it was.
        //
        // ⚠ The write also precedes the map insert on purpose: a tick that fires
        // in the gap reconciles against a file that already has the job, whereas
        // the other order would have the reconcile delete a job that was mid-add.
        let spec_for_disk = stored_job.clone();
        let id_for_disk = job_id.clone();
        persist_change(&self.storage_path, move |list| {
            if list.iter().any(|job| job.id == id_for_disk) {
                return Err(SchedulerError::JobIdExists(id_for_disk));
            }
            list.push(spec_for_disk);
            Ok(())
        })
        .await?;

        // The row is ours now — the id was a slug, the cron parsed, and no other
        // process holds this id — so the copy can finally happen. If it fails
        // the row is taken back out, because a job whose workflow file does not
        // exist would fire forever and fail every time.
        if let Some(destination) = planned_copy {
            if let Err(error) = fs::copy(Path::new(&original_source), &destination) {
                let id_to_undo = job_id.clone();
                let _ = persist_change(&self.storage_path, move |list| {
                    list.retain(|job| job.id != id_to_undo);
                    Ok(())
                })
                .await;
                return Err(SchedulerError::StorageError(error));
            }
        }

        let job_uuid = self
            .tokio_scheduler
            .add(cron_task)
            .await
            .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;

        {
            let mut jobs_guard = self.jobs.lock().await;
            jobs_guard.insert(job_id, (job_uuid, stored_job));
        }
        Ok(())
    }

    pub async fn schedule_workflow(
        &self,
        workflow_path: PathBuf,
        cron_schedule: Option<String>,
    ) -> Result<(), SchedulerError> {
        self.schedule_workflow_armed(workflow_path, cron_schedule, None)
            .await
    }

    /// [`Self::schedule_workflow`], recording whether the request that armed the
    /// schedule could reach private work — see
    /// [`ScheduledJob::armed_with_private_reach`]. `None` records nothing.
    pub async fn schedule_workflow_armed(
        &self,
        workflow_path: PathBuf,
        cron_schedule: Option<String>,
        armed_with_private_reach: Option<bool>,
    ) -> Result<(), SchedulerError> {
        let workflow_path_str = workflow_path.to_string_lossy().to_string();

        // A schedule another process made for this same workflow is one this
        // process has to find, or it adds a second schedule beside it.
        if let Err(e) = self.sync_with_file().await {
            tracing::warn!(
                "Could not reconcile {} before scheduling {}: {}",
                self.storage_path.display(),
                workflow_path_str,
                e
            );
        }
        let existing_job_id = {
            let jobs_guard = self.jobs.lock().await;
            jobs_guard
                .iter()
                .find(|(_, (_, job))| job.source == workflow_path_str)
                .map(|(id, _)| id.clone())
        };

        match cron_schedule {
            Some(cron) => {
                if let Some(job_id) = existing_job_id {
                    self.update_schedule_armed(&job_id, cron, armed_with_private_reach)
                        .await
                } else {
                    let job_id = self.generate_unique_job_id(&workflow_path).await;
                    let job = ScheduledJob {
                        id: job_id,
                        source: workflow_path_str,
                        cron,
                        last_run: None,
                        currently_running: false,
                        paused: false,
                        current_session_id: None,
                        process_start_time: None,
                        run_count: 0,
                        max_runs: None,
                        // A workflow scheduled by path has no creating chat.
                        creator_session_id: None,
                        last_error: None,
                        last_attempt: None,
                        owns_source: None,
                        armed_with_private_reach,
                        accepted_public_model: None,
                    };
                    self.add_scheduled_job(job, false).await
                }
            }
            None => {
                if let Some(job_id) = existing_job_id {
                    self.remove_scheduled_job(&job_id, false).await
                } else {
                    Ok(())
                }
            }
        }
    }

    async fn generate_unique_job_id(&self, path: &Path) -> String {
        let base_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unnamed")
            .to_string();

        let jobs_guard = self.jobs.lock().await;
        let mut id = base_id.clone();
        let mut counter = 1;

        while jobs_guard.contains_key(&id) {
            id = format!("{}_{}", base_id, counter);
            counter += 1;
        }

        id
    }

    /// Fill the in-memory map from the schedule file, at construction.
    ///
    /// It is the first [`Self::sync_with_file`] — with an empty map every row is
    /// an addition — so a job loaded at startup and a job adopted from the file
    /// later pass one admission rule rather than two copies of it.
    ///
    /// ⚠ It goes through [`read_jobs`] rather than opening the file itself. It
    /// used to be a second reader with its own policy — no [`ScheduleFileLock`],
    /// and an unparseable file silently became "no jobs" without so much as a
    /// copy aside — and it is the reader most likely to *meet* a corrupt file,
    /// since it runs before anything else in the process has touched it.
    async fn load_jobs_from_storage(self: &Arc<Self>) {
        let mut state = self.file_sync.lock().await;
        if let Err(e) = self.sync_with_file_locked(&mut state, true).await {
            tracing::error!(
                "Failed to read {}: {}. Starting with an empty schedule list; the file has \
                 NOT been modified.",
                self.storage_path.display(),
                e
            );
        }
    }

    /// Every schedule this process knows about, after reconciling against the
    /// file.
    ///
    /// The reconcile is why this is not a bare map read. `/schedule/list`,
    /// `platform__manage_schedule list` and `biorouter schedule list` are the
    /// surfaces a user checks after changing a schedule somewhere else, and a map
    /// loaded once at construction would keep listing a deleted job and never
    /// list an added one — see [`Self::sync_with_file`]. A read failure is logged
    /// and the map served as-is, because failing to read the file is not
    /// evidence that anything changed.
    pub async fn list_scheduled_jobs(&self) -> Vec<ScheduledJob> {
        if let Err(e) = self.sync_with_file().await {
            tracing::warn!(
                "Could not reconcile {} while listing schedules: {}",
                self.storage_path.display(),
                e
            );
        }
        self.jobs
            .lock()
            .await
            .values()
            .map(|(_, j)| j.clone())
            .collect()
    }

    /// Remove a job, and its workflow file **only if the scheduler wrote that
    /// file**.
    ///
    /// ⚠ `remove_owned_workflow` is a request, not a permission.
    /// [`scheduler_owns_source`] has the last word, so a `true` from a caller
    /// that cannot tell a copy from a pointer — which is every HTTP and CLI
    /// delete, none of which reads the job first — can no longer take the user's
    /// own workflow with it.
    pub async fn remove_scheduled_job(
        &self,
        id: &str,
        remove_owned_workflow: bool,
    ) -> Result<(), SchedulerError> {
        self.sync_if_unknown(id).await;
        // Held across the map removal AND the file write: a sync between the two
        // would find the row still on disk and adopt it straight back, and a
        // schedule the user had just deleted would fire once more.
        let _sync = self.file_sync.lock().await;
        let (job_uuid, workflow_to_delete) = {
            let mut jobs_guard = self.jobs.lock().await;
            match jobs_guard.remove(id) {
                // Decided from the row while we still hold it, so the two halves
                // of the answer — the path and the right to delete it — can
                // never come from different jobs.
                Some((uuid, job)) => {
                    let path = (remove_owned_workflow && scheduler_owns_source(&job))
                        .then(|| job.source.clone());
                    (uuid, path)
                }
                // Not something this process can schedule — a row whose workflow
                // file is gone is never adopted — but still a row in the file,
                // and deleting it is the one way to clear it without an editor.
                None => return self.remove_unscheduled_row(id).await,
            }
        };

        self.tokio_scheduler
            .remove(&job_uuid)
            .await
            .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;

        if let Some(workflow_path) = workflow_to_delete {
            let path = Path::new(&workflow_path);
            if path.exists() {
                fs::remove_file(path)?;
            }
        }

        let removed_id = id.to_string();
        persist_change(&self.storage_path, move |list| {
            list.retain(|job| job.id != removed_id);
            Ok(())
        })
        .await?;
        Ok(())
    }

    /// Delete a row this process holds no job for, straight from the file.
    ///
    /// `JobNotFound` only when the file has no such row either. The row's
    /// workflow file is left alone: a row is left unscheduled almost always
    /// because that file is already gone, and [`scheduler_owns_source`]'s own
    /// rule is that a doubtful unlink costs at most an orphaned copy — which is
    /// why the scheduler still has exactly one `remove_file`, in
    /// [`Self::remove_scheduled_job`].
    async fn remove_unscheduled_row(&self, id: &str) -> Result<(), SchedulerError> {
        let removed_id = id.to_string();
        persist_change(&self.storage_path, move |list| {
            let position = list
                .iter()
                .position(|job| job.id == removed_id)
                .ok_or_else(|| SchedulerError::JobNotFound(removed_id.clone()))?;
            list.remove(position);
            Ok(())
        })
        .await
    }

    pub async fn sessions(
        &self,
        sched_id: &str,
        limit: usize,
    ) -> Result<Vec<(String, Session)>, SchedulerError> {
        let all_sessions = self
            .session_manager
            .list_sessions()
            .await
            .map_err(|e| SchedulerError::StorageError(io::Error::other(e)))?;

        let mut schedule_sessions: Vec<(String, Session)> = all_sessions
            .into_iter()
            .filter(|s| s.schedule_id.as_deref() == Some(sched_id))
            .map(|s| (s.id.clone(), s))
            .collect();

        schedule_sessions.sort_by(|a, b| b.1.created_at.cmp(&a.1.created_at));
        schedule_sessions.truncate(limit);

        Ok(schedule_sessions)
    }

    /// Run a schedule immediately.
    ///
    /// ## Issue #148A — the run must outlive its caller
    ///
    /// This is reached from an axum handler, and **axum drops a handler's future
    /// when the client disconnects.** The old body marked the job
    /// `currently_running`, persisted that, and then awaited `execute_job`
    /// *inline*; every line that cleared the flag came after that await. A
    /// browser tab closed mid-run — or any dropped request — therefore left the
    /// flag set forever, and a job with `currently_running == true` is skipped
    /// by [`claim_run_slot`], refused by `pause_schedule` and refused by
    /// `update_schedule`. One dropped request bricked the schedule until the
    /// daemon restarted (BR-38's load-time reconcile was the only escape).
    ///
    /// So the run is handed to a **detached task** that owns the whole
    /// lifecycle, and this function only awaits its handle. Dropping a
    /// `JoinHandle` does not cancel the task, so the completion path — clearing
    /// the flag, recording `last_run`/`last_error`, persisting — always runs.
    ///
    /// ⚠ Between the claim below and `tokio::spawn` there is deliberately **no
    /// `.await`**. Re-introducing one (a `tokio::sync::Mutex` on the cancel-token
    /// registry, an eager persist) re-opens exactly the window this fixes, and
    /// nothing in the type system will say so.
    pub async fn run_now(&self, sched_id: &str) -> Result<String, SchedulerError> {
        self.run_now_armed(sched_id, None).await
    }

    /// [`Self::run_now`], for THIS run only on the standing of the request that
    /// asked for it — see [`ScheduledJob::armed_with_private_reach`].
    ///
    /// ⚠ **Not recorded on the job.** Pressing "Run now" starts one run; it has
    /// never changed what the schedule does on its own, and it does not start
    /// now. `Some(_)` is handed to the run beside its job and to nothing else, so
    /// the job still says who armed it, which is what [`belongs_to_private_work`]
    /// reads, while the check the run makes is about the request that started it —
    /// including a public-only caller admitted to public work whose model then
    /// resolves private before the run binds it. `None` leaves the job's record
    /// in charge, as a timer tick does.
    pub async fn run_now_armed(
        &self,
        sched_id: &str,
        armed_with_private_reach: Option<bool>,
    ) -> Result<String, SchedulerError> {
        self.sync_if_unknown(sched_id).await;
        let cancel_token = CancellationToken::new();
        let job_to_run = {
            let mut jobs_guard = self.jobs.lock().await;
            match jobs_guard.get_mut(sched_id) {
                Some((_, job)) => {
                    if job.currently_running {
                        return Err(SchedulerError::AnyhowError(anyhow!(
                            "Job '{}' is already running",
                            sched_id
                        )));
                    }
                    job.currently_running = true;
                    job.process_start_time = Some(Utc::now());
                    begin_attempt(job, Utc::now());
                    // Under the SAME lock that published `currently_running`.
                    // See `claim_run_slot`: the flag and the token are two halves
                    // of one fact, and registering after releasing `jobs` left a
                    // window in which `kill_running_job` could see a running job
                    // and find no token to cancel.
                    register_running_task(&self.running_tasks, sched_id, cancel_token.clone());
                    job.clone()
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            }
        };

        let jobs = self.jobs.clone();
        let running_tasks = self.running_tasks.clone();
        let storage_path = self.storage_path.clone();
        let cron_handle = self.tokio_scheduler.clone();
        let job_id = sched_id.to_string();

        let handle = tokio::spawn(async move {
            // `false`: pressing "Run now" has never consumed a `/loop`'s
            // `max_runs` budget, and making it do so would let the schedules UI
            // silently retire a bounded loop.
            match persist_run_start(&storage_path, &job_to_run, false).await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    // Deleted from the file since this process loaded it. Give
                    // up the claim rather than run a schedule that is gone.
                    unregister_running_task(&running_tasks, &job_id);
                    forget_job(&jobs, &cron_handle, &job_id).await;
                    return Err(anyhow!(
                        "schedule '{job_id}' no longer exists; it was deleted while this run was \
                         being started"
                    ));
                }
                Err(e) => {
                    tracing::error!("Failed to persist run-now start for '{}': {}", job_id, e);
                }
            }

            // Boxed: a run's whole setup and turn is one large future, and inline its debug
            // copies sit in this task's frame under the agent loop (`execute_job`'s note).
            let standing = armed_with_private_reach.or(job_to_run.armed_with_private_reach);
            let result = Box::pin(execute_job(
                job_to_run,
                standing,
                jobs.clone(),
                job_id.clone(),
                cancel_token,
            ))
            .await;

            // Flag and token retire together — see `record_run_completion`.
            // `false`: "Run now" was never counted, so there is nothing to give back.
            let still_on_disk = record_run_completion(
                &storage_path,
                &jobs,
                &running_tasks,
                &job_id,
                &result,
                false,
            )
            .await;
            if !still_on_disk {
                forget_job(&jobs, &cron_handle, &job_id).await;
            }
            result
        });

        match handle.await {
            Ok(Ok(session_id)) => Ok(session_id),
            Ok(Err(e)) => Err(SchedulerError::AnyhowError(anyhow!(
                "Job '{}' failed: {}",
                sched_id,
                e
            ))),
            // A panicked run is the one case the completion path above cannot
            // reach; BR-38's load-time reconcile clears the flag on restart.
            Err(join_error) => Err(SchedulerError::SchedulerInternalError(format!(
                "scheduled run '{sched_id}' panicked: {join_error}"
            ))),
        }
    }

    pub async fn pause_schedule(&self, sched_id: &str) -> Result<(), SchedulerError> {
        self.sync_if_unknown(sched_id).await;
        // Held across the memory change and its publish, so a sync cannot land
        // between them and put the old `paused` back from the file.
        let _sync = self.file_sync.lock().await;
        {
            let mut jobs_guard = self.jobs.lock().await;
            match jobs_guard.get_mut(sched_id) {
                Some((_, job)) => {
                    if job.currently_running {
                        return Err(SchedulerError::AnyhowError(anyhow!(
                            "Cannot pause running schedule '{}'",
                            sched_id
                        )));
                    }
                    job.paused = true;
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            }
        }

        self.publish_paused(sched_id, true, None).await
    }

    pub async fn unpause_schedule(&self, sched_id: &str) -> Result<(), SchedulerError> {
        self.unpause_schedule_armed(sched_id, None).await
    }

    /// [`Self::unpause_schedule`], recording whether the request that resumed
    /// the schedule could reach private work — see
    /// [`ScheduledJob::armed_with_private_reach`] and [`Self::reach_to_record`].
    /// `None` records nothing.
    pub async fn unpause_schedule_armed(
        &self,
        sched_id: &str,
        armed_with_private_reach: Option<bool>,
    ) -> Result<(), SchedulerError> {
        self.sync_if_unknown(sched_id).await;
        let armed_with_private_reach = self
            .reach_to_record(sched_id, armed_with_private_reach)
            .await;
        let _sync = self.file_sync.lock().await;
        {
            let mut jobs_guard = self.jobs.lock().await;
            match jobs_guard.get_mut(sched_id) {
                Some((_, job)) => {
                    job.paused = false;
                    if armed_with_private_reach.is_some() {
                        job.armed_with_private_reach = armed_with_private_reach;
                    }
                }
                None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            }
        }

        self.publish_paused(sched_id, false, armed_with_private_reach)
            .await
    }

    /// What a resume or a re-time asked for with this reach records.
    ///
    /// Once the chat that made a schedule gives no model, `Some(true)` is what says
    /// that the schedule belongs to private work ([`belongs_to_private_work`]). A
    /// schedule that does not, and whose runs take a public model, needs no such
    /// record to run, and writing it would stop its next run. So nothing is written.
    ///
    /// Public means public to both refusals. [`scheduled_run_refusal`] first judges the
    /// provider by its name, so a provider that ships private and is set to a public
    /// model (a cloud model, another address) does need the record, or no resume would
    /// ever let the run go. The record may then hold the next run back as private work,
    /// and the press after that lets it go ([`Self::accept_public_model`]).
    async fn reach_to_record(&self, sched_id: &str, reach: Option<bool>) -> Option<bool> {
        if reach != Some(true) {
            return reach;
        }
        let job = self.jobs.lock().await.get(sched_id)?.1.clone();
        let (Some(name), model, source @ RunModelSource::DefaultInPlaceOfCreator) =
            scheduled_run_model(&job, &self.session_manager).await
        else {
            return reach;
        };
        let public = crate::privacy::ProviderTier::Public;
        let stays_public = crate::workflow::privacy::declared_provider_tier(&name).await == public
            && run_tier_before_building(&name, &model, source).await == Some(public)
            && !belongs_to_private_work(&job, &self.session_manager).await;
        (!stays_public).then_some(true)
    }

    /// Publish the one field pause/unpause owns.
    ///
    /// Issue #140: this used to serialise the *whole* in-memory map, so pressing
    /// Pause in the desktop app deleted every schedule the CLI had added since
    /// the daemon started.
    ///
    /// A row the file no longer has is not re-inserted — and, since the fix's
    /// other half, is not left in this process either: pausing a job somebody
    /// deleted tells us the deletion happened, so the job is dropped here and
    /// the caller is told it is gone.
    ///
    /// `armed_with_private_reach` is published beside it when it is `Some`, in
    /// the same write — a resume is an arming ([`Self::unpause_schedule_armed`]).
    async fn publish_paused(
        &self,
        sched_id: &str,
        paused: bool,
        armed_with_private_reach: Option<bool>,
    ) -> Result<(), SchedulerError> {
        let id = sched_id.to_string();
        let found = persist_change(&self.storage_path, move |list| {
            Ok(edit_job(list, &id, |stored| {
                stored.paused = paused;
                if armed_with_private_reach.is_some() {
                    stored.armed_with_private_reach = armed_with_private_reach;
                }
            }))
        })
        .await?;
        if !found {
            forget_job(&self.jobs, &self.tokio_scheduler, sched_id).await;
            return Err(SchedulerError::JobNotFound(sched_id.to_string()));
        }
        Ok(())
    }

    pub async fn update_schedule(
        &self,
        sched_id: &str,
        new_cron: String,
    ) -> Result<(), SchedulerError> {
        self.update_schedule_armed(sched_id, new_cron, None).await
    }

    /// [`Self::update_schedule`], recording whether the request that re-timed
    /// the schedule could reach private work — see
    /// [`ScheduledJob::armed_with_private_reach`] and [`Self::reach_to_record`].
    /// `None` records nothing.
    ///
    /// ⚠ **Recorded even when the cron does not change.** "Re-save it" is the
    /// remedy [`SCHEDULED_RUN_NEEDS_PRIVATE_REACH`] offers, and the Schedules
    /// editor's Save sends the time it already had; a record that moved only
    /// with the cron would leave that person's schedule refused.
    ///
    /// ⚠ **A time the engine refuses changes nothing.** The new cron entry is built
    /// first, because a schedule whose old entry is already gone has no timer until
    /// the next sync puts one back.
    pub async fn update_schedule_armed(
        &self,
        sched_id: &str,
        new_cron: String,
        armed_with_private_reach: Option<bool>,
    ) -> Result<(), SchedulerError> {
        self.sync_if_unknown(sched_id).await;
        let armed_with_private_reach = self
            .reach_to_record(sched_id, armed_with_private_reach)
            .await;
        // Held across the swap of the cron entry and the publish: a sync in
        // between would read the old cron from the file and build a second entry.
        let _sync = self.file_sync.lock().await;
        let re_timed = {
            let mut jobs_guard = self.jobs.lock().await;
            let Some((_, job)) = jobs_guard.get_mut(sched_id) else {
                return Err(SchedulerError::JobNotFound(sched_id.to_string()));
            };
            if job.currently_running {
                return Err(SchedulerError::AnyhowError(anyhow!(
                    "Cannot update running schedule '{}'",
                    sched_id
                )));
            }
            let moved = new_cron != job.cron;
            // The time did not move and there is nothing to record.
            if !moved && armed_with_private_reach.is_none() {
                return Ok(());
            }
            let mut updated = job.clone();
            updated.cron = new_cron.clone();
            if armed_with_private_reach.is_some() {
                updated.armed_with_private_reach = armed_with_private_reach;
            }
            if moved {
                Some((self.create_cron_task(updated.clone())?, updated))
            } else {
                // The cron entry stays, only the record is published below.
                *job = updated;
                None
            }
        };

        if let Some((cron_task, updated)) = re_timed {
            let new_uuid = self
                .tokio_scheduler
                .add(cron_task)
                .await
                .map_err(|e| SchedulerError::SchedulerInternalError(e.to_string()))?;
            let retire = match self.jobs.lock().await.get_mut(sched_id) {
                Some((uuid, job)) => {
                    job.cron = updated.cron;
                    job.armed_with_private_reach = updated.armed_with_private_reach;
                    std::mem::replace(uuid, new_uuid)
                }
                None => new_uuid,
            };
            if let Err(e) = self.tokio_scheduler.remove(&retire).await {
                tracing::warn!("Could not remove a superseded cron entry: {}", e);
            }
        }

        let id = sched_id.to_string();
        let found = persist_change(&self.storage_path, move |list| {
            Ok(edit_job(list, &id, |stored| {
                stored.cron = new_cron;
                if armed_with_private_reach.is_some() {
                    stored.armed_with_private_reach = armed_with_private_reach;
                }
            }))
        })
        .await?;
        if !found {
            forget_job(&self.jobs, &self.tokio_scheduler, sched_id).await;
            return Err(SchedulerError::JobNotFound(sched_id.to_string()));
        }
        Ok(())
    }

    /// The person saved this schedule again, or resumed it. When that is what its runs
    /// were waiting for, record it ([`ScheduledJob::accepted_public_model`]).
    ///
    /// ⚠ **Call it only for a request that carried the person's own proof**, after
    /// the save or the resume. Nothing else decides this: a caller stating a private
    /// model, a chat and an approval card could reach the schedule, and none of them
    /// is the person saying where private work may go.
    ///
    /// Records it only when the last run was refused for [`SCHEDULED_RUN_PRIVATE_WORK`] and
    /// the next one would be again ([`waits_for_the_person`]). Until that refusal nothing
    /// has told the person that private work would use a public model, so a press decides
    /// nothing about it. The other two refusals are about a private model: a press after
    /// one of them only takes it back, the next run gives the reason that is true then,
    /// and the press after that decides. A schedule that is gone has nothing to record.
    ///
    /// Any of the three refusals is cleared, because each asks for the save or the resume
    /// this is, and the next run can be a day away.
    pub async fn accept_public_model(&self, sched_id: &str) -> Result<(), SchedulerError> {
        self.sync_if_unknown(sched_id).await;
        let job = self
            .jobs
            .lock()
            .await
            .get(sched_id)
            .map(|(_, job)| job.clone());
        let Some(job) = job else {
            return Ok(());
        };
        if !last_run_was_refused(&job) {
            return Ok(());
        }
        let accepted = waits_for_the_person(&job, &self.session_manager).await;
        self.edit_row(sched_id, move |job| {
            if accepted {
                job.accepted_public_model = Some(true);
            }
            if last_run_was_refused(job) {
                job.last_error = None;
            }
        })
        .await
    }

    /// A run was refused before it was started ([`scheduled_run_preflight`]). Keep the
    /// reason on the schedule, as a run refused when it starts does, so that the page
    /// shows it and the person's save or resume answers it
    /// ([`Self::accept_public_model`]).
    pub async fn record_refusal(
        &self,
        sched_id: &str,
        refusal: &'static str,
    ) -> Result<(), SchedulerError> {
        self.edit_row(sched_id, move |job| {
            job.last_error = Some(refusal.to_string());
        })
        .await
    }

    /// Make `edit` to a schedule in the file and in memory, wherever it still is.
    async fn edit_row(
        &self,
        sched_id: &str,
        edit: impl Fn(&mut ScheduledJob) + Copy + Send + 'static,
    ) -> Result<(), SchedulerError> {
        let _sync = self.file_sync.lock().await;
        let id = sched_id.to_string();
        persist_change(&self.storage_path, move |list| {
            Ok(edit_job(list, &id, edit))
        })
        .await?;
        if let Some((_, job)) = self.jobs.lock().await.get_mut(sched_id) {
            edit(job);
        }
        Ok(())
    }

    /// Stop a run that is in progress.
    ///
    /// ⚠ **A cancel that cancelled nothing is an error, not a success.** This
    /// used to return `Ok(())` whenever `running_tasks` held no token — the
    /// route then reported *"Successfully killed running job"*, the desktop
    /// Stop button went quiet, and the run carried on. That is the shape of the
    /// #148 cancel complaint. After the fix in [`claim_run_slot`] and
    /// [`Scheduler::run_now`] the token is registered under the same lock that
    /// publishes `currently_running`, and cleared only after the completion has
    /// been recorded, so "running with no token" no longer has a legitimate
    /// window: reaching it means the run already finished (or that this process
    /// is not the one running it), and the caller must be told.
    pub async fn kill_running_job(&self, sched_id: &str) -> Result<(), SchedulerError> {
        self.kill_running_job_inner(sched_id, None).await
    }

    /// [`kill_running_job`](Self::kill_running_job), but it stops the run ONLY
    /// while that run is still the one in `expected_session_id`.
    ///
    /// Issue #56. A stop of a scheduled run is gated on the chat the run is in
    /// (`routes::session_reach::work_reach`), and the gate has to read that chat
    /// out of the scheduler before it can decide — so between the decision and
    /// the kill there is a gap, and a **schedule id is stable across runs while
    /// `current_session_id` is not**. Run N in a public chat can therefore end
    /// and run N+1 in a *private* chat begin inside that gap, and an unchecked
    /// kill would land on the run nobody authorized.
    ///
    /// Passing the chat the caller was actually admitted to closes it: if the
    /// run has changed under the decision, this refuses instead of stopping the
    /// wrong one. `None` means "do not check" and is what the unchecked
    /// [`kill_running_job`](Self::kill_running_job) passes.
    pub async fn kill_running_job_in_session(
        &self,
        sched_id: &str,
        expected_session_id: Option<&str>,
    ) -> Result<(), SchedulerError> {
        self.kill_running_job_inner(sched_id, Some(expected_session_id))
            .await
    }

    /// ⚠ **`jobs` is acquired ONCE and held across the check AND the cancel.**
    /// The two used to be separate acquisitions — the running check released the
    /// lock and `running_tasks` was taken afterwards — which is the window the
    /// doc on [`kill_running_job_in_session`](Self::kill_running_job_in_session)
    /// describes. There is deliberately **no `.await` between the lock and the
    /// `token.cancel()`**; adding one re-opens it and nothing in the type system
    /// will say so. `running_tasks` is a std mutex taken inside the `jobs`
    /// guard, which is the same order [`claim_run_slot`] and
    /// [`Scheduler::run_now`] use, so the nesting cannot deadlock.
    async fn kill_running_job_inner(
        &self,
        sched_id: &str,
        expected_session_id: Option<Option<&str>>,
    ) -> Result<(), SchedulerError> {
        self.sync_if_unknown(sched_id).await;
        let jobs_guard = self.jobs.lock().await;
        match jobs_guard.get(sched_id) {
            None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),
            Some((_, job)) if !job.currently_running => {
                return Err(SchedulerError::AnyhowError(anyhow!(
                    "Schedule '{}' is not running",
                    sched_id
                )));
            }
            Some((_, job)) => {
                if let Some(expected) = expected_session_id {
                    if job.current_session_id.as_deref() != expected {
                        return Err(SchedulerError::AnyhowError(anyhow!(
                            "Schedule '{}' is no longer running the run this request was \
                             authorized against: it has started a new run since. Nothing was \
                             cancelled.",
                            sched_id
                        )));
                    }
                }
            }
        }

        let cancelled = {
            let tasks = self
                .running_tasks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match tasks.get(sched_id) {
                Some(token) => {
                    token.cancel();
                    true
                }
                None => false,
            }
        };
        drop(jobs_guard);

        if !cancelled {
            return Err(SchedulerError::AnyhowError(anyhow!(
                "Schedule '{}' has no run this process can stop: it is marked running but the \
                 run has already finished, or it was started by another Biorouter process. \
                 Nothing was cancelled.",
                sched_id
            )));
        }
        Ok(())
    }

    pub async fn get_running_job_info(
        &self,
        sched_id: &str,
    ) -> Result<Option<(String, DateTime<Utc>)>, SchedulerError> {
        self.sync_if_unknown(sched_id).await;
        let jobs_guard = self.jobs.lock().await;
        match jobs_guard.get(sched_id) {
            Some((_, job)) if job.currently_running => {
                match (&job.current_session_id, &job.process_start_time) {
                    (Some(sid), Some(start)) => Ok(Some((sid.clone(), *start))),
                    _ => Ok(None),
                }
            }
            Some(_) => Ok(None),
            None => Err(SchedulerError::JobNotFound(sched_id.to_string())),
        }
    }
}

/// The `(provider_name, model_config)` a scheduled run binds, and where that
/// model came from.
///
/// The source is read off the SAME creator read the model is, and returned
/// with it: [`scheduled_run_refusal`] turns on whether the default is standing
/// in for a creator chat, and a second read could see a chat that was deleted
/// in between and answer about a model this run did not resolve.
///
/// Issue #56 (§9.3 C2). This used to read `Config::global()` and nothing else,
/// which is wrong twice over:
///
/// * **R5.** A `/loop` or `/schedule` created from a chat running on a private
///   model produced runs on the user's *commercial* default — the schedule
///   quietly does its work somewhere the chat that asked for it would not.
/// * **C2.** Under §6.3 a `Scheduled` session inherits its creator's
///   classification, and Gate A refuses a public provider on a private row. A
///   job created from a private chat would therefore fail on *every* tick,
///   forever, with no repair affordance — a fresh session is minted per run, so
///   there is nothing for the user to switch.
///
/// The creating session is consulted first and the global default is the
/// fallback, so a job with no creator (a workflow scheduled from the CLI or the
/// schedules route) behaves exactly as it did before. A creator row that is
/// gone, or that records no provider, also falls back rather than failing: the
/// chat may legitimately have been deleted long after the schedule was made.
/// That fallback is [`RunModelSource::DefaultInPlaceOfCreator`], and whether a
/// run may take it onto a PRIVATE default is [`scheduled_run_refusal`]'s call.
async fn resolve_scheduled_provider(
    job: &ScheduledJob,
    session_manager: &SessionManager,
) -> Result<(String, crate::model::ModelConfig, RunModelSource)> {
    let binding = creator_binding(job, session_manager).await;
    let source = binding.source();
    match binding {
        CreatorBinding::Bound {
            provider_name,
            model_config,
        } => {
            // A row with a provider but no model config is a legacy row;
            // `Agent::update_provider` has always written both together.
            // Fall back for the model alone, exactly as
            // `Agent::rebind_from_row` does, rather than discarding a
            // perfectly good provider.
            let model_config = match model_config {
                Some(model_config) => model_config,
                None => {
                    let model_name = Config::global().get_biorouter_model()?;
                    crate::model::ModelConfig::new(&model_name)?
                }
            };
            return Ok((provider_name, model_config, source));
        }
        CreatorBinding::NoProvider(creator_id) => tracing::warn!(
            job = %job.id,
            session = %creator_id,
            "the chat this schedule was created from records no provider; \
             using the global default"
        ),
        CreatorBinding::Unreadable(creator_id, e) => tracing::warn!(
            job = %job.id,
            session = %creator_id,
            "the chat this schedule was created from could not be read ({}); \
             using the global default",
            crate::logging::error_kind(&e)
        ),
        CreatorBinding::NoCreator => {}
    }

    let config = Config::global();
    let provider_name = config.get_biorouter_provider()?;
    let model_name = config.get_biorouter_model()?;
    Ok((
        provider_name,
        crate::model::ModelConfig::new(&model_name)?,
        source,
    ))
}

/// What the chat a schedule was created from says about the model its runs
/// bind: the first half of [`resolve_scheduled_provider`], split out so that
/// [`scheduled_run_provider_name`] asks exactly the same question.
enum CreatorBinding {
    /// The schedule names no creating chat.
    NoCreator,
    /// The creating chat could not be read, so its runs use the global default.
    Unreadable(String, anyhow::Error),
    /// The creating chat records no provider, so its runs use the global default.
    NoProvider(String),
    /// The creating chat's own binding, which its runs take.
    Bound {
        provider_name: String,
        model_config: Option<crate::model::ModelConfig>,
    },
}

impl CreatorBinding {
    /// Where a run that reads this binding gets its model. The ONE mapping:
    /// [`resolve_scheduled_provider`] returns it beside the model, and the tests
    /// ask it of each shape without needing a configured default.
    fn source(&self) -> RunModelSource {
        match self {
            CreatorBinding::Bound { .. } => RunModelSource::CreatorChat,
            CreatorBinding::NoCreator => RunModelSource::ConfiguredDefault,
            CreatorBinding::NoProvider(_) | CreatorBinding::Unreadable(..) => {
                RunModelSource::DefaultInPlaceOfCreator
            }
        }
    }
}

async fn creator_binding(job: &ScheduledJob, session_manager: &SessionManager) -> CreatorBinding {
    let Some(creator_id) = job.creator_session_id.as_deref() else {
        return CreatorBinding::NoCreator;
    };
    match session_manager.get_session(creator_id, false).await {
        Ok(creator) => match creator.provider_name {
            Some(provider_name) => CreatorBinding::Bound {
                provider_name,
                model_config: creator.model_config,
            },
            None => CreatorBinding::NoProvider(creator_id.to_string()),
        },
        Err(e) => CreatorBinding::Unreadable(creator_id.to_string(), e),
    }
}

/// The NAME of the provider a run of `job` would bind if it started now: the
/// creating chat's provider when that chat records one, the global default
/// otherwise, and `None` when neither is set (a run then fails before it binds
/// anything).
///
/// ⚠ **The resolution [`execute_job`] uses, not a copy of it.** Issue #56: the
/// schedule write routes ask this whether the work a caller is about to start,
/// re-time or remove runs on a private model, and a second spelling of "which
/// model does a scheduled run use" is the first thing that would drift from the
/// one a run actually takes. It constructs no provider and reads no model
/// config, so it needs no credentials.
pub async fn scheduled_run_provider_name(
    job: &ScheduledJob,
    session_manager: &SessionManager,
) -> Option<String> {
    scheduled_run_model(job, session_manager).await.0
}

/// [`scheduled_run_provider_name`], the model beside it and the [`RunModelSource`]
/// both came from, off ONE creator read — what [`scheduled_run_refusal`] and
/// [`private_work_refusal`] need, resolved the way [`resolve_scheduled_provider`]
/// resolves it. The model is empty when none is configured.
async fn scheduled_run_model(
    job: &ScheduledJob,
    session_manager: &SessionManager,
) -> (Option<String>, String, RunModelSource) {
    let binding = creator_binding(job, session_manager).await;
    let source = binding.source();
    let (name, model) = match binding {
        CreatorBinding::Bound {
            provider_name,
            model_config,
        } => (
            Some(provider_name),
            model_config.map(|config| config.model_name),
        ),
        CreatorBinding::NoCreator
        | CreatorBinding::NoProvider(_)
        | CreatorBinding::Unreadable(..) => (Config::global().get_biorouter_provider().ok(), None),
    };
    let model = model
        .or_else(|| Config::global().get_biorouter_model().ok())
        .unwrap_or_default();
    (name, model, source)
}

/// Does this schedule belong to private work?
///
/// A schedule no chat made does not, whatever its earlier runs were: it runs on the
/// default model, and always has. One a chat made does when any of these holds:
///
/// * that chat is private;
/// * that chat is gone, and whoever last armed the schedule could reach private
///   work. A private chat's schedule records that, and nothing else is left to ask.
///   A caller that could not reach private work cannot clear the record after the
///   chat went: [`schedule_work`] refuses it a chat that cannot be read;
/// * an earlier run of it started a chat that is private. This is what a schedule
///   saved before the record existed has to show for itself.
///
/// A store that cannot answer is a yes. The reverse, a public schedule taken for a
/// private one, costs the person a press ([`Scheduler::accept_public_model`]).
///
/// `armed_with_private_reach` is read off the JOB, never off the request that
/// started this run: a person pressing Run now says nothing about where the
/// schedule came from.
pub(crate) async fn belongs_to_private_work(
    job: &ScheduledJob,
    session_manager: &SessionManager,
) -> bool {
    let Some(creator_id) = job.creator_session_id.as_deref() else {
        return false;
    };
    match session_manager.schedule_origin(creator_id, &job.id).await {
        Ok(origin) => {
            origin.private_run
                || match origin.creator {
                    Some(tier) => tier.is_private(),
                    None => job.armed_with_private_reach == Some(true),
                }
        }
        Err(error) => {
            tracing::warn!(
                job = %job.id,
                "could not read where this schedule came from, so it counts as private work: {}",
                crate::logging::error_kind(&error)
            );
            true
        }
    }
}

/// The tier the model of a run has, from metadata alone: what
/// `Provider::tier` will answer of the instance, asked before one is built. `None`
/// when only the instance can say.
///
/// Not [`crate::workflow::privacy::declared_provider_tier`], which is the tier a
/// provider ships at. A local provider can be configured at a public address, and a
/// provider the person added can be a private one.
async fn run_tier_before_building(
    provider_name: &str,
    model: &str,
    source: RunModelSource,
) -> Option<crate::privacy::ProviderTier> {
    let (metadata, provider_type) = crate::providers::providers()
        .await
        .into_iter()
        .find(|(metadata, _)| metadata.name == provider_name)?;
    let tier = crate::model_setup::preview::preview_axes(&metadata, provider_type, model).tier;
    // A chat's own model is restored at the address the chat saved, not the
    // configured one, so the configured one says nothing either way.
    let saved_address = source == RunModelSource::CreatorChat && metadata.tier.is_private();
    (!saved_address).then_some(tier)
}

/// Did the last run of `job` end with [`SCHEDULED_RUN_PRIVATE_WORK`], and would a run
/// started now be refused for it again? Then the person's save or resume is the decision
/// that reason asks for.
async fn waits_for_the_person(job: &ScheduledJob, session_manager: &SessionManager) -> bool {
    if job.last_error.as_deref() != Some(SCHEDULED_RUN_PRIVATE_WORK)
        || job.accepted_public_model == Some(true)
        || !belongs_to_private_work(job, session_manager).await
    {
        return false;
    }
    let (name, model, source) = scheduled_run_model(job, session_manager).await;
    let Some(name) = name else {
        return false;
    };
    // `None`: only a built model can say, so what the last run said stands.
    let tier = run_tier_before_building(&name, &model, source).await;
    tier.is_none_or(|tier| !tier.is_private())
}

/// Did the last run of `job` end with one of the refusals that ask the person to resume
/// the schedule or save it again?
fn last_run_was_refused(job: &ScheduledJob) -> bool {
    [
        SCHEDULED_RUN_NEEDS_PRIVATE_REACH,
        SCHEDULED_RUN_CREATOR_GONE,
        SCHEDULED_RUN_PRIVATE_WORK,
    ]
    .iter()
    .any(|refusal| job.last_error.as_deref() == Some(*refusal))
}

/// Would a run of `job` started NOW, on the standing `armed_with_private_reach`
/// (the job's own record, or the one a run-now request carries), be refused
/// before it starts? The refusal it would give, or `None`.
///
/// Asked by a surface that answers "started" to a person before the run exists
/// — `/schedule run` — so that it does not say a run began that
/// [`execute_job`] is about to refuse. The same resolution and the same pure
/// decisions [`execute_job`] asks before it builds a provider. It is not the gate:
/// the run asks again, of the model it resolves when it starts.
pub async fn scheduled_run_preflight(
    job: &ScheduledJob,
    session_manager: &SessionManager,
    enforced: bool,
    armed_with_private_reach: Option<bool>,
) -> Option<&'static str> {
    let private_work = belongs_to_private_work(job, session_manager).await;
    let (name, model, source) = scheduled_run_model(job, session_manager).await;
    // No provider anywhere: the run fails on its own, and that is not a
    // privacy refusal to predict.
    let name = name?;
    if let Some(refusal) = scheduled_run_refusal(
        enforced,
        armed_with_private_reach,
        source,
        crate::workflow::privacy::declared_provider_tier(&name).await,
    ) {
        return Some(refusal);
    }
    private_work_refusal(
        enforced,
        private_work,
        job.accepted_public_model,
        run_tier_before_building(&name, &model, source).await,
    )
}

/// A schedule's work, reduced to the one question every door that creates,
/// runs, re-times, pauses, resumes or removes a schedule turns on: may a caller
/// that can reach only public work touch it?
///
/// `Unreadable` is answered exactly as `Private` is; it is kept apart only so a
/// door can be honest about why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleWork {
    Public,
    Private,
    /// A chat the schedule names could not be read.
    Unreadable,
}

impl ScheduleWork {
    /// Anything but `Public` needs a caller that could reach private work.
    pub const fn is_public(self) -> bool {
        matches!(self, ScheduleWork::Public)
    }

    /// The reduction, pure so every corner is asserted: the run's model, then
    /// each chat the schedule names. `Unreadable` dominates `Private`, which
    /// dominates `Public`.
    pub fn reduce(
        run_model: crate::privacy::ProviderTier,
        chats: impl IntoIterator<Item = ScheduleWork>,
    ) -> ScheduleWork {
        let start = if run_model.is_private() {
            ScheduleWork::Private
        } else {
            ScheduleWork::Public
        };
        chats
            .into_iter()
            .fold(start, |work, chat| match (work, chat) {
                (ScheduleWork::Unreadable, _) | (_, ScheduleWork::Unreadable) => {
                    ScheduleWork::Unreadable
                }
                (ScheduleWork::Private, _) | (_, ScheduleWork::Private) => ScheduleWork::Private,
                (ScheduleWork::Public, ScheduleWork::Public) => ScheduleWork::Public,
            })
    }
}

/// Issue #56 — THE definition of a schedule's private work, asked by every door
/// that changes one: the daemon's schedule routes
/// (`routes::session_reach::schedule_reach`) and the `/schedule` and `/loop`
/// slash verbs (`agents::recurring`). One function, so the two doors cannot
/// drift into two answers.
///
/// Private in exactly three ways, each read off the job rather than asserted by
/// a caller:
///
/// * the chat it was made from (`creator_session_id`) is private, or cannot be
///   read — a run takes THAT chat's model;
/// * the chat a run of it is in right now (`current_session_id`) is private, or
///   cannot be read;
/// * the model its runs bind is private — [`scheduled_run_provider_name`], the
///   run's own resolution, and its DECLARED tier. No provider anywhere is
///   Public: such a run fails before it binds anything.
///
/// It is about what the schedule touches now, because it decides who may change it.
/// [`belongs_to_private_work`] asks where the work came from, to decide which model
/// may do it, so it also counts an earlier run that became private. That schedule can
/// still be managed as public work: its next run is held to the other rule.
///
/// Metadata only: a chat's tier is read without its messages.
pub async fn schedule_work(job: &ScheduledJob, session_manager: &SessionManager) -> ScheduleWork {
    let mut chats = Vec::with_capacity(2);
    for chat in [
        job.creator_session_id.as_deref(),
        job.current_session_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        chats.push(match session_manager.get_session(chat, false).await {
            Ok(row) if row.privacy_tier == crate::privacy::SessionClassification::Private => {
                ScheduleWork::Private
            }
            Ok(_) => ScheduleWork::Public,
            Err(_) => ScheduleWork::Unreadable,
        });
    }
    let run_model = match scheduled_run_provider_name(job, session_manager).await {
        Some(name) => crate::workflow::privacy::declared_provider_tier(&name).await,
        None => crate::privacy::ProviderTier::Public,
    };
    ScheduleWork::reduce(run_model, chats)
}

fn scheduled_prompt(job: &ScheduledJob, workflow: &Workflow) -> String {
    let base = workflow
        .prompt
        .as_ref()
        .or(workflow.instructions.as_ref())
        .cloned()
        .unwrap_or_default();
    if job.id != crate::knowledge::soul::MEDITATION_SCHEDULE_ID {
        return base;
    }

    let after = job
        .last_run
        .unwrap_or_else(|| Utc::now() - chrono::Duration::days(7));
    format!(
        "{base}\n\nMeditation discovery window: when searching Chat Recall, pass after_date exactly as `{}`. This cursor is the last successful Meditation run; on the first run it covers seven days. Exclude this scheduled session and every result whose name starts with `Scheduled job:`. If no real user session remains, make no knowledge write.",
        after.to_rfc3339()
    )
}

/// Delete the chat a scheduled run made for itself when the run failed before
/// its first message: nothing happened in it, and nobody can open it, because
/// History lists only chats with messages. A failure to delete is logged and
/// the run's own error still stands.
async fn discard_unstarted_run_session(session_manager: &SessionManager, session_id: &str) {
    if let Err(error) = session_manager.delete_session(session_id).await {
        tracing::warn!(
            session_id,
            "could not delete the empty chat of a scheduled run that failed before it started: \
             {error:#}"
        );
    }
}

/// The refusal for a scheduled run at the monthly usage limit, `None` below it
/// or with no monthly limit set.
async fn monthly_usage_limit_refusal(
    session_manager: &SessionManager,
    limits: &crate::config::usage::UsageLimits,
) -> Option<&'static str> {
    crate::agents::usage_limit::reached_monthly_limit_with(session_manager, limits)
        .await
        .map(|_| crate::agents::usage_limit::SCHEDULED_RUN_MONTH_LIMIT)
}

/// `standing` is the reach THIS run is held to: the job's own record for a timer
/// tick, the request's for a Run now ([`Scheduler::run_now_armed`]).
#[allow(clippy::too_many_lines)]
async fn execute_job(
    job: ScheduledJob,
    standing: Option<bool>,
    jobs: Arc<Mutex<JobsMap>>,
    job_id: String,
    cancel_token: CancellationToken,
) -> Result<String> {
    if job.source.is_empty() {
        return Ok(job.id.to_string());
    }

    let workflow_path = Path::new(&job.source);
    let workflow_content = fs::read_to_string(workflow_path)?;
    let stock_meditation =
        crate::knowledge::soul::uses_meditation_memory_review(&job.id, &workflow_content);
    let workflow_content = if stock_meditation {
        crate::knowledge::soul::MEDITATION_WORKFLOW_YAML
    } else {
        &workflow_content
    };

    // Item 8: read the file the way every other door reads a workflow
    // (`Workflow::from_content`; YAML reads JSON too), so a top-level key that
    // belongs inside `decision_settings` or `orchestration_plan` refuses the
    // run instead of disappearing. The raw `serde_yaml` / `serde_json` parse
    // this replaced kept such a key out of its `Workflow` without a word, and
    // the run started without the monitors or plan its file declares. Nothing
    // exists yet, so a refused run leaves nothing behind.
    let workflow = Workflow::from_content(workflow_content)
        .map_err(|error| error.context(crate::workflow::runtime::WORKFLOW_NOT_STARTED))?;

    let agent = Agent::new();

    // At the monthly usage limit no run starts (a run is spend nobody is
    // watching). Refused before anything exists, so the firing is given back.
    if let Some(refusal) = monthly_usage_limit_refusal(
        agent.config.session_manager.as_ref(),
        &crate::config::usage::UsageLimits::load(),
    )
    .await
    {
        return Err(ScheduledRunRefused(refusal).into());
    }

    // Issue #56: whose work this is, read before the model is resolved, so a chat
    // that goes in between still counts for what it was.
    let private_work = Box::pin(belongs_to_private_work(
        &job,
        agent.config.session_manager.as_ref(),
    ))
    .await;

    // Issue #56 (§9.3 C2 / R5). The creating chat's model first, the global
    // default only as a fallback — see [`resolve_scheduled_provider`].
    let (provider_name, model_config, model_source) =
        resolve_scheduled_provider(&job, agent.config.session_manager.as_ref()).await?;
    update_attempt(&jobs, &job_id, |attempt| {
        attempt.provider = Some(provider_name.clone());
        attempt.model = Some(model_config.model_name.clone());
        attempt.phase = "provider_setup".to_string();
    })
    .await;

    // Issue #56. The schedule routes admitted whoever armed this job on the
    // model its runs resolved THEN; this is the model they resolve NOW. A job
    // armed by a request that could reach only public work does not start a
    // private-capability chat with nobody present, whatever moved in between —
    // and neither does a job nobody with private reach armed, once its creator
    // chat is gone and the private default stands in for that chat's model. See
    // `ScheduledJob::armed_with_private_reach`. Read ONCE for both checks.
    let tiers_enforced = crate::privacy::privacy_tiers_enabled();
    if let Some(refusal) = scheduled_run_refusal(
        tiers_enforced,
        standing,
        model_source,
        crate::workflow::privacy::declared_provider_tier(&provider_name).await,
    ) {
        return Err(ScheduledRunRefused(refusal).into());
    }
    // And the other direction: private work does not move to a public model
    // because its chat went, unless the person said so.
    if let Some(refusal) = private_work_refusal(
        tiers_enforced,
        private_work,
        job.accepted_public_model,
        Box::pin(run_tier_before_building(
            &provider_name,
            &model_config.model_name,
            model_source,
        ))
        .await,
    ) {
        return Err(ScheduledRunRefused(refusal).into());
    }

    // ⚠ DELIBERATE BEHAVIOUR CHANGE, and the one place this task makes a job
    // fail that used to run. `resolve_scheduled_provider` falls back carefully —
    // a creator row that is gone, or that records no provider, yields the global
    // default — but a creator that DID name a provider is taken at its word, and
    // if that provider can no longer be constructed (its credential was revoked,
    // its endpoint retired) this `?` ends the run.
    //
    // Falling back to the global default here instead would be the R5 defect
    // wearing a repair's clothing: the job silently moves the private chat's
    // work onto the user's commercial default, which is exactly what the chat
    // chose a private model to avoid. And under C2 it would not even work — a
    // `Scheduled` row inherits its creator's classification, so Gate A refuses
    // the public bind a few lines below regardless.
    //
    // Failing loudly is therefore the correct outcome, and it is no longer
    // invisible: `run_workflow_job` records the error on the job as
    // `last_error`, and both schedule views render it.
    //
    // ⚠ This function's frame sits under the whole agent loop of the run, so its large
    // awaits (the provider, each extension, the setup block) are boxed: in a debug build
    // every inline await keeps copies of its future in this frame (`Agent::reply`'s note).
    let agent_provider = Box::pin(async {
        if model_source == RunModelSource::CreatorChat {
            crate::providers::create_from_persisted(&provider_name, model_config).await
        } else {
            crate::providers::create(&provider_name, model_config).await
        }
    })
    .await?;
    // The same two questions of the instance the bind below will use, before any
    // extension is added or any chat is made.
    if let Some(refusal) = scheduled_run_refusal(
        tiers_enforced,
        standing,
        model_source,
        agent_provider.tier(),
    ) {
        return Err(ScheduledRunRefused(refusal).into());
    }
    if let Some(refusal) = private_work_refusal(
        tiers_enforced,
        private_work,
        job.accepted_public_model,
        Some(agent_provider.tier()),
    ) {
        return Err(ScheduledRunRefused(refusal).into());
    }
    // Said on the schedule before a chat exists, not as a run that examined 0 chats.
    if stock_meditation && !crate::memory::can_draft(agent_provider.as_ref()) {
        return Err(ScheduledRunRefused(crate::memory::MODEL_CANNOT_DRAFT).into());
    }

    update_attempt(&jobs, &job_id, |attempt| {
        attempt.phase = "provider_readiness".to_string();
    })
    .await;
    agent_provider.validate_readiness().await?;
    update_attempt(&jobs, &job_id, |attempt| {
        attempt.phase = "setup".to_string();
    })
    .await;

    let mut extensions = resolve_extensions_for_new_session(workflow.extensions.as_deref(), None);
    crate::workflow::runtime::ensure_required_extensions(&workflow, &mut extensions);
    for ext in extensions {
        Box::pin(agent.add_extension(ext.clone())).await?;
    }

    let session = agent
        .config
        .session_manager
        .create_session(
            std::env::current_dir()?,
            format!("Scheduled job: {}", job.id),
            SessionType::Scheduled,
        )
        .await?;
    update_attempt(&jobs, &job_id, |attempt| {
        attempt.session_id = Some(session.id.clone());
    })
    .await;

    // Everything from here to the first message can still refuse the run: the
    // bind, a required skill that is missing or switched off, the workflow's
    // own setup. Such a run never started, so it must not leave its chat
    // behind. Diagnostics 20261006_2: Daily Meditation failed its skill check
    // every night, and each failure left one empty "Scheduled job:
    // daily-meditation" row in the store, hidden from History because it has
    // no messages.
    let setup = Box::pin(async {
        agent.update_provider(agent_provider, &session.id).await?;

        let prepared_workflow_prompt = crate::workflow::runtime::prepare_prompt(
            agent.config.session_manager.as_ref(),
            &session.id,
            &workflow,
        )
        .await?;

        // Persist and apply the workflow before the first model call. Scheduled
        // runs used to load only `extensions`; their declared knowledge base,
        // required skills, instructions, and structured-output components were
        // silently ignored until after the turn had already finished.
        agent
            .config
            .session_manager
            .update(&session.id)
            .schedule_id(Some(job.id.clone()))
            .workflow(Some(workflow.clone()))
            .apply()
            .await?;

        // Seeds the monitors and phase plan the workflow declares into this new
        // chat first, with the master switch this run already sampled. A seed
        // that cannot apply them refuses here, so the run never starts and its
        // error reads "The workflow was not started: <sentence>".
        //
        // DR-33 (design §1.8, §3.7): a run whose workflow's decision models
        // would make its chat public lowers it only when the schedule records
        // the person's acceptance. No schedule records one yet (see
        // `SCHEDULE_RECORDS_NO_PUBLIC_DECISION_ACCEPTANCE`), so such a run is
        // refused with the scheduled sentence and nothing is sent. A run whose
        // chat starts private (a private creator) is refused with its own.
        crate::workflow::runtime::install_prepared(
            &agent,
            &session.id,
            &workflow,
            true,
            prepared_workflow_prompt,
            crate::workflow::runtime::InstallPrivacy::new(
                tiers_enforced,
                crate::workflow::supervision::SeedConsent::Schedule {
                    accepted: SCHEDULE_RECORDS_NO_PUBLIC_DECISION_ACCEPTANCE,
                },
            ),
        )
        .await?;
        Ok::<(), anyhow::Error>(())
    })
    .await;
    if let Err(error) = setup {
        update_attempt(&jobs, &job_id, |attempt| attempt.session_id = None).await;
        discard_unstarted_run_session(agent.config.session_manager.as_ref(), &session.id).await;
        return Err(error);
    }

    let mut jobs_guard = jobs.lock().await;
    if let Some((_, job_def)) = jobs_guard.get_mut(job_id.as_str()) {
        job_def.current_session_id = Some(session.id.clone());
    }
    drop(jobs_guard);
    update_attempt(&jobs, &job_id, |attempt| {
        attempt.phase = "turn".to_string();
    })
    .await;

    let prompt_text = scheduled_prompt(&job, &workflow);

    let user_message = Message::user().with_text(prompt_text);
    let mut conversation = Conversation::new_unvalidated(vec![user_message.clone()]);

    let session_config = SessionConfig {
        id: session.id.clone(),
        schedule_id: Some(job.id.clone()),
        max_turns: None,
        max_tool_calls: None,
        budget: None,
        retry_config: workflow.retry.clone(),
        reasoning_effort: None,
    };

    let session_id = session_config.id.clone();
    // Kept, because the outcome of this run is decided partly by whether the
    // token fired — see `finish_scheduled_run` at the bottom of this function.
    let run_token = cancel_token.clone();

    // ⚠ **A scheduled run is unattended by definition, and the scope must cover
    // the whole RUN — not the reply call, and certainly not a single dispatch.**
    //
    // `Agent::reply` returns a *stream*: almost nothing happens inside the call
    // that builds it, and every tool the turn dispatches runs while the loop
    // below polls it. `without_human_surface` is a `tokio::task_local`, so it
    // follows the future it is wrapped around and NOTHING else — wrapping only
    // the `reply(..)` call would set the flag for the construction and clear it
    // before the first tool ever ran, which is the exact shape of the mistake
    // this comment exists to stop being made again.
    //
    // Without it, a decision raised inside a `SessionType::Scheduled` session
    // parks a card in a queue no interface drains: nobody can answer it, the run
    // blocks until the TTL, and the outcome used to be recorded as a success —
    // which for `daily-meditation` silently consumed a day of the user's chats.
    //
    // ⚠ This covers everything that asks through `PendingUserActions::park` or
    // `ActionRequiredManager::request_and_wait` (any MCP server's
    // `create_elicitation` included), and the tool-permission prompt in
    // `agents/tool_execution.rs`, which refuses at once with
    // `UNATTENDED_APPROVAL_RESPONSE` instead of parking for its TTL (#543).
    let transcript = &mut conversation;
    let stream_error = crate::user_surface::without_human_surface(async {
        if stock_meditation {
            let counts = crate::session_context::with_session_id(Some(session_id.clone()), async {
                crate::memory::scan_and_draft(
                    agent.config.session_manager.as_ref(),
                    agent.provider().await?,
                    crate::memory::Trigger::Nightly {
                        session_id: session_id.clone(),
                    },
                    cancel_token,
                )
                .await
            })
            .await?;
            if !run_token.is_cancelled() {
                let status = Message::assistant().with_text(counts.report());
                agent
                    .config
                    .session_manager
                    .add_message(&session_id, &status)
                    .await?;
            }
            return Ok(None);
        }

        let stream = crate::session_context::with_session_id(Some(session_id.clone()), async {
            agent
                .reply(user_message, session_config, Some(cancel_token))
                .await
        })
        .await?;

        use futures::StreamExt;
        let mut stream = std::pin::pin!(stream);

        let mut stream_error = None;
        while let Some(message_result) = stream.next().await {
            tokio::task::yield_now().await;

            if let Err(error) = apply_scheduled_stream_item(transcript, message_result) {
                tracing::error!(kind = failure_kind(&error), "Error in agent stream");
                stream_error = Some(error);
                break;
            }
        }
        Ok::<_, anyhow::Error>(stream_error)
    })
    .await?;

    // Scheduled run finished: SessionEnd hooks (awaited; failure-open).
    {
        let hooks = agent.hooks_manager();
        // BR-28: shutdown boundary — join any observe-only hook still running
        // from the run's last turn, so it finishes here instead of being killed
        // mid-flight when the runtime tears the job's tasks down.
        hooks
            .join_fired(crate::hooks::FIRE_JOIN_BUDGET_SHUTDOWN)
            .await;
        let mut payload = crate::hooks::HookPayload::new(
            crate::hooks::HookEvent::SessionEnd,
            &session.id,
            session.working_dir.to_string_lossy(),
        );
        payload.source = Some("scheduled_run_complete".to_string());
        hooks
            .dispatch(
                crate::hooks::HookEvent::SessionEnd,
                Some("scheduled_run_complete"),
                &payload,
                &session.working_dir,
            )
            .await;
    }

    if let Some(error) = stream_error {
        return Err(error);
    }
    let session_id = finish_scheduled_run(
        session.id,
        run_token.is_cancelled(),
        agent.usage_limit_interrupted_reply(),
        &conversation,
    )?;
    if agent.workflow_retry_result().await? == crate::agents::retry::RetryResult::MaxAttemptsReached
    {
        return Err(anyhow!(
            "workflow retry limit reached without passing its success checks; \
             the schedule's last-run cursor was not advanced"
        ));
    }
    Ok(session_id)
}

/// Why a scheduled run stopped (issue #148B).
///
/// Two of these three used to be indistinguishable from success at the
/// `execute_job` boundary, because neither ends the reply stream with an `Err`:
///
/// * **Cancelled.** `Agent::reply`'s loop `break`s on a cancelled token, so the
///   stream simply ends. `execute_job` returned `Ok`, both completion paths
///   cleared `last_error` and advanced `last_run` — and for `daily-meditation`
///   `last_run` *is* the Chat Recall discovery cursor, so pressing Stop silently
///   skipped an unprocessed window of the user's chats.
/// * **Refused.** Gate B returns its refusal as a normal one-message stream (an
///   `Err` there would surface as a 500 from `/reply`). The scheduled run drained
///   it without looking at it and reported success.
/// * **Approval expired.** A tool the turn wanted needed a person to approve it,
///   and a `SessionType::Scheduled` session has no interface anybody is looking
///   at. The prompt parked for its whole TTL (an hour by default) and then
///   expired; the turn carried on and ended normally, so the stream reported no
///   error and the run was recorded as a success — clearing `last_error` and
///   advancing `last_run`. That cursor is `daily-meditation`'s Chat Recall
///   discovery position, so a run in which the one thing it wanted to do was
///   refused silently consumed a day of the user's chats.
/// * **Usage limit.** The usage limit gate ends a turn on a durable stop
///   notice and a normal end of stream, with no `TurnAborted`. A run that
///   crossed the default per-chat limit, its own or the monthly one part-way
///   through was recorded as a success and advanced `last_run`, the same
///   skipped window as the two above. The agent says whether its gate cut
///   the reply short (`Agent::usage_limit_interrupted_reply`), because the
///   transcript cannot: a run that FINISHED at or near a limit stores the same
///   stop notice at its end, for the next request it leaves no room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScheduledRunEnd {
    Completed,
    Cancelled,
    Refused,
    ApprovalExpired,
    UsageLimit,
}

/// Classify a finished run from the signals available at the boundary: the
/// cancel token, the transcript, and whether the usage limit gate cut the
/// reply short (`limit_interrupted`).
///
/// The refusal arm keys on [`crate::privacy::refusal::TURN_REFUSAL_MARKER`],
/// which exists for exactly this: a substring two independent readers agree on.
///
/// ⚠ **The shape of the transcript is as load-bearing as the marker**, and this
/// is the second time that has been learned here. Only *assistant* text counts,
/// because a workflow prompt quoting the marker would otherwise fail every run
/// of that schedule. But scanning the whole transcript for assistant text is the
/// same mistake wearing the other hat, and it bites the job this feature exists
/// to protect: `daily-meditation` reads the user's chats, and any run that
/// *summarises a chat in which a turn was once refused* would be classified
/// `Refused`, never advance `last_run`, and re-scan the same window forever.
///
/// So the test is structural, not textual. Gate B refuses a turn by returning
/// the refusal as the *whole* reply — one assistant message and nothing else —
/// which no run that did work can look like, because a run that did work talks
/// about what it did. Exactly one assistant message, and it carries the marker.
fn classify_scheduled_run(
    cancelled: bool,
    limit_interrupted: bool,
    conversation: &Conversation,
) -> ScheduledRunEnd {
    if cancelled {
        return ScheduledRunEnd::Cancelled;
    }
    let assistant: Vec<&Message> = conversation
        .iter()
        .filter(|message| message.role == rmcp::model::Role::Assistant)
        .collect();
    let refused = match assistant.as_slice() {
        [only] => only
            .as_concat_text()
            .contains(crate::privacy::refusal::TURN_REFUSAL_MARKER),
        _ => false,
    };
    if refused {
        return ScheduledRunEnd::Refused;
    }
    if an_approval_expired(conversation) {
        return ScheduledRunEnd::ApprovalExpired;
    }
    // ⚠ **The agent's word, not the transcript's.** The gate's stop notice
    // and the notice a turn that FINISHED at or near a limit stores at its end
    // (for the request it leaves no room for) are the same host notice, so a
    // transcript cannot tell a run cut short from a run that did its work. Only
    // the gate marks the reply interrupted (`ReplyLimitState::mark_interrupted`).
    // Text cannot forge it either: neither the model, a workflow author nor a
    // chat the run reads can set it.
    if limit_interrupted {
        return ScheduledRunEnd::UsageLimit;
    }
    ScheduledRunEnd::Completed
}

/// A run the usage limit gate ended part-way: the error [`finish_scheduled_run`]
/// returns for [`ScheduledRunEnd::UsageLimit`]. A type so the completion can
/// give the firing back, as it does for a run refused at the monthly limit
/// before it started ([`RunCompletion::for_a_counted_run`]): a limit is the
/// person's pause, and a capped `/loop` must not run out on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledRunLimited;

impl std::fmt::Display for ScheduledRunLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "a usage limit stopped this run before it finished, so the schedule's last-run \
             cursor was not advanced. To let it finish, raise or lift the limit in \
             Settings > Usage and cost.",
        )
    }
}

impl std::error::Error for ScheduledRunLimited {}

/// Did a tool in this run stop because its permission prompt expired unanswered?
///
/// ⚠ **A TOOL RESPONSE, not text.** The refusal arm above had to reason
/// carefully about a workflow prompt that quotes its marker; this one cannot
/// have that problem, because a tool response is written by the tool machinery
/// and neither the model nor the workflow author can author one. That is the
/// whole reason the structural half is checked rather than the assistant's
/// `user_only` "the prompt expired" notification, whose wording lives inline in
/// `tool_execution.rs` and would drift silently.
///
/// The needle is the same `EXPIRED_RESPONSE` constant the expiry arm writes, so
/// the two halves cannot disagree about what an expiry looks like. A scheduled
/// run is unattended, so its prompt is now refused at once with
/// `UNATTENDED_APPROVAL_RESPONSE` rather than left to expire (#543); the model
/// carries on, but the tool still did not run, so that counts the same.
fn an_approval_expired(conversation: &Conversation) -> bool {
    conversation.iter().any(|message| {
        message.content.iter().any(|content| {
            let crate::conversation::message::MessageContent::ToolResponse(response) = content
            else {
                return false;
            };
            let Ok(result) = &response.tool_result else {
                return false;
            };
            result.content.iter().any(|item| {
                item.as_text().is_some_and(|text| {
                    text.text.contains(crate::agents::agent::EXPIRED_RESPONSE)
                        || text
                            .text
                            .contains(crate::agents::agent::UNATTENDED_APPROVAL_RESPONSE)
                })
            })
        })
    })
}

/// The one place a scheduled run is allowed to call itself a success.
///
/// §14.4: a refusal reaching this string may name the tier and nothing else —
/// no session title, no working directory — so the refused arm restates the
/// policy rather than echoing the transcript.
fn finish_scheduled_run(
    session_id: String,
    cancelled: bool,
    limit_interrupted: bool,
    conversation: &Conversation,
) -> Result<String> {
    match classify_scheduled_run(cancelled, limit_interrupted, conversation) {
        ScheduledRunEnd::Completed => Ok(session_id),
        ScheduledRunEnd::Cancelled => Err(anyhow!(
            "the run was stopped, so it {RUN_CANCELLED_MARKER} rather than finishing; \
             the schedule's last-run cursor was not advanced"
        )),
        ScheduledRunEnd::Refused => Err(anyhow!(
            "the privacy barrier refused this run's turn, so no work was done and the \
             schedule's last-run cursor was not advanced. This chat is private and the \
             model it is bound to is public; switch it to a private model."
        )),
        ScheduledRunEnd::ApprovalExpired => Err(anyhow!(
            "this run asked for a tool permission nobody could answer — a scheduled run \
             has no interface to show the card on — so the tool did not run, and the \
             schedule's last-run cursor was not advanced. Run this schedule from a chat, \
             or give the workflow a permission mode that does not need approval."
        )),
        ScheduledRunEnd::UsageLimit => Err(ScheduledRunLimited.into()),
    }
}

/// Fold one stream item into the run's transcript, or fail the run.
///
/// ⚠ **`TurnAborted` fails the run.** The agent ends a turn that did not do
/// its work (the model call failed, the loop guard stopped it, the store
/// failed) with a "Ran into this error" message and then this event, and the
/// stream ends normally. Read as a completed run, that cleared `last_error`
/// and advanced `last_run`, which for `daily-meditation` is the Chat Recall
/// cursor: each night the model could not answer, a day of the person's chats
/// was skipped and the schedule reported success. Found re-running the Daily
/// Meditation of diagnostics 20261006_2 once its skill check passed, against a
/// local model that was not running.
#[derive(Debug, thiserror::Error)]
#[error("the run stopped before it did its work ({code}), and the schedule's last-run cursor was not advanced: {message}")]
struct ScheduledTurnFailure {
    code: &'static str,
    kind: String,
    message: String,
}

fn apply_scheduled_stream_item(
    conversation: &mut Conversation,
    item: Result<AgentEvent>,
) -> Result<()> {
    match item? {
        AgentEvent::Message(message) => conversation.push(message),
        AgentEvent::HistoryReplaced(updated) => *conversation = updated,
        AgentEvent::TurnAborted { code, message } => {
            let kind = match &code {
                crate::agents::turn_abort::TurnAbortCode::ProviderFailure { kind } => {
                    kind.wire_code()
                }
                _ => code.wire_code(),
            };
            return Err(ScheduledTurnFailure {
                code: code.wire_code(),
                kind: kind.to_string(),
                message,
            }
            .into());
        }
        _ => {}
    }
    Ok(())
}

#[async_trait]
impl SchedulerTrait for Scheduler {
    async fn add_scheduled_job(
        &self,
        job: ScheduledJob,
        make_copy: bool,
    ) -> Result<(), SchedulerError> {
        self.add_scheduled_job(job, make_copy).await
    }

    async fn schedule_workflow(
        &self,
        workflow_path: PathBuf,
        cron_schedule: Option<String>,
    ) -> Result<(), SchedulerError> {
        self.schedule_workflow(workflow_path, cron_schedule).await
    }

    async fn list_scheduled_jobs(&self) -> Vec<ScheduledJob> {
        self.list_scheduled_jobs().await
    }

    async fn remove_scheduled_job(
        &self,
        id: &str,
        remove_owned_workflow: bool,
    ) -> Result<(), SchedulerError> {
        self.remove_scheduled_job(id, remove_owned_workflow).await
    }

    async fn pause_schedule(&self, id: &str) -> Result<(), SchedulerError> {
        self.pause_schedule(id).await
    }

    async fn unpause_schedule(&self, id: &str) -> Result<(), SchedulerError> {
        self.unpause_schedule(id).await
    }

    async fn run_now(&self, id: &str) -> Result<String, SchedulerError> {
        self.run_now(id).await
    }

    async fn sessions(
        &self,
        sched_id: &str,
        limit: usize,
    ) -> Result<Vec<(String, Session)>, SchedulerError> {
        self.sessions(sched_id, limit).await
    }

    async fn update_schedule(
        &self,
        sched_id: &str,
        new_cron: String,
    ) -> Result<(), SchedulerError> {
        self.update_schedule(sched_id, new_cron).await
    }

    async fn kill_running_job(&self, sched_id: &str) -> Result<(), SchedulerError> {
        self.kill_running_job(sched_id).await
    }

    async fn kill_running_job_in_session(
        &self,
        sched_id: &str,
        expected_session_id: Option<&str>,
    ) -> Result<(), SchedulerError> {
        self.kill_running_job_in_session(sched_id, expected_session_id)
            .await
    }

    async fn get_running_job_info(
        &self,
        sched_id: &str,
    ) -> Result<Option<(String, DateTime<Utc>)>, SchedulerError> {
        self.get_running_job_info(sched_id).await
    }

    async fn schedule_workflow_armed(
        &self,
        workflow_path: PathBuf,
        cron_schedule: Option<String>,
        armed_with_private_reach: Option<bool>,
    ) -> Result<(), SchedulerError> {
        self.schedule_workflow_armed(workflow_path, cron_schedule, armed_with_private_reach)
            .await
    }

    async fn unpause_schedule_armed(
        &self,
        id: &str,
        armed_with_private_reach: Option<bool>,
    ) -> Result<(), SchedulerError> {
        self.unpause_schedule_armed(id, armed_with_private_reach)
            .await
    }

    async fn run_now_armed(
        &self,
        id: &str,
        armed_with_private_reach: Option<bool>,
    ) -> Result<String, SchedulerError> {
        self.run_now_armed(id, armed_with_private_reach).await
    }

    async fn update_schedule_armed(
        &self,
        sched_id: &str,
        new_cron: String,
        armed_with_private_reach: Option<bool>,
    ) -> Result<(), SchedulerError> {
        self.update_schedule_armed(sched_id, new_cron, armed_with_private_reach)
            .await
    }

    async fn accept_public_model(&self, id: &str) -> Result<(), SchedulerError> {
        self.accept_public_model(id).await
    }

    async fn record_refusal(&self, id: &str, refusal: &'static str) -> Result<(), SchedulerError> {
        self.record_refusal(id, refusal).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use tokio::time::{sleep, Duration};

    /// The schedule and the workflow copies land where the diagnostics bundle
    /// reads them. The bundle's own tests hand it a directory of their own
    /// (`session::diagnostics::tests::sources_in`), so nothing else pins this
    /// pairing: without it, `DiagnosticsSources::resolve()` could look in
    /// another data dir and every bundle would silently ship no
    /// `schedule.json` and no `scheduled_workflows/`.
    ///
    /// Three writers: the CLI and `recurring` write through
    /// `get_default_scheduler_storage_path`, the daemon's scheduler through
    /// `SessionManager::shared_store_root()` (`AgentManager::instance`), and
    /// every job's workflow copy through `get_default_scheduled_workflows_dir`.
    /// The pin holds `BIOROUTER_PATH_ROOT` at the sandbox root, where the
    /// store root was frozen before `main`. Paths only; the two helpers
    /// create their directories, inside the sandbox.
    #[test]
    fn the_schedule_lands_where_the_diagnostics_bundle_reads() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let sources = crate::session::DiagnosticsSources::resolve();
        let storage = get_default_scheduler_storage_path().unwrap();
        assert_eq!(
            sources.schedule_json(),
            storage,
            "the scheduler writes {} but the diagnostics bundle reads {}",
            storage.display(),
            sources.schedule_json().display()
        );
        assert_eq!(
            sources.schedule_json().parent(),
            Some(crate::session::session_manager::SessionManager::shared_store_root()),
            "the daemon's scheduler writes schedule.json under {} but the diagnostics \
             bundle reads {}",
            crate::session::session_manager::SessionManager::shared_store_root().display(),
            sources.schedule_json().display()
        );
        let workflows = get_default_scheduled_workflows_dir().unwrap();
        assert_eq!(
            sources.scheduled_workflows_dir(),
            workflows,
            "scheduled workflows are copied into {} but the diagnostics bundle lists {}",
            workflows.display(),
            sources.scheduled_workflows_dir().display()
        );
    }

    fn create_test_workflow(dir: &Path, name: &str) -> PathBuf {
        let workflow_path = dir.join(format!("{}.yaml", name));
        fs::write(&workflow_path, "prompt: test\n").unwrap();
        workflow_path
    }

    /// A job with a cron that will not fire during a test, so the only runs are
    /// the explicit ones.
    fn dormant_job(id: &str, source: &Path) -> ScheduledJob {
        ScheduledJob {
            id: id.to_string(),
            source: source.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        }
    }

    /// A model on loopback that finishes every turn, and the settings that point a run at it.
    async fn a_model_that_finishes() -> (wiremock::MockServer, HashMap<String, String>) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let provider = MockServer::start().await;
        let text = serde_json::json!({
            "id": "scheduled-retry-fixture",
            "object": "chat.completion.chunk",
            "model": "gpt-4o-mini",
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": "Synthetic completed attempt."}, "finish_reason": null}]
        });
        let end = serde_json::json!({
            "id": "scheduled-retry-fixture",
            "object": "chat.completion.chunk",
            "model": "gpt-4o-mini",
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}
        });
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(format!("data: {text}\n\ndata: {end}\n\ndata: [DONE]\n\n")),
            )
            .mount(&provider)
            .await;
        let overrides = HashMap::from([
            ("BIOROUTER_PROVIDER".to_string(), "openai".to_string()),
            ("BIOROUTER_MODEL".to_string(), "gpt-4o-mini".to_string()),
            (
                "OPENAI_API_KEY".to_string(),
                "synthetic-fixture-key".to_string(),
            ),
            ("OPENAI_HOST".to_string(), provider.uri()),
            (
                "OPENAI_BASE_PATH".to_string(),
                "v1/chat/completions".to_string(),
            ),
        ]);
        (provider, overrides)
    }

    /// Delete the chats a job's runs left in the shared store.
    async fn delete_the_runs_of(job_id: &str) {
        let sessions = SessionManager::instance();
        for session in sessions
            .list_sessions_by_types_including_empty(&[SessionType::Scheduled])
            .await
            .unwrap()
            .into_iter()
            .filter(|session| session.name == format!("Scheduled job: {job_id}"))
        {
            sessions.delete_session(&session.id).await.unwrap();
        }
    }

    async fn wave3_retry_fixture(recovers: bool) -> (Result<String>, usize, String) {
        use crate::agents::types::{RetryConfig, SuccessCheck};

        let (provider, overrides) = a_model_that_finishes().await;
        let dir = tempdir().unwrap();
        let recovery_log = dir.path().join("recovery.log");
        let required_file = if recovers {
            recovery_log.clone()
        } else {
            dir.path().join("still-missing")
        };
        let workflow = Workflow::builder()
            .title("Scheduled retry fixture")
            .description("Synthetic retry accounting")
            .prompt("Finish the synthetic task.")
            .extensions(Vec::new())
            .retry(RetryConfig {
                max_retries: 1,
                checks: vec![SuccessCheck::FileExists {
                    path: required_file.to_string_lossy().into_owned(),
                }],
                on_failure: Some(format!(
                    "echo recovery>>\"{}\"",
                    recovery_log.to_string_lossy()
                )),
                timeout_seconds: Some(10),
                on_failure_timeout_seconds: Some(10),
            })
            .build()
            .unwrap();
        let workflow_path = dir.path().join("retry.yaml");
        fs::write(&workflow_path, workflow.to_yaml().unwrap()).unwrap();
        let job_id = format!("retry-fixture-{}", uuid::Uuid::new_v4().simple());
        let result = tokio::time::timeout(
            Duration::from_secs(60),
            crate::config::with_config_overrides(
                overrides,
                Box::pin(execute_job(
                    dormant_job(&job_id, &workflow_path),
                    None,
                    Arc::new(Mutex::new(JobsMap::new())),
                    job_id.clone(),
                    CancellationToken::new(),
                )),
            ),
        )
        .await
        .expect("the loopback scheduled run must settle");
        let calls = provider.received_requests().await.unwrap().len();
        let recovery = fs::read_to_string(&recovery_log).unwrap_or_default();
        delete_the_runs_of(&job_id).await;
        (result, calls, recovery)
    }

    /// A run that did not finish is logged without the text of its error, whichever way it ended. An
    /// error the scheduler words itself is logged as it is.
    #[tokio::test]
    async fn a_run_that_did_not_finish_is_logged_without_its_own_error() {
        let failed = SchedulerError::AnyhowError(anyhow!("Job 'nightly' failed: zebraword"));
        assert!(failed.to_string().contains("zebraword"));
        assert_eq!(
            failed.run_failure_for_log(),
            "if it ran, its last error says why"
        );

        let panic = tokio::spawn(async { panic!("not a boundary in `zebraword`") })
            .await
            .unwrap_err();
        let panicked = SchedulerError::SchedulerInternalError(format!("panicked: {panic}"));
        assert!(panicked.to_string().contains("zebraword"));
        assert_eq!(panicked.run_failure_for_log(), "the run ended unexpectedly");

        let missing = SchedulerError::JobNotFound("nightly".to_string());
        assert_eq!(missing.run_failure_for_log(), missing.to_string());
    }

    /// A run whose `on_failure` command failed keeps the command and what it printed on the job,
    /// where the person reads why it failed. The log, which every chat shares, gets neither, on the
    /// line the turn writes or on the one the tick does.
    #[tokio::test(flavor = "current_thread")]
    async fn a_failed_tick_is_recorded_whole_and_logged_without_what_a_command_printed() {
        let (_provider, overrides) = a_model_that_finishes().await;
        let dir = tempdir().unwrap();
        let workflow_path = dir.path().join("retry.yaml");
        fs::write(
            &workflow_path,
            format!(
                "version: 1.0.0\ntitle: Retry\ndescription: probe\nprompt: test\nextensions: []\n\
                 retry:\n  max_retries: 1\n  checks:\n  - {{type: file_exists, path: '{}'}}\n  \
                 on_failure: echo zebraword 1>&2 && exit 7\n",
                dir.path().join("never-written").display()
            ),
        )
        .unwrap();
        let storage_path = dir.path().join("schedule.json");
        let sessions = Arc::new(SessionManager::new(dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path.clone(), sessions)
            .await
            .unwrap();
        let job_id = format!("retry-log-{}", uuid::Uuid::new_v4().simple());
        scheduler
            .add_scheduled_job(dormant_job(&job_id, &workflow_path), false)
            .await
            .unwrap();

        let captured = crate::test_tracing::Captured::default();
        {
            let _capturing = tracing::subscriber::set_default(captured.subscriber());
            crate::config::with_config_overrides(
                overrides,
                Box::pin(run_cron_tick(
                    job_id.clone(),
                    Arc::downgrade(&scheduler),
                    scheduler.jobs.clone(),
                    scheduler.running_tasks.clone(),
                    storage_path,
                    scheduler.tokio_scheduler.clone(),
                )),
            )
            .await;
        }
        delete_the_runs_of(&job_id).await;

        let recorded = scheduler
            .list_scheduled_jobs()
            .await
            .into_iter()
            .find(|job| job.id == job_id)
            .and_then(|job| job.last_error)
            .expect("the failed run is recorded on the job");
        assert!(recorded.contains("zebraword"), "{recorded}");
        let log = captured.text();
        let failed = format!("Job '{job_id}' failed");
        for line in ["Retry logic failed", failed.as_str()] {
            assert!(log.contains(line), "no line about {line:?} in:\n{log}");
        }
        let quoting: Vec<&str> = log.lines().filter(|l| l.contains("zebraword")).collect();
        assert!(quoting.is_empty(), "{quoting:#?}");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn wave3_scheduled_retry_runs_checks_and_failure_recovery() {
        let (result, calls, recovery) = wave3_retry_fixture(true).await;
        assert!(result.is_ok(), "the second attempt should pass: {result:?}");
        assert_eq!(
            calls, 2,
            "the failed first check must cause another actual model request"
        );
        assert_eq!(recovery.lines().collect::<Vec<_>>(), ["recovery"]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn wave3_scheduled_retry_exhaustion_is_not_success() {
        let (result, calls, recovery) = wave3_retry_fixture(false).await;
        assert_eq!(
            calls, 2,
            "the configured retry must be attempted before exhaustion"
        );
        assert_eq!(recovery.lines().collect::<Vec<_>>(), ["recovery"]);
        let error =
            result.expect_err("unmet workflow checks cannot advance the successful-run cursor");
        assert!(error.to_string().contains("retry"), "{error:#}");
    }

    /// The pure half of the arbitrary-write refusal.
    ///
    /// Every string below reaches `format!("{id}.{ext}")` and then
    /// `Path::join`, where an absolute argument silently replaces the base and
    /// `..` is resolved by the kernel at `fs::copy`.
    #[test]
    fn a_schedule_id_that_is_not_a_plain_slug_is_refused() {
        for good in [
            "daily-meditation",
            "scheduled_job",
            "loop-1a2b3c4d",
            "a",
            "A1",
        ] {
            assert!(
                validate_schedule_id(good).is_ok(),
                "{good} is a plain slug and must stay creatable"
            );
        }
        for bad in [
            "",
            "/tmp/pwned",
            "../../pwned",
            "..",
            ".",
            "a/b",
            "a\\b",
            "with space",
            "dot.ted",
            "c:stream",
            "nul\0byte",
            "\u{2044}slash",
        ] {
            assert!(
                matches!(
                    validate_schedule_id(bad),
                    Err(SchedulerError::InvalidJobId(_))
                ),
                "{bad:?} must be refused: it names a file"
            );
        }
        assert!(validate_schedule_id(&"a".repeat(MAX_SCHEDULE_ID_LEN)).is_ok());
        assert!(validate_schedule_id(&"a".repeat(MAX_SCHEDULE_ID_LEN + 1)).is_err());
    }

    /// The whole defect, driven through the real entry point: an absolute id
    /// escapes `scheduled_workflows` entirely, and the copy used to happen
    /// before *any* validation — so the file landed even on the requests that
    /// were then refused.
    ///
    /// Asserting the refusal alone would not catch it. The write is the finding;
    /// the error code is only how it is reported.
    #[tokio::test]
    async fn an_absolute_schedule_id_is_refused_and_writes_nothing() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow_path = create_test_workflow(temp_dir.path(), "real-workflow");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path.clone(), session_manager)
            .await
            .unwrap();

        // `Path::join` discards `scheduled_workflows` for an absolute argument,
        // so this id chooses its own directory. Pointed at the test's own temp
        // dir rather than /tmp so a regression cannot litter the machine.
        let outside = temp_dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let escaped = outside.join("pwned");
        let mut job = dormant_job(escaped.to_str().unwrap(), &workflow_path);
        job.cron = "0 0 3 * * *".to_string();

        let result = scheduler.add_scheduled_job(job, true).await;

        // ⚠ The WRITE is asserted first, and deliberately. The finding is the
        // file, not the status code: the old order copied before it parsed the
        // cron and before the duplicate guard, so the file landed even on the
        // requests that were then refused. A test that checks the error first
        // reports "wrong error" for a run that also wrote outside the managed
        // directory.
        assert!(
            !escaped.with_extension("yaml").exists(),
            "the id escaped the managed directory and wrote {}",
            escaped.with_extension("yaml").display()
        );
        assert!(
            fs::read_dir(&outside).unwrap().next().is_none(),
            "a refused add must leave nothing behind"
        );
        assert!(
            matches!(result, Err(SchedulerError::InvalidJobId(_))),
            "an absolute id must be refused, got {result:?}"
        );
        assert!(
            !storage_path.exists() || ids_on_disk(&storage_path).is_empty(),
            "a refused add must not persist a row either"
        );
    }

    /// The second half of the ordering fix. `fs::copy` TRUNCATES its
    /// destination, so an `add` that merely reused an existing id had already
    /// replaced that job's workflow file by the time it answered 409 — a
    /// rejected request silently rewriting what a live schedule runs.
    ///
    /// Two `Scheduler`s over one file, the shipped topology of issue #140: the
    /// second one's in-memory map has never heard of the first one's job, so the
    /// cheap check at the top of `add_scheduled_job` passes and the only guard
    /// left is the one inside `persist_change` — which the copy used to run
    /// ahead of.
    #[tokio::test]
    async fn a_duplicate_id_does_not_overwrite_the_workflow_the_id_already_owns() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let daemon = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let cli = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();

        // Unique per run: `make_copy` writes into the real managed directory,
        // which is shared with whatever else is on this machine.
        let id = format!("dup-guard-{}", uuid::Uuid::new_v4().simple());
        let mine = create_test_workflow(temp_dir.path(), "mine");
        let mut first = dormant_job(&id, &mine);
        first.cron = "0 0 3 * * *".to_string();
        cli.add_scheduled_job(first, true).await.unwrap();

        let copied = get_default_scheduled_workflows_dir()
            .unwrap()
            .join(format!("{id}.yaml"));
        let before = fs::read_to_string(&copied).expect("the first add copied its workflow");

        let theirs = temp_dir.path().join("theirs.yaml");
        fs::write(&theirs, "prompt: replaced\n").unwrap();
        let mut second = dormant_job(&id, &theirs);
        second.cron = "0 0 3 * * *".to_string();
        let result = daemon.add_scheduled_job(second, true).await;

        let after = fs::read_to_string(&copied).unwrap();
        let _ = fs::remove_file(&copied);
        assert!(
            matches!(result, Err(SchedulerError::JobIdExists(_))),
            "the duplicate id must be refused, got {result:?}"
        );
        assert_eq!(
            after, before,
            "a refused duplicate must not have rewritten the existing job's workflow"
        );
    }

    /// The reported defect, driven at the scheduler. The "Add schedule" button
    /// on a workflow row schedules the user's file **in place**, and
    /// `DELETE /schedule/delete/{id}` asked for the workflow to be removed —
    /// so deleting the schedule deleted the workflow, and its row vanished from
    /// the workflows page too.
    ///
    /// ⚠ The assertion is the FILE, not the flag. An implementation that records
    /// ownership faithfully and then ignores it at the delete passes every
    /// assertion about `owns_source` and still destroys the user's workflow.
    #[tokio::test]
    async fn deleting_a_schedule_made_from_a_workflow_row_leaves_the_workflow_on_disk() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = create_test_workflow(temp_dir.path(), "probe-del-test");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();

        // `make_copy: false` — exactly what `schedule_workflow` passes, so
        // `source` IS the user's file.
        scheduler
            .add_scheduled_job(dormant_job("probe-del-test", &workflow), false)
            .await
            .unwrap();
        assert_eq!(
            scheduler.list_scheduled_jobs().await[0].owns_source,
            Some(false),
            "a workflow scheduled in place is not the scheduler's to delete"
        );

        // `true` is what the delete route asks for, and asking is all it may do.
        scheduler
            .remove_scheduled_job("probe-del-test", true)
            .await
            .unwrap();

        assert!(
            workflow.exists(),
            "deleting the schedule deleted the workflow it was created from: {}",
            workflow.display()
        );
        assert_eq!(
            fs::read_to_string(&workflow).unwrap(),
            "prompt: test\n",
            "the workflow survived as a file but not as its contents"
        );
        assert!(
            ids_on_disk(&storage_path).is_empty(),
            "the schedule must go"
        );
    }

    /// The other half, and what stops the fix degenerating into "never delete
    /// anything": a schedule created through `POST /schedule/create` copies the
    /// workflow into the scheduler's own store, and *that* copy is the
    /// scheduler's to remove.
    ///
    /// Both files are asserted. Deleting neither is a leak; deleting both is the
    /// bug above wearing this test's clothes.
    #[tokio::test]
    async fn deleting_a_schedule_that_copied_its_workflow_removes_the_copy_and_only_the_copy() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let original = create_test_workflow(temp_dir.path(), "original");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();

        // Unique per run: `make_copy` writes into the real managed directory,
        // which is shared with whatever else is on this machine.
        let id = format!("owned-copy-{}", uuid::Uuid::new_v4().simple());
        scheduler
            .add_scheduled_job(dormant_job(&id, &original), true)
            .await
            .unwrap();

        let copy = get_default_scheduled_workflows_dir()
            .unwrap()
            .join(format!("{id}.yaml"));
        assert!(copy.exists(), "make_copy did not copy");
        assert_eq!(
            scheduler.list_scheduled_jobs().await[0].owns_source,
            Some(true),
            "the scheduler wrote this file, so it must record that it owns it"
        );

        scheduler.remove_scheduled_job(&id, true).await.unwrap();

        let copy_survived = copy.exists();
        let _ = fs::remove_file(&copy);
        assert!(
            !copy_survived,
            "the scheduler's own copy was left behind at {}",
            copy.display()
        );
        assert!(
            original.exists(),
            "the workflow the copy was made FROM must never be touched"
        );
    }

    /// A row persisted before `owns_source` existed carries no answer, and the
    /// two creation paths that produced such rows are indistinguishable from the
    /// row alone. Where the file lives is the only signal left, and it is a
    /// sound one: `make_copy` is the only writer of that directory.
    ///
    /// Also pins the floor. An explicit `Some(true)` on a path OUTSIDE the store
    /// must still answer `false` — nothing this function says may ever delete a
    /// file the scheduler could not have written.
    #[test]
    fn ownership_of_an_unrecorded_job_is_decided_by_where_its_source_lives() {
        let store = get_default_scheduled_workflows_dir().unwrap();
        let inside = store.join("legacy-copy.yaml");
        let outside = Path::new("/Users/someone/.config/biorouter/workflows/mine.yaml");

        let job = |source: &Path, owns: Option<bool>| ScheduledJob {
            owns_source: owns,
            armed_with_private_reach: None,
            accepted_public_model: None,
            ..dormant_job("probe", source)
        };

        assert!(
            scheduler_owns_source(&job(&inside, None)),
            "a legacy row inside the scheduler's own store is a copy it made"
        );
        assert!(
            !scheduler_owns_source(&job(outside, None)),
            "a legacy row pointing outside the store is the user's own workflow"
        );
        assert!(
            !scheduler_owns_source(&job(&inside, Some(false))),
            "a recorded `false` must survive being inside the store"
        );
        assert!(
            !scheduler_owns_source(&job(outside, Some(true))),
            "no record may authorise deleting a file outside the scheduler's store"
        );
    }

    /// The `#[serde(default)]` that makes the paragraph above true: a schedule
    /// file written by an older build has no `owns_source` key at all, and must
    /// load as *unrecorded* rather than failing the whole document — which would
    /// take every other job on the machine with it.
    #[test]
    fn a_row_written_before_the_ownership_record_loads_as_unrecorded() {
        let legacy = r#"[{
            "id": "daily-meditation",
            "source": "/Users/wgu/.local/share/biorouter/scheduled_workflows/daily-meditation.yaml",
            "cron": "0 0 3 * * *",
            "last_run": null,
            "currently_running": false,
            "paused": true,
            "current_session_id": null,
            "process_start_time": null,
            "run_count": 3,
            "max_runs": null,
            "creator_session_id": null,
            "last_error": null
        }]"#;
        let jobs: Vec<ScheduledJob> = serde_json::from_str(legacy).unwrap();
        assert_eq!(jobs[0].owns_source, None);
    }

    /// The delete path may not grow a second route to `fs::remove_file`.
    ///
    /// Structural because the failure it guards is an *omission*: the route
    /// asks for the workflow to be removed and always has, so a rewrite that
    /// drops the ownership question restores the original bug while every
    /// caller still reads correctly.
    #[test]
    fn the_delete_path_asks_who_owns_the_source_before_unlinking_it() {
        let src = include_str!("scheduler.rs");
        let (production, _) = src
            .split_once("\n#[cfg(test)]")
            .expect("scheduler.rs has no test module");
        let (_, after) = production
            .split_once("pub async fn remove_scheduled_job(")
            .expect("remove_scheduled_job is gone");
        let (body, _) = after
            .split_once("\n    pub async fn ")
            .expect("could not find the end of remove_scheduled_job");
        assert!(
            body.contains("scheduler_owns_source(&job)"),
            "remove_scheduled_job unlinks a file without asking whether the scheduler wrote it"
        );
        assert_eq!(
            production.matches("fs::remove_file(").count(),
            1,
            "a second unlink appeared in the scheduler; it needs the same ownership question"
        );
    }

    fn ids_on_disk(storage_path: &Path) -> Vec<String> {
        jobs_on_disk(storage_path)
            .into_iter()
            .map(|job| job.id)
            .collect()
    }

    fn jobs_on_disk(storage_path: &Path) -> Vec<ScheduledJob> {
        serde_json::from_str(&fs::read_to_string(storage_path).unwrap()).unwrap()
    }

    /// Issue #140, the measured defect: `biorouter schedule add` created a job,
    /// the desktop app never saw it, and pressing Pause on an *unrelated*
    /// schedule deleted it.
    ///
    /// Two `Scheduler`s over one file is exactly the shipped topology — the CLI
    /// builds its own for every subcommand while the daemon holds one open — and
    /// the daemon's map is loaded once, at construction. Fails against the old
    /// `persist_jobs`, which serialised that stale whole map over the file:
    /// `cli-added` is gone from disk the moment the daemon pauses `shared`.
    #[tokio::test]
    async fn one_schedulers_write_does_not_delete_the_others_job() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let shared_wf = create_test_workflow(temp_dir.path(), "shared");
        let cli_wf = create_test_workflow(temp_dir.path(), "cli_added");

        // The daemon, holding one job.
        let daemon = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        daemon
            .add_scheduled_job(dormant_job("shared", &shared_wf), false)
            .await
            .unwrap();

        // The CLI: a second Scheduler over the same file, which adds a job the
        // daemon's map will never hear about.
        let cli = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        cli.add_scheduled_job(dormant_job("cli-added", &cli_wf), false)
            .await
            .unwrap();
        assert!(
            ids_on_disk(&storage_path).contains(&"cli-added".to_string()),
            "precondition: the CLI's job reached disk"
        );

        // The GUI's Pause button, on the UNRELATED job.
        daemon.pause_schedule("shared").await.unwrap();

        let on_disk = jobs_on_disk(&storage_path);
        let ids: Vec<&str> = on_disk.iter().map(|job| job.id.as_str()).collect();
        assert!(
            ids.contains(&"cli-added"),
            "pausing an unrelated job deleted the other writer's schedule: {ids:?}"
        );
        assert!(
            on_disk
                .iter()
                .find(|job| job.id == "shared")
                .expect("the paused job is still on disk")
                .paused,
            "the pause itself must still be published"
        );
    }

    /// The mirror of the test above, and the reason the fix publishes FIELDS
    /// through [`edit_job`] rather than upserting whole jobs from memory.
    ///
    /// Fails against the obvious wrong fix — "read the file, then write every
    /// job I hold back over it" — which passes the test above while quietly
    /// resurrecting a job the other writer deleted.
    #[tokio::test]
    async fn a_write_does_not_resurrect_a_job_another_writer_removed() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let keep_wf = create_test_workflow(temp_dir.path(), "keep");
        let doomed_wf = create_test_workflow(temp_dir.path(), "doomed");

        let daemon = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        daemon
            .add_scheduled_job(dormant_job("keep", &keep_wf), false)
            .await
            .unwrap();
        daemon
            .add_scheduled_job(dormant_job("doomed", &doomed_wf), false)
            .await
            .unwrap();

        // A second writer that loaded both, and removes one.
        let cli = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        cli.remove_scheduled_job("doomed", false).await.unwrap();
        assert_eq!(ids_on_disk(&storage_path), vec!["keep".to_string()]);

        // The daemon still holds `doomed` in memory. Neither touching an
        // unrelated job nor touching `doomed` itself may bring it back.
        daemon.pause_schedule("keep").await.unwrap();
        // ⚠ This used to be `.unwrap()`, i.e. it asserted that pausing a deleted
        // job SUCCEEDS silently. It does not any more, and the change is the
        // point of `a_job_deleted_from_the_file_stops_being_served_and_stops_firing`:
        // a no-op that reports success leaves the caller believing the job is
        // paused and this process still listing and firing it. The disk
        // assertion below — the thing this test was written for — is unchanged.
        let refused = daemon
            .pause_schedule("doomed")
            .await
            .expect_err("pausing a job the file no longer has is not a success");
        assert!(
            matches!(refused, SchedulerError::JobNotFound(_)),
            "{refused}"
        );

        assert_eq!(
            ids_on_disk(&storage_path),
            vec!["keep".to_string()],
            "a removed job must stay removed"
        );
    }

    #[tokio::test]
    async fn test_job_fires_and_records_its_outcome_on_schedule() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow_path = create_test_workflow(temp_dir.path(), "scheduled_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();

        let job = ScheduledJob {
            id: "scheduled_job".to_string(),
            source: workflow_path.to_string_lossy().to_string(),
            cron: "* * * * * *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        };

        scheduler.add_scheduled_job(job, true).await.unwrap();
        let mut observed = None;
        for _ in 0..40 {
            let job = scheduler.list_scheduled_jobs().await.remove(0);
            if job.run_count > 0 && !job.currently_running {
                observed = Some(job);
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }

        let job = observed.expect("cron should fire and finish within four seconds");
        assert_eq!(job.run_count, 1, "one cron firing should be claimed");
        assert!(
            job.last_run.is_some() || job.last_error.is_some(),
            "a completed firing must expose either success or failure"
        );
    }

    #[tokio::test]
    async fn test_paused_job_does_not_run() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow_path = create_test_workflow(temp_dir.path(), "paused_job");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();

        let job = ScheduledJob {
            id: "paused_job".to_string(),
            source: workflow_path.to_string_lossy().to_string(),
            cron: "* * * * * *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        };

        scheduler.add_scheduled_job(job, true).await.unwrap();
        scheduler.pause_schedule("paused_job").await.unwrap();
        sleep(Duration::from_millis(1500)).await;

        let jobs = scheduler.list_scheduled_jobs().await;
        assert!(jobs[0].last_run.is_none(), "Paused job should not run");
    }

    // BR-38: a job persisted mid-run (crash while running) must reload with its
    // running state cleared, or `claim_run_slot`'s overlap guard skips it forever.
    #[tokio::test]
    async fn test_stale_running_flag_reconciled_on_load() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow_path = create_test_workflow(temp_dir.path(), "stale_job");

        // Simulate a job that was mid-run at crash time. Use a cron that will not
        // fire during the test so the reset can only come from load-time reconcile.
        let stored = vec![ScheduledJob {
            id: "stale_job".to_string(),
            source: workflow_path.to_string_lossy().to_string(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: true,
            paused: false,
            current_session_id: Some("ghost-session".to_string()),
            process_start_time: Some(Utc::now()),
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        }];
        fs::write(&storage_path, serde_json::to_string(&stored).unwrap()).unwrap();

        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();

        let jobs = scheduler.list_scheduled_jobs().await;
        assert_eq!(jobs.len(), 1);
        assert!(
            !jobs[0].currently_running,
            "stale currently_running flag should be reset on load"
        );
        assert!(
            jobs[0].current_session_id.is_none(),
            "stale session id should be cleared on load"
        );
        assert!(
            jobs[0].process_start_time.is_none(),
            "stale process_start_time should be cleared on load"
        );
    }

    #[test]
    fn scheduled_workflow_state_is_applied_before_the_first_model_call() {
        let source = include_str!("scheduler.rs");
        let execute = source
            .split("async fn execute_job(")
            .nth(1)
            .and_then(|rest| rest.split("impl SchedulerTrait for Scheduler").next())
            .expect("execute_job production body");
        let persisted = execute
            .find(".workflow(Some(workflow.clone()))")
            .expect("scheduled workflow is persisted");
        let prepared = execute
            .find("runtime::prepare_prompt")
            .expect("workflow skills and prompt are preflighted");
        // Knowledge selection and prompt assembly are ONE call now
        // (`runtime::install_prepared`), shared with `biorouter run --workflow`,
        // which used to do neither. Their relative order stopped being a
        // property of this function the moment they stopped being two calls
        // here — so it is asserted where it now lives, in `install_prepared`
        // itself, rather than dropped.
        let installed = execute
            .find("runtime::install_prepared")
            .expect("scheduled knowledge selection, skills and components are applied");
        let reply = execute.find(".reply(").expect("scheduled model call");

        assert!(
            prepared < persisted,
            "fallible workflow inputs are preflighted first"
        );
        assert!(
            persisted < installed,
            "workflow must be stored before its state is installed"
        );
        assert!(installed < reply, "all workflow state must precede reply");

        let runtime = include_str!("workflow/runtime.rs");
        let install = runtime
            .split("pub async fn install_prepared(")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("install_prepared production body");
        let knowledge = install
            .find("apply_knowledge_selection")
            .expect("the shared install applies the knowledge selection");
        let skills_and_components = install
            .find("apply_prepared_to_agent")
            .expect("the shared install applies skills and components");
        assert!(
            knowledge < skills_and_components,
            "knowledge precedes prompt assembly"
        );
        // Item 8: the supervision a workflow declares is seeded before anything
        // else is installed, so a refusal leaves nothing half-applied.
        // Spelled in two halves: `workflow::service`'s census of the doors that
        // seed reads this file's tests as production (they are not its last
        // `#[cfg(test)]` module), and this needle is not a door.
        let needle = ["supervision", "::seed("].concat();
        let seeded = install
            .find(&needle)
            .expect("the shared install seeds the workflow's supervision");
        assert!(
            seeded < knowledge,
            "the supervision seed precedes the knowledge selection"
        );
    }

    /// Issue #148A: `run_now` is awaited inside an axum handler, and axum drops
    /// a handler's future when the client disconnects. The old body marked the
    /// job running, then awaited `execute_job` inline — every line that cleared
    /// the flag was after that await — so a closed tab left the job
    /// `currently_running` forever, which makes `claim_run_slot` skip it, and
    /// `pause_schedule` / `update_schedule` refuse it.
    ///
    /// The drop is real, not simulated: the future is polled until it parks and
    /// then dropped, which is what axum does to it. Against the old
    /// implementation the first poll parks inside the start-of-run persist, so
    /// the flag is set and no task exists to clear it, and this test hangs on
    /// the assertion below until it fails.
    /// ⚠ `current_thread`, and the precondition below is read WITHOUT awaiting.
    /// Both are load-bearing, and this test was flaky (~1 run in 8) until they
    /// were: the fix under test detaches the run, and a nonexistent source makes
    /// that detached task finish almost immediately, so an `.await` between the
    /// poll and the precondition hands it exactly the opening it needs to clear
    /// the flag before the assertion reads it. The test then fails reporting
    /// that the job was never marked running — the opposite of what happened.
    #[tokio::test(flavor = "current_thread")]
    async fn a_dropped_run_now_future_still_clears_the_running_flag() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();

        // A source that does not exist, so the run fails fast instead of
        // reaching a provider or the developer's real session store. What is
        // under test is that the flag is cleared at all, not what cleared it.
        let job = dormant_job("dropped-run", &temp_dir.path().join("gone.yaml"));
        scheduler.add_scheduled_job(job, false).await.unwrap();

        {
            let mut run = Box::pin(scheduler.run_now("dropped-run"));
            assert!(
                futures::poll!(run.as_mut()).is_pending(),
                "the run must still be in flight when the caller goes away"
            );
            // `try_lock`, not `list_scheduled_jobs().await`: on a current-thread
            // runtime a task is only preempted at an await point, so reading the
            // flag without one is what makes this precondition deterministic
            // rather than a race against the detached run.
            let running = scheduler
                .jobs
                .try_lock()
                .expect("nothing else holds the jobs lock at this point")
                .get("dropped-run")
                .map(|(_, job)| job.currently_running)
                .expect("the job is registered");
            assert!(
                running,
                "precondition: the job was marked running before the drop"
            );
            drop(run);
        }

        // Wait for the completion's LAST step, then read both copies.
        // `record_run_completion` writes the file first, and only after that write
        // has returned does it take the `jobs` lock to clear the flag and retire the
        // cancel token together (pinned by
        // `a_cleared_file_does_not_mean_this_process_has_freed_the_job`). This wait
        // used to poll the file and then read memory, on the belief that memory was
        // written first. On Windows CI (2026-11-13 and 2026-11-29) the file read
        // landed between the two writes, and the in-memory assertion below failed.
        // `runs_here` is the scheduler's own test for a run in flight in this
        // process (the flag or the token), so once it is false the completion has
        // finished, file and memory both.
        let mut finished = false;
        for _ in 0..500 {
            sleep(Duration::from_millis(20)).await;
            let jobs = scheduler.jobs.lock().await;
            let (_, job) = jobs.get("dropped-run").expect("the job is registered");
            if !runs_here(&scheduler.running_tasks, job) {
                finished = true;
                break;
            }
        }
        assert!(
            finished,
            "a dropped run-now left the job marked running forever, bricking the schedule"
        );
        assert!(
            !jobs_on_disk(&storage_path)[0].currently_running,
            "the file must be cleared too, or another process reading it sees a run in flight"
        );
        assert!(
            !scheduler.list_scheduled_jobs().await[0].currently_running,
            "the in-memory copy must be cleared too, or this process keeps skipping the job"
        );
    }

    /// Why a test that waits for a run to finish must wait for its in-memory clear,
    /// not for the file: `record_run_completion` writes the file first, and frees
    /// the job in this process (flag and cancel token, under the `jobs` lock) only
    /// once that write has returned. Between the two, the file reads cleared while
    /// this process still holds the run.
    /// `a_dropped_run_now_future_still_clears_the_running_flag` read memory in
    /// that gap on Windows CI twice in November 2026.
    ///
    /// Deterministic: the completion is polled by hand rather than spawned, and
    /// the schedule file's lock is held across its first poll, so that poll is
    /// sure to park inside the write instead of racing a fast disk to the end.
    /// Fails an implementation that frees the job before its file write, which
    /// is the order `a_finishing_run_cannot_take_the_next_runs_token` forbids.
    #[tokio::test(flavor = "current_thread")]
    async fn a_cleared_file_does_not_mean_this_process_has_freed_the_job() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        scheduler
            .add_scheduled_job(
                dormant_job("ordered", &temp_dir.path().join("gone.yaml")),
                false,
            )
            .await
            .unwrap();

        // A run in flight, as `run_now` leaves one: the flag and the token in
        // memory, the start in the file.
        let token = CancellationToken::new();
        assert!(matches!(
            claim_run_slot(
                &scheduler.jobs,
                &scheduler.running_tasks,
                "ordered",
                &token,
                Utc::now()
            )
            .await,
            RunSlot::Claimed(_)
        ));
        let started = scheduler.jobs.lock().await["ordered"].1.clone();
        persist_run_start(&storage_path, &started, false)
            .await
            .unwrap();
        assert!(jobs_on_disk(&storage_path)[0].currently_running);
        // Asked without awaiting, so the answer is about this exact moment.
        let in_flight = || {
            let jobs = scheduler
                .jobs
                .try_lock()
                .expect("the completion holds no lock between its polls");
            runs_here(&scheduler.running_tasks, &jobs["ordered"].1)
        };

        let finished: Result<String> = Ok("ordered-session".to_string());
        let mut completion = Box::pin(record_run_completion(
            &storage_path,
            &scheduler.jobs,
            &scheduler.running_tasks,
            "ordered",
            &finished,
            false,
        ));
        let held = ScheduleFileLock::acquire(&storage_path).unwrap();
        assert!(
            futures::poll!(completion.as_mut()).is_pending(),
            "the completion parks inside its file write"
        );
        assert!(in_flight(), "nothing is freed before the file write");
        drop(held);

        // The write finishes on the blocking pool whether or not the completion
        // is polled again; the in-memory half waits for that next poll. Read
        // under the file's lock, so a read never meets the write half done.
        let mut written = false;
        for _ in 0..500 {
            if !read_jobs(&storage_path).await.unwrap()[0].currently_running {
                written = true;
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(written, "the completion's file write never landed");
        assert!(
            in_flight(),
            "the file reads cleared while this process still holds the run"
        );

        assert!(completion.await, "the job is still in the file");
        assert!(
            !in_flight(),
            "the finished completion freed the job here as well"
        );
    }

    /// Diagnostics 20261006_2: Daily Meditation failed its required-skill check
    /// every night, and that check runs after the run has made its chat, so
    /// each failure left an empty "Scheduled job: daily-meditation" row in the
    /// store. A run that fails before its first message now leaves no chat.
    ///
    /// Driven through `execute_job` itself, with a healthy loopback Ollama:
    /// the model is never asked anything, because the skill check comes first.
    /// The rows live in `SessionManager::instance()`, which
    /// `Agent::new()` reads, so the run's chat is found by its job id.
    #[tokio::test(flavor = "current_thread")]
    async fn a_run_that_fails_before_its_first_message_leaves_no_chat() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let ollama = MockServer::start().await;
        for (route, body) in [
            ("/api/version", serde_json::json!({"version":"0.40.13"})),
            (
                "/api/tags",
                serde_json::json!({"models":[{"name":"llama3.1:8b"}]}),
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&ollama)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/api/show"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "capabilities":["completion", "tools"],
                "model_info":{"general.architecture":"llama", "llama.context_length":131072}
            })))
            .mount(&ollama)
            .await;
        let dir = tempdir().unwrap();
        let workflow = dir.path().join("needs_a_missing_skill.yaml");
        fs::write(
            &workflow,
            "version: 1.0.0\ntitle: Needs a missing skill\ndescription: probe\nprompt: test\n\
             extensions: []\nskills:\n- no-such-skill-20261006\n",
        )
        .unwrap();
        let job_id = format!("missing-skill-{}", uuid::Uuid::new_v4().simple());
        let overrides = HashMap::from([
            ("BIOROUTER_PROVIDER".to_string(), "ollama".to_string()),
            ("BIOROUTER_MODEL".to_string(), "llama3.1:8b".to_string()),
            ("OLLAMA_HOST".to_string(), ollama.uri()),
        ]);
        let error = crate::config::with_config_overrides(
            overrides,
            execute_job(
                dormant_job(&job_id, &workflow),
                None,
                Arc::new(Mutex::new(JobsMap::new())),
                job_id.clone(),
                CancellationToken::new(),
            ),
        )
        .await
        .expect_err("a workflow whose required skill is missing must not run");
        assert!(
            error.to_string().contains("no-such-skill-20261006"),
            "precondition: the run failed at its skill check, not before it made its chat: \
             {error:#}"
        );

        let name = format!("Scheduled job: {job_id}");
        let left: Vec<String> = SessionManager::instance()
            .list_sessions_by_types_including_empty(&[SessionType::Scheduled])
            .await
            .unwrap()
            .into_iter()
            .filter(|session| session.name == name)
            .map(|session| session.id)
            .collect();
        assert!(
            left.is_empty(),
            "a run that never started left its empty chat behind: {left:?}"
        );
        assert!(ollama
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| request.url.path() != "/api/chat"));
    }

    /// Item 8: a scheduled run seeds the supervision its workflow declares,
    /// and a seed that cannot apply it does not start the run. A phased plan
    /// outside the Autonomous approval mode is the case this drives, through
    /// `execute_job` itself: the error the job records says the workflow was
    /// not started and why, the run's chat is discarded, and the model is
    /// never asked anything. (The seed refuses before it asks any decision
    /// model, so the process's decision service is never reached either.)
    #[tokio::test(flavor = "current_thread")]
    async fn a_scheduled_workflow_whose_plan_cannot_run_is_not_started_and_says_why() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let ollama = MockServer::start().await;
        for (route, body) in [
            ("/api/version", serde_json::json!({"version":"0.40.13"})),
            (
                "/api/tags",
                serde_json::json!({"models":[{"name":"llama3.1:8b"}]}),
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&ollama)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/api/show"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "capabilities":["completion", "tools"],
                "model_info":{"general.architecture":"llama", "llama.context_length":131072}
            })))
            .mount(&ollama)
            .await;
        let dir = tempdir().unwrap();
        let workflow = dir.path().join("phased.yaml");
        fs::write(
            &workflow,
            "version: 1.0.0\ntitle: Phased probe\ndescription: probe\nprompt: test\n\
             extensions: []\norchestration_plan:\n  title: Probe plan\n  phases:\n  \
             - {id: search, title: Search, kind: research}\n",
        )
        .unwrap();
        let job_id = format!("phased-{}", uuid::Uuid::new_v4().simple());
        let overrides = HashMap::from([
            ("BIOROUTER_PROVIDER".to_string(), "ollama".to_string()),
            ("BIOROUTER_MODEL".to_string(), "llama3.1:8b".to_string()),
            ("OLLAMA_HOST".to_string(), ollama.uri()),
            ("BIOROUTER_MODE".to_string(), "approve".to_string()),
        ]);
        // Boxed, as the cron tick (`Box::pin(run_cron_tick(..))`) and "Run now"
        // (`tokio::spawn`) hold it: a whole run's future pinned on this test
        // thread's stack measures the test's stack, not the run.
        let error = crate::config::with_config_overrides(
            overrides,
            Box::pin(execute_job(
                dormant_job(&job_id, &workflow),
                None,
                Arc::new(Mutex::new(JobsMap::new())),
                job_id.clone(),
                CancellationToken::new(),
            )),
        )
        .await
        .expect_err("a phased plan outside the Autonomous approval mode must not run");
        assert!(
            error
                .downcast_ref::<crate::workflow::supervision::SeedRefusal>()
                .is_some(),
            "the run failed at its supervision seed: {error:#}"
        );
        // What `RunCompletion` records as the job's `last_error`.
        let recorded = RunCompletion::from_result(&Err(error), Utc::now())
            .error
            .expect("a failed run records its error");
        assert!(
            recorded.starts_with(
                "The workflow was not started: it declares a phased plan, which runs only in \
                 the Autonomous approval mode"
            ) && recorded.contains("the Manual approval mode"),
            "{recorded}"
        );

        let name = format!("Scheduled job: {job_id}");
        let left: Vec<String> = SessionManager::instance()
            .list_sessions_by_types_including_empty(&[SessionType::Scheduled])
            .await
            .unwrap()
            .into_iter()
            .filter(|session| session.name == name)
            .map(|session| session.id)
            .collect();
        assert!(
            left.is_empty(),
            "a run refused at its seed left its empty chat behind: {left:?}"
        );
        assert!(ollama
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| request.url.path() != "/api/chat"));
    }

    /// Item 8: a scheduled workflow that writes `monitors:` at the top level,
    /// where `Workflow` would drop it without a word, is not run unsupervised.
    /// The scheduler reads its file the way every other door does, so the run
    /// fails with the sentence naming where the key belongs, leaves no chat
    /// and asks the model nothing. A JSON file is read the same way. Driven
    /// through `execute_job`, with a healthy loopback Ollama, so a run that
    /// dropped the key would go on to make its chat and ask the model.
    #[tokio::test(flavor = "current_thread")]
    async fn a_scheduled_workflow_with_a_misplaced_supervision_key_is_not_started() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let ollama = MockServer::start().await;
        for (route, body) in [
            ("/api/version", serde_json::json!({"version":"0.40.13"})),
            (
                "/api/tags",
                serde_json::json!({"models":[{"name":"llama3.1:8b"}]}),
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&ollama)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/api/show"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "capabilities":["completion", "tools"],
                "model_info":{"general.architecture":"llama", "llama.context_length":131072}
            })))
            .mount(&ollama)
            .await;
        let dir = tempdir().unwrap();
        let monitor = "{\"id\": \"reached-ten\", \"name\": \"Reached ten\", \"question\": \
                       {\"instructions\": \"Has the agent echoed 10?\", \"kind\": \
                       {\"binary\": {}}}, \"threshold\": 0.7, \"action\": \"stop\"}";
        let files = [
            (
                "misplaced.yaml",
                format!(
                    "version: 1.0.0\ntitle: Misplaced monitors\ndescription: probe\n\
                     prompt: test\nextensions: []\nmonitors:\n- {monitor}\n"
                ),
            ),
            (
                "misplaced.json",
                format!(
                    "{{\"version\": \"1.0.0\", \"title\": \"Misplaced monitors\", \
                     \"description\": \"probe\", \"prompt\": \"test\", \"extensions\": [], \
                     \"monitors\": [{monitor}]}}"
                ),
            ),
        ];
        for (file, content) in files {
            let workflow = dir.path().join(file);
            fs::write(&workflow, content).unwrap();
            let job_id = format!("misplaced-{}", uuid::Uuid::new_v4().simple());
            let overrides = HashMap::from([
                ("BIOROUTER_PROVIDER".to_string(), "ollama".to_string()),
                ("BIOROUTER_MODEL".to_string(), "llama3.1:8b".to_string()),
                ("OLLAMA_HOST".to_string(), ollama.uri()),
            ]);
            // Boxed, as the cron tick and "Run now" hold it (see the test
            // above).
            let error = crate::config::with_config_overrides(
                overrides,
                Box::pin(execute_job(
                    dormant_job(&job_id, &workflow),
                    None,
                    Arc::new(Mutex::new(JobsMap::new())),
                    job_id.clone(),
                    CancellationToken::new(),
                )),
            )
            .await
            .expect_err("a workflow with a misplaced `monitors:` key must not run");
            // What `RunCompletion` records as the job's `last_error`.
            let recorded = RunCompletion::from_result(&Err(error), Utc::now())
                .error
                .expect("a failed run records its error");
            assert_eq!(
                recorded,
                "The workflow was not started: `monitors` is not a top-level workflow field: \
                 monitors go under `decision_settings.monitors`.",
                "{file}"
            );

            let name = format!("Scheduled job: {job_id}");
            let left: Vec<String> = SessionManager::instance()
                .list_sessions_by_types_including_empty(&[SessionType::Scheduled])
                .await
                .unwrap()
                .into_iter()
                .filter(|session| session.name == name)
                .map(|session| session.id)
                .collect();
            assert!(
                left.is_empty(),
                "{file}: a refused run left a chat: {left:?}"
            );
        }
        assert!(ollama
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| request.url.path() != "/api/chat"));
    }

    /// Issue #148B, the half that loses data. Cancellation `break`s the reply
    /// loop rather than erroring, so `execute_job` returned `Ok` and both
    /// completion paths advanced `last_run` — which, for `daily-meditation`, IS
    /// the Chat Recall discovery cursor. Stopping a run therefore skipped an
    /// unprocessed window of the user's chats, silently.
    ///
    /// Fails a wrong implementation that returns `Ok` on a cancelled token, and
    /// separately one that advances `last_run` on any completion rather than on
    /// a successful one.
    #[test]
    fn a_cancelled_run_is_not_a_success_and_does_not_move_the_cursor() {
        let empty = Conversation::default();
        assert_eq!(
            classify_scheduled_run(true, false, &empty),
            ScheduledRunEnd::Cancelled
        );

        let error = finish_scheduled_run("session-1".to_string(), true, false, &empty)
            .expect_err("a cancelled run must not report success");
        assert!(
            error.to_string().contains(RUN_CANCELLED_MARKER),
            "the server route keys on this marker to return its CANCELLED sentinel: {error}"
        );

        let cursor = chrono::DateTime::parse_from_rfc3339("2026-08-20T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut job = dormant_job("daily-meditation", Path::new("/does/not/matter.yaml"));
        job.last_run = Some(cursor);
        job.currently_running = true;
        job.current_session_id = Some("run-session".to_string());

        RunCompletion::from_result(&Err(error), Utc::now()).apply(&mut job);

        assert_eq!(
            job.last_run,
            Some(cursor),
            "a cancelled run must leave the discovery cursor where it was"
        );
        assert!(!job.currently_running, "the run is over either way");
        assert!(job.current_session_id.is_none());
        assert!(
            job.last_error
                .is_some_and(|e| e.contains(RUN_CANCELLED_MARKER)),
            "the stop must be visible on the schedule, not only in a log line"
        );
    }

    /// A successful run is still a success — the guard against "fix cancellation
    /// by never advancing the cursor", which would break the Meditation job in
    /// the other direction (it would re-scan the same window forever).
    #[test]
    fn a_successful_run_still_advances_the_cursor_and_clears_the_error() {
        let finished_at = Utc::now();
        let mut job = dormant_job("daily-meditation", Path::new("/does/not/matter.yaml"));
        job.last_error = Some("a failure from the previous run".to_string());

        RunCompletion::from_result(&Ok("session-1".to_string()), finished_at).apply(&mut job);

        assert_eq!(job.last_run, Some(finished_at));
        assert!(job.last_error.is_none());
    }

    /// Issue #148B's other shape: Gate B returns its refusal as a normal
    /// one-message stream (an `Err` there would surface as a 500 from `/reply`),
    /// which the scheduled run drained without inspecting and reported as
    /// success.
    ///
    /// Fails an implementation that only checks the cancel token. The third case
    /// is the one a naive "does the transcript contain the marker" check gets
    /// wrong: the run's own prompt is in the same `Conversation`, so a workflow
    /// that quotes the marker would otherwise fail every single run.
    #[test]
    fn a_privacy_refusal_is_not_a_success_but_an_echo_of_it_is_harmless() {
        let mut refused = Conversation::default();
        refused.push(Message::assistant().with_text(format!(
            "This chat is private, so {}. Switch this chat to a private model.",
            crate::privacy::refusal::TURN_REFUSAL_MARKER
        )));
        assert_eq!(
            classify_scheduled_run(false, false, &refused),
            ScheduledRunEnd::Refused
        );
        assert!(finish_scheduled_run("session-1".to_string(), false, false, &refused).is_err());

        let mut ordinary = Conversation::default();
        ordinary.push(Message::assistant().with_text("Meditation complete."));
        assert_eq!(
            classify_scheduled_run(false, false, &ordinary),
            ScheduledRunEnd::Completed
        );

        let mut quoted_by_the_prompt = Conversation::default();
        quoted_by_the_prompt.push(
            Message::user().with_text(crate::privacy::refusal::TURN_REFUSAL_MARKER.to_string()),
        );
        quoted_by_the_prompt.push(Message::assistant().with_text("Meditation complete."));
        assert_eq!(
            classify_scheduled_run(false, false, &quoted_by_the_prompt),
            ScheduledRunEnd::Completed,
            "only the assistant's own words are evidence of a refusal"
        );
    }

    /// The mirror image of the bug above, and the one that bites the job this
    /// whole classification exists for.
    ///
    /// `daily-meditation` reads the user's chat history. Sooner or later one of
    /// those chats contains a turn the privacy barrier refused, and the run
    /// quotes it back while summarising. A classifier that scans the whole
    /// transcript for an assistant message containing the marker calls that run
    /// `Refused`, so `last_run` — which IS the Chat Recall discovery cursor —
    /// never advances, and every subsequent run re-scans the same window and
    /// quotes the same refusal again. Permanently stuck, and reported as a
    /// failure every night.
    ///
    /// Fails the "any assistant message" implementation this replaced.
    #[test]
    fn a_run_that_merely_quotes_an_old_refusal_still_counts_as_work_done() {
        let mut summarised = Conversation::default();
        summarised.push(Message::user().with_text("Meditate over the last week of chats."));
        summarised.push(Message::assistant().with_text("Reading the week's sessions."));
        summarised.push(Message::assistant().with_text(format!(
            "One session ended with a privacy refusal: \"{}\". Recorded that the user works on \
             private data.",
            crate::privacy::refusal::TURN_REFUSAL_MARKER
        )));
        assert_eq!(
            classify_scheduled_run(false, false, &summarised),
            ScheduledRunEnd::Completed,
            "a run that did work and happened to quote a past refusal is not itself a refusal"
        );

        // And the consequence the classifier exists to protect: the cursor moves.
        let finished_at = Utc::now();
        let mut job = dormant_job("daily-meditation", Path::new("/does/not/matter.yaml"));
        let outcome = finish_scheduled_run("session-1".to_string(), false, false, &summarised);
        RunCompletion::from_result(&outcome, finished_at).apply(&mut job);
        assert_eq!(
            job.last_run,
            Some(finished_at),
            "the discovery cursor must advance, or the same window is re-scanned forever"
        );

        // A real refusal is still a refusal: Gate B returns it as the WHOLE
        // reply, so one assistant message and nothing else.
        let mut only_the_refusal = Conversation::default();
        only_the_refusal.push(Message::user().with_text("Meditate over the last week of chats."));
        only_the_refusal.push(Message::assistant().with_text(format!(
            "This chat is private, so {}. Switch this chat to a private model.",
            crate::privacy::refusal::TURN_REFUSAL_MARKER
        )));
        assert_eq!(
            classify_scheduled_run(false, false, &only_the_refusal),
            ScheduledRunEnd::Refused
        );
    }

    /// The transcript a run the usage limit gate stopped leaves behind: work,
    /// then the gate's host notice and nothing after it. A run that finished
    /// and then stored the same notice for the request it leaves no room for
    /// can end the same way, which is why the agent's flag decides.
    fn usage_limit_stop_transcript(prefix: &str) -> Conversation {
        let mut conversation = Conversation::default();
        conversation.push(Message::user().with_text("Meditate over the last week of chats."));
        conversation.push(Message::assistant().with_text("Reading the week's sessions."));
        conversation.push(
            Message::assistant()
                .with_system_notification(
                    crate::conversation::message::SystemNotificationType::InlineMessage,
                    format!("{prefix}5,000,000 tokens used, of its limit of 5,000,000 tokens."),
                )
                .user_only(),
        );
        conversation
    }

    #[test]
    fn a_run_a_usage_limit_stopped_is_not_a_success_and_gives_its_firing_back() {
        use crate::agents::usage_limit::{CHAT_LIMIT_REACHED_PREFIX, MONTH_LIMIT_REACHED_PREFIX};
        for prefix in [CHAT_LIMIT_REACHED_PREFIX, MONTH_LIMIT_REACHED_PREFIX] {
            let stopped = usage_limit_stop_transcript(prefix);
            assert_eq!(
                classify_scheduled_run(false, true, &stopped),
                ScheduledRunEnd::UsageLimit
            );
            let cursor = chrono::DateTime::parse_from_rfc3339("2026-08-20T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc);
            let mut job = dormant_job("daily-meditation", Path::new("/does/not/matter.yaml"));
            job.last_run = Some(cursor);
            job.run_count = 3;
            let outcome = finish_scheduled_run("session-1".to_string(), false, true, &stopped);
            assert!(outcome
                .as_ref()
                .unwrap_err()
                .downcast_ref::<ScheduledRunLimited>()
                .is_some());
            let completion = RunCompletion::from_result(&outcome, Utc::now());
            assert_eq!(completion.failure_kind.as_deref(), Some("usage_limit"));
            completion.for_a_counted_run(true).apply(&mut job);
            assert_eq!(job.last_run, Some(cursor), "the cursor stays where it was");
            assert!(
                job.last_error.is_some(),
                "the stop is shown on the schedule"
            );
            assert_eq!(job.run_count, 2, "a counted firing is given back");
        }
    }

    /// A run that did its work and then reached a limit, or left too little
    /// for one more request, ends on the same stop notice: the turn's end
    /// stores it for the next request. Its work is done, so it is a success
    /// and the cursor moves.
    #[test]
    fn a_run_that_finished_at_its_limit_is_a_success() {
        use crate::agents::usage_limit::{CHAT_LIMIT_REACHED_PREFIX, MONTH_LIMIT_REACHED_PREFIX};
        for prefix in [CHAT_LIMIT_REACHED_PREFIX, MONTH_LIMIT_REACHED_PREFIX] {
            let mut finished = Conversation::default();
            finished.push(Message::user().with_text("Meditate over the last week of chats."));
            finished.push(Message::assistant().with_text("Meditation complete."));
            finished.push(
                Message::assistant()
                    .with_system_notification(
                        crate::conversation::message::SystemNotificationType::InlineMessage,
                        format!("{prefix}the next request would pass the limit."),
                    )
                    .user_only(),
            );
            assert_eq!(
                classify_scheduled_run(false, false, &finished),
                ScheduledRunEnd::Completed
            );
            assert_eq!(
                finish_scheduled_run("session-1".to_string(), false, false, &finished).unwrap(),
                "session-1"
            );
        }
    }

    #[test]
    fn a_run_that_reads_an_old_usage_limit_notice_still_counts_as_work_done() {
        use crate::agents::usage_limit::CHAT_LIMIT_REACHED_PREFIX;
        // Quoted by the prompt, by the model, or read back from another chat
        // through a tool: text, not the gate's host notice.
        let mut quoted = Conversation::default();
        quoted.push(Message::user().with_text(format!("{CHAT_LIMIT_REACHED_PREFIX}example")));
        quoted.push(Message::user().with_tool_response(
            "req-1",
            Ok(rmcp::model::CallToolResult {
                content: vec![rmcp::model::Content::text(format!(
                    "{CHAT_LIMIT_REACHED_PREFIX}10 used, of its limit of 10."
                ))],
                structured_content: None,
                is_error: Some(false),
                meta: None,
            }),
        ));
        quoted.push(Message::assistant().with_text(format!(
            "One chat said \"{CHAT_LIMIT_REACHED_PREFIX}…\". Noted."
        )));
        assert_eq!(
            classify_scheduled_run(false, false, &quoted),
            ScheduledRunEnd::Completed
        );
        // A different host notice is not a stop either.
        let mut warned = Conversation::default();
        warned.push(Message::assistant().with_system_notification(
            crate::conversation::message::SystemNotificationType::InlineMessage,
            format!(
                "{}4 used, of 5 (80%).",
                crate::agents::usage_limit::CHAT_LIMIT_WARNING_PREFIX
            ),
        ));
        warned.push(Message::assistant().with_text("Meditation complete."));
        assert_eq!(
            classify_scheduled_run(false, false, &warned),
            ScheduledRunEnd::Completed
        );
    }

    /// The transcript an expired permission prompt leaves behind: the tool
    /// machinery writes an error tool response carrying `EXPIRED_RESPONSE`, and
    /// the turn then carries on and ends normally.
    fn expired_approval_transcript() -> Conversation {
        let mut conversation = Conversation::default();
        conversation.push(Message::user().with_text("Meditate over the last week of chats."));
        conversation.push(Message::assistant().with_text("Reading the week's sessions."));
        conversation.push(Message::user().with_tool_response(
            "req-1",
            Ok(rmcp::model::CallToolResult {
                content: vec![rmcp::model::Content::text(
                    crate::agents::agent::EXPIRED_RESPONSE,
                )],
                structured_content: None,
                is_error: Some(true),
                meta: None,
            }),
        ));
        conversation
            .push(Message::assistant().with_text("I was going to write the note but could not."));
        conversation
    }

    /// A scheduled run that stopped because an approval nobody could give
    /// expired is NOT a success.
    ///
    /// `SessionType::Scheduled` has no interface, so the card parks in a queue
    /// no one drains for the whole hour-long TTL. The turn then continues and
    /// ends without error, which the classifier's `_ => false` arm read as
    /// success — clearing `last_error` and advancing `last_run`. For
    /// `daily-meditation` that cursor IS the Chat Recall discovery position, so
    /// a run in which the write never happened silently consumed a day of the
    /// user's chats.
    #[test]
    fn an_expired_approval_is_not_a_success_and_does_not_move_the_cursor() {
        let expired = expired_approval_transcript();
        assert_eq!(
            classify_scheduled_run(false, false, &expired),
            ScheduledRunEnd::ApprovalExpired,
            "an approval that expired unanswered is not work done"
        );
        assert!(finish_scheduled_run("session-1".to_string(), false, false, &expired).is_err());

        // The consequence, which is the finding: the discovery cursor must stay
        // where it is, and the failure must be visible on the schedule.
        let cursor = chrono::DateTime::parse_from_rfc3339("2026-08-20T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut job = dormant_job("daily-meditation", Path::new("/does/not/matter.yaml"));
        job.last_run = Some(cursor);
        let outcome = finish_scheduled_run("session-1".to_string(), false, false, &expired);
        RunCompletion::from_result(&outcome, Utc::now()).apply(&mut job);
        assert_eq!(
            job.last_run,
            Some(cursor),
            "a run whose only tool was never approved must not advance the cursor"
        );
        assert!(
            job.last_error.is_some(),
            "the expiry must be visible on the schedule, not only in a log line"
        );
    }

    /// #543: a scheduled run is unattended, so its permission prompt is now
    /// refused at once instead of parking for the TTL. The model is told so and
    /// carries on, but the tool still did not run: the run is not a success and
    /// the cursor stays put, exactly as for an expiry.
    #[test]
    fn an_unattended_approval_refusal_is_not_a_success_either() {
        let mut refused = Conversation::default();
        refused.push(Message::user().with_text("Meditate over the last week of chats."));
        refused.push(Message::user().with_tool_response(
            "req-1",
            Ok(rmcp::model::CallToolResult {
                content: vec![rmcp::model::Content::text(
                    crate::agents::agent::UNATTENDED_APPROVAL_RESPONSE,
                )],
                structured_content: None,
                is_error: Some(true),
                meta: None,
            }),
        ));
        refused.push(Message::assistant().with_text("The note could not be written."));
        assert_eq!(
            classify_scheduled_run(false, false, &refused),
            ScheduledRunEnd::ApprovalExpired
        );
        let error = finish_scheduled_run("session-1".to_string(), false, false, &refused)
            .unwrap_err()
            .to_string();
        assert!(error.contains("nobody could answer"), "{error}");
        assert!(!error.contains("expired"), "{error}");
    }

    /// The over-match this classifier must not have. A run that merely *talks
    /// about* an expired prompt — `daily-meditation` summarising a chat in which
    /// one happened — did work, and its cursor must advance. Only a real tool
    /// response counts, and neither the model nor a workflow author can write
    /// one of those.
    #[test]
    fn a_run_that_merely_quotes_an_expiry_still_counts_as_work_done() {
        let mut summarised = Conversation::default();
        summarised.push(Message::user().with_text(format!(
            "Note that a past chat said: {}",
            crate::agents::agent::EXPIRED_RESPONSE
        )));
        summarised.push(Message::assistant().with_text(format!(
            "One session ended with \"{}\" — recorded.",
            crate::agents::agent::EXPIRED_RESPONSE
        )));
        assert_eq!(
            classify_scheduled_run(false, false, &summarised),
            ScheduledRunEnd::Completed,
            "prose about an expiry is not an expiry; only a tool response is"
        );

        // And a tool response that succeeded is not one either.
        let mut worked = Conversation::default();
        worked.push(Message::user().with_tool_response(
            "req-1",
            Ok(rmcp::model::CallToolResult {
                content: vec![rmcp::model::Content::text("wrote the note")],
                structured_content: None,
                is_error: None,
                meta: None,
            }),
        ));
        worked.push(Message::assistant().with_text("Done."));
        assert_eq!(
            classify_scheduled_run(false, false, &worked),
            ScheduledRunEnd::Completed
        );
    }

    #[test]
    fn stock_meditation_uses_the_review_producer_before_the_reply_stream() {
        let execute = include_str!("scheduler.rs")
            .split("async fn execute_job(")
            .nth(1)
            .and_then(|rest| rest.split("\n/// Why a scheduled run stopped").next())
            .expect("execute_job production body");
        let at = |needle: &str| execute.find(needle).expect(needle);
        assert!(
            at("uses_meditation_memory_review(&job.id, &workflow_content)")
                < at("Workflow::from_content(workflow_content)")
        );
        assert!(
            at("runtime::install_prepared") < at("if stock_meditation {\n            let counts")
        );
        assert!(at("without_human_surface(async") < at("crate::memory::scan_and_draft("));
        assert!(at("crate::memory::Trigger::Nightly") < at("return Ok(None)"));
        assert!(at("return Ok(None)") < at(".reply(user_message, session_config"));
    }

    /// Claude Code and Codex cannot draft suggestions, so a scan on them looks at no
    /// chat. The run used to finish as a success that "Examined 0 chats".
    #[tokio::test(flavor = "current_thread")]
    async fn daily_meditation_says_when_its_model_cannot_draft() {
        use crate::knowledge::soul::{MEDITATION_SCHEDULE_ID, MEDITATION_WORKFLOW_YAML};

        let dir = tempdir().unwrap();
        let workflow = dir.path().join("meditation.yaml");
        fs::write(&workflow, MEDITATION_WORKFLOW_YAML).unwrap();
        // Found, and never started: the run ends before anything runs it.
        let command = dir.path().join("claude");
        fs::write(&command, "").unwrap();
        let sessions = SessionManager::instance();
        let runs = || async {
            sessions
                .list_sessions_by_types_including_empty(&[SessionType::Scheduled])
                .await
                .unwrap()
                .into_iter()
                .filter(|session| session.name == "Scheduled job: daily-meditation")
                .collect::<Vec<_>>()
        };
        let overrides = HashMap::from([
            ("BIOROUTER_PROVIDER".to_string(), "claude_code".to_string()),
            ("BIOROUTER_MODEL".to_string(), "claude-opus-5-5".to_string()),
            (
                "CLAUDE_CODE_COMMAND".to_string(),
                command.to_string_lossy().into_owned(),
            ),
        ]);
        let result = crate::config::with_config_overrides(
            overrides,
            Box::pin(execute_job(
                dormant_job(MEDITATION_SCHEDULE_ID, &workflow),
                None,
                Arc::new(Mutex::new(JobsMap::new())),
                MEDITATION_SCHEDULE_ID.to_string(),
                CancellationToken::new(),
            )),
        )
        .await;
        let left = runs().await;
        for session in &left {
            sessions.delete_session(&session.id).await.unwrap();
        }
        let error = result.expect_err("a run that can draft nothing is not a success");
        assert!(
            error
                .to_string()
                .contains("choose an API or local model for new chats on the Models page"),
            "{error:#}"
        );
        assert!(error.is::<ScheduledRunRefused>(), "{error:#}");
        assert!(left.is_empty(), "a refused run leaves no chat behind");
    }

    /// **The scope has to cover the RUN, not the call that builds it.**
    ///
    /// `Agent::reply` returns a stream; every tool the turn dispatches runs while
    /// the drain loop polls it. `without_human_surface` is a `tokio::task_local`,
    /// so it follows the future it wraps and nothing else — wrapping only the
    /// `reply(..)` call would set the flag for the construction and clear it
    /// before the first tool ran, and no counter anywhere would report that.
    ///
    /// A source-shape pin, for the same reason as
    /// `a_scheduled_run_never_reports_success_without_classifying_its_end`: a
    /// behavioural test needs a real provider and would write into the
    /// developer's own session store. Modelled on
    /// `biorouter-server/tests/call_tool_no_human_surface.rs`, which pins the
    /// same property at the other surface that has no person to ask.
    #[test]
    fn a_scheduled_run_drains_its_stream_inside_the_unattended_scope() {
        let source = include_str!("scheduler.rs");
        let execute = source
            .split("async fn execute_job(")
            .nth(1)
            .and_then(|rest| rest.split("\n/// Why a scheduled run stopped").next())
            .expect("execute_job production body");

        let scope = execute
            .find("without_human_surface(async")
            .expect("a scheduled run must be scoped as unattended: there is nobody to ask");
        let reply = execute
            .find(".reply(user_message, session_config")
            .expect("execute_job starts the run's turn");
        let drain = execute
            .find("while let Some(message_result) = stream.next().await")
            .expect("execute_job drains the reply stream");
        // `match_indices` rather than a slice-then-find: `clippy::string_slice`
        // is denied here, and rightly — a byte offset into a `&str` is only safe
        // on a character boundary, which a search result happens to be and the
        // next edit to these markers might not.
        let scope_end = execute
            .match_indices("\n    })\n    .await?;")
            .map(|(index, _)| index)
            .find(|index| *index > scope)
            .expect("the unattended scope is closed");

        assert!(
            scope < reply && reply < scope_end,
            "the turn must START inside the unattended scope"
        );
        assert!(
            scope < drain && drain < scope_end,
            "the stream must be DRAINED inside the unattended scope — a task_local does not \
             survive a future awaited outside its own scope(), so scoping the reply call \
             alone would clear the flag before the first tool ran"
        );
    }

    /// Issue #140's other direction, and the one the modify-if-present fix made
    /// *worse* rather than better.
    ///
    /// The CLI is entirely offline: every `biorouter schedule …` subcommand
    /// builds its own `Scheduler` over the same `schedule.json` and never
    /// contacts `biorouterd`. The daemon's map is filled once, at construction.
    /// So after `biorouter schedule remove`, the daemon that never saw the delete
    /// used to keep serving the job from `/schedule/list` AND keep firing its
    /// cron entry — burning tokens on a schedule the user deleted, until the
    /// daemon restarted. Before the modify-if-present fix that at least
    /// resurrected the row on disk, wrongly but visibly; after it, the
    /// divergence was permanent and silent.
    ///
    /// Fails an implementation whose only response to a deleted row is to write
    /// nothing: the job is still listed, and `run_count` still climbs.
    ///
    /// ⚠ `#[serial]`, and every assertion below is CONVERGENT rather than
    /// instantaneous. This job fires every second, so the property under test is
    /// eventual by construction: a tick already in flight when the delete lands
    /// still records its own completion, and the daemon drops the row on the
    /// NEXT reconcile. Run in parallel with the other 25 scheduler tests, several
    /// of which also drive one-second crons, this one's ticks were starved often
    /// enough to fail roughly 1 run in 5 — while passing 6/6 in isolation, which
    /// is exactly the shape that reads as a code regression and is not one.
    #[serial_test::serial]
    #[tokio::test]
    async fn a_job_deleted_from_the_file_stops_being_served_and_stops_firing() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = create_test_workflow(temp_dir.path(), "deleted_elsewhere");

        let daemon = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();

        // Fires every second, so "still firing" is observable in a test.
        let mut job = dormant_job("deleted-elsewhere", &workflow);
        job.cron = "* * * * * *".to_string();
        daemon.add_scheduled_job(job, false).await.unwrap();

        // It really is live before the delete.
        let mut fired = false;
        for _ in 0..40 {
            sleep(Duration::from_millis(100)).await;
            if daemon.list_scheduled_jobs().await[0].run_count > 0 {
                fired = true;
                break;
            }
        }
        assert!(fired, "precondition: the job fires while it is on disk");

        // The CLI, in another process, deletes it — through the same locked
        // read-modify-write its own `Scheduler` uses (`remove_scheduled_job` →
        // `persist_change`), because that is what the CLI does, and because
        // writing it here proves the daemon reads the file rather than being
        // told by an API call.
        //
        // ⚠ Not a raw `fs::write(.., "[]")`, which this used to be. A raw write
        // takes no `ScheduleFileLock`, so it can land INSIDE a firing tick's
        // locked read-modify-write — after the tick read the row, before it
        // renamed its edit over the file — and the tick then puts the row back
        // for good. No real writer can do that: every one of them goes through
        // the lock. And this test makes the collision likely, because the loop
        // above breaks the instant a tick has claimed a run, i.e. just before
        // that tick's writes. Measured: 1 failure in 40 full-module runs, at
        // "must stop being served".
        persist_change(&storage_path, |list| {
            list.clear();
            Ok(())
        })
        .await
        .unwrap();

        // ⚠ CONVERGES, not instantaneous. This job fires every second, and a tick
        // already in flight when the delete lands still records its own
        // completion in this process; the daemon drops the job on the NEXT
        // reconcile. Production's contract is convergence, so that is what this
        // asserts.
        let mut converged = false;
        for _ in 0..40 {
            if daemon.list_scheduled_jobs().await.is_empty() {
                converged = true;
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        assert!(
            converged,
            "a job the file no longer has must stop being served from /schedule/list"
        );

        // And it must stop firing — which is also a CONVERGENT property, for the
        // same reason. A tick already running when the delete landed may still
        // record its own completion, so this process's run count can move once
        // more before the next reconcile drops the job for good. (The on-disk row
        // cannot come back: the tick's edit is modify-if-present, under the same
        // lock as the delete.)
        //
        // Settle first, then assert the count is frozen. Asserting immediately
        // measures whether a tick happened to be in flight, which is a property
        // of the machine rather than of the code under test.
        let mut settled = false;
        for _ in 0..40 {
            let before = jobs_after_delete_run_count(&daemon).await;
            sleep(Duration::from_millis(1200)).await;
            if jobs_after_delete_run_count(&daemon).await == before
                && daemon.list_scheduled_jobs().await.is_empty()
                && ids_on_disk(&storage_path).is_empty()
            {
                settled = true;
                break;
            }
        }
        assert!(
            settled,
            "a deleted schedule kept firing: the daemon is still burning turns on it"
        );

        // Now that it has settled, it must STAY gone across several more cron
        // intervals — the part that would catch a job resurrecting itself.
        let frozen = jobs_after_delete_run_count(&daemon).await;
        sleep(Duration::from_millis(2500)).await;
        assert_eq!(
            jobs_after_delete_run_count(&daemon).await,
            frozen,
            "a settled deletion started firing again"
        );
        assert!(
            daemon.list_scheduled_jobs().await.is_empty(),
            "and it must stay gone"
        );
        assert_eq!(ids_on_disk(&storage_path), Vec::<String>::new());
    }

    /// How many runs the (possibly already forgotten) job has recorded. `0` once
    /// it is gone, which is stable — the point is that it does not climb.
    async fn jobs_after_delete_run_count(scheduler: &Arc<Scheduler>) -> u32 {
        scheduler
            .list_scheduled_jobs()
            .await
            .first()
            .map_or(0, |job| job.run_count)
    }

    /// The recovery path must not be the destruction path.
    ///
    /// A parse failure used to be answered with `Ok(Vec::new())`: the caller then
    /// applied its own change to that empty list and published it, so the FIRST
    /// pause, completion or run-start after a corrupt file turned the corruption
    /// into an empty schedule. Nothing but `add_scheduled_job` ever re-inserts,
    /// so every other job was gone. Worse, the arm that logged "NOT copied aside
    /// (the copy failed)" returned the same empty list — destroying outright.
    ///
    /// Fails an implementation whose parse arm returns an empty list, with or
    /// without the copy.
    #[tokio::test]
    async fn a_corrupt_schedule_file_is_refused_not_emptied() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let corrupt = "[{\"id\": \"half-written\", \"cron\": ";
        fs::write(&storage_path, corrupt).unwrap();

        // Every door into the file refuses, and none of them writes.
        let read = read_jobs(&storage_path)
            .await
            .expect_err("an unparseable schedule file is an error, not an empty list");
        assert!(
            read.to_string().contains("not a valid schedule list"),
            "{read}"
        );

        let written = persist_change(&storage_path, |list| {
            list.retain(|job| job.id != "anything");
            Ok(())
        })
        .await;
        assert!(
            written.is_err(),
            "a mutation must abort rather than publish its change over a file it could not read"
        );

        assert_eq!(
            fs::read_to_string(&storage_path).unwrap(),
            corrupt,
            "the corrupt file must be left byte-for-byte intact"
        );

        // A copy is kept aside for the operator, under ONE fixed name however
        // many readers hit the file — every cron tick reconciles, so a
        // timestamped copy would litter the data directory.
        let backup = temp_dir.path().join("schedule.corrupt");
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            corrupt,
            "the unparseable file is copied aside"
        );
        for _ in 0..5 {
            let _ = read_jobs(&storage_path).await;
        }
        let backups: Vec<_> = fs::read_dir(temp_dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains("corrupt"))
            .collect();
        assert_eq!(
            backups.len(),
            1,
            "repeated reads must not leave one backup each: {backups:?}"
        );

        // And a Scheduler over it starts empty WITHOUT touching the file, rather
        // than loading empty and then publishing that emptiness.
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        assert!(scheduler.list_scheduled_jobs().await.is_empty());
        assert_eq!(
            fs::read_to_string(&storage_path).unwrap(),
            corrupt,
            "loading must not rewrite the file it could not parse"
        );
    }

    /// `add_scheduled_job` checked for a duplicate id in THIS process's map and
    /// then force-replaced the row on disk (`retain(…); push(…)`). A daemon that
    /// has never seen a CLI-created job answers the memory check `false`, so
    /// re-using that id silently overwrote the stranger's cron, its cursor — and,
    /// under `make_copy`, its workflow file.
    ///
    /// Fails an implementation that checks duplicates only in memory.
    #[tokio::test]
    async fn adding_a_job_never_overwrites_one_this_process_has_not_seen() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let theirs = create_test_workflow(temp_dir.path(), "theirs");
        let mine = create_test_workflow(temp_dir.path(), "mine");

        // The daemon starts FIRST, over a file that does not exist yet, so its
        // map is empty and stays empty — it is loaded exactly once. That is the
        // shipped topology, not a contrivance.
        let daemon = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();

        // Then the CLI, in its own process, creates `report`.
        let cli = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let mut theirs_job = dormant_job("report", &theirs);
        theirs_job.cron = "0 0 9 * * *".to_string();
        cli.add_scheduled_job(theirs_job, false).await.unwrap();

        // The daemon's memory check cannot see it; the file's must.
        let refused = daemon
            .add_scheduled_job(dormant_job("report", &mine), false)
            .await
            .expect_err("an id the FILE already has must be refused, not force-replaced");
        assert!(
            matches!(refused, SchedulerError::JobIdExists(_)),
            "{refused}"
        );

        let on_disk = jobs_on_disk(&storage_path);
        assert_eq!(on_disk.len(), 1);
        assert_eq!(
            on_disk[0].cron, "0 0 9 * * *",
            "the other process's schedule must be untouched"
        );
        assert_eq!(
            on_disk[0].source,
            theirs.to_string_lossy(),
            "and so must its workflow"
        );
    }

    /// `run_count` is a monotonic counter of firings shared by every process
    /// that runs the job. Publishing `max(disk, this process's copy)` loses every
    /// increment the other process made — this process's copy was loaded once —
    /// so a bounded `/loop` under-counts and never reaches `max_runs`.
    ///
    /// Fails the `stored.run_count.max(run_count)` implementation this replaced.
    #[tokio::test]
    async fn each_firing_increments_the_shared_run_count() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = create_test_workflow(temp_dir.path(), "counted");

        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        scheduler
            .add_scheduled_job(dormant_job("counted", &workflow), false)
            .await
            .unwrap();

        // A stale in-memory copy, exactly as a daemon holds after another
        // process has fired the job twice.
        let stale = dormant_job("counted", &workflow);
        assert_eq!(stale.run_count, 0);

        for expected in 1..=3 {
            let count = persist_run_start(&storage_path, &stale, true)
                .await
                .unwrap()
                .expect("the job is on disk");
            assert_eq!(
                count, expected,
                "every firing must advance the file's counter, stale caller or not"
            );
            assert_eq!(jobs_on_disk(&storage_path)[0].run_count, expected);
        }

        // "Run now" is not a firing and must not consume a `/loop`'s budget.
        let unchanged = persist_run_start(&storage_path, &stale, false)
            .await
            .unwrap()
            .expect("the job is on disk");
        assert_eq!(unchanged, 3);
        assert_eq!(jobs_on_disk(&storage_path)[0].run_count, 3);

        // And a job the file no longer has reports that, rather than silently
        // writing nothing.
        fs::write(&storage_path, "[]").unwrap();
        assert_eq!(
            persist_run_start(&storage_path, &stale, true)
                .await
                .unwrap(),
            None
        );
    }

    /// The `RunSlot::Capped` arm: hitting `max_runs` auto-pauses the job, and
    /// that pause has to REACH DISK or it does not survive a restart — the loop
    /// would resume the moment the daemon came back.
    ///
    /// Fails an implementation whose `Capped` arm returns without persisting
    /// (and, as a bonus, one that has `claim_run_slot` run the job anyway).
    #[tokio::test]
    async fn hitting_the_run_cap_pauses_the_job_on_disk_and_survives_a_restart() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = create_test_workflow(temp_dir.path(), "capped");

        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let mut job = dormant_job("capped", &workflow);
        job.cron = "* * * * * *".to_string();
        job.max_runs = Some(1);
        job.run_count = 1; // already at the cap, so the next tick is the capped one
        scheduler.add_scheduled_job(job, false).await.unwrap();

        let mut paused_on_disk = false;
        for _ in 0..40 {
            sleep(Duration::from_millis(100)).await;
            if jobs_on_disk(&storage_path)[0].paused {
                paused_on_disk = true;
                break;
            }
        }
        assert!(
            paused_on_disk,
            "the auto-pause never reached disk, so the loop resumes on the next daemon start"
        );
        assert_eq!(
            jobs_on_disk(&storage_path)[0].run_count,
            1,
            "a capped tick must not consume another run"
        );

        // The restart it has to survive.
        drop(scheduler);
        let restarted = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        assert!(restarted.list_scheduled_jobs().await[0].paused);
    }

    /// The cross-process lock. Two `Scheduler`s over one file is the shipped
    /// topology, and a read-modify-write that is not serialised loses the write
    /// that lands between another writer's read and its own rename.
    ///
    /// Concurrency is genuine — the writers run on a multi-thread runtime and
    /// each holds the lock across a real file read and write. Fails an
    /// implementation whose `persist_change` does not take `ScheduleFileLock`:
    /// with 16 racing edits, interleaved read-modify-writes drop rows.
    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn concurrent_writers_do_not_lose_each_others_rows() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        fs::write(&storage_path, "[]").unwrap();

        let mut writers = Vec::new();
        for n in 0..16 {
            let path = storage_path.clone();
            let source = temp_dir.path().join(format!("wf-{n}.yaml"));
            writers.push(tokio::spawn(async move {
                let job = dormant_job(&format!("job-{n}"), &source);
                persist_change(&path, move |list| {
                    // A real read-modify-write: read the list, think, then push.
                    let existing = list.len();
                    list.push(job);
                    assert_eq!(list.len(), existing + 1);
                    Ok(())
                })
                .await
                .unwrap();
            }));
        }
        for writer in writers {
            writer.await.unwrap();
        }

        let mut ids = ids_on_disk(&storage_path);
        ids.sort();
        let mut expected: Vec<String> = (0..16).map(|n| format!("job-{n}")).collect();
        expected.sort();
        assert_eq!(
            ids, expected,
            "a concurrent writer's row was lost: the read-modify-write is not serialised"
        );
    }

    /// The publish is atomic: a reader sees the old file or the new one, never a
    /// half-written one. `write_jobs_file` builds a complete temp file and
    /// renames it over the target.
    ///
    /// ⚠ Asserting only "the content is right afterwards" tests nothing — an
    /// in-place `fs::write` passes that, and so does a torn write once it
    /// finishes. What separates the two is the *mechanism*, so the assertion is
    /// on the mechanism: a rename replaces the directory entry, so the target's
    /// inode changes, while writing in place keeps it. That is Unix-only, hence
    /// the `cfg` — and the leftover check below runs everywhere, because a
    /// "publish" that copies and leaves the temp behind is its own bug.
    ///
    /// Fails an implementation that writes the target in place.
    #[test]
    fn the_publish_is_a_rename_over_a_complete_file() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = temp_dir.path().join("wf.yaml");
        let previous = vec![dormant_job("before", &workflow)];
        write_jobs_file(&storage_path, &previous).unwrap();

        #[cfg(unix)]
        let inode_before = {
            use std::os::unix::fs::MetadataExt as _;
            fs::metadata(&storage_path).unwrap().ino()
        };

        // Big enough that an in-place write of it is genuinely non-atomic.
        let next: Vec<ScheduledJob> = (0..200)
            .map(|n| dormant_job(&format!("after-{n}"), &workflow))
            .collect();
        write_jobs_file(&storage_path, &next).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let inode_after = fs::metadata(&storage_path).unwrap().ino();
            assert_ne!(
                inode_before, inode_after,
                "the schedule file was written in place: a concurrent reader can see it torn"
            );
        }

        assert_eq!(jobs_on_disk(&storage_path).len(), 200);
        let leftovers: Vec<_> = fs::read_dir(temp_dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "the temp file must be renamed, not copied and left: {leftovers:?}"
        );
    }

    /// Issue #148's cancel complaint. `kill_running_job` returned `Ok(())`
    /// whenever the cancel-token registry held nothing, and the route turned that
    /// into "Successfully killed running job" — a Stop button that reported
    /// success and cancelled nothing.
    ///
    /// Fails the implementation that ignored a missing token.
    #[tokio::test]
    async fn stopping_a_run_that_cannot_be_stopped_is_an_error() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = create_test_workflow(temp_dir.path(), "killable");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        scheduler
            .add_scheduled_job(dormant_job("killable", &workflow), false)
            .await
            .unwrap();

        // Not running at all: already an error, and still is.
        assert!(scheduler.kill_running_job("killable").await.is_err());

        // Marked running with no token — the state a crashed or foreign run
        // leaves behind, and the one that used to report success.
        {
            let mut jobs = scheduler.jobs.lock().await;
            jobs.get_mut("killable").unwrap().1.currently_running = true;
        }
        let error = scheduler
            .kill_running_job("killable")
            .await
            .expect_err("a cancel that cancelled nothing must not report success");
        assert!(
            error.to_string().contains("Nothing was cancelled"),
            "the caller has to be able to tell: {error}"
        );

        // With a token registered it really does cancel.
        let token = CancellationToken::new();
        register_running_task(&scheduler.running_tasks, "killable", token.clone());
        scheduler.kill_running_job("killable").await.unwrap();
        assert!(token.is_cancelled());
    }

    /// The cancel token and `currently_running` are published under two
    /// independent mutexes, so they have to be written under the SAME `jobs`
    /// lock or there is a window in which a run is visibly running and has no
    /// token to cancel — `kill_running_job`'s old silent `Ok(())`.
    ///
    /// A source-shape pin, because the window is a scheduling race a test cannot
    /// reliably hit. Fails the implementation that registered the token after
    /// the `jobs` guard was dropped.
    #[test]
    fn the_cancel_token_is_registered_under_the_lock_that_publishes_the_flag() {
        let source = include_str!("scheduler.rs");

        let claim = source
            .split("async fn claim_run_slot(")
            .nth(1)
            .and_then(|rest| rest.split("\n/// What [`claim_run_slot`]").next())
            .expect("claim_run_slot production body");
        assert!(
            claim.contains("register_running_task(running_tasks, job_id, token.clone())"),
            "claim_run_slot must register the token inside its own `jobs` lock"
        );

        let run_now = source
            .split("pub async fn run_now(&self, sched_id: &str)")
            .nth(1)
            .and_then(|rest| rest.split("pub async fn pause_schedule").next())
            .expect("run_now production body");
        let registered = run_now
            .find("register_running_task")
            .expect("run_now registers its cancel token");
        let guard_dropped = run_now
            .find("None => return Err(SchedulerError::JobNotFound(sched_id.to_string())),")
            .expect("the end of run_now's jobs-lock block");
        assert!(
            registered < guard_dropped,
            "run_now must register the token inside the `jobs` lock, not after it"
        );
    }

    /// The other half of the same fact: a finishing run retires its flag and its
    /// token together, after its file write, so a tick that fires during that
    /// write sees a run in progress instead of claiming the job and having its
    /// token removed by the finishing run's late unregister.
    ///
    /// Deterministic where the CI failure was not: the test holds the schedule
    /// file's lock, which freezes the completion inside its write. Fails the
    /// implementation that cleared `currently_running` before writing.
    #[tokio::test]
    async fn a_finishing_run_cannot_take_the_next_runs_token() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = create_test_workflow(temp_dir.path(), "racy");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        scheduler
            .add_scheduled_job(dormant_job("racy", &workflow), false)
            .await
            .unwrap();
        let claim = |token: &CancellationToken| {
            let token = token.clone();
            let (jobs, tasks) = (scheduler.jobs.clone(), scheduler.running_tasks.clone());
            async move { claim_run_slot(&jobs, &tasks, "racy", &token, Utc::now()).await }
        };

        let first = CancellationToken::new();
        assert!(matches!(claim(&first).await, RunSlot::Claimed(_)));

        let held = ScheduleFileLock::acquire(&storage_path).unwrap();
        let completion = {
            let (path, jobs, tasks) = (
                storage_path.clone(),
                scheduler.jobs.clone(),
                scheduler.running_tasks.clone(),
            );
            tokio::spawn(async move {
                let refused: Result<String> = Err(anyhow!("refused"));
                record_run_completion(&path, &jobs, &tasks, "racy", &refused, true).await
            })
        };
        sleep(Duration::from_millis(300)).await;

        let second = CancellationToken::new();
        assert!(
            matches!(claim(&second).await, RunSlot::Skipped),
            "a tick during the previous run's completion write must skip, not claim"
        );

        drop(held);
        assert!(completion.await.unwrap(), "the job is still in the file");

        assert!(matches!(claim(&second).await, RunSlot::Claimed(_)));
        scheduler.kill_running_job("racy").await.unwrap();
        assert!(second.is_cancelled(), "the new run's token survived");
        assert!(!first.is_cancelled());
    }

    /// The classifier is only worth anything if `execute_job` actually goes
    /// through it. A source-shape pin, because the alternative — ticking a real
    /// job — needs a real provider and writes into the developer's own session
    /// store (see the note above `privacy_c2_tests`).
    ///
    /// Fails the exact regression it guards: someone restoring the old
    /// `Ok(session.id)` tail.
    #[test]
    fn a_scheduled_run_never_reports_success_without_classifying_its_end() {
        let source = include_str!("scheduler.rs");
        let execute = source
            .split("async fn execute_job(")
            .nth(1)
            .and_then(|rest| rest.split("\n/// Why a scheduled run stopped").next())
            .expect("execute_job production body");

        let finish = execute
            .split("finish_scheduled_run(")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .expect("execute_job classifies the run's end");
        for signal in [
            "run_token.is_cancelled()",
            "agent.usage_limit_interrupted_reply()",
            "&conversation",
        ] {
            assert!(
                finish.contains(signal),
                "the run's outcome must be classified from {signal}: {finish}"
            );
        }
        assert!(
            !execute.contains("Ok(session.id)"),
            "a scheduled run must not return success straight from the session id"
        );
    }

    #[test]
    fn scheduled_stream_errors_remain_failures_after_event_collection() {
        let mut conversation = Conversation::default();
        let error = apply_scheduled_stream_item(
            &mut conversation,
            Err(anyhow::anyhow!("fixture scheduled stream failed")),
        )
        .expect_err("a failed agent stream must fail the scheduled run");
        assert!(error
            .to_string()
            .contains("fixture scheduled stream failed"));
    }

    /// A turn the agent aborted (here, the model call failed) ends its stream
    /// normally, after the "Ran into this error" message. Before this, the run
    /// was then classified a success: `last_error` cleared and, for Daily
    /// Meditation, the Chat Recall cursor advanced past a day nobody digested.
    #[test]
    fn an_aborted_turn_fails_the_scheduled_run() {
        let mut conversation = Conversation::default();
        apply_scheduled_stream_item(
            &mut conversation,
            Ok(AgentEvent::Message(Message::assistant().with_text(
                "Ran into this error: Request failed: error sending request for url \
                 (http://127.0.0.1:9/api/chat) (failed to connect to 127.0.0.1:9).",
            ))),
        )
        .unwrap();
        let error = apply_scheduled_stream_item(
            &mut conversation,
            Ok(AgentEvent::TurnAborted {
                code: crate::agents::turn_abort::TurnAbortCode::ProviderFailure {
                    kind: crate::providers::errors::ProviderErrorKind::Network,
                },
                message: "Request failed: failed to connect to 127.0.0.1:9".to_string(),
            }),
        )
        .expect_err("an aborted turn must fail the scheduled run");
        let error = error.to_string();
        assert!(
            error.contains("provider_failure")
                && error.contains("failed to connect to 127.0.0.1:9")
                && error.contains("cursor was not advanced"),
            "{error}"
        );
        // The person-facing explanation the agent wrote is still in the run's
        // transcript.
        assert_eq!(conversation.len(), 1);
    }

    #[test]
    fn failed_meditation_attempt_keeps_cursor_and_correlated_failure_then_recovers() {
        let temp_dir = tempdir().unwrap();
        let mut job = dormant_job("daily-meditation", &temp_dir.path().join("workflow.yaml"));
        let cursor = Utc::now() - chrono::Duration::days(1);
        job.last_run = Some(cursor);
        begin_attempt(&mut job, Utc::now());
        let attempt = job.last_attempt.as_mut().unwrap();
        attempt.provider = Some("ollama".to_string());
        attempt.model = Some("llama3.1:8b".to_string());
        attempt.session_id = Some("synthetic-failed-meditation".to_string());
        attempt.phase = "turn".to_string();
        let mut conversation = Conversation::default();
        let failure = apply_scheduled_stream_item(
            &mut conversation,
            Ok(AgentEvent::TurnAborted {
                code: crate::agents::turn_abort::TurnAbortCode::ToolLoop {
                    tool: "knowledge__kb_list_bases".to_string(),
                },
                message: "identical tool call stopped by repetition guard".to_string(),
            }),
        )
        .unwrap_err();
        RunCompletion::from_result(&Err(failure), Utc::now()).apply(&mut job);
        assert_eq!(job.last_run, Some(cursor));
        assert!(job.last_error.as_deref().unwrap().contains("tool_loop"));
        let restored: ScheduledJob =
            serde_json::from_value(serde_json::to_value(&job).unwrap()).unwrap();
        let attempt = restored.last_attempt.unwrap();
        assert_eq!(attempt.provider.as_deref(), Some("ollama"));
        assert_eq!(attempt.model.as_deref(), Some("llama3.1:8b"));
        assert_eq!(
            attempt.last_failed_session_id.as_deref(),
            Some("synthetic-failed-meditation")
        );
        assert_eq!(attempt.phase, "turn");
        assert_eq!(attempt.failure_kind.as_deref(), Some("tool_loop"));

        begin_attempt(&mut job, Utc::now());
        let completed = Utc::now();
        RunCompletion::from_result(&Ok("synthetic-recovered".to_string()), completed)
            .apply(&mut job);
        assert_eq!(job.last_run, Some(completed));
        assert!(job.last_error.is_none());
        let attempt = job.last_attempt.unwrap();
        assert_eq!(attempt.phase, "completed");
        assert_eq!(
            attempt.last_failed_session_id.as_deref(),
            Some("synthetic-failed-meditation")
        );
    }

    #[test]
    fn meditation_prompt_uses_the_last_successful_run_as_its_recall_cursor() {
        let cursor = chrono::DateTime::parse_from_rfc3339("2026-08-28T10:11:12Z")
            .unwrap()
            .with_timezone(&Utc);
        let workflow = Workflow::builder()
            .title("Meditation")
            .description("test")
            .instructions("Update Soul")
            .build()
            .unwrap();
        let job = ScheduledJob {
            id: crate::knowledge::soul::MEDITATION_SCHEDULE_ID.to_string(),
            source: String::new(),
            cron: crate::knowledge::soul::MEDITATION_CRON.to_string(),
            last_run: Some(cursor),
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 1,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        };
        let prompt = scheduled_prompt(&job, &workflow);
        assert!(prompt.contains("2026-08-28T10:11:12+00:00"), "{prompt}");
        assert!(
            prompt.contains("last successful Meditation run"),
            "{prompt}"
        );
        assert!(prompt.contains("Scheduled job:"), "{prompt}");
    }

    /// Two `Scheduler`s over one file: the daemon, started first and holding
    /// nothing, and a second process — the CLI — that adds a job to the file.
    async fn daemon_and_cli(temp_dir: &Path) -> (PathBuf, Arc<Scheduler>, Arc<Scheduler>) {
        let storage_path = temp_dir.join("schedule.json");
        let session_manager = || Arc::new(SessionManager::new(temp_dir.to_path_buf()));
        let daemon = Scheduler::new(storage_path.clone(), session_manager())
            .await
            .unwrap();
        let cli = Scheduler::new(storage_path.clone(), session_manager())
            .await
            .unwrap();
        (storage_path, daemon, cli)
    }

    fn ids(jobs: Vec<ScheduledJob>) -> Vec<String> {
        let mut ids: Vec<String> = jobs.into_iter().map(|job| job.id).collect();
        ids.sort();
        ids
    }

    /// QA 2026-09-10, F2, measured: `biorouter schedule add` wrote a fourth job
    /// to `schedule.json` while the desktop app ran, and `/schedule/list`,
    /// `manage_schedule list` and the Scheduler page all showed three. The
    /// daemon's map was filled once, at construction, and #140's reconcile only
    /// ever REMOVED what the file had lost.
    ///
    /// Fails the shipped scheduler: the daemon lists nothing.
    #[tokio::test]
    async fn a_job_another_process_adds_is_listed_here() {
        let temp_dir = tempdir().unwrap();
        let (storage_path, daemon, cli) = daemon_and_cli(temp_dir.path()).await;
        let workflow = create_test_workflow(temp_dir.path(), "qaf_run2_workflow");
        cli.add_scheduled_job(dormant_job("qaf-run2-workflow", &workflow), false)
            .await
            .unwrap();
        assert_eq!(
            ids_on_disk(&storage_path),
            vec!["qaf-run2-workflow".to_string()],
            "precondition: the other process's job reached the file"
        );

        assert_eq!(
            ids(daemon.list_scheduled_jobs().await),
            ids_on_disk(&storage_path),
            "the daemon's list must agree with the file it serves"
        );
    }

    /// The same measurement's second half: `manage_schedule delete` could not
    /// remove the CLI's job, "because the daemon cannot see it" — it took a
    /// second CLI call. A delete by id is the one call that never lists first
    /// (`DELETE /schedule/delete/{id}` goes straight to the scheduler), so it
    /// has to find a job this process has not heard of on its own.
    ///
    /// Fails the shipped scheduler with `JobNotFound`.
    #[tokio::test]
    async fn a_job_another_process_adds_can_be_deleted_here_by_id() {
        let temp_dir = tempdir().unwrap();
        let (storage_path, daemon, cli) = daemon_and_cli(temp_dir.path()).await;
        let workflow = create_test_workflow(temp_dir.path(), "cli_added");
        cli.add_scheduled_job(dormant_job("cli-added", &workflow), false)
            .await
            .unwrap();

        daemon
            .remove_scheduled_job("cli-added", false)
            .await
            .expect("a job in the file must be deletable through the daemon");
        assert!(ids_on_disk(&storage_path).is_empty());
        assert!(daemon.list_scheduled_jobs().await.is_empty());
    }

    /// A row this process will not schedule — its workflow file is gone, so it
    /// is never adopted, exactly as it was never loaded — is still a row in the
    /// file. Deleting it is the one way to clear it without an editor.
    ///
    /// Fails the shipped scheduler with `JobNotFound`.
    #[tokio::test]
    async fn a_row_that_cannot_be_scheduled_can_still_be_deleted() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let gone = temp_dir.path().join("deleted-workflow.yaml");
        fs::write(
            &storage_path,
            serde_json::to_string(&vec![dormant_job("orphan", &gone)]).unwrap(),
        )
        .unwrap();
        let daemon = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        assert!(
            daemon.list_scheduled_jobs().await.is_empty(),
            "a job whose workflow is missing is not scheduled"
        );

        daemon
            .remove_scheduled_job("orphan", true)
            .await
            .expect("the row is in the file, so deleting it is not `JobNotFound`");
        assert!(ids_on_disk(&storage_path).is_empty());
        assert!(matches!(
            daemon.remove_scheduled_job("orphan", true).await,
            Err(SchedulerError::JobNotFound(_))
        ));
    }

    /// Adoption is not only of new ids. A job both processes hold can be paused
    /// or re-timed by the other one — a terminal session's `/schedule pause`
    /// writes the file — and the daemon kept listing it, and FIRING it, on the
    /// old terms: a schedule the user paused ran anyway.
    ///
    /// Fails the shipped scheduler: the daemon still reports it unpaused and on
    /// its old cron.
    #[tokio::test]
    async fn a_job_changed_by_another_process_takes_the_files_terms_here() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let session_manager = || Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let workflow = create_test_workflow(temp_dir.path(), "shared");
        let daemon = Scheduler::new(storage_path.clone(), session_manager())
            .await
            .unwrap();
        daemon
            .add_scheduled_job(dormant_job("shared", &workflow), false)
            .await
            .unwrap();
        // The other process starts after the job exists, so it loads it.
        let other = Scheduler::new(storage_path.clone(), session_manager())
            .await
            .unwrap();

        other.pause_schedule("shared").await.unwrap();
        persist_change(&storage_path, |list| {
            assert!(edit_job(list, "shared", |job| job.cron = "0 0 9 * * *".to_string()));
            Ok(())
        })
        .await
        .unwrap();

        let held = daemon.list_scheduled_jobs().await;
        assert_eq!(held.len(), 1, "{held:?}");
        assert!(held[0].paused, "a pause made elsewhere must hold here too");
        assert_eq!(
            held[0].cron, "0 0 9 * * *",
            "a schedule re-timed elsewhere must be re-timed here"
        );
    }

    /// The error of a schedule list that does not parse is on many of the log's lines.
    #[test]
    fn a_schedule_list_that_does_not_parse_is_reported_by_its_place() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        fs::write(&storage_path, r#"[{"id": 1, "source": "zebraword"}]"#).unwrap();
        let refused = crate::test_tracing::unmarked(&[], || read_jobs_file(&storage_path));
        let error = refused.unwrap_err().to_string();
        assert!(error.contains("at line 1 column 9"), "{error}");
        assert!(!error.contains("zebraword"), "{error}");

        let parsed = serde_json::from_str::<ScheduledJob>("\"zebraword\"").unwrap_err();
        let error = SchedulerError::from(parsed).to_string();
        assert!(!error.contains("zebraword"), "{error}");
    }
}

/// Issue #56, Task 24 (§9.3 C2 / R5): a scheduled job created from a private
/// chat.
///
/// ⚠ SCOPE, because the plan's sketch of the first test reads
/// `tick(&job).await` and this one does not. `execute_job` builds its agent with
/// `Agent::new()`, whose session manager is the process-wide
/// `SessionManager::instance()` — the ONE store this whole test binary shares
/// (a throwaway root, pinned by `crate::test_sandbox`, but shared) — and then
/// drives a real `Agent::reply` against a real provider built
/// from the registry (`versa_azure` needs a UCSF credential). A unit test cannot
/// tick a job without writing sessions into the user's own history and calling a
/// paid endpoint. What it CAN do, and what C2 is actually about, is the two
/// steps that used to be wrong: which provider a run resolves, and whether
/// binding it to the fresh `Scheduled` row is admitted by Gate A.
#[cfg(test)]
mod privacy_c2_tests {
    use super::*;
    use crate::agents::AgentConfig as BioRouterAgentConfig;
    use crate::config::permission::PermissionManager;
    use crate::config::BioRouterMode;
    use crate::conversation::message::Message as ConversationMessage;
    use crate::model::ModelConfig;
    use crate::privacy::{ProviderTier, SessionClassification};
    use crate::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
    use crate::providers::errors::ProviderError;
    use crate::session::session_manager::SessionType;
    use async_trait::async_trait;
    use rmcp::model::Tool;
    use std::path::PathBuf;
    use tempfile::tempdir;

    /// A real `Provider` whose only interesting property is its tier — the same
    /// fixture shape `agents::agent::gate_a_bind_tests` uses, and for the same
    /// reason: the gates read `tier()`, `get_name()` and `get_model_config()`
    /// and nothing here ever completes a turn.
    struct TieredProvider {
        name: &'static str,
        model: &'static str,
        tier: ProviderTier,
    }

    #[async_trait]
    impl Provider for TieredProvider {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::new("tiered", "Tiered", "", "tiered-model", vec![], "", vec![])
        }

        fn get_name(&self) -> &str {
            self.name
        }

        fn tier(&self) -> ProviderTier {
            self.tier
        }

        async fn complete_with_model(
            &self,
            _model_config: &ModelConfig,
            _system: &str,
            _messages: &[ConversationMessage],
            _tools: &[Tool],
        ) -> Result<(ConversationMessage, ProviderUsage), ProviderError> {
            Ok((
                ConversationMessage::assistant().with_text("ok"),
                ProviderUsage::new(self.model.to_string(), Usage::default()),
            ))
        }

        fn get_model_config(&self) -> ModelConfig {
            ModelConfig::new_or_fail(self.model)
        }
    }

    fn versa_azure() -> Arc<dyn Provider> {
        Arc::new(TieredProvider {
            name: "versa_azure",
            model: "gpt-5.5",
            tier: ProviderTier::Private,
        })
    }

    /// A job with only the fields these tests care about set.
    fn job_named(id: &str, source: &str, cron: &str) -> ScheduledJob {
        ScheduledJob {
            id: id.to_string(),
            source: source.to_string(),
            cron: cron.to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        }
    }

    /// An agent over `session_manager`, so a test can bind a provider to a row
    /// the way production does — through Gate A — instead of hand-writing the
    /// columns and asserting against its own fixture.
    fn agent_over(session_manager: Arc<SessionManager>, dir: &Path) -> Agent {
        Agent::with_config(BioRouterAgentConfig::new(
            session_manager,
            Arc::new(PermissionManager::new(dir.to_path_buf())),
            None,
            BioRouterMode::Auto,
        ))
    }

    #[tokio::test]
    async fn a_scheduled_job_from_a_private_session_still_runs() {
        let temp_dir = tempdir().unwrap();
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let agent = agent_over(session_manager.clone(), temp_dir.path());

        // The creating chat: on a private model, and ratcheted private by the
        // turn that ran there.
        let creator = session_manager
            .create_session(PathBuf::from("."), "creator".to_string(), SessionType::User)
            .await
            .unwrap();
        agent
            .update_provider(versa_azure(), &creator.id)
            .await
            .unwrap();
        session_manager
            .update(&creator.id)
            .raise_privacy(SessionClassification::Private, "turn:versa_azure")
            .apply()
            .await
            .unwrap();

        let mut job = job_named("loop-abc", "/does/not/matter.yaml", "0 0 0 1 1 *");
        job.creator_session_id = Some(creator.id.clone());

        // 1. The run resolves the creating chat's model, not the global default.
        let (provider_name, model_config, source) =
            resolve_scheduled_provider(&job, session_manager.as_ref())
                .await
                .unwrap();
        assert_eq!(provider_name, "versa_azure");
        assert_eq!(model_config.model_name, "gpt-5.5");
        assert_eq!(source, RunModelSource::CreatorChat);

        // 2. ...and that name really is a private provider, so the bind below is
        //    not passing for the wrong reason. This is the registry's own
        //    metadata — the same value every UI surface reads.
        let registry_tier = crate::providers::providers()
            .await
            .into_iter()
            .find(|(metadata, _)| metadata.name == provider_name)
            .map(|(metadata, _)| metadata.tier)
            .unwrap_or_default();
        assert_eq!(
            registry_tier,
            ProviderTier::Private,
            "{provider_name} must be a private provider for this test to mean anything"
        );

        // 3. Binding it to the run's fresh `Scheduled` session is admitted. This
        //    is the step that used to fail forever, once the row a scheduled run
        //    is born with carries its creator's classification.
        let run_session = session_manager
            .create_session(
                PathBuf::from("."),
                format!("Scheduled job: {}", job.id),
                SessionType::Scheduled,
            )
            .await
            .unwrap();
        session_manager
            .update(&run_session.id)
            .raise_privacy(SessionClassification::Private, "scheduled:creator")
            .apply()
            .await
            .unwrap();
        let bind = agent.update_provider(versa_azure(), &run_session.id).await;
        assert!(bind.is_ok(), "{bind:?}");

        let row = session_manager
            .get_session(&run_session.id, false)
            .await
            .unwrap();
        assert_eq!(row.provider_name.as_deref(), Some("versa_azure"));
    }

    #[tokio::test]
    async fn a_job_with_no_creating_chat_is_unchanged() {
        // The fallback is the whole of the old behaviour, so a workflow
        // scheduled from the CLI or the schedules route must not start
        // depending on a session that does not exist. Asserted through a
        // creator id that names NO row — the shape a deleted chat leaves — so
        // the assertion does not depend on what this machine's config.yaml says
        // the global provider is.
        let temp_dir = tempdir().unwrap();
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));

        let mut job = job_named("orphan", "/does/not/matter.yaml", "0 0 0 1 1 *");
        job.creator_session_id = Some("no-such-session".to_string());
        let from_missing = resolve_scheduled_provider(&job, session_manager.as_ref()).await;

        job.creator_session_id = None;
        let from_global = resolve_scheduled_provider(&job, session_manager.as_ref()).await;

        match (from_missing, from_global) {
            (Ok((a, _, _)), Ok((b, _, _))) => assert_eq!(a, b),
            (Err(_), Err(_)) => {}
            (a, b) => {
                panic!("a missing creator must fall back to the global default: {a:?} vs {b:?}")
            }
        }
    }

    #[tokio::test]
    async fn a_failed_run_leaves_a_job_level_error_on_the_schedule() {
        // The other half of C2: a repeating job that fails every tick used to
        // leave nothing but a log line, and a fresh session per run means there
        // is no chat to carry the error either.
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let session_manager = Arc::new(SessionManager::new(temp_dir.path().to_path_buf()));
        let scheduler = Scheduler::new(storage_path, session_manager).await.unwrap();

        // A cron that will not fire during the test, so the only run is the
        // explicit one below, and a source that does not exist so the run fails
        // before it can reach a provider or the real session store.
        let job = job_named(
            "broken",
            &temp_dir.path().join("gone.yaml").to_string_lossy(),
            "0 0 0 1 1 *",
        );
        scheduler.add_scheduled_job(job, false).await.unwrap();

        assert!(scheduler.run_now("broken").await.is_err());

        let jobs = scheduler.list_scheduled_jobs().await;
        assert!(
            jobs[0].last_error.is_some(),
            "a failed run must leave a job-level error the schedules UI can show"
        );
    }
}

/// The daemon's watch on the schedule file (QA 2026-09-10, F2).
///
/// Its own module because it is the one F2 test that needs a hook the shipped
/// scheduler did not have, and the fail-before run for the rest of the F2 tests
/// swaps in the old production code with this module left out.
#[cfg(test)]
mod file_watch_tests {
    use super::*;
    use tempfile::tempdir;
    use tokio::time::{sleep, Duration};

    /// A job another process adds must FIRE, not merely be listed. Listing is
    /// not something the daemon can wait for: nobody may open the Scheduler page
    /// before 02:00. So nothing here lists — the only thing that can find the
    /// job is the watcher.
    ///
    /// The job is born at its run cap (`max_runs: Some(0)`), so its first tick
    /// runs no agent: it auto-pauses and publishes `paused: true` to the file.
    /// That write is the proof a tick of THIS daemon fired for a job only the
    /// file knew about, observed without asking the daemon anything.
    #[serial_test::serial]
    #[tokio::test(flavor = "current_thread")]
    async fn a_job_another_process_adds_fires_without_anyone_listing() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let workflow = temp_dir.path().join("added-elsewhere.yaml");
        fs::write(&workflow, "prompt: test\n").unwrap();

        let daemon = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let _watch =
            daemon.spawn_file_watcher_every(Duration::from_millis(50), Duration::from_secs(30));

        // Another process's write — and, deliberately, a SYNCHRONOUS one, made
        // before this test first yields. On this current-thread runtime the
        // watcher task cannot run until then, so the write lands before its
        // first poll every time: the ordering that a watcher taking its baseline
        // stamp at startup would swallow as "already seen" (it did, once in six
        // runs, before the first poll was made to always sync).
        let job = ScheduledJob {
            id: "added-elsewhere".to_string(),
            source: workflow.to_string_lossy().into_owned(),
            cron: "* * * * * *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: Some(0),
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: Some(false),
            armed_with_private_reach: None,
            accepted_public_model: None,
        };
        write_jobs_file(&storage_path, &[job]).unwrap();

        let mut fired = false;
        for _ in 0..80 {
            sleep(Duration::from_millis(100)).await;
            let on_disk: Vec<ScheduledJob> =
                serde_json::from_str(&fs::read_to_string(&storage_path).unwrap()).unwrap();
            if on_disk
                .iter()
                .any(|job| job.id == "added-elsewhere" && job.paused)
            {
                fired = true;
                break;
            }
        }
        assert!(
            fired,
            "a job only the file knew about never fired in this daemon: it would never run"
        );
    }

    /// The watcher belongs to the scheduler it watches: once that is gone, the
    /// task ends rather than polling a file nobody is scheduling from.
    #[tokio::test]
    async fn the_watch_ends_with_its_scheduler() {
        let temp_dir = tempdir().unwrap();
        let daemon = Scheduler::new(
            temp_dir.path().join("schedule.json"),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let watch =
            daemon.spawn_file_watcher_every(Duration::from_millis(20), Duration::from_secs(30));
        drop(daemon);
        tokio::time::timeout(Duration::from_secs(5), watch)
            .await
            .expect("the watch must end once its scheduler is dropped")
            .unwrap();
    }
}

/// Issue #56: a scheduled run is held to the standing of the request that armed
/// it (`ScheduledJob::armed_with_private_reach`).
#[cfg(test)]
mod armed_standing_tests {
    use super::*;
    use tempfile::tempdir;

    fn create_test_workflow(dir: &Path, name: &str) -> PathBuf {
        let workflow_path = dir.join(format!("{name}.yaml"));
        fs::write(&workflow_path, "prompt: test\n").unwrap();
        workflow_path
    }

    /// A job whose cron will not fire during a test.
    fn dormant_job(id: &str, source: &Path) -> ScheduledJob {
        ScheduledJob {
            id: id.to_string(),
            source: source.to_string_lossy().into_owned(),
            cron: "0 0 0 1 1 *".to_string(),
            last_run: None,
            currently_running: false,
            paused: false,
            current_session_id: None,
            process_start_time: None,
            run_count: 0,
            max_runs: None,
            creator_session_id: None,
            last_error: None,
            last_attempt: None,
            owns_source: None,
            armed_with_private_reach: None,
            accepted_public_model: None,
        }
    }

    fn jobs_on_disk(storage_path: &Path) -> Vec<ScheduledJob> {
        serde_json::from_str(&fs::read_to_string(storage_path).unwrap()).unwrap()
    }

    // ── Issue #56: a run is held to the standing of the request that armed it ──

    /// Every corner of the run-time rule, as a table written out rather than
    /// derived. Two kinds of cell refuse, and only on a private model with tiers
    /// on: a public-only arming request (whatever the model's source), and — the
    /// cell independent QA found open on 2026-09-14 — a schedule nobody with
    /// private reach armed whose creator chat is gone, so the private default is
    /// standing in for that chat's model. Everything else runs as it always has.
    #[test]
    fn a_run_is_refused_only_where_nobody_with_private_reach_chose_its_private_model() {
        use crate::privacy::ProviderTier::{Private, Public};
        use RunModelSource::{ConfiguredDefault, CreatorChat, DefaultInPlaceOfCreator};
        const REACH: Option<&str> = Some(SCHEDULED_RUN_NEEDS_PRIVATE_REACH);
        const GONE: Option<&str> = Some(SCHEDULED_RUN_CREATOR_GONE);
        // (standing, source, answer on a PRIVATE model with tiers on)
        let table: [(Option<bool>, RunModelSource, Option<&str>); 9] = [
            (Some(true), CreatorChat, None),
            (Some(true), ConfiguredDefault, None),
            (Some(true), DefaultInPlaceOfCreator, None),
            (Some(false), CreatorChat, REACH),
            (Some(false), ConfiguredDefault, REACH),
            (Some(false), DefaultInPlaceOfCreator, REACH),
            (None, CreatorChat, None),
            (None, ConfiguredDefault, None),
            (None, DefaultInPlaceOfCreator, GONE),
        ];
        for (armed, source, on_private) in table {
            for enforced in [true, false] {
                for tier in [Private, Public] {
                    let want = if enforced && tier == Private {
                        on_private
                    } else {
                        None
                    };
                    assert_eq!(
                        scheduled_run_refusal(enforced, armed, source, tier),
                        want,
                        "enforced={enforced} armed={armed:?} source={source:?} tier={tier:?}"
                    );
                }
            }
        }
    }

    /// Which source each shape of creator gives, read through the one mapping
    /// the run uses. A chat that is gone and a chat that records no model both
    /// hand the run to the default in that chat's place; only a schedule that
    /// names no chat takes the default as its own.
    #[tokio::test]
    async fn a_creator_that_no_longer_gives_a_model_is_a_default_in_its_place() {
        let temp_dir = tempdir().unwrap();
        let session_manager = SessionManager::new(temp_dir.path().to_path_buf());
        let bound = session_manager
            .create_session(
                PathBuf::from("."),
                "bound creator".to_string(),
                crate::session::session_manager::SessionType::User,
            )
            .await
            .unwrap();
        session_manager
            .update(&bound.id)
            .provider_name("openai")
            .model_config(crate::model::ModelConfig::new_or_fail("gpt-4o"))
            .apply()
            .await
            .unwrap();
        let unbound = session_manager
            .create_session(
                PathBuf::from("."),
                "creator with no model".to_string(),
                crate::session::session_manager::SessionType::User,
            )
            .await
            .unwrap();
        let deleted = session_manager
            .create_session(
                PathBuf::from("."),
                "deleted creator".to_string(),
                crate::session::session_manager::SessionType::User,
            )
            .await
            .unwrap();
        session_manager
            .update(&deleted.id)
            .provider_name("openai")
            .model_config(crate::model::ModelConfig::new_or_fail("gpt-4o"))
            .apply()
            .await
            .unwrap();

        let source_for = |creator: Option<&str>| {
            let mut job = dormant_job("source-probe", Path::new("/does/not/matter.yaml"));
            job.creator_session_id = creator.map(str::to_owned);
            job
        };
        let job = source_for(Some(&deleted.id));
        assert_eq!(
            creator_binding(&job, &session_manager).await.source(),
            RunModelSource::CreatorChat,
            "precondition: the creator resolves before it is deleted"
        );
        session_manager.delete_session(&deleted.id).await.unwrap();

        for (creator, want) in [
            (None, RunModelSource::ConfiguredDefault),
            (Some(bound.id.as_str()), RunModelSource::CreatorChat),
            (
                Some(unbound.id.as_str()),
                RunModelSource::DefaultInPlaceOfCreator,
            ),
            (
                Some(deleted.id.as_str()),
                RunModelSource::DefaultInPlaceOfCreator,
            ),
            (
                Some("20000101_999"),
                RunModelSource::DefaultInPlaceOfCreator,
            ),
        ] {
            let job = source_for(creator);
            assert_eq!(
                creator_binding(&job, &session_manager).await.source(),
                want,
                "creator {creator:?}"
            );
        }
    }

    /// The refusals land in `last_error`, which `GET /schedule/list` shows to
    /// any holder of the daemon secret, so they name nothing.
    #[test]
    fn the_scheduled_run_refusal_names_no_model_chat_or_schedule() {
        for text in [
            SCHEDULED_RUN_NEEDS_PRIVATE_REACH,
            SCHEDULED_RUN_CREATOR_GONE,
            SCHEDULED_RUN_PRIVATE_WORK,
        ] {
            let text = text.to_lowercase();
            // Fixed text with no placeholder, and no provider's name in it.
            for leak in [
                "versa",
                "azure",
                "anthropic",
                "openai",
                "ollama",
                "llama",
                "{",
                "}",
            ] {
                assert!(!text.contains(leak), "the refusal names {leak:?}: {text}");
            }
            assert!(text.contains("nothing was run"), "{text}");
        }
        assert_ne!(
            SCHEDULED_RUN_NEEDS_PRIVATE_REACH, SCHEDULED_RUN_CREATOR_GONE,
            "the two refusals say different things about why"
        );
    }

    /// The record each mutation leaves, read back from the FILE — a run reads
    /// the row the file holds, after syncing with it — and from this process's
    /// map.
    #[tokio::test]
    async fn the_armed_mutations_record_their_standing_and_every_other_writer_keeps_it() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let workflow = create_test_workflow(temp_dir.path(), "armed-probe");
        scheduler
            .add_scheduled_job(dormant_job("armed", &workflow), false)
            .await
            .unwrap();

        let on_disk = |path: &Path| {
            jobs_on_disk(path)
                .into_iter()
                .find(|job| job.id == "armed")
                .map(|job| (job.armed_with_private_reach, job.cron, job.paused))
        };
        async fn in_memory(scheduler: &Scheduler) -> Option<Option<bool>> {
            scheduler
                .jobs
                .lock()
                .await
                .get("armed")
                .map(|(_, job)| job.armed_with_private_reach)
        }
        const DORMANT: &str = "0 0 0 1 1 *";
        const OTHER: &str = "0 0 0 2 1 *";

        assert_eq!(on_disk(&storage_path), Some((None, DORMANT.into(), false)));

        // Re-saving the SAME time records the standing: "re-save it" is the
        // remedy the refusal offers, and the Schedules editor sends the time the
        // schedule already had.
        scheduler
            .update_schedule_armed("armed", DORMANT.into(), Some(false))
            .await
            .unwrap();
        assert_eq!(
            on_disk(&storage_path),
            Some((Some(false), DORMANT.into(), false))
        );
        assert_eq!(in_memory(&scheduler).await, Some(Some(false)));

        // The unarmed spellings — `manage_schedule`, `/loop`, the CLI with no
        // daemon — change what they change and leave the record alone.
        scheduler
            .update_schedule("armed", OTHER.into())
            .await
            .unwrap();
        scheduler.pause_schedule("armed").await.unwrap();
        assert_eq!(
            on_disk(&storage_path),
            Some((Some(false), OTHER.into(), true))
        );
        scheduler.unpause_schedule("armed").await.unwrap();
        assert_eq!(
            on_disk(&storage_path),
            Some((Some(false), OTHER.into(), false))
        );

        // A resume is an arming, published in the same write as `paused`.
        scheduler.pause_schedule("armed").await.unwrap();
        scheduler
            .unpause_schedule_armed("armed", Some(true))
            .await
            .unwrap();
        assert_eq!(
            on_disk(&storage_path),
            Some((Some(true), OTHER.into(), false))
        );
        assert_eq!(in_memory(&scheduler).await, Some(Some(true)));

        // A pause is not an arming, and never downgrades or upgrades.
        scheduler.pause_schedule("armed").await.unwrap();
        assert_eq!(
            on_disk(&storage_path),
            Some((Some(true), OTHER.into(), true))
        );
        scheduler.unpause_schedule("armed").await.unwrap();

        // A re-time that moves the cron records too, in the same write.
        scheduler
            .update_schedule_armed("armed", DORMANT.into(), Some(false))
            .await
            .unwrap();
        assert_eq!(
            on_disk(&storage_path),
            Some((Some(false), DORMANT.into(), false))
        );

        // `/workflows/schedule` on a workflow that already has this schedule is
        // a re-time of it.
        scheduler
            .schedule_workflow_armed(workflow.clone(), Some(OTHER.into()), Some(true))
            .await
            .unwrap();
        assert_eq!(
            on_disk(&storage_path),
            Some((Some(true), OTHER.into(), false))
        );

        // …and on a workflow with none, an add that carries it.
        let fresh = create_test_workflow(temp_dir.path(), "armed-fresh");
        scheduler
            .schedule_workflow_armed(fresh.clone(), Some(DORMANT.into()), Some(false))
            .await
            .unwrap();
        let added = jobs_on_disk(&storage_path)
            .into_iter()
            .find(|job| job.source == fresh.to_string_lossy())
            .expect("the workflow was scheduled");
        assert_eq!(added.armed_with_private_reach, Some(false));

        // "Run now" holds ONE run to its caller's standing and records nothing:
        // the run fails fast on a missing workflow file, and the row keeps the
        // standing its last arming left.
        let gone = dormant_job("run-now-armed", &temp_dir.path().join("gone.yaml"));
        scheduler.add_scheduled_job(gone, false).await.unwrap();
        scheduler
            .update_schedule_armed("run-now-armed", OTHER.into(), Some(false))
            .await
            .unwrap();
        let _ = scheduler.run_now_armed("run-now-armed", Some(true)).await;
        let row = jobs_on_disk(&storage_path)
            .into_iter()
            .find(|job| job.id == "run-now-armed")
            .unwrap();
        assert_eq!(
            row.armed_with_private_reach,
            Some(false),
            "a run-now changed the schedule's own standing"
        );
    }

    /// A time the engine refuses is refused before anything changes: the schedule keeps
    /// its time, its record, its row in the file and, above all, its timer.
    #[tokio::test]
    async fn a_refused_time_leaves_the_schedule_and_its_timer_as_they_were() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let scheduler = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let workflow = create_test_workflow(temp_dir.path(), "refused-time");
        scheduler
            .add_scheduled_job(dormant_job("kept", &workflow), false)
            .await
            .unwrap();
        let held = || async {
            let jobs = scheduler.jobs.lock().await;
            let (uuid, job) = jobs.get("kept").expect("the schedule is still held");
            (*uuid, job.cron.clone(), job.armed_with_private_reach)
        };
        let next_tick = |uuid| {
            let mut timers = scheduler.tokio_scheduler.clone();
            async move { timers.next_tick_for_job(uuid).await.ok().flatten() }
        };
        let before = held().await;
        let file_before = fs::read_to_string(&storage_path).unwrap();
        assert!(next_tick(before.0).await.is_some());

        for refused in ["not a time", "99 99 99 99 99 *"] {
            let answer = scheduler
                .update_schedule_armed("kept", refused.into(), Some(true))
                .await;
            assert!(
                matches!(answer, Err(SchedulerError::CronParseError(_))),
                "{refused}: {answer:?}"
            );
            assert_eq!(held().await, before, "{refused}");
            assert!(next_tick(before.0).await.is_some(), "{refused}: no timer");
            assert_eq!(fs::read_to_string(&storage_path).unwrap(), file_before);
        }

        // One it takes replaces the timer: the new one is there and the old one is gone.
        scheduler
            .update_schedule_armed("kept", "0 0 0 2 1 *".into(), Some(true))
            .await
            .unwrap();
        let after = held().await;
        assert_eq!((after.1.as_str(), after.2), ("0 0 0 2 1 *", Some(true)));
        assert_ne!(after.0, before.0);
        assert!(next_tick(after.0).await.is_some());
        assert!(next_tick(before.0).await.is_none());
    }

    /// The trait object is what the routes hold (`AppState::scheduler()` is an
    /// `Arc<dyn SchedulerTrait>`), and the trait's `_armed` methods DEFAULT to
    /// dropping the standing. So the record has to arrive through the trait,
    /// not only through the inherent methods the test above calls.
    #[tokio::test]
    async fn the_scheduler_records_the_standing_through_its_trait_object() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let scheduler: Arc<dyn SchedulerTrait> = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let workflow = create_test_workflow(temp_dir.path(), "trait-armed");
        scheduler
            .add_scheduled_job(dormant_job("trait-armed", &workflow), false)
            .await
            .unwrap();
        let standing = |path: &Path| {
            jobs_on_disk(path)
                .into_iter()
                .find(|job| job.id == "trait-armed")
                .and_then(|job| job.armed_with_private_reach)
        };

        scheduler
            .update_schedule_armed("trait-armed", "0 0 0 1 1 *".into(), Some(false))
            .await
            .unwrap();
        assert_eq!(
            standing(&storage_path),
            Some(false),
            "update_schedule_armed"
        );
        scheduler
            .unpause_schedule_armed("trait-armed", Some(true))
            .await
            .unwrap();
        assert_eq!(
            standing(&storage_path),
            Some(true),
            "unpause_schedule_armed"
        );
        scheduler
            .schedule_workflow_armed(workflow, Some("0 0 0 2 1 *".into()), Some(false))
            .await
            .unwrap();
        assert_eq!(
            standing(&storage_path),
            Some(false),
            "schedule_workflow_armed"
        );
    }

    /// The person's decision is recorded through the trait object too, and only on
    /// a schedule whose last run was refused and whose next one would be.
    #[tokio::test]
    async fn the_scheduler_records_the_persons_decision_through_its_trait_object() {
        let temp_dir = tempdir().unwrap();
        let storage_path = temp_dir.path().join("schedule.json");
        let scheduler: Arc<dyn SchedulerTrait> = Scheduler::new(
            storage_path.clone(),
            Arc::new(SessionManager::new(temp_dir.path().to_path_buf())),
        )
        .await
        .unwrap();
        let workflow = create_test_workflow(temp_dir.path(), "trait-accepted");
        for (id, refused, provider, recorded) in [
            ("nothing-was-refused", false, "anthropic", None),
            ("a-private-default", true, "versa_azure", None),
            ("a-public-default", true, "anthropic", Some(true)),
        ] {
            let mut job = dormant_job(id, &workflow);
            job.creator_session_id = Some("20000101_1".to_string());
            job.armed_with_private_reach = Some(true);
            job.last_error = refused.then(|| SCHEDULED_RUN_PRIVATE_WORK.to_string());
            scheduler.add_scheduled_job(job, false).await.unwrap();
            crate::config::with_config_overrides(
                HashMap::from([
                    ("BIOROUTER_PROVIDER".to_string(), provider.to_string()),
                    ("BIOROUTER_MODEL".to_string(), "probe-model".to_string()),
                ]),
                scheduler.accept_public_model(id),
            )
            .await
            .unwrap();
            let stored = jobs_on_disk(&storage_path);
            let job = stored.iter().find(|job| job.id == id).unwrap();
            assert_eq!(job.accepted_public_model, recorded, "{id}");
            assert_eq!(job.last_error, None, "{id}");
        }
        scheduler.accept_public_model("no-such-job").await.unwrap();
    }

    /// Where the run asks, which no behavioural test here can see: a run that
    /// gets as far as a provider needs credentials a unit test does not have.
    /// Both questions must be asked before the run adds an extension, makes its
    /// chat or binds its model — the first before it constructs a provider at
    /// all. `tests/schedule_write_reach.rs` drives the refusal itself.
    #[test]
    fn a_scheduled_run_asks_its_standing_before_it_builds_anything() {
        let body = include_str!("scheduler.rs")
            .split("\nasync fn execute_job(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn classify_scheduled_run(").next())
            .expect("could not find execute_job");
        let asks: Vec<usize> = body
            .match_indices("scheduled_run_refusal(")
            .map(|(at, _)| at)
            .collect();
        assert_eq!(
            asks.len(),
            2,
            "execute_job asks the declared tier and the instance's"
        );
        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("`{needle}` is no longer in execute_job"))
        };
        assert!(
            asks[0] < at("create_from_persisted("),
            "the declared tier is asked first"
        );
        let first_act = [
            at(".add_extension("),
            at(".create_session("),
            at(".update_provider("),
        ]
        .into_iter()
        .min()
        .unwrap();
        assert!(
            asks[1] < first_act,
            "the instance's tier must be asked before the run adds an extension, makes its chat \
             or binds its model"
        );
        assert!(
            at("resolve_scheduled_provider(") < asks[0],
            "the standing is asked of the model the run resolved"
        );
        // And whose work it is, beside each of them.
        let origin: Vec<usize> = body
            .match_indices("private_work_refusal(")
            .map(|(at, _)| at)
            .collect();
        assert_eq!(origin.len(), 2, "execute_job asks whose work it is twice");
        assert!(at("belongs_to_private_work(") < at("resolve_scheduled_provider("));
        assert!(origin[0] < at("create_from_persisted("));
        assert!(origin[0] < asks[1] && asks[1] < origin[1] && origin[1] < first_act);
    }

    /// A chat row in `sessions`: `provider` recorded on it, and classified
    /// private when `private`.
    async fn seeded_chat(
        sessions: &SessionManager,
        dir: &Path,
        provider: Option<&str>,
        private: bool,
    ) -> String {
        let session = sessions
            .create_session(
                dir.to_path_buf(),
                "schedule work fixture".to_string(),
                SessionType::User,
            )
            .await
            .unwrap();
        let mut update = sessions.update(&session.id);
        if let Some(provider) = provider {
            // Both, as `Agent::update_provider` writes them: a run of a row with
            // a provider and no model reaches for the configured model first.
            update = update
                .provider_name(provider)
                .model_config(crate::model::ModelConfig::new("probe-model").unwrap());
        }
        if private {
            update = update.raise_privacy(
                crate::privacy::SessionClassification::Private,
                "turn:versa_azure",
            );
        }
        update.apply().await.unwrap();
        session.id
    }

    /// Issue #56 — THE definition of a schedule's private work, at every corner
    /// of the reduction, and then over real rows. The daemon's schedule routes
    /// and the `/schedule` and `/loop` slash verbs both answer with it.
    ///
    /// ⚠ The public row is the one a stricter-looking implementation loses: a
    /// definition that called every schedule private would pass every refusal
    /// test and refuse a public install's whole Schedules surface.
    #[tokio::test]
    async fn a_schedules_work_is_private_when_a_chat_it_names_or_the_model_it_runs_is() {
        use crate::privacy::ProviderTier::{Private as PrivateModel, Public as PublicModel};
        use ScheduleWork::{Private, Public, Unreadable};
        let corners: [(&[ScheduleWork], crate::privacy::ProviderTier, ScheduleWork); 10] = [
            (&[], PublicModel, Public),
            (&[], PrivateModel, Private),
            (&[Public], PublicModel, Public),
            (&[Public, Public], PublicModel, Public),
            (&[Private], PublicModel, Private),
            (&[Public, Private], PublicModel, Private),
            (&[Public], PrivateModel, Private),
            (&[Unreadable], PublicModel, Unreadable),
            (&[Private, Unreadable], PrivateModel, Unreadable),
            (&[Unreadable, Public], PublicModel, Unreadable),
        ];
        for (chats, model, want) in corners {
            assert_eq!(
                ScheduleWork::reduce(model, chats.iter().copied()),
                want,
                "{chats:?} on a {model:?} model"
            );
        }

        let dir = tempdir().unwrap();
        let sessions = SessionManager::new(dir.path().to_path_buf());
        let workflow = create_test_workflow(dir.path(), "work");
        // No configured default anywhere, so a run that names no model binds none.
        let no_default =
            std::collections::HashMap::from([("BIOROUTER_PROVIDER".to_string(), String::new())]);
        let public_chat = seeded_chat(&sessions, dir.path(), Some("br-public-probe"), false).await;
        let private_chat = seeded_chat(&sessions, dir.path(), Some("br-public-probe"), true).await;
        // A PUBLIC chat bound to a PRIVATE model — what a secret-only restart left.
        let bound_private = seeded_chat(&sessions, dir.path(), Some("versa_azure"), false).await;
        let with = |creator: Option<&str>, current: Option<&str>| {
            let mut job = dormant_job("work", &workflow);
            job.creator_session_id = creator.map(str::to_owned);
            job.current_session_id = current.map(str::to_owned);
            job
        };
        let cases = [
            ("public creator", with(Some(&public_chat), None), Public),
            ("private creator", with(Some(&private_chat), None), Private),
            (
                "creator bound to a private model",
                with(Some(&bound_private), None),
                Private,
            ),
            (
                "running in a private chat",
                with(Some(&public_chat), Some(&private_chat)),
                Private,
            ),
            (
                "a creator that is gone",
                with(Some("20000101_1"), None),
                Unreadable,
            ),
        ];
        for (label, job, want) in cases {
            let got = crate::config::with_config_overrides(
                no_default.clone(),
                schedule_work(&job, &sessions),
            )
            .await;
            assert_eq!(got, want, "{label}");
        }
        // No chat at all: the configured default decides.
        let versa_default = std::collections::HashMap::from([(
            "BIOROUTER_PROVIDER".to_string(),
            "versa_azure".to_string(),
        )]);
        assert_eq!(
            crate::config::with_config_overrides(
                versa_default,
                schedule_work(&with(None, None), &sessions)
            )
            .await,
            Private,
            "a schedule that names no chat runs on the private default"
        );
    }

    /// `/schedule run` asks this before it says "Started": the run's own
    /// resolution and decision, on the standing the run would carry.
    #[tokio::test]
    async fn a_run_preflight_answers_what_the_run_itself_would() {
        let dir = tempdir().unwrap();
        let sessions = SessionManager::new(dir.path().to_path_buf());
        let workflow = create_test_workflow(dir.path(), "preflight");
        let versa_default = std::collections::HashMap::from([(
            "BIOROUTER_PROVIDER".to_string(),
            "versa_azure".to_string(),
        )]);
        let modelless = seeded_chat(&sessions, dir.path(), None, false).await;
        let bound_private = seeded_chat(&sessions, dir.path(), Some("versa_azure"), false).await;
        let mut gone = dormant_job("preflight", &workflow);
        gone.creator_session_id = Some(modelless);
        let mut bound = dormant_job("preflight", &workflow);
        bound.creator_session_id = Some(bound_private);

        let ask = |job: ScheduledJob, armed: Option<bool>| {
            let sessions = &sessions;
            let overrides = versa_default.clone();
            async move {
                crate::config::with_config_overrides(
                    overrides,
                    scheduled_run_preflight(&job, sessions, true, armed),
                )
                .await
            }
        };
        assert_eq!(
            ask(gone.clone(), None).await,
            Some(SCHEDULED_RUN_CREATOR_GONE)
        );
        assert_eq!(ask(gone, Some(true)).await, None);
        assert_eq!(ask(bound.clone(), None).await, None);
        assert_eq!(
            ask(bound, Some(false)).await,
            Some(SCHEDULED_RUN_NEEDS_PRIVATE_REACH)
        );
    }

    /// Issue #56, independent QA 2026-09-14: a refused timer tick was counted as a
    /// run — `loop-81832e88` went 0 → 1 → 2 on refusals alone — so a `/loop` whose
    /// every run was refused used up its `max_runs` budget and auto-stopped without
    /// ever running.
    ///
    /// Driven through the REAL cron path: a job firing every second, capped at one
    /// run, armed by a public-only request, made from a chat bound to a private
    /// model, so every tick is refused at the declared tier before anything is
    /// built. On the tree before the fix, the first refusal left `run_count` at 1
    /// and the next tick auto-paused the job at its cap.
    ///
    /// ⚠ The rows live in `SessionManager::instance()`, because `execute_job`
    /// resolves its creator through `Agent::new()`, which reads that one.
    #[serial_test::serial]
    #[tokio::test]
    async fn a_refused_timer_tick_does_not_spend_a_run() {
        let dir = tempdir().unwrap();
        let storage_path = dir.path().join("schedule.json");
        // A workflow that PARSES, so the run reaches its standing: one that does
        // not fails first, and a failure after the claim has always spent a run.
        let workflow = dir.path().join("refused_tick.yaml");
        fs::write(
            &workflow,
            "version: 1.0.0\ntitle: Refused tick\ndescription: probe\nprompt: test\n",
        )
        .unwrap();
        let sessions = Arc::new(SessionManager::instance());
        let creator = seeded_chat(&sessions, dir.path(), Some("versa_azure"), false).await;
        let scheduler = Scheduler::new(storage_path.clone(), Arc::clone(&sessions))
            .await
            .unwrap();
        let mut job = dormant_job("refused-tick", &workflow);
        job.cron = "* * * * * *".to_string();
        job.creator_session_id = Some(creator.clone());
        job.armed_with_private_reach = Some(false);
        job.max_runs = Some(1);
        scheduler.add_scheduled_job(job, false).await.unwrap();

        let listed = || async { scheduler.list_scheduled_jobs().await.remove(0) };
        let mut refused = false;
        for _ in 0..60 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if listed().await.last_error.as_deref() == Some(SCHEDULED_RUN_NEEDS_PRIVATE_REACH) {
                refused = true;
                break;
            }
        }
        assert!(
            refused,
            "precondition: the tick is refused for its standing; the job reads {:?}",
            listed().await
        );
        // Several more refused ticks, each of which the old tree counted.
        tokio::time::sleep(std::time::Duration::from_millis(2600)).await;

        let mut settled = None;
        for _ in 0..40 {
            let on_disk = jobs_on_disk(&storage_path).remove(0);
            if !on_disk.currently_running {
                settled = Some(on_disk);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let on_disk = settled.expect("the job settled between ticks");
        scheduler
            .remove_scheduled_job("refused-tick", false)
            .await
            .unwrap();
        let _ = sessions.delete_session(&creator).await;

        assert_eq!(
            on_disk.run_count, 0,
            "a refused tick was counted as a run on disk"
        );
        assert!(
            !on_disk.paused,
            "refused ticks spent the run budget and auto-paused a job that never ran"
        );
        assert_eq!(
            on_disk.last_error.as_deref(),
            Some(SCHEDULED_RUN_NEEDS_PRIVATE_REACH),
            "the refusal is still recorded, word for word"
        );
    }

    /// The give-back is for a REFUSAL, on a counted run, and nothing else: a run
    /// that failed after it started spent its firing, and "Run now" never had one.
    #[test]
    fn only_a_refused_counted_run_gives_its_firing_back() {
        let dir = tempdir().unwrap();
        let workflow = create_test_workflow(dir.path(), "give_back");
        let apply = |result: Result<String>, counted: bool| {
            let mut job = dormant_job("give-back", &workflow);
            job.run_count = 3;
            RunCompletion::from_result(&result, Utc::now())
                .for_a_counted_run(counted)
                .apply(&mut job);
            job
        };
        let refused = || Err(ScheduledRunRefused(SCHEDULED_RUN_CREATOR_GONE).into());
        let job = apply(refused(), true);
        assert_eq!(job.run_count, 2);
        assert_eq!(job.last_error.as_deref(), Some(SCHEDULED_RUN_CREATOR_GONE));
        assert_eq!(
            apply(refused(), false).run_count,
            3,
            "run now counted nothing"
        );
        assert_eq!(
            apply(Err(anyhow!(SCHEDULED_RUN_CREATOR_GONE)), true).run_count,
            3,
            "only the typed refusal is given back, never a failure that reads like one"
        );
        assert_eq!(apply(Ok("session".into()), true).run_count, 3);
        let mut never_counted = dormant_job("give-back", &workflow);
        RunCompletion::from_result(&refused(), Utc::now())
            .for_a_counted_run(true)
            .apply(&mut never_counted);
        assert_eq!(never_counted.run_count, 0, "saturates rather than wrapping");
    }
}

#[cfg(test)]
mod private_origin_tests;

#[cfg(test)]
mod usage_limit_tests {
    use super::*;
    use crate::config::usage::UsageLimits;
    use crate::session::SideUsageEntry;

    async fn manager_with_month_spend(temp: &tempfile::TempDir, tokens: i64) -> SessionManager {
        let sm = SessionManager::new(temp.path().to_path_buf());
        let chat = sm
            .create_session(
                temp.path().to_path_buf(),
                "spend".to_string(),
                SessionType::User,
            )
            .await
            .unwrap();
        sm.apply_side_usage_event(SideUsageEntry {
            event_key: "test:1".to_string(),
            session_id: chat.id,
            provider: "openai".to_string(),
            model_id: "gpt-test".to_string(),
            input_tokens: Some(tokens),
            output_tokens: Some(0),
        })
        .await
        .unwrap();
        sm
    }

    #[tokio::test]
    async fn a_run_at_the_monthly_limit_is_refused_and_gives_its_firing_back() {
        let temp = tempfile::tempdir().unwrap();
        let sm = manager_with_month_spend(&temp, 1_000).await;
        let at_limit = UsageLimits {
            monthly_token_limit: Some(1_000),
            ..UsageLimits::default()
        };
        let refusal = monthly_usage_limit_refusal(&sm, &at_limit).await;
        assert_eq!(
            refusal,
            Some(crate::agents::usage_limit::SCHEDULED_RUN_MONTH_LIMIT)
        );

        let completion = RunCompletion::from_result(
            &Err(ScheduledRunRefused(refusal.unwrap()).into()),
            Utc::now(),
        )
        .for_a_counted_run(true);
        assert!(completion.uncount, "a refused run gives its firing back");

        let below = UsageLimits {
            monthly_token_limit: Some(10_000),
            ..UsageLimits::default()
        };
        assert_eq!(monthly_usage_limit_refusal(&sm, &below).await, None);
        assert_eq!(
            monthly_usage_limit_refusal(&sm, &UsageLimits::default()).await,
            None
        );
    }
}
