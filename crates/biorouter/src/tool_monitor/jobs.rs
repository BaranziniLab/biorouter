use crate::agents::operation_outcome::{OperationOutcome, OperationStatus};
use crate::guardrails::secret_output::redact_text;
use crate::privacy::ProviderTier;
use crate::session::{SessionManager, SessionType};
use biorouter_mcp::active_work::{ActiveWorkKind, JobEnded, JobOutcome, JOB_END_CAPACITY};
use rmcp::model::{CallToolResult, Content, JsonObject};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Notify};
use tokio_util::sync::CancellationToken;

pub(crate) const JOB_META_KEY: &str = "io.biorouter/job";
pub(super) fn is_start(result: &CallToolResult) -> bool {
    result
        .meta
        .as_ref()
        .is_some_and(|meta| meta.get(JOB_META_KEY).is_some())
}

const MAX_PER_SESSION: usize = 64;
const MAX_JOBS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalKind {
    Tool,
    Transfer,
}

impl LocalKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Transfer => "transfer",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum JobCheck {
    Dispatched { tool: String, arguments: JsonObject },
    Local(LocalKind),
}

#[derive(Default)]
struct Delivery {
    holds: usize,
    seen: bool,
    claimed: bool,
    stopped: bool,
    evicted: bool,
}

#[derive(Default)]
struct JobState {
    delivery: Mutex<Delivery>,
    changed: Notify,
}

impl JobState {
    fn delivery(&self) -> MutexGuard<'_, Delivery> {
        self.delivery.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
pub(crate) struct Job {
    pub check: JobCheck,
    pub incarnation: i64,
    pub label: String,
    pub started: Instant,
    pub log_path: Option<String>,
    /// The tier of the call that started the job, which is what its end may wake
    /// the chat with (issue #56).
    pub started_on: ProviderTier,
    state: Arc<JobState>,
}

impl Job {
    fn new(
        check: JobCheck,
        incarnation: i64,
        label: &str,
        log_path: Option<String>,
        started_on: ProviderTier,
    ) -> Self {
        let (fallback, label_limit) = match &check {
            JobCheck::Dispatched { .. } => ("shell job", 40),
            JobCheck::Local(LocalKind::Tool) => ("tool job", 256),
            JobCheck::Local(LocalKind::Transfer) => ("transfer job", 256),
        };
        let label = if redact_text(label).is_some() {
            fallback.to_owned()
        } else {
            label.chars().take(label_limit).collect()
        };
        Self {
            check,
            incarnation,
            label,
            started: Instant::now(),
            log_path,
            started_on,
            state: Arc::new(JobState::default()),
        }
    }

    pub(crate) fn wake_muted(&self) -> bool {
        self.state.delivery().stopped
    }

    pub(crate) async fn claim_delivery_when_unheld(&self) -> bool {
        loop {
            let changed = self.state.changed.notified();
            {
                let mut delivery = self.state.delivery();
                if delivery.seen || delivery.claimed || delivery.evicted {
                    return false;
                }
                if delivery.holds == 0 {
                    delivery.claimed = true;
                    return true;
                }
            }
            changed.await;
        }
    }

    fn hold(&self) -> JobHold {
        self.state.delivery().holds += 1;
        JobHold(self.clone())
    }

    pub(crate) fn mark_seen(&self) {
        self.state.delivery().seen = true;
        self.state.changed.notify_waiters();
    }

    fn evict(&self) {
        self.state.delivery().evicted = true;
        self.state.changed.notify_waiters();
    }
}

pub(crate) struct JobHold(Job);

impl JobHold {
    pub(crate) fn job(&self) -> &Job {
        &self.0
    }

    pub(crate) fn mark_seen(&self) {
        self.0.mark_seen();
    }
}

impl Drop for JobHold {
    fn drop(&mut self) {
        self.0.state.delivery().holds -= 1;
        self.0.state.changed.notify_waiters();
    }
}

#[derive(Default)]
struct JobTable {
    entries: VecDeque<(String, String, Job)>,
}

impl JobTable {
    fn lookup(&self, session: &str, id: &str, incarnation: i64) -> Option<Job> {
        self.entries.iter().find_map(|(owner, job_id, job)| {
            (owner == session && job_id == id && job.incarnation == incarnation)
                .then(|| job.clone())
        })
    }

