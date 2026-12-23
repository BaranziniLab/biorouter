//! Installing an extension as one transaction that can be parked, cancelled and
//! rolled back (#117).
//!
//! # Why a transaction and not a sequence of steps
//!
//! An extension install is seven things — download, validate, build the
//! environment, collect credentials, write them, register the config entry,
//! attach to the running chat — and the fourth **stops and waits for a person**.
//! Before this existed, each surface did its own subset in its own order and
//! none of them could wait: the CLI printed a warning about a missing required
//! value and registered the extension anyway, producing something that starts,
//! fails to authenticate, and reports success.
//!
//! Every failure path therefore has to undo the ones before it, or the machine
//! is left with a half-registered extension, an orphaned `~/.config/biorouter/
//! extensions/<name>/` tree, and a credential in the keychain for something that
//! is not installed. That undo is the reason these steps are one type.
//!
//! # Cancellation is a decision, not an error
//!
//! [`InstallState::Cancelled`] and [`InstallState::NeedsCredentials`] are
//! outcomes a caller reports, not failures it retries. An unattended run cannot
//! collect a passcode and must say so — with the key names, so the operator can
//! configure them and re-run — rather than installing something broken or
//! inventing a prompt nobody will see.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::agents::extension::{Envs, ExtensionConfig};
use crate::agents::extension_manager::ExtensionManager;
use crate::catalog::{
    CatalogChangeReason, CatalogEntryChange, CatalogEvents, CatalogExtensionChange,
    CatalogSkillChange,
};
use crate::config::extensions::{
    name_to_key, remove_extension, set_extension_silent, ExtensionEntry,
};
use crate::pending_user_action::UserActionOutcome;

use super::brxt::{
    extensions_root, run_uv_sync, secret_already_stored, uv_available, uv_missing_message,
    BrxtBundle, BrxtEnvVar, BrxtFile, BrxtManifest, BundledSkill,
};
use super::claim::{self, ClaimSource, InstallClaim};
use super::credentials::{request_credentials, CredentialSpec, DEFAULT_CREDENTIAL_TTL};
use super::pinning::{record_installed_lock, BundleLock, UNPINNED_NOTICE};

/// Where the bundle comes from.
#[derive(Debug, Clone)]
pub enum InstallSource {
    /// A `.brxt` already on this machine: a drop, a Finder deep link, or
    /// `biorouter extension install <path>`.
    LocalFile { path: PathBuf },
    /// A BAAM marketplace entry. `registry_id` is issue #56 Task 43 (DR-23)
    /// provenance and is recorded beside the config entry, so the daemon
    /// re-derives the privacy tier from a stable id rather than from a config
    /// name anyone can rename.
    Marketplace { registry_id: String, url: String },
}

/// A terminal's echo-off prompt: handed the variables still to collect, returns
/// what the person typed.
///
/// A closure rather than a direct call so the prompt stays in the CLI crate,
/// where the terminal is, and this crate keeps no opinion about how a terminal
/// asks.
pub type TerminalPrompt =
    Box<dyn FnMut(&[BrxtEnvVar]) -> anyhow::Result<HashMap<String, String>> + Send>;

/// How this transaction may collect a value it does not have.
pub enum CredentialPolicy {
    /// Publish a credential card to `session_id` and park until a person
    /// answers it. The desktop and any agent-driven install.
    Ask {
        session_id: Option<String>,
        /// Groups parks that must die together — a bridged tool call passes the
        /// bridge nonce so the card dies with the turn.
        owner: Option<String>,
        ttl: Duration,
    },
    /// Ask on this process's terminal, with echo off. Interactive CLI only.
    Prompt(TerminalPrompt),
    /// Never ask. An unattended run stops at
    /// [`InstallState::NeedsCredentials`] and rolls back.
    Refuse,
}

impl std::fmt::Debug for CredentialPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ask { session_id, .. } => write!(f, "Ask({session_id:?})"),
            Self::Prompt(_) => write!(f, "Prompt"),
            Self::Refuse => write!(f, "Refuse"),
        }
    }
}

/// Where an install got to. Every variant is reportable to a user *and* to a
/// model, and none of them carries a value.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum InstallState {
    Downloading,
    Validating,
    /// Stopped because required values are missing and this run may not ask for
    /// them. `keys` are names, so an operator can configure them and re-run.
    NeedsCredentials {
        keys: Vec<String>,
    },
    Installing,
    /// Registered, and live in the session that asked for it.
    Attached,
    /// Registered, but not attached — no session asked, or the hot-load failed
    /// and the extension is still correct for the next chat.
    Installed,
    Cancelled,
    Failed {
        reason: String,
    },
}

impl InstallState {
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Attached | Self::Installed)
    }
}

/// The result of a run, safe to hand to a model verbatim.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    /// Stable for the life of the transaction, so a retry can name it.
    pub install_id: String,
    pub state: InstallState,
    pub extension_name: Option<String>,
    pub display_name: Option<String>,
    /// **Names only.** There is nowhere in this struct a value can sit, and that
    /// is deliberate: this is what gets serialised into a tool result.
    pub configured_keys: Vec<String>,
    pub skills: Vec<BundledSkill>,
    pub enabled: bool,
    /// The operator had persisted `enabled: false` for this extension, so the
    /// package was updated and left switched off. Present so the caller can say
    /// WHY `enabled` is false, rather than leaving a model to guess that the
    /// install half-failed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub operator_pinned_off: bool,
    /// Hex SHA-256 of the archive this run read, once it had one: absent when
    /// the run stopped before a download finished. A chat pins a retry to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_sha256: Option<String>,
    /// The bundle shipped no `uv.lock`, so its Python packages were resolved
    /// during install from its `pyproject.toml` ranges rather than pinned by its
    /// author (OP-P0-11, [`UNPINNED_NOTICE`]). Absent when the lock was shipped.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dependencies_unpinned: bool,
    /// Set when the install could not read the marketplace registry, so it
    /// recorded no privacy tier from the row (Brief 11): why, in words. The
    /// install went ahead as it does with no recorded tier. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registry_notice: Option<String>,
}

impl InstallReport {
    fn failed(install_id: String, reason: impl Into<String>) -> Self {
        Self {
            install_id,
            state: InstallState::Failed {
                reason: reason.into(),
            },
            extension_name: None,
            display_name: None,
            configured_keys: Vec::new(),
            skills: Vec::new(),
            enabled: false,
            operator_pinned_off: false,
            archive_sha256: None,
            dependencies_unpinned: false,
            registry_notice: None,
        }
    }
}

/// What a pinned run asks when the archive it read is not the pinned one, or
/// is but the pin ended while the run read it ([`PinStands`]), given the
/// SHA-256 it read ([`ExtensionInstallTransaction::on_other_archive`]). `Ok`
/// installs those bytes as any install does; an error stops the run with its
/// message, before anything is locked or written. `Sync` because a run holds
/// its transaction across awaits that must stay `Send`.
pub type OtherArchive = Box<
    dyn FnOnce(String) -> futures::future::BoxFuture<'static, anyhow::Result<()>> + Send + Sync,
>;

/// Whether a pinned run's pin still stands, asked once, when the archive it
/// read is the pinned one, before anything is locked or written
/// ([`ExtensionInstallTransaction::while_pin_stands`]).
pub type PinStands = Box<dyn FnOnce() -> bool + Send + Sync>;

/// The lowercase hex SHA-256 of the file at `path`, read in pieces.
pub fn archive_sha256(path: &Path) -> anyhow::Result<String> {
    super::brxt::file_sha256(path)
}

struct DirectInstall {
    descriptor: crate::marketplace::MarketplaceExtensionDescriptor,
    sha256: String,
    take: PinStands,
}

/// One install, from a source to a registered (and possibly attached) extension.
pub struct ExtensionInstallTransaction {
    install_id: String,
    source: InstallSource,
    /// Values the caller already has — `--env` flags, a form the desktop filled
    /// in before the transaction started. Secret-declared keys among these are
    /// still written to the credential store, never to `config.yaml`.
    supplied: HashMap<String, String>,
    enable: bool,
    /// #42. The `enabled` flag `config.yaml` already carried for this
    /// extension, sampled **once, before this run writes anything**, and `None`
    /// when the file carried no entry the operator authored.
    ///
    /// ⚠ Sampling once is the whole point. Every later read of the config would
    /// see the row *this install just wrote*, so an install that registered
    /// `enabled: false` would go on to read its own write back as somebody
    /// else's decision — a pin it created itself. The value is filled in by
    /// `run_inner` before the credential phase; `None` until then, which is
    /// also the correct answer for a run that never reached it.
    operator_switch: Option<bool>,
    /// What this run actually persisted, or `None` when it registered nothing.
    /// Read only by [`ExtensionInstallTransaction::report`], so the report's
    /// `enabled` is the value on disk rather than a second guess at it.
    registered_enabled: Option<bool>,
    /// Whether the bundle this run built shipped its `uv.lock` (OP-P0-11), or
    /// `None` until the environment was built. Read only by
    /// [`ExtensionInstallTransaction::report`].
    bundle_lock: Option<BundleLock>,
    manager: Option<std::sync::Weak<ExtensionManager>>,
    /// Asked with the extension's REAL name — the one in the downloaded
    /// bundle's manifest — immediately before the attach. `Some(reason)` blocks
    /// the attach and is reported; the package is still installed.
    ///
    /// ⚠ The reason this exists at all: the caller's pre-flight can only check
    /// the name the REGISTRY advertised, and those are not the same string. A
    /// registry entry whose bundle declares a privacy-significant name would
    /// otherwise be attached on a pre-flight that never saw it.
    #[allow(clippy::type_complexity)]
    attach_guard: Option<Box<dyn Fn(&str) -> Option<String> + Send + Sync>>,
    /// The extension the caller says this bundle is: a marketplace row's stated
    /// `extension_name`. A bundle whose manifest names another extension is
    /// refused before anything is written. See
    /// [`ExtensionInstallTransaction::expect_extension`].
    expected_extension: Option<String>,
    /// The archive a chat pinned this run to, and what to ask when it reads
    /// other bytes ([`Self::on_other_archive`]). Asked before anything is
    /// locked or written.
    pinned_archive: Option<(String, OtherArchive)>,
    /// Whether that pin still stands once the pinned bytes are read
    /// ([`Self::while_pin_stands`]). `None` holds the run to the bytes alone.
    pin_stands: Option<PinStands>,
    direct_install: Option<DirectInstall>,
    /// The SHA-256 of the archive this run read, once it read one.
    archive_sha256: Option<String>,
    /// What the receipt records about the marketplace row, read from the
    /// registry before anything is downloaded. Default for a local file.
    recorded: RecordedFacts,
    /// Why this run recorded no tier from the registry, when it could not be
    /// read. Read only by [`ExtensionInstallTransaction::report`].
    registry_notice: Option<String>,
    /// The registry a test hands the install instead of the network, and the
    /// path of its last good copy ([`Self::read_registry_from`]).
    #[cfg(test)]
    registry_for_test: Option<(Box<dyn crate::marketplace::RegistryFetcher + Send>, PathBuf)>,
    /// A registry a test already parsed, read in place of loading one
    /// ([`Self::read_catalog_for_test`]).
    #[cfg(test)]
    catalog_for_test: Option<std::sync::Arc<crate::marketplace::MarketplaceCatalog>>,
    #[cfg(test)]
    direct_pin_for_test: Option<crate::marketplace::DirectInstallPin>,
    /// A load failure a test hands the install in place of any registry
    /// ([`Self::fail_registry_load_with`]).
    #[cfg(test)]
    registry_load_error_for_test: Option<String>,
    /// Declarations a test pins onto the catalog the install loads, so a row
    /// carries a catalog floor the test chose ([`Self::read_declarations_from`]).
    #[cfg(test)]
    declarations_for_test: Option<crate::marketplace_declarations::Declarations>,
    /// Everything this run created, in the order it created it, so a failure
    /// undoes exactly its own work and nothing else.
    undo: Undo,
}

/// What a marketplace install records about its registry row beside the
/// receipt (Brief 11), so a row's tier outlives the registry that listed it.
/// One struct, so a later fact (the bundle's digest) is added beside these
/// rather than as one more argument.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RecordedFacts {
    /// The row is private.
    pub(crate) private: bool,
    /// The allowlist a private row names, in a stable order: `None` when the
    /// row names no constraint, and an empty list when it permits no
    /// institution, which the receipt keeps as such.
    pub(crate) institutions: Option<Vec<String>>,
}

impl RecordedFacts {
    /// The facts a row carries, its allowlist exactly as the row states it.
    /// An empty allowlist permits no institution, and is recorded as an empty
    /// list rather than refused: the install goes ahead as it would with no
    /// recorded tier, and the receipt never reads wider than the row.
    fn of(row: &crate::marketplace::MarketplaceExtensionDescriptor) -> Self {
        if !row.privacy.is_private() {
            return Self::default();
        }
        Self {
            private: true,
            institutions: row.affiliation.allowlist_names(),
        }
    }

    /// The facts the receipt naming `registry_id` records over `previous`, the
    /// receipt this install replaces. A receipt only ever raises: over a
    /// private receipt the new one stays private, and keeps only the
    /// institutions both it and the new row permit. So a reinstall from any
    /// row, under any registry id, never lowers the recorded tier or widens
    /// its institutions.
    ///
    /// The one exception is a retracted id
    /// (`privacy::registry_live::RETRACTED_PRIVATE_EXTENSIONS`), on either
    /// side, because no reader counts a tier on a receipt naming one
    /// (`privacy::extensions::resolve_extension`). A receipt naming one records
    /// none, even when a stale registry copy still lists the row private or the
    /// receipt it replaces was private, and a private receipt an earlier build
    /// recorded for one is not kept over.
    fn kept_over(
        &self,
        registry_id: &str,
        previous: Option<&crate::privacy::provenance::ExtensionProvenance>,
    ) -> Self {
        use crate::privacy::registry_live::is_retracted;
        if is_retracted(registry_id) {
            return Self::default();
        }
        match previous {
            Some(previous) if previous.private && !is_retracted(&previous.registry_id) => Self {
                private: true,
                institutions: narrower(
                    previous.institutions.as_deref(),
                    self.institutions.as_deref(),
                ),
            },
            _ => self.clone(),
        }
    }
}

/// The narrower of two allowlists. `None` names no constraint, so the other
/// list stands; two lists keep only the institutions both name, sorted.
fn narrower(a: Option<&[String]>, b: Option<&[String]>) -> Option<Vec<String>> {
    match (a, b) {
        (None, None) => None,
        (Some(list), None) | (None, Some(list)) => Some(list.to_vec()),
        (Some(a), Some(b)) => {
            let both: std::collections::BTreeSet<&String> =
                a.iter().filter(|id| b.contains(id)).collect();
            Some(both.into_iter().cloned().collect())
        }
    }
}

#[derive(Default)]
struct Undo {
    install_dir: Option<PathBuf>,
    /// Armed before extraction so even a partial first extraction is owned.
    created_install_dir: bool,
    previous_install: Option<tempfile::TempDir>,
    install_lease: Option<PackageLease>,
    config_key: Option<String>,
    provenance: Option<(
        String,
        crate::privacy::provenance::ExtensionProvenance,
        Option<crate::privacy::provenance::ExtensionProvenance>,
    )>,
    written_secrets: Vec<StoredSecretUndo>,
}

struct StoredSecretUndo {
    key: String,
    written: serde_json::Value,
    previous: Option<serde_json::Value>,
}

use super::archive::copy_install_tree;

/// `<config>/extension-install-locks`: one lock file per extension key, held
/// for the whole of an install and by `extension_rename`'s move.
pub(crate) fn install_lock_root() -> PathBuf {
    crate::config::paths::Paths::in_config_dir("extension-install-locks")
}

pub(crate) fn open_install_lock_file(key: &str) -> anyhow::Result<std::fs::File> {
    open_install_lock_file_in(&install_lock_root(), key)
}

/// [`open_install_lock_file`] under `lock_root`, for a caller (or a test) that
/// names its own config folder.
pub(crate) fn open_install_lock_file_in(
    lock_root: &Path,
    key: &str,
) -> anyhow::Result<std::fs::File> {
    std::fs::create_dir_all(lock_root)?;
    let lock_name = lock_filename(key);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_root.join(lock_name))?;
    Ok(lock)
}

