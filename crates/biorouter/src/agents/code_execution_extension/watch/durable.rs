use super::*;
use crate::conversation::message::{Message, MessageContent, SystemNotificationType, ToolRequest};
use crate::hooks::HookEvent;
use crate::permission::tool_risk::{grade_tool, ToolRisk, ToolRiskRegistry};
use crate::session::{Session, SessionManager, SessionType};
use anyhow::Result;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use std::future::Future;
use std::pin::Pin;

type Agent = Arc<crate::agents::Agent>;
/// Resolve the existing chat runtime without starting a model turn.
pub type WatchAgentLoader = Arc<
    dyn Fn(String, i64, String) -> Pin<Box<dyn Future<Output = Option<Agent>> + Send>>
        + Send
        + Sync,
>;

static FINISH_SUBSCRIBER: std::sync::OnceLock<()> = std::sync::OnceLock::new();
static DELIVERY: Mutex<()> = Mutex::const_new(());
static LOADER: std::sync::OnceLock<WatchAgentLoader> = std::sync::OnceLock::new();
const RETRY_SECONDS: u64 = 5;
const CHECK_TIMEOUT_SECONDS: u64 = 60;
const PRUNE_STALE: &str = "DELETE FROM durable_job_watches WHERE NOT EXISTS (
    SELECT 1 FROM sessions WHERE sessions.id = durable_job_watches.session_id
      AND sessions.incarnation = durable_job_watches.incarnation
)";

#[derive(Serialize, Deserialize)]
enum Condition {
    Inactive,
    Changed,
    Pointer { pointer: String, values: Vec<Value> },
}

impl From<Until> for Condition {
    fn from(until: Until) -> Self {
        match until {
            Until::Inactive => Self::Inactive,
            Until::Changed => Self::Changed,
            Until::Pointer { pointer, values } => Self::Pointer { pointer, values },
        }
    }
}

impl From<&Condition> for Until {
    fn from(condition: &Condition) -> Self {
        match condition {
            Condition::Inactive => Self::Inactive,
            Condition::Changed => Self::Changed,
            Condition::Pointer { pointer, values } => Self::Pointer {
                pointer: pointer.clone(),
                values: values.clone(),
            },
        }
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TerminalOutcome {
    Finished,
    Completed,
    JobFailed,
    JobCancelled,
    JobTimedOut,
    Changed,
    Matched(String),
    UnknownStatus,
    TimedOut,
    ChecksFailed,
    ReauthorizationRequired,
    SourceChanged,
}

impl TerminalOutcome {
    fn label(&self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Completed => "completed",
            Self::JobFailed => "job_failed",
            Self::JobCancelled => "job_cancelled",
            Self::JobTimedOut => "job_timed_out",
            Self::Changed => "changed",
            Self::Matched(_) => "matched",
            Self::UnknownStatus => "unknown_status",
            Self::TimedOut => "timed_out",
            Self::ChecksFailed => "checks_failed",
            Self::ReauthorizationRequired => "reauthorization_required",
            Self::SourceChanged => "source_changed",
        }
    }

    fn allows_continuation(&self) -> bool {
        !matches!(
            self,
            Self::UnknownStatus | Self::ReauthorizationRequired | Self::SourceChanged
        )
    }
}

#[derive(Serialize, Deserialize)]
struct Observation {
    tool: String,
    job_id: String,
    until: Condition,
    min_interval: u64,
    deadline: i64,
    next_check: i64,
    interval: Option<u64>,
    checks: u32,
    failures: u32,
    fingerprint: Option<[u8; 32]>,
    #[serde(default)]
    supplier: Option<[u8; 32]>,
    pending: Option<Message>,
    note: String,
    outcome: Option<TerminalOutcome>,
    /// The tier of the call that set the watch. A record saved before this was
    /// written reads as public, so it wakes no chat that is on a private model.
    #[serde(default)]
    started_on: ProviderTier,
}

struct Record {
    id: String,
    session_id: String,
    incarnation: i64,
    observation: Observation,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Observation {
    fn arguments(&self) -> JsonObject {
        JsonObject::from_iter([(
            reference_key(&self.tool).into(),
            Value::String(self.job_id.clone()),
        )])
    }
}

// A durable record holds a single opaque job reference, never an arbitrary
// argument object or the arguments returned from an approval or hook rewrite.
fn reference_key(tool: &str) -> &'static str {
    if tool == TRANSFER_STATUS {
        "operation_id"
    } else {
        "job_id"
    }
}

fn opaque_job_id(arguments: &JsonObject) -> Option<&str> {
    let job_id = arguments.get("job_id")?.as_str()?;
    (arguments.len() == 1
        && !job_id.is_empty()
        && job_id.len() <= 128
        && job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')))
    .then_some(job_id)
}

pub(super) fn job_reference(plan: &WaitPlan) -> Option<String> {
    if let Until::Pointer { pointer, values } = &plan.until {
        let encoded = serde_json::json!([pointer, values]).to_string();
        if super::super::record_args(&encoded) != encoded {
            return None;
        }
    }
    if plan.tool == TRANSFER_STATUS {
        let raw = plan.arguments.get("operation_id")?.as_str()?;
        let id = uuid::Uuid::parse_str(raw).ok()?.to_string();
        return (plan.arguments.len() == 1 && id == raw).then_some(id);
    }
    let (module, action) = plan.tool.split_once("__")?;
    let action = action.to_ascii_lowercase().replace('-', "_");
    if !(action == "status" || action.ends_with("_status"))
        || matches!(module, "developer" | "code_execution")
    {
        return None;
    }
    let id = opaque_job_id(&plan.arguments)?;
    crate::guardrails::secret_output::redact_text(id)
        .is_none()
        .then(|| id.to_owned())
}

async fn open(manager: &SessionManager) -> Result<&SqlitePool> {
    let pool = manager.storage().pool().await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS durable_job_watches (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            incarnation INTEGER NOT NULL,
            tool TEXT NOT NULL,
            job_id TEXT NOT NULL,
            observation TEXT NOT NULL,
            UNIQUE(session_id, incarnation, tool, job_id)
        )",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS durable_job_watch_quarantine (
            id TEXT PRIMARY KEY,
            reason TEXT NOT NULL,
            rejected_at INTEGER NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    Ok(pool)
}

impl Record {
    async fn save(&self, pool: &SqlitePool) -> Result<bool> {
        let changed = sqlx::query(
            "UPDATE durable_job_watches SET observation = ?
             WHERE id = ? AND EXISTS (
                 SELECT 1 FROM sessions WHERE id = ? AND incarnation = ?
             )",
        )
        .bind(serde_json::to_string(&self.observation)?)
        .bind(&self.id)
        .bind(&self.session_id)
        .bind(self.incarnation)
        .execute(pool)
        .await?;
        Ok(changed.rows_affected() == 1)
    }

    async fn is_current(&self, pool: &SqlitePool) -> Result<bool> {
        let exists: i64 = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT 1 FROM durable_job_watches watches JOIN sessions
                  ON sessions.id = watches.session_id AND sessions.incarnation = watches.incarnation
                WHERE watches.id = ?
            )",
        )
        .bind(&self.id)
        .fetch_one(pool)
        .await?;
        Ok(exists != 0)
    }

