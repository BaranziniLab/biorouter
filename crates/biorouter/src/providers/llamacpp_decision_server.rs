//! The decision instance of the bundled Llama Server.
//!
//! A local decision model (`llamacpp::DECISION_MODEL_CATALOG`: Clef 27B and
//! Clef-Flash 9B) runs in a second llama-server process beside the chat one,
//! with its own port (11544, else an ephemeral one), per-launch key file,
//! pidfile (`<pid>.decision.pid`), switch lock and lease
//! (`llamacpp_sidecar::SidecarKind::Decision`). A decision request never waits
//! on a chat generation, and a chat model switch never stops this server.
//!
//! The instance is always this computer's bundled server on loopback: it
//! ignores `LLAMACPP_EXTERNAL_HOST` and `LLAMACPP_EXTRA_ARGS`, so the
//! `llamacpp_decision` provider is Private from its metadata alone.
//!
//! Files live in `<model cache>/biorouter-decision/<entry>/`. The first
//! download asks llama-server for them by URL (`-mu`, `-mmu`), naming the
//! pinned commit in the URL itself; every later launch passes `--offline`.
//! Each file is hashed once and recorded (`llamacpp_verify`), and a file that
//! does not match its pin is refused with **Download again**.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use utoipa::ToSchema;

use super::llamacpp::{decision_only_model, DecisionCatalogEntry, PinnedFile};
use super::llamacpp_sidecar::{
    self as sidecar, SidecarKind, SidecarState, HEALTH_POLL_INTERVAL, LLAMA_SERVER_BUILD,
    STATUS_PROBE_TIMEOUT,
};
use super::llamacpp_verify::{self, FileOrigin, FileVerdict};

const KIND: SidecarKind = SidecarKind::Decision;
/// Where a person replaces a decision model file that does not match.
pub const DECISION_DOWNLOAD_AGAIN: &str = "Models › Decision models";
/// The folder under the model cache that holds every decision entry's files.
pub const DECISION_FILES_DIR: &str = "biorouter-decision";
/// The suffix llama.cpp gives a file while it downloads it (b12977).
const PARTIAL_SUFFIX: &str = ".downloadInProgress";

/// The folder holding `entry`'s files under `cache_dir`.
pub fn entry_dir_in(cache_dir: &Path, entry: &DecisionCatalogEntry) -> PathBuf {
    cache_dir.join(DECISION_FILES_DIR).join(entry.name)
}

/// The folder holding `entry`'s files.
pub fn entry_dir(entry: &DecisionCatalogEntry) -> PathBuf {
    entry_dir_in(&sidecar::model_cache_dir(), entry)
}

fn file_path_in(cache_dir: &Path, entry: &DecisionCatalogEntry, file: &PinnedFile) -> PathBuf {
    entry_dir_in(cache_dir, entry).join(file.file)
}

fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(PARTIAL_SUFFIX);
    PathBuf::from(name)
}

/// Whether an entry's files are on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionFilesState {
    /// No file yet.
    NotDownloaded,
    /// A download started and has not finished.
    Partial,
    /// Every file is complete.
    Downloaded,
}

/// The state of `entry`'s files under `cache_dir`.
pub fn files_state_in(cache_dir: &Path, entry: &DecisionCatalogEntry) -> DecisionFilesState {
    let mut complete = 0;
    let mut started = false;
    for file in entry.files() {
        let path = file_path_in(cache_dir, entry, file);
        if path.is_file() {
            complete += 1;
            started = true;
        } else if partial_path(&path).is_file() {
            started = true;
        }
    }
    if complete == entry.files().count() {
        DecisionFilesState::Downloaded
    } else if started {
        DecisionFilesState::Partial
    } else {
        DecisionFilesState::NotDownloaded
    }
}

/// The state of `entry`'s files.
pub fn files_state(entry: &DecisionCatalogEntry) -> DecisionFilesState {
    files_state_in(&sidecar::model_cache_dir(), entry)
}

/// Bytes of `entry` on disk, complete files and partial downloads together,
/// capped at each file's pinned size: the install's progress.
pub fn downloaded_bytes_in(cache_dir: &Path, entry: &DecisionCatalogEntry) -> u64 {
    entry
        .files()
        .map(|file| {
            let path = file_path_in(cache_dir, entry, file);
            let len = std::fs::metadata(&path)
                .or_else(|_| std::fs::metadata(partial_path(&path)))
                .map(|metadata| metadata.len())
                .unwrap_or(0);
            len.min(file.size_bytes)
        })
        .sum()
}

/// Bytes of `entry` on disk.
pub fn downloaded_bytes(entry: &DecisionCatalogEntry) -> u64 {
    downloaded_bytes_in(&sidecar::model_cache_dir(), entry)
}

/// The warning a check left on one of `entry`'s files under `cache_dir` in
/// this process: a file that does not match its pin, which Download again
/// replaces. `None` while every file matches or none has been checked.
pub fn file_warning_in(cache_dir: &Path, entry: &DecisionCatalogEntry) -> Option<String> {
    entry
        .files()
        .find_map(|file| llamacpp_verify::warning_for(&file_path_in(cache_dir, entry, file)))
}

/// The warning on one of `entry`'s files, if any.
pub fn file_warning(entry: &DecisionCatalogEntry) -> Option<String> {
    file_warning_in(&sidecar::model_cache_dir(), entry)
}

