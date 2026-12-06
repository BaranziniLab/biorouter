use super::local_files::{self, Direction, Selection, CHUNK, MAX_SIZE};
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

static SERVICES: LazyLock<Mutex<BTreeMap<PathBuf, Arc<TransferService>>>> =
    LazyLock::new(Mutex::default);
const MAX_RECEIPTS: usize = 32;
fn id() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}
fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// What a file selection is for: a transfer, or approving the cleanup of a download's
/// partial file.
#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilePurpose {
    #[default]
    Transfer,
    Cleanup,
}
/// A local file the person chose (`POST /crew/files`): the source of an upload, or the
/// destination of a download.
#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileRequest {
    #[serde(default)]
    pub approval_pending: bool,
    #[serde(default)]
    #[schema(inline)]
    pub expected_mode: Option<biorouter::crew::ClusterMode>,
    #[serde(default)]
    pub purpose: FilePurpose,
    pub connection_id: String,
    pub channel_id: String,
    pub direction: Direction,
    #[schema(value_type = String)]
    pub path: PathBuf,
    #[serde(default)]
    pub overwrite: bool,
    pub blob_id: Option<String>,
    pub transfer_id: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
}
/// Start a transfer with a file selection the person made (`POST /crew/transfers`).
#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartRequest {
    pub request_id: String,
    pub connection_id: String,
    pub channel_id: String,
    pub direction: Direction,
    pub file_capability: String,
    pub blob_id: Option<String>,
}
/// A transfer as this computer records it, and as every transfer route answers it. The
/// fields after `error` are the daemon's own bookkeeping for resuming and cleaning up; a
/// client reads only `destination_identity` of them.
#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
pub struct Receipt {
    pub id: String,
    pub request_id: String,
    pub connection_id: String,
    pub channel_id: String,
    pub direction: Direction,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub offset: u64,
    /// The workspace's attachment, once an upload has one or for a download; `null` before.
    #[schema(required = true)]
    pub blob_id: Option<String>,
    pub state: String,
    /// Why the transfer stopped, for a person; `null` otherwise.
    #[schema(required = true)]
    pub error: Option<String>,
    /// Why a `needs_file_selection` (paused) transfer stopped, when the daemon has a code for it:
    /// `server_storage` when the workspace server could not save it (its disk is full, or its
    /// storage failed). Resume it once the host has freed space: it continues from `offset`
    /// (T3-BE-14). `null` otherwise; `error` says why in words either way.
    #[serde(default)]
    #[schema(required = true)]
    pub pause_reason: Option<String>,
    binding: String,
    /// A file selection for this upload required Private (T3-BE-5). Its attachment is begun as
    /// Private, which the daemon holds against the workspace's mode as it is when the attachment
    /// is begun, and it never adds a part to an attachment the workspace does not restrict. Once
    /// set, a later selection never clears it. Always `false` for a download.
    #[serde(default)]
    requires_private: bool,
    #[serde(default)]
    intent: String,
    #[serde(default)]
    local_selection: String,
    #[serde(default)]
    destination_identity: Option<String>,
    #[serde(default)]
    destination_selection: Option<String>,
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    initial_target: Option<local_files::TargetApproval>,
}
struct Capability {
    approval_pending: bool,
    /// The selection is an upload's and required Private ([`Receipt::requires_private`]).
    requires_private: bool,
    purpose: FilePurpose,
    selection: Selection,
    connection_id: String,
    channel_id: String,
    blob_id: Option<String>,
    transfer_id: Option<String>,
    expires: Instant,
    binding: String,
    request_id: Option<String>,
    replay_receipt_id: Option<String>,
}
/// A file selection the person made, as `POST /crew/files` and its confirm route answer it:
/// the capability a transfer is started with, and what was chosen.
#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct FileCapability {
    /// Pass it as `file_capability`. It expires five minutes after the selection.
    pub capability_id: String,
    /// The file's name.
    pub name: String,
    /// The source's size in bytes; `null` for a download's destination.
    pub size: Option<u64>,
    /// A download's destination already exists and will be replaced.
    pub target_exists: bool,
    /// A download's destination still waits for the person's confirmation.
    pub approval_pending: bool,
}
/// Whether `request` is an upload's selection that required Private, which its transfer then
/// holds ([`Receipt::requires_private`], T3-BE-5).
fn selection_requires_private(request: &FileRequest) -> bool {
    request.purpose == FilePurpose::Transfer
        && request.direction == Direction::Upload
        && request.expected_mode == Some(biorouter::crew::ClusterMode::Private)
}
fn capability_result(id: &str, cap: &Capability) -> FileCapability {
    let exists = matches!(
        &cap.selection,
        Selection::Destination {
            target: local_files::TargetApproval::Existing(_),
            ..
        }
    );
    FileCapability {
        capability_id: id.to_owned(),
        name: cap.selection.name().to_owned(),
        size: cap.selection.size(),
        target_exists: exists,
        approval_pending: cap.approval_pending,
    }
}
#[derive(Default)]
struct State {
    receipts: BTreeMap<String, Receipt>,
    capabilities: BTreeMap<String, Capability>,
    active: BTreeMap<String, CancellationToken>,
    poisoned: bool,
}
pub struct TransferService {
    directory: local_files::ProtectedDirectory,
    _lock: std::fs::File,
    state: Mutex<State>,
    /// Two transfers move at a time; every other one started meanwhile waits for one of these
    /// ([`TransferService::launch`]). A preview takes one too, and is refused when none is free.
    slots: Arc<Semaphore>,
    selection_slots: Semaphore,
}

pub async fn service() -> Result<Arc<TransferService>> {
    let path = biorouter::config::paths::Paths::state_dir().join("crew/transfers");
    let mut services = SERVICES.lock().await;
    if let Some(service) = services.get(&path) {
        return Ok(service.clone());
    }
    let service = Arc::new(TransferService::open(&path)?);
    services.insert(path, service.clone());
    Ok(service)
}