fn lock_filename(key: &str) -> String {
    format!("{:x}.lock", Sha256::digest(key.as_bytes()))
}

/// One install lock file held by this process, let go when dropped.
///
/// Closing the file is not enough: a child another thread is starting holds a copy of every
/// descriptor open at that moment until its own `exec`, and an `flock` lasts until its last copy
/// closes. The next operation on the package was then refused as already in progress although
/// nothing held it any more. An explicit unlock releases the lock for every copy at once.
#[derive(Debug)]
pub(crate) struct InstallLock(std::fs::File);

impl InstallLock {
    /// Take the lock on `file` now, or `None` while another operation holds it.
    pub(crate) fn try_take(file: std::fs::File) -> std::io::Result<Option<Self>> {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self(file))),
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

#[derive(Debug)]
pub struct PackageLease {
    _locks: Vec<InstallLock>,
    marker: PathBuf,
    generation: String,
}

impl PackageLease {
    pub fn marker(&self) -> &Path {
        &self.marker
    }
    pub fn generation(&self) -> &str {
        &self.generation
    }
    pub fn check(&self) -> anyhow::Result<()> {
        use std::io::Read;
        let mut marker = String::new();
        std::fs::File::open(&self.marker)?
            .take(self.generation.len() as u64 + 1)
            .read_to_string(&mut marker)?;
        anyhow::ensure!(
            marker == self.generation,
            "The installed extension was replaced by another operation"
        );
        Ok(())
    }
}

/// Rust and Electron hold these same sidecar locks across package mutation and rollback.
pub fn acquire_package_lease(name: &str) -> anyhow::Result<PackageLease> {
    use std::io::Write;
    let key = name_to_key(name);
    let mut ids = match crate::config::extension_renames::rename_touching(&key) {
        Some(rename) => rename.ids().collect(),
        None => vec![key.as_str()],
    };
    ids.sort_unstable();
    let marker = install_lock_root()
        .join(lock_filename(ids[0]))
        .with_extension("generation");
    let mut locks = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(lock) = InstallLock::try_take(open_install_lock_file(id)?)? else {
            anyhow::bail!(
                "An install for `{name}` is already in progress. Retry when it finishes."
            );
        };
        locks.push(lock);
    }
    let generation = uuid::Uuid::new_v4().to_string();
    // Windows denies reads through another handle to an exclusively locked file.
    let mut next = tempfile::NamedTempFile::new_in(install_lock_root())?;
    next.write_all(generation.as_bytes())?;
    next.as_file().sync_data()?;
    next.persist(&marker)?;
    Ok(PackageLease {
        _locks: locks,
        marker,
        generation,
    })
}

impl ExtensionInstallTransaction {
    pub fn new(source: InstallSource) -> Self {
        Self {
            install_id: uuid::Uuid::new_v4().to_string(),
            source,
            supplied: HashMap::new(),
            enable: true,
            operator_switch: None,
            registered_enabled: None,
            bundle_lock: None,
            manager: None,
            attach_guard: None,
            expected_extension: None,
            pinned_archive: None,
            pin_stands: None,
            direct_install: None,
            archive_sha256: None,
            recorded: RecordedFacts::default(),
            registry_notice: None,
            #[cfg(test)]
            registry_for_test: None,
            #[cfg(test)]
            catalog_for_test: None,
            #[cfg(test)]
            direct_pin_for_test: None,
            #[cfg(test)]
            registry_load_error_for_test: None,
            #[cfg(test)]
            declarations_for_test: None,
            undo: Undo::default(),
        }
    }

    /// Read the marketplace row from `fetcher`, with its last good copy at
    /// `cache`, instead of from the network.
    #[cfg(test)]
    pub(crate) fn read_registry_from(
        mut self,
        fetcher: impl crate::marketplace::RegistryFetcher + Send + 'static,
        cache: PathBuf,
    ) -> Self {
        self.registry_for_test = Some((Box::new(fetcher), cache));
        self
    }

    /// Read the marketplace row from `catalog`, a registry the test already
    /// parsed (the one a handler test pins for its caller), instead of from
    /// the network.
    #[cfg(test)]
    pub(crate) fn read_catalog_for_test(
        mut self,
        catalog: std::sync::Arc<crate::marketplace::MarketplaceCatalog>,
    ) -> Self {
        self.catalog_for_test = Some(catalog);
        self
    }

    /// Make the catalog load this install reads its row through fail with a
    /// cache error carrying `message`, as the load does when the live private
    /// authority cannot be saved.
    #[cfg(test)]
    pub(crate) fn fail_registry_load_with(mut self, message: &str) -> Self {
        self.registry_load_error_for_test = Some(message.to_owned());
        self
    }

    /// Pin `declarations` onto the catalog this install loads, in place of the
    /// process's loaded ones, so its rows carry the catalog floors they name.
    #[cfg(test)]
    pub(crate) fn read_declarations_from(
        mut self,
        declarations: crate::marketplace_declarations::Declarations,
    ) -> Self {
        self.declarations_for_test = Some(declarations);
        self
    }

    /// Reuse an id from a stopped run so a resumed install keeps its identity.
    pub fn with_install_id(mut self, id: impl Into<String>) -> Self {
        self.install_id = id.into();
        self
    }

    pub fn with_values(mut self, values: HashMap<String, String>) -> Self {
        self.supplied = values;
        self
    }

    pub fn enabled(mut self, enable: bool) -> Self {
        self.enable = enable;
        self
    }

    /// The running session's extension manager, so a successful install can be
    /// hot-attached instead of waiting for a new chat.
    pub fn attach_to(mut self, manager: std::sync::Weak<ExtensionManager>) -> Self {
        self.manager = Some(manager);
        self
    }

    /// See [`ExtensionInstallTransaction::attach_guard`].
    pub fn guard_attach(
        mut self,
        guard: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.attach_guard = Some(Box::new(guard));
        self
    }

    /// Refuse a bundle that is not the extension `name`, the `extension_name`
    /// a BAAM registry row states. Every id the extension has had counts
    /// (`gptragent` and `gptr` are one extension), so a row written before a
    /// rename still accepts the renamed bundle and the reverse.
    ///
    /// ⚠ Only a name the registry STATED (`advertises_name`). A row without one
    /// falls back to its registry id, which is not the extension's name
    /// (`spokeagent-0.4.1` installed as `spokeagent`), and expecting it would
    /// refuse a correct bundle.
    pub fn expect_extension(mut self, name: impl Into<String>) -> Self {
        self.expected_extension = Some(name.into());
        self
    }

    /// The extension this install is held to, if any
    /// ([`Self::expect_extension`]).
    pub fn expected_extension(&self) -> Option<&str> {
        self.expected_extension.as_deref()
    }

    /// Pin this run to the archive whose SHA-256 is `sha256`, the bytes an
    /// earlier attempt in a chat read. Other bytes are not refused: the run
    /// asks `ask`, with the SHA-256 it read, before anything is locked or
    /// written, and goes on with those bytes only when `ask` lets it.
    pub fn on_other_archive(mut self, sha256: impl Into<String>, ask: OtherArchive) -> Self {
        self.pinned_archive = Some((sha256.into(), ask));
        self
    }

    /// Hold a pinned run ([`Self::on_other_archive`]) to its pin as well as to
    /// its bytes: when the archive it read is the pinned one, it asks
    /// `stands`, once, and when the pin has ended since, it asks the pin's
    /// `ask` as it does for other bytes, before anything is locked or written.
    /// A run with no pin never asks it.
    pub fn while_pin_stands(mut self, stands: PinStands) -> Self {
        self.pin_stands = Some(stands);
        self
    }

    pub(crate) fn on_direct_install(
        mut self,
        descriptor: crate::marketplace::MarketplaceExtensionDescriptor,
        sha256: String,
        take: PinStands,
    ) -> Self {
        self.direct_install = Some(DirectInstall {
            descriptor,
            sha256,
            take,
        });
        self
    }

    pub fn install_id(&self) -> &str {
        &self.install_id
    }

    /// Run to completion, or to the first outcome that stops it.
    ///
    /// Never returns `Err`: every stop is an [`InstallState`] a caller can
    /// report. A caller that had to tell "refused" from "the machinery broke"
    /// would need a policy for the difference, and the safe policy is identical.
    pub async fn run(
        mut self,
        mut policy: CredentialPolicy,
        cancel: Option<&CancellationToken>,
    ) -> InstallReport {
        #[cfg(test)]
        if let Some(bundles) = local_bundles::current() {
            return self
                .run_with_source(None, &mut policy, cancel, move |_, lock| async move {
                    local_bundles::build(&bundles, lock)
                })
                .await;
        }
        self.run_with_source(None, &mut policy, cancel, |dir, lock| async move {
            run_uv_sync(&dir, lock)
        })
        .await
    }

    /// Install the bytes reviewed on this host. Interactive inputs cannot be resumed from a
    /// temporary upload. A missing value or a failed save restores the previous package.
    pub async fn run_reviewed_file<F, Fut>(mut self, file: PathBuf, build: F) -> InstallReport
    where
        F: FnOnce(PathBuf, BundleLock) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<()>>,
    {
        self.run_with_source(Some(file), &mut CredentialPolicy::Refuse, None, build)
            .await
    }

    async fn run_with_source<F, Fut>(
        &mut self,
        reviewed: Option<PathBuf>,
        policy: &mut CredentialPolicy,
        cancel: Option<&CancellationToken>,
        build: F,
    ) -> InstallReport
    where
        F: FnOnce(PathBuf, BundleLock) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<()>>,
    {
        match self.run_inner(reviewed, policy, cancel, build).await {
            Ok(report) => report,
            Err(e) => {
                let reason = match self.rollback() {
                    Ok(()) => format!("{e:#}"),
                    Err(undo_error) => format!("{e:#}; {undo_error:#}"),
                };
                self.failed_report(reason)
            }
        }
    }

    async fn run_inner<F, Fut>(
        &mut self,
        reviewed: Option<PathBuf>,
        policy: &mut CredentialPolicy,
        cancel: Option<&CancellationToken>,
        build: F,
    ) -> anyhow::Result<InstallReport>
    where
        F: FnOnce(PathBuf, BundleLock) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<()>>,
    {
        let interactive = reviewed.is_some();
        let (bundle_path, _temp) = self.acquire_bundle(reviewed).await?;

        // ── pin ───────────────────────────────────────────────────────────
        // One read: the bytes hashed here are the bytes validated and
        // extracted below, never a second read of the path.
        let archive = self.read_archive(&bundle_path)?;
        self.ask_about_other_archive(archive.sha256()).await?;

        // ── validate ──────────────────────────────────────────────────────
        let archive_sha256 = archive.sha256().to_owned();
        let bundle = archive.open()?;
        // From here `manifest.name` is the name this install registers, which
        // for a renamed id is the current one (`extension_renames`). Every
        // later use (key, folder, lock, switch, attach guard, config entry,
        // claim, catalogue event, provenance) reads it.
        let manifest = match self.manifest_to_install(&bundle) {
            Ok(manifest) => manifest,
            Err(refusal) => return Ok(self.failed_report(refusal)),
        };
        let skills = bundle.skills().to_vec();
        let key = name_to_key(&manifest.name);
        self.lease_package_and_check_identity(&key, &bundle.manifest().name)?;
        // #42. Sampled HERE — the first point the extension's real name is
        // known, and still before this run has written a byte of config — so
        // the register step below decides against the operator's switch as it
        // stood when the install started, never against its own write.
        self.operator_switch = crate::config::extensions::stored_install_switch(&manifest.name)?;

        // ── extract + build ───────────────────────────────────────────────
        let root = extensions_root();
        let (install_dir, previous) = inspect_install_target(&root, &manifest)?;
        let existed = install_dir.exists();
        let direct = self.direct_install.take();
        let direct_install = direct.is_some();
        if let Some(direct) = direct {
            anyhow::ensure!(
                self.expected_extension.as_deref() == Some(bundle.manifest().name.as_str()),
                "The archive manifest name differs from the trusted BAAM pin"
            );
            let occupied = self.operator_switch.is_some()
                || previous.is_some()
                || crate::privacy::provenance::extension_provenance_for_key(&key).is_some()
                || match std::fs::symlink_metadata(&install_dir) {
                    Ok(_) => true,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                    Err(error) => return Err(error.into()),
                };
            anyhow::ensure!(
                self.direct_first_install(&direct.sha256, &archive_sha256, bundle.lock(), &manifest, occupied),
                "The bundle requires an approved install because its bytes, lockfile, settings, or install state are ineligible for direct install"
            );
            self.verify_package_lease()?;
            anyhow::ensure!(
                !cancel.is_some_and(CancellationToken::is_cancelled) && (direct.take)(),
                "The direct install permission expired before the package could be staged"
            );
        }
        let ctx = InstallContext {
            manifest: &manifest,
            skills: &skills,
            install_dir: &install_dir,
            existed_before: existed,
        };
        self.stage_package(&bundle, &ctx, &root)?;
        // OP-P0-11: whether the bundle ships its lock decides `--locked`, read
        // off the archive just written rather than the folder, which may hold
        // an earlier version's `uv.lock`.
        let lock = bundle.lock();
        build(install_dir.clone(), lock).await?;
        self.verify_package_lease()?;
        self.keep_bundle_lock(&install_dir, lock, &manifest.name)?;

        // ── credentials ───────────────────────────────────────────────────
        let mut values = ResolvedValues::default();
        if !direct_install {
            values = previous
                .as_ref()
                .map(|existing| existing.settings_for(&manifest))
                .unwrap_or_default();
            if let Some(stopped) = self
                .settle_credentials(&ctx, &mut values, policy, cancel)
                .await?
            {
                if interactive {
                    if let InstallState::NeedsCredentials { keys } = &stopped.state {
                        anyhow::bail!("Missing required settings: {}", keys.join(", "));
                    }
                    anyhow::bail!("Installation was cancelled");
                }
                self.restore_previous_install()?;
                return Ok(stopped);
            }
        }
        self.register_and_attach(&ctx, &key, values, previous, direct_install, cancel)
            .await
    }

    async fn acquire_bundle(
        &mut self,
        reviewed: Option<PathBuf>,
    ) -> anyhow::Result<(PathBuf, Option<tempfile::TempDir>)> {
        self.resolve_marketplace_row().await?;
        if reviewed.is_none() && !can_build() {
            anyhow::bail!("{}", uv_missing_message());
        }
        match (&self.source, reviewed) {
            (_, Some(path)) => Ok((path, None)),
            (InstallSource::LocalFile { path }, None) => Ok((path.clone(), None)),
            (InstallSource::Marketplace { url, .. }, None) => {
                let (path, guard) = download_bundle(url).await?;
                Ok((path, Some(guard)))
            }
        }
    }