/// Deletes `entry`'s files and their records. True when anything was removed.
pub fn delete_files(entry: &DecisionCatalogEntry) -> Result<bool> {
    delete_files_in(
        &sidecar::model_cache_dir(),
        &llamacpp_verify::verified_dir(),
        entry,
    )
}

fn delete_files_in(
    cache_dir: &Path,
    verified_dir: &Path,
    entry: &DecisionCatalogEntry,
) -> Result<bool> {
    for file in entry.files() {
        llamacpp_verify::forget(verified_dir, &file_path_in(cache_dir, entry, file))?;
    }
    let dir = entry_dir_in(cache_dir, entry);
    if !dir.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&dir)?;
    Ok(true)
}

/// How a launch gets its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionLaunch {
    /// Every file is on disk: loaded by path, with `--offline`.
    Cached {
        model: PathBuf,
        projector: Option<PathBuf>,
    },
    /// A file is missing: llama-server downloads it to the path from the URL
    /// at the pinned commit (`-mu`, `-mmu`).
    Download {
        model: PathBuf,
        model_url: String,
        projector: Option<(PathBuf, String)>,
    },
}

/// The launch for `entry` from what is under `cache_dir`.
pub fn plan_launch_in(cache_dir: &Path, entry: &DecisionCatalogEntry) -> DecisionLaunch {
    let model = file_path_in(cache_dir, entry, &entry.model_file);
    let projector = entry
        .projector
        .as_ref()
        .map(|file| (file_path_in(cache_dir, entry, file), entry.url(file)));
    if files_state_in(cache_dir, entry) == DecisionFilesState::Downloaded {
        DecisionLaunch::Cached {
            model,
            projector: projector.map(|(path, _)| path),
        }
    } else {
        DecisionLaunch::Download {
            model,
            model_url: entry.url(&entry.model_file),
            projector,
        }
    }
}

/// The decision server's argv. The whole prompt must fit one micro-batch, so
/// the batch and the micro-batch are the window. No `--reasoning`,
/// `--spec-type` or KV-cache flags, and no `LLAMACPP_EXTRA_ARGS`: the instance
/// takes only these.
pub fn build_decision_args(
    entry: &DecisionCatalogEntry,
    launch: &DecisionLaunch,
    port: u16,
    api_key_file: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    match launch {
        DecisionLaunch::Cached { model, projector } => {
            args.push("-m".into());
            args.push(model.display().to_string());
            if let Some(projector) = projector {
                args.push("--mmproj".into());
                args.push(projector.display().to_string());
            }
            args.push("--offline".into());
        }
        DecisionLaunch::Download {
            model,
            model_url,
            projector,
        } => {
            args.push("-m".into());
            args.push(model.display().to_string());
            args.push("-mu".into());
            args.push(model_url.clone());
            if let Some((path, url)) = projector {
                args.push("--mmproj".into());
                args.push(path.display().to_string());
                args.push("-mmu".into());
                args.push(url.clone());
            }
        }
    }
    let window = entry.window.to_string();
    args.extend(
        [
            "--alias",
            entry.name,
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--api-key-file",
            &api_key_file.display().to_string(),
            "--ctx-size",
            &window,
            "--batch-size",
            &window,
            "--ubatch-size",
            &window,
            "--parallel",
            &entry.parallel.to_string(),
            "--no-ui",
            "--no-slots",
        ]
        .map(str::to_string),
    );
    args
}

/// What the decision instance is doing, for `/llamacpp/status` and the
/// Models page.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct DecisionSidecarStatus {
    pub state: SidecarState,
    /// The decision model it serves or is starting.
    pub model: Option<String>,
    pub port: Option<u16>,
    /// True while it downloads the model's files.
    pub downloading: bool,
    /// The last log line, or why it stopped.
    pub detail: Option<String>,
    pub build: String,
}

struct Inner {
    child: Option<Child>,
    log_tasks: Vec<tokio::task::JoinHandle<()>>,
    port: Option<u16>,
    model: Option<&'static DecisionCatalogEntry>,
    log_tail: Arc<StdMutex<VecDeque<String>>>,
    last_error: Option<String>,
    /// The running launch is downloading files, which are verified once it is
    /// ready.
    downloading: bool,
    /// The launch was checked as a decision model and its files verified.
    checked: bool,
    request_slots: Arc<tokio::sync::Semaphore>,
}

/// The decision instance's manager.
pub struct DecisionSidecar {
    inner: Mutex<Inner>,
    startup: Mutex<()>,
    /// Read by every lease while it talks to the server; written by a launch.
    switch: Arc<tokio::sync::RwLock<()>>,
}

/// Proof the decision server is serving one model, held for one request: a
/// model switch waits for it, and it holds the server's one slot.
pub struct DecisionLease {
    _guard: tokio::sync::OwnedRwLockReadGuard<()>,
    _slot: tokio::sync::OwnedSemaphorePermit,
    port: u16,
    api_key: String,
}

impl DecisionLease {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn api_key(&self) -> &str {
        &self.api_key
    }
}

impl std::fmt::Debug for DecisionLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecisionLease")
            .field("port", &self.port)
            .finish()
    }
}

static DECISION_SIDECAR: OnceLock<DecisionSidecar> = OnceLock::new();
/// The key the running decision server accepts; a plain mutex, read in every
/// request's auth.
static DECISION_API_KEY: StdMutex<Option<String>> = StdMutex::new(None);