impl TransferService {
    fn open(path: &Path) -> Result<Self> {
        let directory =
            local_files::ProtectedDirectory::new(local_files::open_directory(path, true)?)?;
        local_files::protected_directory(&directory)?;
        #[cfg(unix)]
        {
            use cap_std::fs::MetadataExt;
            let metadata = directory.dir_metadata()?;
            ensure!(
                metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0,
                "Crew transfer store must be private to this OS account"
            );
        }
        #[cfg(windows)]
        local_files::windows::private_directory(&directory)?;
        let lock = directory
            .open_with(
                "writer.lock",
                local_files::nofollow_options()
                    .read(true)
                    .write(true)
                    .create(true),
            )?
            .into_std();
        #[cfg(windows)]
        local_files::windows::validate_partial(&lock)?;
        lock.try_lock_exclusive()
            .context("Another daemon owns the transfer receipts")?;
        let mut receipts: BTreeMap<String, Receipt> = match directory
            .open_with("receipts.json", local_files::nofollow_options().read(true))
        {
            Ok(file) => {
                let file = file.into_std();
                #[cfg(windows)]
                local_files::windows::validate_partial(&file)?;
                serde_json::from_reader(file.take(1024 * 1024))?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            receipts.len() <= MAX_RECEIPTS,
            "Crew transfer receipt quota exceeded"
        );
        for (key, receipt) in &mut receipts {
            ensure!(
                key == &receipt.id
                    && key.len() == 32
                    && hex::decode(key).is_ok()
                    && receipt.size <= MAX_SIZE
                    && receipt.offset <= receipt.size,
                "Invalid transfer receipt"
            );
            if matches!(
                receipt.state.as_str(),
                "publishing" | "publication_unconfirmed"
            ) {
                receipt.state = "publication_unconfirmed".into();
            } else if !matches!(receipt.state.as_str(), "completed" | "failed") {
                // A transfer the workspace refused stays refused, with its reason (F-1).
                receipt.state = "needs_file_selection".into();
            }
        }
        Ok(Self {
            directory,
            _lock: lock,
            state: Mutex::new(State {
                receipts,
                ..State::default()
            }),
            slots: Arc::new(Semaphore::new(2)),
            selection_slots: Semaphore::new(4),
        })
    }
    fn persist(&self, state: &mut State) -> Result<()> {
        ensure!(
            !state.poisoned,
            "Transfer receipt storage failed; restart the daemon before retrying"
        );
        let temporary = format!(".receipts-{}.tmp", id());
        let bytes = serde_json::to_vec(&state.receipts)?;
        state.poisoned = true;
        self.directory.revalidate()?;
        let mut file = self
            .directory
            .open_with(
                &temporary,
                local_files::nofollow_options().write(true).create_new(true),
            )?
            .into_std();
        #[cfg(windows)]
        local_files::windows::validate_partial(&file)?;
        file.write_all(&bytes)?;
        self.directory
            .publish_file(&file, &temporary, "receipts.json", true)?;
        state.poisoned = false;
        Ok(())
    }
    pub async fn register(&self, request: FileRequest) -> Result<FileCapability> {
        let _selection = self
            .selection_slots
            .try_acquire()
            .context("Too many file selections are pending")?;
        ensure!(
            request.connection_id.len() <= 128 && request.channel_id.len() <= 128,
            "Invalid transfer scope"
        );
        ensure!(
            request.purpose != FilePurpose::Cleanup
                || (request.direction == Direction::Download
                    && request
                        .transfer_id
                        .as_ref()
                        .is_some_and(|id| !id.is_empty())
                    && !request.overwrite),
            "Cleanup approval requires a download transfer_id and cannot authorize replacement"
        );
        ensure!(
            !request.approval_pending
                || (request.purpose == FilePurpose::Transfer
                    && request.direction == Direction::Download),
            "Pending approval is only supported for download transfers"
        );
        let binding = self.selection_binding(&request).await?;
        let replay_receipt_id = self.registration_replay(&request, &binding).await?;
        let replay_download =
            replay_receipt_id.is_some() && request.direction == Direction::Download;
        let selection = tokio::task::spawn_blocking(move || {
            let selected = if request.purpose == FilePurpose::Cleanup {
                local_files::select_cleanup(&request.path)?
            } else if replay_download {
                local_files::select_download_replay(&request.path, request.overwrite)?
            } else {
                local_files::select(&request.path, request.direction, request.overwrite)?
            };
            Ok::<_, anyhow::Error>((request, selected))
        })
        .await??;
        let (request, mut selection) = selection;
        let mut state = self.state.lock().await;
        state
            .capabilities
            .retain(|_, capability| capability.expires > Instant::now());
        ensure!(
            state.capabilities.len() < 32,
            "Too many pending file selections"
        );
        Self::bind_replay_selection(&state, replay_receipt_id.as_deref(), &mut selection)?;
        let capability_id = id();
        state.capabilities.insert(
            capability_id.clone(),
            Capability {
                approval_pending: request.approval_pending,
                requires_private: selection_requires_private(&request),
                purpose: request.purpose,
                selection,
                connection_id: request.connection_id,
                channel_id: request.channel_id,
                blob_id: request.blob_id,
                transfer_id: request.transfer_id,
                expires: Instant::now() + Duration::from_secs(300),
                binding,
                request_id: request.request_id,
                replay_receipt_id,
            },
        );
        Ok(capability_result(
            &capability_id,
            &state.capabilities[&capability_id],
        ))
    }
    fn bind_replay_selection(
        state: &State,
        replay: Option<&str>,
        selection: &mut Selection,
    ) -> Result<()> {
        let Some(receipt) = replay.and_then(|id| state.receipts.get(id)) else {
            return Ok(());
        };
        if matches!(selection, Selection::Destination { .. }) {
            ensure!(
                receipt.destination_selection.is_some()
                    && receipt.destination_selection
                        == local_files::destination_selection_identity(selection)?,
                "Replay destination differs from the original selection"
            );
            let original = receipt
                .initial_target
                .clone()
                .context("Original destination approval unavailable; inspect the saved receipt")?;
            if let Selection::Destination { target, .. } = selection {
                *target = original;
            }
        }
        Ok(())
    }
    pub async fn confirm(&self, capability_id: &str) -> Result<FileCapability> {
        let connection_id = {
            let state = self.state.lock().await;
            state
                .capabilities
                .get(capability_id)
                .context("File approval expired")?
                .connection_id
                .clone()
        };
        let binding = connection_binding(&connection_id).await?;
        let mut state = self.state.lock().await;
        let cap = state
            .capabilities
            .get_mut(capability_id)
            .context("File approval expired")?;
        ensure!(
            cap.approval_pending && cap.expires > Instant::now() && cap.binding == binding,
            "File approval expired or connection policy changed; select the file again"
        );
        let Selection::Destination {
            directory,
            name,
            target,
            ..
        } = &cap.selection
        else {
            anyhow::bail!("Only download selections can be confirmed");
        };
        directory.revalidate()?;
        if cap.replay_receipt_id.is_none() {
            target.verify(directory, name)?;
        }
        cap.approval_pending = false;
        Ok(capability_result(capability_id, cap))
    }
    pub async fn discard(&self, capability_id: &str) -> Result<Value> {
        self.state.lock().await.capabilities.remove(capability_id);
        Ok(json!({"discarded":true}))
    }
    async fn registration_replay(
        &self,
        request: &FileRequest,
        binding: &str,
    ) -> Result<Option<String>> {
        let Some(request_id) = &request.request_id else {
            return Ok(None);
        };
        ensure!(
            !request_id.is_empty()
                && request_id.len() <= 128
                && request.purpose == FilePurpose::Transfer
                && request.transfer_id.is_none(),
            "A replay request_id must identify a transfer start, not resume or cleanup"
        );
        let state = self.state.lock().await;
        let Some(receipt) = state
            .receipts
            .values()
            .find(|receipt| receipt.request_id == *request_id)
        else {
            return Ok(None);
        };
        ensure!(
            receipt.connection_id == request.connection_id
                && receipt.channel_id == request.channel_id
                && receipt.direction == request.direction
                && (request.direction == Direction::Upload || receipt.blob_id == request.blob_id)
                && receipt.binding == binding,
            "Idempotency key belongs to a different transfer or connection policy"
        );
        Ok(Some(receipt.id.clone()))
    }
    async fn selection_binding(&self, request: &FileRequest) -> Result<String> {
        if request.purpose == FilePurpose::Transfer {
            return connection_binding_with_expected(&request.connection_id, request.expected_mode)
                .await;
        }
        let state = self.state.lock().await;
        let receipt = request
            .transfer_id
            .as_ref()
            .and_then(|id| state.receipts.get(id))
            .context("Unknown cleanup transfer")?;
        ensure!(
            receipt.direction == Direction::Download
                && receipt.connection_id == request.connection_id
                && receipt.channel_id == request.channel_id
                && receipt.blob_id == request.blob_id,
            "Cleanup approval does not match the saved transfer"
        );
        Ok(receipt.binding.clone())
    }
    pub async fn list(&self) -> Vec<Receipt> {
        self.state.lock().await.receipts.values().cloned().collect()
    }
    pub async fn get(&self, id: &str) -> Result<Receipt> {
        self.state
            .lock()
            .await
            .receipts
            .get(id)
            .cloned()
            .context("Unknown transfer")
    }
    fn take_file(
        state: &mut State,
        capability: &str,
        receipt: &Receipt,
        resuming: bool,
        purpose: FilePurpose,
    ) -> Result<Capability> {
        let cap = state
            .capabilities
            .remove(capability)
            .context("Select the local file again")?;
        ensure!(
            !cap.approval_pending
                && cap.purpose == purpose
                && cap.binding == receipt.binding
                && cap.expires > Instant::now()
                && cap.connection_id == receipt.connection_id
                && cap.channel_id == receipt.channel_id
                && cap.selection.direction() == receipt.direction
                && cap
                    .request_id
                    .as_deref()
                    .is_none_or(|id| id == receipt.request_id)
                && cap
                    .replay_receipt_id
                    .as_deref()
                    .is_none_or(|id| !resuming && id == receipt.id)
                && (receipt.direction == Direction::Upload || cap.blob_id == receipt.blob_id)
                && if resuming {
                    cap.transfer_id.as_deref() == Some(receipt.id.as_str())
                } else {
                    cap.transfer_id.is_none()
                },
            "Local file approval does not match this transfer"
        );
        Ok(cap)
    }
    pub async fn start(self: &Arc<Self>, request: StartRequest) -> Result<Receipt> {
        ensure!(
            !request.request_id.is_empty() && request.request_id.len() <= 128,
            "A bounded request_id is required"
        );
        let binding = connection_binding(&request.connection_id).await?;
        let mut state = self.state.lock().await;
        self.start_bound(&mut state, request, binding)
    }
    /// [`Self::start`] once the connection's current `binding` is known.
    fn start_bound(
        self: &Arc<Self>,
        state: &mut State,
        request: StartRequest,
        binding: String,
    ) -> Result<Receipt> {
        ensure!(!state.poisoned, "Transfer store needs recovery");
        let previous = state
            .receipts
            .values()
            .find(|r| r.request_id == request.request_id)
            .cloned();
        let mut receipt = Receipt {
            id: previous
                .as_ref()
                .map(|receipt| receipt.id.clone())
                .unwrap_or_else(id),
            request_id: request.request_id,
            connection_id: request.connection_id,
            channel_id: request.channel_id,
            direction: request.direction,
            name: String::new(),
            size: 0,
            sha256: String::new(),
            offset: 0,
            blob_id: request.blob_id,
            state: "starting".into(),
            error: None,
            pause_reason: None,
            binding,
            requires_private: false,
            intent: String::new(),
            local_selection: String::new(),
            destination_identity: None,
            destination_selection: None,
            initial_target: None,
        };
        let capability = Self::take_file(
            state,
            &request.file_capability,
            &receipt,
            false,
            FilePurpose::Transfer,
        )?;
        receipt.requires_private = capability.requires_private;
        let selection = capability.selection;
        receipt.local_selection = local_files::selection_identity(&selection)?;
        receipt.destination_selection = local_files::destination_selection_identity(&selection)?;
        if let Selection::Destination { target, .. } = &selection {
            receipt.initial_target = Some(target.clone());
        }
        receipt.intent = transfer_intent(&receipt)?;
        if let Some(previous) = previous {
            ensure!(
                !previous.local_selection.is_empty()
                    && previous.local_selection == receipt.local_selection
                    && previous.intent == receipt.intent,
                "Idempotency key belongs to a different file selection or transfer; inspect the existing receipt before starting a new request"
            );
            return Ok(previous);
        }
        ensure!(
            state.receipts.len() < MAX_RECEIPTS,
            "32 transfers retained; forget a receipt before starting another"
        );
        receipt.name = selection.name().into();
        receipt.size = selection.size().unwrap_or(0);
        state.receipts.insert(receipt.id.clone(), receipt.clone());
        self.launch(state, receipt, selection)
    }
    pub async fn resume(self: &Arc<Self>, id: &str, capability: &str) -> Result<Receipt> {
        let mut state = self.state.lock().await;
        ensure!(
            !state.poisoned && !state.active.contains_key(id),
            "Transfer is active or storage needs recovery"
        );
        let receipt = state
            .receipts
            .get(id)
            .cloned()
            .context("Unknown transfer")?;
        ensure!(!matches!(receipt.state.as_str(), "completed" | "publishing" | "publication_unconfirmed"),
            "Transfer is completed or publication outcome needs inspection; do not replay publication");
        let mut receipt = receipt;
        let capability = Self::take_file(
            &mut state,
            capability,
            &receipt,
            true,
            FilePurpose::Transfer,
        )?;
        receipt.requires_private |= capability.requires_private;
        self.launch(&mut state, receipt, capability.selection)
    }
    pub async fn pause(&self, id: &str) -> Result<Receipt> {
        let mut state = self.state.lock().await;
        let Some(cancel) = state.active.get(id) else {
            return state.receipts.get(id).cloned().context("Unknown transfer");
        };
        cancel.cancel();
        let receipt = state.receipts.get_mut(id).context("Unknown transfer")?;
        if receipt.state != "completed" {
            receipt.state = "pause_requested".into();
        }
        let result = receipt.clone();
        self.persist(&mut state)?;
        Ok(result)
    }
    pub async fn forget(&self, id: &str, capability: Option<&str>) -> Result<()> {
        let mut state = self.state.lock().await;
        ensure!(!state.poisoned, "Transfer store needs recovery");
        ensure!(
            !state.active.contains_key(id),
            "Pause and wait for the transfer before forgetting its receipt"
        );
        let receipt = state
            .receipts
            .get(id)
            .cloned()
            .context("Unknown transfer")?;
        if receipt.direction == Direction::Download
            && receipt.state != "completed"
            && receipt.destination_identity.is_some()
        {
            let capability = capability.context("Reselect the original destination to remove its partial before forgetting this receipt")?;
            let Selection::Destination {
                directory, name, ..
            } = Self::take_file(&mut state, capability, &receipt, true, FilePurpose::Cleanup)?
                .selection
            else {
                anyhow::bail!("A matching destination selection is required");
            };
            ensure!(
                Some(local_files::destination_identity(&directory, &name)?)
                    == receipt.destination_identity,
                "Reselect the original download destination"
            );
            directory.revalidate()?;
            let part = local_files::part_name(id);
            match directory.open_with(&part, local_files::nofollow_options().read(true)) {
                Ok(file) => {
                    validate_cleanup_partial(&file.into_std(), receipt.size)?;
                    directory.remove_file(part)?;
                    local_files::namespace_checkpoint(&directory)?.accept_receipt_reload_recovery();
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        state.receipts.remove(id);
        self.persist(&mut state)
    }
    async fn save(&self, receipt: &Receipt, cancel: &CancellationToken) -> Result<()> {
        let mut state = self.state.lock().await;
        ensure!(!cancel.is_cancelled(), "Transfer paused");
        if receipt.direction == Direction::Download && receipt.state != "completed" {
            let reserved: u64 = state
                .receipts
                .values()
                .filter(|other| {
                    other.id != receipt.id
                        && other.direction == Direction::Download
                        && other.state != "completed"
                })
                .map(|other| other.size)
                .sum();
            ensure!(reserved + receipt.size <= 4 * MAX_SIZE,
                "Pending downloads reserve 4 GiB; finish or remove an existing partial transfer first");
        }
        state.receipts.insert(receipt.id.clone(), receipt.clone());
        self.persist(&mut state)
    }
    /// Record `receipt` as active and hand it to a worker, which waits for one of the service's
    /// two slots before it moves anything. A transfer started while two others run waits as
    /// `starting` instead of being refused, so the files of one message, or transfers started
    /// together from Crew or the command line, take their turns in the order they were started
    /// (the semaphore is fair). A pause while it waits stops it there, holding no slot. The slot
    /// is given back the moment the transfer's work ends, however it ended.
    fn launch(
        self: &Arc<Self>,
        state: &mut State,
        mut receipt: Receipt,
        selection: Selection,
    ) -> Result<Receipt> {
        ensure!(!state.poisoned, "Transfer store needs recovery");
        ensure!(
            !state.active.contains_key(&receipt.id),
            "Transfer already active"
        );
        let cancel = CancellationToken::new();
        receipt.state = "starting".into();
        receipt.error = None;
        receipt.pause_reason = None;
        state.active.insert(receipt.id.clone(), cancel.clone());
        state.receipts.insert(receipt.id.clone(), receipt.clone());
        if let Err(error) = self.persist(state) {
            state.active.remove(&receipt.id);
            return Err(error);
        }
        let accepted = receipt.clone();
        let service = self.clone();
        tokio::spawn(async move {
            let mut receipt = receipt;
            let outcome = match service.slot(&cancel).await {
                Ok(permit) => {
                    let outcome = service.run(&mut receipt, selection, &cancel).await;
                    drop(permit);
                    outcome
                }
                Err(error) => Err(error),
            };
            let mut state = service.state.lock().await;
            state.active.remove(&receipt.id);
            if let Err(error) = outcome {
                tracing::error!("Crew transfer {} failed: {error}", receipt.id);
                let (stopped, message) = stopped_transfer(&receipt, &error);
                receipt.state = stopped.into();
                receipt.error = Some(message);
                receipt.pause_reason = pause_reason(stopped, &error).map(str::to_owned);
                state.receipts.insert(receipt.id.clone(), receipt);
                let _ = service.persist(&mut state);
            }
        });
        Ok(accepted)
    }
    /// One of the two transfer slots, once one is free, or "Transfer paused" when `cancel`
    /// fires first: a transfer paused while it waited took no slot.
    async fn slot(&self, cancel: &CancellationToken) -> Result<OwnedSemaphorePermit> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(anyhow::anyhow!("Transfer paused")),
            permit = self.slots.clone().acquire_owned() => {
                permit.context("Crew transfer slots are closed")
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "transfers_tests.rs"]
mod transfers_tests;

/// [`Receipt::pause_reason`] for a server that could not save a transfer.
const SERVER_STORAGE: &str = "server_storage";

/// Whether the workspace refused `error`'s request because its server could not save it: its
/// disk or quota is full (`storage_full`), or its storage failed (`storage_failed`).
fn server_storage_refused(error: &anyhow::Error) -> bool {
    matches!(
        biorouter::crew::workspace_refusal_code(error).as_deref(),
        Some("storage_full" | "storage_failed")
    )
}

/// [`Receipt::pause_reason`] for a transfer that stopped `stopped` with `error`.
fn pause_reason(stopped: &str, error: &anyhow::Error) -> Option<&'static str> {
    (stopped == "needs_file_selection" && server_storage_refused(error)).then_some(SERVER_STORAGE)
}

/// How a transfer that stopped with `error` ends, and what it says. A download stopped while
/// publishing is `publication_unconfirmed`. One the workspace's server could not save
/// (`storage_full`, `storage_failed`) is `needs_file_selection`, paused with the workspace's
/// sentence and [`pause_reason`] `server_storage`: once the host frees space it resumes from its
/// offset, so it is not a failure (T3-BE-14). Any other the workspace itself refused (the
/// person was removed from the channel, say) is `failed`, with the workspace's reason as a
/// sentence (F-1): reselecting the file cannot fix that, so it is never offered as the way on.
/// So is one this device refused because it required Private and the workspace's attachment
/// would not be (`crew_mode_mismatch`, T3-BE-5), with that refusal's sentence: the requirement
/// stays with the transfer, so a reselection would meet the same refusal. Anything else (a
/// pause, a dropped connection, a locked vault) is `needs_file_selection`, which a reselection
/// resumes.
fn stopped_transfer(receipt: &Receipt, error: &anyhow::Error) -> (&'static str, String) {
    if receipt.direction == Direction::Download
        && matches!(receipt.state.as_str(), "publishing" | "completed")
    {
        return (
            "publication_unconfirmed",
            transfer_recovery_message(error, true).into(),
        );
    }
    if let Some(sentence) = biorouter::crew::refusal_sentence(error) {
        if server_storage_refused(error) {
            return ("needs_file_selection", sentence);
        }
        return ("failed", sentence);
    }
    if let Some(refusal) = biorouter::crew::CrewRefusal::find(error)
        .filter(|refusal| refusal.code() == biorouter::crew::refusal::MODE_MISMATCH)
    {
        return ("failed", refusal.message().to_owned());
    }
    (
        "needs_file_selection",
        transfer_recovery_message(error, false).into(),
    )
}

fn transfer_recovery_message(error: &anyhow::Error, publication_unconfirmed: bool) -> &'static str {
    if publication_unconfirmed {
        return "Publication could not be confirmed. Inspect the destination file before retrying this transfer.";
    }
    for cause in error.chain() {
        match cause.to_string().as_str() {
            "Crew credential vault is locked; explicitly unlock it for this daemon session" => {
                return "Unlock the Crew credential vault for this daemon session, then reselect the original local file or destination and resume.";
            }
            biorouter::crew::refusal::NOT_CONNECTED_TEXT => {
                return "Authenticate and reconnect the saved connection in Crew, then reselect the original local file or destination and resume.";
            }
            "Connection identity or privacy policy changed; create a new approved transfer"
            | "Connection changed during transfer; inspect remote effects before retrying"
            | "Crew connection policy changed while this action was queued; review and retry"
            | "Crew connection policy changed during authentication; review and retry"
            | "Connection changed while authentication was pending; reconnect" => {
                return "The Crew connection or privacy policy changed. Review the connection and inspect any remote effects before starting a new approved transfer.";
            }
            "Transfer paused" => {
                return "Transfer paused. Reselect the original local file or destination to resume.";
            }
            _ => {}
        }
    }
    "Transfer stopped. Reselect the original local file or destination to resume. Inspect any unconfirmed publication before retrying."
}

async fn connection_binding(id: &str) -> Result<String> {
    connection_binding_with_expected(id, None).await
}
async fn connection_binding_with_expected(
    id: &str,
    expected_mode: Option<biorouter::crew::ClusterMode>,
) -> Result<String> {
    let manager = biorouter::crew::manager()?;
    let connection = manager.connection(id).await?;
    judged_binding(
        &connection,
        manager.signed_workspace_mode(id),
        expected_mode,
    )
}
/// The binding of a file selection on `connection` that required `expected`, once that holds
/// by the rule every other door judges by ([`biorouter::crew::require_expected_mode`]), against
/// the workspace's mode as its last signed `hello` said (`workspace`). A selection that required
/// Private on a personal Public connection in a workspace that is Private for everyone is
/// Private in force, so it goes ahead (T3-BE-5); it used to be refused by comparing with the
/// connection's own mode alone, while status and privacy show said Private. The desktop's
/// verified mode and a terminal's `--expected-mode` both reach here, so a refusal names both
/// modes and carries `crew_mode_mismatch` (W2-DMN-9).
fn judged_binding(
    connection: &biorouter::crew::Connection,
    workspace: Option<biorouter::crew::ClusterMode>,
    expected: Option<biorouter::crew::ClusterMode>,
) -> Result<String> {
    biorouter::crew::require_expected_mode(expected, connection.mode, workspace)?;
    binding_for_connection(connection)
}
/// What a start request asks for, so a replay of its `request_id` is the same transfer: the
/// scope, the connection's binding, the local selection and whether it required Private. A
/// receipt that did not require Private keeps the digest it always had.
fn transfer_intent(receipt: &Receipt) -> Result<String> {
    let mut intent = vec![
        json!("crew-transfer-intent-v2"),
        json!(receipt.connection_id),
        json!(receipt.channel_id),
        json!(receipt.direction),
        json!(receipt.blob_id),
        json!(receipt.binding),
        json!(receipt.local_selection),
    ];
    if receipt.requires_private {
        intent.push(json!("requires-private"));
    }
    Ok(digest(&serde_json::to_vec(&intent)?))
}
/// The privacy `blob.begin` asks for: Private when a selection for the transfer required it
/// (T3-BE-5), else the connection's own mode. The daemon holds a Private it is asked for against
/// the workspace's mode as its latest `hello` says: an expectation met only because the
/// workspace was Private for everyone is refused if the workspace has allowed Public since, and
/// otherwise told to the workspace as Private, so the attachment is restricted even if that
/// `hello` has gone stale.
fn begin_mode(
    receipt: &Receipt,
    connection: &biorouter::crew::Connection,
) -> biorouter::crew::ClusterMode {
    if receipt.requires_private {
        biorouter::crew::ClusterMode::Private
    } else {
        connection.mode
    }
}
fn binding_for_connection(connection: &biorouter::crew::Connection) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&json!([
        connection.workspace_id,
        connection.workspace_public_key,
        connection.device_id,
        connection.mode,
        connection.policy_epoch,
        connection.owner_uid,
    ]))?))
}
/// `params` for `method` on `receipt`'s transfer over `connection`: `blob.begin` carries the
/// privacy it asks for ([`begin_mode`]), and nothing else is changed.
fn transfer_params(
    receipt: &Receipt,
    connection: &biorouter::crew::Connection,
    method: &str,
    mut params: Value,
) -> Result<Value> {
    if method == "blob.begin" {
        ensure!(params.is_object(), "Blob parameters must be an object");
        params["personal_mode"] = json!(begin_mode(receipt, connection));
    }
    Ok(params)
}
async fn remote(receipt: &Receipt, method: &str, params: Value) -> Result<Value> {
    let connection = biorouter::crew::manager()?
        .connection(&receipt.connection_id)
        .await?;
    ensure!(
        binding_for_connection(&connection)? == receipt.binding,
        "Connection identity or privacy policy changed; create a new approved transfer"
    );
    let params = transfer_params(receipt, &connection, method, params)?;
    let result = biorouter::crew::manager()?
        .human_request(&receipt.connection_id, method, params, None)
        .await?;
    ensure!(
        connection_binding(&receipt.connection_id).await? == receipt.binding,
        "Connection changed during transfer; inspect remote effects before retrying"
    );
    Ok(result)
}
#[derive(Deserialize)]
struct Blob {
    id: String,
    channel_id: String,
    size: u64,
    sha256: String,
    offset: u64,
    complete: bool,
    #[serde(default)]
    media_type: String,
    /// The workspace restricts the attachment to Private readers. Absent reads as not.
    #[serde(default)]
    restricted: bool,
}
impl Blob {
    fn validate(&self, receipt: &Receipt) -> Result<()> {
        ensure!(
            self.size <= MAX_SIZE
                && self.offset <= self.size
                && self.channel_id == receipt.channel_id,
            "Remote attachment metadata differs from the approved transfer"
        );
        if let Some(id) = &receipt.blob_id {
            ensure!(&self.id == id, "Remote attachment identity changed");
        }
        if !receipt.sha256.is_empty() {
            ensure!(
                self.size == receipt.size && self.sha256 == receipt.sha256,
                "Remote attachment digest or size changed"
            );
        }
        ensure!(
            self.sha256.len() == 64 && hex::decode(&self.sha256)?.len() == 32,
            "Invalid remote digest"
        );
        Ok(())
    }
}

