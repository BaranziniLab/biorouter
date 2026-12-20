//! Process-global registry of active "long-running work" (BR-42).
//!
//! Background shell jobs and running subagents are otherwise two disjoint,
//! per-`DeveloperServer` / in-flight in-memory systems with no unified view of
//! "what is this agent running right now" (`long-running.md` gap #11). Each of
//! those two subsystems registers its live items here as it starts them and
//! deregisters on completion, so a single HTTP surface can list them (plus the
//! scheduler's in-flight runs, which the scheduler already tracks and can kill)
//! and offer a per-item cancel affordance.
//!
//! The registry is a process-wide singleton (`active_work()`), the lowest crate
//! both `biorouter` (subagents) and `biorouter-server` (the route) already
//! depend on — mirroring the pid-file/singleton pattern the background-job
//! reaper and llama.cpp sidecar use. Only two systems feed it; the scheduler is
//! aggregated at the HTTP layer because it has its own registry and kill path.
//!
//! A job the model can be told about (one with a model-facing id such as
//! `job-3`) registers through [`ActiveWorkRegistry::register_job`] and ends
//! through [`ActiveWorkRegistry::finish_job`], which deregisters it and
//! broadcasts one [`JobEnded`] to [`ActiveWorkRegistry::subscribe_job_ends`]
//! when the job names its chat. A plain [`ActiveWorkRegistry::deregister`]
//! broadcasts nothing. The broadcast is in-process only: the rows
//! `GET /active_work` lists are the same [`ActiveWorkItem`]s either way.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;

/// What kind of work an entry represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveWorkKind {
    /// A background shell job (`shell` with `background=true`).
    BackgroundJob,
    /// A tool call detached from the turn that started it.
    BackgroundTool,
    /// A running subagent task.
    Subagent,
    /// A **foreground** shell command, blocking the turn it was called from
    /// (issue #72). Registered for the same reason as the other two: a command
    /// that turned out to be far more expensive than it looked was invisible
    /// while it ran, and there was no way to stop just it.
    ForegroundCommand,
    /// A turn started on someone else's session (BR-71 `workspace_send_prompt`).
    DetachedTurn,
    /// A job watch (`code_execution__watch_job`): Biorouter checks a job's
    /// status in the background, with no model turn per check, and resumes
    /// the chat once when the job ends. Registered so the person can see what
    /// is being waited on and cancel it; it lives in memory only, so a daemon
    /// restart drops it.
    JobWatch,
    /// A model check (`model_setup::checks`): a short request to each provider,
    /// decision or speech model a person asked to check. Started from a chat it
    /// carries that chat's id; started from the Models page it carries none,
    /// and so is listed and cancelled here only for a caller that may reach a
    /// private chat (the page stops it through `POST /models/checks/{id}/cancel`).
    ModelCheck,
}

impl ActiveWorkKind {
    /// Stable machine string used in the HTTP payload and to prefix entry ids.
    pub fn as_str(self) -> &'static str {
        match self {
            ActiveWorkKind::BackgroundJob => "background_job",
            ActiveWorkKind::BackgroundTool => "background_tool",
            ActiveWorkKind::Subagent => "subagent",
            ActiveWorkKind::ForegroundCommand => "foreground_command",
            ActiveWorkKind::DetachedTurn => "detached_turn",
            ActiveWorkKind::JobWatch => "job_watch",
            ActiveWorkKind::ModelCheck => "model_check",
        }
    }

    /// The prefix each kind's registry ids carry. Every one of these must be
    /// unambiguous *outside* this registry too: an id here is client-visible on
    /// `GET /active_work` and is the handle for
    /// `POST /active_work/{id}/cancel`, which routes anything without the
    /// `sched:` prefix straight in. `dturn`, not `turn`, because the server
    /// mints its own session-turn ids as `turn-<n>` from an unrelated counter
    /// (`AppState::try_begin_turn_idempotent`) and publishes them on
    /// `SessionBusEvent::TurnStarted` — same shape, different namespace, so a
    /// caller that confused the two would cancel someone else's turn.
    fn id_prefix(self) -> &'static str {
        match self {
            ActiveWorkKind::BackgroundJob => "bg",
            ActiveWorkKind::BackgroundTool => "tooljob",
            ActiveWorkKind::Subagent => "sub",
            ActiveWorkKind::ForegroundCommand => "fg",
            ActiveWorkKind::DetachedTurn => "dturn",
            // The watch's own id, which the model also uses to cancel it.
            ActiveWorkKind::JobWatch => "watch",
            ActiveWorkKind::ModelCheck => "check",
        }
    }
}