/// The bearer key the decision server accepts, if one is running.
pub fn current_api_key() -> Option<String> {
    DECISION_API_KEY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn set_current_api_key(key: Option<String>) {
    *DECISION_API_KEY.lock().unwrap_or_else(|e| e.into_inner()) = key;
}

/// Forget the key of a launch that stopped or failed readiness: no request may use it any more,
/// and its per-launch key file (`<pid>.decision.key`) is removed rather than left behind.
fn forget_launch_key() {
    set_current_api_key(None);
    let _ = std::fs::remove_file(sidecar::key_file_path_for_in(&sidecar::run_dir(), KIND));
}

/// The process-wide decision instance.
pub fn global() -> &'static DecisionSidecar {
    DECISION_SIDECAR.get_or_init(DecisionSidecar::new)
}

/// Hashes (or reads the record of) every file of `entry` and refuses one that
/// does not match its pin. Decision files are only ever put in their folder by
/// Biorouter, so an unrecorded one is judged as downloaded.
fn verify_files_in(
    cache_dir: &Path,
    verified_dir: &Path,
    entry: &DecisionCatalogEntry,
    just_downloaded: bool,
) -> Result<()> {
    for file in entry.files() {
        let path = file_path_in(cache_dir, entry, file);
        let verdict = if just_downloaded {
            let recorded = llamacpp_verify::record_download(verified_dir, &path)?;
            llamacpp_verify::judge(&path, &recorded, file.sha256, DECISION_DOWNLOAD_AGAIN)
        } else {
            llamacpp_verify::check(
                verified_dir,
                &path,
                file.sha256,
                FileOrigin::Downloaded,
                DECISION_DOWNLOAD_AGAIN,
            )?
        };
        llamacpp_verify::note_verdict(&path, &verdict);
        match verdict {
            FileVerdict::Matches => {}
            FileVerdict::Refused(sentence) | FileVerdict::Warned(sentence) => {
                return Err(anyhow!(sentence))
            }
        }
    }
    Ok(())
}

async fn verify_files(entry: &'static DecisionCatalogEntry, just_downloaded: bool) -> Result<()> {
    let cache_dir = sidecar::model_cache_dir();
    let verified_dir = llamacpp_verify::verified_dir();
    tokio::task::spawn_blocking(move || {
        verify_files_in(&cache_dir, &verified_dir, entry, just_downloaded)
    })
    .await
    .map_err(|e| anyhow!("The check of {}'s files stopped: {e}", entry.display_name))?
}

/// How many times the decision server is asked which model it loaded before a launch that never
/// answers is refused, and the pause between asks.
const IDENTITY_PROBE_ATTEMPTS: u32 = 3;
const IDENTITY_PROBE_PAUSE: Duration = Duration::from_millis(500);

/// Why the server on `port` may not answer decisions for `entry`: it says it serves another kind
/// of model, or it never says which model it loaded, after `attempts` asks `pause` apart. `None`
/// when it says it serves a decision model.
async fn identity_refusal(
    entry: &DecisionCatalogEntry,
    port: u16,
    key: &str,
    attempts: u32,
    pause: Duration,
) -> Option<String> {
    for attempt in 0..attempts.max(1) {
        if attempt > 0 {
            tokio::time::sleep(pause).await;
        }
        match serves_a_decision_model(port, key).await {
            Some(true) => return None,
            Some(false) => {
                return Some(format!(
                    "{} did not load as a decision model, so it cannot answer decisions.",
                    entry.display_name
                ))
            }
            None => {}
        }
    }
    Some(format!(
        "The decision server for {} did not say which model it loaded, so it is not used for \
         decisions. Try again.",
        entry.display_name
    ))
}

/// True when the server on `port` says it serves a decision model.
async fn serves_a_decision_model(port: u16, key: &str) -> Option<bool> {
    let client = reqwest::Client::builder()
        .timeout(STATUS_PROBE_TIMEOUT)
        .build()
        .ok()?;
    let response = client
        .get(format!("http://127.0.0.1:{port}/v1/models"))
        .bearer_auth(key)
        .send()
        .await
        .ok()?;
    let body: serde_json::Value = response.json().await.ok()?;
    Some(decision_only_model(&body))
}

/// The sentence a decide call on a model whose files are not here fails with.
pub fn not_downloaded_sentence(entry: &DecisionCatalogEntry) -> String {
    format!(
        "{} is not downloaded. Download it in Models › Decision models, or with `biorouter \
         models decision pull {}`.",
        entry.display_name, entry.name
    )
}

/// Why `entry` may not start now: another decision model's files are still
/// downloading on the one decision server, and starting `entry` would stop
/// that download. `None` when nothing is in the way.
fn download_in_progress_refusal(
    running: Option<&DecisionCatalogEntry>,
    downloading: bool,
    entry: &DecisionCatalogEntry,
) -> Option<String> {
    let running = running.filter(|running| downloading && running.name != entry.name)?;
    Some(format!(
        "{} is still downloading. {} can answer decisions once that download finishes.",
        running.display_name, entry.display_name
    ))
}

/// The decision server's port: its own default, or an ephemeral one when
/// something else holds the default.
fn decision_port() -> Result<u16> {
    let preferred = KIND.default_port();
    if !sidecar::port_in_use(preferred) {
        return Ok(preferred);
    }
    tracing::warn!(
        "Port {preferred} is already in use; starting the decision server on an ephemeral port"
    );
    sidecar::free_port()
}

