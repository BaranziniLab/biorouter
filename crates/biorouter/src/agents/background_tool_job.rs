use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use biorouter_mcp::active_work::{ActiveWorkGuard, ActiveWorkKind, JobOutcome};
use futures::{FutureExt, StreamExt};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, Content, ErrorCode, ErrorData, Meta, RawContent,
    ServerNotification,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{OnceCell, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::background_tool_job_store::{
    BackgroundToolJob, BackgroundToolJobStore, JobReach, JobState, MAX_JOB_RESULT_BYTES,
};
use super::operation_outcome::{OperationOutcome, OperationStatus, OPERATION_META_KEY};
use super::tool_execution::ToolCallResult;
use crate::conversation::message::{Message, SystemNotificationType};
use crate::guardrails::secret_output::redact_call_tool_result;
use crate::privacy::affiliation::{owners_compatible, ModelAffiliation};
use crate::privacy::{bind_allowed, CallCapability, ProviderTier};
use crate::session::session_manager::HistorySessionFacts;
use crate::session::SessionManager;
use crate::session_events::{publish, SessionBusEvent};
use crate::tool_monitor::jobs::{self, LocalKind};

pub(super) mod direct;

const MAX_ACTIVE_JOBS: usize = 4;
const JOB_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const CANCEL_GRACE: Duration = Duration::from_secs(2);
const OMITTED_RESULT: &str = "io.biorouter/background-result-omitted";
const UNKNOWN_OUTCOME: &str = "The remote outcome is unknown. Check it before retrying.";
static SLOTS: Semaphore = Semaphore::const_new(MAX_ACTIVE_JOBS);
static PROCESS: LazyLock<Uuid> = LazyLock::new(Uuid::new_v4);
static LIVE: LazyLock<Mutex<HashMap<Uuid, LiveJob>>> = LazyLock::new(Mutex::default);

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum JobAction {
    Status,
    Result,
    Cancel,
}

struct LiveJob {
    directory: PathBuf,
    session_id: String,
    incarnation: i64,
    stop: CancellationToken,
    cancellation_requested: Arc<AtomicBool>,
    progress: Option<f64>,
}

static STORE_LEASES: LazyLock<Mutex<HashMap<PathBuf, Weak<StoreLease>>>> =
    LazyLock::new(Mutex::default);

struct StoreLease {
    _file: File,
    reconciled: OnceCell<()>,
    admission: tokio::sync::Mutex<()>,
}

fn try_store_lease(directory: &Path) -> Result<Option<Arc<StoreLease>>> {
    let mut leases = STORE_LEASES.lock().unwrap();
    leases.retain(|_, lease| lease.strong_count() != 0);
    if let Some(lease) = leases.get(directory).and_then(Weak::upgrade) {
        return Ok(Some(lease));
    }
    let Some(file) = try_lock(directory)? else {
        return Ok(None);
    };
    let lease = Arc::new(StoreLease {
        _file: file,
        reconciled: OnceCell::new(),
        admission: tokio::sync::Mutex::new(()),
    });
    leases.insert(directory.to_owned(), Arc::downgrade(&lease));
    Ok(Some(lease))
}

#[cfg(unix)]
fn try_lock(directory: &Path) -> Result<Option<File>> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(directory.join("background-tool-jobs.lock"))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.mode() & 0o7777 == 0o600
            && meta.uid() == unsafe { libc::geteuid() },
        "Invalid background tool jobs lock"
    );
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(Some(file)),
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
fn try_lock(directory: &Path) -> Result<Option<File>> {
    use biorouter_sandbox::bounded_fs::{BoundedFs, ExportDirectory};

    let pinned = BoundedFs::open(directory)?;
    let root = ExportDirectory::open_verified(pinned.root(), pinned.identity())?;
    let locks = root.private_stage("background-tool-locks")?;
    match locks.edit_file("owner.lock", true) {
        Ok(mut file) => Ok(Some(file.file().try_clone()?)),
        Err(error) if error.raw_os_error() == Some(32) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(unix, windows)))]
fn try_lock(_directory: &Path) -> Result<Option<File>> {
    anyhow::bail!("Background tool jobs require OS file locking")
}

async fn reconcile_with_lease(
    manager: &SessionManager,
    store: &BackgroundToolJobStore,
    lease: &StoreLease,
) -> Result<()> {
    lease
        .reconciled
        .get_or_try_init(|| async {
            // Every writer holds this store's lease until its admitted call has settled.
            let prior: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT process_incarnation FROM background_tool_jobs
             WHERE process_incarnation != ? AND state IN ('queued', 'running')",
            )
            .bind(PROCESS.to_string())
            .fetch_all(manager.storage().pool().await?)
            .await?;
            for owner in prior {
                store.reconcile_orphaned(Uuid::parse_str(&owner)?).await?;
            }
            recover_notices(manager).await
        })
        .await?;
    Ok(())
}