/// A best-effort, idempotent cancel action for one entry. Each subsystem
/// supplies its own mechanism (process-group signal, cancellation token, …);
/// held as an `Arc` closure so it can be cloned out and invoked without holding
/// the registry lock.
type CancelFn = Arc<dyn Fn() + Send + Sync>;

struct Entry {
    kind: ActiveWorkKind,
    title: String,
    detail: Option<String>,
    session_id: Option<String>,
    /// The model-facing id (`job-3`) of an entry registered with
    /// [`ActiveWorkRegistry::register_job`]; `None` for every other entry, which
    /// [`ActiveWorkRegistry::finish_job`] then ends without a broadcast.
    job_id: Option<String>,
    started_at_epoch_ms: u128,
    cancel: Option<CancelFn>,
}

impl Entry {
    fn snapshot(&self, id: &str) -> ActiveWorkItem {
        ActiveWorkItem {
            id: id.to_string(),
            kind: self.kind,
            title: self.title.clone(),
            detail: self.detail.clone(),
            session_id: self.session_id.clone(),
            started_at_epoch_ms: self.started_at_epoch_ms,
            cancellable: self.cancel.is_some(),
        }
    }
}

/// A closure-free snapshot of one active-work entry, safe to hand to the HTTP
/// layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveWorkItem {
    /// Registry-unique id (e.g. `bg-7`, `sub-3`, `dturn-2`); also the cancel
    /// handle.
    pub id: String,
    pub kind: ActiveWorkKind,
    pub title: String,
    pub detail: Option<String>,
    /// The chat this work belongs to, when the subsystem that registered it
    /// knows.
    ///
    /// ⚠ **Not decoration** (issue #56): `GET /active_work` shows a row only to
    /// a caller that could open this chat, and a row with `None` only to a
    /// caller that could open a PRIVATE chat, because its title and detail are
    /// some chat's command or prompt and nothing says whose. A registrant that
    /// knows its chat and leaves this `None` hides its own row from that chat's
    /// client.
    pub session_id: Option<String>,
    pub started_at_epoch_ms: u128,
    /// Whether this entry carries a cancel action.
    pub cancellable: bool,
}

/// How a job registered with [`ActiveWorkRegistry::register_job`] ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    /// It ran to the end and succeeded.
    Completed,
    /// It ended in failure. `code` is a stable machine word (for example
    /// `exit_status`), `message` a short sentence for the model.
    Failed { code: String, message: String },
    /// It was stopped before it ended on its own.
    Cancelled,
}

/// One job's end, broadcast once by [`ActiveWorkRegistry::finish_job`].
///
/// ⚠ In-process only. `title` is the job's registered title, which is some
/// chat's command or label, so a subscriber hands an end only to the chat
/// `session_id` names and never serves it to an HTTP caller. An end exists
/// only for a job that named its chat: a job registered with no session
/// broadcasts nothing, because nothing says whose it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobEnded {
    /// The chat the job belongs to.
    pub session_id: String,
    /// The model-facing job id (`job-3`), not the registry id.
    pub job_id: String,
    pub kind: ActiveWorkKind,
    pub title: String,
    pub outcome: JobOutcome,
    /// Whether a wait on this job was in flight when it ended, so whoever was
    /// waiting already saw the end.
    pub seen_by_waiter: bool,
}

/// How many ends the job-end channel keeps for a subscriber that has not read
/// them. A subscriber that falls further behind loses the oldest and reads
/// [`broadcast::error::RecvError::Lagged`]; the registry logs when that starts.
pub const JOB_END_CAPACITY: usize = 256;

/// Process-wide registry of live background jobs and subagents.
pub struct ActiveWorkRegistry {
    entries: Mutex<BTreeMap<String, Entry>>,
    next_id: AtomicU64,
    job_ends: broadcast::Sender<JobEnded>,
    /// Set while the job-end queue is full, so a subscriber that stopped
    /// reading is logged once rather than on every end.
    job_ends_lagging: AtomicBool,
}

impl Default for ActiveWorkRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ActiveWorkRegistry {
    fn new() -> Self {
        Self {
            entries: Mutex::new(BTreeMap::new()),
            next_id: AtomicU64::new(1),
            job_ends: broadcast::channel(JOB_END_CAPACITY).0,
            job_ends_lagging: AtomicBool::new(false),
        }
    }