    fn evict(&mut self, index: usize) {
        if let Some((_, _, job)) = self.entries.remove(index) {
            job.evict();
        }
    }

    fn insert(&mut self, session: &str, id: &str, job: Job) -> bool {
        if session.is_empty() || self.lookup(session, id, job.incarnation).is_some() {
            return false;
        }
        let mut owned = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, (owner, _, _))| owner == session);
        if let Some((oldest, _)) = owned.next() {
            if owned.count() >= MAX_PER_SESSION - 1 {
                self.evict(oldest);
            }
        }
        if self.entries.len() >= MAX_JOBS {
            self.evict(0);
        }
        self.entries.push_back((session.into(), id.into(), job));
        true
    }
}

static JOBS: LazyLock<Mutex<JobTable>> = LazyLock::new(Mutex::default);
static FINISHED: LazyLock<broadcast::Sender<JobEnded>> =
    LazyLock::new(|| broadcast::channel(JOB_END_CAPACITY).0);

fn table() -> MutexGuard<'static, JobTable> {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) async fn incarnation(session_id: &str) -> Option<i64> {
    if session_id.is_empty() {
        return None;
    }
    SessionManager::instance()
        .session_incarnation(session_id)
        .await
        .ok()
        .flatten()
}

pub(crate) fn lookup_at(session_id: &str, job_id: &str, incarnation: i64) -> Option<Job> {
    table().lookup(session_id, job_id, incarnation)
}

pub(crate) async fn hold(session_id: &str, job_id: &str) -> Option<JobHold> {
    let incarnation = incarnation(session_id).await?;
    table()
        .lookup(session_id, job_id, incarnation)
        .map(|job| job.hold())
}

pub(crate) fn mark_seen_at(session_id: &str, job_id: &str, incarnation: i64) {
    if let Some(job) = lookup_at(session_id, job_id, incarnation) {
        job.mark_seen();
    }
}

pub(crate) fn subscribe_finished() -> broadcast::Receiver<JobEnded> {
    FINISHED.subscribe()
}

pub(crate) fn finished(session_id: &str, job_id: &str, outcome: JobOutcome) {
    if !session_id.is_empty() {
        // A worker can finish before its start response records the job.
        let _ = FINISHED.send(JobEnded {
            session_id: session_id.into(),
            job_id: job_id.into(),
            kind: ActiveWorkKind::BackgroundTool,
            title: String::new(),
            outcome,
            seen_by_waiter: false,
        });
    }
}

fn record(session_id: &str, job_id: &str, job: Job, creating: CancellationToken) {
    if !table().insert(session_id, job_id, job.clone()) {
        return;
    }
    let Some(services) = crate::workspace_services::get() else {
        return;
    };
    if !services.is_turn_active(session_id) {
        return;
    }
    if creating.is_cancelled() {
        job.state.delivery().stopped = true;
        return;
    }
    let session_id = session_id.to_owned();
    let state = Arc::downgrade(&job.state);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                () = creating.cancelled() => {
                    if services.is_turn_active(&session_id) {
                        if let Some(state) = state.upgrade() {
                            state.delivery().stopped = true;
                        }
                    }
                    break;
                }
                () = tokio::time::sleep(Duration::from_millis(100)) => {
                    if state.strong_count() == 0 || !services.is_turn_active(&session_id) {
                        break;
                    }
                }
            }
        }
    });
}

fn set_meta(result: &mut CallToolResult, id: &str, check: Value) {
    result
        .meta
        .get_or_insert_with(|| rmcp::model::Meta(JsonObject::new()))
        .0
        .insert(
            JOB_META_KEY.to_owned(),
            json!({"version": 1, "id": id, "check": check}),
        );
}

async fn append_finish_line(
    session_id: &str,
    job_id: &str,
    incarnation: i64,
    result: &mut CallToolResult,
) {
    if crate::workspace_services::get().is_none() {
        return;
    }
    let is_user = SessionManager::instance()
        .session_for_history(session_id, incarnation, false, |session| {
            session.session_type == SessionType::User
        })
        .await
        .is_ok_and(|session| session.is_some());
    if is_user {
        result.content.push(Content::text(format!(
            "Biorouter tells you when {job_id} ends, so you can end your turn."
        )));
    }
}