async fn recover_notices(manager: &SessionManager) -> Result<()> {
    let rows: Vec<(String, i64, String, String)> = sqlx::query_as(
        "SELECT jobs.chat_id, jobs.session_incarnation, jobs.id, jobs.state
         FROM background_tool_jobs AS jobs
         JOIN sessions ON sessions.id = jobs.chat_id AND sessions.incarnation = jobs.session_incarnation
         WHERE jobs.state IN ('succeeded', 'failed', 'cancelled', 'interrupted', 'timed_out')
           AND NOT EXISTS (
               SELECT 1 FROM messages WHERE session_id = jobs.chat_id AND msg_uid = jobs.id
           )
         ORDER BY jobs.updated_at_ms, jobs.id",
    )
    .fetch_all(manager.storage().pool().await?)
    .await?;
    for (session_id, incarnation, id, state) in rows {
        let state = JobState::from_key(&state)?;
        record_notice(
            manager,
            &session_id,
            incarnation,
            Uuid::parse_str(&id)?,
            state,
        )
        .await?;
    }
    Ok(())
}

/// Reconcile jobs left by a previous runtime when no other process is running jobs here.
pub async fn reconcile(manager: &SessionManager) -> Result<()> {
    let store = BackgroundToolJobStore::new(manager, *PROCESS).await?;
    let directory = manager.storage().session_dir().canonicalize()?;
    reconcile_if_unowned(manager, &store, &directory).await
}

async fn reconcile_if_unowned(
    manager: &SessionManager,
    store: &BackgroundToolJobStore,
    directory: &Path,
) -> Result<()> {
    if let Some(lease) = try_store_lease(directory)? {
        reconcile_with_lease(manager, store, &lease).await?;
    }
    Ok(())
}

/// Signal all local background jobs owned by the exact session being deleted.
pub fn cancel_for_session(
    manager: &SessionManager,
    session_id: &str,
    incarnation: i64,
) -> Result<usize> {
    let directory = manager.storage().session_dir().canonicalize()?;
    let live = LIVE.lock().unwrap();
    let mut count = 0;
    for job in live.values() {
        if job.directory == directory
            && job.session_id == session_id
            && job.incarnation == incarnation
        {
            job.cancellation_requested.store(true, Ordering::Relaxed);
            job.stop.cancel();
            count += 1;
        }
    }
    Ok(count)
}

struct LiveGuard(Uuid);

impl Drop for LiveGuard {
    fn drop(&mut self) {
        LIVE.lock().unwrap().remove(&self.0);
    }
}

struct Job {
    store: BackgroundToolJobStore,
    manager: Arc<SessionManager>,
    session_id: String,
    incarnation: i64,
    id: Uuid,
    stop: CancellationToken,
}

pub(crate) struct JobRequest<'a> {
    pub session_id: &'a str,
    pub incarnation: i64,
    pub request_id: &'a str,
    pub tool_name: &'a str,
    pub capability: CallCapability,
}

impl JobReach {
    fn from_admission(capability: CallCapability, facts: &HistorySessionFacts) -> Option<Self> {
        if !capability.enforced() {
            return Some(Self::Unenforced);
        }
        if !admissible_chat(capability, facts) {
            return None;
        }
        if !capability.tier().is_private() {
            return Some(Self::Public);
        }
        match capability.affiliation()? {
            ModelAffiliation::Local => Some(Self::PrivateLocal),
            ModelAffiliation::Institutions(institutions) => {
                Some(Self::PrivateInstitutions(institutions.iter().collect()))
            }
        }
    }

    fn allows(&self, capability: CallCapability, facts: &HistorySessionFacts) -> bool {
        if *self == Self::Unenforced {
            return !capability.enforced();
        }
        admissible_chat(capability, facts)
            && match self {
                Self::Public => true,
                _ => Self::from_admission(capability, facts).as_ref() == Some(self),
            }
    }
}

fn admissible_chat(capability: CallCapability, facts: &HistorySessionFacts) -> bool {
    capability.enforced()
        && bind_allowed(capability.tier(), facts.tier)
        && facts.affiliations.as_ref().is_ok_and(|owners| {
            (capability.tier().is_private() || owners.is_empty())
                && owners_compatible(capability.affiliation(), owners)
        })
}

fn check_retry(
    existing: &BackgroundToolJob,
    tool_name: &str,
    fingerprint: Option<&str>,
    capability: CallCapability,
    facts: &HistorySessionFacts,
) -> Result<()> {
    if existing.tool_name == tool_name
        && existing.fingerprint.as_deref() == fingerprint
        && existing.reach.allows(capability, facts)
    {
        return Ok(());
    }
    if fingerprint.is_some() {
        return Err(ErrorData::new(
            ErrorCode::INVALID_REQUEST,
            "Background tool request ID conflict. Use a new request ID for different input.",
            None,
        )
        .into());
    }
    anyhow::bail!("Background tool request ID already in use")
}

pub(crate) fn argument_fingerprint(
    request_id: Uuid,
    call: &CallToolRequestParams,
) -> Result<String> {
    let mut arguments = serde_json::to_value(&call.arguments)?;
    arguments.sort_all_objects();
    let mut hash = Sha256::new();
    hash.update(request_id.as_bytes());
    hash.update(serde_json::to_vec(&arguments)?);
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) async fn submit(
    manager: Arc<SessionManager>,
    request: JobRequest<'_>,
    admitted: ToolCallResult,
    stop: CancellationToken,
    creating: CancellationToken,
) -> Result<CallToolResult> {
    submit_with_fingerprint_and_turn(manager, request, admitted, stop, None, Some(creating)).await
}