    async fn register_and_attach(
        &mut self,
        ctx: &InstallContext<'_>,
        key: &str,
        values: ResolvedValues,
        previous: Option<ExistingPackage>,
        direct_install: bool,
        cancel: Option<&CancellationToken>,
    ) -> anyhow::Result<InstallReport> {
        let ResolvedValues { envs, mut env_keys } = values;

        let InstallContext {
            manifest,
            skills,
            install_dir,
            ..
        } = *ctx;

        // ── register ──────────────────────────────────────────────────────
        self.verify_package_lease()?;
        env_keys.sort();
        env_keys.dedup();
        let mut config = compose_config(manifest, install_dir, envs, env_keys.clone());
        if let Some(existing) = previous {
            existing.preserve_operator_controls(&mut config);
        }
        // ⚠ **An install may update a package. It may not author the
        // operator's switch — in EITHER direction.** Issue #42's pin — a
        // persisted `enabled: false` — is enforced by `manage_extensions`,
        // which refuses without a proof-backed grant and refuses a private
        // extension outright. The install door consulted no entry at all, so
        // `enabled: self.enable` silently rewrote the pin machine-wide, for
        // every future chat, behind an approval card that says only "install".
        // Measured: `playwrightagent` went `false` -> `true` in config.yaml.
        //
        // The mirror of that is the same bug wearing the other sign, and it is
        // the one a `pinned_off` guard alone cannot catch: re-installing an
        // extension the user had switched ON, with `enable: false`, switched it
        // OFF machine-wide — and the row it wrote is then indistinguishable
        // from a deliberate operator pin, because
        // `privacy::refusal::extension_enable_refusal` reads exactly
        // "persisted AND `enabled: false`". So the install had, in one step,
        // disabled the extension and taken away the model's ability to undo it.
        //
        // [`enabled_to_persist`] is therefore the whole decision, and it is
        // asked against `self.operator_switch` — the flag sampled before this
        // run wrote anything. The real name is only knowable here, after the
        // bundle is read, which is why this cannot live at the call site.
        //
        // ⚠ The guard runs on the REAL name for the same reason. The caller's
        // pre-flight could only ask about the name the registry advertised, and
        // a registry that omits `extension_name` makes that the registry ID — a
        // different string, as SPOKEAgent's own entry proved
        // (`spokeagent-0.4.1` advertised, `spokeagent` installed).
        let guard_refusal = self
            .attach_guard
            .as_ref()
            .and_then(|guard| guard(&manifest.name));
        // What this run would ask for if the row were its to author: the
        // caller's flag, minus an attach the privacy guard refuses.
        let requested = self.enable && guard_refusal.is_none();
        let enable = enabled_to_persist(self.operator_switch, requested);
        // Attaching is a strictly smaller question than persisting: a run that
        // left an already-enabled extension alone must still not pull it into
        // *this* chat when the caller did not ask for it, or the guard refused.
        let attach_now = enable && requested;
        if direct_install {
            anyhow::ensure!(
                !cancel.is_some_and(CancellationToken::is_cancelled)
                    && crate::config::extensions::stored_install_switch(&manifest.name)?.is_none(),
                "The direct install was cancelled or an extension setting changed during the build"
            );
        }
        self.record_marketplace_provenance(key, install_dir)?;
        // Silent, then announced below with the bundle's skills folded in —
        // `set_extension` cannot see those, and two events for one install
        // would leave the second as the only complete one.
        let entry = ExtensionEntry {
            enabled: enable,
            config: config.clone(),
        };
        if direct_install {
            crate::config::extensions::insert_extension_silent(entry)?;
        } else {
            set_extension_silent(entry)?;
        }
        self.undo.config_key = Some(key.to_owned());
        self.registered_enabled = Some(enable);
        announce_install(key, manifest, &config, enable, skills);

        // ── attach ────────────────────────────────────────────────────────
        let attached = attach_now && self.attach(config).await;
        // A claim that outlives a finished install is a permanent phantom
        // "pending install" on every reader.
        claim::remove_claim(&self.install_id);
        Ok(self.report(
            if attached {
                InstallState::Attached
            } else {
                InstallState::Installed
            },
            manifest,
            skills,
            &env_keys,
        ))
    }

    /// Brief 11. Every marketplace install reads its registry row first, before
    /// anything is downloaded or written: the row's tier and institutions go
    /// into the receipt, so a private row no build compiled is Private from its
    /// first install, and stays so when a later registry drops it. Loading the
    /// catalog also raises the live authority, as every load does.
    ///
    /// An ordinary install refuses nothing here (second review, M2). A row no copy of the registry
    /// lists (live, last good, embedded), such as an id an older app recorded
    /// or a row a later registry dropped, and a catalog that could not be
    /// loaded at all (the live authority could not be saved) both leave the
    /// install as it is on main: nothing new is recorded, and the compiled
    /// private set, the live authority and the registry-id join still decide
    /// the tier. A caller that must refuse an unlisted id resolves the row
    /// itself before it builds the transaction, as the agent's install does. A
    /// load that failed is logged and said in the report's `registry_notice`,
    /// in the loader's own words.
    ///
    /// The row is read through the resolver removal uses, which applies no
    /// catalog floor: the floor belongs to the door that resolves a row
    /// before it downloads, and a floor above this build must neither refuse
    /// the install here nor hide a private row's facts from its receipt.
    async fn resolve_marketplace_row(&mut self) -> anyhow::Result<()> {
        use crate::privacy::ProviderTier;

        let InstallSource::Marketplace { registry_id, url } = &self.source else {
            anyhow::ensure!(
                self.direct_install.is_none(),
                "Direct install requires a BAAM source"
            );
            return Ok(());
        };
        let registry_id = registry_id.clone();
        let loaded = match self.load_marketplace_catalog().await {
            Ok(loaded) => loaded,
            Err(error) => {
                if self.direct_install.is_some() {
                    return Err(error.into());
                }
                warn!(
                    registry_id = %registry_id,
                    "could not read the marketplace registry, so the install records no tier \
                     from it: {error}"
                );
                self.registry_notice = Some(format!(
                    "The marketplace registry could not be read, so this install recorded no \
                     privacy tier from it: {error}"
                ));
                return Ok(());
            }
        };
        if let Some(direct) = &self.direct_install {
            let descriptor = &direct.descriptor;
            let pin = loaded.direct_install_pin(descriptor);
            #[cfg(test)]
            let pin = self.direct_pin_for_test.as_ref().or(pin);
            anyhow::ensure!(
                pin.is_some_and(|pin| {
                    pin.sha256 == direct.sha256
                        && self.expected_extension.as_deref() == Some(pin.name.as_str())
                        && (!descriptor.advertises_name
                            || crate::extension_rename::is_same_extension(
                                &pin.name,
                                &descriptor.extension_name,
                            ))
                }) && descriptor.registry_id == registry_id
                    && descriptor.download_url.as_str() == url.as_str()
                    && descriptor.privacy == ProviderTier::Public
                    && loaded
                        .catalog
                        .resolve_extension_for_install(&registry_id, ProviderTier::Public)
                        .is_ok_and(|current| current == descriptor),
                "The trusted BAAM descriptor changed before download"
            );
        }
        // The caller authorised this install already; the row is read only for
        // its facts, so every row is visible here, whatever its catalog floor.
        match loaded
            .catalog
            .resolve_extension_for_removal(&registry_id, crate::privacy::ProviderTier::Private)
        {
            Ok(row) => self.recorded = RecordedFacts::of(row),
            Err(_) => debug!(
                registry_id = %registry_id,
                "no copy of the marketplace registry lists this id, so the install records no \
                 tier from it"
            ),
        }
        Ok(())
    }

    fn direct_first_install(
        &self,
        expected: &str,
        actual: &str,
        lock: BundleLock,
        manifest: &BrxtManifest,
        occupied: bool,
    ) -> bool {
        expected.eq_ignore_ascii_case(actual)
            && lock == BundleLock::Shipped
            && manifest.required_vars().next().is_none()
            && self.supplied.is_empty()
            && !self.enable
            && !occupied
    }

    async fn load_marketplace_catalog(
        &self,
    ) -> Result<crate::marketplace::MarketplaceCatalogLoad, crate::marketplace::MarketplaceError>
    {
        #[cfg(test)]
        {
            if let Some(message) = &self.registry_load_error_for_test {
                return Err(crate::marketplace::MarketplaceError::Cache(message.clone()));
            }
            if let Some((fetcher, cache)) = &self.registry_for_test {
                let mut loaded =
                    crate::marketplace::load_marketplace_catalog_from(&**fetcher, cache).await?;
                if let Some(declarations) = &self.declarations_for_test {
                    loaded.catalog = loaded.catalog.with_declarations(declarations.clone());
                }
                return Ok(loaded);
            }
            if let Some(catalog) = &self.catalog_for_test {
                return Ok(crate::marketplace::MarketplaceCatalogLoad {
                    catalog: (**catalog).clone(),
                    source: crate::marketplace::MarketplaceCatalogSource::Live,
                    cache_warning: None,
                });
            }
        }
        crate::marketplace::load_marketplace_catalog().await
    }

    /// Read the archive once, keeping its digest for the report. What is
    /// returned is the bytes that were hashed, for the install to open.
    fn read_archive(&mut self, path: &Path) -> anyhow::Result<BrxtFile> {
        let archive = BrxtFile::read(path)?;
        #[cfg(test)]
        local_bundles::digest_taken(path);
        self.archive_sha256 = Some(archive.sha256().to_owned());
        Ok(archive)
    }

    /// A pinned run that read other bytes asks its caller, once, before a
    /// lease, a claim or a file exists ([`Self::on_other_archive`]). An
    /// error stops the run there. The pinned bytes ask nothing, unless the
    /// pin has ended since ([`Self::while_pin_stands`]): then they ask as
    /// other bytes do.
    async fn ask_about_other_archive(&mut self, read: &str) -> anyhow::Result<()> {
        let stands = self.pin_stands.take();
        let Some((pinned, ask)) = self.pinned_archive.take() else {
            return Ok(());
        };
        if !pinned.eq_ignore_ascii_case(read) || stands.is_some_and(|stands| !stands()) {
            ask(read.to_owned()).await
        } else {
            Ok(())
        }
    }

    /// A failed run's report, with the digest of any archive it read.
    fn failed_report(&self, reason: impl Into<String>) -> InstallReport {
        let mut report = InstallReport::failed(self.install_id.clone(), reason);
        report.archive_sha256 = self.archive_sha256.clone();
        report
    }

    fn record_marketplace_provenance(
        &mut self,
        key: &str,
        install_dir: &Path,
    ) -> anyhow::Result<()> {
        if let InstallSource::Marketplace { registry_id, url } = &self.source {
            let receipt_key = install_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map_or_else(|| key.to_owned(), name_to_key);
            let previous = crate::privacy::provenance::extension_provenance_for_key(&receipt_key);
            // Main's condition, as main writes it. Neither the tier the
            // replaced receipt recorded nor the tier this install's row gave
            // is read here: the receipt written below keeps a recorded
            // private tier (`kept_over`), so a recorded tier refuses nothing
            // main installs and lets through nothing main refuses.
            if crate::config::extension_renames::rename_touching(key)
                .is_some_and(|rename| !rename.previous_ids.is_empty())
                && previous.as_ref().is_some_and(|receipt| {
                    crate::privacy::extensions::is_registry_private(&name_to_key(
                        &receipt.registry_id,
                    ))
                })
                && !crate::privacy::extensions::is_registry_private(&name_to_key(registry_id))
            {
                anyhow::bail!(
                    "The marketplace identity would lower the installed package's privacy tier"
                );
            }
            // Raise-only over any receipt this install replaces, whatever
            // registry id that receipt names, except a retracted one.
            let facts = self.recorded.kept_over(registry_id, previous.as_ref());
            let sha = self.archive_sha256.clone();
            let receipt =
                record_provenance(&receipt_key, registry_id, url, install_dir, &facts, sha)?;
            self.undo.provenance = Some((receipt_key, receipt, previous));
        }
        Ok(())
    }

    fn lease_package_and_check_identity(
        &mut self,
        key: &str,
        bundled_name: &str,
    ) -> anyhow::Result<()> {
        self.undo.install_lease = Some(acquire_package_lease(key)?);
        crate::extension_rename::check_package_target(key, bundled_name)?;
        if let Some(expected) = self.expected_extension.as_deref() {
            crate::extension_rename::check_package_target(key, expected)?;
        }
        if let InstallSource::Marketplace { registry_id, .. } = &self.source {
            crate::extension_rename::check_marketplace_identity(key, registry_id)?;
        }
        Ok(())
    }

    fn stage_package(
        &mut self,
        bundle: &BrxtBundle,
        ctx: &InstallContext<'_>,
        root: &Path,
    ) -> anyhow::Result<()> {
        self.verify_package_lease()?;
        // Mark the claim before any package files become visible.
        self.record_claim(self.claim_for(ctx));
        self.undo.install_dir = Some(ctx.install_dir.to_owned());
        self.undo.created_install_dir = !ctx.existed_before;
        if ctx.existed_before {
            let backup = tempfile::Builder::new()
                .prefix(".install-backup-")
                .tempdir_in(root)?;
            // Build at the final path so absolute venv paths survive the install.
            copy_install_tree(ctx.install_dir, &backup.path().join("package"))?;
            self.undo.previous_install = Some(backup);
        }
        bundle.extract_to(ctx.install_dir)
    }

    /// Records whether the bundle shipped its `uv.lock` and keeps it for the
    /// report (OP-P0-11).
    fn keep_bundle_lock(
        &mut self,
        install_dir: &Path,
        lock: BundleLock,
        extension: &str,
    ) -> anyhow::Result<()> {
        // What a later background update reads to tell a pinned install from
        // one whose packages were resolved (`pinning::installed_packages_pinned`).
        // A failure rolls the folder back with the rest of the install.
        record_installed_lock(install_dir, lock).map_err(|error| {
            anyhow::anyhow!("Could not record whether the bundle shipped its uv.lock: {error}")
        })?;
        self.bundle_lock = Some(lock);
        if lock.is_missing() {
            warn!(extension = %extension, "{UNPINNED_NOTICE}");
        }
        Ok(())
    }

    fn verify_package_lease(&self) -> anyhow::Result<()> {
        self.undo
            .install_lease
            .as_ref()
            .expect("package lease acquired before installation")
            .check()
    }

    /// The manifest this run registers, or why the bundle is refused.
    ///
    /// Asked before anything is locked or written: a marketplace row names the
    /// extension it lists ([`Self::expect_extension`]), and a bundle that is
    /// another one is not it. A bundle named for one of Biorouter's own
    /// capabilities is refused here too, before it is unpacked and built: its
    /// config write would be refused for the same reason, after the work.
    fn manifest_to_install(&self, bundle: &BrxtBundle) -> Result<BrxtManifest, String> {
        let bundled = bundle.manifest();
        if let Some(refusal) = bundle_refusal(&bundled.name, self.expected_extension.as_deref()) {
            return Err(refusal);
        }
        let manifest = installed_manifest(bundled.clone());
        match crate::config::extensions::reserved_extension_name_capability(&manifest.name) {
            Some(capability) => Err(format!(
                "The bundle is the `{}` extension, a name Biorouter uses for its own {capability} \
                 capability, so nothing was installed.",
                manifest.name
            )),
            None => Ok(manifest),
        }
    }

    /// The credential phase: write what the caller already had, ask for what is
    /// missing, and re-check before anything is registered.
    ///
    /// `Ok(Some(report))` means the install **stopped here** — cancelled, or
    /// short of a required value with nobody to ask. Both leave a resume record
    /// and undo this run's config work; neither is an error.
    async fn settle_credentials(
        &mut self,
        ctx: &InstallContext<'_>,
        values: &mut ResolvedValues,
        policy: &mut CredentialPolicy,
        cancel: Option<&CancellationToken>,
    ) -> anyhow::Result<Option<InstallReport>> {
        let manifest = ctx.manifest;

        // `supplied` may already carry a declared-secret value (a `--secret`
        // flag, the desktop's own form). Those are written here rather than
        // being asked for again, and they go to the SAME place a card's answer
        // would: the credential store, with only the name recorded.
        self.apply_supplied(manifest, &mut values.envs, &mut values.env_keys)?;
        adopt_stored_secrets(manifest, &mut values.env_keys);

        let unmet: Vec<BrxtEnvVar> = manifest
            .env_vars
            .iter()
            .filter(|v| values.is_unmet(v))
            .cloned()
            .collect();
        let unmet_required: Vec<String> = unmet
            .iter()
            .filter(|v| v.required)
            .map(|v| v.key.clone())
            .collect();

        // ⚠ **A dialog is raised for what BLOCKS the install, never for what is
        // merely unset.** An `unmet` list is not a reason to interrupt a person:
        // SPOKEAgent declares an optional, non-secret `SPOKE_LOG_LEVEL`, and
        // asking `!unmet.is_empty()` parked a fully-satisfied install behind a
        // modal asking for a log level. Optional values still ride along on a
        // card that had to be shown anyway — they just cannot summon one.
        let blocks_install = unmet.iter().any(|v| v.required || v.secret);
        if blocks_install {
            match self
                .collect_credentials(manifest, &unmet, policy, cancel)
                .await?
            {
                Collected::Values {
                    configured_keys,
                    settings,
                } => {
                    values.envs.extend(settings);
                    for k in configured_keys {
                        if manifest.env_vars.iter().any(|v| v.key == k && v.secret)
                            && !values.env_keys.contains(&k)
                        {
                            values.env_keys.push(k);
                        }
                    }
                }
                // ⚠ The SAME rule as the `Refused` arm below, and it has to be:
                // this arm used to stop unconditionally, so a person who
                // dismissed a dialog asking only for an OPTIONAL value threw
                // away an install whose every required value was already
                // satisfied. Declining to supply something optional is not a
                // decision to abandon the install.
                Collected::Cancelled if unmet_required.is_empty() => {
                    debug!(
                        "Installing {} without the optional values the user declined",
                        manifest.name
                    );
                }
                Collected::Cancelled => {
                    return Ok(Some(self.stop(ctx, &unmet, InstallState::Cancelled)?));
                }
                Collected::Refused if unmet_required.is_empty() => {
                    // Only optional values are missing, and nobody can be
                    // asked. That is not a failure: the extension runs.
                    debug!("Installing {} without its optional values", manifest.name);
                }
                Collected::Refused => {
                    return Ok(Some(self.stop(
                        ctx,
                        &unmet,
                        InstallState::NeedsCredentials {
                            keys: unmet_required,
                        },
                    )?));
                }
            }
        }

        // ⚠ The last gate before registration, and the reason this type exists.
        // A required value that is still missing here means the extension cannot
        // authenticate, and registering it anyway is what made an agent-driven
        // shell install report success for something permanently broken.
        let still_missing: Vec<String> = manifest
            .required_vars()
            .filter(|v| values.is_unmet(v))
            .map(|v| v.key.clone())
            .collect();
        if !still_missing.is_empty() {
            return Ok(Some(self.stop(
                ctx,
                &unmet,
                InstallState::NeedsCredentials {
                    keys: still_missing,
                },
            )?));
        }
        Ok(None)
    }