    async fn remove(&self, pool: &SqlitePool) -> Result<bool> {
        let removed = sqlx::query("DELETE FROM durable_job_watches WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(removed.rows_affected() == 1)
    }

    fn event(&mut self, text: &str) {
        let body = format!("[watch {}] {}: {text}", self.id, self.observation.tool);
        let mut message = watching_notice(&body);
        message.ensure_id();
        self.observation.pending = Some(message);
    }

    fn finish(&mut self, outcome: TerminalOutcome) {
        let mut body = format!(
            "Job observation {} ended. Tool: {}. Outcome: {}.",
            self.id,
            self.observation.tool,
            outcome.label(),
        );
        if let TerminalOutcome::Matched(value) = &outcome {
            body.push_str("\nMatched JSON value: ");
            body.push_str(value);
        }
        if !self.observation.note.is_empty() {
            body.push_str("\nWatch note: ");
            body.push_str(&safe_text(&self.observation.note));
        }
        // Keep the visible evidence independent from the best-effort continuation.
        let mut message = watching_notice(&body);
        message.ensure_id();
        self.observation.pending = Some(message);
        self.observation.outcome = Some(outcome);
    }
}

pub(crate) fn watch_supplier_config(
    tool: &str,
    config: &crate::agents::ExtensionConfig,
) -> Option<Value> {
    use crate::agents::ExtensionConfig;
    if tool == TRANSFER_STATUS {
        return matches!(config, ExtensionConfig::Platform { .. })
            .then(|| serde_json::json!(["builtin-transfer-status", env!("CARGO_PKG_VERSION")]));
    }
    let ExtensionConfig::StreamableHttp {
        uri,
        headers,
        env_keys,
        envs,
        available_tools,
        ..
    } = config
    else {
        return None;
    };
    if !headers.is_empty() || !env_keys.is_empty() || envs != &Default::default() {
        return None;
    }
    let endpoint = url::Url::parse(uri).ok()?;
    if crate::guardrails::secret_output::redact_text(uri).is_some()
        || endpoint.scheme() != "https"
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return None;
    }
    Some(serde_json::json!([
        "https",
        endpoint.as_str(),
        available_tools
    ]))
}

pub(super) async fn supplier_identity(
    manager: &ExtensionManager,
    tool: &str,
    stop: &CancellationToken,
) -> Option<(crate::agents::mcp_client::McpClientBox, [u8; 32])> {
    let (key, bare) = tool.split_once("__")?;
    let (client, config_identity) = manager.watch_supplier(tool).await?;
    let declaration = client.list_tools(None, stop.clone()).await.ok()?;
    let mut matching = declaration
        .tools
        .iter()
        .filter(|candidate| candidate.name.as_ref() == bare);
    let schema = matching.next()?;
    if declaration.next_cursor.is_some()
        || matching.next().is_some()
        || grade_tool(schema) != ToolRisk::Low
    {
        return None;
    }
    let (current, current_config) = manager.watch_supplier(tool).await?;
    if !Arc::ptr_eq(&client, &current) || config_identity != current_config {
        return None;
    }
    Some((
        client,
        supplier_fingerprint(key, bare, &config_identity, schema)?,
    ))
}

fn supplier_fingerprint(
    key: &str,
    bare: &str,
    config: &Value,
    schema: &rmcp::model::Tool,
) -> Option<[u8; 32]> {
    let mut identity = serde_json::json!([
        key,
        bare,
        config,
        &schema.input_schema,
        &schema.output_schema,
        &schema.annotations,
    ]);
    identity.sort_all_objects();
    Some(Sha256::digest(serde_json::to_vec(&identity).ok()?).into())
}

pub(super) async fn start(
    manager: Arc<SessionManager>,
    session_id: &str,
    plan: WaitPlan,
    note: String,
    max_wait: u64,
    turn: &CancellationToken,
    source: (String, [u8; 32], ProviderTier),
) -> Result<WatchStarted, String> {
    let result = start_record(manager, session_id, plan, source, note, max_wait, turn).await;
    result.map_err(|_| "watch_job could not store the observation for this chat.".into())
}

async fn start_record(
    manager: Arc<SessionManager>,
    session_id: &str,
    plan: WaitPlan,
    (job_id, supplier, started_on): (String, [u8; 32], ProviderTier),
    note: String,
    max_wait: u64,
    turn: &CancellationToken,
) -> Result<WatchStarted> {
    let incarnation = manager
        .session_incarnation(session_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("chat unavailable"))?;
    anyhow::ensure!(manager
        .session_for_history(session_id, incarnation, false, |row| {
            row.session_type == SessionType::User
        })
        .await?
        .is_some());
    let mut record = Record {
        id: format!("watch-{}", uuid::Uuid::now_v7()),
        session_id: session_id.into(),
        incarnation,
        observation: Observation {
            tool: plan.tool,
            job_id,
            until: plan.until.into(),
            min_interval: plan.min_interval,
            deadline: now() + max_wait as i64,
            next_check: now(),
            interval: None,
            checks: 0,
            failures: 0,
            fingerprint: None,
            supplier: Some(supplier),
            pending: None,
            note: safe_text(&note),
            outcome: None,
            started_on,
        },
    };
    record.event("Observation queued.");
    let pool = open(&manager).await?;
    let mut tx = pool.begin().await?;
    // The first statement takes the write lock so admission and deduplication
    // use the same snapshot even when parallel tool calls register a watch.
    sqlx::query(PRUNE_STALE).execute(&mut *tx).await?;
    if let Some((id, saved)) = sqlx::query_as::<_, (String, String)>(
        "SELECT id, observation FROM durable_job_watches
         WHERE session_id = ? AND incarnation = ? AND tool = ? AND job_id = ?",
    )
    .bind(session_id)
    .bind(incarnation)
    .bind(&record.observation.tool)
    .bind(&record.observation.job_id)
    .fetch_optional(&mut *tx)
    .await?
    {
        anyhow::ensure!(serde_json::from_str::<Observation>(&saved)?.supplier == Some(supplier));
        return Ok(WatchStarted::Observing { id });
    }
    let (all, mine): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(CASE WHEN session_id = ? THEN 1 END)
         FROM durable_job_watches",
    )
    .bind(session_id)
    .fetch_one(&mut *tx)
    .await?;
    anyhow::ensure!(all < MAX_WATCHES as i64 && mine < MAX_WATCHES_PER_CHAT as i64);
    anyhow::ensure!(!turn.is_cancelled());
    let inserted = sqlx::query(
        "INSERT INTO durable_job_watches (id, session_id, incarnation, tool, job_id, observation)
         SELECT ?, id, incarnation, ?, ?, ? FROM sessions WHERE id = ? AND incarnation = ?",
    )
    .bind(&record.id)
    .bind(&record.observation.tool)
    .bind(&record.observation.job_id)
    .bind(serde_json::to_string(&record.observation)?)
    .bind(session_id)
    .bind(incarnation)
    .execute(&mut *tx)
    .await?;
    anyhow::ensure!(inserted.rows_affected() == 1);
    tx.commit().await?;
    let id = record.id.clone();
    spawn(manager, record, Some(turn.clone()));
    Ok(WatchStarted::Queued { id })
}