    /// Register a live unit of work, returning its registry-unique id. The
    /// caller must call [`ActiveWorkRegistry::deregister`] with that id once the
    /// work reaches a terminal state (see also [`ActiveWorkGuard`]).
    pub fn register(
        &self,
        kind: ActiveWorkKind,
        title: impl Into<String>,
        detail: Option<String>,
        session_id: Option<String>,
        cancel: Option<CancelFn>,
    ) -> String {
        self.insert(kind, title.into(), detail, session_id, None, cancel)
    }

    /// Register a job the model knows by `job_id` (`job-3`), returning its
    /// registry-unique id. The caller ends it with
    /// [`ActiveWorkRegistry::finish_job`], which broadcasts its end; a plain
    /// [`ActiveWorkRegistry::deregister`] drops it without one.
    ///
    /// The listed row is exactly the row [`ActiveWorkRegistry::register`]
    /// would list for the same arguments, so `GET /active_work` shows it to
    /// the same callers. `job_id` is never part of it.
    pub fn register_job(
        &self,
        kind: ActiveWorkKind,
        title: impl Into<String>,
        detail: Option<String>,
        session_id: Option<String>,
        job_id: impl Into<String>,
        cancel: Option<CancelFn>,
    ) -> String {
        self.insert(
            kind,
            title.into(),
            detail,
            session_id,
            Some(job_id.into()),
            cancel,
        )
    }

    fn insert(
        &self,
        kind: ActiveWorkKind,
        title: String,
        detail: Option<String>,
        session_id: Option<String>,
        job_id: Option<String>,
        cancel: Option<CancelFn>,
    ) -> String {
        let id = format!(
            "{}-{}",
            kind.id_prefix(),
            self.next_id.fetch_add(1, Ordering::SeqCst)
        );
        let entry = Entry {
            kind,
            title,
            detail,
            session_id,
            job_id,
            started_at_epoch_ms: now_epoch_ms(),
            cancel,
        };
        self.lock().insert(id.clone(), entry);
        id
    }

    /// Drop an entry once its work has finished. Idempotent. Broadcasts
    /// nothing, even for an entry registered with
    /// [`ActiveWorkRegistry::register_job`].
    pub fn deregister(&self, id: &str) {
        self.lock().remove(id);
    }

    /// End a job: deregister it and broadcast one [`JobEnded`].
    ///
    /// The broadcast happens only for a live entry registered with
    /// [`ActiveWorkRegistry::register_job`] whose session is known. The entry
    /// leaves the registry under the lock, so of any number of calls for one
    /// id at most one broadcasts, and a call for an id already finished or
    /// deregistered does nothing. An entry registered with
    /// [`ActiveWorkRegistry::register`] is deregistered with no broadcast.
    pub fn finish_job(&self, id: &str, outcome: JobOutcome, seen_by_waiter: bool) {
        let removed = self.lock().remove(id);
        let Some(entry) = removed else {
            return;
        };
        let (Some(session_id), Some(job_id)) = (entry.session_id, entry.job_id) else {
            return;
        };
        self.broadcast_job_end(JobEnded {
            session_id,
            job_id,
            kind: entry.kind,
            title: entry.title,
            outcome,
            seen_by_waiter,
        });
    }

    /// Receive every job end broadcast from now on.
    ///
    /// The channel keeps [`JOB_END_CAPACITY`] unread ends. A receiver that
    /// falls further behind reads `RecvError::Lagged(n)` once, then the newest
    /// ends; the registry logs when its queue fills.
    pub fn subscribe_job_ends(&self) -> broadcast::Receiver<JobEnded> {
        self.job_ends.subscribe()
    }