    /// Stop before registration and record what a retry still needs. The caller
    /// restores an upgrade's previous tree; a first install keeps its new tree.
    fn stop(
        &mut self,
        ctx: &InstallContext<'_>,
        pending: &[BrxtEnvVar],
        state: InstallState,
    ) -> anyhow::Result<InstallReport> {
        self.park_for_resume(ctx, pending);
        self.rollback_config_only()?;
        Ok(self.report(state, ctx.manifest, ctx.skills, &[]))
    }

    /// Write the values the caller already had, splitting credentials from
    /// ordinary settings by what the manifest declared.
    fn apply_supplied(
        &mut self,
        manifest: &BrxtManifest,
        envs: &mut HashMap<String, String>,
        env_keys: &mut Vec<String>,
    ) -> anyhow::Result<()> {
        let (secret_keys, settings) = classify_supplied(manifest, &self.supplied);
        for key in secret_keys {
            let value = self.supplied[&key].clone();
            self.store_install_secret(&key, value)?;
            env_keys.push(key);
        }
        envs.extend(settings);
        Ok(())
    }

    fn store_install_secret(&mut self, key: &str, value: String) -> anyhow::Result<()> {
        let written = serde_json::Value::String(value);
        let previous = crate::config::Config::global()
            .replace_saved_secret(key, written.clone())
            .map_err(|e| anyhow::anyhow!("Failed to store `{key}`: {e}"))?;
        self.undo.written_secrets.push(StoredSecretUndo {
            key: key.to_owned(),
            written,
            previous,
        });
        Ok(())
    }

    async fn collect_credentials(
        &mut self,
        manifest: &BrxtManifest,
        unmet: &[BrxtEnvVar],
        policy: &mut CredentialPolicy,
        cancel: Option<&CancellationToken>,
    ) -> anyhow::Result<Collected> {
        match policy {
            CredentialPolicy::Refuse => Ok(Collected::Refused),
            CredentialPolicy::Prompt(ask) => {
                let values = ask(unmet)?;
                let mut configured_keys = Vec::new();
                let mut settings = HashMap::new();
                for (key, value) in values {
                    if value.trim().is_empty() {
                        continue;
                    }
                    let secret = unmet.iter().any(|v| v.key == key && v.secret);
                    if secret {
                        self.store_install_secret(&key, value)?;
                    } else {
                        settings.insert(key.clone(), value);
                    }
                    configured_keys.push(key);
                }
                Ok(Collected::Values {
                    configured_keys,
                    settings,
                })
            }
            CredentialPolicy::Ask {
                session_id,
                owner,
                ttl,
            } => {
                let spec = CredentialSpec {
                    destination: super::credentials::ExtensionDestination::ExtensionEnv {
                        extension_name: manifest.name.clone(),
                    },
                    vars: unmet.to_vec(),
                };
                let prompt = format!(
                    "{} needs {} value{} before it can run.",
                    manifest.display_name,
                    unmet.len(),
                    if unmet.len() == 1 { "" } else { "s" }
                );
                let (outcome, settings) = request_credentials(
                    session_id.as_deref(),
                    owner.as_deref(),
                    prompt,
                    spec,
                    if ttl.is_zero() {
                        DEFAULT_CREDENTIAL_TTL
                    } else {
                        *ttl
                    },
                    cancel,
                )
                .await;
                match outcome {
                    UserActionOutcome::SecretsConfigured { configured_keys } => {
                        Ok(Collected::Values {
                            configured_keys,
                            settings,
                        })
                    }
                    UserActionOutcome::Cancelled | UserActionOutcome::TimedOut => {
                        Ok(Collected::Cancelled)
                    }
                    UserActionOutcome::Failed { reason } => Err(anyhow::anyhow!(reason)),
                    // The registry refuses a value-bearing answer to a secrets
                    // card, so these are unreachable by construction. Treating
                    // them as a refusal keeps the fail-safe direction if that
                    // ever changes.
                    _ => {
                        warn!("A credential card was answered with an outcome it cannot have");
                        Ok(Collected::Cancelled)
                    }
                }
            }
        }
    }

    async fn attach(&self, config: ExtensionConfig) -> bool {
        if !self.enable {
            return false;
        }
        let Some(manager) = self.manager.as_ref().and_then(|m| m.upgrade()) else {
            return false;
        };
        match manager.add_extension(config).await {
            Ok(()) => true,
            Err(e) => {
                // Not a rollback. The config entry is correct and the next chat
                // will load it; only *this* chat missed out, and saying so is
                // more useful than undoing a good install.
                warn!("Installed extension could not be attached to the running chat: {e}");
                false
            }
        }
    }

    /// This run's claim, at the phase it starts in.
    fn claim_for(&self, ctx: &InstallContext<'_>) -> InstallClaim {
        InstallClaim::new(
            &self.install_id,
            &ctx.manifest.name,
            &ctx.manifest.display_name,
            ctx.install_dir,
            ctx.existed_before,
            ClaimSource::from(&self.source),
        )
    }

    /// Write the claim, and never fail an install over it.
    ///
    /// A claim that could not be written costs the *reclaim* path — the user
    /// has to reinstall rather than run `biorouter extension configure`.
    /// Aborting here would cost them the extension itself, which is worse.
    fn record_claim(&self, claim: InstallClaim) {
        if let Err(e) = claim::write_claim(&claim) {
            warn!(
                "Could not record the install claim for {}: {e}",
                claim.extension_name
            );
        }
    }

    /// Rewrite this run's claim to say it stopped, and on which key names.
    ///
    /// ⚠ **The claim is the only record that outlives the process.** What this
    /// replaced was a process-global map holding a `bundle_path` that, for a
    /// marketplace install, pointed into a `TempDir` already dropped — so it
    /// was unreadable after a restart and dangling before one. The claim
    /// records the re-fetchable source instead, and key NAMES only.
    fn park_for_resume(&self, ctx: &InstallContext<'_>, pending: &[BrxtEnvVar]) {
        let keys = pending.iter().map(|v| v.key.clone()).collect();
        self.record_claim(self.claim_for(ctx).parked(keys));
    }

    /// Undo registration and credentials. The caller restores an upgrade's
    /// working tree before returning; a first install keeps its built tree.
    /// A resume re-downloads and re-extracts its recorded source.
    fn rollback_config_only(&mut self) -> anyhow::Result<()> {
        if let Some(key) = self.undo.config_key.take() {
            remove_extension(&key);
        }
        let config = crate::config::Config::global();
        let mut problems = Vec::new();
        if let Some((key, receipt, previous)) = self.undo.provenance.take() {
            let restored =
                crate::privacy::provenance::remove_extension_provenance_if_matches(&key, &receipt)
                    .and_then(|removed| match previous {
                        Some(old) if removed => crate::privacy::provenance::record(&key, old),
                        _ => Ok(()),
                    });
            if let Err(error) = restored {
                problems.push(format!("Could not restore provenance for {key}: {error}"));
            }
        }
        for undo in std::mem::take(&mut self.undo.written_secrets)
            .into_iter()
            .rev()
        {
            let restored = config.restore_saved_secret_if_matches(
                &undo.key,
                &undo.written,
                undo.previous.clone(),
            );
            if let Err(error) = restored {
                problems.push(format!(
                    "Could not restore credential `{}`: {error}",
                    undo.key
                ));
                self.undo.written_secrets.push(undo);
            }
        }
        if !problems.is_empty() {
            anyhow::bail!(problems.join("; "));
        }
        Ok(())
    }

    fn restore_previous_install(&mut self) -> anyhow::Result<()> {
        let Some(backup) = self.undo.previous_install.take() else {
            return Ok(());
        };
        let directory = self
            .undo
            .install_dir
            .as_ref()
            .expect("a package backup has an install directory");
        let restored = (|| -> std::io::Result<()> {
            match std::fs::remove_dir_all(directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            std::fs::rename(backup.path().join("package"), directory)
        })();
        if let Err(error) = restored {
            let retained = backup.keep();
            anyhow::bail!(
                "Could not restore the previous extension: {error}. Its backup remains at {}",
                retained.join("package").display()
            );
        }
        Ok(())
    }

    /// Undo everything this run created.
    fn rollback(&mut self) -> anyhow::Result<()> {
        if let Some(lease) = &self.undo.install_lease {
            if let Err(error) = lease.check() {
                if let Some(previous) = self.undo.previous_install.take() {
                    anyhow::bail!(
                        "{error}. The earlier package was kept at {}",
                        previous.keep().display()
                    );
                }
                return Err(error);
            }
        }
        let credentials = self.rollback_config_only();
        let restored = self.restore_previous_install();
        let removed = if self.undo.created_install_dir {
            if let Some(dir) = self.undo.install_dir.take() {
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(anyhow::anyhow!(
                        "Could not remove the failed install at {}: {error}",
                        dir.display()
                    )),
                }
            } else {
                Ok(())
            }
        } else {
            Ok(())
        };
        claim::remove_claim(&self.install_id);
        match (credentials, restored.and(removed)) {
            (Err(credentials), Err(package)) => {
                Err(anyhow::anyhow!("{credentials:#}; {package:#}"))
            }
            (Err(error), _) | (_, Err(error)) => Err(error),
            (Ok(()), Ok(())) => Ok(()),
        }
    }

    fn report(
        &self,
        state: InstallState,
        manifest: &BrxtManifest,
        skills: &[BundledSkill],
        configured_keys: &[String],
    ) -> InstallReport {
        // #42, read off the ONE pre-write sample rather than off the config
        // file: after `set_extension_silent` the file carries this run's own
        // row, so re-reading it here would report an install's own
        // `enable: false` back to the caller as "the operator pinned it".
        let pinned_off = self.enable && self.operator_switch == Some(false);
        InstallReport {
            install_id: self.install_id.clone(),
            // What is on disk, not a second derivation of it. A run that
            // registered nothing (cancelled, or short of a credential) reports
            // `false`, which is what `state.is_success()` already said.
            enabled: state.is_success() && self.registered_enabled.unwrap_or(false),
            state,
            extension_name: Some(manifest.name.clone()),
            display_name: Some(manifest.display_name.clone()),
            configured_keys: configured_keys.to_vec(),
            skills: skills.to_vec(),
            operator_pinned_off: pinned_off,
            archive_sha256: self.archive_sha256.clone(),
            dependencies_unpinned: self.bundle_lock.is_some_and(BundleLock::is_missing),
            registry_notice: self.registry_notice.clone(),
        }
    }
}

/// Split caller-supplied values into credentials and ordinary settings.
///
/// **Public because this is the decision that decides what may be written to
/// `config.yaml`**, and a decision that important should be assertable without
/// running an install. Returns key names for the credential half and full
/// values for the settings half — the caller writes the credentials to the
/// credential store from `supplied`, which is the only map that holds them.
///
/// A key the manifest never declared is an ad-hoc **setting**, not a credential.
/// Guessing the other way would hide a value the user expected to see in their
/// own config, and `--secret KEY=VALUE` already exists for the case where they
/// meant a credential.
pub fn classify_supplied(
    manifest: &BrxtManifest,
    supplied: &HashMap<String, String>,
) -> (Vec<String>, HashMap<String, String>) {
    let mut secret_keys = Vec::new();
    let mut settings = HashMap::new();
    for (key, value) in supplied {
        if value.trim().is_empty() {
            continue;
        }
        let declared_secret = manifest
            .env_vars
            .iter()
            .find(|v| &v.key == key)
            .map(|v| v.secret)
            .unwrap_or(false);
        if declared_secret {
            secret_keys.push(key.clone());
        } else {
            settings.insert(key.clone(), value.clone());
        }
    }
    secret_keys.sort();
    (secret_keys, settings)
}

/// The config entry an install registers.
///
/// **Public for the same reason as [`classify_supplied`]**: `config.yaml` is a
/// plaintext file on disk, this is the only function that decides what goes into
/// it, and "no credential is ever in `envs`" is a property a test must be able
/// to state directly rather than infer from a successful install.
pub fn compose_config(
    manifest: &BrxtManifest,
    install_dir: &std::path::Path,
    envs: HashMap<String, String>,
    mut env_keys: Vec<String>,
) -> ExtensionConfig {
    env_keys.sort();
    env_keys.dedup();
    ExtensionConfig::Stdio {
        name: manifest.name.clone(),
        description: manifest.description.clone(),
        cmd: "uv".to_string(),
        args: vec![
            "run".to_string(),
            "--directory".to_string(),
            install_dir.display().to_string(),
            manifest.entry_point.clone(),
        ],
        envs: Envs::new(envs),
        env_keys,
        timeout: Some(300),
        bundled: None,
        available_tools: Vec::new(),
    }
}

/// Record the declared secrets the machine ALREADY holds, so the spawner is
/// told to inject them.
///
/// ⚠ **A secret being "met" and a secret being RECORDED are two different
/// things, and conflating them shipped a broken install.** `is_unmet` counts a
/// value already in the credential store as satisfied — correctly, because
/// re-asking for a passcode the machine holds trains the user to paste ones
/// they need not. But `env_keys` is the *only* thing that tells the spawner to
/// pull a secret back out of the store and put it in the child's environment,
/// and it was previously appended to only for keys this run wrote. So a
/// reinstall of an extension whose passcode was already stored produced
/// `env_keys: []`: registered, `enabled: true`, and permanently unable to
/// start, while the install reported success. Reproduced with SPOKEAgent —
/// `RuntimeError: SPOKEAGENT_PASSCODE environment variable is required`.
///
/// Adopted keys deliberately do NOT join `undo.written_secrets`: this run did
/// not write them, they may be shared with another extension, and a rollback
/// that revoked them would break whatever else depends on them.
/// Takes the store predicate as an argument so the RULE is testable without a
/// real credential store — the alternative is a test that can only run on a
/// machine that already holds the secret, which is how this went unnoticed.
fn adopt_stored_secrets_with(
    manifest: &BrxtManifest,
    env_keys: &mut Vec<String>,
    is_stored: impl Fn(&str) -> bool,
) {
    for var in &manifest.env_vars {
        if var.secret && !env_keys.iter().any(|k| k == &var.key) && is_stored(&var.key) {
            env_keys.push(var.key.clone());
        }
    }
}

fn adopt_stored_secrets(manifest: &BrxtManifest, env_keys: &mut Vec<String>) {
    adopt_stored_secrets_with(manifest, env_keys, secret_already_stored);
}