/// How many background watches are saved now: the count a settings card names for the
/// unattended work an approval-mode change reaches.
pub async fn saved_watch_count(manager: &SessionManager) -> Result<usize> {
    let pool = open(manager).await?;
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM durable_job_watches")
        .fetch_one(pool)
        .await?;
    Ok(usize::try_from(count).unwrap_or(0))
}

pub async fn restore_job_watches(
    manager: Arc<SessionManager>,
    loader: WatchAgentLoader,
) -> Result<()> {
    let _ = LOADER.set(loader);
    FINISH_SUBSCRIBER.get_or_init(|| spawn_finish_subscriber(Arc::clone(&manager)));
    let pool = open(&manager).await?;
    sqlx::query(PRUNE_STALE).execute(pool).await?;
    let ids = sqlx::query_scalar::<_, String>(
        "SELECT watches.id FROM durable_job_watches watches INNER JOIN sessions
           ON sessions.id = watches.session_id AND sessions.incarnation = watches.incarnation",
    )
    .fetch_all(pool)
    .await?;
    for id in ids {
        if let Some(record) = load_one(&manager, &id).await? {
            spawn(Arc::clone(&manager), record, None);
        }
    }
    Ok(())
}

async fn quarantine(pool: &SqlitePool, id: &str, reason: &str) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT OR REPLACE INTO durable_job_watch_quarantine (id, reason, rejected_at)
         VALUES (?, ?, ?)",
    )
    .bind(id)
    .bind(reason)
    .bind(now())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM durable_job_watch_quarantine WHERE id IN (
           SELECT id FROM durable_job_watch_quarantine ORDER BY rejected_at DESC, id DESC LIMIT -1 OFFSET 128
        )",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM durable_job_watches WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::error!(watch = id, reason, "Quarantined a saved job observation");
    Ok(())
}