/// Refuse to add to `blob` an upload whose selection required Private while the workspace does
/// not restrict the attachment (T3-BE-5). One begun for this transfer is restricted, since it
/// was begun as Private; one a resume finds, begun earlier under no such requirement while the
/// workspace allowed Public, is not, and adding the rest of the file to it would share it
/// unrestricted. Refused before any part is sent.
fn refuse_unrestricted(receipt: &Receipt, blob: &Blob) -> Result<()> {
    if receipt.requires_private && !blob.restricted {
        return Err(biorouter::crew::CrewRefusal::mode_mismatch(
            biorouter::crew::ClusterMode::Public,
            biorouter::crew::ClusterMode::Private,
        )
        .into());
    }
    Ok(())
}

impl TransferService {
    async fn run(
        &self,
        receipt: &mut Receipt,
        selection: Selection,
        cancel: &CancellationToken,
    ) -> Result<()> {
        match selection {
            Selection::Source { file, stamp, .. } => {
                self.upload(receipt, file, stamp, cancel).await
            }
            Selection::Destination {
                directory,
                name,
                overwrite,
                target,
            } => {
                self.download(receipt, directory, name, overwrite, target, cancel)
                    .await
            }
        }
    }
    async fn upload(
        &self,
        receipt: &mut Receipt,
        mut file: std::fs::File,
        stamp: local_files::Stamp,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let size = stamp.size();
        let (source, sha256) = tokio::task::spawn_blocking(move || {
            stamp.unchanged(&file)?;
            let sha = local_files::hash(&mut file, size)?;
            stamp.unchanged(&file)?;
            Ok::<_, anyhow::Error>(((file, stamp), sha))
        })
        .await??;
        let (mut file, stamp) = source;
        file.seek(SeekFrom::Start(0))?;
        let mut head = Vec::with_capacity(MEDIA_SNIFF_BYTES as usize);
        (&mut file).take(MEDIA_SNIFF_BYTES).read_to_end(&mut head)?;
        let media_type = upload_media_type(&head, &receipt.name, size <= head.len() as u64);
        ensure!(
            receipt.sha256.is_empty() || (receipt.sha256 == sha256 && receipt.size == size),
            "Reselected file differs from the original transfer"
        );
        receipt.size = size;
        receipt.sha256 = sha256;
        receipt.state = "uploading".into();
        receipt.error = None;
        self.save(receipt, cancel).await?;
        let mut blob: Blob = serde_json::from_value(if let Some(blob_id) = &receipt.blob_id {
            remote(receipt, "blob.status", json!({"blob_id":blob_id})).await?
        } else {
            remote(
                receipt,
                "blob.begin",
                json!({"channel_id":receipt.channel_id,"name":receipt.name,
                "media_type":media_type,"size":size,"sha256":receipt.sha256,
                "idempotency_key":format!("{}-begin",receipt.id)}),
            )
            .await?
        })?;
        blob.validate(receipt)?;
        refuse_unrestricted(receipt, &blob)?;
        receipt.blob_id = Some(blob.id.clone());
        receipt.offset = blob.offset;
        self.save(receipt, cancel).await?;
        let mut buffer = vec![0; CHUNK];
        while blob.offset < size {
            ensure!(!cancel.is_cancelled(), "Transfer paused");
            stamp.unchanged(&file)?;
            file.seek(SeekFrom::Start(blob.offset))?;
            let count = (size - blob.offset).min(CHUNK as u64) as usize;
            file.read_exact(&mut buffer[..count])?;
            let old_offset = blob.offset;
            blob = serde_json::from_value(remote(receipt, "blob.chunk", json!({
                "blob_id":blob.id,"offset":old_offset,"data_hex":hex::encode(&buffer[..count]),
                "idempotency_key":format!("{}-{}-{}",receipt.id,old_offset,digest(&buffer[..count]))
            })).await?)?;
            blob.validate(receipt)?;
            ensure!(
                blob.offset == old_offset + count as u64,
                "Remote upload offset did not match the submitted chunk"
            );
            receipt.offset = blob.offset;
            self.save(receipt, cancel).await?;
        }
        stamp.unchanged(&file)?;
        ensure!(!cancel.is_cancelled(), "Transfer paused");
        if !blob.complete {
            blob = serde_json::from_value(
                remote(
                    receipt,
                    "blob.finish",
                    json!({
                        "blob_id":blob.id,"idempotency_key":format!("{}-finish",receipt.id)
                    }),
                )
                .await?,
            )?;
        }
        blob.validate(receipt)?;
        ensure!(
            blob.complete && blob.offset == size,
            "Remote attachment commit is not confirmed"
        );
        receipt.state = "completed".into();
        self.save(receipt, cancel).await
    }
    async fn download(
        &self,
        receipt: &mut Receipt,
        directory: local_files::ProtectedDirectory,
        name: String,
        overwrite: bool,
        target: local_files::TargetApproval,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let blob_id = receipt
            .blob_id
            .clone()
            .context("Download requires a blob_id")?;
        let blob: Blob = serde_json::from_value(
            remote(receipt, "blob.status", json!({"blob_id":blob_id})).await?,
        )?;
        blob.validate(receipt)?;
        ensure!(blob.complete, "Attachment has not been committed");
        receipt.size = blob.size;
        receipt.sha256 = blob.sha256;
        receipt.state = "downloading".into();
        receipt.error = None;
        let destination_identity = local_files::destination_identity(&directory, &name)?;
        ensure!(
            receipt
                .destination_identity
                .as_ref()
                .is_none_or(|original| original == &destination_identity),
            "Reselect the original download destination; its directory or filename differs"
        );
        receipt.destination_identity = Some(destination_identity);
        self.save(receipt, cancel).await?;
        directory.revalidate()?;
        let part = local_files::part_name(&receipt.id);
        let mut options = local_files::nofollow_options();
        options.read(true).write(true);
        let mut file = match directory.open_with(&part, options.clone().create_new(true)) {
            Ok(file) => {
                local_files::namespace_checkpoint(&directory)?.accept_receipt_reload_recovery();
                file.into_std()
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                directory.open_with(&part, &options)?.into_std()
            }
            Err(error) => return Err(error.into()),
        };
        validate_partial(&file, receipt.size)?;
        receipt.offset = receipt.offset.min(file.metadata()?.len());
        file.set_len(receipt.offset)?;
        file.sync_all()?;
        self.save(receipt, cancel).await?;
        while receipt.offset < receipt.size {
            ensure!(!cancel.is_cancelled(), "Transfer paused");
            let response = remote(
                receipt,
                "blob.read",
                json!({"blob_id":blob_id,"offset":receipt.offset}),
            )
            .await?;
            let metadata: Blob = serde_json::from_value(response["blob"].clone())?;
            metadata.validate(receipt)?;
            let encoded = response["data_hex"]
                .as_str()
                .context("Missing attachment bytes")?;
            ensure!(
                encoded.len() <= 512 * 1024,
                "Remote attachment chunk exceeds limit"
            );
            let bytes = hex::decode(encoded)?;
            let next = response["next_offset"]
                .as_u64()
                .context("Missing attachment offset")?;
            ensure!(
                !bytes.is_empty()
                    && next == receipt.offset + bytes.len() as u64
                    && next <= receipt.size,
                "Invalid attachment download offset"
            );
            ensure!(!cancel.is_cancelled(), "Transfer paused");
            directory.revalidate()?;
            validate_partial(&file, receipt.size)?;
            file.seek(SeekFrom::Start(receipt.offset))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            receipt.offset = next;
            self.save(receipt, cancel).await?;
        }
        self.finish_download(receipt, file, directory, name, (overwrite, target), cancel)
            .await
    }
    async fn finish_download(
        &self,
        receipt: &mut Receipt,
        mut file: std::fs::File,
        directory: local_files::ProtectedDirectory,
        name: String,
        approval: (bool, local_files::TargetApproval),
        cancel: &CancellationToken,
    ) -> Result<()> {
        let (overwrite, target) = approval;
        let size = receipt.size;
        let blob_id = receipt
            .blob_id
            .clone()
            .context("Download attachment identity missing")?;
        let part = local_files::part_name(&receipt.id);
        let (file, sha) = tokio::task::spawn_blocking(move || {
            let sha = local_files::hash(&mut file, size)?;
            Ok::<_, anyhow::Error>((file, sha))
        })
        .await??;
        if sha != receipt.sha256 {
            validate_partial(&file, receipt.size)?;
            file.set_len(0)?;
            file.sync_all()?;
            receipt.offset = 0;
            self.save(receipt, cancel).await?;
            anyhow::bail!(
                "Attachment SHA-256 mismatch; partial reset to zero, reselect destination to retry"
            );
        }
        let latest: Blob = serde_json::from_value(
            remote(receipt, "blob.status", json!({"blob_id":blob_id})).await?,
        )?;
        latest.validate(receipt)?;
        ensure!(
            latest.complete,
            "Attachment authorization changed before publication"
        );
        file.sync_all()?;
        validate_partial(&file, receipt.size)?;
        let mut state = self.state.lock().await;
        ensure!(!cancel.is_cancelled(), "Transfer paused");
        target.verify(&directory, &name)?;
        #[cfg(unix)]
        local_files::verify_named_file(&directory, &part, &file)?;
        receipt.state = "publishing".into();
        state.receipts.insert(receipt.id.clone(), receipt.clone());
        self.persist(&mut state)?;
        directory.publish_selected(
            &file,
            part.to_str().context("Invalid partial filename")?,
            &name,
            overwrite,
            &target,
        )?;
        receipt.state = "completed".into();
        state.receipts.insert(receipt.id.clone(), receipt.clone());
        self.persist(&mut state)
    }
}
fn validate_partial(file: &std::fs::File, size: u64) -> Result<()> {
    validate_cleanup_partial(file, size)?;
    #[cfg(windows)]
    local_files::windows::validate_partial(file)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            file.metadata()?.nlink() == 1,
            "Partial file link count changed"
        );
    }
    Ok(())
}