/// What an install may write to an extension's `enabled` flag.
///
/// `operator_switch` is sampled from the stored install **before** this run
/// wrote anything; `None` means the config file carried no entry, so this
/// install is the row's author and the caller's request stands.
///
/// ⚠ **An install updates a PACKAGE. It never authors a switch somebody else
/// already set.** Both directions are real defects, and a guard that only
/// looked at one of them is what shipped:
///
///  * `Some(false)` + `requested: true` — #42's pin. `manage_extensions`
///    refuses to re-enable a persisted `enabled: false` without a proof-backed
///    grant, and refuses a private extension outright; an install that flipped
///    it to `true` overturned that behind a card saying only "install".
///  * `Some(true)` + `requested: false` — the mirror. Re-installing (an
///    upgrade, a marketplace re-install, a resumed run) with `enable: false`
///    switched OFF an extension the user was using, machine-wide, and left
///    behind a row `privacy::refusal::extension_enable_refusal` reads as an
///    operator pin — so the model could not put it back either.
fn enabled_to_persist(operator_switch: Option<bool>, requested: bool) -> bool {
    operator_switch.unwrap_or(requested)
}

/// Why a bundle whose manifest declares `bundled` may not be installed as the
/// extension `expected`, or `None` when it may (or nothing was expected).
fn bundle_refusal(bundled: &str, expected: Option<&str>) -> Option<String> {
    let expected = expected?;
    if crate::extension_rename::is_same_extension(bundled, expected) {
        return None;
    }
    Some(format!(
        "The downloaded bundle is the `{bundled}` extension, not `{expected}`, which the \
         marketplace lists. Nothing was installed."
    ))
}

/// The manifest as this install registers it: an old id is installed under its
/// current one (`gptragent.brxt` installs as `gptr`), so the key, the folder,
/// the lock, the config entry and the provenance record all carry the name the
/// extension has now. The entry point is the bundle's own, because it names a
/// script inside the bundle.
fn installed_manifest(mut manifest: BrxtManifest) -> BrxtManifest {
    manifest.name = crate::extension_rename::installed_name(&manifest.name);
    manifest
}

fn inspect_install_target(
    root: &Path,
    manifest: &BrxtManifest,
) -> anyhow::Result<(PathBuf, Option<ExistingPackage>)> {
    let install_dir = family_install_dir(root, &manifest.name)?;
    // Belt and braces beside `BrxtBundle::open`'s name validation, and the
    // same shape `install_brxt_bundle` uses in the daemon. The BUNDLE names
    // this directory and `rollback` deletes it, so a name that escapes the
    // extensions root is a bundle that can delete an arbitrary tree.
    if !install_dir.starts_with(root) {
        anyhow::bail!("Refusing to install under an invalid extension name");
    }
    super::brxt::check_installed_identity(&install_dir, &manifest.name)?;
    let previous = existing_package(manifest, &install_dir)?;
    Ok((install_dir, previous))
}

/// What the credential phase is working on, so the helpers below take one
/// borrow instead of four.
struct InstallContext<'a> {
    manifest: &'a BrxtManifest,
    skills: &'a [BundledSkill],
    install_dir: &'a Path,
    /// Whether the tree was already there when this run started. Sampled before
    /// anything can create it, and recorded on the claim so a reader can tell a
    /// first install from an upgrade that parked.
    existed_before: bool,
}

/// Values resolved so far: settings bound for `config.yaml`, and the NAMES of
/// credentials written to the credential store.
#[derive(Default)]
struct ResolvedValues {
    envs: HashMap<String, String>,
    env_keys: Vec<String>,
}

impl ResolvedValues {
    /// Whether the variable still has to come from somewhere. A secret already in the
    /// credential store counts as met — an install that re-asks for a passcode
    /// the machine already holds trains the user to paste ones they need not.
    fn is_unmet(&self, var: &BrxtEnvVar) -> bool {
        !(self.envs.contains_key(&var.key)
            || (var.secret && self.env_keys.iter().any(|k| k == &var.key))
            || var.has_stored_secret())
    }
}

struct ExistingPackage {
    manifest: BrxtManifest,
    config: ExtensionConfig,
}

fn family_install_dir(root: &Path, name: &str) -> anyhow::Result<PathBuf> {
    use crate::config::{extension_renames, Config, ConfigError};
    let key = name_to_key(name);
    let Some(rename) =
        extension_renames::rename_touching(&key).filter(|rename| !rename.previous_ids.is_empty())
    else {
        return Ok(root.join(name));
    };

    let rows = match Config::global().get_persisted_param::<serde_yaml::Mapping>("extensions") {
        Ok(rows) => rows,
        Err(ConfigError::NotFound(_)) => serde_yaml::Mapping::new(),
        Err(error) => return Err(error.into()),
    };
    family_install_dir_in(root, name, rename, &rows)
}

fn family_install_dir_in(
    root: &Path,
    name: &str,
    rename: &crate::config::extension_renames::ExtensionRename,
    rows: &serde_yaml::Mapping,
) -> anyhow::Result<PathBuf> {
    use crate::config::extension_renames;
    let has_family_row = rows.iter().any(|(key, row)| {
        [
            key.as_str(),
            row.get("name").and_then(serde_yaml::Value::as_str),
        ]
        .into_iter()
        .flatten()
        .any(|name| rename.contains(&name_to_key(name)))
    });
    let mut selected = root.join(name);
    if !has_family_row {
        match std::fs::symlink_metadata(&selected) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => {
                anyhow::bail!("An unconfigured package directory already exists for this extension")
            }
        }
    }
    if has_family_row {
        let config = extension_renames::single_persisted_installation(rename, rows)
            .ok_or_else(|| anyhow::anyhow!("The extension has ambiguous stored configurations"))?;
        let ExtensionConfig::Stdio { cmd, args, .. } = &config else {
            anyhow::bail!("The extension is configured without a managed package");
        };
        let [run, flag, directory, entry_point] = args.as_slice() else {
            anyhow::bail!("The extension is configured without a managed package");
        };
        let directory = Path::new(directory);
        anyhow::ensure!(
            cmd == "uv"
                && run == "run"
                && flag == "--directory"
                && directory.parent() == Some(root)
                && directory
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| rename.contains(name))
                && std::fs::symlink_metadata(directory).is_ok_and(|entry| entry.is_dir()),
            "The extension is configured without a managed package"
        );
        let installed = super::brxt::installed_manifest(directory)?
            .ok_or_else(|| anyhow::anyhow!("The managed package has no installed manifest"))?;
        anyhow::ensure!(
            installed["name"]
                .as_str()
                .is_some_and(|id| rename.contains(&name_to_key(id)))
                && installed["entry_point"].as_str() == Some(entry_point.as_str()),
            "The managed package does not match its extension configuration"
        );
        let canonical = directory.canonicalize()?;
        anyhow::ensure!(
            !rows
                .values()
                .filter_map(|row| {
                    serde_yaml::from_value::<crate::config::ExtensionEntry>(row.clone()).ok()
                })
                .any(|entry| entry.config != config
                    && super::removal::references_package(&entry.config, &canonical)),
            "Another extension configuration uses this package directory"
        );
        selected = directory.to_path_buf();
    }
    for id in rename.ids() {
        let candidate = root.join(id);
        if candidate == selected {
            continue;
        }
        match std::fs::symlink_metadata(candidate) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => anyhow::bail!("Another package directory exists for this extension"),
        }
    }
    Ok(selected)
}

fn existing_package(
    manifest: &BrxtManifest,
    install_dir: &Path,
) -> anyhow::Result<Option<ExistingPackage>> {
    let Some(installed) = super::brxt::installed_manifest(install_dir)? else {
        return Ok(None);
    };
    let installed: BrxtManifest = serde_json::from_value(installed)?;
    let Some(config) = crate::config::extensions::get_extension_entry_by_name(&manifest.name)
        .map(|entry| entry.config)
    else {
        return Ok(None);
    };
    let ExtensionConfig::Stdio { cmd, args, .. } = &config else {
        return Ok(None);
    };
    let [verb, flag, directory, entry_point] = args.as_slice() else {
        return Ok(None);
    };
    let canonical_directory = install_dir.canonicalize()?;
    Ok((cmd == "uv"
        && verb == "run"
        && flag == "--directory"
        && entry_point == &installed.entry_point
        && std::fs::canonicalize(directory).ok().as_ref() == Some(&canonical_directory))
    .then_some(ExistingPackage {
        manifest: installed,
        config,
    }))
}

impl ExistingPackage {
    fn settings_for(&self, replacement: &BrxtManifest) -> ResolvedValues {
        let ExtensionConfig::Stdio { envs, .. } = &self.config else {
            unreachable!("existing package launches through uv");
        };
        let mut envs = envs.get_env();
        envs.retain(|key, _| {
            self.manifest
                .env_vars
                .iter()
                .any(|var| var.key == *key && !var.secret)
                && replacement
                    .env_vars
                    .iter()
                    .any(|var| var.key == *key && !var.secret)
        });
        ResolvedValues {
            envs,
            env_keys: Vec::new(),
        }
    }

    fn preserve_operator_controls(self, replacement: &mut ExtensionConfig) {
        if let (
            ExtensionConfig::Stdio {
                available_tools,
                timeout,
                ..
            },
            ExtensionConfig::Stdio {
                available_tools: tools,
                timeout: limit,
                ..
            },
        ) = (self.config, replacement)
        {
            *tools = available_tools;
            *limit = timeout;
        }
    }
}

enum Collected {
    Values {
        configured_keys: Vec<String>,
        settings: HashMap<String, String>,
    },
    Cancelled,
    Refused,
}

/// Issue #112. Announce the finished install, with the skills its bundle
/// carried.
///
/// `bundled_skill_ids` is what Worktree 5's skill inventory keys off. It states
/// what the BUNDLE contains — not what has been installed to the skills
/// directory, which this path does not do — so a consumer treats it as "look
/// here", never as "these are present".
fn announce_install(
    key: &str,
    manifest: &BrxtManifest,
    config: &ExtensionConfig,
    enabled: bool,
    skills: &[BundledSkill],
) {
    let skill_ids: Vec<String> = skills.iter().map(|s| s.slug.clone()).collect();
    let row = CatalogExtensionChange {
        key: key.to_string(),
        name: manifest.name.clone(),
        display_name: Some(manifest.display_name.clone()),
        change: CatalogEntryChange::Added,
        config: Some(config.clone()),
        enabled,
        bundled_skill_ids: skill_ids,
    };
    let skill_rows: Vec<CatalogSkillChange> = skills
        .iter()
        .map(|skill| CatalogSkillChange {
            id: skill.slug.clone(),
            name: Some(skill.name.clone()),
            change: CatalogEntryChange::Added,
            source_extension_key: Some(key.to_string()),
        })
        .collect();
    CatalogEvents::global().publish(CatalogChangeReason::Install, vec![row], skill_rows, None);
}

/// Issue #56 Task 43 (DR-23). Record where a marketplace bundle came from, so
/// the privacy tier is re-derived from a stable registry id rather than from a
/// config name the user (or the model) can rename.
///
/// `install_dir` is what survives that rename — the `--directory` argument
/// cannot move without breaking the launch — so it is recorded alongside.
/// `facts` are the row's tier and institutions as the install read them
/// (Brief 11); readers only ever raise a tier or narrow institutions with them.
fn record_provenance(
    name: &str,
    registry_id: &str,
    url: &str,
    install_dir: &std::path::Path,
    facts: &RecordedFacts,
    bundle_sha256: Option<String>,
) -> std::io::Result<crate::privacy::provenance::ExtensionProvenance> {
    let provenance = crate::privacy::provenance::ExtensionProvenance {
        install_id: None,
        registry_id: registry_id.to_string(),
        install_dir: Some(install_dir.display().to_string()),
        source_url: Some(url.to_string()),
        bundle_sha256,
        recorded_at: Some(chrono::Utc::now().to_rfc3339()),
        private: facts.private,
        institutions: facts.institutions.clone(),
    };
    crate::privacy::provenance::record(name, provenance.clone())?;
    Ok(provenance)
}

/// Whether this machine can build a bundle's environment: `uv` is on it, or,
/// in a unit test, the scope's stand-in build runs instead
/// ([`local_bundles`]).
fn can_build() -> bool {
    #[cfg(test)]
    if local_bundles::current().is_some() {
        return true;
    }
    uv_available()
}