pub(crate) async fn submit_with_fingerprint(
    manager: Arc<SessionManager>,
    request: JobRequest<'_>,
    admitted: ToolCallResult,
    stop: CancellationToken,
    fingerprint: Option<&str>,
) -> Result<CallToolResult> {
    submit_with_fingerprint_and_turn(manager, request, admitted, stop, fingerprint, None).await
}

pub(crate) async fn submit_with_fingerprint_and_turn(
    manager: Arc<SessionManager>,
    request: JobRequest<'_>,
    admitted: ToolCallResult,
    stop: CancellationToken,
    fingerprint: Option<&str>,
    creating: Option<CancellationToken>,
) -> Result<CallToolResult> {
    let JobRequest {
        session_id,
        incarnation,
        request_id,
        tool_name,
        capability,
    } = request;
    let cancel_on_drop = stop.clone().drop_guard();
    let facts = manager
        .dictation_session_facts(session_id)
        .await?
        .filter(|facts| facts.incarnation == incarnation)
        .context("Session unavailable")?;
    let reach = JobReach::from_admission(capability, &facts)
        .context("Background tool job reach could not be established")?;
    let store = BackgroundToolJobStore::new(&manager, *PROCESS).await?;
    let directory = manager.storage().session_dir().canonicalize()?;
    let lease = try_store_lease(&directory)?
        .context("Another process owns this store's background tool jobs")?;
    reconcile_with_lease(&manager, &store, &lease).await?;
    let admission = lease.admission.lock().await;
    let id = job_id(&directory, session_id, incarnation, request_id)?;
    ensure!(
        !stop.is_cancelled(),
        "Background tool job was cancelled before submission"
    );
    if let Some(mut existing) = store.get(session_id, incarnation, id).await? {
        check_retry(&existing, tool_name, fingerprint, capability, &facts)?;
        settle_stale_job(&manager, &store, session_id, incarnation, &mut existing).await;
        drop(admission);
        return Ok(start_response(
            session_id,
            incarnation,
            id,
            (tool_name, capability.tier()),
            existing.state,
            creating,
        )
        .await);
    }
    let slot = SLOTS
        .try_acquire()
        .context("Background tool jobs are at capacity")?;
    if !store
        .insert_queued(session_id, incarnation, id, tool_name, &reach, fingerprint)
        .await?
    {
        let existing = store
            .get(session_id, incarnation, id)
            .await?
            .context("Background tool job could not be recorded")?;
        check_retry(&existing, tool_name, fingerprint, capability, &facts)?;
        drop(admission);
        return Ok(start_response(
            session_id,
            incarnation,
            id,
            (tool_name, capability.tier()),
            existing.state,
            creating,
        )
        .await);
    }

    let job = Job {
        store,
        manager,
        session_id: session_id.to_owned(),
        incarnation,
        id,
        stop: stop.clone(),
    };
    let (active, live) = register_live_job(directory, session_id, incarnation, id, tool_name, stop);
    let worker_lease = Arc::clone(&lease);
    tokio::spawn(async move {
        let (_slot, _lease, _active, _live) = (slot, worker_lease, active, live);
        if job.run(admitted).await.is_err() {
            tracing::warn!(operation_id = %id, "Could not update background tool job");
        } else {
            cancel_on_drop.disarm();
        }
    });
    drop(admission);
    Ok(start_response(
        session_id,
        incarnation,
        id,
        (tool_name, capability.tier()),
        JobState::Queued,
        creating,
    )
    .await)
}

fn job_id(directory: &Path, session_id: &str, incarnation: i64, request_id: &str) -> Result<Uuid> {
    let key = serde_json::to_vec(&(
        directory.to_string_lossy(),
        session_id,
        incarnation,
        request_id,
    ))?;
    let digest = Sha256::digest(key);
    Ok(Uuid::from_bytes(digest[..16].try_into()?))
}

fn register_live_job(
    directory: PathBuf,
    session_id: &str,
    incarnation: i64,
    id: Uuid,
    tool_name: &str,
    stop: CancellationToken,
) -> (ActiveWorkGuard, LiveGuard) {
    let cancellation_requested = Arc::new(AtomicBool::new(false));
    let active = ActiveWorkGuard::register(
        ActiveWorkKind::BackgroundTool,
        tool_name,
        None,
        Some(session_id.to_owned()),
        Some(Arc::new({
            let stop = stop.clone();
            let requested = Arc::clone(&cancellation_requested);
            move || {
                requested.store(true, Ordering::Relaxed);
                stop.cancel();
            }
        })),
    );
    LIVE.lock().unwrap().insert(
        id,
        LiveJob {
            directory,
            session_id: session_id.to_owned(),
            incarnation,
            stop,
            cancellation_requested,
            progress: None,
        },
    );
    (active, LiveGuard(id))
}

impl Job {
    async fn run(self, admitted: ToolCallResult) -> Result<()> {
        if !self
            .transition(JobState::Queued, JobState::Running, None)
            .await?
        {
            self.stop.cancel();
            return Ok(());
        }
        let (state, result) = self.execute(admitted).await;
        if self.persist_terminal(state, result.as_ref()).await? {
            publish_finished(&self.session_id, self.id, state);
            record_notice(
                &self.manager,
                &self.session_id,
                self.incarnation,
                self.id,
                state,
            )
            .await?;
        }
        Ok(())
    }