pub(crate) async fn record_local(
    session_id: &str,
    job_id: &str,
    incarnation: i64,
    (kind, label): (LocalKind, &str),
    started_on: ProviderTier,
    creating: CancellationToken,
    result: &mut CallToolResult,
) {
    result.structured_content = Some(json!({"job_id": job_id, "kind": kind.as_str()}));
    set_meta(result, job_id, json!({"local": kind.as_str()}));
    record(
        session_id,
        job_id,
        Job::new(JobCheck::Local(kind), incarnation, label, None, started_on),
        creating,
    );
    append_finish_line(session_id, job_id, incarnation, result).await;
}

fn dispatched_start<'a>(
    tool: &str,
    result: &'a CallToolResult,
) -> Option<(&'a str, JobCheck, Option<String>)> {
    if result.is_error == Some(true) {
        return None;
    }
    let (extension, _) = tool.rsplit_once("__")?;
    let meta = result.meta.as_ref()?.get(JOB_META_KEY)?;
    let id = meta.get("id")?.as_str()?;
    let body = result.structured_content.as_ref()?;
    if meta.get("version")?.as_u64()? != 1
        || id.is_empty()
        || body.get("job_id")?.as_str()? != id
        || body.get("kind")?.as_str()? != "shell"
    {
        return None;
    }
    let check = meta.get("check")?;
    let name = check.get("tool")?.as_str()?;
    let arguments = check.get("arguments")?.as_object()?;
    if name.contains("__") || name.is_empty() || arguments.get("job_id")?.as_str()? != id {
        return None;
    }
    let log_path = body
        .get("log_path")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some((
        id,
        JobCheck::Dispatched {
            tool: format!("{extension}__{name}"),
            arguments: arguments.clone(),
        },
        log_path,
    ))
}