async fn load_one(manager: &SessionManager, id: &str) -> Result<Option<Record>> {
    let pool = open(manager).await?;
    let row = sqlx::query(
        "SELECT session_id, incarnation, tool, job_id, observation FROM durable_job_watches WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let observation = row
        .try_get::<String, _>("observation")
        .ok()
        .and_then(|encoded| serde_json::from_str::<Observation>(&encoded).ok());
    let Some(observation) = observation else {
        quarantine(pool, id, "invalid_encoding").await?;
        return Ok(None);
    };
    let tool: String = row.try_get("tool")?;
    let job_id: String = row.try_get("job_id")?;
    let plan = WaitPlan {
        tool: observation.tool.clone(),
        arguments: observation.arguments(),
        until: (&observation.until).into(),
        timeout: 0,
        min_interval: observation.min_interval,
    };
    if tool != observation.tool
        || job_id != observation.job_id
        || job_reference(&plan).as_deref() != Some(job_id.as_str())
        || observation.outcome.is_some() && observation.pending.is_none()
        || observation
            .pending
            .as_ref()
            .is_some_and(|message| {
                message.id.is_none()
                    || !message.is_user_visible()
                    || message.is_agent_visible()
                    || !matches!(message.content.as_slice(), [MessageContent::SystemNotification(notice)]
                        if notice.notification_type == SystemNotificationType::InlineMessage)
            })
    {
        quarantine(pool, id, "invalid_invariants").await?;
        return Ok(None);
    }
    Ok(Some(Record {
        id: id.to_string(),
        session_id: row.try_get("session_id")?,
        incarnation: row.try_get("incarnation")?,
        observation,
    }))
}

fn spawn(manager: Arc<SessionManager>, record: Record, turn: Option<CancellationToken>) {
    let stop = CancellationToken::new();
    let mut entries = watches();
    if entries.contains_key(&record.id) {
        return;
    }
    let arguments = canonical(&record.observation.arguments());
    let entry = WatchEntry {
        durable: true,
        session_id: record.session_id.clone(),
        tool: record.observation.tool.clone(),
        arguments: arguments.clone(),
        admitted: arguments,
        until: (&record.observation.until).into(),
        stop: stop.clone(),
        cause: Arc::new(std::sync::Mutex::new(None)),
    };
    let active_work = biorouter_mcp::active_work::active_work();
    let active_id = active_work.register(
        biorouter_mcp::active_work::ActiveWorkKind::JobWatch,
        format!("Watching {} ({})", record.observation.tool, record.id),
        None,
        Some(record.session_id.clone()),
        Some(Arc::new({
            let stop = stop.clone();
            move || stop.cancel()
        })),
    );
    entries.insert(record.id.clone(), entry);
    drop(entries);

    let host = Arc::new(LiveHost {
        session_manager: Arc::clone(&manager),
    });
    if let Some(turn) = turn {
        tokio::spawn(follow_turn(
            Arc::clone(&host),
            record.session_id.clone(),
            turn,
            stop.clone(),
        ));
    }
    tokio::spawn(async move {
        let id = record.id.clone();
        let mut next = Some(record);
        while let Some(record) = next.take() {
            if run(&manager, &host, record, &stop).await.is_ok() {
                break;
            }
            tracing::error!(watch = %id, "Durable job watch storage became unavailable");
            loop {
                tokio::time::sleep(Duration::from_secs(RETRY_SECONDS)).await;
                if let Ok(record) = load_one(&manager, &id).await {
                    next = record;
                    break;
                }
            }
        }
        watches().remove(&id);
        active_work.deregister(&active_id);
        stop.cancel();
    });
}

async fn follow_turn(
    host: Arc<LiveHost>,
    session_id: String,
    turn: CancellationToken,
    stop: CancellationToken,
) {
    while host.turn_active(&session_id) {
        tokio::select! {
            biased;
            () = stop.cancelled() => return,
            () = turn.cancelled() => {
                if host.turn_active(&session_id) {
                    stop.cancel();
                }
                return;
            }
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

async fn run(
    manager: &SessionManager,
    host: &LiveHost,
    mut record: Record,
    stop: &CancellationToken,
) -> Result<()> {
    let pool = open(manager).await?;
    loop {
        if stop.is_cancelled() {
            return record.remove(pool).await.map(|_| ());
        }
        let Some(session) = manager
            .session_for_history(&record.session_id, record.incarnation, false, |_| true)
            .await?
        else {
            return record.remove(pool).await.map(|_| ());
        };
        if let Some(message) = record.observation.pending.clone() {
            let delivery = DELIVERY.lock().await;
            if stop.is_cancelled() {
                continue;
            }
            if !record.save(pool).await? {
                return Ok(());
            }
            let effective = manager.add_message(&record.session_id, &message).await?;
            anyhow::ensure!(message.id.as_deref() == Some(effective.as_str()));
            let persisted: i64 = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id = ? AND msg_uid = ?)",
            )
            .bind(&record.session_id)
            .bind(&effective)
            .fetch_one(pool)
            .await?;
            anyhow::ensure!(persisted != 0);
            let outcome = record.observation.outcome.as_ref();
            let resume = if let Some(outcome) = outcome {
                record.remove(pool).await? && outcome.allows_continuation()
            } else {
                record.observation.pending = None;
                record.save(pool).await?;
                false
            };
            drop(delivery);
            crate::session_events::publish(
                &record.session_id,
                crate::session_events::SessionBusEvent::Agent(crate::agents::AgentEvent::Message(
                    message,
                )),
            );
            host.show_in_open_tab(&record.session_id).await;
            if let Some(outcome) = record.observation.outcome.as_ref() {
                if resume {
                    continue_chat(host, &record, outcome, stop).await;
                }
                return Ok(());
            }
        }
        let next_check = if record.observation.supplier.is_none() {
            now()
        } else {
            record.observation.next_check
        };
        let delay = next_check
            .min(record.observation.deadline)
            .saturating_sub(now())
            .max(0) as u64;
        if delay > 0 {
            tokio::select! {
                () = stop.cancelled() => {}
                () = tokio::time::sleep(Duration::from_secs(delay)) => {}
            }
            continue;
        }
        if record.observation.supplier.is_none() {
            record.finish(TerminalOutcome::SourceChanged);
        } else if now() >= record.observation.deadline {
            record.finish(TerminalOutcome::TimedOut);
        } else {
            let timeout = record.observation.deadline.saturating_sub(now()).max(1) as u64;
            let reading = tokio::select! {
                biased;
                () = stop.cancelled() => continue,
                reading = tokio::time::timeout(
                    Duration::from_secs(timeout.min(CHECK_TIMEOUT_SECONDS)),
                    check(host, pool, &session, &record, stop),
                ) => reading.unwrap_or(Poll::Failed),
            };
            apply(&mut record, reading);
        }
        if !record.save(pool).await? {
            return Ok(());
        }
    }
}

fn safe_text(text: &str) -> String {
    let redacted = crate::guardrails::secret_output::redact_text(text)
        .map(|(value, _)| value)
        .unwrap_or_else(|| text.to_owned());
    redacted
        .chars()
        .filter(|ch| !ch.is_control() || *ch == '\n')
        .take(500)
        .collect()
}

async fn continue_chat(
    host: &dyn WatchHost,
    record: &Record,
    outcome: &TerminalOutcome,
    stop: &CancellationToken,
) {
    let session = &record.session_id;
    let evidence = record
        .observation
        .pending
        .as_ref()
        .and_then(|m| m.id.as_deref())
        .unwrap_or(&record.id);
    let text = format!(
        "Job observation {} ended with outcome {}. Transcript notice ID: {}.",
        record.id,
        outcome.label(),
        evidence,
    );
    for attempt in 0..WAKE_ATTEMPTS {
        if attempt > 0 {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(wait::wait_unit() * 2) => {}
            }
        }
        if stop.is_cancelled()
            || host.incarnation(session).await != Some(record.incarnation)
            || host.limit_notice(session).await.is_some()
            || withheld(
                host,
                session,
                record.observation.started_on,
                Some(record.incarnation),
            )
            .await
        {
            return;
        }
        if host.turn_active(session) {
            if host.try_steer_watch(session, &text, evidence).await.is_ok() {
                return;
            }
        } else if !host.approvals_would_go_unseen(session).await {
            match host
                .start_turn(session, &text, record.observation.started_on)
                .await
            {
                Err(error) if is_busy(&error) => continue,
                _ => return,
            }
        } else {
            return;
        }
    }
}

enum Poll {
    Reading(CheckReading, Option<wait::JobState>),
    Failed,
    Unavailable,
    Reauthorize,
    SourceChanged,
}

/// Resolve a watch's saved runtime without opening a turn or altering the
/// interactive agent. Cold restore opens only the named extension.
pub async fn restore_watch_agent(
    manager: Arc<SessionManager>,
    live: Option<Agent>,
    session_id: &str,
    incarnation: i64,
    tool: &str,
) -> Option<Agent> {
    use crate::agents::{normalize, AgentConfig, ExtensionConfig};
    use crate::config::{permission::PermissionManager, BioRouterMode, Config};
    use crate::session::{extension_data::ExtensionState, EnabledExtensionsState};

    let session = manager
        .session_for_history(session_id, incarnation, false, |row| {
            row.session_type == SessionType::User
                && row.provider_name.is_some()
                && row.model_config.is_some()
        })
        .await
        .ok()??;
    let roster = EnabledExtensionsState::from_extension_data(&session.extension_data)?;
    let (module, _) = tool.split_once("__")?;
    let mut candidates = roster
        .extensions
        .into_iter()
        .filter(|config| normalize(&config.key()) == module);
    let extension = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }

    if let Some(live) = live {
        if live.bound_model_provider().await.is_some_and(|bound| {
            session.provider_name.as_deref() == Some(bound.get_name())
                && session
                    .model_config
                    .as_ref()
                    .is_some_and(|saved| saved.model_name == bound.get_model_config().model_name)
        }) && live.extension_manager.is_extension_enabled(module).await
            && (!matches!(&extension, ExtensionConfig::StreamableHttp { .. })
                || live
                    .extension_manager
                    .get_extension_configs()
                    .await
                    .contains(&extension))
        {
            return Some(live);
        }
        // An interactive runtime that is changing its binding or roster gets
        // another chance on the next poll.
        return None;
    }

    let mode = Config::global()
        .get_biorouter_mode()
        .unwrap_or(BioRouterMode::Approve);
    if !matches!(mode, BioRouterMode::Auto | BioRouterMode::SmartApprove)
        || !(matches!(&extension, ExtensionConfig::StreamableHttp { .. })
            || tool == TRANSFER_STATUS && matches!(&extension, ExtensionConfig::Platform { .. }))
    {
        return None;
    }
    if crate::crew::manager()
        .ok()?
        .is_scoped_session(session_id)
        .await
    {
        return None;
    }
    let agent = Arc::new(crate::agents::Agent::with_config(AgentConfig::new(
        Arc::clone(&manager),
        PermissionManager::instance(),
        None,
        mode,
    )));
    agent
        .restore_persisted_provider_if_missing(&session)
        .await
        .ok()?;
    let capability = CallCapability::sample(&agent.provider).await;
    if manager.session_incarnation(session_id).await.ok()? != Some(incarnation)
        || agent
            .hooks_manager
            .has_session_hooks(session_id, HookEvent::PreToolUse)
            .await
        || agent
            .hooks_manager
            .has_hooks(HookEvent::PreToolUse, Some(tool), &session.working_dir)
            .await
    {
        return None;
    }
    agent
        .extension_manager
        .set_working_dir(session.working_dir)
        .await;
    open_saved_watch_supplier(
        &agent,
        capability,
        module,
        extension,
        tool == TRANSFER_STATUS,
    )
    .await?;
    Some(agent)
}