/// Start the decision llama-server and copy its output into the log tail.
fn spawn_decision_server(
    binary: &Path,
    args: &[String],
    cache_dir: &Path,
    inner: &mut Inner,
) -> Result<Child> {
    if let Ok(mut tail) = inner.log_tail.lock() {
        tail.clear();
    }
    let mut command = Command::new(binary);
    command
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    sidecar::scrub_child_env(&mut command, sidecar::configured_hf_token().as_deref());
    command.env("LLAMA_CACHE", cache_dir);
    crate::subprocess::prepare_agent_child_command(&mut command);
    let mut child = command.spawn().map_err(|e| {
        anyhow!(
            "Failed to start the decision llama-server at {}: {e}",
            binary.display()
        )
    })?;
    for stream in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
    ]
    .into_iter()
    .flatten()
    {
        let tail = inner.log_tail.clone();
        inner.log_tasks.push(tokio::spawn(async move {
            let mut lines = BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    sidecar::push_log(&tail, line);
                }
            }
        }));
    }
    Ok(child)
}

impl DecisionSidecar {
    fn new() -> Self {
        DecisionSidecar {
            inner: Mutex::new(Inner {
                child: None,
                log_tasks: Vec::new(),
                port: None,
                model: None,
                log_tail: Arc::new(StdMutex::new(VecDeque::new())),
                last_error: None,
                downloading: false,
                checked: false,
                request_slots: Arc::new(tokio::sync::Semaphore::new(1)),
            }),
            startup: Mutex::new(()),
            switch: Arc::new(tokio::sync::RwLock::new(())),
        }
    }

    fn serving(inner: &mut Inner, entry: &DecisionCatalogEntry) -> bool {
        inner.model.is_some_and(|model| model.name == entry.name)
            && matches!(inner.child.as_mut().map(Child::try_wait), Some(Ok(None)))
    }

    /// Start `entry` if it is not running. Without `allow_download`, a model
    /// whose files are not all here is refused rather than downloaded: only an
    /// install downloads.
    pub async fn ensure(
        &self,
        entry: &'static DecisionCatalogEntry,
        allow_download: bool,
    ) -> Result<u16> {
        {
            let mut inner = self.inner.lock().await;
            if Self::serving(&mut inner, entry) {
                return Ok(inner.port.expect("a running child has a port"));
            }
            let running = Self::serving_any(&mut inner);
            if let Some(refusal) = download_in_progress_refusal(running, inner.downloading, entry) {
                return Err(anyhow!(refusal));
            }
        }
        let cache_dir = sidecar::model_cache_dir();
        let launch = plan_launch_in(&cache_dir, entry);
        let downloading = matches!(launch, DecisionLaunch::Download { .. });
        if downloading && !allow_download {
            return Err(anyhow!(not_downloaded_sentence(entry)));
        }
        if !downloading {
            // Before any lock: hashing a file the record does not describe
            // takes a while, and a status poll must not wait for it.
            verify_files(entry, false).await?;
        }

        let _switch = self.switch.write().await;
        let mut inner = self.inner.lock().await;
        if Self::serving(&mut inner, entry) {
            return Ok(inner.port.expect("a running child has a port"));
        }
        // Checked again under the switch: an install may have started while
        // this call hashed its files.
        let running = Self::serving_any(&mut inner);
        if let Some(refusal) = download_in_progress_refusal(running, inner.downloading, entry) {
            return Err(anyhow!(refusal));
        }
        if let Some(mut child) = inner.child.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        sidecar::finish_log_tasks(&mut inner.log_tasks).await;
        if sidecar::reap_orphans() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        let port = decision_port()?;
        let binary = sidecar::find_binary().ok_or_else(|| {
            anyhow!(
                "llama-server binary not found. It ships with the Biorouter desktop app; for \
                 CLI-only installs, set BIOROUTER_LLAMACPP_BIN to a llama-server path."
            )
        })?;
        std::fs::create_dir_all(entry_dir_in(&cache_dir, entry))?;

        let api_key = sidecar::generate_api_key();
        let key_file = sidecar::write_api_key_file_for_in(&sidecar::run_dir(), KIND, &api_key)
            .map_err(|e| anyhow!("Failed to write the decision server's key file: {e}"))?;
        let args = build_decision_args(entry, &launch, port, &key_file);
        tracing::info!(
            "Starting the decision llama-server ({LLAMA_SERVER_BUILD}) for {} on port {port}",
            entry.name
        );

        let child = spawn_decision_server(&binary, &args, &cache_dir, &mut inner)?;
        if let Some(child_pid) = child.id() {
            sidecar::write_pidfile_for(KIND, child_pid);
        }
        set_current_api_key(Some(api_key));
        inner.child = Some(child);
        inner.port = Some(port);
        inner.model = Some(entry);
        inner.last_error = None;
        inner.downloading = downloading;
        inner.checked = false;
        inner.request_slots = Arc::new(tokio::sync::Semaphore::new(entry.parallel.max(1)));
        Ok(port)
    }