pub(crate) async fn observe(
    session_id: &str,
    incarnation: i64,
    tool: &str,
    arguments: Option<&JsonObject>,
    started_on: ProviderTier,
    creating: &CancellationToken,
    result: &mut CallToolResult,
) {
    if tool == "developer__shell_status" {
        if super::poll_pacing::is_watch_check() {
            return;
        }
        if let Some(operation) = OperationOutcome::from_call(result) {
            let matching = arguments
                .and_then(|args| args.get("job_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                == Some(operation.id.as_str());
            if matching
                && matches!(
                    operation.status,
                    OperationStatus::Completed
                        | OperationStatus::Failed
                        | OperationStatus::Cancelled
                )
            {
                mark_seen_at(session_id, &operation.id, incarnation);
            }
        }
        return;
    }
    let Some((job_id, check, log_path)) = dispatched_start(tool, result) else {
        return;
    };
    let job_id = job_id.to_owned();
    let label = arguments
        .and_then(|args| args.get("label").or_else(|| args.get("command")))
        .and_then(Value::as_str)
        .unwrap_or("shell job");
    record(
        session_id,
        &job_id,
        Job::new(check, incarnation, label, log_path, started_on),
        creating.clone(),
    );
    append_finish_line(session_id, &job_id, incarnation, result).await;
}

#[cfg(test)]
pub(crate) fn remember_for_test(session_id: &str, job_id: &str, incarnation: i64, check: JobCheck) {
    table().insert(
        session_id,
        job_id,
        Job::new(check, incarnation, "test", None, ProviderTier::Public),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(incarnation: i64) -> Job {
        Job::new(
            JobCheck::Local(LocalKind::Tool),
            incarnation,
            "build",
            None,
            ProviderTier::Public,
        )
    }

    fn synthetic_credential_after(prefix: &str) -> String {
        format!("{prefix}{}{}", "AKIA", "FAKEFAKEFAKE0000")
    }

    #[tokio::test]
    async fn finish_label_checks_both_shell_fields_before_truncation() {
        let session = "finish-label-shell-fixture";
        let secret = synthetic_credential_after(&"x ".repeat(17));
        assert!(crate::guardrails::secret_output::redact_text(&secret).is_some());
        for (id, field, value, expected) in [
            ("job-label", "label", secret.as_str(), "shell job"),
            ("job-command", "command", secret.as_str(), "shell job"),
            ("job-normal", "label", "build docs", "build docs"),
        ] {
            let args = JsonObject::from_iter([(field.to_owned(), json!(value))]);
            let mut result = CallToolResult::success(vec![]);
            result.structured_content = Some(json!({"job_id": id, "kind": "shell"}));
            set_meta(
                &mut result,
                id,
                json!({
                    "tool": "shell_status", "arguments": {"job_id": id}
                }),
            );
            observe(
                session,
                1,
                "developer__shell",
                Some(&args),
                ProviderTier::Public,
                &CancellationToken::new(),
                &mut result,
            )
            .await;
            assert!(lookup_at(session, id, 1).unwrap().label == expected);
        }
    }

    #[test]
    fn local_finish_label_checks_the_full_title_before_truncation() {
        let secret = synthetic_credential_after(&"x ".repeat(125));
        assert!(crate::guardrails::secret_output::redact_text(&secret).is_some());
        let job = Job::new(
            JobCheck::Local(LocalKind::Tool),
            1,
            &secret,
            None,
            ProviderTier::Public,
        );
        assert!(job.label == "tool job");
        assert_eq!(example(1).label, "build");
    }

    #[test]
    fn another_chats_job_id_is_unknown() {
        let mut table = JobTable::default();
        table.insert("owner", "job", example(1));
        assert!(table.lookup("owner", "job", 1).is_some());
        assert!(table.lookup("other", "job", 1).is_none());
        assert!(table.lookup("owner", "job", 2).is_none());
    }

    #[test]
    fn the_oldest_job_is_evicted_per_session() {
        let mut table = JobTable::default();
        table.insert("other", "0", example(1));
        for index in 0..=MAX_PER_SESSION {
            table.insert("owner", &index.to_string(), example(1));
        }
        assert!(table.lookup("owner", "0", 1).is_none());
        assert!(table.lookup("owner", "1", 1).is_some());
        assert!(table.lookup("other", "0", 1).is_some());
    }

    #[tokio::test]
    async fn a_wait_suppresses_delivery_only_when_it_saw_the_end() {
        let job = example(1);
        let hold = job.hold();
        let claim = job.claim_delivery_when_unheld();
        tokio::pin!(claim);
        assert!(futures::poll!(&mut claim).is_pending());
        drop(hold);
        assert!(claim.await);
        assert!(!job.claim_delivery_when_unheld().await);

        let job = example(1);
        let hold = job.hold();
        hold.mark_seen();
        drop(hold);
        assert!(!job.claim_delivery_when_unheld().await);
    }

    #[test]
    fn a_start_result_records_its_check_qualified_by_extension() {
        let mut result = CallToolResult::success(vec![]);
        result.structured_content = Some(json!({"job_id": "job-1", "kind": "shell"}));
        set_meta(
            &mut result,
            "job-1",
            json!({
                "tool": "shell_status", "arguments": {"job_id": "job-1"}
            }),
        );
        let (_, JobCheck::Dispatched { tool, .. }, _) =
            dispatched_start("developer__shell", &result).unwrap()
        else {
            panic!("expected a dispatched check");
        };
        assert_eq!(tool, "developer__shell_status");
        set_meta(
            &mut result,
            "job-1",
            json!({
                "tool": "other__shell_status", "arguments": {"job_id": "job-1"}
            }),
        );
        assert!(dispatched_start("developer__shell", &result).is_none());
    }

    #[tokio::test]
    async fn a_direct_terminal_status_marks_only_its_chat_incarnation_seen() {
        let session = "job-status-fixture";
        let job_id = "job-1";
        remember_for_test(session, job_id, 1, JobCheck::Local(LocalKind::Tool));
        remember_for_test(session, job_id, 2, JobCheck::Local(LocalKind::Tool));
        let args = json!({"job_id": " job-1 "});
        let mut result = CallToolResult::success(vec![]);
        result.meta = Some(rmcp::model::Meta(JsonObject::from_iter([(
            "io.biorouter/operation".to_owned(),
            json!({"version": 1, "id": job_id, "status": "completed"}),
        )])));
        observe(
            session,
            1,
            "developer__shell_status",
            args.as_object(),
            ProviderTier::Public,
            &CancellationToken::new(),
            &mut result,
        )
        .await;
        assert!(
            !lookup_at(session, job_id, 1)
                .unwrap()
                .claim_delivery_when_unheld()
                .await
        );
        assert!(
            lookup_at(session, job_id, 2)
                .unwrap()
                .claim_delivery_when_unheld()
                .await
        );
    }

    #[test]
    fn a_start_without_a_session_records_nothing() {
        let mut table = JobTable::default();
        assert!(!table.insert("", "job", example(1)));
        assert!(table.entries.is_empty());
    }
}