fn validate_cleanup_partial(file: &std::fs::File, size: u64) -> Result<()> {
    local_files::validate_file_acl(file)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= size,
        "Invalid local transfer partial file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            metadata.uid() == unsafe { libc::geteuid() }
                && metadata.mode() & 0o077 == 0
                && metadata.nlink() >= 1,
            "Partial file ownership, permissions, or link count changed"
        );
    }
    Ok(())
}

/// An image attachment to preview (`POST /crew/transfers/preview`).
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    pub connection_id: String,
    pub channel_id: String,
    pub blob_id: String,
}
/// How much of an upload [`upload_media_type`] reads.
const MEDIA_SNIFF_BYTES: u64 = 8 * 1024;

/// The media type an upload is recorded with (Q3-17). An image is named by its bytes, as
/// before. A file that is not one, whose first [`MEDIA_SNIFF_BYTES`] are UTF-8 with no NUL, is
/// named by its extension when that extension is one of a few text formats, so a shared CSV is
/// `text/csv` rather than `application/octet-stream`. Everything else stays
/// `application/octet-stream`. Inline previews are unaffected: they accept images only.
///
/// `whole` says `head` is the entire file. When it is not, a multi-byte character cut off by the
/// end of `head` is not a reason to call the file binary.
fn upload_media_type(head: &[u8], name: &str, whole: bool) -> &'static str {
    const BINARY: &str = "application/octet-stream";
    if let Some(image) = image_type(head) {
        return image;
    }
    if head.contains(&0) {
        return BINARY;
    }
    match std::str::from_utf8(head) {
        Ok(_) => {}
        Err(error) if !whole && error.error_len().is_none() => {}
        Err(_) => return BINARY,
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("csv") => "text/csv",
        Some("tsv") => "text/tab-separated-values",
        Some("txt") => "text/plain",
        Some("json") => "application/json",
        Some("md") => "text/markdown",
        _ => BINARY,
    }
}
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}
impl TransferService {
    pub async fn preview(
        self: &Arc<Self>,
        request: PreviewRequest,
    ) -> Result<(&'static str, Vec<u8>)> {
        let _permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .context("Two file operations are active; retry preview shortly")?;
        let mut receipt = Receipt {
            id: id(),
            request_id: String::new(),
            direction: Direction::Download,
            binding: connection_binding(&request.connection_id).await?,
            connection_id: request.connection_id,
            channel_id: request.channel_id,
            blob_id: Some(request.blob_id.clone()),
            name: String::new(),
            size: 0,
            sha256: String::new(),
            offset: 0,
            state: "preview".into(),
            error: None,
            pause_reason: None,
            requires_private: false,
            intent: String::new(),
            local_selection: String::new(),
            destination_identity: None,
            destination_selection: None,
            initial_target: None,
        };
        let blob: Blob = serde_json::from_value(
            remote(&receipt, "blob.status", json!({"blob_id":request.blob_id})).await?,
        )?;
        blob.validate(&receipt)?;
        ensure!(
            blob.complete && blob.size <= 8 * 1024 * 1024,
            "Inline previews require a completed image of at most 8 MiB; save larger files instead"
        );
        ensure!(
            matches!(
                blob.media_type.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            ),
            "Only PNG, JPEG, GIF and WebP attachments can be previewed inline"
        );
        receipt.size = blob.size;
        receipt.sha256 = blob.sha256;
        let mut bytes = Vec::with_capacity(receipt.size as usize);
        while receipt.offset < receipt.size {
            let response = remote(
                &receipt,
                "blob.read",
                json!({"blob_id":request.blob_id,"offset":receipt.offset}),
            )
            .await?;
            let metadata: Blob = serde_json::from_value(response["blob"].clone())?;
            metadata.validate(&receipt)?;
            let encoded = response["data_hex"]
                .as_str()
                .context("Missing image data")?;
            ensure!(encoded.len() <= 512 * 1024, "Image chunk exceeds limit");
            let chunk = hex::decode(encoded)?;
            let next = receipt.offset + chunk.len() as u64;
            ensure!(
                !chunk.is_empty()
                    && next <= receipt.size
                    && response["next_offset"].as_u64() == Some(next),
                "Invalid image chunk offset"
            );
            bytes.extend_from_slice(&chunk);
            receipt.offset = next;
        }
        ensure!(
            digest(&bytes) == receipt.sha256,
            "Image digest verification failed"
        );
        let media_type =
            image_type(&bytes).context("Attachment bytes are not an allowed image type")?;
        ensure!(
            media_type == blob.media_type,
            "Image type does not match attachment metadata"
        );
        let latest: Blob = serde_json::from_value(
            remote(&receipt, "blob.status", json!({"blob_id":request.blob_id})).await?,
        )?;
        latest.validate(&receipt)?;
        ensure!(
            latest.complete && latest.media_type == media_type,
            "Image metadata changed before preview"
        );
        Ok((media_type, bytes))
    }
}