async fn open_saved_watch_supplier(
    agent: &Agent,
    capability: CallCapability,
    module: &str,
    extension: crate::agents::ExtensionConfig,
    builtin_transfer: bool,
) -> Option<()> {
    let name = extension.name();
    let stored_switch = crate::config::extensions::stored_install_switch(&name).ok()?;
    let entry = cold_watch_entry(
        extension,
        crate::config::get_extension_entry_by_name(&name),
        stored_switch,
        builtin_transfer,
    )?;
    open_cold_watch_supplier(
        capability,
        module,
        entry,
        stored_switch.is_some(),
        |config| async move { agent.add_extension(config).await.ok() },
    )
    .await
}

fn cold_watch_entry(
    config: crate::agents::ExtensionConfig,
    current: Option<crate::config::ExtensionEntry>,
    stored_switch: Option<bool>,
    builtin_transfer: bool,
) -> Option<crate::config::ExtensionEntry> {
    match current {
        Some(entry) if entry.config == config && entry.enabled && stored_switch != Some(false) => {
            Some(entry)
        }
        None if builtin_transfer && stored_switch.is_none() => {
            Some(crate::config::ExtensionEntry {
                enabled: true,
                config,
            })
        }
        _ => None,
    }
}

async fn open_cold_watch_supplier<F>(
    capability: CallCapability,
    module: &str,
    entry: crate::config::ExtensionEntry,
    persisted: bool,
    open: impl FnOnce(crate::agents::ExtensionConfig) -> F,
) -> Option<()>
where
    F: Future<Output = Option<()>>,
{
    if crate::privacy::refusal::extension_enable_refusal(
        capability,
        module,
        Some(&entry),
        persisted,
    )
    .is_some()
    {
        return None;
    }
    open(entry.config).await
}

async fn authorize_poll(
    agent: &Agent,
    session: &Session,
    observation: &Observation,
) -> Result<(CallCapability, String), Poll> {
    let tool = observation.tool.as_str();
    let mode = agent.mode();
    if matches!(
        mode,
        crate::config::BioRouterMode::Approve | crate::config::BioRouterMode::Chat
    ) || session.session_type == SessionType::SubAgent
    {
        return Err(Poll::Reauthorize);
    }
    if agent
        .hooks_manager
        .has_session_hooks(&session.id, HookEvent::PreToolUse)
        .await
        || agent
            .hooks_manager
            .has_hooks(HookEvent::PreToolUse, Some(tool), &session.working_dir)
            .await
    {
        return Err(Poll::Reauthorize);
    }
    let capability = CallCapability::sample(&agent.provider).await;
    let manager = &agent.extension_manager;
    let Ok(catalogue) = manager
        .get_prefixed_tools_excluding_for(
            if tool == TRANSFER_STATUS {
                ""
            } else {
                super::super::EXTENSION_NAME
            },
            Some(capability),
            Some(&session.id),
        )
        .await
    else {
        return Err(Poll::Unavailable);
    };
    let mut candidates = catalogue
        .iter()
        .filter(|candidate| candidate.name.as_ref() == tool);
    if candidates
        .next()
        .is_none_or(|candidate| grade_tool(candidate) != ToolRisk::Low)
        || candidates.next().is_some()
    {
        return Err(Poll::Reauthorize);
    }
    let arguments = observation.arguments();
    let encoded = canonical(&arguments);
    if CodeExecutionClient::boundary_check(
        capability,
        &session.id,
        tool,
        &encoded,
        Some(&Arc::downgrade(manager)),
    )
    .await
    .is_err()
    {
        return Err(Poll::Reauthorize);
    }
    let risks = ToolRiskRegistry::new();
    risks.refresh_from_tools(&catalogue);
    let request = ToolRequest {
        id: uuid::Uuid::new_v4().to_string(),
        tool_call: Ok(rmcp::model::CallToolRequestParams {
            task: None,
            name: tool.to_owned().into(),
            arguments: Some(arguments),
            meta: None,
        }),
        metadata: None,
        tool_meta: None,
    };
    let inspections = &agent.tool_inspection_manager;
    let requests = [request];
    let excluded = [
        crate::tool_monitor::REPETITION_INSPECTOR_NAME,
        crate::hooks::inspector::HOOK_INSPECTOR_NAME,
    ];
    let Ok(results) = inspections
        .inspect_script_calls(&excluded, &requests, &[], mode, session, capability, &risks)
        .await
    else {
        return Err(Poll::Reauthorize);
    };
    if !inspections
        .process_inspection_results_with_permission_inspector(&requests, &results)
        .is_some_and(|decision| {
            decision.approved.len() == 1
                && decision.needs_approval.is_empty()
                && decision.denied.is_empty()
        })
    {
        return Err(Poll::Reauthorize);
    }
    Ok((capability, encoded))
}

async fn check(
    host: &LiveHost,
    pool: &SqlitePool,
    session: &Session,
    record: &Record,
    stop: &CancellationToken,
) -> Poll {
    let Some(expected_supplier) = record.observation.supplier else {
        return Poll::SourceChanged;
    };
    let Some(agent) = (if let Some(loader) = LOADER.get() {
        loader(
            record.session_id.clone(),
            record.incarnation,
            record.observation.tool.clone(),
        )
        .await
    } else {
        host.agent(&record.session_id).await
    }) else {
        return Poll::Unavailable;
    };
    let manager = &agent.extension_manager;
    let tool = &record.observation.tool;
    let (capability, encoded) = match authorize_poll(&agent, session, &record.observation).await {
        Ok(admitted) => admitted,
        Err(refused) => return refused,
    };
    if !record.is_current(pool).await.unwrap_or(false)
        || stop.is_cancelled()
        || now() >= record.observation.deadline
    {
        return Poll::Unavailable;
    }
    let Some((pinned, supplier)) = supplier_identity(manager, tool, stop).await else {
        return Poll::SourceChanged;
    };
    if supplier != expected_supplier {
        return Poll::SourceChanged;
    }
    if !record.is_current(pool).await.unwrap_or(false)
        || stop.is_cancelled()
        || now() >= record.observation.deadline
    {
        return Poll::Unavailable;
    }
    let weak = Arc::downgrade(manager);
    let collected = Arc::new(Mutex::new(CollectedArtifacts::default()));
    let (value, reading) = super::super::TRANSFER_ROUTE
        .scope((tool.clone(), pinned), async {
            CodeExecutionClient::dispatch_and_record(
                &session.id,
                capability,
                tool,
                &encoded,
                Some(&weak),
                &collected,
                stop,
                PacingMode::WatchCheck,
            )
            .await
        })
        .await;
    Poll::Reading(
        CheckReading {
            value: value.map_err(|error| error.message),
            activity: reading.activity,
            hint_secs: reading.hint_secs,
        },
        reading.typed_job_state,
    )
}