    /// Wait until the server answers `/health`, then check it once: the files
    /// it downloaded match their pins, and it is a decision model. `timeout` is
    /// a no-progress budget: a download or a load that keeps moving keeps it
    /// open.
    pub async fn wait_ready(&self, timeout: Duration) -> Result<u16> {
        let _startup = self.startup.lock().await;
        let mut deadline = tokio::time::Instant::now() + timeout;
        let mut last_progress: Option<(String, u64)> = None;
        loop {
            let (port, dead, tail, entry, downloading, checked) = {
                let mut inner = self.inner.lock().await;
                let port = inner
                    .port
                    .ok_or_else(|| anyhow!("The decision server is not running"))?;
                let dead = match inner.child.as_mut() {
                    Some(child) => child.try_wait()?.is_some(),
                    None => true,
                };
                if dead {
                    sidecar::finish_log_tasks(&mut inner.log_tasks).await;
                }
                (
                    port,
                    dead,
                    inner.log_tail.clone(),
                    inner.model,
                    inner.downloading,
                    inner.checked,
                )
            };
            let entry = entry.ok_or_else(|| anyhow!("The decision server is not running"))?;
            if dead {
                let mut inner = self.inner.lock().await;
                let message = inner.last_error.clone().unwrap_or_else(|| {
                    format!(
                        "The decision server for {} stopped while starting: {}",
                        entry.display_name,
                        sidecar::log_tail_joined(&tail, 6)
                    )
                });
                inner.child = None;
                inner.last_error = Some(message.clone());
                sidecar::clear_pidfile_for(KIND);
                forget_launch_key();
                return Err(anyhow!(message));
            }
            if sidecar::health_ok(port, STATUS_PROBE_TIMEOUT).await {
                if checked {
                    return Ok(port);
                }
                let check = self.check_ready(entry, port, downloading).await;
                let mut inner = self.inner.lock().await;
                return match check {
                    Ok(()) => {
                        inner.checked = true;
                        inner.downloading = false;
                        Ok(port)
                    }
                    Err(error) => {
                        if let Some(mut child) = inner.child.take() {
                            let _ = child.start_kill();
                            let _ = child.wait().await;
                        }
                        sidecar::finish_log_tasks(&mut inner.log_tasks).await;
                        sidecar::clear_pidfile_for(KIND);
                        forget_launch_key();
                        inner.last_error = Some(error.to_string());
                        Err(error)
                    }
                };
            }
            let marker = (sidecar::progress_marker(&tail), downloaded_bytes(entry));
            if last_progress.as_ref() != Some(&marker) {
                last_progress = Some(marker);
                deadline = tokio::time::Instant::now() + timeout;
            }
            if tokio::time::Instant::now() >= deadline {
                let last = sidecar::last_log(&tail).unwrap_or_default();
                self.inner.lock().await.last_error = Some(last.clone());
                return Err(anyhow!(
                    "The decision server made no progress for {}s (last output: {last})",
                    timeout.as_secs()
                ));
            }
            tokio::time::sleep(HEALTH_POLL_INTERVAL).await;
        }
    }

    async fn check_ready(
        &self,
        entry: &'static DecisionCatalogEntry,
        port: u16,
        downloading: bool,
    ) -> Result<()> {
        if downloading {
            verify_files(entry, true).await?;
        }
        let key = current_api_key().unwrap_or_default();
        // Fails closed: a server that never says which model it loaded is not trusted to answer
        // decisions.
        if let Some(refusal) = identity_refusal(
            entry,
            port,
            &key,
            IDENTITY_PROBE_ATTEMPTS,
            IDENTITY_PROBE_PAUSE,
        )
        .await
        {
            return Err(anyhow!(refusal));
        }
        Ok(())
    }

    /// Start `entry` if needed, wait for it, and hold it for one request.
    pub async fn lease(
        &self,
        entry: &'static DecisionCatalogEntry,
        startup_timeout: Duration,
    ) -> Result<DecisionLease> {
        for _ in 0..3 {
            self.ensure(entry, false).await?;
            let port = self.wait_ready(startup_timeout).await?;
            let guard = self.switch.clone().read_owned().await;
            let slots = {
                let mut inner = self.inner.lock().await;
                if !Self::serving(&mut inner, entry) || inner.port != Some(port) {
                    continue;
                }
                inner.request_slots.clone()
            };
            let Ok(slot) = slots.acquire_owned().await else {
                continue;
            };
            let Some(api_key) = current_api_key() else {
                continue;
            };
            return Ok(DecisionLease {
                _guard: guard,
                _slot: slot,
                port,
                api_key,
            });
        }
        Err(anyhow!(
            "The decision server kept switching models while {} was starting. Try again.",
            entry.display_name
        ))
    }

    pub async fn status(&self) -> DecisionSidecarStatus {
        let mut inner = self.inner.lock().await;
        let running = matches!(inner.child.as_mut().map(Child::try_wait), Some(Ok(None)));
        let state = if sidecar::find_binary().is_none() {
            SidecarState::NoBinary
        } else if running && inner.checked {
            SidecarState::Ready
        } else if running {
            SidecarState::Starting
        } else if inner.last_error.is_some() {
            SidecarState::Error
        } else {
            SidecarState::Stopped
        };
        let detail = if state == SidecarState::Error {
            inner.last_error.clone()
        } else {
            sidecar::last_log(&inner.log_tail)
        };
        DecisionSidecarStatus {
            state,
            model: inner.model.map(|entry| entry.name.to_string()),
            port: running.then_some(inner.port).flatten(),
            downloading: running && inner.downloading,
            detail,
            build: LLAMA_SERVER_BUILD.to_string(),
        }
    }