/// A downloaded bundle, and the temp dir that owns it.
async fn download_bundle(url: &str) -> anyhow::Result<(PathBuf, tempfile::TempDir)> {
    let parsed = url::Url::parse(url).map_err(|_| anyhow::anyhow!("Not a valid URL: {url}"))?;
    if parsed.scheme() != "https" {
        anyhow::bail!("Refusing to download an extension over {}", parsed.scheme());
    }
    #[cfg(test)]
    if let Some(bundles) = local_bundles::current() {
        return local_bundles::download(&bundles, url);
    }
    let response = reqwest::get(url)
        .await
        .map_err(|e| anyhow::anyhow!("Could not download the bundle: {e}"))?;
    if !response.status().is_success() {
        anyhow::bail!("Could not download the bundle: HTTP {}", response.status());
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bundle.brxt");
    write_bounded_response(response, &path, super::archive::MAX_ARCHIVE_BYTES).await?;
    Ok((path, dir))
}

/// Stream the received bytes to a new staging file. Its owner discards incomplete downloads.
pub async fn write_bounded_response(
    mut response: reqwest::Response,
    path: &Path,
    limit: u64,
) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;
    anyhow::ensure!(
        response.content_length().is_none_or(|size| size <= limit),
        "Download too large."
    );
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    let mut left = limit;
    while let Some(chunk) = response.chunk().await? {
        left = left
            .checked_sub(chunk.len() as u64)
            .ok_or_else(|| anyhow::anyhow!("Download too large."))?;
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}

/// What a unit test puts in place of the two steps it cannot take: the
/// download over HTTPS and `uv sync`.
///
/// Held in a task-local, so only a run awaited inside [`LocalBundles::scope`]
/// sees it, and every other run in the test binary downloads and builds as it
/// does in production. A URL the scope does not serve fails the download; it
/// never reaches the network.
#[cfg(test)]
pub(crate) mod local_bundles {
    use std::collections::HashMap;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use super::BundleLock;

    /// Why a stand-in build failed, as the install's report says.
    pub(crate) const BUILD_FAILED: &str = "The stand-in build failed, as the test asked.";

    type AfterDigest = Arc<dyn Fn(&Path) + Send + Sync>;

    #[derive(Default)]
    struct Served {
        files: HashMap<String, PathBuf>,
        downloads: Vec<String>,
        builds: usize,
        failing_builds: usize,
        after_digest: Option<AfterDigest>,
    }

    /// Local files served for bundle URLs, and a build that runs nothing.
    #[derive(Clone, Default)]
    pub(crate) struct LocalBundles(Arc<Mutex<Served>>);

    tokio::task_local! {
        static BUNDLES: LocalBundles;
    }

    impl LocalBundles {
        fn served(&self) -> MutexGuard<'_, Served> {
            self.0.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// Serve the bytes of `file` at `url`, read when a run downloads it.
        pub(crate) fn serve(&self, url: &str, file: &Path) {
            self.served()
                .files
                .insert(url.to_owned(), file.to_path_buf());
        }

        /// Fail the next `count` builds.
        pub(crate) fn fail_builds(&self, count: usize) {
            self.served().failing_builds = count;
        }

        /// Call `hook` with the archive's path right after its digest is taken.
        pub(crate) fn after_digest(&self, hook: impl Fn(&Path) + Send + Sync + 'static) {
            self.served().after_digest = Some(Arc::new(hook));
        }

        /// The URLs downloaded so far, in order.
        pub(crate) fn downloads(&self) -> Vec<String> {
            self.served().downloads.clone()
        }

        /// How many builds ran, failed ones included.
        pub(crate) fn builds(&self) -> usize {
            self.served().builds
        }

        /// Run `future` with these stand-ins.
        pub(crate) async fn scope<F: std::future::Future>(&self, future: F) -> F::Output {
            BUNDLES.scope(self.clone(), future).await
        }
    }

    pub(super) fn current() -> Option<LocalBundles> {
        BUNDLES.try_with(LocalBundles::clone).ok()
    }

    /// The file served at `url`, copied into a new folder as a download is.
    pub(super) fn download(
        bundles: &LocalBundles,
        url: &str,
    ) -> anyhow::Result<(PathBuf, tempfile::TempDir)> {
        let file = {
            let mut served = bundles.served();
            served.downloads.push(url.to_owned());
            served.files.get(url).cloned()
        };
        let Some(file) = file else {
            anyhow::bail!("Could not download the bundle: this test serves nothing at {url}");
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("bundle.brxt");
        std::fs::copy(&file, &path)?;
        Ok((path, dir))
    }

    pub(super) fn build(bundles: &LocalBundles, _lock: BundleLock) -> anyhow::Result<()> {
        let mut served = bundles.served();
        served.builds += 1;
        if served.failing_builds > 0 {
            served.failing_builds -= 1;
            anyhow::bail!("{BUILD_FAILED}");
        }
        Ok(())
    }

    pub(super) fn digest_taken(path: &Path) {
        let Some(bundles) = current() else {
            return;
        };
        let hook = bundles.served().after_digest.clone();
        if let Some(hook) = hook {
            hook(path);
        }
    }

    /// A valid `.brxt` for extension `name` at `path`, shipping its `uv.lock`,
    /// whose `src/marker.txt` holds `marker`, so a test can tell which bytes
    /// were installed.
    pub(crate) fn write_bundle(path: &Path, name: &str, marker: &str) {
        write_bundle_with_settings(path, name, marker, serde_json::json!([]));
    }

    pub(super) fn write_bundle_with_settings(
        path: &Path,
        name: &str,
        marker: &str,
        settings: serde_json::Value,
    ) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let options = zip::write::FileOptions::default();
        let manifest = serde_json::json!({
            "name": name,
            "display_name": "Fixture",
            "description": "a fixture bundle",
            "version": "0.0.1",
            "entry_point": "main.py",
            "repository": "https://example.test/fixture",
            "env_vars": settings,
        });
        for (entry, body) in [
            ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
            ("README.md", b"# Fixture\n".to_vec()),
            (
                "pyproject.toml",
                b"[project]\nname = \"fixture\"\n".to_vec(),
            ),
            ("uv.lock", b"version = 1\n".to_vec()),
            ("src/main.py", b"pass\n".to_vec()),
            ("src/marker.txt", marker.as_bytes().to_vec()),
        ] {
            zip.start_file(entry, options).unwrap();
            zip.write_all(&body).unwrap();
        }
        zip.finish().unwrap();
    }

    /// The `src/marker.txt` of the package installed for `name`.
    pub(crate) fn installed_marker(name: &str) -> String {
        std::fs::read_to_string(
            super::family_install_dir(&super::extensions_root(), name)
                .unwrap()
                .join("src")
                .join("marker.txt"),
        )
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_install_needs_pinned_bytes_and_a_clean_first_install() {
        let sha256 = "a".repeat(64);
        let manifest: BrxtManifest = serde_json::from_value(serde_json::json!({
            "name": "fixture", "display_name": "", "description": "",
            "version": "1", "entry_point": "server.py", "repository": ""
        }))
        .unwrap();
        let txn = ExtensionInstallTransaction::new(InstallSource::LocalFile {
            path: PathBuf::new(),
        })
        .enabled(false);
        assert!(txn.direct_first_install(&sha256, &sha256, BundleLock::Shipped, &manifest, false));
        assert!(!txn.direct_first_install(
            &sha256,
            &"b".repeat(64),
            BundleLock::Shipped,
            &manifest,
            false
        ));
        assert!(!txn.direct_first_install(&sha256, &sha256, BundleLock::Missing, &manifest, false));
        assert!(!txn.direct_first_install(&sha256, &sha256, BundleLock::Shipped, &manifest, true));
        let mut manifest = manifest;
        manifest.env_vars =
            serde_json::from_value(serde_json::json!([{"key":"SETTING", "secret":true}])).unwrap();
        assert!(txn.direct_first_install(&sha256, &sha256, BundleLock::Shipped, &manifest, false));
        let txn_with_values = ExtensionInstallTransaction::new(InstallSource::LocalFile {
            path: PathBuf::new(),
        })
        .enabled(false)
        .with_values(HashMap::from([(
            "SETTING".to_owned(),
            "fixture".to_owned(),
        )]));
        assert!(!txn_with_values.direct_first_install(
            &sha256,
            &sha256,
            BundleLock::Shipped,
            &manifest,
            false
        ));
        manifest.env_vars[0].required = true;
        assert!(!txn.direct_first_install(&sha256, &sha256, BundleLock::Shipped, &manifest, false));
    }

    #[test]
    fn both_names_hold_one_lease_until_the_operation_finishes() {
        let original = acquire_package_lease("gptr").unwrap();
        assert!(acquire_package_lease("gptragent").is_err());
        original.check().unwrap();
        assert_ne!(
            original.marker(),
            install_lock_root().join(lock_filename("gptr")).as_path()
        );
        assert_eq!(
            std::fs::read_to_string(original.marker()).unwrap(),
            original.generation()
        );
        std::fs::write(original.marker(), "different generation").unwrap();
        assert!(original.check().is_err());
        drop(original);
        assert!(acquire_package_lease("gptragent").is_ok());
    }

    /// Another handle on `lease`'s first lock file, as a child process holds from the moment
    /// another thread starts it until its `exec`: the same open file, so the same `flock`.
    fn copy_a_starting_child_holds(lease: &PackageLease) -> std::fs::File {
        lease._locks[0].0.try_clone().unwrap()
    }

    /// The next operation on a package is not refused because an unrelated child process was
    /// being started when the last one let go.
    #[test]
    fn a_released_lease_is_free_while_a_starting_child_still_holds_a_copy() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let name = format!("released-lease-{}", uuid::Uuid::new_v4().simple());
        let lease = acquire_package_lease(&name).unwrap();
        let copy = copy_a_starting_child_holds(&lease);
        drop(lease);
        let next = acquire_package_lease(&name).expect("the last holder let go");

        // The copy closing, as the child's `exec` does, takes nothing from the new holder.
        drop(copy);
        let refused = acquire_package_lease(&name).unwrap_err();
        assert!(
            refused.to_string().contains("already in progress"),
            "{refused:#}"
        );
        next.check().unwrap();
        drop(next);
        acquire_package_lease(&name).unwrap();
    }

    /// A second installer is refused for as long as the first holds the lease, whatever copies
    /// of its lock file come and go meanwhile.
    #[test]
    fn a_held_lease_refuses_a_second_installer_whatever_copies_close() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let name = format!("held-lease-{}", uuid::Uuid::new_v4().simple());
        let held = acquire_package_lease(&name).unwrap();
        for _ in 0..3 {
            let copy = copy_a_starting_child_holds(&held);
            assert!(acquire_package_lease(&name).is_err());
            drop(copy);
            assert!(acquire_package_lease(&name).is_err());
        }
        held.check().unwrap();
    }

    /// An operation refused at the second of two locks leaves the first one free at once, even
    /// while a starting child holds a copy of it.
    #[test]
    fn a_lock_let_go_after_a_refusal_is_free_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let open = |key| open_install_lock_file_in(dir.path(), key).unwrap();
        let first = InstallLock::try_take(open("first")).unwrap().unwrap();
        let copy = first.0.try_clone().unwrap();
        let _second = InstallLock::try_take(open("second")).unwrap().unwrap();
        assert!(InstallLock::try_take(open("second")).unwrap().is_none());
        drop(vec![first]);
        assert!(InstallLock::try_take(open("first")).unwrap().is_some());
        drop(copy);
    }

    #[tokio::test]
    async fn streamed_downloads_enforce_the_measured_limit() {
        let root = tempfile::tempdir().unwrap();
        let response = |parts: Vec<&'static str>| {
            let chunks = futures::stream::iter(parts.into_iter().map(Ok::<_, std::io::Error>));
            reqwest::Response::from(axum::http::Response::new(reqwest::Body::wrap_stream(
                chunks,
            )))
        };
        let target = root.path().join("notes");
        write_bounded_response(response(vec!["ab", "cd"]), &target, 4)
            .await
            .unwrap();
        assert_eq!(std::fs::read(target).unwrap(), b"abcd");
        let over_limit = response(vec!["ab", "cde"]);
        assert_eq!(over_limit.content_length(), None);
        let error = write_bounded_response(over_limit, &root.path().join("limited"), 4)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Download too large.");
    }

    /// The report is what a tool result carries back to the model. Nothing in
    /// its shape can hold a value, and this asserts that against a state that
    /// names every key it is still waiting for.
    #[test]
    fn a_report_serialises_key_names_and_never_a_value() {
        let report = InstallReport {
            install_id: "i-1".to_string(),
            state: InstallState::NeedsCredentials {
                keys: vec!["SPOKEAGENT_PASSCODE".to_string()],
            },
            extension_name: Some("spokeagent".to_string()),
            display_name: Some("SPOKE Agent".to_string()),
            configured_keys: vec!["SPOKEAGENT_PASSCODE".to_string()],
            skills: Vec::new(),
            enabled: false,
            operator_pinned_off: false,
            archive_sha256: None,
            dependencies_unpinned: false,
            registry_notice: None,
        };
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("SPOKEAGENT_PASSCODE"));
        assert!(json.contains("needsCredentials"));
        assert!(!json.contains("value"));
    }

    #[test]
    fn only_a_registered_or_attached_install_counts_as_success() {
        assert!(InstallState::Attached.is_success());
        assert!(InstallState::Installed.is_success());
        assert!(!InstallState::Cancelled.is_success());
        assert!(!InstallState::NeedsCredentials { keys: vec![] }.is_success());
        assert!(!InstallState::Failed {
            reason: "x".to_string()
        }
        .is_success());
    }

    #[tokio::test]
    async fn an_http_bundle_url_is_refused_before_any_request_is_made() {
        let err = download_bundle("http://example.test/x.brxt")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Refusing to download"));
    }

    fn spoke_manifest() -> BrxtManifest {
        BrxtManifest {
            name: "spokeagent".to_string(),
            display_name: "SPOKEAgent".to_string(),
            description: "fixture".to_string(),
            version: "0.4.1".to_string(),
            entry_point: "spokeagent".to_string(),
            repository: "https://github.com/BaranziniLab/SPOKEAgent".to_string(),
            tools_count: None,
            env_vars: vec![
                BrxtEnvVar {
                    key: "SPOKEAGENT_PASSCODE".to_string(),
                    required: true,
                    auto_propagate: false,
                    default: None,
                    description: "Access passcode provided by UCSF".to_string(),
                    secret: true,
                },
                BrxtEnvVar {
                    key: "SPOKE_LOG_LEVEL".to_string(),
                    required: false,
                    auto_propagate: false,
                    default: None,
                    description: "Logging level".to_string(),
                    secret: false,
                },
            ],
        }
    }

    /// The reinstall bug, as a rule rather than as a machine state.
    ///
    /// `env_keys` is the ONLY thing that tells the spawner to pull a secret out
    /// of the store for the child, and it used to be appended to only for keys
    /// the run itself wrote. A secret already stored is "met", so it was never
    /// collected and never recorded — producing `env_keys: []` on every
    /// reinstall, and a registered extension that could not start.
    #[test]
    fn a_secret_the_machine_already_holds_is_still_recorded_on_the_config() {
        let manifest = spoke_manifest();
        let mut env_keys = Vec::new();
        adopt_stored_secrets_with(&manifest, &mut env_keys, |key| key == "SPOKEAGENT_PASSCODE");
        assert_eq!(env_keys, vec!["SPOKEAGENT_PASSCODE".to_string()]);
    }

    /// Three things adoption must NOT do: invent a key the store does not hold,
    /// promote a non-secret setting into the credential list (those belong in
    /// `envs`), or duplicate one this run already wrote.
    #[test]
    fn adoption_never_invents_duplicates_or_promotes_a_plain_setting() {
        let manifest = spoke_manifest();

        let mut none_stored = Vec::new();
        adopt_stored_secrets_with(&manifest, &mut none_stored, |_| false);
        assert!(none_stored.is_empty());

        // `SPOKE_LOG_LEVEL` is not a secret; even a store that claims to hold
        // every key must not move it out of `envs`.
        let mut everything_stored = Vec::new();
        adopt_stored_secrets_with(&manifest, &mut everything_stored, |_| true);
        assert_eq!(
            everything_stored,
            vec!["SPOKEAGENT_PASSCODE".to_string()],
            "a non-secret setting must never be recorded as a credential"
        );

        let mut already_written = vec!["SPOKEAGENT_PASSCODE".to_string()];
        adopt_stored_secrets_with(&manifest, &mut already_written, |_| true);
        assert_eq!(already_written.len(), 1);
    }

    #[tokio::test]
    async fn stored_secret_satisfies_only_a_secret_variable() {
        let secret = BrxtEnvVar {
            key: "SHARED_NAME".to_string(),
            required: true,
            auto_propagate: false,
            default: None,
            description: String::new(),
            secret: true,
        };
        let ordinary = BrxtEnvVar {
            secret: false,
            ..secret.clone()
        };
        let values = ResolvedValues::default();

        crate::config::with_config_overrides(
            HashMap::from([(String::from("SHARED_NAME"), String::from("stored-secret"))]),
            async {
                assert!(!values.is_unmet(&secret));
                assert!(values.is_unmet(&ordinary));

                let values_with_secret_key = ResolvedValues {
                    env_keys: vec!["SHARED_NAME".to_string()],
                    ..ResolvedValues::default()
                };
                assert!(values_with_secret_key.is_unmet(&ordinary));

                let values_with_setting = ResolvedValues {
                    envs: HashMap::from([(
                        "SHARED_NAME".to_string(),
                        "ordinary-setting".to_string(),
                    )]),
                    ..ResolvedValues::default()
                };
                assert!(!values_with_setting.is_unmet(&ordinary));
            },
        )
        .await;
    }

    /// Issue #42's operator switch, on the install door — in **both**
    /// positions.
    ///
    /// `manage_extensions` refuses a persisted `enabled: false` without a
    /// proof-backed grant, and refuses a private extension outright. The install
    /// door consulted no config entry at all, so it rewrote the pin machine-wide
    /// behind a card that says only "install" — measured, `playwrightagent` went
    /// false -> true in config.yaml.
    ///
    /// The mirror row is the one the original guard could not catch, and it is
    /// the more damaging of the two: an install that switches OFF an extension
    /// the user had on does not merely disable it, it leaves behind exactly the
    /// row `privacy::refusal::extension_enable_refusal` reads as an operator
    /// pin — so the model is then refused when it tries to put it back, and for
    /// a PRIVATE extension the proof-backed escape hatch does not apply either.
    ///
    /// ⚠ Fails an implementation that returns `requested` (the shipped one),
    /// and equally one that returns `operator_switch.unwrap_or(false)` or
    /// `unwrap_or(true)` — a first install has to be able to land in either
    /// position.
    #[test]
    fn an_install_may_update_a_package_but_never_authors_the_operators_switch() {
        assert!(
            enabled_to_persist(Some(true), false),
            "re-installing with `enable: false` switched off an extension the user had ON, and \
             the row it wrote then reads as an operator pin the model may not undo"
        );
        assert!(
            !enabled_to_persist(Some(false), true),
            "#42: an install must not overturn a persisted `enabled: false`"
        );
        // No persisted entry: this install authors the row, so the caller's
        // request stands. `--no-enable` and the model's `enable: false` both
        // depend on the second row here.
        assert!(enabled_to_persist(None, true));
        assert!(!enabled_to_persist(None, false));
    }

    /// The claim is a plaintext file in the user's config directory. Same rule
    /// as the report: key NAMES, and no shape a value fits in.
    ///
    /// The assertion is structural rather than "this particular secret is
    /// absent", because the failure it guards against is somebody adding a
    /// `supplied` map or a resolved env map to `InstallClaim` to make resuming
    /// easier — which no value-specific test would ever fail on.
    #[test]
    fn a_parked_claim_records_key_names_and_never_a_value() {
        let manifest = spoke_manifest();
        let claim = InstallClaim::new(
            "i-1",
            &manifest.name,
            &manifest.display_name,
            Path::new("/ext/spokeagent"),
            false,
            ClaimSource::LocalFile {
                path: PathBuf::from("/bundles/spokeagent.brxt"),
            },
        )
        .parked(vec!["SPOKEAGENT_PASSCODE".to_string()]);

        let json = serde_json::to_string(&claim).unwrap();
        assert!(json.contains("SPOKEAGENT_PASSCODE"), "{json}");
        assert!(json.contains("\"parked\""), "{json}");
        for field in ["\"value\"", "\"values\"", "\"supplied\"", "\"envs\""] {
            assert!(
                !json.contains(field),
                "a claim grew a field a credential fits in: {json}"
            );
        }
    }

    /// ⚠ The literal shape the in-memory record had, and the reason it could
    /// never be resumed: `bundle_path` for a marketplace install pointed inside
    /// a `TempDir` dropped when the install returned. A claim records the URL,
    /// which is the half a resume can act on.
    #[test]
    fn a_marketplace_claim_records_the_url_not_a_temp_bundle_path() {
        let manifest = spoke_manifest();
        let claim = InstallClaim::new(
            "i-2",
            &manifest.name,
            &manifest.display_name,
            Path::new("/ext/spokeagent"),
            false,
            ClaimSource::Marketplace {
                registry_id: "spokeagent-0.4.1".to_string(),
                url: "https://biorouter.ucsf.edu/bundles/spokeagent.brxt".to_string(),
            },
        )
        .parked(vec!["SPOKEAGENT_PASSCODE".to_string()]);

        let json = serde_json::to_string(&claim).unwrap();
        let temp = std::env::temp_dir();
        let temp = temp.to_string_lossy();
        assert!(
            !json.contains(temp.as_ref()),
            "the claim recorded a path under the download's temp dir ({temp}): {json}"
        );
        assert!(json.contains("https://biorouter.ucsf.edu/"), "{json}");
        assert!(json.contains("spokeagent-0.4.1"), "{json}");
    }

    fn renamed_manifest(name: &str) -> BrxtManifest {
        BrxtManifest {
            name: name.to_string(),
            display_name: "gptr Agent".to_string(),
            entry_point: "gptragent".to_string(),
            repository: "https://github.com/Broccolito/gptr".to_string(),
            env_vars: Vec::new(),
            ..spoke_manifest()
        }
    }

    /// `gptragent.brxt` installs as `gptr`: its tools are `gptr__*` from the
    /// first start. The entry point names a script inside the bundle, so it is
    /// the bundle's own and never renamed.
    #[test]
    fn a_family_package_upgrade_selects_only_the_one_configured_package() {
        let root = tempfile::tempdir().unwrap();
        let rename = crate::config::extension_renames::rename_of("chemoinformatics").unwrap();
        let current = "chemoinformatics-tools";
        let mut rows = serde_yaml::Mapping::new();
        assert_eq!(
            family_install_dir_in(root.path(), current, rename, &rows).unwrap(),
            root.path().join(current)
        );

        let legacy_folder = root.path().join("chemoinformatics");
        std::fs::create_dir(&legacy_folder).unwrap();
        std::fs::write(
            legacy_folder.join("manifest.json"),
            br#"{"name":"chemoinformaticsagent","entry_point":"fixture.py"}"#,
        )
        .unwrap();
        assert!(family_install_dir_in(root.path(), current, rename, &rows).is_err());

        let row = |id| {
            serde_yaml::to_value(serde_json::json!({
                "enabled": false,
                "type": "stdio",
                "name": id,
                "cmd": "uv",
                "args": ["run", "--directory", legacy_folder, "fixture.py"]
            }))
            .unwrap()
        };
        rows.insert("older-key".into(), row("chemoinformaticsagent"));
        assert_eq!(
            family_install_dir_in(root.path(), current, rename, &rows).unwrap(),
            legacy_folder
        );
        rows.insert("second-key".into(), row("chemoinformatics"));
        assert!(family_install_dir_in(root.path(), current, rename, &rows).is_err());
        rows.remove("second-key");
        std::fs::create_dir(root.path().join(current)).unwrap();
        assert!(family_install_dir_in(root.path(), current, rename, &rows).is_err());
    }

    #[test]
    fn a_renamed_id_installs_under_its_current_name_with_its_own_entry_point() {
        for bundled in ["gptragent", "GptrAgent", "gptr"] {
            let installed = installed_manifest(renamed_manifest(bundled));
            assert_eq!(installed.name, "gptr", "{bundled}");
            assert_eq!(installed.entry_point, "gptragent", "{bundled}");
            assert_eq!(installed.display_name, "gptr Agent", "{bundled}");
            let config = compose_config(
                &installed,
                Path::new("/ext/gptr"),
                HashMap::new(),
                Vec::new(),
            );
            assert_eq!(config.name(), "gptr");
            let ExtensionConfig::Stdio { args, .. } = &config else {
                panic!("a bundle registers a stdio extension")
            };
            assert_eq!(args, &["run", "--directory", "/ext/gptr", "gptragent"]);
        }
        for (bundled, current) in [("CDWAgent", "cdw"), ("spokeagent", "spoke")] {
            let manifest = renamed_manifest(bundled);
            let entry_point = manifest.entry_point.clone();
            let installed = installed_manifest(manifest);
            assert_eq!(installed.name, current, "{bundled}");
            assert_eq!(installed.entry_point, entry_point, "{bundled}");
        }
        // Every unmapped name keeps the manifest's exact spelling.
        for kept in ["UnmappedFixture", "gptragentx"] {
            assert_eq!(installed_manifest(renamed_manifest(kept)).name, kept);
        }
    }

    #[test]
    fn a_reviewed_reinstall_preserves_operator_restrictions_and_ordinary_settings() {
        let declaration = |key: &str, secret: bool| BrxtEnvVar {
            key: key.into(),
            required: false,
            auto_propagate: false,
            default: None,
            description: String::new(),
            secret,
        };
        let mut manifest = renamed_manifest("gptr");
        manifest.env_vars = vec![declaration("MODE", false), declaration("MARKER", false)];
        let root = Path::new("gptr");
        let mut existing = compose_config(
            &manifest,
            root,
            HashMap::from([
                ("MODE".into(), "retained".into()),
                ("MARKER".into(), "previous ordinary value".into()),
            ]),
            Vec::new(),
        );
        if let ExtensionConfig::Stdio {
            timeout,
            available_tools,
            ..
        } = &mut existing
        {
            *timeout = Some(30);
            *available_tools = vec!["view".into()];
        }
        let previous = ExistingPackage {
            manifest: manifest.clone(),
            config: existing,
        };
        manifest.env_vars = vec![declaration("MODE", false), declaration("MARKER", true)];
        let values = previous.settings_for(&manifest);
        assert_eq!(
            values.envs,
            HashMap::from([("MODE".into(), "retained".into())])
        );
        let mut replacement = compose_config(&manifest, root, values.envs, values.env_keys);
        previous.preserve_operator_controls(&mut replacement);
        assert!(replacement.is_tool_available("view"));
        assert!(!replacement.is_tool_available("edit"));
        let ExtensionConfig::Stdio { timeout, .. } = replacement else {
            unreachable!()
        };
        assert_eq!(timeout, Some(30));
    }

    /// A marketplace row names the extension it lists. A bundle that turns out
    /// to be another extension is refused; one under any id the listed
    /// extension has had is the same extension.
    #[test]
    fn a_marketplace_row_accepts_its_bundle_under_any_id_and_refuses_another() {
        assert_eq!(bundle_refusal("spokeagent", None), None);
        assert_eq!(bundle_refusal("gptragent", Some("gptragent")), None);
        assert_eq!(bundle_refusal("gptr", Some("gptragent")), None);
        assert_eq!(bundle_refusal("GptrAgent", Some("gptr")), None);
        assert_eq!(bundle_refusal("CDWAgent", Some("cdwagent")), None);
        let refusal = bundle_refusal("spokeagent", Some("gptragent"))
            .expect("a bundle of another extension is refused");
        assert!(
            refusal.contains("spokeagent") && refusal.contains("gptragent"),
            "{refusal}"
        );
    }

    /// An optional, non-secret variable must not be able to summon a dialog —
    /// the predicate the credential phase now branches on.
    #[test]
    fn only_a_required_or_secret_value_can_raise_a_credential_dialog() {
        let manifest = spoke_manifest();
        let optional_only = [manifest.env_vars[1].clone()];
        assert!(
            !optional_only.iter().any(|v| v.required || v.secret),
            "SPOKE_LOG_LEVEL alone must not block an install"
        );
        assert!(
            manifest.env_vars.iter().any(|v| v.required || v.secret),
            "the passcode must still be able to raise one"
        );
    }

    /// An [`OtherArchive`] that records each SHA-256 it is asked about and
    /// answers `answer`.
    fn other_archive(
        asked: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        answer: Result<(), &'static str>,
    ) -> OtherArchive {
        let asked = std::sync::Arc::clone(asked);
        Box::new(
            move |read: String| -> futures::future::BoxFuture<'static, anyhow::Result<()>> {
                asked.lock().unwrap().push(read);
                Box::pin(async move { answer.map_err(|reason| anyhow::anyhow!(reason)) })
            },
        )
    }

    /// A pinned run that reads other bytes is not refused. It asks its caller
    /// once, with the SHA-256 it read, before a lease, a claim, a build or a
    /// package file exists. A refusal there stops it with the caller's reason
    /// and writes nothing; an answer that lets it go on installs those bytes
    /// as any install does.
    #[tokio::test]
    async fn a_pinned_run_asks_before_installing_other_bytes() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let dir = tempfile::tempdir().unwrap();
        let name = format!("other-archive-{}", uuid::Uuid::new_v4().simple());
        let archive = dir.path().join("bundle.brxt");
        local_bundles::write_bundle(&archive, &name, "read");
        let read = archive_sha256(&archive).unwrap();
        let pinned = "0".repeat(64);
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let run = |answer: Result<(), &'static str>| {
            ExtensionInstallTransaction::new(InstallSource::LocalFile {
                path: archive.clone(),
            })
            .enabled(false)
            .on_other_archive(pinned.clone(), other_archive(&asked, answer))
            .run(CredentialPolicy::Refuse, None)
        };

        let bundles = local_bundles::LocalBundles::default();
        let report = bundles.scope(run(Err("the card was refused"))).await;
        assert_eq!(
            report.state,
            InstallState::Failed {
                reason: "the card was refused".to_owned()
            }
        );
        assert_eq!(report.archive_sha256.as_deref(), Some(read.as_str()));
        assert_eq!(*asked.lock().unwrap(), vec![read.clone()]);
        assert_eq!(bundles.builds(), 0);
        assert!(!extensions_root().join(&name).exists());

        let bundles = local_bundles::LocalBundles::default();
        let report = bundles.scope(run(Ok(()))).await;
        assert_eq!(report.state, InstallState::Installed, "{report:?}");
        assert_eq!(report.archive_sha256.as_deref(), Some(read.as_str()));
        assert_eq!(*asked.lock().unwrap(), vec![read.clone(), read]);
        assert_eq!(bundles.builds(), 1);
        assert_eq!(local_bundles::installed_marker(&name), "read");

        remove_extension(&name_to_key(&name));
        let _ = std::fs::remove_dir_all(extensions_root().join(&name));
    }

    /// A pinned run held to its pin ([`ExtensionInstallTransaction::while_pin_stands`])
    /// whose pin ended while it read the archive asks its caller on the pinned
    /// bytes too, once, with the SHA-256 it read, before a lease, a claim, a
    /// build or a package file exists. A pin that still stands reads on
    /// without asking.
    #[tokio::test]
    async fn a_pinned_run_whose_pin_ended_asks_on_the_pinned_bytes() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let dir = tempfile::tempdir().unwrap();
        let name = format!("ended-pin-{}", uuid::Uuid::new_v4().simple());
        let archive = dir.path().join("bundle.brxt");
        local_bundles::write_bundle(&archive, &name, "read");
        let read = archive_sha256(&archive).unwrap();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let checked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let run = |stands: bool| {
            let checked = std::sync::Arc::clone(&checked);
            ExtensionInstallTransaction::new(InstallSource::LocalFile {
                path: archive.clone(),
            })
            .enabled(false)
            .on_other_archive(
                read.clone(),
                other_archive(&asked, Err("the card was refused")),
            )
            .while_pin_stands(Box::new(move || {
                checked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                stands
            }))
            .run(CredentialPolicy::Refuse, None)
        };

        // The pin ended: the run asks on the pinned bytes, and stops there.
        let bundles = local_bundles::LocalBundles::default();
        let report = bundles.scope(run(false)).await;
        assert_eq!(
            report.state,
            InstallState::Failed {
                reason: "the card was refused".to_owned()
            }
        );
        assert_eq!(report.archive_sha256.as_deref(), Some(read.as_str()));
        assert_eq!(*asked.lock().unwrap(), vec![read.clone()]);
        assert_eq!(checked.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(bundles.builds(), 0);
        assert!(!extensions_root().join(&name).exists());

        // The pin stands: the run asks nothing and installs those bytes.
        let bundles = local_bundles::LocalBundles::default();
        let report = bundles.scope(run(true)).await;
        assert_eq!(report.state, InstallState::Installed, "{report:?}");
        assert_eq!(*asked.lock().unwrap(), vec![read]);
        assert_eq!(checked.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(bundles.builds(), 1);
        assert_eq!(local_bundles::installed_marker(&name), "read");

        remove_extension(&name_to_key(&name));
        let _ = std::fs::remove_dir_all(extensions_root().join(&name));
    }

    /// Every run reports the digest of what it read, even when the bundle is
    /// then refused, and a pin that matches (in either case) reads on without
    /// asking.
    #[tokio::test]
    async fn the_archive_digest_is_reported_and_a_matching_pin_reads_on() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("fixture.brxt");
        std::fs::write(&archive, b"inert bytes that are not a bundle").unwrap();
        let digest = archive_sha256(&archive).unwrap();
        assert_eq!(
            digest,
            format!("{:x}", Sha256::digest(b"inert bytes that are not a bundle"))
        );
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for pin in [None, Some(digest.clone()), Some(digest.to_uppercase())] {
            let mut transaction = ExtensionInstallTransaction::new(InstallSource::LocalFile {
                path: archive.clone(),
            });
            if let Some(pin) = pin {
                transaction =
                    transaction.on_other_archive(pin, other_archive(&asked, Err("asked")));
            }
            let report = transaction
                .run_reviewed_file(archive.clone(), |_, _| async { Ok(()) })
                .await;
            let InstallState::Failed { reason } = &report.state else {
                panic!("an archive that is not a bundle is refused: {report:?}");
            };
            assert_ne!(reason, "asked");
            assert_eq!(report.archive_sha256.as_deref(), Some(digest.as_str()));
        }
        assert!(asked.lock().unwrap().is_empty());
    }

    /// The marketplace provenance record keeps the archive's digest as evidence.
    #[test]
    fn marketplace_provenance_records_the_archive_digest() {
        let install_dir = extensions_root().join("digest-evidence-fixture");
        let receipt = record_provenance(
            "digest-evidence-fixture",
            "digest-evidence-fixture",
            "https://example.invalid/digest-evidence-fixture.brxt",
            &install_dir,
            &RecordedFacts::default(),
            Some("ab".repeat(32)),
        )
        .unwrap();
        assert_eq!(receipt.bundle_sha256, Some("ab".repeat(32)));
        assert_eq!(
            crate::privacy::provenance::extension_provenance_for_key("digest-evidence-fixture")
                .and_then(|record| record.bundle_sha256),
            Some("ab".repeat(32))
        );
    }

    #[tokio::test]
    async fn direct_install_stages_the_verified_archive_only_on_first_install() {
        use crate::marketplace::MarketplaceCatalog;
        use crate::privacy::ProviderTier;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let dir = tempfile::tempdir().unwrap();
        let name = format!("direct-install-{}", uuid::Uuid::new_v4().simple());
        let archive = dir.path().join("bundle.brxt");
        let url =
            format!("https://github.com/example/fixture/releases/download/v0.0.1/{name}.brxt");
        let registry = serde_json::json!({
            "version": 2,
            "source": "https://biorouter.ucsf.edu/baam",
            "institutions": {},
            "extensions": [{
                "id": name,
                "name": "Direct Install Fixture",
                "organization": "Example",
                "version": "v0.0.1",
                "description": "An offline fixture",
                "tags": ["fixture"],
                "github": "https://github.com/example/fixture",
                "download": url,
                "filename": format!("{name}.brxt"),
                "license": "Apache-2.0",
                "privacy": "public"
            }],
            "skills": []
        });
        let catalog =
            Arc::new(MarketplaceCatalog::from_bytes(registry.to_string().as_bytes()).unwrap());
        let descriptor = catalog
            .resolve_extension_for_install(&name, ProviderTier::Public)
            .unwrap();
        local_bundles::write_bundle_with_settings(
            &archive,
            &name,
            "verified",
            serde_json::json!([
                {"key":"DIRECT_INSTALL_FIXTURE_SETTING", "default":"ignored"},
                {"key":"DIRECT_INSTALL_FIXTURE_SECRET", "secret":true, "auto_propagate":true}
            ]),
        );
        let digest = archive_sha256(&archive).unwrap();
        let bundles = local_bundles::LocalBundles::default();
        bundles.serve(&url, &archive);
        let takes = Arc::new(AtomicUsize::new(0));
        let transaction = || {
            let takes = Arc::clone(&takes);
            let mut transaction = ExtensionInstallTransaction::new(InstallSource::Marketplace {
                registry_id: name.clone(),
                url: url.clone(),
            })
            .enabled(false)
            .expect_extension(name.clone())
            .read_catalog_for_test(Arc::clone(&catalog))
            .on_direct_install(
                descriptor.clone(),
                digest.clone(),
                Box::new(move || {
                    takes.fetch_add(1, Ordering::Relaxed);
                    true
                }),
            );
            transaction.direct_pin_for_test = Some(crate::marketplace::DirectInstallPin {
                name: name.clone(),
                sha256: digest.clone(),
            });
            transaction
        };

        let credential_policy = CredentialPolicy::Prompt(Box::new(|_| {
            panic!("direct install must not enter credential collection")
        }));
        let first = bundles
            .scope(transaction().run(credential_policy, None))
            .await;
        assert_eq!(first.state, InstallState::Installed, "{first:?}");
        let entry = crate::config::extensions::get_extension_entry_by_name(&name).unwrap();
        assert!(!entry.enabled);
        assert!(
            matches!(&entry.config, ExtensionConfig::Stdio { envs, env_keys, .. }
            if envs.get_env().is_empty() && env_keys.is_empty())
        );
        assert_eq!(local_bundles::installed_marker(&name), "verified");
        assert_eq!(first.archive_sha256.as_deref(), Some(digest.as_str()));
        let receipt = crate::privacy::provenance::extension_provenance_for_key(&name).unwrap();

        let retry = bundles
            .scope(transaction().run(CredentialPolicy::Refuse, None))
            .await;
        assert!(
            matches!(retry.state, InstallState::Failed { ref reason }
            if reason.contains("ineligible for direct install")),
            "{retry:?}"
        );
        assert_eq!(takes.load(Ordering::Relaxed), 1);
        assert_eq!(bundles.builds(), 1);
        assert_eq!(local_bundles::installed_marker(&name), "verified");
        assert_eq!(
            crate::config::extensions::get_extension_entry_by_name(&name),
            Some(entry)
        );

        remove_extension(&name);
        crate::privacy::provenance::remove_extension_provenance_if_matches(&name, &receipt)
            .unwrap();
        std::fs::remove_dir_all(extensions_root().join(&name)).unwrap();
    }

    /// One read of the archive feeds both its digest and what is installed. A
    /// file replaced on disk after it was hashed must not reach the package,
    /// pinned or not, so the digest a report carries (and a retry is pinned
    /// to) always names the bytes that were installed.
    #[tokio::test]
    async fn an_install_extracts_the_bytes_it_hashed() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let dir = tempfile::tempdir().unwrap();
        let name = format!("single-read-{}", uuid::Uuid::new_v4().simple());
        let hashed = dir.path().join("hashed.brxt");
        local_bundles::write_bundle(&hashed, &name, "hashed");
        let swapped = dir.path().join("swapped.brxt");
        local_bundles::write_bundle(&swapped, &name, "swapped");
        let hashed_sha = archive_sha256(&hashed).unwrap();
        assert_ne!(archive_sha256(&swapped).unwrap(), hashed_sha);
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for pin in [None, Some(hashed_sha.clone())] {
            let archive = dir.path().join("bundle.brxt");
            std::fs::copy(&hashed, &archive).unwrap();
            let bundles = local_bundles::LocalBundles::default();
            let replacement = swapped.clone();
            bundles.after_digest(move |path| {
                std::fs::copy(&replacement, path).unwrap();
            });
            let mut transaction =
                ExtensionInstallTransaction::new(InstallSource::LocalFile { path: archive })
                    .enabled(false);
            if let Some(pin) = pin {
                transaction =
                    transaction.on_other_archive(pin, other_archive(&asked, Err("asked")));
            }
            let report = bundles
                .scope(transaction.run(CredentialPolicy::Refuse, None))
                .await;
            assert_eq!(report.state, InstallState::Installed, "{report:?}");
            assert_eq!(report.archive_sha256.as_deref(), Some(hashed_sha.as_str()));
            assert_eq!(local_bundles::installed_marker(&name), "hashed");
        }
        assert!(asked.lock().unwrap().is_empty());
        remove_extension(&name_to_key(&name));
        let _ = std::fs::remove_dir_all(extensions_root().join(&name));
    }

    const LOWERING_REFUSAL: &str =
        "The marketplace identity would lower the installed package's privacy tier";

    /// A rename that lists earlier ids, the only kind the lowering refusal in
    /// `record_marketplace_provenance` reads. Taken from the compiled table,
    /// so no id is written here.
    fn rename_with_previous_ids() -> &'static crate::config::extension_renames::ExtensionRename {
        crate::config::extension_renames::renames()
            .iter()
            .find(|rename| !rename.previous_ids.is_empty())
            .expect("the compiled rename table holds a rename with earlier ids")
    }

    /// `record_marketplace_provenance` for a marketplace install of
    /// `registry_id` whose row gave `recorded`, into the folder of `rename`'s
    /// current id, over `previous`, the receipt the install replaces. It runs
    /// in a receipt store of its own, so nothing reaches the shared
    /// configuration or the live authority. Returns the result and the receipt
    /// the store holds afterwards.
    async fn provenance_over(
        rename: &crate::config::extension_renames::ExtensionRename,
        previous: crate::privacy::provenance::ExtensionProvenance,
        registry_id: &str,
        recorded: RecordedFacts,
    ) -> (
        anyhow::Result<()>,
        Option<crate::privacy::provenance::ExtensionProvenance>,
    ) {
        let scratch = tempfile::tempdir().unwrap();
        let store = scratch
            .path()
            .join(crate::privacy::provenance::PROVENANCE_FILE);
        let install_dir = scratch.path().join(&rename.to);
        crate::privacy::provenance::with_store_at(store, async {
            crate::privacy::provenance::record(&rename.to, previous).unwrap();
            let mut install = ExtensionInstallTransaction::new(InstallSource::Marketplace {
                registry_id: registry_id.to_owned(),
                url: format!("https://example.test/{registry_id}.brxt"),
            });
            install.recorded = recorded;
            let result = install.record_marketplace_provenance(&rename.to, &install_dir);
            (
                result,
                crate::privacy::provenance::extension_provenance_for_key(&rename.to),
            )
        })
        .await
    }

    /// Review sec-a M2, first half. A renamed extension's reinstall from a
    /// public row, over a receipt that is private only by the tier it recorded
    /// (neither the compiled set nor the live authority holds its registry
    /// id), installs as it does on main, and the receipt stays private with
    /// its institutions: the recorded tier raises, and refuses nothing.
    #[tokio::test]
    async fn a_renamed_reinstall_over_a_recorded_private_tier_installs_and_stays_private() {
        let rename = rename_with_previous_ids();
        let earlier = format!("example-recorded-private-{}", uuid::Uuid::new_v4().simple());
        let public = format!("example-public-{}", uuid::Uuid::new_v4().simple());
        assert!(!crate::privacy::extensions::is_registry_private(&earlier));
        assert!(!crate::privacy::extensions::is_registry_private(&public));
        let institutions = Some(vec!["example-institution".to_owned()]);
        let previous = crate::privacy::provenance::ExtensionProvenance {
            registry_id: earlier,
            private: true,
            institutions: institutions.clone(),
            ..Default::default()
        };
        let (result, receipt) =
            provenance_over(rename, previous, &public, RecordedFacts::default()).await;
        if let Err(error) = result {
            panic!("the recorded tier refused a reinstall main installs: {error}");
        }
        let receipt = receipt.expect("the reinstall wrote a receipt");
        assert_eq!(receipt.registry_id, public);
        assert!(
            receipt.private,
            "the reinstall lowered the recorded tier: {receipt:?}"
        );
        assert_eq!(receipt.institutions, institutions);
    }

    /// Review sec-a M2, second half. Over a receipt whose registry id the
    /// compiled set holds private, a renamed extension's reinstall from a
    /// registry id neither the compiled set nor the live authority holds is
    /// refused, as main refuses it, even when the row this install read was
    /// private. A row can be private while the id the install names is not
    /// held: a retired id resolves to its current id's row, and the catalog
    /// load raises the current id. The facts are set here directly, because
    /// that route would list a real id as private in this binary's one live
    /// authority, which only ever raises.
    #[tokio::test]
    async fn a_renamed_reinstall_that_would_lower_a_compiled_private_receipt_is_refused() {
        let rename = rename_with_previous_ids();
        let compiled = crate::privacy::private_extension_ids()
            .next()
            .expect("the compiled set holds a private id");
        let incoming = format!(
            "example-uncompiled-private-{}",
            uuid::Uuid::new_v4().simple()
        );
        assert!(crate::privacy::extensions::is_registry_private(compiled));
        assert!(!crate::privacy::extensions::is_registry_private(&incoming));
        let previous = crate::privacy::provenance::ExtensionProvenance {
            registry_id: compiled.to_owned(),
            ..Default::default()
        };
        let recorded = RecordedFacts {
            private: true,
            institutions: Some(vec!["example-institution".to_owned()]),
        };
        let (result, receipt) = provenance_over(rename, previous, &incoming, recorded).await;
        let error = match result {
            Ok(()) => panic!("a reinstall main refuses was installed"),
            Err(error) => error,
        };
        assert_eq!(error.to_string(), LOWERING_REFUSAL);
        let receipt = receipt.expect("the earlier receipt is still there");
        assert_eq!(receipt.registry_id, compiled, "{receipt:?}");
    }

    /// Review sec-a r1, M1. The registry-id check behind the lowering refusal
    /// reads the compiled set and the live authority, as main's does, and no
    /// receipt. Over a private receipt whose registry id the compiled set
    /// holds, stored at the rename's current id, a renamed reinstall that
    /// names the current id, which neither the compiled set nor the live
    /// authority holds, is refused as main refuses it. The receipt at the
    /// incoming id's key is the one being replaced, and it does not waive the
    /// refusal.
    #[tokio::test]
    async fn the_receipt_being_replaced_does_not_waive_the_lowering_refusal() {
        let rename = rename_with_previous_ids();
        let compiled = crate::privacy::private_extension_ids()
            .next()
            .expect("the compiled set holds a private id");
        let incoming = rename.to.clone();
        assert!(crate::privacy::extensions::is_registry_private(compiled));
        assert!(
            !crate::privacy::extensions::is_registry_private(&incoming),
            "this case needs a current id neither the compiled set nor the live authority holds"
        );
        let previous = crate::privacy::provenance::ExtensionProvenance {
            registry_id: compiled.to_owned(),
            private: true,
            institutions: Some(vec!["example-institution".to_owned()]),
            ..Default::default()
        };
        let (result, receipt) =
            provenance_over(rename, previous, &incoming, RecordedFacts::default()).await;
        let error = match result {
            Ok(()) => panic!("the receipt being replaced waived a refusal main makes"),
            Err(error) => error,
        };
        assert_eq!(error.to_string(), LOWERING_REFUSAL);
        let receipt = receipt.expect("the earlier receipt is still there");
        assert_eq!(receipt.registry_id, compiled, "{receipt:?}");
        assert!(receipt.private, "{receipt:?}");
    }

    /// The reverse of the case above. A private receipt that names the
    /// rename's current id, stored there, does not make the previous side of
    /// the check private, because neither the compiled set nor the live
    /// authority holds that id. A renamed reinstall from an invented public id
    /// installs, as on main, and the receipt keeps the private tier and its
    /// institutions.
    #[tokio::test]
    async fn a_private_receipt_at_the_previous_id_does_not_raise_the_lowering_refusal() {
        let rename = rename_with_previous_ids();
        let public = format!("example-public-{}", uuid::Uuid::new_v4().simple());
        assert!(
            !crate::privacy::extensions::is_registry_private(&rename.to),
            "this case needs a current id neither the compiled set nor the live authority holds"
        );
        assert!(!crate::privacy::extensions::is_registry_private(&public));
        let institutions = Some(vec!["example-institution".to_owned()]);
        let previous = crate::privacy::provenance::ExtensionProvenance {
            registry_id: rename.to.clone(),
            private: true,
            institutions: institutions.clone(),
            ..Default::default()
        };
        let (result, receipt) =
            provenance_over(rename, previous, &public, RecordedFacts::default()).await;
        if let Err(error) = result {
            panic!(
                "a private receipt at the previous id refused a reinstall main installs: {error}"
            );
        }
        let receipt = receipt.expect("the reinstall wrote a receipt");
        assert_eq!(receipt.registry_id, public);
        assert!(
            receipt.private,
            "the reinstall lowered the recorded tier: {receipt:?}"
        );
        assert_eq!(receipt.institutions, institutions);
    }

    /// A receipt naming a retracted registry id
    /// (`privacy::registry_live::RETRACTED_PRIVATE_EXTENSIONS`, read here
    /// rather than named) carries no tier, because a reader would not count
    /// one. A reinstall over a private receipt an earlier build recorded for
    /// such an id keeps none of it. An install naming such an id records none,
    /// even from the facts a stale registry copy gives (it still lists the id
    /// private), and even over a private receipt for another id: that receipt
    /// is replaced by one naming the retracted id. Over a private receipt for
    /// an invented id, a reinstall naming another invented id still keeps the
    /// tier and its institutions.
    #[tokio::test]
    async fn a_receipt_naming_a_retracted_id_records_and_keeps_no_tier() {
        let rename = rename_with_previous_ids();
        let retracted = crate::privacy::registry_live::RETRACTED_PRIVATE_EXTENSIONS;
        assert!(!retracted.is_empty(), "this case needs a retracted id");
        let institutions = Some(vec!["example-institution".to_owned()]);
        let private_receipt = |registry_id: &str| crate::privacy::provenance::ExtensionProvenance {
            registry_id: registry_id.to_owned(),
            private: true,
            institutions: institutions.clone(),
            ..Default::default()
        };
        let stale_row = RecordedFacts {
            private: true,
            institutions: institutions.clone(),
        };

        for &id in retracted {
            assert!(
                !crate::privacy::extensions::is_registry_private(id),
                "{id}: a retracted id is not private by name"
            );

            let public = format!("example-public-{}", uuid::Uuid::new_v4().simple());
            let (result, receipt) = provenance_over(
                rename,
                private_receipt(id),
                &public,
                RecordedFacts::default(),
            )
            .await;
            if let Err(error) = result {
                panic!("{id}: a reinstall main installs was refused: {error}");
            }
            let receipt = receipt.expect("the reinstall wrote a receipt");
            assert_eq!(receipt.registry_id, public);
            assert!(
                !receipt.private && receipt.institutions.is_none(),
                "{id}: the reinstall kept the retracted id's recorded tier: {receipt:?}"
            );

            let earlier = format!("example-private-{}", uuid::Uuid::new_v4().simple());
            let (result, receipt) =
                provenance_over(rename, private_receipt(&earlier), id, stale_row.clone()).await;
            if let Err(error) = result {
                panic!("{id}: an install main makes was refused: {error}");
            }
            let receipt = receipt.expect("the install wrote a receipt");
            assert_eq!(receipt.registry_id, id);
            assert!(
                !receipt.private && receipt.institutions.is_none(),
                "{id}: a receipt naming the retracted id recorded a tier: {receipt:?}"
            );
        }

        let earlier = format!("example-private-{}", uuid::Uuid::new_v4().simple());
        let public = format!("example-public-{}", uuid::Uuid::new_v4().simple());
        let (result, receipt) = provenance_over(
            rename,
            private_receipt(&earlier),
            &public,
            RecordedFacts::default(),
        )
        .await;
        if let Err(error) = result {
            panic!("a reinstall main installs was refused: {error}");
        }
        let receipt = receipt.expect("the reinstall wrote a receipt");
        assert!(
            receipt.private,
            "the reinstall lowered a recorded tier: {receipt:?}"
        );
        assert_eq!(receipt.institutions, institutions);
    }
}