fn apply(record: &mut Record, reading: Poll) {
    let observation = &mut record.observation;
    let succeeded = matches!(
        &reading,
        Poll::Reading(CheckReading { value: Ok(_), .. }, _)
    );
    let hint = match reading {
        Poll::Unavailable => {
            observation.next_check = now() + RETRY_SECONDS as i64;
            return;
        }
        Poll::SourceChanged => {
            record.finish(TerminalOutcome::SourceChanged);
            return;
        }
        Poll::Reauthorize => {
            record.finish(TerminalOutcome::ReauthorizationRequired);
            return;
        }
        Poll::Reading(
            CheckReading {
                value: Ok(value),
                activity,
                hint_secs,
            },
            job_state,
        ) => {
            observation.checks += 1;
            observation.failures = 0;
            let fingerprint: [u8; 32] = Sha256::digest(wait::comparable(&value).as_bytes()).into();
            let previous = *observation.fingerprint.get_or_insert(fingerprint);
            let outcome = match &observation.until {
                Condition::Inactive => match job_state {
                    Some(wait::JobState::Active) => None,
                    Some(wait::JobState::Completed) => Some(TerminalOutcome::Completed),
                    Some(wait::JobState::Failed) => Some(TerminalOutcome::JobFailed),
                    Some(wait::JobState::Cancelled) => Some(TerminalOutcome::JobCancelled),
                    Some(wait::JobState::TimedOut) => Some(TerminalOutcome::JobTimedOut),
                    _ => match activity {
                        JobActivity::Active => None,
                        JobActivity::Finished => Some(TerminalOutcome::Finished),
                        JobActivity::Unknown => Some(TerminalOutcome::UnknownStatus),
                    },
                },
                Condition::Changed => (previous != fingerprint).then_some(TerminalOutcome::Changed),
                Condition::Pointer { pointer, values } => {
                    serde_json::from_str::<Value>(value.trim())
                        .ok()
                        .and_then(|json| json.pointer(pointer).cloned())
                        .filter(|found| wait::pointer_matches(found, values))
                        .map(|found| {
                            let encoded = super::super::record_args(&found.to_string());
                            TerminalOutcome::Matched(if encoded.chars().count() <= 300 {
                                encoded
                            } else {
                                "[matched value exceeds display limit]".into()
                            })
                        })
                }
            };
            if let Some(outcome) = outcome {
                record.finish(outcome);
                return;
            }
            hint_secs
        }
        Poll::Reading(_, _) | Poll::Failed => {
            observation.failures += 1;
            if observation.failures >= MAX_CONSECUTIVE_FAILURES {
                record.finish(TerminalOutcome::ChecksFailed);
                return;
            }
            None
        }
    };
    let interval = next_interval(observation.min_interval, observation.interval, hint);
    observation.interval = Some(interval);
    observation.next_check = now() + interval as i64;
    if succeeded {
        let checks = observation.checks;
        record.event(&format!(
            "Job observation is active after {checks} status checks."
        ));
    }
}