    /// The decision model the server is serving or starting, if any.
    pub async fn running_model(&self) -> Option<&'static DecisionCatalogEntry> {
        let mut inner = self.inner.lock().await;
        Self::serving_any(&mut inner)
    }

    fn serving_any(inner: &mut Inner) -> Option<&'static DecisionCatalogEntry> {
        let running = matches!(inner.child.as_mut().map(Child::try_wait), Some(Ok(None)));
        running.then_some(inner.model).flatten()
    }

    /// Stop the server, waiting for any request on it to finish.
    pub async fn stop(&self) {
        let _switch = self.switch.write().await;
        let mut inner = self.inner.lock().await;
        if let Some(mut child) = inner.child.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        sidecar::finish_log_tasks(&mut inner.log_tasks).await;
        sidecar::clear_pidfile_for(KIND);
        forget_launch_key();
        inner.model = None;
        inner.port = None;
        inner.checked = false;
        inner.downloading = false;
    }
}

/// How well `entry` fits this computer, with the chat model it runs beside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionSuitability {
    Suitable,
    AboveRecommendation,
    BelowMinimum,
    CpuOnly,
    UnknownResources,
}

/// The suitability of `entry` on a machine with `memory_gib` of
/// GPU-addressable memory (`memory_kind` as `llamacpp_sidecar` reports it),
/// beside a local chat model needing `chat_min_gib` (0 when the chat model is
/// not local). The two run at once, so the chat model's minimum is added to
/// the decision model's.
pub fn decision_suitability(
    entry: &DecisionCatalogEntry,
    memory_gib: Option<u64>,
    memory_kind: &str,
    chat_min_gib: u64,
) -> (DecisionSuitability, String) {
    if memory_kind == "cpu_only" {
        return (
            DecisionSuitability::CpuOnly,
            format!(
                "Not recommended: {} would run on this computer's processor and answer slowly.",
                entry.display_name
            ),
        );
    }
    let minimum = entry.min_gpu_memory_gib + chat_min_gib;
    let recommended = entry.recommended_gpu_memory_gib.max(minimum);
    let beside = if chat_min_gib > 0 {
        " beside the local chat model"
    } else {
        ""
    };
    match memory_gib {
        Some(gib) if gib >= recommended => (
            DecisionSuitability::Suitable,
            format!("Fits this computer{beside}."),
        ),
        Some(gib) if gib >= minimum => (
            DecisionSuitability::AboveRecommendation,
            format!("Runs{beside}, with little memory to spare ({gib} of {recommended} GiB)."),
        ),
        Some(gib) => (
            DecisionSuitability::BelowMinimum,
            format!("Needs {minimum} GiB{beside}; this computer has {gib} GiB."),
        ),
        None => (
            DecisionSuitability::UnknownResources,
            format!("Needs about {recommended} GiB of GPU memory; this computer's is unknown."),
        ),
    }
}