    fn broadcast_job_end(&self, end: JobEnded) {
        // `len` counts the ends some live receiver has not read yet. A full
        // queue means this send evicts the oldest of them, so that receiver
        // lags: log it once per stretch rather than on every end.
        if self.job_ends.len() >= JOB_END_CAPACITY {
            if !self.job_ends_lagging.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    capacity = JOB_END_CAPACITY,
                    job_id = %end.job_id,
                    "a job-end subscriber is not reading; the oldest unread job end is dropped"
                );
            }
        } else {
            self.job_ends_lagging.store(false, Ordering::Relaxed);
        }
        // An error only means nothing in this process subscribes (the CLI).
        let _ = self.job_ends.send(end);
    }

    /// Snapshot every live entry, sorted by id (creation order within a kind).
    pub fn list(&self) -> Vec<ActiveWorkItem> {
        self.lock().iter().map(|(id, e)| e.snapshot(id)).collect()
    }

    /// Snapshot the one live entry `id` names, if it still names one.
    ///
    /// `POST /active_work/{id}/cancel` reads the owning chat off this before it
    /// fires anything (issue #56): the id names work, not a chat, and the reach
    /// gate is a question about the chat.
    pub fn get(&self, id: &str) -> Option<ActiveWorkItem> {
        self.lock().get(id).map(|e| e.snapshot(id))
    }

    /// Fire an entry's cancel action. Returns `false` if no such entry exists.
    /// The entry is left in place; the owning subsystem deregisters it when the
    /// work actually reaches a terminal state, so the view keeps showing it as
    /// "stopping" until then.
    pub fn cancel(&self, id: &str) -> bool {
        // Clone the closure out and release the lock before invoking it, so a
        // cancel action never runs (or blocks) while holding the registry.
        let cancel = {
            let entries = self.lock();
            match entries.get(id) {
                Some(entry) => entry.cancel.clone(),
                None => return false,
            }
        };
        if let Some(cancel) = cancel {
            cancel();
        }
        true
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// RAII handle that deregisters its entry on drop — for callers whose work runs
/// inside a single scope (e.g. an awaited subagent task), so an early return or
/// panic can never leak a phantom "still running" entry.
pub struct ActiveWorkGuard {
    id: String,
}

impl ActiveWorkGuard {
    /// Register an entry and return a guard that deregisters it on drop.
    pub fn register(
        kind: ActiveWorkKind,
        title: impl Into<String>,
        detail: Option<String>,
        session_id: Option<String>,
        cancel: Option<CancelFn>,
    ) -> Self {
        let id = active_work().register(kind, title, detail, session_id, cancel);
        Self { id }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for ActiveWorkGuard {
    fn drop(&mut self) {
        active_work().deregister(&self.id);
    }
}

/// The process-wide registry.
pub fn active_work() -> &'static ActiveWorkRegistry {
    static REGISTRY: OnceLock<ActiveWorkRegistry> = OnceLock::new();
    REGISTRY.get_or_init(ActiveWorkRegistry::new)
}

fn now_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::broadcast::error::TryRecvError;

    fn fresh() -> ActiveWorkRegistry {
        ActiveWorkRegistry::new()
    }

    fn start_job(reg: &ActiveWorkRegistry, session_id: Option<&str>, job_id: &str) -> String {
        reg.register_job(
            ActiveWorkKind::BackgroundJob,
            format!("{job_id}: build"),
            Some("cargo build".to_string()),
            session_id.map(str::to_string),
            job_id,
            None,
        )
    }

    /// `finish_job` takes the entry out under the lock, so a second call for
    /// the same id (a cancel racing the supervisor, say) finds nothing and the
    /// chat is told about the end once.
    #[test]
    fn job_end_is_broadcast_once() {
        let reg = fresh();
        let mut ends = reg.subscribe_job_ends();
        let id = start_job(&reg, Some("s-chat"), "job-3");
        assert!(id.starts_with("bg-"), "unexpected prefix: {id}");

        let failed = JobOutcome::Failed {
            code: "exit_status".to_string(),
            message: "exited with status 2".to_string(),
        };
        reg.finish_job(&id, failed.clone(), true);
        reg.finish_job(&id, JobOutcome::Completed, false);

        assert_eq!(
            ends.try_recv(),
            Ok(JobEnded {
                session_id: "s-chat".to_string(),
                job_id: "job-3".to_string(),
                kind: ActiveWorkKind::BackgroundJob,
                title: "job-3: build".to_string(),
                outcome: failed,
                seen_by_waiter: true,
            })
        );
        assert_eq!(ends.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(reg.get(&id), None, "finishing deregisters");
    }

    /// Only `finish_job` reports an end. A cleanup path that just drops the
    /// row (a guard, a path that does not know the outcome) must not make the
    /// chat believe the job ended.
    #[test]
    fn plain_deregister_broadcasts_nothing() {
        let reg = fresh();
        let mut ends = reg.subscribe_job_ends();
        let id = start_job(&reg, Some("s-chat"), "job-4");

        reg.deregister(&id);

        assert_eq!(reg.get(&id), None);
        assert_eq!(ends.try_recv(), Err(TryRecvError::Empty));
    }

    /// A job that names no chat still lists and still deregisters, but its
    /// end is broadcast to no one: nothing says whose it is.
    #[test]
    fn a_job_without_a_session_broadcasts_nothing() {
        let reg = fresh();
        let mut ends = reg.subscribe_job_ends();
        let id = start_job(&reg, None, "job-5");
        assert_eq!(reg.get(&id).map(|i| i.session_id), Some(None));

        reg.finish_job(&id, JobOutcome::Completed, false);

        assert_eq!(reg.get(&id), None, "finishing still deregisters");
        assert_eq!(ends.try_recv(), Err(TryRecvError::Empty));
    }

    /// `GET /active_work` filters rows by their `session_id` (issue #56), so a
    /// job's row must be the row `register` lists for the same arguments: the
    /// new API must not show a row to a caller who could not see it before.
    #[test]
    fn a_job_row_lists_like_a_plain_row() {
        let reg = fresh();
        for session_id in [Some("s-chat"), None] {
            let plain = reg.register(
                ActiveWorkKind::BackgroundJob,
                "job-6: build",
                Some("cargo build".to_string()),
                session_id.map(str::to_string),
                Some(Arc::new(|| {})),
            );
            let job = reg.register_job(
                ActiveWorkKind::BackgroundJob,
                "job-6: build",
                Some("cargo build".to_string()),
                session_id.map(str::to_string),
                "job-6",
                Some(Arc::new(|| {})),
            );
            let plain = reg.get(&plain).unwrap();
            let job = reg.get(&job).unwrap();
            assert!(job.id.starts_with("bg-"), "unexpected prefix: {}", job.id);
            assert_eq!(
                ActiveWorkItem {
                    id: plain.id.clone(),
                    started_at_epoch_ms: plain.started_at_epoch_ms,
                    ..job
                },
                plain
            );
        }
    }

    /// The channel keeps 256 unread ends; the 257th evicts the oldest and the
    /// slow receiver reads `Lagged` before the newest ends.
    #[test]
    fn the_job_end_channel_keeps_256_unread_ends() {
        let reg = fresh();
        let mut ends = reg.subscribe_job_ends();
        // The literal, not the constant: the test pins the capacity itself.
        for n in 0..=256 {
            let id = start_job(&reg, Some("s-chat"), &format!("job-{n}"));
            reg.finish_job(&id, JobOutcome::Completed, false);
        }
        assert_eq!(ends.try_recv(), Err(TryRecvError::Lagged(1)));
        assert_eq!(ends.try_recv().map(|e| e.job_id), Ok("job-1".to_string()));
    }

    #[test]
    fn register_list_deregister_roundtrip() {
        let reg = fresh();
        let id = reg.register(
            ActiveWorkKind::BackgroundJob,
            "job-1: build",
            Some("cargo build".to_string()),
            None,
            None,
        );
        let items = reg.list();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, id);
        assert_eq!(items[0].kind, ActiveWorkKind::BackgroundJob);
        assert_eq!(items[0].title, "job-1: build");
        assert_eq!(items[0].detail.as_deref(), Some("cargo build"));
        assert!(!items[0].cancellable, "no cancel fn was supplied");

        reg.deregister(&id);
        assert!(reg.list().is_empty());
        // Deregistering again is harmless.
        reg.deregister(&id);
    }

    #[test]
    fn ids_are_unique_and_kind_prefixed() {
        let reg = fresh();
        let a = reg.register(ActiveWorkKind::BackgroundJob, "a", None, None, None);
        let b = reg.register(ActiveWorkKind::Subagent, "b", None, None, None);
        let c = reg.register(ActiveWorkKind::BackgroundJob, "c", None, None, None);
        assert!(a.starts_with("bg-"));
        assert!(b.starts_with("sub-"));
        assert!(c.starts_with("bg-"));
        assert_ne!(a, c);
    }

    /// A detached turn's registry id must not be mistakable for the *session
    /// turn id* the server mints.
    ///
    /// `AppState::try_begin_turn_idempotent` names each in-flight turn
    /// `turn-<n>` off its own `TURN_SEQ`, and that id is client-visible on
    /// `SessionBusEvent::TurnStarted`. This registry's ids are also
    /// client-visible (`GET /active_work`) and are the handle for
    /// `POST /active_work/{id}/cancel`, which routes anything without the
    /// `sched:` prefix straight into the registry. Two independent counters
    /// minting the same `turn-<n>` shape means a caller that mixes the two up
    /// silently cancels a *different* detached turn that happens to share the
    /// number — the exact ambiguity `bg`/`sub` were chosen to avoid.
    #[test]
    fn detached_turn_ids_cannot_be_mistaken_for_a_session_turn_id() {
        let reg = fresh();
        let id = reg.register(ActiveWorkKind::DetachedTurn, "t", None, None, None);
        assert!(
            !id.starts_with("turn-"),
            "`{id}` collides with the server's own turn-<n> ids"
        );
        assert!(id.starts_with("dturn-"), "unexpected prefix: {id}");
    }

    /// A job watch's registry id is also the handle the model cancels it by
    /// (`code_execution__watch_job` with `cancel`), so its shape is a contract.
    #[test]
    fn job_watch_ids_are_watch_prefixed_and_named_job_watch() {
        let reg = fresh();
        let id = reg.register(ActiveWorkKind::JobWatch, "w", None, Some("s".into()), None);
        assert!(id.starts_with("watch-"), "unexpected prefix: {id}");
        assert_eq!(reg.get(&id).unwrap().kind.as_str(), "job_watch");
    }

    #[test]
    fn cancel_invokes_closure_and_reports_presence() {
        let reg = fresh();
        let fired = Arc::new(AtomicBool::new(false));
        let fired_c = fired.clone();
        let id = reg.register(
            ActiveWorkKind::Subagent,
            "task",
            None,
            Some("s-parent".to_string()),
            Some(Arc::new(move || fired_c.store(true, Ordering::SeqCst))),
        );
        assert!(reg.list()[0].cancellable);
        assert!(reg.cancel(&id), "known id should report success");
        assert!(fired.load(Ordering::SeqCst), "cancel closure must run");

        // Cancelling keeps the entry listed until the owner deregisters it.
        assert_eq!(reg.list().len(), 1);
        assert!(!reg.cancel("sub-999"), "unknown id should report failure");
    }

    /// `get` is `list` narrowed to one id — the same snapshot, including the
    /// owning chat the cancel route gates on — and `None` once the id names
    /// nothing, including after the owner deregistered it.
    #[test]
    fn get_is_the_listed_snapshot_of_one_entry() {
        let reg = fresh();
        let owned = reg.register(
            ActiveWorkKind::Subagent,
            "task",
            Some("child session c".to_string()),
            Some("s-parent".to_string()),
            Some(Arc::new(|| {})),
        );
        let unowned = reg.register(ActiveWorkKind::ForegroundCommand, "cmd", None, None, None);

        for id in [&owned, &unowned] {
            let listed = reg.list().into_iter().find(|i| &i.id == id);
            assert_eq!(reg.get(id), listed, "{id}");
        }
        assert_eq!(
            reg.get(&owned).and_then(|i| i.session_id).as_deref(),
            Some("s-parent")
        );
        assert_eq!(reg.get(&unowned).map(|i| i.session_id), Some(None));
        assert_eq!(reg.get("sub-999"), None);
        reg.deregister(&owned);
        assert_eq!(reg.get(&owned), None);
    }

    #[test]
    fn cancel_without_closure_is_a_noop_success() {
        let reg = fresh();
        let id = reg.register(ActiveWorkKind::BackgroundJob, "j", None, None, None);
        assert!(reg.cancel(&id), "entry exists even with no cancel action");
    }

    #[test]
    fn list_is_sorted_by_id() {
        let reg = fresh();
        for i in 0..12 {
            reg.register(
                ActiveWorkKind::BackgroundJob,
                format!("j{i}"),
                None,
                None,
                None,
            );
        }
        let items = reg.list();
        let mut sorted = items.clone();
        sorted.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(items, sorted);
    }

    #[test]
    fn guard_deregisters_on_drop() {
        // Uses the process-global registry; assert only on our own entry so the
        // test is robust to other work registered concurrently.
        let before = active_work().list().len();
        {
            let guard =
                ActiveWorkGuard::register(ActiveWorkKind::Subagent, "guarded", None, None, None);
            let id = guard.id().to_string();
            assert!(active_work().list().iter().any(|i| i.id == id));
        }
        assert_eq!(active_work().list().len(), before, "guard must clean up");
    }
}