pub(super) async fn cancel_records(
    manager: &SessionManager,
    session_id: &str,
    target: &str,
) -> Result<Vec<String>> {
    let pool = open(manager).await?;
    let _delivery = DELIVERY.lock().await;
    let ids = sqlx::query_scalar::<_, String>(
        "DELETE FROM durable_job_watches
         WHERE session_id = ? AND (? = 'all' OR id = ?)
           AND incarnation = (SELECT incarnation FROM sessions WHERE id = ?)
         RETURNING id",
    )
    .bind(session_id)
    .bind(target)
    .bind(target)
    .bind(session_id)
    .fetch_all(pool)
    .await?;
    let entries = watches();
    for id in &ids {
        if let Some(entry) = entries.get(id) {
            entry.cancel(StopCause::Agent);
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(tool: &str, arguments: Value) -> WaitPlan {
        WaitPlan {
            tool: tool.into(),
            arguments: arguments.as_object().unwrap().clone(),
            until: Until::Inactive,
            timeout: 60,
            min_interval: 30,
        }
    }

    fn reading(value: Value, activity: JobActivity) -> Poll {
        Poll::Reading(
            CheckReading {
                value: Ok(value.to_string()),
                activity,
                hint_secs: None,
            },
            None,
        )
    }

    #[test]
    fn observes_only_single_opaque_references_to_status_tools() {
        assert_eq!(
            job_reference(&plan("fixture__get_status", json!({"job_id": "demo-19"}))),
            Some("demo-19".into()),
        );
        for (tool, args) in [
            ("fixture__execute", json!({"job_id": "demo-19"})),
            ("developer__shell_status", json!({"job_id": "demo-19"})),
            ("fixture__status", json!({"job_id": "demo/19"})),
            (
                "fixture__status",
                json!({"job_id": "demo-19", "extra": "x"}),
            ),
        ] {
            assert!(job_reference(&plan(tool, args)).is_none());
        }
    }

    async fn fixture(manager: &SessionManager) -> Record {
        let session = manager
            .create_session(
                std::env::temp_dir(),
                "Invented job observation".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let incarnation = manager
            .session_incarnation(&session.id)
            .await
            .unwrap()
            .unwrap();
        let record = Record {
            id: format!("watch-{}", uuid::Uuid::now_v7()),
            session_id: session.id,
            incarnation,
            observation: Observation {
                tool: "fixture__status".into(),
                job_id: "demo-19".into(),
                until: Condition::Changed,
                min_interval: 30,
                deadline: now() + 60,
                next_check: now(),
                interval: None,
                checks: 0,
                failures: 0,
                fingerprint: None,
                supplier: Some([7; 32]),
                pending: None,
                note: String::new(),
                outcome: None,
                started_on: ProviderTier::Public,
            },
        };
        sqlx::query(
            "INSERT INTO durable_job_watches (id, session_id, incarnation, tool, job_id, observation)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&record.id)
        .bind(&record.session_id)
        .bind(record.incarnation)
        .bind(&record.observation.tool)
        .bind(&record.observation.job_id)
        .bind(serde_json::to_string(&record.observation).unwrap())
        .execute(open(manager).await.unwrap())
        .await
        .unwrap();
        record
    }

    #[tokio::test]
    async fn retains_reference_baseline_and_delivery_identity_across_store_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let mut record = fixture(&manager).await;
        apply(
            &mut record,
            reading(json!({"status": "running"}), JobActivity::Active),
        );
        let progress = record.observation.pending.take().unwrap();
        assert!(record.observation.outcome.is_none());
        record.save(open(&manager).await.unwrap()).await.unwrap();
        drop(manager);

        let manager = SessionManager::new(dir.path().to_path_buf());
        let mut restored = load_one(&manager, &record.id).await.unwrap().unwrap();
        assert_eq!(restored.id, record.id);
        assert_eq!(restored.observation.job_id, "demo-19");
        assert_eq!(restored.observation.checks, 1);
        apply(
            &mut restored,
            reading(json!({"status": "running"}), JobActivity::Active),
        );
        assert!(restored.observation.outcome.is_none());
        apply(
            &mut restored,
            reading(json!({"status": "completed"}), JobActivity::Finished),
        );
        assert!(restored.observation.outcome.is_some());
        restored.save(open(&manager).await.unwrap()).await.unwrap();
        let terminal = restored.observation.pending.unwrap();
        assert_ne!(terminal.id, progress.id);
        assert_eq!(
            manager
                .add_message(&record.session_id, &terminal)
                .await
                .unwrap(),
            terminal.id.clone().unwrap(),
        );
        drop(manager);

        // Lose the worker after append but before acknowledging the outbox row.
        let manager = SessionManager::new(dir.path().to_path_buf());
        let restored = load_one(&manager, &record.id).await.unwrap().unwrap();
        let replay = restored.observation.pending.as_ref().unwrap();
        assert_eq!(replay.id, terminal.id);
        assert_eq!(
            manager
                .add_message(&record.session_id, replay)
                .await
                .unwrap(),
            terminal.id.unwrap(),
        );
        let session = manager.get_session(&record.session_id, true).await.unwrap();
        assert_eq!(session.conversation.unwrap().messages().len(), 1);
    }

    #[tokio::test]
    async fn cancellation_and_chat_deletion_retire_a_saved_reference() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let record = fixture(&manager).await;
        assert!(cancel_records(&manager, "other-chat", &record.id)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            cancel_records(&manager, &record.session_id, &record.id)
                .await
                .unwrap(),
            std::slice::from_ref(&record.id),
        );
        assert!(load_one(&manager, &record.id).await.unwrap().is_none());

        let record = fixture(&manager).await;
        manager.delete_session(&record.session_id).await.unwrap();
        assert!(!record.save(open(&manager).await.unwrap()).await.unwrap());
        assert!(load_one(&manager, &record.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn authorization_failure_records_terminal_notice_without_model_wake() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let mut record = fixture(&manager).await;
        apply(&mut record, Poll::Reauthorize);
        assert_eq!(record.observation.checks, 0);
        let outcome = record.observation.outcome.unwrap();
        assert_eq!(outcome, TerminalOutcome::ReauthorizationRequired);
        assert!(!outcome.allows_continuation());
    }
    #[test]
    fn transfer_status_accepts_only_its_canonical_operation_id() {
        let id = "76ecfc80-d36c-4c51-822d-c17c22eb5be4";
        assert_eq!(
            job_reference(&plan(TRANSFER_STATUS, json!({"operation_id": id}))).as_deref(),
            Some(id),
        );
        for (tool, selector) in [
            ("fixture__status", json!({"operation_id": id})),
            (
                "code_execution__cancel_transfer",
                json!({"operation_id": id}),
            ),
            (TRANSFER_STATUS, json!({"operation_id": "not-a-uuid"})),
            (TRANSFER_STATUS, json!({"job_id": id})),
            (TRANSFER_STATUS, json!({"operation_id": id, "cancel": true})),
        ] {
            assert!(job_reference(&plan(tool, selector)).is_none());
        }
        let (validated, _, _) = validate(WatchJobParams {
            tool: Some(TRANSFER_STATUS.into()),
            arguments: Some(json!({"operation_id": id}).as_object().unwrap().clone()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(validated.tool, TRANSFER_STATUS);
    }

    #[tokio::test]
    async fn startup_recovers_due_observations_without_polling_expired_or_future_records() {
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(SessionManager::new(dir.path().to_path_buf()));
        let due = fixture(&manager).await;
        let mut expired = fixture(&manager).await;
        let mut scheduled = fixture(&manager).await;
        let mut unbound = fixture(&manager).await;
        unbound.observation.supplier = None;
        unbound.observation.next_check = now() + 45;
        expired.observation.deadline = now() - 1;
        scheduled.observation.next_check = now() + 45;
        let pool = open(&manager).await.unwrap();
        expired.save(pool).await.unwrap();
        scheduled.save(pool).await.unwrap();
        unbound.save(pool).await.unwrap();
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let loader: WatchAgentLoader = Arc::new(move |session, incarnation, tool| {
            let _ = events.send((session, incarnation, tool));
            Box::pin(async { None })
        });
        restore_job_watches(Arc::clone(&manager), loader)
            .await
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(3), received.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            first,
            (
                due.session_id.clone(),
                due.incarnation,
                due.observation.tool.clone()
            )
        );
        assert_eq!(
            active_watch_for(
                &due.session_id,
                &due.observation.tool,
                &due.observation.arguments()
            ),
            Some(due.id.clone())
        );
        tokio::time::timeout(Duration::from_secs(3), async {
            while load_one(&manager, &expired.id).await.unwrap().is_some()
                || load_one(&manager, &unbound.id).await.unwrap().is_some()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(load_one(&manager, &scheduled.id).await.unwrap().is_some());
        assert!(received.try_recv().is_err());
        cancel_records(&manager, &due.session_id, &due.id)
            .await
            .unwrap();
        cancel_records(&manager, &scheduled.session_id, &scheduled.id)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn corrupted_records_leave_capacity_and_keep_a_bounded_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let record = fixture(&manager).await;
        let pool = open(&manager).await.unwrap();
        sqlx::query("UPDATE durable_job_watches SET observation = 'bad JSON' WHERE id = ?")
            .bind(&record.id)
            .execute(pool)
            .await
            .unwrap();
        assert!(load_one(&manager, &record.id).await.unwrap().is_none());
        assert!(!record.is_current(pool).await.unwrap());
        let reason: String =
            sqlx::query_scalar("SELECT reason FROM durable_job_watch_quarantine WHERE id = ?")
                .bind(&record.id)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(reason, "invalid_encoding");
    }

    #[tokio::test]
    async fn automatic_continuation_carries_metadata_and_keeps_payload_in_notice() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let mut record = fixture(&manager).await;
        record.observation.until = Condition::Inactive;
        apply(
            &mut record,
            Poll::Reading(
                CheckReading {
                    value: Ok(r#"{"status":"failed","detail":"invented free text"}"#.into()),
                    activity: JobActivity::Finished,
                    hint_secs: None,
                },
                Some(wait::JobState::Failed),
            ),
        );
        assert_eq!(record.observation.outcome, Some(TerminalOutcome::JobFailed));

        let value = json!(["x".repeat(400)]);
        record.observation.until = Condition::Pointer {
            pointer: "/state".into(),
            values: vec![value.clone()],
        };
        apply(
            &mut record,
            reading(json!({"state": value}), JobActivity::Active),
        );
        assert_eq!(
            record.observation.outcome,
            Some(TerminalOutcome::Matched(
                "[matched value exceeds display limit]".into()
            ))
        );

        record.incarnation = 7;
        assert_eq!(
            record.observation.outcome.as_ref(),
            Some(&TerminalOutcome::Matched(
                "[matched value exceeds display limit]".into()
            ))
        );
        record.observation.note = "invented watch note".into();
        record.finish(TerminalOutcome::Matched("invented matched value".into()));
        let notice = record.observation.pending.as_ref().unwrap();
        let evidence = notice.id.as_deref().unwrap();
        assert!(notice.is_user_visible());
        assert!(!notice.is_agent_visible());
        let [MessageContent::SystemNotification(notification)] = notice.content.as_slice() else {
            panic!("expected one durable watch notice");
        };
        for excluded in ["invented matched value", "invented watch note"] {
            assert!(notification.msg.contains(excluded));
        }

        let outcome = record.observation.outcome.as_ref().unwrap();
        for (active, prefix) in [(true, "steer: "), (false, "turn: ")] {
            let host = super::super::watch_tests::FakeHost::default();
            host.set_turn_state(active, 0);
            continue_chat(&host, &record, outcome, &CancellationToken::new()).await;
            assert_eq!(host.actions(), [format!(
                "{prefix}Job observation {} ended with outcome matched. Transcript notice ID: {evidence}.",
                record.id,
            )]);
        }
    }

    /// The saved record carries the tier the watch was set on. One saved without
    /// it reads as public, so it wakes no chat that is on a private model.
    #[tokio::test]
    async fn a_saved_watch_wakes_a_chat_only_on_the_tier_it_was_set_on() {
        async fn continues(manager: &SessionManager, id: &str, active: bool) -> FakeHost {
            let mut record = load_one(manager, id).await.unwrap().unwrap();
            record.incarnation = 7;
            let host = FakeHost::default();
            host.set_turn_state(active, 0);
            host.set_on_a_private_model();
            let stop = CancellationToken::new();
            continue_chat(&host, &record, &TerminalOutcome::Completed, &stop).await;
            host
        }
        use super::super::watch_tests::FakeHost;
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let mut record = fixture(&manager).await;
        record.observation.started_on = ProviderTier::Private;
        record.save(open(&manager).await.unwrap()).await.unwrap();
        for active in [false, true] {
            let host = continues(&manager, &record.id, active).await;
            assert_eq!(host.actions().len(), 1);
            assert!(host.notices().is_empty());
        }

        let mut saved = serde_json::to_value(&record.observation).unwrap();
        saved.as_object_mut().unwrap().remove("started_on").unwrap();
        sqlx::query("UPDATE durable_job_watches SET observation = ? WHERE id = ?")
            .bind(saved.to_string())
            .bind(&record.id)
            .execute(open(&manager).await.unwrap())
            .await
            .unwrap();
        for active in [false, true] {
            let host = continues(&manager, &record.id, active).await;
            assert!(host.actions().is_empty(), "{:?}", host.actions());
            assert_eq!(host.notices(), [NOT_RESUMED]);
        }
    }

    #[tokio::test]
    async fn continuation_retries_closing_turn_and_starts_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SessionManager::new(dir.path().to_path_buf());
        let mut record = fixture(&manager).await;
        record.incarnation = 7;
        let host = super::super::watch_tests::FakeHost::default();
        host.set_turn_state(false, 2);
        continue_chat(
            &host,
            &record,
            &TerminalOutcome::Completed,
            &CancellationToken::new(),
        )
        .await;
        let actions = host.actions();
        assert_eq!(actions.len(), 1);
        assert!(actions[0].starts_with("turn: "));
    }
    #[test]
    fn source_fingerprint_binds_endpoint_install_and_tool_schema() {
        use rmcp::model::Tool;
        let tool = |kind: &str| {
            Tool::new(
                "status",
                "Invented status fixture",
                json!({"type":"object","properties":{"job_id":{"type":kind}}})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
        };
        let source = |endpoint: &str, install: &str| json!([endpoint, install, "server", "1"]);
        let original = source("https://alpha.example/mcp", "install-a");
        let digest = supplier_fingerprint("fixture", "status", &original, &tool("string")).unwrap();
        for changed in [
            source("https://beta.example/mcp", "install-a"),
            source("https://alpha.example/mcp", "install-b"),
        ] {
            assert_ne!(
                digest,
                supplier_fingerprint("fixture", "status", &changed, &tool("string")).unwrap()
            );
        }
        assert_ne!(
            digest,
            supplier_fingerprint("fixture", "status", &original, &tool("integer")).unwrap()
        );
    }

    #[test]
    fn complex_selectors_remain_eligible_for_legacy_validation() {
        for arguments in [
            json!({"job_id": "tenant:job/1"}),
            json!({"job_id": "demo-19", "details": {"page": 1}}),
        ] {
            let (plan, _, _) = validate(WatchJobParams {
                tool: Some("fixture__status".into()),
                arguments: arguments.as_object().cloned(),
                ..Default::default()
            })
            .unwrap();
            assert!(job_reference(&plan).is_none());
        }
    }
    #[tokio::test]
    async fn cold_watch_enable_policy_refuses_before_opening_supplier() {
        use crate::config::ExtensionEntry;
        use crate::privacy::affiliation::{InstitutionId, ModelAffiliation};
        use crate::privacy::ProviderTier;
        use std::cell::Cell;

        let config = |name: &str| -> crate::agents::ExtensionConfig {
            serde_json::from_value(json!({
                "type": "streamable_http",
                "name": name,
                "description": "Synthetic watch supplier",
                "uri": "https://fixture.invalid/mcp"
            }))
            .unwrap()
        };
        let private = config("ucsfomopagent");
        let public = config("fixture");
        let same = |config, enabled| ExtensionEntry { config, enabled };
        let stanford = CallCapability::for_test_affiliated(
            ProviderTier::Private,
            true,
            Some(ModelAffiliation::institution(InstitutionId::new(
                "stanford",
            ))),
        );
        let opened = Cell::new(0);
        for (cap, module, entry) in [
            (
                CallCapability::for_test_restricted(),
                "ucsfomopagent",
                same(private.clone(), true),
            ),
            (stanford, "ucsfomopagent", same(private, true)),
            (
                CallCapability::for_test(ProviderTier::Public, false),
                "fixture",
                same(public.clone(), false),
            ),
        ] {
            let expected = entry.config.clone();
            let stored_switch = Some(entry.enabled);
            let selected = cold_watch_entry(expected, Some(entry.clone()), stored_switch, false);
            let entry = if entry.enabled {
                selected.expect("an exact enabled configuration reaches the privacy gate")
            } else {
                assert!(
                    selected.is_none(),
                    "a disabled current entry cannot be selected"
                );
                entry
            };
            assert_eq!(
                open_cold_watch_supplier(cap, module, entry, true, |_| {
                    opened.set(opened.get() + 1);
                    std::future::ready(Some(()))
                })
                .await,
                None
            );
        }
        assert_eq!(opened.get(), 0);
        assert!(cold_watch_entry(
            public,
            Some(same(config("different"), true)),
            Some(true),
            false
        )
        .is_none());

        assert!(cold_watch_entry(config("fixture"), None, None, false).is_none());
        assert!(cold_watch_entry(
            config("fixture"),
            Some(same(config("fixture"), true)),
            Some(false),
            false,
        )
        .is_none());

        let builtin = crate::agents::ExtensionConfig::Platform {
            name: "code_execution".into(),
            description: "Fixture built-in".into(),
            bundled: Some(true),
            available_tools: vec![],
        };
        assert!(cold_watch_entry(
            builtin.clone(),
            Some(same(config("other"), true)),
            None,
            true,
        )
        .is_none());
        assert!(cold_watch_entry(
            builtin.clone(),
            Some(same(builtin.clone(), false)),
            None,
            true,
        )
        .is_none());
        let entry = cold_watch_entry(builtin.clone(), None, None, true).unwrap();
        assert_eq!(
            open_cold_watch_supplier(
                CallCapability::for_test_restricted(),
                "code_execution",
                entry,
                false,
                |selected| {
                    assert_eq!(selected, builtin);
                    opened.set(opened.get() + 1);
                    std::future::ready(Some(()))
                },
            )
            .await,
            Some(())
        );
        assert_eq!(opened.get(), 1);
    }
}