/// Q3-17: what an upload is recorded as.
#[cfg(test)]
mod media_type_tests {
    use super::upload_media_type;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    #[test]
    fn utf8_text_is_named_by_its_extension() {
        let csv = b"sample,od600\ngina-1,0.42\n";
        assert_eq!(upload_media_type(csv, "gina-assay.csv", true), "text/csv");
        assert_eq!(upload_media_type(csv, "GINA-ASSAY.CSV", true), "text/csv");
        assert_eq!(
            upload_media_type(b"a\tb\n", "plate.tsv", true),
            "text/tab-separated-values"
        );
        assert_eq!(
            upload_media_type(b"notes\n", "README.txt", true),
            "text/plain"
        );
        assert_eq!(
            upload_media_type(br#"{"a":1}"#, "run.json", true),
            "application/json"
        );
        assert_eq!(
            upload_media_type(b"# Methods\n", "methods.md", true),
            "text/markdown"
        );
        assert_eq!(
            upload_media_type("données é\n".as_bytes(), "d.csv", true),
            "text/csv"
        );
        assert_eq!(upload_media_type(b"", "empty.csv", true), "text/csv");
    }

    #[test]
    fn anything_else_stays_octet_stream() {
        let binary = "application/octet-stream";
        // Text, but not an extension on the list.
        assert_eq!(upload_media_type(b"a,b\n", "table.dat", true), binary);
        assert_eq!(upload_media_type(b"a,b\n", "no-extension", true), binary);
        assert_eq!(
            upload_media_type(b"<html></html>", "page.html", true),
            binary
        );
        // A listed extension over bytes that are not text.
        assert_eq!(upload_media_type(b"a,b\0c\n", "nul.csv", true), binary);
        assert_eq!(
            upload_media_type(b"a,\xff\xfe\n", "latin.csv", true),
            binary
        );
        // A file that ends in the middle of a character is not UTF-8.
        assert_eq!(
            upload_media_type(&"a,é".as_bytes()[..3], "cut.csv", true),
            binary
        );
    }

    #[test]
    fn a_character_cut_by_the_sniff_window_is_still_text() {
        let mut head = vec![b'a'; super::MEDIA_SNIFF_BYTES as usize - 1];
        head.push("é".as_bytes()[0]);
        assert_eq!(upload_media_type(&head, "long.csv", false), "text/csv");
        assert_eq!(
            upload_media_type(&head, "long.csv", true),
            "application/octet-stream"
        );
    }

    #[test]
    fn an_image_is_named_by_its_bytes_whatever_its_extension() {
        assert_eq!(upload_media_type(PNG, "plot.png", true), "image/png");
        assert_eq!(upload_media_type(PNG, "plot.csv", true), "image/png");
        assert_eq!(
            upload_media_type(b"\xff\xd8\xff\xe0", "photo", true),
            "image/jpeg"
        );
    }
}