/// The minimum memory of the local chat model that runs beside a decision
/// model: the configured Llama Server chat model's, or 0 when the chat model
/// is not on Llama Server.
pub fn local_chat_model_min_gib() -> u64 {
    let config = crate::config::Config::global();
    let provider = config
        .get_param::<String>("BIOROUTER_PROVIDER")
        .unwrap_or_default();
    if provider != "llamacpp" {
        return 0;
    }
    let model = config
        .get_param::<String>("BIOROUTER_MODEL")
        .unwrap_or_else(|_| super::llamacpp::DEFAULT_MODEL.to_string());
    super::llamacpp::catalog_entry(super::llamacpp::chat_model_name(&model))
        .map(|entry| entry.min_gpu_memory_gib)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::llamacpp::{decision_catalog_entry, DECISION_MODEL_CATALOG};

    fn clef() -> &'static DecisionCatalogEntry {
        decision_catalog_entry("clef-27b").unwrap()
    }

    fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
    }

    fn cached_launch(cache: &Path) -> DecisionLaunch {
        for file in clef().files() {
            let path = file_path_in(cache, clef(), file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"GGUF").unwrap();
        }
        plan_launch_in(cache, clef())
    }

    #[test]
    fn decision_argv_sets_batch_and_ubatch_to_the_window() {
        let tmp = tempfile::tempdir().unwrap();
        let args = build_decision_args(clef(), &cached_launch(tmp.path()), 11544, Path::new("k"));
        let window = clef().window.to_string();
        for flag in ["--ctx-size", "--batch-size", "--ubatch-size"] {
            assert_eq!(flag_value(&args, flag), Some(window.as_str()), "{flag}");
        }
        assert_eq!(flag_value(&args, "--parallel"), Some("1"));
        assert_eq!(flag_value(&args, "--host"), Some("127.0.0.1"));
        assert_eq!(flag_value(&args, "--port"), Some("11544"));
        assert_eq!(flag_value(&args, "--alias"), Some("clef-27b"));
        assert_eq!(flag_value(&args, "--api-key-file"), Some("k"));
        assert!(args.iter().any(|arg| arg == "--no-ui"));
        assert!(args.iter().any(|arg| arg == "--no-slots"));
    }

    #[test]
    fn decision_argv_has_no_chat_flags() {
        let tmp = tempfile::tempdir().unwrap();
        for launch in [
            plan_launch_in(tmp.path(), clef()),
            cached_launch(tmp.path()),
        ] {
            let args = build_decision_args(clef(), &launch, 11544, Path::new("k"));
            for chat_only in [
                "--reasoning",
                "--spec-type",
                "--cache-type-k",
                "--cache-type-v",
                "-ctk",
                "-ctv",
                "--jinja",
                "-hf",
                "--hf-file",
                "--no-mmproj",
            ] {
                assert!(
                    !args.iter().any(|arg| arg == chat_only),
                    "{chat_only} in {args:?}"
                );
            }
        }
    }

    #[test]
    fn decision_argv_names_the_projector_when_present() {
        let tmp = tempfile::tempdir().unwrap();
        // Downloading: both files by URL at the pinned commit.
        let download = plan_launch_in(tmp.path(), clef());
        let args = build_decision_args(clef(), &download, 11544, Path::new("k"));
        let model_url = flag_value(&args, "-mu").unwrap();
        assert!(model_url.contains("/resolve/415c1d23f2355fb087cfd4cdb2c04ff6422f4970/"));
        assert!(model_url.ends_with("/Clef-Q4_K_M.gguf"));
        assert!(flag_value(&args, "-mmu")
            .unwrap()
            .ends_with("/mmproj-Clef-Q8_0.gguf"));
        assert!(flag_value(&args, "--mmproj")
            .unwrap()
            .ends_with("mmproj-Clef-Q8_0.gguf"));
        assert!(!args.iter().any(|arg| arg == "--offline"));

        // Cached: both by path, offline, so a launch needs no network.
        let args = build_decision_args(clef(), &cached_launch(tmp.path()), 11544, Path::new("k"));
        assert!(flag_value(&args, "-m")
            .unwrap()
            .ends_with("Clef-Q4_K_M.gguf"));
        assert!(flag_value(&args, "--mmproj")
            .unwrap()
            .ends_with("mmproj-Clef-Q8_0.gguf"));
        assert!(args.iter().any(|arg| arg == "--offline"));
        assert!(!args.iter().any(|arg| arg == "-mu" || arg == "-mmu"));
    }

    #[test]
    fn files_state_and_progress_follow_what_is_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            files_state_in(tmp.path(), clef()),
            DecisionFilesState::NotDownloaded
        );
        let model = file_path_in(tmp.path(), clef(), &clef().model_file);
        std::fs::create_dir_all(model.parent().unwrap()).unwrap();
        std::fs::write(partial_path(&model), vec![0u8; 10]).unwrap();
        assert_eq!(
            files_state_in(tmp.path(), clef()),
            DecisionFilesState::Partial
        );
        assert_eq!(downloaded_bytes_in(tmp.path(), clef()), 10);
        cached_launch(tmp.path());
        assert_eq!(
            files_state_in(tmp.path(), clef()),
            DecisionFilesState::Downloaded
        );
        let verified = tempfile::tempdir().unwrap();
        assert!(delete_files_in(tmp.path(), verified.path(), clef()).unwrap());
        assert_eq!(
            files_state_in(tmp.path(), clef()),
            DecisionFilesState::NotDownloaded
        );
    }

    #[test]
    fn a_decision_file_that_does_not_match_is_refused_before_launch() {
        let cache = tempfile::tempdir().unwrap();
        let verified = tempfile::tempdir().unwrap();
        cached_launch(cache.path());
        let error = verify_files_in(cache.path(), verified.path(), clef(), false)
            .expect_err("four bytes are not the published 19 GB file");
        assert!(error.to_string().contains("Clef-Q4_K_M.gguf"), "{error}");
        assert!(error.to_string().contains("Download again"), "{error}");
        // The row says so, and offers Download again, until the files go.
        let warning = file_warning_in(cache.path(), clef()).expect("the row carries the refusal");
        assert!(warning.contains("Download again"), "{warning}");
        assert!(delete_files_in(cache.path(), verified.path(), clef()).unwrap());
        assert_eq!(file_warning_in(cache.path(), clef()), None);
    }

    #[test]
    fn a_download_in_progress_is_not_stopped_by_another_model() {
        let flash = decision_catalog_entry("clef-flash-9b").unwrap();
        let refusal = download_in_progress_refusal(Some(flash), true, clef())
            .expect("starting Clef 27B would stop Clef-Flash 9B's download");
        assert!(refusal.contains(flash.display_name), "{refusal}");
        assert!(refusal.contains(clef().display_name), "{refusal}");
        assert!(!refusal.contains('\u{2014}'), "{refusal}");
        // The same model, a finished download, or nothing running: no refusal.
        assert_eq!(
            download_in_progress_refusal(Some(clef()), true, clef()),
            None
        );
        assert_eq!(
            download_in_progress_refusal(Some(flash), false, clef()),
            None
        );
        assert_eq!(download_in_progress_refusal(None, true, clef()), None);
    }

    #[test]
    fn suitability_counts_the_chat_model_beside_it() {
        let flash = decision_catalog_entry("clef-flash-9b").unwrap();
        assert_eq!(
            decision_suitability(flash, Some(24), "apple_unified", 0).0,
            DecisionSuitability::Suitable
        );
        assert_eq!(
            decision_suitability(flash, Some(24), "apple_unified", 32).0,
            DecisionSuitability::BelowMinimum
        );
        assert_eq!(
            decision_suitability(clef(), Some(48), "apple_unified", 0).0,
            DecisionSuitability::AboveRecommendation
        );
        assert_eq!(
            decision_suitability(clef(), Some(128), "cpu_only", 0).0,
            DecisionSuitability::CpuOnly
        );
        assert_eq!(
            decision_suitability(clef(), None, "unknown_vram", 0).0,
            DecisionSuitability::UnknownResources
        );
        for entry in DECISION_MODEL_CATALOG {
            let (_, message) = decision_suitability(entry, Some(8), "vram", 0);
            assert!(!message.contains('\u{2014}'), "{message}");
        }
    }

    /// A loopback stand-in for a decision llama-server: `/health` answers, and `/v1/models`
    /// answers with `models` (a JSON body) or with text that is not one.
    async fn stand_in_server(models: Option<serde_json::Value>) -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/health"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let answer = match models {
            Some(models) => ResponseTemplate::new(200).set_body_json(models),
            None => ResponseTemplate::new(200).set_body_string("loading"),
        };
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(answer)
            .mount(&server)
            .await;
        server
    }

    fn models_with(modalities: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "data": [{ "id": "stand-in", "architecture": { "output_modalities": modalities } }]
        })
    }

    /// DM2: the identity probe fails closed. A server that says it serves a decision model
    /// passes, one that says it serves another kind of model is refused, and one that never
    /// says is refused after a bounded number of asks.
    #[tokio::test]
    async fn the_identity_probe_refuses_a_server_that_never_says_what_it_loaded() {
        let pause = Duration::from_millis(10);

        let decision = stand_in_server(Some(models_with(&["decisions"]))).await;
        let port = decision.address().port();
        assert_eq!(identity_refusal(clef(), port, "k", 3, pause).await, None);

        let chat = stand_in_server(Some(models_with(&["text"]))).await;
        let refusal = identity_refusal(clef(), chat.address().port(), "k", 3, pause)
            .await
            .expect("a chat model is refused");
        assert!(
            refusal.contains("did not load as a decision model"),
            "{refusal}"
        );

        let silent = stand_in_server(None).await;
        let refusal = identity_refusal(clef(), silent.address().port(), "k", 3, pause)
            .await
            .expect("a server that never says is refused");
        assert!(
            refusal.contains("did not say which model it loaded"),
            "{refusal}"
        );
        assert!(!refusal.contains('\u{2014}'), "{refusal}");
        let asks = silent
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/v1/models")
            .count();
        assert_eq!(asks, 3, "the probe is asked a bounded number of times");

        // Nothing listening at all.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        assert!(identity_refusal(clef(), port, "k", 2, pause)
            .await
            .is_some());
    }

    /// DM2 and DM6 through the readiness path: a launch whose server never says which model it
    /// loaded is not ready, its process is stopped, and its key file is removed.
    #[cfg(unix)]
    #[tokio::test]
    #[serial_test::serial(decision_launch_key)]
    async fn a_launch_that_fails_its_identity_check_is_stopped_and_its_key_file_removed() {
        let server = stand_in_server(None).await;
        let instance = DecisionSidecar::new();
        let key_file =
            sidecar::write_api_key_file_for_in(&sidecar::run_dir(), KIND, "launch-key").unwrap();
        set_current_api_key(Some("launch-key".to_string()));
        let child = Command::new("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        {
            let mut inner = instance.inner.lock().await;
            inner.child = Some(child);
            inner.port = Some(server.address().port());
            inner.model = Some(clef());
        }

        let error = instance
            .wait_ready(Duration::from_secs(30))
            .await
            .expect_err("a server that never says what it loaded is not ready");
        assert!(
            error
                .to_string()
                .contains("did not say which model it loaded"),
            "{error}"
        );
        assert!(instance.inner.lock().await.child.is_none());
        assert!(!key_file.exists(), "the launch's key file is removed");
        assert_eq!(current_api_key(), None);
    }

    /// DM6: a stopped launch, and one that died while starting, leave no key file behind.
    #[tokio::test]
    #[serial_test::serial(decision_launch_key)]
    async fn a_stopped_or_dead_launch_leaves_no_key_file() {
        let instance = DecisionSidecar::new();
        let key_file =
            sidecar::write_api_key_file_for_in(&sidecar::run_dir(), KIND, "launch-key").unwrap();
        set_current_api_key(Some("launch-key".to_string()));
        instance.stop().await;
        assert!(!key_file.exists(), "a stop removes the key file");
        assert_eq!(current_api_key(), None);

        let key_file =
            sidecar::write_api_key_file_for_in(&sidecar::run_dir(), KIND, "launch-key").unwrap();
        set_current_api_key(Some("launch-key".to_string()));
        {
            let mut inner = instance.inner.lock().await;
            inner.port = Some(1);
            inner.model = Some(clef());
        }
        let error = instance
            .wait_ready(Duration::from_secs(5))
            .await
            .expect_err("a launch with no process is not ready");
        assert!(
            error.to_string().contains("stopped while starting"),
            "{error}"
        );
        assert!(!key_file.exists(), "a dead launch's key file is removed");
        assert_eq!(current_api_key(), None);
    }

    #[tokio::test]
    async fn a_chat_model_switch_leaves_the_decision_instance_running() {
        // The two instances share no lock: holding the chat switch for a model
        // switch never reaches the decision instance's, and the reverse.
        let chat = sidecar::global();
        let decision = global();
        let chat_switch = chat.switch_lock_for_tests().clone().write_owned().await;
        let decision_read = tokio::time::timeout(
            Duration::from_secs(10),
            decision.switch.clone().read_owned(),
        )
        .await
        .expect("a chat switch must not hold the decision instance");
        drop(decision_read);
        drop(chat_switch);
        assert!(!Arc::ptr_eq(chat.switch_lock_for_tests(), &decision.switch));
        // Stopping the chat instance, as a switch does first, leaves the
        // decision instance's record alone.
        let before = decision.status().await;
        chat.stop().await;
        let after = decision.status().await;
        assert_eq!(before.model, after.model);
        assert_eq!(before.port, after.port);
    }
}
