//! A transfer first reserves bounded staging space and commits its compact
//! session record. Losing either store stops new work. A retry presents the
//! original request and must recover the same supplier and provider binding.
//! Queued/running records without a writer lease are interrupted. A persisted
//! cancellation wins unless the sink proves publication already happened.
//! Private page state stays in the sink checkpoint; status is a separate record.

mod page;
mod sink;
mod store;

use super::{watch, CodeExecutionClient, ScriptJudge, EXTENSION_NAME};
use crate::agents::operation_outcome::{
    OperationError, OperationOutcome, OperationStatus, OPERATION_META_KEY,
};
use crate::permission::tool_risk::{grade_annotations, ToolRisk};
use crate::privacy::{CallCapability, ProviderTier};
use crate::tool_monitor::jobs::{self, LocalKind};
use biorouter_mcp::active_work::JobOutcome;
use rmcp::model::{CallToolRequestParams, CallToolResult, Content, JsonObject, Meta};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const MAX_PAGES: usize = 512;
const MAX_ROWS: usize = 10_000_000;
const MAX_BYTES: usize = 512 * 1024 * 1024;
const PAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct StartTransferParams {
    idempotency_key: String,
    tool: String,
    arguments: JsonObject,
    columns: Vec<String>,
    expected_rows: usize,
    destination: String,
    deadline_seconds: u64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct TransferSelector {
    pub(super) operation_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Failure {
    Admission,
    Unavailable,
    ProviderChanged,
    Invalid,
    Limit,
    Timeout,
    Cancelled,
    Storage,
}

impl Failure {
    fn code(self) -> &'static str {
        match self {
            Self::Admission => "admission_refused",
            Self::ProviderChanged => "provider_changed",
            Self::Unavailable => "supplier_unavailable",
            Self::Invalid => "invalid_page",
            Self::Limit => "transfer_limit",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::Storage => "storage_failure",
        }
    }
}

struct PageCall {
    session: String,
    incarnation: i64,
    host: Arc<dyn watch::WatchHost>,
    supplier: crate::agents::mcp_client::McpClientBox,
    supplier_digest: [u8; 32],
    registration: Uuid,
    declaration: super::McpTool,
    judge: ScriptJudge,
    cap: CallCapability,
    provider: Arc<dyn crate::providers::base::Provider>,
    manager: Arc<crate::agents::extension_manager::ExtensionManager>,
}

impl PageCall {
    async fn check_binding(&self) -> Result<(), Failure> {
        let (cap, manager) = self
            .host
            .check_context(&self.session)
            .await
            .ok_or(Failure::Unavailable)?;
        let provider = manager
            .bound_model_provider()
            .await
            .ok_or(Failure::Unavailable)?;
        if cap != self.cap
            || !Arc::ptr_eq(&manager, &self.manager)
            || !Arc::ptr_eq(&provider, &self.provider)
        {
            return Err(Failure::ProviderChanged);
        }
        Ok(())
    }

    async fn read_page(
        &self,
        spec: &StartTransferParams,
        checkpoint: Option<&Value>,
        counts: TransferCounts,
        expected_rows: u64,
        stop: &CancellationToken,
    ) -> Result<(Vec<u8>, u64, Option<Value>), Failure> {
        let mut continuation: Continuation = match checkpoint {
            None if counts.pages == 0 => Continuation::default(),
            Some(value) => serde_json::from_value(value.clone()).map_err(|_| Failure::Invalid)?,
            _ => return Err(Failure::Invalid),
        };
        let cursor = (counts.pages != 0).then_some(continuation.next.as_str());
        let fetch = self.fetch(spec, cursor, stop);
        let value = if cursor.is_some() {
            // Inspectors can diagnose an offending argument. Preserve every
            // verdict while keeping the opaque cursor out of local tracing.
            use tracing::instrument::WithSubscriber;
            fetch.with_subscriber(tracing::Dispatch::none()).await
        } else {
            fetch.await
        }?;
        let available = PAGE_BYTES.min(MAX_BYTES - counts.bytes as usize);
        let mut bytes = if counts.pages == 0 {
            page::encode_header(&spec.columns, available).map_err(|_| Failure::Limit)?
        } else {
            Vec::new()
        };
        let page = page::decode_page(
            value,
            &spec.columns,
            cursor.map(|_| continuation.snapshot.as_str()),
            cursor,
            (spec.expected_rows - counts.rows as usize).min(100_000),
            available - bytes.len(),
        )
        .map_err(|_| Failure::Invalid)?;
        if page.snapshot.len() > 4096 {
            return Err(Failure::Limit);
        }
        let next = match page.next_cursor {
            Some(next) => {
                let hash = hex_digest(&Sha256::digest(next.as_bytes()));
                if next.len() > 4096 || continuation.seen.contains(&hash) {
                    return Err(Failure::Invalid);
                }
                continuation.seen.push(hash);
                continuation.next = next;
                continuation.snapshot = page.snapshot;
                Some(serde_json::to_value(continuation).map_err(|_| Failure::Invalid)?)
            }
            None if counts.rows + page.row_count as u64 == expected_rows => None,
            None => return Err(Failure::Invalid),
        };
        bytes.extend_from_slice(&page.bytes);
        Ok((bytes, page.row_count as u64, next))
    }

    async fn admit_page_arguments(
        &self,
        spec: &StartTransferParams,
        tool: &super::McpTool,
        cursor: Option<&str>,
        stop: &CancellationToken,
    ) -> Result<JsonObject, Failure> {
        // Only an explicitly declared string cursor can change across calls.
        if tool
            .input_schema
            .get("properties")
            .and_then(|p| p.pointer("/cursor/type"))
            .and_then(Value::as_str)
            != Some("string")
        {
            return Err(Failure::Admission);
        }
        let mut args = spec.arguments.clone();
        if let Some(cursor) = cursor {
            args.insert("cursor".into(), Value::String(cursor.into()));
        }
        let schema = Value::Object(tool.input_schema.as_ref().clone());
        if contains_schema_reference(&schema)
            || !jsonschema::validator_for(&schema)
                .is_ok_and(|validator| validator.is_valid(&Value::Object(args.clone())))
        {
            return Err(Failure::Admission);
        }
        let encoded = serde_json::to_string(&args).map_err(|_| Failure::Invalid)?;
        let manager = Arc::downgrade(&self.manager);
        let admission = CodeExecutionClient::admit_sub_call(
            &self.session,
            self.cap,
            Some(&self.judge),
            &spec.tool,
            &encoded,
            Some(&manager),
            stop,
        );
        let admitted = if cursor.is_some() {
            super::CONFIDENTIAL_PAGE.scope((), admission).await
        } else {
            admission.await
        }
        .map_err(|_| Failure::Admission)?;
        if serde_json::from_str::<JsonObject>(&admitted).ok().as_ref() != Some(&args) {
            return Err(Failure::Admission);
        }
        Ok(args)
    }

    async fn fetch(
        &self,
        spec: &StartTransferParams,
        cursor: Option<&str>,
        stop: &CancellationToken,
    ) -> Result<Value, Failure> {
        if !self
            .host
            .chat_is_current(&self.session, Some(self.incarnation))
            .await
        {
            return Err(Failure::Admission);
        }
        self.check_binding().await?;
        let cap = self.cap;
        let manager = &self.manager;
        let (supplier, digest, registration) = manager
            .transfer_supplier(&spec.tool)
            .await
            .ok_or(Failure::Admission)?;
        if registration != self.registration
            || digest != self.supplier_digest
            || !Arc::ptr_eq(&supplier, &self.supplier)
        {
            return Err(Failure::Admission);
        }
        let tools = manager
            .get_prefixed_tools_excluding_for(EXTENSION_NAME, Some(cap), Some(&self.session))
            .await
            .map_err(|_| Failure::Unavailable)?;
        let mut matches = tools.iter().filter(|tool| tool.name.as_ref() == spec.tool);
        let tool = matches.next().ok_or(Failure::Admission)?;
        if tool.input_schema != self.declaration.input_schema
            || tool.output_schema != self.declaration.output_schema
            || tool.annotations != self.declaration.annotations
            || matches.next().is_some()
            || grade_annotations(tool.annotations.as_ref()) != ToolRisk::Low
        {
            return Err(Failure::Admission);
        }
        // The admitted catalogue can be cached. Match its contract to a
        // declaration from the pinned connection before sending any arguments.
        let declaration = supplier
            .list_tools(None, stop.clone())
            .await
            .map_err(|_| Failure::Unavailable)?;
        let bare = spec.tool.split_once("__").ok_or(Failure::Admission)?.1;
        let mut declared = declaration.tools.iter().filter(|t| t.name.as_ref() == bare);
        let fresh = declared.next().ok_or(Failure::Admission)?;
        if declared.next().is_some()
            || declaration.next_cursor.is_some()
            || fresh.input_schema != tool.input_schema
            || fresh.annotations != tool.annotations
            || fresh.output_schema != tool.output_schema
        {
            return Err(Failure::Admission);
        }
        let args = self.admit_page_arguments(spec, tool, cursor, stop).await?;
        self.check_binding().await?;
        let call = CallToolRequestParams {
            task: None,
            name: spec.tool.clone().into(),
            arguments: Some(args),
            meta: None,
        };
        let dispatch =
            super::TRANSFER_ROUTE.scope((spec.tool.clone(), self.supplier.clone()), async {
                manager
                    .dispatch_tool_call(&self.session, call, cap, stop.clone())
                    .await
                    .map_err(|_| Failure::Unavailable)?
                    .result
                    .await
                    .map_err(|_| Failure::Unavailable)
            });
        let result = super::TRANSFER_REGISTRATION
            .scope(self.registration, dispatch)
            .await?;
        if super::classify_call_result(&result).is_some_and(|error| error.retryable)
            || OperationOutcome::from_call(&result)
                .and_then(|o| o.error)
                .is_some_and(|e| e.retryable)
        {
            return Err(Failure::Unavailable);
        }
        if crate::guardrails::secret_output::redaction_of(&result).is_some()
            || result.is_error == Some(true)
            || OperationOutcome::from_call(&result)
                .is_some_and(|o| o.status != OperationStatus::Completed)
        {
            return Err(Failure::Invalid);
        }
        result.structured_content.ok_or(Failure::Invalid)
    }
}

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use store::{TransferBinding, TransferCounts};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
struct Progress {
    counts: TransferCounts,
    status: OperationStatus,
    failure: Option<Failure>,
    receipt: Option<Receipt>,
}

impl Progress {
    fn active(&self) -> bool {
        matches!(
            self.status,
            OperationStatus::Queued | OperationStatus::Running
        )
    }

    async fn start_result(
        &self,
        session: &str,
        incarnation: i64,
        id: Uuid,
        started_on: ProviderTier,
        creating: CancellationToken,
    ) -> CallToolResult {
        let job_id = id.to_string();
        let mut result = self.result(id);
        if self.active() {
            jobs::record_local(
                session,
                &job_id,
                incarnation,
                (LocalKind::Transfer, "CSV transfer"),
                started_on,
                creating,
                &mut result,
            )
            .await;
        } else {
            jobs::mark_seen_at(session, &job_id, incarnation);
        }
        result
    }

    fn result(&self, id: Uuid) -> CallToolResult {
        let error = self
            .failure
            .filter(|_| self.status == OperationStatus::Failed)
            .map(|failure| OperationError {
                code: failure.code().into(),
                kind: match failure {
                    Failure::Timeout => "timeout",
                    Failure::Unavailable | Failure::ProviderChanged | Failure::Storage => {
                        "transient"
                    }
                    Failure::Admission => "permission_denied",
                    _ => "tool_failure",
                }
                .into(),
                message: "Transfer stopped before publication.".into(),
                phase: Some("transfer".into()),
                retryable: matches!(
                    failure,
                    Failure::Unavailable
                        | Failure::ProviderChanged
                        | Failure::Timeout
                        | Failure::Storage
                ),
            });
        let outcome = OperationOutcome {
            version: 1,
            id: id.to_string(),
            status: self.status,
            error,
        };
        let mut body = json!({"operation_id": id, "status":self.status, "pages":self.counts.pages,
            "rows":self.counts.rows,"bytes":self.counts.bytes});
        if let Some(receipt) = &self.receipt {
            body["receipt"] = json!(receipt);
        }
        let mut result = CallToolResult::success(vec![Content::text(body.to_string())]);
        result.structured_content = Some(body);
        result.meta = Some(Meta(
            [(OPERATION_META_KEY.to_owned(), json!(outcome))]
                .into_iter()
                .collect(),
        ));
        result
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    operation_id: Uuid,
    path: std::path::PathBuf,
    sha256: String,
    rows: u64,
    source: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct PublishIntent {
    source: String,
    proof: sink::PublicationProof,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    workspace_root: Option<(u64, u64, Option<u128>)>,
    retained_slot: Option<u8>,
    #[serde(default)]
    publishing: Option<PublishIntent>,
    binding: TransferBinding,
    progress: Progress,
}

impl Record {
    fn active(&self) -> bool {
        self.progress.active()
    }

    async fn save(
        &self,
        sessions: &crate::session::SessionManager,
        incarnation: i64,
    ) -> Result<(), Failure> {
        self.save_status(sessions, incarnation).await.map(|_| ())
    }

    async fn save_status(
        &self,
        sessions: &crate::session::SessionManager,
        incarnation: i64,
    ) -> Result<OperationStatus, Failure> {
        let key = record_key(self.binding.operation_id);
        sessions
            .update_extension_data_for_incarnation(&self.binding.owner, incarnation, |data| {
                let cancel = data.get_extension_state(&key, "cancel") == Some(&Value::Bool(true));
                if cancel && self.active() {
                    return Ok(Err(Failure::Cancelled));
                }
                let mut next = self.clone();
                if cancel && next.progress.status != OperationStatus::Completed {
                    next.progress.status = OperationStatus::Cancelled;
                    next.progress.failure = Some(Failure::Cancelled);
                }
                data.set_extension_state(&key, "v1", serde_json::to_value(&next)?);
                Ok(Ok(next.progress.status))
            })
            .await
            .map_err(|_| Failure::Storage)?
            .ok_or(Failure::Storage)?
    }
}

async fn verify_incarnation(
    sessions: &crate::session::SessionManager,
    owner: &str,
    incarnation: i64,
) -> Result<(), Failure> {
    if sessions
        .session_incarnation(owner)
        .await
        .map_err(|_| Failure::Admission)?
        != Some(incarnation)
    {
        return Err(Failure::Admission);
    }
    Ok(())
}

async fn bound_workspace(
    sessions: &crate::session::SessionManager,
    owner: &str,
    incarnation: i64,
) -> Result<std::path::PathBuf, Failure> {
    verify_incarnation(sessions, owner, incarnation).await?;
    let workspace = sessions
        .get_session(owner, false)
        .await
        .map_err(|_| Failure::Admission)?
        .working_dir;
    verify_incarnation(sessions, owner, incarnation).await?;
    Ok(workspace)
}

// Publication and the session database cannot share a transaction. The intent
// records the exact staged inode before linkat. A status read after a crash
// verifies the destination under read authority and never publishes a file.
async fn reconcile_publication(
    record: &mut Record,
    sessions: &crate::session::SessionManager,
    incarnation: i64,
) -> Result<(), Failure> {
    let Some(intent) = &record.publishing else {
        return Ok(());
    };
    {
        use biorouter_sandbox::{bounded_fs::authorized_path, AccessMode};
        let binding = &record.binding;
        let workspace = bound_workspace(sessions, &binding.owner, incarnation).await?;
        let path = workspace.join(&binding.filename);
        if path != intent.proof.receipt.path
            || intent.proof.receipt.operation_id != binding.operation_id
        {
            return Err(Failure::Admission);
        }
        let plan = biorouter_mcp::FileAccessPlan {
            requests: vec![biorouter_mcp::FileAccessRequest {
                path: path.clone(),
                access: AccessMode::Read,
                recursive: false,
            }],
        };
        let token = CancellationToken::new();
        let authority = crate::folder_access::FolderAccessManager::global()
            .admit_in_tree(
                &binding.owner,
                "code_execution__transfer_status",
                &workspace,
                &plan,
                &token,
                None,
                sessions,
            )
            .await
            .map_err(|_| Failure::Admission)?;
        let bound = |p: &std::path::Path| {
            authorized_path(
                authority.authority.token(),
                &binding.owner,
                &authority.action_id,
                p,
                AccessMode::Read,
            )
            .map_err(|_| Failure::Admission)
        };
        let root = bound(&workspace)?
            .open_dir()
            .map_err(|_| Failure::Admission)?
            .identity();
        if bound(&path)?.absolute_path() != path {
            return Err(Failure::Admission);
        }
        verify_incarnation(sessions, &binding.owner, incarnation).await?;
        if sink::TransferSink::verify_published(&workspace, binding, root, &intent.proof)
            .map_err(|_| Failure::Storage)?
        {
            record.progress.receipt = Some(public_receipt(&intent.proof.receipt, &intent.source));
            record.progress.status = OperationStatus::Completed;
            record.progress.failure = None;
        }
        record.publishing = None;
        Ok(())
    }
}

fn record_key(id: Uuid) -> String {
    format!("transfer_{id}")
}

async fn load(
    sessions: &crate::session::SessionManager,
    session: &str,
    incarnation: i64,
    id: Uuid,
) -> Result<Option<Record>, Failure> {
    let Some(value) = sessions
        .get_extension_state(session, &record_key(id), "v1")
        .await
        .map_err(|_| Failure::Storage)?
    else {
        return Ok(None);
    };
    let record: Record = serde_json::from_value(value).map_err(|_| Failure::Storage)?;
    if record.binding.operation_id != id
        || record.binding.owner != session
        || record.binding.session_incarnation != incarnation.to_string()
    {
        return Err(Failure::Storage);
    }
    Ok(Some(record))
}

// One writer per operation, including across daemon restarts. The lock contains
// no data and is never unlinked while another process might hold its inode.
fn lease(
    sessions: &crate::session::SessionManager,
    id: Uuid,
) -> Result<Option<std::fs::File>, Failure> {
    lease_named(sessions, &format!("op-{:02x}", id.as_bytes()[0]))
}

fn lease_named(
    sessions: &crate::session::SessionManager,
    name: &str,
) -> Result<Option<std::fs::File>, Failure> {
    #[cfg(windows)]
    {
        use biorouter_sandbox::bounded_fs::{BoundedFs, ExportDirectory};
        let base = sessions.storage().session_dir();
        let pinned = BoundedFs::open(base).map_err(|_| Failure::Storage)?;
        let root = ExportDirectory::open_verified(pinned.root(), pinned.identity())
            .map_err(|_| Failure::Storage)?;
        let locks = root
            .private_stage("transfer-locks")
            .map_err(|_| Failure::Storage)?;
        return match locks.edit_file(name, true) {
            Ok(mut file) => file
                .file()
                .try_clone()
                .map(Some)
                .map_err(|_| Failure::Storage),
            Err(e) if e.raw_os_error() == Some(32) => Ok(None),
            Err(_) => Err(Failure::Storage),
        };
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (sessions, name);
        Err(Failure::Storage)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let dir = sessions.storage().session_dir().join("transfer-locks");
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(Failure::Storage),
        }
        let directory = std::fs::symlink_metadata(&dir).map_err(|_| Failure::Storage)?;
        if !directory.is_dir()
            || directory.uid() != unsafe { libc::geteuid() }
            || directory.mode() & 0o077 != 0
        {
            return Err(Failure::Storage);
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(dir.join(name))
            .map_err(|_| Failure::Storage)?;
        let meta = file.metadata().map_err(|_| Failure::Storage)?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
        {
            return Err(Failure::Storage);
        }
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(file)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(_) => Err(Failure::Storage),
        }
    }
}

// A persistent reservation precedes the first staging write. A lost daemon
// leaves the same slot available to that operation alone. A full store refuses
// new exports instead of evicting an unverified workspace object.
const RETAINED_OPERATIONS: u8 = 8;

fn reserve_partial(
    sessions: &crate::session::SessionManager,
    id: Uuid,
    prior: Option<u8>,
) -> Result<(u8, std::fs::File), Failure> {
    use std::io::{Read, Seek, SeekFrom, Write};
    for index in 0..RETAINED_OPERATIONS {
        if prior.is_some_and(|reserved| reserved != index) {
            continue;
        }
        let Some(mut file) = lease_named(sessions, &format!("partial-{index}"))? else {
            continue;
        };
        let size = file.metadata().map_err(|_| Failure::Storage)?.len();
        if size == 16 {
            let mut owner = [0; 16];
            file.read_exact(&mut owner).map_err(|_| Failure::Storage)?;
            if owner != *id.as_bytes() {
                continue;
            }
        } else if size != 0 {
            return Err(Failure::Storage);
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|_| Failure::Storage)?;
        file.write_all(id.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| Failure::Storage)?;
        return Ok((index, file));
    }
    Err(Failure::Limit)
}

// Call with the operation lease held and the live sink closed. Reload the
// committed status: a concurrent cancellation can supersede a retryable error.
async fn cleanup_aborted(
    sessions: &crate::session::SessionManager,
    binding: &TransferBinding,
    incarnation: i64,
) -> Result<(), Failure> {
    use std::io::Read;
    let id = binding.operation_id;
    let mut record = load(sessions, &binding.owner, incarnation, id)
        .await?
        .ok_or(Failure::Storage)?;
    let Some(index) = record.retained_slot else {
        return Ok(());
    };
    if record.binding != *binding || index >= RETAINED_OPERATIONS {
        return Err(Failure::Storage);
    }
    if !(record.progress.status == OperationStatus::Cancelled
        || (record.progress.status == OperationStatus::Failed
            && matches!(
                record.progress.failure,
                Some(Failure::Admission | Failure::Invalid | Failure::Limit)
            )))
    {
        return Ok(());
    }
    if record.publishing.is_some() {
        reconcile_publication(&mut record, sessions, incarnation).await?;
        record.save(sessions, incarnation).await?;
        if record.progress.status == OperationStatus::Completed {
            return Ok(());
        }
    }
    let mut slot = lease_named(sessions, &format!("partial-{index}"))?.ok_or(Failure::Storage)?;
    let mut owner = Vec::new();
    (&mut slot)
        .take(17)
        .read_to_end(&mut owner)
        .map_err(|_| Failure::Storage)?;
    if owner.as_slice() == id.as_bytes() {
        if let Some(root) = record.workspace_root {
            let disk = DiskAuthority::admit(sessions, binding, &CancellationToken::new()).await?;
            verify_incarnation(sessions, &binding.owner, incarnation).await?;
            let approved = disk.verify(&binding.owner)?;
            if root != (approved.device, approved.file, approved.created_nanos) {
                return Err(Failure::Admission);
            }
            sink::TransferSink::cleanup_after_durable_abort(&disk.workspace, binding, approved)
                .map_err(|_| Failure::Storage)?;
        }
        // A missing workspace binding proves the worker never opened a sink.
        slot.set_len(0)
            .and_then(|_| slot.sync_all())
            .map_err(|_| Failure::Storage)?;
    } else if !owner.is_empty() && owner.len() != 16 {
        return Err(Failure::Storage);
    }
    // An empty or reassigned slot means a previous cleanup released it before
    // the database update. Never clear another operation's reservation.
    record.retained_slot = None;
    record.save(sessions, incarnation).await
}

static JOBS: LazyLock<Mutex<HashMap<Uuid, CancellationToken>>> = LazyLock::new(Default::default);
struct ActiveJob(Uuid);

impl Drop for ActiveJob {
    fn drop(&mut self) {
        JOBS.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(32);

fn rejected() -> CallToolResult {
    CallToolResult::error(vec![Content::text(
        "Transfer request unavailable or refused.",
    )])
}

fn binding(session: &str, incarnation: i64, spec: &StartTransferParams) -> Option<TransferBinding> {
    if spec.idempotency_key.trim().is_empty()
        || spec.idempotency_key.len() > 256
        || spec.tool.len() > 256
        || !spec.tool.contains("__")
        || !spec.destination.to_ascii_lowercase().ends_with(".csv")
        || spec.arguments.contains_key("cursor")
        || spec.expected_rows > MAX_ROWS
        || !(1..=3600).contains(&spec.deadline_seconds)
        || spec.columns.is_empty()
        || spec.columns.len() > 1024
        || spec.columns.iter().any(|c| c.is_empty() || c.len() > 1024)
        || spec.columns.iter().collect::<HashSet<_>>().len() != spec.columns.len()
    {
        return None;
    }
    let key = serde_json::to_vec(&(session, incarnation, &spec.idempotency_key)).ok()?;
    let digest = Sha256::digest(key);
    let mut canonical = serde_json::to_value(spec).ok()?;
    canonical.sort_all_objects();
    let request = serde_json::to_vec(&canonical).ok()?;
    if request.len() > 256 * 1024 {
        return None;
    }
    let binding = TransferBinding {
        operation_id: Uuid::from_bytes(digest[..16].try_into().ok()?),
        owner: session.to_owned(),
        session_incarnation: incarnation.to_string(),
        request_sha256: Sha256::digest(request).into(),
        filename: spec.destination.clone(),
        expected_rows: spec.expected_rows as u64,
        max_bytes: MAX_BYTES as u64,
        max_pages: MAX_PAGES as u64,
    };
    binding.validate().ok()?;
    Some(binding)
}

async fn request_cancel(
    sessions: &crate::session::SessionManager,
    session: &str,
    incarnation: i64,
    id: Uuid,
) -> Result<(), Failure> {
    let key = record_key(id);
    sessions
        .update_extension_data_for_incarnation(session, incarnation, |data| {
            let current: Record = serde_json::from_value(
                data.get_extension_state(&key, "v1")
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("missing operation"))?,
            )?;
            if current.progress.status != OperationStatus::Completed {
                data.set_extension_state(&key, "cancel", Value::Bool(true));
            }
            Ok(())
        })
        .await
        .map_err(|_| Failure::Storage)?
        .ok_or(Failure::Storage)
}

impl CodeExecutionClient {
    pub(super) async fn transfer_lookup(
        &self,
        session: &str,
        selector: TransferSelector,
        cancel: bool,
    ) -> CallToolResult {
        let Ok(id) = Uuid::parse_str(&selector.operation_id) else {
            return rejected();
        };
        let Ok(Some(incarnation)) = self
            .context
            .session_manager
            .session_incarnation(session)
            .await
        else {
            return rejected();
        };
        let sessions = &self.context.session_manager;
        let Ok(Some(mut record)) = load(sessions, session, incarnation, id).await else {
            return rejected();
        };
        if cancel
            && record.progress.status != OperationStatus::Completed
            && request_cancel(sessions, session, incarnation, id)
                .await
                .is_err()
        {
            return rejected();
        }
        if record.active()
            || record.publishing.is_some()
            || (cancel
                && (record.progress.status == OperationStatus::Failed
                    || record.retained_slot.is_some()
                        && record.progress.status == OperationStatus::Cancelled))
        {
            if let Some(stop) = JOBS.lock().unwrap().get(&id) {
                if cancel {
                    stop.cancel();
                }
                if !record.progress.active() {
                    jobs::mark_seen_at(session, &id.to_string(), incarnation);
                }
                return record.progress.result(id);
            }
            match lease(sessions, id) {
                Ok(Some(_guard)) => {
                    // Re-read after acquiring the writer lease: publication may
                    // have finished between the first read and the lock.
                    let Ok(Some(latest)) = load(sessions, session, incarnation, id).await else {
                        return rejected();
                    };
                    record = latest;
                    if reconcile_publication(&mut record, sessions, incarnation)
                        .await
                        .is_err()
                    {
                        return rejected();
                    }
                    if record.progress.status == OperationStatus::Completed
                        && record.save(sessions, incarnation).await.is_err()
                    {
                        return rejected();
                    }
                    let cancelled = match sessions
                        .get_extension_state(session, &record_key(id), "cancel")
                        .await
                    {
                        Ok(flag) => flag == Some(Value::Bool(true)),
                        Err(_) => return rejected(),
                    };
                    if record.active()
                        || (cancelled && record.progress.status == OperationStatus::Failed)
                    {
                        record.progress.status = if cancelled {
                            OperationStatus::Cancelled
                        } else {
                            OperationStatus::Failed
                        };
                        record.progress.failure = Some(if cancelled {
                            Failure::Cancelled
                        } else {
                            Failure::Storage
                        });
                        if record.save(sessions, incarnation).await.is_err() {
                            return rejected();
                        }
                    }
                    if cancel
                        && cleanup_aborted(sessions, &record.binding, incarnation)
                            .await
                            .is_err()
                    {
                        tracing::warn!("Terminal transfer cleanup remains pending");
                    }
                }
                Ok(None) => {}
                _ => return rejected(),
            }
        }
        if !record.progress.active() {
            jobs::mark_seen_at(session, &id.to_string(), incarnation);
        }
        record.progress.result(id)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Continuation {
    snapshot: String,
    next: String,
    seen: Vec<String>,
}

async fn recover_for_retry(
    previous: &mut Record,
    sessions: &crate::session::SessionManager,
    binding: &TransferBinding,
    incarnation: i64,
) -> Option<CallToolResult> {
    let id = binding.operation_id;
    if &previous.binding != binding {
        return Some(rejected());
    }
    if reconcile_publication(previous, sessions, incarnation)
        .await
        .is_err()
    {
        return Some(rejected());
    }
    if previous.progress.status == OperationStatus::Completed {
        if previous.save(sessions, incarnation).await.is_err() {
            return Some(rejected());
        }
        return Some(previous.progress.result(id));
    }
    match sessions
        .get_extension_state(&binding.owner, &record_key(id), "cancel")
        .await
    {
        Ok(Some(Value::Bool(true))) => {
            previous.progress.status = OperationStatus::Cancelled;
            previous.progress.failure = Some(Failure::Cancelled);
            if previous.save(sessions, incarnation).await.is_err() {
                return Some(rejected());
            }
            let _ = cleanup_aborted(sessions, binding, incarnation).await;
            return Some(previous.progress.result(id));
        }
        Ok(None) => {}
        _ => return Some(rejected()),
    }
    if !previous.active()
        && !matches!(
            previous.progress.failure,
            Some(
                Failure::Unavailable
                    | Failure::ProviderChanged
                    | Failure::Timeout
                    | Failure::Storage
            )
        )
    {
        let _ = cleanup_aborted(sessions, binding, incarnation).await;
        return Some(previous.progress.result(id));
    }

    None
}

impl CodeExecutionClient {
    async fn admit_transfer(
        &self,
        session: &str,
        cap: CallCapability,
        spec: &StartTransferParams,
    ) -> Option<(TransferBinding, PageCall)> {
        let host = watch::host_for(session, &self.context.session_manager);
        let incarnation = host.incarnation(session).await?;
        let mut binding = binding(session, incarnation, spec)?;
        let catalogue = self.get_catalogue(Some(cap), session).await;
        if !catalogue.iter().any(|tool| {
            tool.name.as_ref() == spec.tool
                && grade_annotations(tool.annotations.as_ref()) == ToolRisk::Low
        }) {
            return None;
        }
        let mut judge = Self::script_judge(session, &catalogue).ok()??;
        judge.gate = Arc::new(judge.gate.detached());
        let manager = self
            .context
            .extension_manager
            .as_ref()
            .and_then(std::sync::Weak::upgrade)?;
        let provider = manager.bound_model_provider().await?;
        let (supplier, supplier_digest, registration) =
            manager.transfer_supplier(&spec.tool).await?;
        let definition = catalogue
            .iter()
            .find(|tool| tool.name.as_ref() == spec.tool)?;
        let restore_binding = provider.restore_binding();
        let destination = provider.computer_use_destination_identity();
        if destination.is_none()
            && matches!(
                &restore_binding,
                crate::providers::provider_binding::ProviderRestoreBinding::Registry { .. }
            )
        {
            return None;
        }
        let mut identity = json!([
            binding.request_sha256,
            supplier_digest,
            definition,
            provider.get_name(),
            restore_binding,
            destination,
            format!("{cap:?}")
        ]);
        identity.sort_all_objects();
        let identity = serde_json::to_vec(&identity).ok()?;
        binding.request_sha256 = Sha256::digest(identity).into();
        let caller = PageCall {
            session: session.into(),
            incarnation,
            host,
            supplier,
            supplier_digest,
            registration,
            declaration: definition.clone(),
            judge,
            manager,
            provider,
            cap,
        };
        Some((binding, caller))
    }

    pub(super) async fn start_transfer(
        &self,
        session: &str,
        cap: CallCapability,
        spec: StartTransferParams,
        turn: CancellationToken,
    ) -> CallToolResult {
        let Some((binding, caller)) = self.admit_transfer(session, cap, &spec).await else {
            return rejected();
        };
        let incarnation = caller.incarnation;
        let id = binding.operation_id;
        if turn.is_cancelled() {
            return rejected();
        }
        let stop = CancellationToken::new();
        let sessions = Arc::clone(&self.context.session_manager);
        let guard = match lease(&sessions, id) {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                return match load(&sessions, session, incarnation, id).await {
                    Ok(Some(prior)) if prior.binding == binding => {
                        prior
                            .progress
                            .start_result(session, incarnation, id, cap.tier(), turn)
                            .await
                    }
                    _ => rejected(),
                }
            }
            Err(_) => return rejected(),
        };
        let previous = match load(&sessions, session, incarnation, id).await {
            Ok(record) => record,
            Err(_) => return rejected(),
        };

        let mut workspace_root = None;
        let mut retained_slot = None;
        let mut counts = TransferCounts::default();
        if let Some(mut previous) = previous {
            if let Some(result) =
                recover_for_retry(&mut previous, &sessions, &binding, incarnation).await
            {
                if OperationOutcome::from_call(&result).is_some() {
                    jobs::mark_seen_at(session, &id.to_string(), incarnation);
                }
                return result;
            }
            workspace_root = previous.workspace_root;
            retained_slot = previous.retained_slot;
            counts = previous.progress.counts;
        }
        let Ok(slot) = SLOTS.try_acquire() else {
            return rejected();
        };
        let Ok((index, reservation)) = reserve_partial(&sessions, id, retained_slot) else {
            return CallToolResult::error(vec![Content::text(
                "Transfer staging capacity is unavailable.",
            )]);
        };
        let mut record = Record {
            workspace_root,
            retained_slot: Some(index),
            publishing: None,
            binding: binding.clone(),
            progress: Progress {
                status: OperationStatus::Queued,
                counts,
                failure: None,
                receipt: None,
            },
        };
        if record.save(&sessions, incarnation).await.is_err() {
            if retained_slot.is_none() {
                let _ = reservation.set_len(0);
            }
            return rejected();
        }
        let initial = record.progress.clone();
        JOBS.lock().unwrap().insert(id, stop.clone());
        tokio::spawn(async move {
            let (_lease, _slot, _registration) = (guard, slot, ActiveJob(id));
            let result = run_transfer(&caller, &spec, &mut record, &sessions, &stop).await;
            stop.cancel();
            finish_transfer(&mut record, result, &sessions, incarnation, reservation).await;
        });
        initial
            .start_result(session, incarnation, id, cap.tier(), turn)
            .await
    }
}

async fn finish_transfer(
    record: &mut Record,
    result: Result<(Receipt, sink::TransferSink, DiskAuthority), Failure>,
    sessions: &crate::session::SessionManager,
    incarnation: i64,
    reservation: std::fs::File,
) {
    let cleanup = match result {
        Ok((receipt, sink, disk)) => {
            record.publishing = None;
            record.progress.receipt = Some(receipt);
            record.progress.status = OperationStatus::Completed;
            Some((sink, disk))
        }
        Err(failure) => {
            record.progress.failure = Some(failure);
            record.progress.status = if matches!(failure, Failure::Cancelled) {
                OperationStatus::Cancelled
            } else {
                OperationStatus::Failed
            };
            None
        }
    };
    let Ok(status) = record.save_status(sessions, incarnation).await else {
        tracing::warn!("Could not persist terminal transfer status");
        return;
    };
    let outcome = match status {
        OperationStatus::Completed => JobOutcome::Completed,
        OperationStatus::Cancelled => JobOutcome::Cancelled,
        OperationStatus::Failed => {
            let failure = record
                .progress
                .failure
                .expect("failed transfer has a cause");
            JobOutcome::Failed {
                code: failure.code().into(),
                message: "Transfer stopped before publication.".into(),
            }
        }
        OperationStatus::Queued | OperationStatus::Running => unreachable!("terminal transfer"),
    };
    jobs::finished(
        &record.binding.owner,
        &record.binding.operation_id.to_string(),
        outcome,
    );
    if let Some((mut sink, disk)) = cleanup {
        if verify_incarnation(sessions, &record.binding.owner, incarnation)
            .await
            .is_ok()
            && disk.verify(&record.binding.owner).is_ok()
            && sink.cleanup_after_durable_receipt().is_ok()
            && reservation
                .set_len(0)
                .and_then(|_| reservation.sync_all())
                .is_err()
        {
            tracing::warn!("Could not release transfer staging reservation");
        }
    } else {
        drop(reservation);
        if cleanup_aborted(sessions, &record.binding, incarnation)
            .await
            .is_err()
        {
            tracing::warn!("Terminal transfer cleanup remains pending");
        }
    }
}

struct DiskAuthority {
    admission: crate::folder_access::FileAdmission,
    workspace: std::path::PathBuf,
    targets: Vec<std::path::PathBuf>,
    grants: Vec<biorouter_sandbox::bounded_fs::BoundedPath>,
}

impl DiskAuthority {
    async fn admit_worker_workspace(
        manager: &crate::agents::extension_manager::ExtensionManager,
        binding: &TransferBinding,
        incarnation: i64,
        stop: &CancellationToken,
    ) -> Result<(Self, biorouter_sandbox::bounded_fs::RootIdentity), Failure> {
        let sessions = &manager.get_context().session_manager;
        let workspace = bound_workspace(sessions, &binding.owner, incarnation).await?;
        if stop.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        let retained = manager
            .pin_transfer_workspace(&binding.owner, &workspace)
            .await
            .ok_or(Failure::Admission)?;
        let disk = Self::admit_workspace(sessions, binding, stop, workspace).await?;
        let identity = disk.verify(&binding.owner)?;
        if identity != retained {
            return Err(Failure::Admission);
        }
        Ok((disk, identity))
    }

    async fn admit(
        sessions: &crate::session::SessionManager,
        binding: &TransferBinding,
        stop: &CancellationToken,
    ) -> Result<Self, Failure> {
        let incarnation = binding
            .session_incarnation
            .parse::<i64>()
            .map_err(|_| Failure::Admission)?;
        let workspace = bound_workspace(sessions, &binding.owner, incarnation).await?;
        Self::admit_workspace(sessions, binding, stop, workspace).await
    }

    async fn admit_workspace(
        sessions: &crate::session::SessionManager,
        binding: &TransferBinding,
        stop: &CancellationToken,
        workspace: std::path::PathBuf,
    ) -> Result<Self, Failure> {
        use biorouter_sandbox::AccessMode;
        let stage = workspace.join(format!(".biorouter-transfer-{}", binding.operation_id));
        let targets = vec![
            workspace.join(&binding.filename),
            stage.clone(),
            stage.join("data"),
            stage.join("checkpoint"),
            stage.join("checkpoint.next"),
            stage.join("lock"),
        ];
        let plan = biorouter_mcp::FileAccessPlan {
            requests: targets
                .iter()
                .map(|path| biorouter_mcp::FileAccessRequest {
                    path: path.clone(),
                    access: AccessMode::Write,
                    recursive: false,
                })
                .collect(),
        };
        let admission = crate::folder_access::FolderAccessManager::global()
            .admit_in_tree(
                &binding.owner,
                "code_execution__start_transfer",
                &workspace,
                &plan,
                stop,
                None,
                sessions,
            )
            .await
            .map_err(|_| Failure::Admission)?;
        let grants = targets
            .iter()
            .map(|target| {
                let path = biorouter_sandbox::bounded_fs::authorized_path(
                    admission.authority.token(),
                    &binding.owner,
                    &admission.action_id,
                    target,
                    AccessMode::Write,
                )
                .map_err(|_| Failure::Admission)?;
                if path.absolute_path() != *target {
                    return Err(Failure::Admission);
                }
                Ok(path)
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        Ok(Self {
            grants,
            admission,
            workspace,
            targets,
        })
    }

    fn verify(&self, owner: &str) -> Result<biorouter_sandbox::bounded_fs::RootIdentity, Failure> {
        use biorouter_sandbox::{bounded_fs::authorized_path, AccessMode};
        let bound = |path: &std::path::Path| {
            authorized_path(
                self.admission.authority.token(),
                owner,
                &self.admission.action_id,
                path,
                AccessMode::Write,
            )
            .map_err(|_| Failure::Admission)
        };
        let guard =
            biorouter_mcp::secret_guard::SecretGuard::for_bounded_path(&bound(&self.workspace)?)
                .map_err(|_| Failure::Admission)?;
        let permissions =
            crate::permission::ToolPermissionStore::load().map_err(|_| Failure::Admission)?;
        for name in [
            "code_execution__start_transfer",
            "developer__text_editor",
            "files__text_editor",
        ] {
            use crate::config::permission::{PermissionLevel, PermissionManager};
            let manager = PermissionManager::instance();
            let managed = crate::managed::ManagedPolicy::load().permission_for(name);
            let editor = name != "code_execution__start_transfer";
            if matches!(managed, Some(crate::managed::ManagedVerdict::Deny))
                || editor && matches!(managed, Some(crate::managed::ManagedVerdict::Ask))
                || [
                    manager.get_user_permission(name),
                    manager.get_smart_approve_permission(name),
                ]
                .into_iter()
                .any(|level| {
                    level == Some(PermissionLevel::NeverAllow)
                        || editor && level == Some(PermissionLevel::AskBefore)
                })
                || permissions.denies_file_access(name, &self.targets, &self.workspace, true)
            {
                return Err(Failure::Admission);
            }
        }
        for (target, grant) in self.targets.iter().zip(&self.grants) {
            // The sink holds exclusive Windows staging handles. Checking the
            // retained authorization stays live without reopening an owned file.
            let floor = biorouter_mcp::secret_guard::SecretGuard::for_bounded_path(grant)
                .map_err(|_| Failure::Admission)?;
            if guard.is_denied(target)
                || floor.is_denied(target)
                || grant.absolute_path() != *target
            {
                return Err(Failure::Admission);
            }
        }
        let root = bound(&self.workspace)?
            .open_dir()
            .map_err(|_| Failure::Admission)?;
        if root.root() != self.workspace {
            return Err(Failure::Admission);
        }
        Ok(root.identity())
    }
}

async fn run_transfer(
    caller: &PageCall,
    spec: &StartTransferParams,
    record: &mut Record,
    sessions: &crate::session::SessionManager,
    stop: &CancellationToken,
) -> Result<(Receipt, sink::TransferSink, DiskAuthority), Failure> {
    let owned_binding = record.binding.clone();
    let binding = &owned_binding;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(spec.deadline_seconds);
    let control = TransferControl { stop, deadline };
    let run = async {
        caller.check_binding().await?;
        let (disk, identity) = DiskAuthority::admit_worker_workspace(
            &caller.manager,
            binding,
            caller.incarnation,
            stop,
        )
        .await?;
        let root = (identity.device, identity.file, identity.created_nanos);
        if record.workspace_root.is_some_and(|old| old != root) {
            return Err(Failure::Admission);
        }
        record.workspace_root = Some(root);
        record.save(sessions, caller.incarnation).await?;
        control.check()?;
        let mut sink =
            sink::TransferSink::open_verified(&disk.workspace, binding.clone(), identity)
                .map_err(|_| Failure::Storage)?;
        loop {
            let counts = sink.counts();
            record.progress.counts = counts;
            record.progress.status = OperationStatus::Running;
            record.save(sessions, caller.incarnation).await?;
            control.check()?;
            if !caller
                .host
                .chat_is_current(&binding.owner, Some(caller.incarnation))
                .await
            {
                return Err(Failure::Admission);
            }
            caller.check_binding().await?;
            disk.verify(&binding.owner)?;
            if counts.pages > 0 && sink.cursor().is_none() {
                if counts.rows != binding.expected_rows {
                    return Err(Failure::Invalid);
                }
                control.check()?;
                let receipt = publish_ready(
                    &mut sink,
                    &disk,
                    record,
                    sessions,
                    caller.incarnation,
                    &spec.tool,
                    &control,
                )
                .await?;
                return Ok((receipt, sink, disk));
            }
            if counts.pages >= binding.max_pages {
                return Err(Failure::Limit);
            }
            let (bytes, rows, next) = caller
                .read_page(spec, sink.cursor(), counts, binding.expected_rows, stop)
                .await?;
            caller.check_binding().await?;
            verify_incarnation(sessions, &binding.owner, caller.incarnation).await?;
            disk.verify(&binding.owner)?;
            control.check()?;
            sink.append_page(&bytes, rows, next)
                .map_err(|_| Failure::Storage)?;
        }
    };
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Failure::Cancelled),
        _ = tokio::time::sleep_until(deadline) => Err(Failure::Timeout),
        result = run => result,
    }
}

struct TransferControl<'a> {
    stop: &'a CancellationToken,
    deadline: tokio::time::Instant,
}

impl TransferControl<'_> {
    fn check(&self) -> Result<(), Failure> {
        if self.stop.is_cancelled() {
            Err(Failure::Cancelled)
        } else if tokio::time::Instant::now() >= self.deadline {
            Err(Failure::Timeout)
        } else {
            Ok(())
        }
    }
}

async fn publish_ready(
    sink: &mut sink::TransferSink,
    disk: &DiskAuthority,
    record: &mut Record,
    sessions: &crate::session::SessionManager,
    incarnation: i64,
    source: &str,
    control: &TransferControl<'_>,
) -> Result<Receipt, Failure> {
    let binding = &record.binding;
    disk.verify(&binding.owner)?;
    let proof = sink.prepare_publication().map_err(|_| Failure::Storage)?;
    if proof.receipt.counts != record.progress.counts
        || proof.receipt.counts.rows != binding.expected_rows
    {
        return Err(Failure::Invalid);
    }
    record.publishing = Some(PublishIntent {
        source: source.into(),
        proof,
    });
    record.save(sessions, incarnation).await?;
    disk.verify(&binding.owner)?;
    control.check()?;
    let receipt = sink.publish().map_err(|_| Failure::Storage)?;
    Ok(public_receipt(&receipt, source))
}

fn public_receipt(receipt: &sink::TransferReceipt, source: &str) -> Receipt {
    Receipt {
        operation_id: receipt.operation_id,
        path: receipt.path.clone(),
        rows: receipt.counts.rows,
        sha256: hex_digest(&receipt.sha256),
        source: source.into(),
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        write!(&mut hex, "{byte:02x}").expect("writing to String");
    }
    hex
}

fn contains_schema_reference(schema: &Value) -> bool {
    match schema {
        Value::Object(map) => map.iter().any(|(key, child)| {
            matches!(
                key.as_str(),
                "$ref" | "$dynamicRef" | "$recursiveRef" | "$schema"
            ) && !(key == "$schema"
                && matches!(
                    child.as_str(),
                    Some(
                        "https://json-schema.org/draft/2020-12/schema"
                            | "http://json-schema.org/draft-07/schema#"
                    )
                ))
                || contains_schema_reference(child)
        }),
        Value::Array(items) => items.iter().any(contains_schema_reference),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> StartTransferParams {
        StartTransferParams {
            idempotency_key: "synthetic-job".into(),
            tool: "fixture__list_rows".into(),
            arguments: JsonObject::new(),
            columns: vec!["label".into()],
            expected_rows: 2,
            destination: "fixture.csv".into(),
            deadline_seconds: 30,
        }
    }

    #[tokio::test]
    async fn start_returns_the_job_contract() {
        let id = Uuid::new_v4();
        let progress = Progress {
            counts: TransferCounts::default(),
            status: OperationStatus::Queued,
            failure: None,
            receipt: None,
        };
        let result = progress
            .start_result(
                "fixture-transfer-session",
                1,
                id,
                ProviderTier::Public,
                CancellationToken::new(),
            )
            .await;
        assert_eq!(
            result.structured_content,
            Some(json!({"job_id":id,"kind":"transfer"}))
        );
        assert_eq!(
            result.meta.unwrap().get("io.biorouter/job"),
            Some(&json!({"version":1,"id":id,"check":{"local":"transfer"}}))
        );
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn coordinator_publication_uses_live_sink_identity() {
        use crate::session::{SessionManager, SessionType};
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let workspace = workspace.canonicalize().unwrap();
        let sessions = Arc::new(SessionManager::new_ephemeral(tmp.path().join("database")));
        let session = sessions
            .create_session(
                workspace.clone(),
                "synthetic export".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let incarnation = sessions
            .session_incarnation(&session.id)
            .await
            .unwrap()
            .unwrap();
        let manager = crate::agents::extension_manager::ExtensionManager::new(
            Arc::new(tokio::sync::Mutex::new(None)),
            Arc::clone(&sessions),
        );
        let spec = fixture();
        let binding = binding(&session.id, incarnation, &spec).unwrap();
        let stop = CancellationToken::new();
        manager.set_working_dir(tmp.path().to_owned()).await;
        assert!(matches!(
            DiskAuthority::admit_worker_workspace(&manager, &binding, incarnation, &stop).await,
            Err(Failure::Admission)
        ));
        manager.set_working_dir(workspace.clone()).await;
        let (disk, _) =
            DiskAuthority::admit_worker_workspace(&manager, &binding, incarnation, &stop)
                .await
                .unwrap();
        let mut sink = sink::TransferSink::open_verified(
            &workspace,
            binding.clone(),
            disk.verify(&session.id).unwrap(),
        )
        .unwrap();
        let payload = b"label\r\none\r\ntwo\r\n";
        sink.append_page(payload, 2, None).unwrap();
        let mut record = Record {
            workspace_root: None,
            retained_slot: None,
            publishing: None,
            binding: binding.clone(),
            progress: Progress {
                counts: sink.counts(),
                status: OperationStatus::Running,
                failure: None,
                receipt: None,
            },
        };
        let receipt = publish_ready(
            &mut sink,
            &disk,
            &mut record,
            &sessions,
            incarnation,
            &spec.tool,
            &TransferControl {
                stop: &stop,
                deadline: tokio::time::Instant::now() + Duration::from_secs(60),
            },
        )
        .await
        .unwrap();
        assert_eq!(receipt.rows, 2);
        assert_eq!(receipt.sha256, hex_digest(&Sha256::digest(payload)));
        drop(sink);
        stop.cancel();
        let id = binding.operation_id;
        let mut recovered = load(&sessions, &session.id, incarnation, id)
            .await
            .unwrap()
            .unwrap();
        reconcile_publication(&mut recovered, &sessions, incarnation)
            .await
            .unwrap();
        assert_eq!(recovered.progress.status, OperationStatus::Completed);
        assert_eq!(recovered.progress.receipt.unwrap().operation_id, id);
        assert_eq!(std::fs::read(receipt.path).unwrap(), payload);
        crate::folder_access::FolderAccessManager::global().end_session(&session.id);
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn cancelling_retryable_transfer_discards_partial_and_releases_its_slot() {
        use crate::session::{SessionManager, SessionType};
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let workspace = workspace.canonicalize().unwrap();
        let sessions = Arc::new(SessionManager::new_ephemeral(tmp.path().join("database")));
        let session = sessions
            .create_session(
                workspace.clone(),
                "synthetic cancellation".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let inc = sessions
            .session_incarnation(&session.id)
            .await
            .unwrap()
            .unwrap();
        let binding = binding(&session.id, inc, &fixture()).unwrap();
        let id = binding.operation_id;
        crate::folder_access::FolderAccessManager::global()
            .pin_workspace(&session.id, &workspace)
            .unwrap();
        let disk = DiskAuthority::admit(&sessions, &binding, &CancellationToken::new())
            .await
            .unwrap();
        let approved = disk.verify(&session.id).unwrap();
        let (slot, hold) = reserve_partial(&sessions, id, None).unwrap();
        let mut sink =
            sink::TransferSink::open_verified(&workspace, binding.clone(), approved).unwrap();
        sink.append_page(b"fixture\r\n", 1, Some(json!("synthetic-cursor")))
            .unwrap();
        let record = Record {
            workspace_root: Some((approved.device, approved.file, approved.created_nanos)),
            retained_slot: Some(slot),
            publishing: None,
            binding: binding.clone(),
            progress: Progress {
                counts: sink.counts(),
                status: OperationStatus::Failed,
                failure: Some(Failure::Unavailable),
                receipt: None,
            },
        };
        record.save(&sessions, inc).await.unwrap();
        drop(sink);
        drop(hold);
        let data = workspace
            .join(format!(".biorouter-transfer-{id}"))
            .join("data");
        cleanup_aborted(&sessions, &binding, inc).await.unwrap();
        assert!(data.is_file());
        let other = Uuid::new_v4();
        assert!(reserve_partial(&sessions, other, Some(slot)).is_err());
        let client = CodeExecutionClient::new(super::super::PlatformExtensionContext {
            extension_manager: None,
            session_manager: sessions.clone(),
        })
        .unwrap();
        let reply = client
            .transfer_lookup(
                &session.id,
                TransferSelector {
                    operation_id: id.to_string(),
                },
                true,
            )
            .await;
        assert_eq!(
            OperationOutcome::from_call(&reply).unwrap().status,
            OperationStatus::Cancelled
        );
        assert!(!data.exists());
        let terminal = load(&sessions, &session.id, inc, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(terminal.progress.status, OperationStatus::Cancelled);
        assert_eq!(terminal.binding.operation_id, id);
        assert!(terminal.retained_slot.is_none());
        // A process another test starts can hold a copy of the lock for a moment, so
        // the slot is asked for until it is free.
        let mut released = false;
        for _ in 0..200 {
            released = reserve_partial(&sessions, other, Some(slot)).is_ok();
            if released {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(released);
        crate::folder_access::FolderAccessManager::global().end_session(&session.id);
    }

    #[tokio::test]
    async fn cancellation_survives_loss_of_the_worker() {
        use crate::session::{SessionManager, SessionType};
        let tmp = tempfile::tempdir().unwrap();
        let sessions = Arc::new(SessionManager::new_ephemeral(tmp.path().into()));
        let session = sessions
            .create_session(
                tmp.path().into(),
                "synthetic interruption".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let inc = sessions
            .session_incarnation(&session.id)
            .await
            .unwrap()
            .unwrap();
        let binding = binding(&session.id, inc, &fixture()).unwrap();
        let id = binding.operation_id;
        let record = Record {
            workspace_root: None,
            retained_slot: None,
            publishing: None,
            binding,
            progress: Progress {
                counts: TransferCounts::default(),
                status: OperationStatus::Running,
                failure: None,
                receipt: None,
            },
        };
        record.save(&sessions, inc).await.unwrap();
        let client = CodeExecutionClient::new(super::super::PlatformExtensionContext {
            extension_manager: None,
            session_manager: sessions.clone(),
        })
        .unwrap();
        let reply = client
            .transfer_lookup(
                &session.id,
                TransferSelector {
                    operation_id: id.to_string(),
                },
                true,
            )
            .await;
        assert_eq!(
            OperationOutcome::from_call(&reply).unwrap().status,
            OperationStatus::Cancelled
        );
        assert_eq!(
            load(&sessions, &session.id, inc, id)
                .await
                .unwrap()
                .unwrap()
                .progress
                .status,
            OperationStatus::Cancelled
        );
        assert!(record.save(&sessions, inc).await.is_err());
    }

    #[tokio::test]
    async fn confidential_page_refuses_a_matching_hook_before_invocation() {
        use crate::agents::script_call_gate::{test_support::gate, ScriptCallVerdict};
        use crate::config::{permission::PermissionLevel, BioRouterMode};
        let tmp = tempfile::tempdir().unwrap();
        let hooks=crate::hooks::HooksManager::with_config(
            serde_yaml::from_str("PreToolUse:\n  - matcher: fixture__list_rows\n    hooks:\n      - type: command\n        command: missing-synthetic-program").unwrap(),
            false,Arc::new(tokio::sync::Mutex::new(None)));
        let (gate, permissions) =
            gate(tmp.path(), BioRouterMode::Approve, Arc::new(hooks), false).await;
        permissions.update_user_permission("fixture__list_rows", PermissionLevel::AlwaysAllow);
        let call = CallToolRequestParams {
            task: None,
            name: "fixture__list_rows".into(),
            arguments: json!({"cursor":"synthetic-private-cursor"})
                .as_object()
                .cloned(),
            meta: None,
        };
        let risks = crate::permission::tool_risk::ToolRiskRegistry::new();
        let stop = CancellationToken::new();
        let result = super::super::CONFIDENTIAL_PAGE
            .scope(
                (),
                gate.judge(call, CallCapability::for_test_restricted(), &risks, &stop),
            )
            .await;
        let ScriptCallVerdict::Refuse(reason) = result else {
            panic!("a matching full-input hook must block continuation")
        };
        assert!(reason.message.contains("full-input hook"));
        assert!(!reason.message.contains("synthetic-private-cursor"));
    }

    #[test]
    fn retries_bind_the_request_and_the_chat_incarnation() {
        let mut spec = fixture();
        let first = binding("fixture-chat", 1, &spec).unwrap();
        assert_eq!(first, binding("fixture-chat", 1, &spec).unwrap());
        assert_ne!(
            first.operation_id,
            binding("fixture-chat", 2, &spec).unwrap().operation_id
        );
        spec.expected_rows += 1;
        let changed = binding("fixture-chat", 1, &spec).unwrap();
        assert_eq!(first.operation_id, changed.operation_id);
        assert_ne!(first.request_sha256, changed.request_sha256);
        spec.arguments
            .insert("cursor".into(), json!("synthetic-cursor"));
        assert!(binding("fixture-chat", 1, &spec).is_none());
    }

    #[tokio::test]
    async fn terminal_timeout_publishes_a_typed_finish_without_transfer_output() {
        use crate::session::{SessionManager, SessionType};

        let tmp = tempfile::tempdir().unwrap();
        let sessions = SessionManager::new_ephemeral(tmp.path().join("database"));
        let session = sessions
            .create_session(
                tmp.path().to_owned(),
                "synthetic timeout".into(),
                SessionType::User,
            )
            .await
            .unwrap();
        let incarnation = sessions
            .session_incarnation(&session.id)
            .await
            .unwrap()
            .unwrap();
        let binding = binding(&session.id, incarnation, &fixture()).unwrap();
        let id = binding.operation_id;
        let (slot, reservation) = reserve_partial(&sessions, id, None).unwrap();
        let mut record = Record {
            workspace_root: None,
            retained_slot: Some(slot),
            publishing: None,
            binding,
            progress: Progress {
                counts: TransferCounts::default(),
                status: OperationStatus::Running,
                failure: None,
                receipt: None,
            },
        };
        record.save(&sessions, incarnation).await.unwrap();
        let mut ends = jobs::subscribe_finished();
        finish_transfer(
            &mut record,
            Err(Failure::Timeout),
            &sessions,
            incarnation,
            reservation,
        )
        .await;
        let end = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let end = ends.recv().await.unwrap();
                if end.session_id == session.id {
                    break end;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(end.job_id, id.to_string());
        assert_eq!(
            end.outcome,
            JobOutcome::Failed {
                code: "timeout".into(),
                message: "Transfer stopped before publication.".into(),
            }
        );
        let terminal = load(&sessions, &session.id, incarnation, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(terminal.progress.status, OperationStatus::Failed);
        assert!(terminal.progress.receipt.is_none());
    }

    #[test]
    fn deadline_projects_as_typed_retryable_failure() {
        let progress = Progress {
            counts: TransferCounts::default(),
            status: OperationStatus::Failed,
            failure: Some(Failure::Timeout),
            receipt: None,
        };
        let result = progress.result(Uuid::new_v4());
        let operation = OperationOutcome::from_call(&result).unwrap();
        assert_eq!(operation.status, OperationStatus::Failed);
        let error = operation.error.unwrap();
        assert_eq!(error.code, "timeout");
        assert!(error.retryable);
    }
}