    async fn persist_terminal(&self, state: JobState, result: Option<&Value>) -> Result<bool> {
        const ATTEMPTS: usize = 3;
        for attempt in 1..=ATTEMPTS {
            let write = self.transition(JobState::Running, state, result);
            match tokio::time::timeout(Duration::from_secs(6), write).await {
                Ok(Ok(changed)) => return Ok(changed),
                Ok(Err(error)) if attempt == ATTEMPTS => return Err(error),
                Err(error) if attempt == ATTEMPTS => return Err(error.into()),
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        unreachable!()
    }

    async fn transition(
        &self,
        from: JobState,
        to: JobState,
        result: Option<&Value>,
    ) -> Result<bool> {
        self.store
            .transition(
                &self.session_id,
                self.incarnation,
                self.id,
                from,
                to,
                result,
            )
            .await
    }

    async fn execute(&self, admitted: ToolCallResult) -> (JobState, Option<Value>) {
        let ToolCallResult {
            result,
            notification_stream,
        } = admitted;
        if self.stop.is_cancelled() {
            return (stopped_state(), None);
        }
        let result = AssertUnwindSafe(result).catch_unwind();
        tokio::pin!(result);
        let notifications = AssertUnwindSafe(async {
            if let Some(mut stream) = notification_stream {
                while let Some(notification) = stream.next().await {
                    if let ServerNotification::ProgressNotification(progress) = notification {
                        let value = progress.params.progress;
                        if value.is_finite() && value >= 0.0 {
                            if let Some(job) = LIVE.lock().unwrap().get_mut(&self.id) {
                                job.progress = Some(value);
                            }
                        }
                    }
                    tokio::task::yield_now().await;
                }
            }
        })
        .catch_unwind();
        tokio::pin!(notifications);
        let state = tokio::select! {
            biased;
            outcome = &mut result => {
                return match outcome {
                    Ok(Ok(call)) if call.is_error != Some(true) => completed(call),
                    _ if self.stop.is_cancelled() => (stopped_state(), None),
                    Ok(Ok(_)) => (JobState::Failed, None),
                    _ => (JobState::Interrupted, None),
                };
            }
            () = self.stop.cancelled() => stopped_state(),
            () = tokio::time::sleep(JOB_TIMEOUT) => JobState::TimedOut,
            // Stream closure must never end the admitted call.
            () = async {
                let _ = (&mut notifications).await;
                std::future::pending::<()>().await;
            } => unreachable!(),
        };
        self.stop.cancel();
        match tokio::time::timeout(CANCEL_GRACE, &mut result).await {
            Ok(Ok(Ok(call))) if call.is_error != Some(true) => completed(call),
            _ => (state, None),
        }
    }
}

/// How a job that was told to stop ends. Nobody cancelled one that the end of this process
/// stopped: it ends as it would have, had the process died.
fn stopped_state() -> JobState {
    if super::stopped_turn::process_is_ending() {
        JobState::Interrupted
    } else {
        JobState::Cancelled
    }
}

async fn record_notice(
    manager: &SessionManager,
    session_id: &str,
    incarnation: i64,
    id: Uuid,
    state: JobState,
) -> Result<()> {
    let mut message = Message::assistant()
        .with_system_notification(
            SystemNotificationType::InlineMessage,
            format!("{} ({}).{}", state.summary(), id, uncertainty(state)),
        )
        .user_only();
    message.id = Some(id.to_string());
    if manager
        .add_message_for_incarnation(session_id, incarnation, &message)
        .await?
        && manager.session_incarnation(session_id).await? == Some(incarnation)
    {
        publish(
            session_id,
            SessionBusEvent::Agent(crate::agents::AgentEvent::Message(message)),
        );
        crate::workspace_services::observe_open_tab(session_id).await;
    }
    Ok(())
}

// Callers hold the admission mutex, so a current-process row without a live
// entry has no worker that can still start or record its result.
async fn settle_stale_job(
    manager: &SessionManager,
    store: &BackgroundToolJobStore,
    session_id: &str,
    incarnation: i64,
    job: &mut BackgroundToolJob,
) {
    if job.process_incarnation != *PROCESS
        || !matches!(job.state, JobState::Queued | JobState::Running)
        || LIVE.lock().unwrap().contains_key(&job.id)
    {
        return;
    }
    let changed = store
        .transition(
            session_id,
            incarnation,
            job.id,
            job.state,
            JobState::Interrupted,
            None,
        )
        .await;
    if matches!(changed, Ok(true)) {
        job.state = JobState::Interrupted;
        publish_finished(session_id, job.id, job.state);
        let _ = record_notice(manager, session_id, incarnation, job.id, job.state).await;
    } else if let Ok(Some(latest)) = store.get(session_id, incarnation, job.id).await {
        // A worker can commit and leave between our original read and the liveness check.
        if !matches!(latest.state, JobState::Queued | JobState::Running) {
            *job = latest;
            return;
        }
        job.state = JobState::Interrupted;
    } else {
        job.state = JobState::Interrupted;
    }
}

tokio::task_local! {
    static EXPECTED_TOOL_JOB_INCARNATION: i64;
}

/// Carry the HTTP caller's authorized row identity through in-process tool dispatch.
pub async fn scope_tool_job_incarnation<F: std::future::Future>(
    expected: i64,
    call: F,
) -> F::Output {
    EXPECTED_TOOL_JOB_INCARNATION.scope(expected, call).await
}

pub(crate) async fn lookup(
    manager: &SessionManager,
    session_id: &str,
    operation_id: Uuid,
    action: JobAction,
    capability: CallCapability,
) -> Result<CallToolResult> {
    let expected = EXPECTED_TOOL_JOB_INCARNATION.try_with(|value| *value).ok();
    let facts = manager
        .dictation_session_facts(session_id)
        .await?
        .filter(|facts| expected.is_none_or(|id| id == facts.incarnation))
        .context("Unknown background tool job")?;
    let incarnation = facts.incarnation;
    let store = BackgroundToolJobStore::new(manager, *PROCESS).await?;
    let directory = manager.storage().session_dir().canonicalize()?;
    let lease = try_store_lease(&directory)?;
    let admission = if let Some(lease) = &lease {
        reconcile_with_lease(manager, &store, lease).await?;
        Some(lease.admission.lock().await)
    } else {
        None
    };
    let mut job = store
        .get(session_id, incarnation, operation_id)
        .await?
        .context("Unknown background tool job")?;
    manager
        .dictation_session_facts(session_id)
        .await?
        .filter(|facts| facts.incarnation == incarnation && job.reach.allows(capability, facts))
        .context("Unknown background tool job")?;
    if admission.is_some() {
        settle_stale_job(manager, &store, session_id, incarnation, &mut job).await;
    }
    drop(admission);
    let mut details = json!({
        "tool": job.tool_name,
        "created_at_ms": job.created_at_ms,
        "updated_at_ms": job.updated_at_ms,
    });
    if matches!(job.state, JobState::Queued | JobState::Running) {
        let live = LIVE.lock().unwrap();
        if let Some(live) = live.get(&operation_id).filter(|job| {
            job.directory == directory
                && job.session_id == session_id
                && job.incarnation == incarnation
        }) {
            if matches!(action, JobAction::Cancel) {
                live.cancellation_requested.store(true, Ordering::Relaxed);
                live.stop.cancel();
            }
            if live.cancellation_requested.load(Ordering::Relaxed) {
                details["cancellation_requested"] = json!(true);
            }
            if let Some(progress) = live.progress {
                details["progress"] = json!(progress);
            }
        } else if matches!(action, JobAction::Cancel) {
            details["cancellation_requested"] = json!(false);
        }
    }
    if !matches!(job.state, JobState::Queued | JobState::Running) {
        jobs::mark_seen_at(session_id, &operation_id.to_string(), incarnation);
    }
    if job.state == JobState::Succeeded {
        details["result_available"] = json!(job
            .result
            .as_ref()
            .is_some_and(|result| { result["_meta"].get(OMITTED_RESULT).is_none() }));
    }
    if matches!(action, JobAction::Result) {
        if let Some(result) = job.result {
            let mut call: CallToolResult = serde_json::from_value(result)?;
            let status = response(job.id, job.state, details);
            if let Some(meta) = status.meta {
                let call_meta = call.meta.get_or_insert_with(Meta::new);
                if let Some(provider_outcome) = call_meta.0.remove(OPERATION_META_KEY) {
                    call_meta.0.insert(
                        "io.biorouter/provider-operation".to_owned(),
                        provider_outcome,
                    );
                }
                call_meta.0.extend(meta.0);
            }
            return Ok(call);
        }
        if job.state == JobState::Succeeded {
            details["result_unavailable_reason"] = json!("no_retained_output");
        }
    }
    Ok(response(job.id, job.state, details))
}

async fn start_response(
    session_id: &str,
    incarnation: i64,
    id: Uuid,
    (tool_name, started_on): (&str, ProviderTier),
    state: JobState,
    creating: Option<CancellationToken>,
) -> CallToolResult {
    let mut result = response(id, state, json!({}));
    let Some(creating) = creating else {
        return result;
    };
    if matches!(state, JobState::Queued | JobState::Running) {
        jobs::record_local(
            session_id,
            &id.to_string(),
            incarnation,
            (LocalKind::Tool, tool_name),
            started_on,
            creating,
            &mut result,
        )
        .await;
    } else {
        jobs::mark_seen_at(session_id, &id.to_string(), incarnation);
    }
    result
}

fn publish_finished(session_id: &str, id: Uuid, state: JobState) {
    let outcome = match state {
        JobState::Succeeded => JobOutcome::Completed,
        JobState::Cancelled => JobOutcome::Cancelled,
        JobState::Failed | JobState::Interrupted | JobState::TimedOut => {
            let Some(error) = OperationOutcome::from_call(&response(id, state, json!({})))
                .and_then(|outcome| outcome.error)
            else {
                return;
            };
            JobOutcome::Failed {
                code: error.code,
                message: error.message,
            }
        }
        JobState::Queued | JobState::Running => return,
    };
    jobs::finished(session_id, &id.to_string(), outcome);
}

fn uncertainty(state: JobState) -> &'static str {
    if matches!(
        state,
        JobState::Interrupted | JobState::Cancelled | JobState::TimedOut
    ) {
        " The remote outcome is unknown. Check it before retrying."
    } else {
        ""
    }
}

fn response(id: Uuid, state: JobState, mut details: Value) -> CallToolResult {
    let status = match state {
        JobState::Queued => OperationStatus::Queued,
        JobState::Running => OperationStatus::Running,
        JobState::Succeeded => OperationStatus::Completed,
        JobState::Failed | JobState::Interrupted | JobState::TimedOut => OperationStatus::Failed,
        JobState::Cancelled => OperationStatus::Cancelled,
    };
    let mut outcome = json!({ "version": 1, "id": id, "status": status });
    if status == OperationStatus::Failed {
        let (code, kind, message) = match state {
            JobState::TimedOut => (
                "background_tool_timeout",
                "timeout",
                "The host deadline expired. The remote outcome is unknown. Check it before retrying.",
            ),
            JobState::Interrupted => ("background_tool_interrupted", "tool_failure", UNKNOWN_OUTCOME),
            _ => (
                "background_tool_failed",
                "tool_failure",
                "The admitted tool call did not complete successfully.",
            ),
        };
        outcome["error"] = json!({
            "code": code, "kind": kind, "message": message, "retryable": false,
        });
    }
    let result_note = if details["result_available"] == json!(false) {
        " No output was retained. Do not repeat the call to recover its output."
    } else {
        ""
    };
    details["state"] = json!(state.key());
    details["operation"] = outcome.clone();
    let mut meta = Meta::new();
    meta.0.insert(OPERATION_META_KEY.to_owned(), outcome);
    let mut call = CallToolResult::success(vec![Content::text(format!(
        "{} ({}).{}{result_note}",
        state.summary(),
        id,
        uncertainty(state),
    ))]);
    call.structured_content = Some(details);
    call.meta = Some(meta);
    call
}

fn completed(call: CallToolResult) -> (JobState, Option<Value>) {
    (JobState::Succeeded, Some(sanitize_result(call)))
}

fn sanitize_result(mut call: CallToolResult) -> Value {
    // Binary content and arbitrary protocol metadata are outside the credential redactor.
    let original_count = call.content.len();
    call.content
        .retain(|content| matches!(content.raw, RawContent::Text(_)));
    for content in &mut call.content {
        if let RawContent::Text(text) = &mut content.raw {
            text.meta = None;
        }
    }
    if let Some(meta) = &mut call.meta {
        meta.0.retain(|key, _| key == OPERATION_META_KEY);
    }
    let omitted_content = call.content.len() != original_count;
    if call.content.is_empty() && call.structured_content.is_none() {
        let reason = if omitted_content {
            "The tool returned only unsupported content types."
        } else {
            "The tool returned no text or structured output."
        };
        mark_result_omitted(&mut call, reason);
    } else if omitted_content {
        call.content.push(Content::text(
            "Unsupported content was omitted from this completed call. Do not repeat the call to recover its output.",
        ));
    }
    let _ = redact_call_tool_result(&mut call);
    let mut bytes = ResultBuffer::default();
    if serde_json::to_writer(&mut bytes, &call).is_ok() {
        if let Ok(value) = serde_json::from_slice(&bytes.bytes) {
            return value;
        }
    }
    let reason = if bytes.exceeded {
        "The result exceeded the storage limit."
    } else {
        "The result could not be encoded for storage."
    };
    let mut call = CallToolResult::success(vec![]);
    mark_result_omitted(&mut call, reason);
    json!(call)
}

fn mark_result_omitted(call: &mut CallToolResult, reason: &str) {
    call.meta
        .get_or_insert_with(Meta::new)
        .0
        .insert(OMITTED_RESULT.to_owned(), json!(true));
    call.content.push(Content::text(format!(
        "The tool call completed. No output was retained. {reason} Do not repeat the call to recover its output."
    )));
}

#[derive(Default)]
struct ResultBuffer {
    bytes: Vec<u8>,
    exceeded: bool,
}

impl Write for ResultBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_JOB_RESULT_BYTES - self.bytes.len() {
            self.exceeded = true;
            return Err(io::Error::other(
                "Background tool result exceeds storage budget",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn background_tool_retry_reuses_the_job_without_executing_twice() -> Result<()> {
        use std::sync::atomic::AtomicUsize;
        use tokio::sync::Notify;

        let root = tempfile::tempdir()?;
        let manager = Arc::new(SessionManager::new(root.path().into()));
        let chat = manager
            .create_session(
                root.path().into(),
                "Job retry".into(),
                crate::session::SessionType::User,
            )
            .await?;
        let calls = Arc::new(AtomicUsize::new(0));
        let finish = Arc::new(Notify::new());
        let prepare = || {
            let calls = Arc::clone(&calls);
            let finish = Arc::clone(&finish);
            ToolCallResult {
                result: Box::new(Box::pin(async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    finish.notified().await;
                    Ok(CallToolResult::success(vec![Content::text("one result")]))
                })),
                notification_stream: None,
            }
        };
        let incarnation = manager.session_incarnation(&chat.id).await?.unwrap();
        let capability = CallCapability::for_test_restricted();
        let start = |fingerprint| {
            submit_with_fingerprint_and_turn(
                Arc::clone(&manager),
                JobRequest {
                    session_id: &chat.id,
                    incarnation,
                    request_id: "original-request",
                    tool_name: "fixture__one_shot",
                    capability,
                },
                prepare(),
                CancellationToken::new(),
                fingerprint,
                Some(CancellationToken::new()),
            )
        };

        let client_id = Uuid::new_v4();
        let fingerprint = |value| {
            argument_fingerprint(
                client_id,
                &rmcp::model::CallToolRequestParams {
                    task: None,
                    name: "fixture__one_shot".into(),
                    arguments: Some(serde_json::Map::from_iter([("input".into(), json!(value))])),
                    meta: None,
                },
            )
        };
        let original = fingerprint("synthetic-original")?;
        let different = fingerprint("synthetic-different")?;
        let mut ends = jobs::subscribe_finished();
        let first = start(Some(original.as_str())).await?;
        let second = start(Some(original.as_str())).await?;
        let conflict = start(Some(different.as_str())).await.unwrap_err();
        let conflict = conflict.downcast_ref::<ErrorData>().unwrap();
        assert!(conflict.message.contains("request ID conflict"));
        let id = |reply: CallToolResult| {
            let data = reply.structured_content.unwrap();
            assert_eq!(data["kind"], "tool");
            assert!(data.get("status").is_none());
            let id = Uuid::parse_str(data["job_id"].as_str().unwrap()).unwrap();
            assert_eq!(
                reply.meta.unwrap().get("io.biorouter/job"),
                Some(&json!({"version":1,"id":id,"check":{"local":"tool"}}))
            );
            assert_eq!(data, json!({"job_id":id,"kind":"tool"}));
            id
        };
        let operation_id = id(first);
        assert_eq!(operation_id, id(second));
        finish.notify_one();
        let end = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let end = ends.recv().await?;
                if end.session_id == chat.id {
                    break Ok::<_, tokio::sync::broadcast::error::RecvError>(end);
                }
            }
        })
        .await??;
        assert_eq!(end.job_id, operation_id.to_string());
        assert_eq!(end.outcome, JobOutcome::Completed);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let reply = lookup(
                    &manager,
                    &chat.id,
                    operation_id,
                    JobAction::Result,
                    capability,
                )
                .await?;
                if reply.content[0]
                    .as_text()
                    .is_some_and(|text| text.text == "one result")
                {
                    break Ok::<(), anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn result_lookup_rechecks_provider_tier_and_affiliation() -> Result<()> {
        use crate::privacy::affiliation::InstitutionId;
        use crate::privacy::ProviderTier::{Private, Public};

        let root = tempfile::tempdir()?;
        let manager = SessionManager::new(root.path().into());
        let chat = manager
            .create_session(
                root.path().into(),
                "Background tool test".into(),
                crate::session::SessionType::User,
            )
            .await?;
        let facts = manager.dictation_session_facts(&chat.id).await?.unwrap();
        let affiliated = |name| {
            CallCapability::for_test_affiliated(
                Private,
                true,
                Some(ModelAffiliation::institution(InstitutionId::new(name))),
            )
        };
        let admitted = affiliated("ucsf");
        let reach = JobReach::from_admission(admitted, &facts).unwrap();
        let store = BackgroundToolJobStore::new(&manager, *PROCESS).await?;
        let id = Uuid::new_v4();
        assert!(
            store
                .insert_queued(
                    &chat.id,
                    facts.incarnation,
                    id,
                    "fixture__private",
                    &reach,
                    None
                )
                .await?
        );
        let result = sanitize_result(CallToolResult::success(vec![Content::text(
            "institution result",
        )]));
        assert!(
            store
                .transition(
                    &chat.id,
                    facts.incarnation,
                    id,
                    JobState::Queued,
                    JobState::Succeeded,
                    Some(&result),
                )
                .await?
        );

        for downgraded in [
            CallCapability::for_test(Public, true),
            affiliated("stanford"),
        ] {
            assert!(
                lookup(&manager, &chat.id, id, JobAction::Result, downgraded)
                    .await
                    .is_err()
            );
        }
        for action in [JobAction::Status, JobAction::Result, JobAction::Cancel] {
            let stale = scope_tool_job_incarnation(
                facts.incarnation.wrapping_add(1),
                lookup(&manager, &chat.id, id, action, admitted),
            )
            .await;
            assert_eq!(
                stale.unwrap_err().to_string(),
                "Unknown background tool job"
            );
        }
        let allowed = scope_tool_job_incarnation(
            facts.incarnation,
            lookup(&manager, &chat.id, id, JobAction::Result, admitted),
        )
        .await?;
        assert_eq!(
            allowed.content[0].as_text().unwrap().text,
            "institution result"
        );

        let disabled = CallCapability::for_test(Public, false);
        let unenforced = JobReach::from_admission(disabled, &facts).unwrap();
        assert!(unenforced.allows(disabled, &facts));
        assert!(!unenforced.allows(CallCapability::for_test(Public, true), &facts));
        Ok(())
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn reconciliation_records_missing_terminal_notices_once() -> Result<()> {
        let root = tempfile::tempdir()?;
        let manager = SessionManager::new(root.path().into());
        let chat = manager
            .create_session(
                root.path().into(),
                "Background tool test".into(),
                crate::session::SessionType::User,
            )
            .await?;
        let incarnation = manager.session_incarnation(&chat.id).await?.unwrap();
        let store = BackgroundToolJobStore::new(&manager, Uuid::new_v4()).await?;
        let directory = manager.storage().session_dir().canonicalize()?;
        let previous_owner = try_lock(&directory)?.unwrap();
        let id = Uuid::new_v4();
        assert!(
            store
                .insert_queued(&chat.id, incarnation, id, "test", &JobReach::Public, None)
                .await?
        );

        let completed = Uuid::new_v4();
        assert!(
            store
                .insert_queued(
                    &chat.id,
                    incarnation,
                    completed,
                    "test",
                    &JobReach::Public,
                    None
                )
                .await?
        );
        assert!(
            store
                .transition(
                    &chat.id,
                    incarnation,
                    completed,
                    JobState::Queued,
                    JobState::Succeeded,
                    None,
                )
                .await?
        );

        reconcile(&manager).await?;
        assert_eq!(
            store.get(&chat.id, incarnation, id).await?.unwrap().state,
            JobState::Queued
        );
        drop(previous_owner);

        reconcile(&manager).await?;
        assert_eq!(
            store.get(&chat.id, incarnation, id).await?.unwrap().state,
            JobState::Interrupted
        );
        reconcile(&manager).await?;
        for (id, expected_text) in [
            (id, "Tool job interrupted"),
            (completed, "Tool job completed"),
        ] {
            let rows: Vec<String> = sqlx::query_scalar(
                "SELECT content_json FROM messages WHERE session_id = ? AND msg_uid = ?",
            )
            .bind(&chat.id)
            .bind(id.to_string())
            .fetch_all(manager.storage().pool().await?)
            .await?;
            assert_eq!(rows.len(), 1);
            assert!(rows[0].contains(expected_text));
            let session = manager.get_session(&chat.id, true).await?;
            let conversation = session.conversation.unwrap();
            let id = id.to_string();
            let message = conversation
                .messages()
                .iter()
                .find(|message| message.id.as_deref() == Some(id.as_str()))
                .unwrap();
            assert!(message.is_user_visible());
            assert!(!message.is_agent_visible());
        }
        Ok(())
    }

    #[test]
    fn result_storage_drops_opaque_metadata_and_enforces_byte_budget() {
        let mut call = CallToolResult::success(vec![Content::text("safe")]);
        let mut meta = Meta::new();
        meta.0.insert("opaque".to_owned(), json!("private"));
        call.meta = Some(meta);
        if let RawContent::Text(text) = &mut call.content[0].raw {
            let mut meta = Meta::new();
            meta.0.insert("opaque".to_owned(), json!("private"));
            text.meta = Some(meta);
        }
        assert!(!sanitize_result(call).to_string().contains("private"));

        let oversized =
            CallToolResult::success(vec![Content::text("\"".repeat(MAX_JOB_RESULT_BYTES / 2))]);
        let omitted = sanitize_result(oversized).to_string();
        assert!(omitted.contains("exceeded the storage limit"));
        assert!(omitted.contains("Do not repeat"));
        assert!(omitted.len() <= MAX_JOB_RESULT_BYTES);
    }

    #[test]
    fn result_storage_preserves_user_only_audience() {
        use rmcp::model::Role;

        let call = CallToolResult::success(vec![
            Content::text("User output").with_audience(vec![Role::User])
        ]);
        let restored: CallToolResult = serde_json::from_value(sanitize_result(call)).unwrap();
        assert_eq!(restored.content[0].audience().unwrap(), &[Role::User]);
    }

    #[test]
    fn binary_only_result_reports_why_output_was_omitted() {
        let call = CallToolResult::success(vec![Content::image("YQ==", "image/png")]);
        let stored = sanitize_result(call).to_string();
        assert!(stored.contains("only unsupported content types"));
        assert!(stored.contains("Do not repeat"));
        assert!(!stored.contains("YQ=="));
    }

    #[test]
    fn result_storage_redacts_structured_credentials() {
        let mut call = CallToolResult::success(vec![]);
        let credential = format!("{}{}", "sk-", "x".repeat(42));
        call.structured_content = Some(json!({"OPENAI_API_KEY": credential}));
        let stored = sanitize_result(call).to_string();
        assert!(!stored.contains(&credential));
        assert!(stored.contains("REDACTED"));
    }

    #[test]
    fn host_timeout_has_a_distinct_state_and_typed_error() {
        let call = response(Uuid::new_v4(), JobState::TimedOut, json!({}));
        assert_eq!(
            call.structured_content.as_ref().unwrap()["state"],
            "timed_out"
        );
        let operation =
            super::super::operation_outcome::OperationOutcome::from_call(&call).unwrap();
        assert_eq!(operation.status, OperationStatus::Failed);
        let error = operation.error.unwrap();
        assert_eq!(error.kind, "timeout");
        assert!(!error.retryable);
        assert!(call.content[0]
            .as_text()
            .unwrap()
            .text
            .contains(UNKNOWN_OUTCOME));
    }

    #[test]
    fn cancelled_outcome_never_claims_remote_cancellation() {
        let call = response(Uuid::new_v4(), JobState::Cancelled, json!({}));
        let text = call.content[0].as_text().unwrap();
        assert!(text.text.contains(UNKNOWN_OUTCOME));
        let status = super::super::operation_outcome::OperationOutcome::from_call(&call).unwrap();
        assert_eq!(status.status, OperationStatus::Cancelled);
    }
}
