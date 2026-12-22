use crate::config::paths::Paths;
use crate::config::BioRouterMode;
use fs2::FileExt;
use keyring::Entry;
use once_cell::sync::OnceCell;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_yaml::Mapping;
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use thiserror::Error;

tokio::task_local! {
    /// Per-task overrides for `get_secret` / `get_param` resolution.
    ///
    /// This exists so a candidate credential (e.g. an API key being validated
    /// during provider auto-detection) can be supplied to provider constructors
    /// **without** mutating the process environment. Mutating `std::env` from a
    /// multi-threaded program is unsound (`set_var`/`remove_var` race with any
    /// other thread reading the environment) and leaks the value into every
    /// subprocess spawned during the window. A task-local override is instead
    /// scoped to the probing task only: concurrent agent turns never observe it,
    /// and nothing touches the real environment. Keys are the upper-cased config
    /// key names (the same form `get_secret`/`get_param` look up).
    static CONFIG_OVERRIDES: HashMap<String, String>;
}

/// Look up a task-local override for the given upper-cased key, if one is set in
/// the current task scope. Returns `None` when no override scope is active (the
/// common case) so callers fall through to environment / keyring resolution.
fn override_lookup(env_key: &str) -> Option<String> {
    CONFIG_OVERRIDES
        .try_with(|m| m.get(env_key).cloned())
        .ok()
        .flatten()
}

/// A stored setting as the text its reader parses ([`Config::get_param_text`]): a string as
/// it is, a number or a switch as written, a list's items joined with commas. Nothing for a
/// null or a mapping, which no such reader understands.
fn stored_setting_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(_) | Value::Number(_) => Some(value.to_string()),
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(stored_setting_text)
                .collect::<Vec<_>>()
                .join(","),
        ),
        Value::Null | Value::Object(_) => None,
    }
}

/// Lets the sandbox crate and the developer server read their settings through
/// [`Config::get_param_text`]. They cannot depend on this crate, so this process hands them
/// a reader. Installed when the global configuration is first read, and by every process
/// that runs the developer server; until it is, they read the environment alone, as they
/// always did.
pub fn install_sandbox_settings() {
    biorouter_sandbox::host_settings::install(|key| Config::global().get_param_text(key));
}

/// Run `fut` with the given config overrides active for the duration of its
/// execution (and any synchronous `get_secret`/`get_param` calls it makes).
///
/// The overrides take precedence over both environment variables and the
/// keyring, but only within this task — they are never written to the process
/// environment. Used by provider auto-detection to test a candidate key.
pub async fn with_config_overrides<F, T>(overrides: HashMap<String, String>, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    CONFIG_OVERRIDES.scope(overrides, fut).await
}

const PROFILE_SECRET_PREFIX: &str = "__BIOROUTER_PROVIDER_PROFILE_";

pub fn is_reserved_profile_key(key: &str) -> bool {
    key.get(..PROFILE_SECRET_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PROFILE_SECRET_PREFIX))
}

fn profile_secret_key(id: uuid::Uuid) -> String {
    format!("{PROFILE_SECRET_PREFIX}{id}")
}

const KEYRING_SERVICE: &str = "biorouter";
const KEYRING_USERNAME: &str = "secrets";
pub const CONFIG_YAML_NAME: &str = "config.yaml";

// Windows Credential Manager caps a credential blob at 2560 bytes (1280 UTF-16
// units), so on Windows the secrets JSON is split across continuation entries
// named "secrets.1", "secrets.2", ... with the main entry holding a chunk-count
// header. Other platforms have no practical limit and always use one entry —
// extra entries on macOS would mean extra Keychain authorization prompts.
const KEYRING_CHUNK_MARKER: &str = "__BIOROUTER_CHUNKED__:";
#[cfg(windows)]
const KEYRING_CHUNK_UTF16_LIMIT: usize = 1000;
#[cfg(not(windows))]
const KEYRING_CHUNK_UTF16_LIMIT: usize = usize::MAX;
const KEYRING_MAX_CHUNKS: usize = 64;

/// What [`Config::env_shadow`] found winning over `config.yaml` for a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvShadow {
    /// A provider profile's scoped value (the profile a request runs under).
    ProviderProfile,
    /// A task-local override, set while one task probes a provider.
    TaskOverride,
    /// The process environment the daemon or terminal started with.
    Environment,
}

#[derive(Error, Debug)]
pub enum ConfigError {
    #[error("Configuration value not found: {0}")]
    NotFound(String),
    #[error("Failed to deserialize value: {0}")]
    DeserializeError(String),
    // ⚠ Direction-neutral on purpose. Every `?` on a `std::io::Error` in this
    // file lands here, and roughly half of those are WRITES — staging a config,
    // renaming it into place, restoring a backup over one that will not parse.
    // While this said "Failed to read", a failed write reached the user as
    // "the config file could not be written (Failed to read config file:
    // Permission denied)", which contradicts itself in the one sentence that
    // has to be believed.
    #[error("Config file I/O failed: {0}")]
    FileError(#[from] std::io::Error),
    #[error("Failed to create config directory: {0}")]
    DirectoryError(String),
    #[error("Failed to access keyring: {0}")]
    KeyringError(String),
    #[error("Failed to lock config file: {0}")]
    LockError(String),
    #[error("Secret stored using file-based fallback")]
    FallbackToFileStorage,
    /// A custom provider's definition changed on disk between the check of an
    /// update and its commit, so the update was not written.
    #[error("The saved provider changed while its credentials were being checked")]
    StaleProviderState,
    #[error("Change the default, worker or Crew task model before deleting this profile")]
    ProviderProfileInUse,
    /// A save failed and what was saved before it could not be put back and
    /// confirmed. Says nothing about the values involved.
    #[error("The save failed and the previously saved state could not be confirmed")]
    IndeterminateSavedState,
    /// An extension of the person's own was refused a key that the next read gives to one of
    /// Biorouter's own capabilities (`config::extensions::reserved_extension_name_refusal`).
    /// The text is the one sentence the person is shown, naming the capability.
    #[error("{0}")]
    ReservedExtensionName(String),
}

impl ConfigError {
    /// What a log may say of it. The text of a value that could not be read quotes the value, which
    /// can be a key, so a log gets the place alone.
    pub fn for_log(&self) -> String {
        match self {
            ConfigError::DeserializeError(text) => {
                use biorouter_mcp::log_text::{found_in, place_in};
                let found = found_in(text).map_or_else(String::new, |found| format!(" ({found})"));
                let place = place_in(text);
                format!("a value is not of the kind it should be{found}{place}")
            }
            other => other.to_string(),
        }
    }
}

impl From<serde_json::Error> for ConfigError {
    fn from(err: serde_json::Error) -> Self {
        ConfigError::DeserializeError(err.to_string())
    }
}

impl From<serde_yaml::Error> for ConfigError {
    fn from(err: serde_yaml::Error) -> Self {
        ConfigError::DeserializeError(err.to_string())
    }
}

impl From<keyring::Error> for ConfigError {
    fn from(err: keyring::Error) -> Self {
        ConfigError::KeyringError(err.to_string())
    }
}

/// Configuration management for biorouter.
///
/// This module provides a flexible configuration system that supports:
/// - Dynamic configuration keys
/// - Multiple value types through serde deserialization
/// - Environment variable overrides
/// - YAML-based configuration file storage
/// - Hot reloading of configuration changes
/// - Secure secret storage in system keyring
///
/// Configuration values are loaded with the following precedence:
/// 1. Environment variables (exact key match)
/// 2. Configuration file (~/.config/biorouter/config.yaml by default)
///
/// Secrets are loaded with the following precedence:
/// 1. Environment variables (exact key match)
/// 2. System keyring (which can be disabled with BIOROUTER_DISABLE_KEYRING).
///    The keyring is read at most once per process and cached in memory, so
///    macOS shows at most one Keychain authorization prompt per run.
/// 3. If the keyring is disabled (or the platform store is unavailable,
///    e.g. headless Linux), secrets are stored in a secrets file
///    (~/.config/biorouter/secrets.yaml by default)
///
/// # Examples
///
/// ```no_run
/// use biorouter::config::Config;
/// use serde::Deserialize;
///
/// // Get a string value
/// let config = Config::global();
/// let api_key: String = config.get_param("OPENAI_API_KEY").unwrap();
///
/// // Get a complex type
/// #[derive(Deserialize)]
/// struct ServerConfig {
///     host: String,
///     port: u16,
/// }
///
/// let server_config: ServerConfig = config.get_param("server").unwrap();
/// ```
///
/// # Naming Convention
/// we recommend snake_case for keys, and will convert to UPPERCASE when
/// checking for environment overrides. e.g. openai_api_key will check for an
/// environment variable OPENAI_API_KEY
///
/// For biorouter-specific configuration, consider prefixing with "biorouter_" to avoid conflicts.
pub struct Config {
    config_path: PathBuf,
    secrets: SecretStorage,
    guard: Mutex<()>,
    // Process-lifetime cache of the secrets map. The OS credential store is
    // read at most once per process; without this, every secret lookup is a
    // separate store access — on macOS that means one Keychain authorization
    // prompt per lookup until the user clicks "Always Allow".
    secrets_cache: Mutex<Option<HashMap<String, Value>>>,
    // Single-flight gate for the COLD read above. The cache alone does not make
    // the comment's "at most once per process" true: `all_secrets` checks the
    // cache, releases that lock, then reads the store, so N concurrent callers
    // on a cold cache all miss and all read. `/config/providers` is exactly that
    // shape -- it `join_all`s ~45 providers, each calling `check_provider_configured`
    // -- so the first settings load could issue dozens of simultaneous Keychain
    // reads: a prompt storm, and, when some of those racing reads fail, a grid
    // where one provider says Configured and its neighbour says not, from the
    // same credential blob.
    secrets_read: Mutex<()>,
    // Parsed contents of `config.yaml`, against the file state that produced
    // them. Without this, EVERY `get_param` re-read and re-parsed the whole
    // file: `ModelConfig::new`, the privacy tier resolver, the extension map
    // and the agent's turn loop all sit on that path, and at start-up — before
    // the file exists — every one of those reads was also a WRITE, which is how
    // a config-layer storm came to fail `test (windows-latest)` twice (#188,
    // #197). A `stat` per lookup keeps a change made by another process (the
    // CLI, `biorouter configure`) visible; see `FileStamp`.
    values_cache: Mutex<ValuesCache>,
    // Single-flight gate for the COLD load above, for the same reason
    // `secrets_read` exists beside `secrets_cache`: the cache alone lets N
    // concurrent callers all miss and all read. Here that is not merely
    // wasteful — on a missing config file every one of those misses takes the
    // CREATE branch, which is the storm itself.
    //
    // ⚠ Lock order is `guard` → `values_read` → `values_cache`, and the cache
    // locks are innermost by construction: nothing under either of them takes
    // `guard`, and `save_values` (which runs under `guard`) touches
    // `values_cache` alone. Filling the cache from inside `load` while holding
    // a lock that `save_values` also needs would deadlock against `load`'s own
    // create branch, which writes.
    values_read: Mutex<()>,
    // The outstanding failure to write the config file, if any. Reported out of
    // band — `load` stays infallible about it on purpose, because making an
    // unwritable config directory a hard failure would turn the storm path this
    // layer spent two PRs calming down into a start-up crash. See
    // `record_config_write_error`, and `outstanding_write_failure` for how a
    // record is retired.
    //
    // A leaf lock: taken and released with nothing else acquired while it is
    // held, so it cannot join the `guard` → `values_read` → `values_cache` order.
    last_write_error: Mutex<WriteFailureRecord>,
    // Told the NAMES of the keys a write changed, never their values: see
    // `observe_writes`. Set once (the daemon and the CLI register
    // `model_setup`'s observer on `Config::global()` at start).
    write_observer: std::sync::OnceLock<ConfigWriteObserver>,
    // Test-only replacement for the OS credential store, so cache and
    // chunking behavior can be exercised without touching a real keyring
    // (which would show authorization prompts on macOS).
    #[cfg(test)]
    test_keyring_store: Option<std::sync::Arc<dyn KeyringBlobStore + Send + Sync>>,
    // Test-only injection of the Windows failure this file's retries exist for.
    // See `IoFaults`.
    #[cfg(test)]
    io_faults: IoFaults,
    // Test-only counters. See `IoProbe`.
    #[cfg(test)]
    io_probe: IoProbe,
}

enum SecretStorage {
    Keyring { service: String },
    File { path: PathBuf },
}

/// A file as one saved-state commit found it, so a failed commit can put it
/// back byte for byte (see `Config::commit_saved_state`).
#[derive(Clone)]
enum SavedFile {
    Absent,
    Present(Vec<u8>),
}

impl SavedFile {
    fn read(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Self::Present(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::Absent),
            Err(error) => Err(error.into()),
        }
    }

    fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Absent => None,
            Self::Present(bytes) => Some(bytes),
        }
    }

    /// The secrets map a saved secrets file holds. Strict, unlike the read
    /// path: a file that is not a map (a list, a scalar, unparsable text) is an
    /// error rather than "no secrets", so a write never replaces secrets it
    /// could not read. An absent or empty file holds none.
    fn secret_values(&self) -> Result<HashMap<String, Value>, ConfigError> {
        let Some(bytes) = self.bytes() else {
            return Ok(HashMap::new());
        };
        let yaml: serde_yaml::Value = serde_yaml::from_slice(bytes)?;
        match serde_json::to_value(yaml)? {
            Value::Object(values) => Ok(values.into_iter().collect()),
            Value::Null => Ok(HashMap::new()),
            _ => Err(ConfigError::DeserializeError(
                "the saved secrets file is not a map".to_string(),
            )),
        }
    }

    /// Put `path` back as this snapshot recorded it and read it back; `true`
    /// only when the bytes match. A `private` file holds secrets, so it is
    /// rewritten owner-only, as every secrets write is.
    fn restore(&self, path: &Path, private: bool) -> bool {
        let put_back = match self {
            Self::Absent => match std::fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            },
            Self::Present(bytes) if private => match std::str::from_utf8(bytes) {
                Ok(contents) => write_private_secrets_file(path, contents),
                Err(_) => Err(std::io::Error::from(std::io::ErrorKind::InvalidData)),
            },
            Self::Present(bytes) => std::fs::write(path, bytes),
        };
        put_back.is_ok() && Self::read(path).is_ok_and(|now| now.bytes() == self.bytes())
    }
}

/// A custom provider's definition file, as one saved-state commit changes it:
/// `expected` is what the change was checked against (`None`: no file), and
/// `replacement` what to write (`None`: leave it).
struct DefinitionChange<'a> {
    path: &'a Path,
    expected: Option<&'a [u8]>,
    replacement: Option<&'a [u8]>,
    profile: bool,
}

impl DefinitionChange<'_> {
    fn write(&self) -> Result<(), ConfigError> {
        match self.replacement {
            Some(contents) if self.profile => {
                let parent = self.path.parent().expect("profile definition has a parent");
                let mut staged = tempfile::NamedTempFile::new_in(parent)?;
                staged.write_all(contents)?;
                staged.as_file().sync_all()?;
                retry_while_transiently_unavailable(|| std::fs::rename(staged.path(), self.path))?;
            }
            Some(contents) => {
                if let Some(parent) = self.path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(self.path, contents)?;
            }
            None if self.profile => std::fs::remove_file(self.path)?,
            None => {}
        }
        Ok(())
    }
}

/// Told the names of the keys one configuration write changed, never their
/// values. See [`Config::observe_writes`].
pub type ConfigWriteObserver = std::sync::Arc<dyn Fn(&[String]) + Send + Sync>;

enum SecretChange<'a> {
    Replace {
        key: &'a str,
        expected: Option<&'a Value>,
        replacement: Option<Value>,
    },
    MergeProfile(&'a str, BTreeMap<String, String>),
}

/// The secret store as one saved-state commit found it, before writing.
enum SavedSecrets {
    /// The secrets file this configuration uses.
    File(SavedFile),
    /// Every raw credential-store entry a secrets blob can occupy.
    Keyring(Vec<Option<String>>),
    /// The credential store could not be reached, so the fallback file is the
    /// store, as it is for every read.
    KeyringUnavailable(SavedFile),
}

/// Minimal username → value store interface over the OS keyring, so the
/// chunking logic can be exercised in tests without a real credential store
/// (the keyring mock has no shared state between Entry instances).
trait KeyringBlobStore {
    fn get(&self, username: &str) -> Result<String, keyring::Error>;
    fn set(&self, username: &str, value: &str) -> Result<(), keyring::Error>;
    fn delete(&self, username: &str) -> Result<(), keyring::Error>;
}

struct OsKeyringStore<'a> {
    service: &'a str,
}

impl KeyringBlobStore for OsKeyringStore<'_> {
    fn get(&self, username: &str) -> Result<String, keyring::Error> {
        Entry::new(self.service, username)?.get_password()
    }
    fn set(&self, username: &str, value: &str) -> Result<(), keyring::Error> {
        Entry::new(self.service, username)?.set_password(value)
    }
    fn delete(&self, username: &str) -> Result<(), keyring::Error> {
        Entry::new(self.service, username)?.delete_credential()
    }
}

// Global instance
static GLOBAL_CONFIG: OnceCell<Config> = OnceCell::new();

impl Default for Config {
    fn default() -> Self {
        let config_dir = Paths::config_dir();

        let config_path = config_dir.join(CONFIG_YAML_NAME);

        let secrets = match env::var("BIOROUTER_DISABLE_KEYRING") {
            Ok(_) => {
                let path = config_dir.join("secrets.yaml");
                // Once per process in practice (`Config::global`). The variable is
                // often inherited without the person knowing (#521), and a key they
                // saved in the keychain then reads as missing.
                tracing::info!(
                    secrets_file = %path.display(),
                    "BIOROUTER_DISABLE_KEYRING is set: secrets are read from the file store, \
                     not the system keychain"
                );
                SecretStorage::File { path }
            }
            Err(_) => SecretStorage::Keyring {
                service: KEYRING_SERVICE.to_string(),
            },
        };
        Config {
            config_path,
            secrets,
            guard: Mutex::new(()),
            secrets_cache: Mutex::new(None),
            secrets_read: Mutex::new(()),
            values_cache: Mutex::new(ValuesCache::default()),
            values_read: Mutex::new(()),
            last_write_error: Mutex::new(WriteFailureRecord::default()),
            write_observer: std::sync::OnceLock::new(),
            #[cfg(test)]
            test_keyring_store: None,
            #[cfg(test)]
            io_faults: IoFaults::default(),
            #[cfg(test)]
            io_probe: IoProbe::default(),
        }
    }
}

pub trait ConfigValue {
    const KEY: &'static str;
    const DEFAULT: &'static str;
}

macro_rules! config_value {
    ($key:ident, $type:ty) => {
        impl Config {
            paste::paste! {
                pub fn [<get_ $key:lower>](&self) -> Result<$type, ConfigError> {
                    self.get_param(stringify!($key))
                }
            }
            paste::paste! {
                pub fn [<set_ $key:lower>](&self, v: impl Into<$type>) -> Result<(), ConfigError> {
                    self.set_param(stringify!($key), &v.into())
                }
            }
        }
    };

    ($key:ident, $inner:ty, $default:expr) => {
        paste::paste! {
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
            #[serde(transparent)]
            pub struct [<$key:camel>]($inner);

            impl ConfigValue for [<$key:camel>] {
                const KEY: &'static str = stringify!($key);
                const DEFAULT: &'static str = $default;
            }

            impl Default for [<$key:camel>] {
                fn default() -> Self {
                    [<$key:camel>]($default.into())
                }
            }

            impl std::ops::Deref for [<$key:camel>] {
                type Target = $inner;

                fn deref(&self) -> &Self::Target {
                    &self.0
                }
            }

            impl std::ops::DerefMut for [<$key:camel>] {
                fn deref_mut(&mut self) -> &mut Self::Target {
                    &mut self.0
                }
            }

            impl std::fmt::Display for [<$key:camel>] {
                fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    write!(f, "{:?}", self.0)
                }
            }

            impl From<$inner> for [<$key:camel>] {
                fn from(value: $inner) -> Self {
                    [<$key:camel>](value)
                }
            }

            impl From<[<$key:camel>]> for $inner {
                fn from(value: [<$key:camel>]) -> $inner {
                    value.0
                }
            }

            config_value!($key, [<$key:camel>]);
        }
    };
}

fn parse_yaml_content(content: &str) -> Result<Mapping, ConfigError> {
    serde_yaml::from_str(content).map_err(|e| e.into())
}

/// A cheap identity for the config file's current state, from one `stat`.
///
/// `None` (as `Option<FileStamp>`) means the file is not there, which is itself
/// a state worth caching: on an install whose config directory cannot be
/// written, "absent" is the steady state and re-deriving it per lookup is the
/// whole cost this cache exists to remove.
///
/// The same shape `crate::catalog::file_stamp` already uses to watch this file
/// for changes made by another process — deliberately, so there is one answer
/// to "has `config.yaml` moved?" rather than two that can disagree. (It is
/// duplicated rather than shared because `catalog` depends on `config` and not
/// the other way round.)
///
/// ⚠ Two states with the same length and mtime are indistinguishable here.
/// In-process writes never rely on that — every one of them invalidates the
/// cache explicitly — so the residual is a *different process* rewriting
/// `config.yaml` to the same length within one mtime tick: sub-microsecond on
/// APFS, ext4 and NTFS, and one second on the rare filesystem that truncates.
///
/// ⚠ Nothing about **readability** is in here, and nothing may come to depend
/// on it being. An earlier draft added the permission bits so that a cached
/// read *failure* would be revisited after a `chmod` — which works on unix and
/// is a fiction on Windows, where a file is made unreadable by an ACL and
/// `Permissions::readonly()` does not move when one is repaired. A read failure
/// is not cached at all now; see [`ValuesCache::retry_did_not_help_at`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct FileStamp {
    len: u64,
    modified: std::time::SystemTime,
}

impl FileStamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(FileStamp {
            len: meta.len(),
            modified: meta.modified().ok()?,
        })
    }
}

/// What this process is holding about `config.yaml`.
#[derive(Default)]
struct ValuesCache {
    /// A successful parse, and nothing else. ⚠ **A failure is never held
    /// here.** See [`Self::retry_did_not_help_at`] for why, and for what is
    /// held instead.
    parsed: Option<CachedConfig>,

    /// The file state at which a read last failed — the *verdict* that
    /// retrying at this state did not help, never the error itself.
    ///
    /// ⚠ This distinction is the whole design, and getting it wrong is worse
    /// than the cost it removes. #197 left behind ~63 ms per `get_param` for a
    /// config that cannot be read (8 attempts with backoff), and its follow-up
    /// asked for the verdict to be cached rather than the predicate narrowed.
    /// Caching the *error* would do that and much more: `is_transiently_unavailable`
    /// admits `ERROR_SHARING_VIOLATION`, which a virus scanner or indexer
    /// holding the file produces for longer than 63 ms, and a read can also
    /// fail from `EMFILE` on a daemon that spawns MCP subprocesses, or `EIO`,
    /// or `ESTALE` on a network config directory. None of those moves the
    /// file's length or mtime, so a cached error would be served for the rest
    /// of the process's life, to callers that all swallow it —
    /// `config/extensions.rs` reads a failed load as "no extensions", and every
    /// `get_biorouter_provider()` caller `.ok()`s it. The process would run on
    /// defaults and look healthy.
    ///
    /// So the read is always re-attempted; what is cached is only that it
    /// should not be retried EIGHT times. One failed `open` is a syscall, and
    /// the moment the condition lifts the next lookup succeeds.
    retry_did_not_help_at: Option<FileStamp>,
}

/// A successful load, held against the file state that produced it.
struct CachedConfig {
    /// The stamp observed **before** the read that produced `values`, and only
    /// when the load left the file in that same state.
    ///
    /// Before, not after, and the asymmetry is the point: a writer landing
    /// during our read leaves the post-read stamp describing content we never
    /// saw, so caching against it would serve that content's identity with the
    /// previous content's values, indefinitely. Against the pre-read stamp the
    /// same race costs a miss on the next call and nothing else.
    ///
    /// The "same state" qualifier is the other half, and it is not a nicety:
    /// the load path WRITES, so a load that created, restored or replaced the
    /// file produced a state its own starting stamp does not describe. Those
    /// store nothing at all — see the tail of [`Config::load_shared`].
    stamp: Option<FileStamp>,
    values: Arc<Mapping>,
}

/// An outstanding failure to write `config.yaml`, as it stands against the file
/// on disk right now. See [`Config::outstanding_write_failure`].
///
/// Two variants because one write error means two different things for the
/// settings in use, and a report that says either one while the other is true
/// is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigWriteFailure {
    /// `config.yaml` is absent or does not load, and could not be written: the
    /// values this process runs on exist only in memory, the file on disk is
    /// unchanged, and the next start will run the same recovery again.
    ValuesInMemoryOnly(String),
    /// `config.yaml` loads, so the settings in use are the file's, but a write
    /// to it fails right now: a setting changed in this session will not be
    /// saved.
    NotWritable(String),
}

impl ConfigWriteFailure {
    /// The write error, verbatim.
    pub fn into_error(self) -> String {
        match self {
            Self::ValuesInMemoryOnly(error) | Self::NotWritable(error) => error,
        }
    }
}

/// The write failure this process has recorded and not yet retired.
#[derive(Default)]
struct WriteFailureRecord {
    error: Option<String>,
    /// How many failures have ever been recorded. A check that found the file
    /// writable again clears the record only while this still reads what it
    /// read before probing: a failure recorded while it probed is one it never
    /// tested, and clearing that would be the silence M9 was about.
    recorded: u64,
}

/// Attempts a filesystem operation gets before its failure is believed.
///
/// Eight, with the 1 ms → 16 ms backoff below, is ~63 ms in the worst case —
/// three orders of magnitude more than the window it exists to outlast, and
/// small enough that a config the user really cannot read still reports so
/// promptly.
const TRANSIENT_IO_ATTEMPTS: usize = 8;
const TRANSIENT_IO_MAX_BACKOFF: std::time::Duration = std::time::Duration::from_millis(16);

/// Whether an I/O failure is Windows saying "this name is mid-replacement",
/// rather than saying anything about this process's rights to the file.
///
/// `std::fs::rename` is a *replace* on Windows. While it supersedes the
/// destination, the destination's NAME is briefly unopenable: a `CreateFileW`
/// that lands in that window is answered `STATUS_DELETE_PENDING`, which the
/// Win32 layer reports as `ERROR_ACCESS_DENIED` (5) — `PermissionDenied`, with
/// the message "Access is denied.". The neighbouring outcomes are
/// `ERROR_SHARING_VIOLATION` (32) and `ERROR_LOCK_VIOLATION` (33), and Rust
/// maps neither to a named [`std::io::ErrorKind`], so those two are matched by
/// raw code.
///
/// Unix has no equivalent — `rename(2)` is atomic and a reader never sees the
/// seam — so there this only ever matches a real `EACCES`, which costs the
/// retry budget once and is then reported unchanged.
fn is_transiently_unavailable(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    cfg!(windows) && matches!(err.raw_os_error(), Some(32 | 33))
}

/// Run one filesystem operation, retrying while it fails the way a name that a
/// sibling is replacing fails.
///
/// The operation is a closure so the retry rule is checkable on every platform:
/// the failure it exists for is Windows-only, sub-millisecond and produced by
/// an interleaving no test can arrange, so injecting it is the only way to
/// assert anything about the response to it.
fn retry_while_transiently_unavailable<T>(
    attempt: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    retry_up_to(TRANSIENT_IO_ATTEMPTS, attempt)
}

/// The same rule with the budget chosen by the caller.
///
/// Only [`Config::read_config_file`] passes anything but [`TRANSIENT_IO_ATTEMPTS`],
/// and only to pass **one**: a read that already spent the whole budget at this
/// exact file state has demonstrated that waiting does not help there, so the
/// next lookup makes a single attempt instead of sleeping ~63 ms to reach the
/// same answer. It still attempts, which is what keeps a condition that lifts
/// from becoming permanent — see [`ValuesCache::retry_did_not_help_at`].
fn retry_up_to<T>(
    attempts: usize,
    mut attempt: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let mut backoff = std::time::Duration::from_millis(1);
    for _ in 1..attempts {
        match attempt() {
            Err(err) if is_transiently_unavailable(&err) => {
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(TRANSIENT_IO_MAX_BACKOFF);
            }
            settled => return settled,
        }
    }
    attempt()
}

/// Write the plaintext secrets store (`secrets.yaml`) so that only this account can read it
/// (PROV-F3).
///
/// A bare `std::fs::write` takes its mode from the process umask, and under the common `022`
/// that is `-rw-r--r--`: every provider key readable by any account that can traverse the home.
/// That was measured on a daemon with the keyring disabled, which is every unpackaged desktop
/// build, headless Linux, SSH, WSL and `biorouter serve`. So on unix:
///
/// - a missing folder is created `0700`;
/// - an existing file that others can read is tightened to `0600` first, so the old contents
///   stop being readable even when the write below fails;
/// - the new contents are written to a sibling staged `0600` (set on the open descriptor, so
///   no umask widens or narrows it), synced, and renamed into place, so no reader ever sees a
///   half-written store and the file never exists with a looser mode.
///
/// A `secrets.yaml` that is a link the person made on purpose (the store kept with other
/// dotfiles) is followed to the file it names, and that file is replaced; a dangling link is
/// replaced by the file itself.
///
/// Windows keeps the plain write: a file under the profile inherits the profile's owner-only
/// ACL, and a replace-by-rename there has the sharing races `install_staged_config` retries.
fn write_private_secrets_file(path: &Path, contents: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

        let target = match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
            }
            _ => path.to_path_buf(),
        };
        let parent = match target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        if !parent.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&parent)?;
        }
        if let Ok(metadata) = std::fs::metadata(&target) {
            if metadata.is_file() && metadata.permissions().mode() & 0o077 != 0 {
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))?;
            }
        }

        static NEXT_STAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nth = NEXT_STAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut name = std::ffi::OsString::from(".");
        name.push(
            target
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("secrets.yaml")),
        );
        name.push(format!(".{}.{nth}.tmp", std::process::id()));
        let staging = parent.join(name);

        let written = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staging)?;
            // The mode above is masked by the umask; this is not.
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&staging, &target)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&staging);
        }
        written
    }
    #[cfg(not(unix))]
    {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, contents)
    }
}

/// Test-only injection of the failure Windows produces while a sibling replaces
/// the config file's name.
///
/// Every field is a count of *attempts* to fail, applied per call, so an armed
/// read or rename fails that many times and then behaves normally — exactly the
/// shape [`retry_while_transiently_unavailable`] exists to absorb. Arming more
/// than [`TRANSIENT_IO_ATTEMPTS`] exhausts the budget and makes the operation
/// report the failure, which is how the give-up path stays testable too.
#[cfg(test)]
#[derive(Default)]
struct IoFaults {
    failing_read_attempts: std::sync::atomic::AtomicUsize,
    failing_rename_attempts: std::sync::atomic::AtomicUsize,
    /// Fails the open that creates a staging file — the step every write and
    /// every check that a write would land share. Arming the whole budget is a
    /// config directory that refuses new files, on every platform, which a mode
    /// only is on unix.
    failing_stage_attempts: std::sync::atomic::AtomicUsize,
    /// A write failure recorded the instant a writability check's staged write
    /// succeeds: the one interleaving in which that check would otherwise clear
    /// a failure it never tested.
    failure_recorded_mid_probe: Mutex<Option<String>>,
    /// Config content a "sibling" installs the instant an injected rename fault
    /// fires. That is the race the fault stands in for — our rename lost
    /// because another writer got there first — and it is the only way to reach
    /// the adopt-after-a-lost-write arm of
    /// [`Config::create_default_config_if_missing`] deterministically.
    sibling_lands_on_rename_fault: Mutex<Option<String>>,
}

#[cfg(test)]
impl IoFaults {
    /// The error CI reported, verbatim: `Os { code: 5, kind: PermissionDenied,
    /// message: "Access is denied." }`.
    fn access_denied() -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Access is denied.")
    }

    fn failing_reads(&self) -> usize {
        self.failing_read_attempts
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn failing_renames(&self) -> usize {
        self.failing_rename_attempts
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn failing_stages(&self) -> usize {
        self.failing_stage_attempts
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn take_failure_recorded_mid_probe(&self) -> Option<String> {
        self.failure_recorded_mid_probe.lock().unwrap().take()
    }

    /// Land the sibling's config, once, at the moment a rename fault fires.
    fn land_sibling_config(&self, at: &Path) {
        if let Some(content) = self.sibling_lands_on_rename_fault.lock().unwrap().take() {
            let _ = std::fs::write(at, content);
        }
    }
}

/// Test-only counts of what this instance actually did to the filesystem.
///
/// Separate from [`IoFaults`], which injects failures: these count successes,
/// and they exist because the properties worth asserting about the values
/// cache are all of the form *how many times did the disk get touched?*. A
/// test that only compares returned values cannot tell a cache hit from a
/// re-read that happened to agree, which is the assertion that matters here —
/// including for the retry budget, where the observable difference between
/// "reported the same error again" and "spent another ~63 ms first" is the
/// attempt count and nothing else.
#[cfg(test)]
#[derive(Default)]
struct IoProbe {
    /// Attempts made to read `config.yaml`, retries included.
    read_attempts: std::sync::atomic::AtomicUsize,
    /// Completed calls to [`Config::save_values`], successful or not.
    config_writes: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl IoProbe {
    fn note_read_attempt(&self) {
        self.read_attempts
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn note_config_write(&self) {
        self.config_writes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn read_attempts(&self) -> usize {
        self.read_attempts
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn config_writes(&self) -> usize {
        self.config_writes
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Config {
    /// Get the global configuration instance.
    ///
    /// This will initialize the configuration with the default path (~/.config/biorouter/config.yaml)
    /// if it hasn't been initialized yet.
    pub fn global() -> &'static Config {
        GLOBAL_CONFIG.get_or_init(|| {
            install_sandbox_settings();
            Config::default()
        })
    }

    /// [`Config::global`] if something has already initialized it, and `None`
    /// otherwise — **without** initializing it. A read of the cell and nothing
    /// else: no environment read, no file, no keyring.
    ///
    /// For the test binaries' sandbox guards (`biorouter`, `biorouter-cli`,
    /// `biorouter-server`), and nothing in production calls it. Public rather
    /// than `#[cfg(test)]` because the CLI and server test binaries link this
    /// crate built WITHOUT `cfg(test)`. `global()` cannot answer "was this
    /// frozen before `main`?": with the ctor's freeze missing, the guard's own
    /// call is the first touch, resolves the sandbox root the ctor has just
    /// set, and reports "sandboxed" — while a relocating test that got there
    /// first would have pinned every config write in the binary to its
    /// `TempDir`.
    #[doc(hidden)]
    pub fn global_if_initialized() -> Option<&'static Config> {
        GLOBAL_CONFIG.get()
    }

    /// Create a new configuration instance with custom paths
    ///
    /// This is primarily useful for testing or for applications that need
    /// to manage multiple configuration files.
    pub fn new<P: AsRef<Path>>(config_path: P, service: &str) -> Result<Self, ConfigError> {
        Ok(Config {
            config_path: config_path.as_ref().to_path_buf(),
            secrets: SecretStorage::Keyring {
                service: service.to_string(),
            },
            guard: Mutex::new(()),
            secrets_cache: Mutex::new(None),
            secrets_read: Mutex::new(()),
            values_cache: Mutex::new(ValuesCache::default()),
            values_read: Mutex::new(()),
            last_write_error: Mutex::new(WriteFailureRecord::default()),
            write_observer: std::sync::OnceLock::new(),
            #[cfg(test)]
            test_keyring_store: None,
            #[cfg(test)]
            io_faults: IoFaults::default(),
            #[cfg(test)]
            io_probe: IoProbe::default(),
        })
    }

    /// Create a new configuration instance with custom paths
    ///
    /// This is primarily useful for testing or for applications that need
    /// to manage multiple configuration files.
    pub fn new_with_file_secrets<P1: AsRef<Path>, P2: AsRef<Path>>(
        config_path: P1,
        secrets_path: P2,
    ) -> Result<Self, ConfigError> {
        Ok(Config {
            config_path: config_path.as_ref().to_path_buf(),
            secrets: SecretStorage::File {
                path: secrets_path.as_ref().to_path_buf(),
            },
            guard: Mutex::new(()),
            secrets_cache: Mutex::new(None),
            secrets_read: Mutex::new(()),
            values_cache: Mutex::new(ValuesCache::default()),
            values_read: Mutex::new(()),
            last_write_error: Mutex::new(WriteFailureRecord::default()),
            write_observer: std::sync::OnceLock::new(),
            #[cfg(test)]
            test_keyring_store: None,
            #[cfg(test)]
            io_faults: IoFaults::default(),
            #[cfg(test)]
            io_probe: IoProbe::default(),
        })
    }

    pub fn exists(&self) -> bool {
        self.config_path.exists()
    }

    pub fn clear(&self) -> Result<(), ConfigError> {
        let removed = std::fs::remove_file(&self.config_path);
        // The only write path that does not go through `save_values`, so it is
        // the only one that has to say so itself. Unconditional: a removal that
        // reports an error may still have happened.
        self.invalidate_values_cache();
        Ok(removed?)
    }

    pub fn path(&self) -> String {
        self.config_path.to_string_lossy().to_string()
    }

    /// The config file's path, for a caller that must read the file itself
    /// rather than through the cache (see `routes::config_management`'s
    /// config-read classifier).
    pub fn path_ref(&self) -> &Path {
        &self.config_path
    }

    /// The plaintext secrets file this configuration reads because
    /// `BIOROUTER_DISABLE_KEYRING` is set, or `None` while the system keychain
    /// is its store. With the variable set the keychain is never read, so a key
    /// saved there (the desktop app's Settings saves there) is not found
    /// (#521). Asking reads nothing.
    pub fn secrets_file_selected_by_environment(&self) -> Option<&Path> {
        match &self.secrets {
            SecretStorage::File { path } if env::var_os("BIOROUTER_DISABLE_KEYRING").is_some() => {
                Some(path)
            }
            _ => None,
        }
    }

    /// The config file's contents, parsed once and reused until the file moves.
    ///
    /// ⚠ **This is the hot path of the whole config layer.** Every
    /// [`Self::get_param`] lands here, and `get_param` is how
    /// `ModelConfig::new` resolves `max_tokens`, how the privacy tier resolver
    /// reads its six capability keys, how the extension map is rebuilt, and
    /// how the agent's turn loop reads its settings — so before this it was one
    /// `read_to_string` plus a full YAML parse per setting per lookup.
    ///
    /// Freshness is a `stat`, not a re-read: an external write (the CLI,
    /// `biorouter configure`, a hand edit) moves the file's [`FileStamp`] and
    /// the next lookup misses. Writes made *through this process* do not depend
    /// on that at all — [`Self::save_values`] invalidates explicitly.
    ///
    /// Shared rather than cloned because the mapping is the whole config file,
    /// and `get_param` wants one key out of it.
    fn load_shared(&self) -> Result<Arc<Mapping>, ConfigError> {
        if let Some(hit) = self.cached_if_fresh(FileStamp::of(&self.config_path)) {
            return Ok(hit);
        }

        // Cold. Exactly one caller performs the load; the rest queue here and
        // take what the winner leaves behind. The re-check inside the gate is
        // what makes that true, and on a MISSING config file it is what stops
        // the storm: without it every queued caller would go on to run the
        // create branch, and one needed file creation becomes N replacements of
        // it — the shape that failed `test (windows-latest)` in #197.
        let _single_flight = self.values_read.lock().unwrap_or_else(|e| e.into_inner());

        // Sampled again, now that it is our turn. The caller ahead of us may
        // have just CREATED the file, and the stamp we took before queueing
        // describes a state that is already gone — re-checking against it would
        // miss a cache entry that answers our question exactly.
        //
        // ⚠ Before the load and never after it. A writer landing between this
        // sample and the read leaves the entry filed under a stamp that is
        // OLDER than its contents, which costs a miss on the next lookup; filed
        // under a newer one it would serve the previous contents under the new
        // content's identity, and go on doing so.
        let stamp = FileStamp::of(&self.config_path);
        if let Some(hit) = self.cached_if_fresh(stamp) {
            return Ok(hit);
        }

        let values = match self.load_uncached() {
            Ok(values) => Arc::new(values),
            Err(err) => {
                // ⚠ The FAILURE IS NOT CACHED — only the verdict that retrying
                // at this file state did not help, so the next lookup makes one
                // attempt instead of eight. Holding the error itself would
                // outlive the conditions that produce it (a scanner with the
                // file open, `EMFILE`, `EIO`) and hand every caller a refusal
                // they all swallow.
                self.note_that_retrying_did_not_help(stamp);
                return Err(err);
            }
        };
        self.forget_that_retrying_did_not_help();

        // ⚠ A load that CHANGED the file files nothing. `load_uncached` writes
        // — it creates a missing config, restores a backup over one, and
        // replaces one that will not parse — so its result describes the state
        // it produced, not the state it was handed, and storing it under the
        // latter would answer for a file that no longer looks like that. The
        // commonest instance is also the most obviously wrong one: the create
        // branch would otherwise cache "the file is absent, the values are the
        // default" *after* making the file exist.
        if FileStamp::of(&self.config_path) == stamp {
            self.values_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .parsed = Some(CachedConfig {
                stamp,
                values: Arc::clone(&values),
            });
        }
        Ok(values)
    }

    /// Attempts the next read of `config.yaml` should get.
    ///
    /// [`TRANSIENT_IO_ATTEMPTS`] normally; **one** when a read already spent
    /// the whole budget at this exact file state and still failed. That is the
    /// cached verdict #197's follow-up asked for, and the reason it is a budget
    /// rather than a stored error is in [`ValuesCache::retry_did_not_help_at`].
    fn read_attempt_budget(&self) -> usize {
        let cache = self.values_cache.lock().unwrap_or_else(|e| e.into_inner());
        match cache.retry_did_not_help_at {
            Some(known) if FileStamp::of(&self.config_path) == Some(known) => 1,
            _ => TRANSIENT_IO_ATTEMPTS,
        }
    }

    fn note_that_retrying_did_not_help(&self, stamp: Option<FileStamp>) {
        self.values_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retry_did_not_help_at = stamp;
    }

    fn forget_that_retrying_did_not_help(&self) {
        self.values_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retry_did_not_help_at = None;
    }

    /// The parsed config, if it was produced by the file state in `stamp`.
    fn cached_if_fresh(&self, stamp: Option<FileStamp>) -> Option<Arc<Mapping>> {
        let cache = self.values_cache.lock().unwrap_or_else(|e| e.into_inner());
        let cached = cache.parsed.as_ref()?;
        (cached.stamp == stamp).then(|| Arc::clone(&cached.values))
    }

    /// Drop the parsed-config cache so the next read consults the disk.
    ///
    /// Every write this process makes goes through [`Self::save_values`], which
    /// calls this — so the only callers that need it are the ones that change
    /// the file some other way ([`Self::clear`]) and the ones that deliberately
    /// want to re-derive from disk (`POST /config/recover`).
    pub fn invalidate_values_cache(&self) {
        // Including the retry verdict: it is a claim about a file state, and
        // the caller is telling us that state is no longer what we think.
        *self.values_cache.lock().unwrap_or_else(|e| e.into_inner()) = ValuesCache::default();
    }

    /// The error of the outstanding write failure, if any — the string view of
    /// [`Self::outstanding_write_failure`], and checked against the disk the
    /// same way. Use that one to learn what the failure means for the values
    /// in use.
    pub fn last_write_error(&self) -> Option<String> {
        self.outstanding_write_failure()
            .map(ConfigWriteFailure::into_error)
    }

    /// An **outstanding** failure to write the config file, checked against
    /// the file as it is now.
    ///
    /// Every arm of the recovery in [`Self::load_uncached`] that writes records
    /// its failure through [`Self::record_config_write_error`] — creating a
    /// config that is missing, replacing one that will not parse, and
    /// **restoring a backup over one that will not parse**. The last of those
    /// is the arm a corrupted `config.yaml` with a usable `.bak` beside it
    /// actually takes, and it was the one that said nothing: `POST
    /// /config/recover` answered "Recovered 23 keys" for a file it had just
    /// failed to write, while the corrupt bytes were still on disk.
    ///
    /// Outstanding, not historical, and a record is retired two ways.
    /// [`Self::save_values`] clears it the moment a write succeeds, and this
    /// clears it once the failure has stopped being true WITHOUT anything
    /// having written: the config loads, and a write to it would land.
    ///
    /// ⚠ The second way is not a refinement of the first. A config that loads
    /// needs no recovery, so the reload `POST /config/recover` forces writes
    /// nothing, and a record that waited for a write outlived its cause —
    /// finding F2 of the 2026-09-10 QA run: permissions restored and the file
    /// repaired, three consecutive recoveries still answered `persisted: false`
    /// with the stale `Permission denied`. A config directory can be unwritable
    /// at start-up (an unmounted volume, a full disk) and fine a minute later,
    /// and a false version of this message is worse than none.
    ///
    /// What the check costs, and why it takes this shape:
    /// - **No record, no I/O.** A healthy config answers from memory, so any
    ///   surface may ask as often as it likes.
    /// - **A config that does not load keeps its record, however writable its
    ///   directory has become.** What the record says is still true — the
    ///   values in use exist only in this process — and the next reload runs
    ///   the recovery that is the actual fix, whose write then clears it.
    ///   Clearing on a writable directory alone would make M9 silent again.
    /// - **A config that loads is probed** — see [`Self::probe_config_write`],
    ///   which does everything a write does except change the file. A probe
    ///   that still fails re-records what failed NOW, as
    ///   [`ConfigWriteFailure::NotWritable`]: the values in use are the file's,
    ///   and only a change made in this session is at risk.
    ///
    /// Reported here rather than returned, because [`Self::load`] must keep
    /// answering: a config directory that cannot be written is an environment
    /// problem, and turning it into a hard failure would break start-up on the
    /// exact path #188 and #197 spent two PRs making survivable. What was wrong
    /// was that it was *silent* — the write error was logged per attempt at
    /// best and otherwise discarded, so an install running entirely on
    /// in-memory defaults looked identical to a healthy one.
    pub fn outstanding_write_failure(&self) -> Option<ConfigWriteFailure> {
        let (recorded_error, recorded) = {
            let slot = self
                .last_write_error
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (slot.error.clone()?, slot.recorded)
        };

        let Some(on_disk) = self
            .read_config_file()
            .ok()
            .filter(|content| parse_yaml_content(content).is_ok())
        else {
            return Some(ConfigWriteFailure::ValuesInMemoryOnly(recorded_error));
        };

        if let Err(still_failing) = self.probe_config_write(on_disk.as_bytes()) {
            tracing::debug!(
                "config.yaml loads but still cannot be written: {}",
                still_failing.for_log()
            );
            let error = still_failing.to_string();
            let mut slot = self
                .last_write_error
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            slot.error = Some(error.clone());
            slot.recorded += 1;
            return Some(ConfigWriteFailure::NotWritable(error));
        }

        // The file loads and a write to it would land, so every clause of the
        // warning has stopped being true — but only for the failure this
        // checked. One recorded while the probe ran was never tested, so it
        // stands, and is reported as a failure to write a file that loads,
        // which is what was just observed.
        let mut slot = self
            .last_write_error
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.recorded == recorded {
            slot.error = None;
        }
        slot.error.clone().map(ConfigWriteFailure::NotWritable)
    }

    /// Record a failed config write, logging the first one loudly.
    ///
    /// `what` names the values the failed write was carrying — a default
    /// config, or a backup being restored — so the one log line keeps the arm's
    /// context. It is not in the recorded message: that is read by
    /// `POST /config/recover`, whose reader wants to know their settings are
    /// not persisting and why, not which internal branch noticed.
    ///
    /// Loud once, not per call: before the cache above this was reached on
    /// every `get_param`, and an error line per settings lookup is noise that
    /// buries itself. Counted every time, so a check that found the file
    /// writable again can tell whether the failure it would clear is still
    /// the one it checked.
    fn record_config_write_error(&self, error: &ConfigError, what: &str) {
        let message = error.to_string();
        let mut slot = self
            .last_write_error
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.error.is_none() {
            tracing::error!(
                "Failed to write {} to {}: {}. Biorouter will run on in-memory values; \
                 settings changed in this session will not persist.",
                what,
                self.config_path.display(),
                error.for_log()
            );
        } else {
            tracing::debug!("Failed to write {} again: {}", what, error.for_log());
        }
        slot.error = Some(message);
        slot.recorded += 1;
    }

    fn load(&self) -> Result<Mapping, ConfigError> {
        Ok((*self.load_shared()?).clone())
    }

    fn load_uncached(&self) -> Result<Mapping, ConfigError> {
        if self.config_path.exists() {
            match self.load_values_with_recovery() {
                Ok(values) => return Ok(values),
                // The file was there for the existence check and gone by the
                // time the read reached it: another writer is installing its
                // own copy right now. That is the missing-config case below,
                // not a failure to report to a caller who only asked for a key.
                Err(ConfigError::FileError(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                    tracing::debug!(
                        "config file disappeared between the existence check and the read; \
                         treating it as missing"
                    );
                }
                Err(other) => return Err(other),
            }
        }

        // Config file doesn't exist, try to recover from backup first
        tracing::info!("Config file doesn't exist, attempting recovery from backup");

        if let Ok(backup_values) = self.try_restore_from_backup() {
            // See the note on the same line in `load_values_with_recovery`: the
            // values are recovered, which is not the same as written back.
            tracing::info!("Recovered config values from a backup");
            return Ok(backup_values);
        }

        // No backup available, create a default config
        tracing::info!("No backup found, creating default configuration");

        // Try to load from init-config.yaml if it exists, otherwise use empty config
        let default_config = self.load_init_config_if_exists().unwrap_or_default();

        self.create_default_config_if_missing(default_config)
    }

    /// Read the config file, tolerating a name another writer is replacing.
    ///
    /// Every read of `config.yaml` on the load path goes through here. See
    /// [`is_transiently_unavailable`] for what it is tolerating and why an
    /// unmediated `read_to_string` is not enough on Windows.
    fn read_config_file(&self) -> std::io::Result<String> {
        #[cfg(test)]
        let mut faults = self.io_faults.failing_reads();
        retry_up_to(self.read_attempt_budget(), || {
            #[cfg(test)]
            {
                self.io_probe.note_read_attempt();
                if faults > 0 {
                    faults -= 1;
                    return Err(IoFaults::access_denied());
                }
            }
            std::fs::read_to_string(&self.config_path)
        })
    }

    /// The same tolerance for a file that is not `config.yaml` (a backup).
    fn read_file_tolerantly(path: &Path) -> std::io::Result<String> {
        retry_while_transiently_unavailable(|| std::fs::read_to_string(path))
    }

    /// Move a staged write onto the config file, tolerating the failure a
    /// concurrent replacement of the same name produces.
    fn install_staged_config(&self, staged: &Path) -> std::io::Result<()> {
        #[cfg(test)]
        let mut faults = self.io_faults.failing_renames();
        retry_while_transiently_unavailable(|| {
            #[cfg(test)]
            {
                if faults > 0 {
                    faults -= 1;
                    self.io_faults.land_sibling_config(&self.config_path);
                    return Err(IoFaults::access_denied());
                }
            }
            std::fs::rename(staged, &self.config_path)
        })
    }

    /// The config file's contents, if it is there and parses.
    ///
    /// `None` covers "not there" and "there but unreadable or unparseable"
    /// alike, because every caller uses it to answer one question — *did
    /// somebody else already create this file?* — for which those two are the
    /// same answer.
    fn adopt_existing_config(&self) -> Option<Mapping> {
        if !self.config_path.exists() {
            return None;
        }
        parse_yaml_content(&self.read_config_file().ok()?).ok()
    }

    /// Install `default_config` as the config file **only if nobody else has**.
    ///
    /// Every thread that reaches [`Self::load`] while `config.yaml` does not
    /// exist arrives here, and at start-up that is all of them at once. Each
    /// one used to stage its own copy of the same default and `rename` it over
    /// whatever was there — so a directory needing one file created got N
    /// replacements of it instead.
    ///
    /// On unix that is merely wasteful. On Windows a replacement makes the
    /// destination's NAME briefly unopenable, so the readers racing those
    /// replacements got `ERROR_ACCESS_DENIED` — which is how
    /// `test (windows-latest)` came to fail
    /// `a_startup_storm_on_a_missing_config_never_reports_anything_but_not_found`
    /// with "Access is denied." on a key nobody had set.
    ///
    /// The re-check is not a lock and does not need to be. The window it leaves
    /// open is closed by the second arm: a write that loses to a sibling is
    /// answered by reading what the sibling wrote, never by reporting failure.
    fn create_default_config_if_missing(
        &self,
        default_config: Mapping,
    ) -> Result<Mapping, ConfigError> {
        if let Some(existing) = self.adopt_existing_config() {
            tracing::debug!("Config file was created by another writer first; adopting it");
            return Ok(existing);
        }

        match self.save_values(default_config.clone()) {
            Ok(()) => {
                Self::log_default_config_created(&default_config);
                Ok(default_config)
            }
            Err(write_error) => {
                if let Some(existing) = self.adopt_existing_config() {
                    tracing::info!(
                        "Could not write the default config ({}), but another writer \
                         installed one; adopting it",
                        write_error
                    );
                    return Ok(existing);
                }
                // Nobody else installed one either, so this is a real failure to
                // write — not a lost race — and it is the only arm of this
                // function that should say so. Recorded rather than returned:
                // see `last_write_error`.
                self.record_config_write_error(&write_error, "the default config");
                // Even if we can't write to disk, return config so app can still run
                Ok(default_config)
            }
        }
    }

    fn log_default_config_created(default_config: &Mapping) {
        if default_config.is_empty() {
            tracing::info!("Created fresh empty config file");
        } else {
            tracing::info!(
                "Created fresh config file from init-config.yaml with {} keys",
                default_config.len()
            );
        }
    }

    pub fn all_values(&self) -> Result<HashMap<String, Value>, ConfigError> {
        self.load_shared().map(|m| {
            HashMap::from_iter(m.iter().filter_map(|(k, v)| {
                k.as_str()
                    .map(|k| k.to_string())
                    .zip(serde_json::to_value(v).ok())
            }))
        })
    }

    /// Overwrite a config file that could not be used with a fresh default.
    ///
    /// ⚠ Unlike [`Self::create_default_config_if_missing`] this **replaces**
    /// what is on disk, so it belongs only to the recovery path below, where
    /// the file exists, does not parse, and no backup could be restored. Using
    /// it for a config that is merely *absent* is what made every thread in a
    /// start-up storm a writer.
    fn replace_unusable_config_with_default(
        &self,
        default_config: Mapping,
    ) -> Result<Mapping, ConfigError> {
        // Try to write the default config to disk
        match self.save_values(default_config.clone()) {
            Ok(_) => {
                Self::log_default_config_created(&default_config);
                Ok(default_config)
            }
            Err(write_error) => {
                // Unconditional here, unlike the create path above: this is
                // reached only when the file EXISTS, does not parse, and no
                // backup could be restored, so there is no sibling whose write
                // we could be losing to — a failure here is always a failure.
                self.record_config_write_error(
                    &write_error,
                    "a fresh default config over one that would not parse",
                );
                // Even if we can't write to disk, return config so app can still run
                Ok(default_config)
            }
        }
    }

    fn load_values_with_recovery(&self) -> Result<Mapping, ConfigError> {
        let file_content = self.read_config_file()?;

        match parse_yaml_content(&file_content) {
            Ok(values) => Ok(values),
            Err(parse_error) => {
                tracing::warn!(
                    "Config file appears corrupted, attempting recovery: {}",
                    parse_error.for_log()
                );

                // Try to recover from backup
                if let Ok(backup_values) = self.try_restore_from_backup() {
                    // "Recovered", not "restored": `try_restore_from_backup`
                    // answers `Ok` when the backup PARSED, which is a different
                    // claim from having written it over the corrupt file. It
                    // logs which of those happened itself, and this line used to
                    // say "Successfully restored config from backup"
                    // immediately after its error saying the opposite.
                    tracing::info!("Recovered config values from a backup");
                    return Ok(backup_values);
                }

                // Last resort: create a fresh default config file
                tracing::error!(
                    "Could not recover config file, creating fresh default configuration. Original error: {}",
                    parse_error.for_log()
                );

                let default_config = self.load_init_config_if_exists().unwrap_or_default();

                self.replace_unusable_config_with_default(default_config)
            }
        }
    }

    fn try_restore_from_backup(&self) -> Result<Mapping, ConfigError> {
        let backup_paths = self.get_backup_paths();

        for backup_path in backup_paths {
            if backup_path.exists() {
                match Self::read_file_tolerantly(&backup_path) {
                    Ok(backup_content) => {
                        match parse_yaml_content(&backup_content) {
                            Ok(values) => {
                                // Successfully parsed backup, restore it as the main config
                                match self.save_values(values.clone()) {
                                    Ok(()) => {
                                        tracing::info!(
                                            "Restored config from backup: {:?}",
                                            backup_path
                                        );
                                    }
                                    Err(write_error) => {
                                        // A sibling may have installed a usable
                                        // config while our write was failing —
                                        // the same lost race
                                        // `create_default_config_if_missing`
                                        // answers by adopting, and reachable
                                        // here only from the MISSING-file arm of
                                        // `load_uncached`. When the file is
                                        // there and corrupt this parses nothing
                                        // and answers `None`, which is the case
                                        // below and must still be recorded.
                                        if let Some(existing) = self.adopt_existing_config() {
                                            tracing::info!(
                                                "Could not restore the backup ({}), but another \
                                                 writer installed a usable config; adopting it",
                                                write_error.for_log()
                                            );
                                            return Ok(existing);
                                        }
                                        // ⚠ RECORDED, not merely logged. This
                                        // arm is the one a corrupted
                                        // `config.yaml` with a usable `.bak`
                                        // beside it actually takes, and it was
                                        // the only recovery arm that reported
                                        // nothing — so a `POST /config/recover`
                                        // against a config directory it could
                                        // not write answered "Recovered 23
                                        // keys" and stopped, while the corrupt
                                        // bytes were still on disk and every
                                        // recovered key lived only in memory.
                                        self.record_config_write_error(
                                            &write_error,
                                            "the restored backup",
                                        );
                                    }
                                }
                                return Ok(values);
                            }
                            Err(e) => {
                                tracing::warn!(
                                    "Backup file {:?} is also corrupted: {}",
                                    backup_path,
                                    e.for_log()
                                );
                                continue;
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!("Could not read backup file {:?}: {}", backup_path, e);
                        continue;
                    }
                }
            }
        }

        Err(ConfigError::NotFound("No valid backup found".to_string()))
    }

    // Get list of backup file paths in order of preference
    fn get_backup_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();

        // Primary backup (created by backup_config endpoint)
        if let Some(file_name) = self.config_path.file_name() {
            let mut backup_name = file_name.to_os_string();
            backup_name.push(".bak");
            paths.push(self.config_path.with_file_name(backup_name));
        }

        // Timestamped backups
        for i in 1..=5 {
            if let Some(file_name) = self.config_path.file_name() {
                let mut backup_name = file_name.to_os_string();
                backup_name.push(format!(".bak.{}", i));
                paths.push(self.config_path.with_file_name(backup_name));
            }
        }

        paths
    }

    fn load_init_config_if_exists(&self) -> Result<Mapping, ConfigError> {
        load_init_config_from_workspace()
    }

    /// A staging path for one write, unique to this call.
    ///
    /// ⚠ **Never a fixed name.** It was `config.tmp` — one path shared by every
    /// writer in every process — and that is a correctness bug, not untidiness,
    /// because `save_values` holds an **exclusive lock** on whatever it opens
    /// there. Two concurrent writers interleave like this:
    ///
    /// 1. A and B both open the shared `config.tmp`; A wins the lock.
    /// 2. A writes, closes, and renames `config.tmp` onto `config.yaml`.
    /// 3. B's handle is still open on that same file object — which is now
    ///    `config.yaml` — and B's `lock_exclusive` succeeds on it.
    ///
    /// So a writer ends up holding an exclusive lock on the live config file.
    /// On unix `fs2` uses `flock`, which is advisory, and readers never notice.
    /// On Windows it is `LockFileEx`, which is **mandatory**: a concurrent
    /// `read_to_string` of that file fails with `ERROR_LOCK_VIOLATION`. That is
    /// how a `ModelConfig::new` in an unrelated test came back `Err` and
    /// panicked `test (windows-latest)` twice in one day — always in the first
    /// ~100 ms of the job's first test binary, the one window in which
    /// `config.yaml` does not exist yet and every thread races to create it.
    /// See the long note above `validate_max_tokens` in `model.rs`.
    ///
    /// Per process AND per call: the pid separates the daemon, the CLI and the
    /// Electron host (which `privacy::master_switch` already had to reason
    /// about), and the counter separates threads inside one of them.
    fn staging_path(&self) -> PathBuf {
        static NEXT_STAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nth = NEXT_STAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut name = self
            .config_path
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("config.yaml"))
            .to_os_string();
        name.push(format!(".{}.{nth}.tmp", std::process::id()));
        self.config_path.with_file_name(name)
    }

    /// Stage `content` at `temp_path` the way every config write does: created
    /// fresh, exclusively locked, written, and synced to disk before anything
    /// is renamed into place.
    ///
    /// Shared by [`Self::save_values`] and [`Self::probe_config_write`], so the
    /// check that decides whether a recorded write failure still holds fails
    /// exactly where a real write would.
    fn stage_config(&self, temp_path: &Path, content: &[u8]) -> Result<(), ConfigError> {
        #[cfg(test)]
        let mut faults = self.io_faults.failing_stages();
        // Retried for the same reason the rename in `save_values` is: a virus
        // scanner or indexer holding a freshly created file open makes this
        // fail with the same transient "Access is denied." on Windows, and the
        // staging name is ours alone, so a failure here is never contention
        // with another Biorouter writer.
        let mut file = retry_while_transiently_unavailable(|| {
            #[cfg(test)]
            {
                if faults > 0 {
                    faults -= 1;
                    return Err(IoFaults::access_denied());
                }
            }
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(temp_path)
        })?;

        // Acquire an exclusive lock
        file.lock_exclusive()
            .map_err(|e| ConfigError::LockError(e.to_string()))?;

        // Write the contents using the same file handle
        file.write_all(content)?;
        file.sync_all()?;

        // Unlock is handled automatically when file is dropped
        Ok(())
    }

    /// Whether a write to `config.yaml` would land right now — found out
    /// without making one.
    ///
    /// Everything [`Self::save_values`] does that can fail is done for real,
    /// up to the step that would change the file: the same staging path, the
    /// same open, lock, write and sync, carrying the file's own bytes. Then the
    /// staged file is REMOVED instead of renamed into place. On unix that rename
    /// asks the directory's permission, not the file's, and staging has just
    /// exercised exactly that. What it cannot see — an immutable flag, a sticky
    /// directory owned by someone else — is not modelled; a write refused for
    /// one of those still fails loudly to its own caller.
    ///
    /// ⚠ Never renamed, though installing a staged copy of the file's own
    /// bytes would be the more literal test. That moves `config.yaml`'s stamp,
    /// which `catalog::spawn_config_watcher` publishes to the app as an outside
    /// change, and a write from another process landing between our read and
    /// our rename would be reverted by bytes that never saw it. A check has no
    /// business doing either.
    ///
    /// ⚠ On Windows the step left out CAN fail when this passes: a read-only
    /// `config.yaml` refuses to be replaced — `MoveFileExW` answers
    /// `ERROR_ACCESS_DENIED`, and std's `FileRenameInfoEx` fallback does not
    /// ask to ignore the attribute — so there the attribute is checked too. Not
    /// on unix, where a `0o444` file in a writable directory is replaced
    /// without complaint and the check would report a failure `save_values`
    /// does not have.
    fn probe_config_write(&self, content: &[u8]) -> Result<(), ConfigError> {
        #[cfg(windows)]
        if std::fs::metadata(&self.config_path)?
            .permissions()
            .readonly()
        {
            return Err(ConfigError::FileError(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "config.yaml is read-only",
            )));
        }

        let temp_path = self.staging_path();
        let staged = self.stage_config(&temp_path, content);

        #[cfg(test)]
        if let Some(failure) = self.io_faults.take_failure_recorded_mid_probe() {
            self.record_config_write_error(
                &ConfigError::DirectoryError(failure),
                "a config (injected while a writability check probed)",
            );
        }

        // Removed however far staging got. One that cannot be removed is litter
        // rather than a wrong answer — the question was whether a write would
        // land, and the part of one that can fail has already answered it.
        let removed =
            retry_while_transiently_unavailable(|| match std::fs::remove_file(&temp_path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                removed => removed,
            });
        if let Err(e) = removed {
            tracing::warn!(
                "Could not remove {} after checking that the config can be written: {}",
                temp_path.display(),
                e
            );
        }
        staged
    }

    /// Tell `observer` the names of the keys every later write to this
    /// configuration changes, never their values: `config.yaml` writes
    /// ([`Self::save_values`], the one choke point every setting write passes),
    /// secret writes, and custom provider or provider profile definitions (by
    /// the definition's file stem: the custom provider id, or the profile's
    /// `provider@alias`). Returns false when an observer is already set; there
    /// is one per configuration.
    ///
    /// ⚠ The observer runs inside the write, with this configuration's writer
    /// lock held. It must not read or write this `Config` (that would deadlock)
    /// and should do no more than record the names; `model_setup`'s observer
    /// writes a changed-at marker per name and publishes a catalog change.
    pub fn observe_writes(&self, observer: ConfigWriteObserver) -> bool {
        self.write_observer.set(observer).is_ok()
    }

    fn notify_written(&self, mut names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        names.sort();
        names.dedup();
        if let Some(observer) = self.write_observer.get() {
            observer(&names);
        }
    }

    /// The top-level keys whose value differs between `before` and `after`,
    /// including keys only one of them holds.
    fn changed_keys(before: &Mapping, after: &Mapping) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for (key, value) in after {
            if before.get(key) != Some(value) {
                names.extend(key.as_str().map(str::to_string));
            }
        }
        for key in before.keys() {
            if !after.contains_key(key) {
                names.extend(key.as_str().map(str::to_string));
            }
        }
        names
    }

    fn save_values(&self, values: Mapping) -> Result<(), ConfigError> {
        #[cfg(test)]
        self.io_probe.note_config_write();

        // What the file held before this write, read only when someone observes
        // writes, so the observer can be told which keys changed. Best effort:
        // a file that cannot be read or parsed counts as empty, which reports
        // every key written as changed (a stale result dropped, never kept).
        let before: Option<Mapping> = self.write_observer.get().map(|_| {
            SavedFile::read(&self.config_path)
                .ok()
                .and_then(|saved| {
                    saved
                        .bytes()
                        .and_then(|bytes| serde_yaml::from_slice::<Mapping>(bytes).ok())
                })
                .unwrap_or_default()
        });
        let changed = before
            .as_ref()
            .map(|before| Self::changed_keys(before, &values))
            .unwrap_or_default();

        // Create backup before writing new config
        self.create_backup_if_needed()?;

        // Convert to YAML for storage
        let yaml_value = serde_yaml::to_string(&values)?;

        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ConfigError::DirectoryError(e.to_string()))?;
        }

        // Write to a temporary file first for atomic operation
        let temp_path = self.staging_path();

        let staged = (|| -> Result<(), ConfigError> {
            self.stage_config(&temp_path, yaml_value.as_bytes())?;

            // Replace the original file. Atomic on unix; on Windows the
            // destination NAME is briefly unopenable while it happens, and a
            // second writer landing in that window is answered "Access is
            // denied." rather than made to wait — hence the retry.
            self.install_staged_config(&temp_path)?;
            Ok(())
        })();

        // A per-call staging path cannot be reused by the next attempt, so a
        // failure that leaves it behind leaves litter in the user's config
        // directory forever. Removing it is best-effort: the write already
        // failed and that is the error worth reporting.
        if staged.is_err() {
            let _ = std::fs::remove_file(&temp_path);
        }

        // Every write this process makes passes through here, which is what
        // lets the read path treat its cache as fresh until the file's stamp
        // moves — an mtime has a resolution, and two writes inside one tick
        // would otherwise be one write as far as a reader could tell.
        //
        // Unconditional, including on failure: the point of invalidating is to
        // stop asserting what is on disk, and a write that reports an error is
        // precisely the case where this process is least sure.
        //
        // ⚠ Invalidation belongs HERE and not in `set_param`. Three of this
        // function's seven callers do not hold `guard`, and all three of those
        // are inside `load`'s own write paths.
        self.invalidate_values_cache();

        if staged.is_ok() {
            // A write just succeeded, so "the config file could not be written"
            // has stopped being true. One of the two ways a record is retired;
            // `outstanding_write_failure` is the other, for a failure that stops
            // being true with NO write — a config repaired from outside loads,
            // needs no recovery, and so is never written by the reload
            // `/config/recover` forces. Waiting for this clear alone is how a
            // config directory that was briefly unwritable came to be warned
            // about for the rest of the process's life (finding F2).
            self.last_write_error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .error = None;
            self.notify_written(changed);
        }

        staged
    }

    pub fn initialize_if_empty(&self, values: Mapping) -> Result<(), ConfigError> {
        let _guard = self.guard.lock().unwrap();
        if !self.exists() {
            self.save_values(values)
        } else {
            Ok(())
        }
    }

    // Create backup of current config file if it exists and is valid
    fn create_backup_if_needed(&self) -> Result<(), ConfigError> {
        if !self.config_path.exists() {
            return Ok(());
        }

        // Check if current config is valid before backing it up
        let current_content = match Self::read_file_tolerantly(&self.config_path) {
            Ok(content) => content,
            // Gone between the existence check above and this read: another
            // writer is replacing it. There is nothing to back up, and nothing
            // wrong — failing here would fail the caller's `set_param`.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        if parse_yaml_content(&current_content).is_err() {
            // Don't back up corrupted files
            return Ok(());
        }

        // Rotate existing backups
        self.rotate_backups()?;

        // Create new backup
        if let Some(file_name) = self.config_path.file_name() {
            let mut backup_name = file_name.to_os_string();
            backup_name.push(".bak");
            let backup_path = self.config_path.with_file_name(backup_name);

            if let Err(e) = std::fs::copy(&self.config_path, &backup_path) {
                tracing::warn!("Failed to create config backup: {}", e);
                // Don't fail the entire operation if backup fails
            } else {
                tracing::debug!("Created config backup: {:?}", backup_path);
            }
        }

        Ok(())
    }

    // Rotate backup files to keep the most recent ones
    fn rotate_backups(&self) -> Result<(), ConfigError> {
        if let Some(file_name) = self.config_path.file_name() {
            // Move .bak.4 to .bak.5, .bak.3 to .bak.4, etc.
            for i in (1..5).rev() {
                let mut current_backup = file_name.to_os_string();
                current_backup.push(format!(".bak.{}", i));
                let current_path = self.config_path.with_file_name(&current_backup);

                let mut next_backup = file_name.to_os_string();
                next_backup.push(format!(".bak.{}", i + 1));
                let next_path = self.config_path.with_file_name(&next_backup);

                if current_path.exists() {
                    let _ = std::fs::rename(&current_path, &next_path);
                }
            }

            // Move .bak to .bak.1
            let mut backup_name = file_name.to_os_string();
            backup_name.push(".bak");
            let backup_path = self.config_path.with_file_name(&backup_name);

            if backup_path.exists() {
                let mut backup_1_name = file_name.to_os_string();
                backup_1_name.push(".bak.1");
                let backup_1_path = self.config_path.with_file_name(&backup_1_name);
                let _ = std::fs::rename(&backup_path, &backup_1_path);
            }
        }

        Ok(())
    }

    pub fn all_secrets(&self) -> Result<HashMap<String, Value>, ConfigError> {
        let mut values = self.all_secrets_including_profiles()?;
        values.retain(|key, _| !is_reserved_profile_key(key));
        Ok(values)
    }

    fn all_secrets_including_profiles(&self) -> Result<HashMap<String, Value>, ConfigError> {
        // Plaintext secrets.yaml stays uncached so hand edits are picked up
        // immediately; reading it is cheap and never prompts.
        if matches!(self.secrets, SecretStorage::File { .. }) {
            return self.read_all_secrets_uncached();
        }

        if let Some(cached) = self.secrets_cache.lock().unwrap().clone() {
            return Ok(cached);
        }
        // Cold. Exactly one caller performs the store read; the rest queue here
        // and take the cache the winner leaves behind. The re-check inside the
        // gate is what makes that true -- without it every queued caller would
        // proceed to read once it acquired the gate, serialising the storm
        // rather than collapsing it.
        let _single_flight = self.secrets_read.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = self.secrets_cache.lock().unwrap().clone() {
            return Ok(cached);
        }
        let values = self.read_all_secrets_uncached()?;
        *self.secrets_cache.lock().unwrap() = Some(values.clone());
        Ok(values)
    }

    /// Drop the in-memory secrets cache so the next access re-reads the
    /// backing store (e.g. after another process is known to have written).
    pub fn invalidate_secrets_cache(&self) {
        *self.secrets_cache.lock().unwrap() = None;
    }

    fn read_all_secrets_uncached(&self) -> Result<HashMap<String, Value>, ConfigError> {
        match &self.secrets {
            SecretStorage::Keyring { service } => {
                let result =
                    self.handle_keyring_operation(|| self.keyring_read_blob(service), None);

                match result {
                    Ok(content) => {
                        let values: HashMap<String, Value> = serde_json::from_str(&content)?;
                        Ok(values)
                    }
                    Err(ConfigError::FallbackToFileStorage) => self.fallback_to_file_storage(),
                    Err(ConfigError::KeyringError(msg))
                        if msg.contains("No entry found")
                            || msg.contains("No matching entry found") =>
                    {
                        Ok(HashMap::new())
                    }
                    Err(e) => Err(e),
                }
            }
            SecretStorage::File { path } => self.read_secrets_from_file(path),
        }
    }

    /// Parse an environment variable value into a JSON Value.
    ///
    /// This function tries to intelligently parse environment variable values:
    /// 1. First attempts JSON parsing (for structured data)
    /// 2. If that fails, tries primitive type parsing for common cases
    /// 3. Falls back to string if nothing else works
    fn parse_env_value(val: &str) -> Result<Value, ConfigError> {
        // First try JSON parsing - this handles quoted strings, objects, arrays, etc.
        if let Ok(json_value) = serde_json::from_str(val) {
            return Ok(json_value);
        }

        let trimmed = val.trim();

        match trimmed.to_lowercase().as_str() {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            _ => {}
        }

        if let Ok(int_val) = trimmed.parse::<i64>() {
            return Ok(Value::Number(int_val.into()));
        }

        if let Ok(float_val) = trimmed.parse::<f64>() {
            if let Some(num) = serde_json::Number::from_f64(float_val) {
                return Ok(Value::Number(num));
            }
        }

        Ok(Value::String(val.to_string()))
    }

    // check all possible places for a parameter
    pub fn get(&self, key: &str, is_secret: bool) -> Result<Value, ConfigError> {
        if is_secret {
            self.get_secret(key)
        } else {
            self.get_param(key)
        }
    }

    // save a parameter in the appropriate location based on if it's secret or not
    pub fn set<V>(&self, key: &str, value: &V, is_secret: bool) -> Result<(), ConfigError>
    where
        V: Serialize,
    {
        if is_secret {
            self.set_secret(key, value)
        } else {
            self.set_param(key, value)
        }
    }

    /// Get a configuration value (non-secret).
    ///
    /// This will attempt to get the value from:
    /// 1. Environment variable with the exact key name
    /// 2. Configuration file
    ///
    /// The value will be deserialized into the requested type. This works with
    /// both simple types (String, i32, etc.) and complex types that implement
    /// serde::Deserialize.
    ///
    /// # Errors
    ///
    /// Returns a ConfigError if:
    /// - The key doesn't exist in either environment or config file
    /// - The value cannot be deserialized into the requested type
    /// - There is an error reading the config file
    ///
    /// ⚠ **Issue #56: `BIOROUTER_PRIVACY_TIERS` must never be read through this
    /// function**, and there is no exception list here because the rule is
    /// enforced from the other end — [`crate::privacy::load_privacy_tiers_from_config`]
    /// reads [`crate::privacy::master_switch`]'s own record instead, and a Task
    /// 30 gate greps this function's name out of it. The middle branch below
    /// resolves an environment variable, and the agent holds `developer__shell`:
    /// if the master privacy switch were env-readable then
    /// `BIOROUTER_PRIVACY_TIERS=off biorouterd`, or one line in the user's shell
    /// profile, would be a one-token disable of the control the agent is subject
    /// to.
    ///
    /// The single surviving read of that key out of `config.yaml` — Task 42's
    /// one-time migration — reads [`Self::all_values`] for the same reason, so
    /// the environment cannot reach it on the one start-up where it still
    /// matters.
    pub fn get_param<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Result<T, ConfigError> {
        let env_key = key.to_uppercase();
        if let Some(value) = crate::providers::provider_profiles::scoped_value(&env_key, false) {
            return Self::deserialize_profile_value(key, value);
        }
        // A task-local override (set during provider auto-detection) wins over
        // both env and the config file, but only within the probing task.
        if let Some(val) = override_lookup(&env_key) {
            let value = Self::parse_env_value(&val)?;
            return Ok(serde_json::from_value(value)?);
        }
        if let Ok(val) = env::var(&env_key) {
            let value = Self::parse_env_value(&val)?;
            return Ok(serde_json::from_value(value)?);
        }

        self.get_persisted_param(key)
    }

    /// What wins over `config.yaml` for `key` right now, in [`Self::get_param`]'s order: a
    /// provider profile's scoped value, then a task-local override, then the process
    /// environment. `None` means a read of `key` comes from the file (or its default), so a
    /// write to the file is what a reader sees.
    ///
    /// The settings registry asks this before it writes a `config` setting, and refuses
    /// when a shadow wins, because the file would change while the value in force did not.
    /// It mirrors `get_param`'s lookup on purpose; the tests below hold the two together.
    pub fn env_shadow(key: &str) -> Option<EnvShadow> {
        let env_key = key.to_uppercase();
        if crate::providers::provider_profiles::scoped_value(&env_key, false).is_some() {
            return Some(EnvShadow::ProviderProfile);
        }
        if override_lookup(&env_key).is_some() {
            return Some(EnvShadow::TaskOverride);
        }
        if env::var(&env_key).is_ok() {
            return Some(EnvShadow::Environment);
        }
        None
    }

    /// A setting's raw text, for a reader that parses the text itself: the environment
    /// variable exactly as set, else a task-local override, else the value in `config.yaml`
    /// written as text (`true`, `8`, a list joined with commas). `None` when none holds it,
    /// or when the variable is set but is not valid text, which the old environment-only
    /// readers also treated as unset.
    ///
    /// For the settings that were read only from the environment until the settings
    /// registry made them settable (S6). The environment still wins over everything, and
    /// each reader keeps its own parsing and default, so a process started with the variable
    /// behaves exactly as it did. Unlike [`Self::get_param`], a provider profile's scoped
    /// value never applies here, and an override never beats the environment.
    pub fn get_param_text(&self, key: &str) -> Option<String> {
        let env_key = key.to_uppercase();
        match env::var(&env_key) {
            Ok(text) => return Some(text),
            Err(env::VarError::NotUnicode(_)) => return None,
            Err(env::VarError::NotPresent) => {}
        }
        if let Some(text) = override_lookup(&env_key) {
            return Some(text);
        }
        let stored = self.get_persisted_param::<Value>(key).ok()?;
        stored_setting_text(&stored)
    }

    /// Reads the file used by destructive changes and older processes.
    pub(crate) fn get_persisted_param<T: for<'de> Deserialize<'de>>(
        &self,
        key: &str,
    ) -> Result<T, ConfigError> {
        // Shared, not cloned: this reads ONE key, and the mapping is the whole
        // config file.
        let values = self.load_shared()?;
        let raw = values
            .get(key)
            .ok_or_else(|| ConfigError::NotFound(key.to_string()))?;
        Self::from_stored_value(raw)
    }

    /// A value as [`Self::get_persisted_param`] reads it from `config.yaml`: as stored, or,
    /// when that fails and it is text, as the text parses. A check that judges what a write
    /// will do reads the written value through this, so it sees what the reader will see.
    pub(crate) fn from_stored_value<T: for<'de> Deserialize<'de>>(
        raw: &serde_yaml::Value,
    ) -> Result<T, ConfigError> {
        match serde_yaml::from_value::<T>(raw.clone()) {
            Ok(parsed) => Ok(parsed),
            // The env branch above repairs `"11543"` into a number before
            // deserializing; this branch did not, and the asymmetry was a silent
            // data-loss bug. The settings UI writes every field as a quoted
            // string, so `LLAMACPP_PORT: '11543'`, `LLAMACPP_CONTEXT_SIZE: '0'`
            // and `LLAMACPP_ENABLE_THINKING: 'false'` all land quoted; a typed
            // `get_param::<usize>()` then failed and every caller swallowed the
            // error with `.ok()` or `.unwrap_or(default)`. The setting appeared
            // to save and did nothing.
            //
            // Repairing on READ (rather than only on write) is what heals the
            // configs already on disk — a write-side fix alone leaves them inert
            // until the user retypes each field.
            //
            // Deliberately only on the failure path: a key that already
            // deserializes correctly never reaches here, so a string key whose
            // value merely looks numeric (`AWS_PROFILE: '12345'`) still parses
            // as a string on the first attempt and is untouched.
            Err(direct_err) => {
                let Some(text) = raw.as_str() else {
                    return Err(direct_err.into());
                };
                let coerced = Self::parse_env_value(text)?;
                serde_json::from_value(coerced).map_err(|_| direct_err.into())
            }
        }
    }

    /// Set a configuration value in the config file (non-secret).
    ///
    /// This will immediately write the value to the config file. The value
    /// can be any type that can be serialized to JSON/YAML.
    ///
    /// Note that this does not affect environment variables - those can only
    /// be set through the system environment.
    ///
    /// # Errors
    ///
    /// Returns a ConfigError if:
    /// - There is an error reading or writing the config file
    /// - There is an error serializing the value
    pub fn set_param<V: Serialize>(&self, key: &str, value: V) -> Result<(), ConfigError> {
        let _guard = self.guard.lock().unwrap();
        let mut values = self.load()?;
        values.insert(serde_yaml::to_value(key)?, serde_yaml::to_value(value)?);
        self.save_values(values)
    }

    /// Write several non-secret configuration values as **one** config write.
    ///
    /// Two `set_param` calls are two writes, and between them the file holds
    /// one new value beside one stale one. For `BIOROUTER_PROVIDER` and
    /// `BIOROUTER_MODEL` that window is not cosmetic: a chat started inside it
    /// binds a provider to a model that is not its own, and on this product the
    /// PROVIDER is what decides the privacy capability a session starts at.
    /// Measured at ~55 ms of `versa_azure` beside `gpt-6-astra` during one
    /// switch through `POST /config/set_provider`.
    ///
    /// ⚠ **The same mechanism as [`Self::set_param`], not a second one.**
    /// `guard` is held across the read and the write, exactly one
    /// [`Self::save_values`] runs, and that is where the atomicity actually
    /// lives — staged under a per-process, per-call name and renamed into
    /// place (see [`Self::staging_path`], and the shared-`config.tmp` race its
    /// doc records). Reaching for a second temp-file-and-rename here would
    /// reintroduce exactly that.
    pub fn set_params<V: Serialize>(&self, pairs: &[(&str, V)]) -> Result<(), ConfigError> {
        let _guard = self.guard.lock().unwrap();
        let mut values = self.load()?;
        for (key, value) in pairs {
            values.insert(serde_yaml::to_value(key)?, serde_yaml::to_value(value)?);
        }
        self.save_values(values)
    }

    /// Mutate related non-secret values under one read and one atomic save.
    /// `None` leaves the loaded values untouched and skips the write.
    pub(crate) fn update_values<R, F>(&self, update: F) -> Result<Option<R>, ConfigError>
    where
        F: FnOnce(&mut Mapping) -> Result<Option<R>, ConfigError>,
    {
        let _guard = self.guard.lock().unwrap();
        let mut values = self.load()?;
        let result = update(&mut values)?;
        if result.is_some() {
            self.save_values(values)?;
        }
        Ok(result)
    }

    /// Read the config file's own values (never the environment), let `edit`
    /// change them, and write the result as **one** config write, under the
    /// same guard and through the same [`Self::save_values`] as
    /// [`Self::set_params`]. Nothing is written when `edit` changes nothing.
    ///
    /// For a migration that moves several keys at once, where a reader between
    /// two writes would see a half-moved setup.
    pub fn edit_values<R>(&self, edit: impl FnOnce(&mut Mapping) -> R) -> Result<R, ConfigError> {
        let _guard = self.guard.lock().unwrap();
        let mut values = self.load()?;
        let before = values.clone();
        let result = edit(&mut values);
        if values != before {
            self.save_values(values)?;
        }
        Ok(result)
    }

    /// The default provider and the model it is to be used with, written
    /// together or not at all.
    ///
    /// The generated `set_biorouter_provider` / `set_biorouter_model` pair is
    /// still there and still correct on its own; what is wrong is calling both
    /// in sequence, which every one of the six switch sites used to do. Use
    /// this instead — the two keys only ever mean anything as a pair.
    pub fn set_biorouter_provider_and_model(
        &self,
        provider: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<(), ConfigError> {
        self.set_params(&[
            ("BIOROUTER_PROVIDER", provider.into()),
            ("BIOROUTER_MODEL", model.into()),
        ])
    }

    /// Atomically read, mutate, and persist one non-secret configuration value
    /// with respect to every writer in this process.
    pub(crate) fn update_param<T, R, F>(&self, key: &str, update: F) -> Result<R, ConfigError>
    where
        T: for<'de> Deserialize<'de> + Serialize + Default,
        F: FnOnce(&mut T) -> R,
    {
        let _guard = self.guard.lock().unwrap();
        let mut values = self.load()?;
        let mut value = values
            .get(key)
            .cloned()
            .map(serde_yaml::from_value::<T>)
            .transpose()?
            .unwrap_or_default();
        let result = update(&mut value);
        values.insert(serde_yaml::to_value(key)?, serde_yaml::to_value(value)?);
        self.save_values(values)?;
        Ok(result)
    }

    /// Delete a configuration value in the config file.
    ///
    /// This will immediately write the value to the config file. The value
    /// can be any type that can be serialized to JSON/YAML.
    ///
    /// Note that this does not affect environment variables - those can only
    /// be set through the system environment.
    ///
    /// # Errors
    ///
    /// Returns a ConfigError if:
    /// - There is an error reading or writing the config file
    /// - There is an error serializing the value
    pub fn delete(&self, key: &str) -> Result<(), ConfigError> {
        // Lock before reading to prevent race condition.
        let _guard = self.guard.lock().unwrap();

        let mut values = self.load()?;
        values.shift_remove(key);

        self.save_values(values)
    }

    /// Get a secret value.
    ///
    /// This will attempt to get the value from:
    /// 1. Environment variable with the exact key name
    /// 2. System keyring
    ///
    /// The value will be deserialized into the requested type. This works with
    /// both simple types (String, i32, etc.) and complex types that implement
    /// serde::Deserialize.
    ///
    /// # Errors
    ///
    /// Returns a ConfigError if:
    /// - The key doesn't exist in either environment or keyring
    /// - The value cannot be deserialized into the requested type
    /// - There is an error accessing the keyring
    pub fn get_secret<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Result<T, ConfigError> {
        let env_key = key.to_uppercase();
        if is_reserved_profile_key(key) {
            return Err(ConfigError::NotFound(key.to_string()));
        }
        if let Some(value) = crate::providers::provider_profiles::scoped_value(&env_key, true) {
            return Self::deserialize_profile_value(key, value);
        }
        // A task-local override (set during provider auto-detection) wins over
        // both env and the keyring, but only within the probing task — see
        // `with_config_overrides`. This avoids mutating the process environment
        // to test a candidate credential.
        if let Some(val) = override_lookup(&env_key) {
            let value = Self::parse_env_value(&val)?;
            return Ok(serde_json::from_value(value)?);
        }
        // First check environment variables (convert to uppercase)
        if let Ok(val) = env::var(&env_key) {
            let value = Self::parse_env_value(&val)?;
            return Ok(serde_json::from_value(value)?);
        }

        // Then check keyring
        let values = self.all_secrets()?;
        values
            .get(key)
            .ok_or_else(|| ConfigError::NotFound(key.to_string()))
            .and_then(|v| Ok(serde_json::from_value(v.clone())?))
    }

    fn deserialize_profile_value<T: for<'de> Deserialize<'de>>(
        key: &str,
        value: Option<String>,
    ) -> Result<T, ConfigError> {
        let value = value.ok_or_else(|| ConfigError::NotFound(key.to_string()))?;
        serde_json::from_value(Value::String(value.clone()))
            .or_else(|_| {
                Self::parse_env_value(&value)
                    .and_then(|value| serde_json::from_value(value).map_err(Into::into))
            })
            .map_err(|_| ConfigError::DeserializeError(key.to_string()))
    }

    /// Get secrets. If primary is in env, use env for all keys. Otherwise use secret storage.
    pub fn get_secrets(
        &self,
        primary: &str,
        maybe_secret: &[&str],
    ) -> Result<HashMap<String, String>, ConfigError> {
        let primary_env_key = primary.to_uppercase();
        let use_overrides = override_lookup(&primary_env_key).is_some();
        let use_env = !use_overrides && env::var(&primary_env_key).is_ok();
        let get_value = |key: &str| -> Result<String, ConfigError> {
            let env_key = key.to_uppercase();
            if is_reserved_profile_key(key) {
                return Err(ConfigError::NotFound(key.to_string()));
            }
            if let Some(value) = crate::providers::provider_profiles::scoped_value(&env_key, true) {
                return value.ok_or_else(|| ConfigError::NotFound(key.to_string()));
            }
            if use_overrides {
                // An override is read here as `get_secret` reads it: a JSON
                // string literal gives up its quotes. `/config/check_provider`
                // passes a candidate key that way so an all-digit key stays a
                // string, and returning it raw sent OpenAI and LiteLLM the key
                // with its quote characters. Text that is not a JSON string
                // (a bare key, a number) is the key itself, as before.
                override_lookup(&env_key)
                    .map(|raw| match Self::parse_env_value(&raw) {
                        Ok(Value::String(text)) => text,
                        _ => raw,
                    })
                    .or_else(|| env::var(&env_key).ok())
                    .ok_or_else(|| ConfigError::NotFound(key.to_string()))
            } else if use_env {
                env::var(env_key).map_err(|_| ConfigError::NotFound(key.to_string()))
            } else {
                self.get_secret(key)
            }
        };

        let mut result = HashMap::new();
        result.insert(primary.to_string(), get_value(primary)?);
        for &key in maybe_secret {
            if let Ok(v) = get_value(key) {
                result.insert(key.to_string(), v);
            }
        }
        Ok(result)
    }

    /// Commit one prepared custom-provider definition and, when a new key was
    /// typed, its credential, as one saved-state change (see
    /// [`Self::commit_saved_state`]). The provider owner has already resolved
    /// `definition_path`; a caller cannot point it anywhere else.
    /// `expected_definition` is the file the update was checked against (`None`:
    /// no file); a file that no longer matches refuses the commit with
    /// [`ConfigError::StaleProviderState`] before anything is written.
    pub(crate) fn commit_custom_provider(
        &self,
        definition_path: &Path,
        expected_definition: Option<&[u8]>,
        replacement_definition: Option<&[u8]>,
        secret: Option<(&str, &str)>,
    ) -> Result<(), ConfigError> {
        let secret = secret.map(|(key, value)| SecretChange::Replace {
            key,
            expected: None,
            replacement: Some(Value::String(value.to_string())),
        });
        self.commit_saved_state(
            Some(DefinitionChange {
                path: definition_path,
                expected: expected_definition,
                replacement: replacement_definition,
                profile: false,
            }),
            secret,
        )
        .map(|_| ())
    }

    pub(crate) fn read_profile_credentials(
        &self,
        id: uuid::Uuid,
    ) -> Result<BTreeMap<String, String>, ConfigError> {
        let _secrets_read = self.secrets_read.lock().unwrap_or_else(|e| e.into_inner());
        let mut values: HashMap<String, Value> = match &self.secrets {
            SecretStorage::File { path } => SavedFile::read(path)?.secret_values()?,
            SecretStorage::Keyring { service } => match self.keyring_read_blob(service) {
                Ok(blob) => serde_json::from_str(&blob)?,
                Err(keyring::Error::NoEntry) => HashMap::new(),
                Err(error) if self.is_keyring_availability_error(&error.to_string()) => {
                    SavedFile::read(&Self::secrets_file_path())?.secret_values()?
                }
                Err(error) => return Err(error.into()),
            },
        };
        values
            .remove(&profile_secret_key(id))
            .map(serde_json::from_value)
            .transpose()
            .map(|values| values.unwrap_or_default())
            .map_err(Into::into)
    }

    pub(crate) fn is_provider_default(&self, selector: &str) -> Result<bool, ConfigError> {
        let saved_file = SavedFile::read(&self.config_path)?;
        let saved: Option<Mapping> = saved_file
            .bytes()
            .map(serde_yaml::from_slice)
            .transpose()?
            .flatten();
        let named = [
            "BIOROUTER_PROVIDER",
            crate::agents::default_worker::WORKER_PROVIDER_KEY,
        ]
        .into_iter()
        .any(|key| {
            saved
                .as_ref()
                .and_then(|saved| saved.get(key))
                .and_then(serde_yaml::Value::as_str)
                == Some(selector)
                || env::var(key)
                    .ok()
                    .and_then(|value| Self::parse_env_value(&value).ok())
                    .is_some_and(|value| value.as_str() == Some(selector))
        });
        // The Crew task model is an object, `{provider, model}`, so it has its own read: the
        // saved file's, and the environment's, which `get_param` reads before the file.
        let crew_task = saved
            .as_ref()
            .and_then(|saved| saved.get("CREW_TASK_MODEL"))
            .and_then(|model| model.get("provider"))
            .and_then(serde_yaml::Value::as_str)
            == Some(selector)
            || env::var("CREW_TASK_MODEL")
                .ok()
                .and_then(|value| Self::parse_env_value(&value).ok())
                .is_some_and(|value| {
                    value.get("provider").and_then(Value::as_str) == Some(selector)
                });
        Ok(named || crew_task)
    }

    pub(crate) fn commit_profile(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        replacement: Option<&[u8]>,
        id: uuid::Uuid,
        credentials: BTreeMap<String, String>,
        has_saved_credentials: bool,
    ) -> Result<(), ConfigError> {
        let key = profile_secret_key(id);
        let secret = if replacement.is_none() && has_saved_credentials {
            Some(SecretChange::Replace {
                key: &key,
                expected: None,
                replacement: None,
            })
        } else if credentials.is_empty() {
            None
        } else {
            Some(SecretChange::MergeProfile(&key, credentials))
        };
        self.commit_saved_state(
            Some(DefinitionChange {
                path,
                expected,
                replacement,
                profile: true,
            }),
            secret,
        )
        .map(|_| ())
    }

    fn snapshot_provider_definition(
        &self,
        change: &DefinitionChange<'_>,
    ) -> Result<SavedFile, ConfigError> {
        let saved = SavedFile::read(change.path)?;
        if saved.bytes() != change.expected {
            return Err(ConfigError::StaleProviderState);
        }
        if change.profile && change.replacement.is_none() {
            let selector = change
                .path
                .file_stem()
                .and_then(|name| name.to_str())
                .expect("profile definition uses an ASCII selector");
            if self.is_provider_default(selector)? {
                return Err(ConfigError::ProviderProfileInUse);
            }
        }
        Ok(saved)
    }

    /// Write an optional custom-provider definition and an optional secret, and
    /// put back what was saved before when any part of it fails.
    ///
    /// What it promises, and what it does not:
    ///
    /// - The secret is merged into the store as it is SAVED now (the secrets
    ///   file, or every raw credential-store entry), never into this process's
    ///   cache, an environment variable or a task-local override, so a value
    ///   another process saved since the cache filled is kept.
    /// - A saved store that cannot be read as a map is refused, never treated as
    ///   empty: a write must not replace secrets it failed to read.
    /// - On failure the definition file, the secrets file and every raw
    ///   credential entry (main and continuation) it may have touched are put
    ///   back and read back. When that cannot be confirmed the error is
    ///   [`ConfigError::IndeterminateSavedState`].
    /// - With no secret the secret store is neither read nor written, so a
    ///   metadata-only edit does not depend on an unrelated store.
    /// - It orders writers in THIS process only (`guard`, plus `secrets_read`,
    ///   so a cold reader cannot cache the store as it was before a write that
    ///   has since landed). It is not atomic across a crash, and it does not
    ///   exclude another process writing the same store.
    fn commit_saved_state(
        &self,
        definition: Option<DefinitionChange<'_>>,
        secret: Option<SecretChange<'_>>,
    ) -> Result<Option<Value>, ConfigError> {
        let _guard = self.guard.lock().unwrap_or_else(|e| e.into_inner());

        let saved_definition = definition
            .as_ref()
            .map(|change| self.snapshot_provider_definition(change))
            .transpose()?;
        let write_definition = || definition.as_ref().map_or(Ok(()), DefinitionChange::write);
        let restore_definition = || match (&definition, &saved_definition) {
            (Some(change), Some(saved)) => saved.restore(change.path, false),
            _ => true,
        };

        // The definition's file stem (a custom provider id, or a profile's
        // `provider@alias`), reported to the write observer when the commit
        // changes the file.
        let definition_name = definition
            .as_ref()
            .filter(|change| change.replacement.is_some() || change.expected.is_some())
            .filter(|change| change.replacement != change.expected)
            .and_then(|change| change.path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned());

        let Some(secret) = secret else {
            return match write_definition() {
                Ok(()) => {
                    self.notify_written(definition_name.into_iter().collect());
                    Ok(None)
                }
                Err(error) if restore_definition() => Err(error),
                Err(_) => Err(ConfigError::IndeterminateSavedState),
            };
        };

        let _secrets_read = self.secrets_read.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = self.saved_secrets_snapshot()?;
        let mut values = match &snapshot {
            SavedSecrets::File(saved) | SavedSecrets::KeyringUnavailable(saved) => {
                saved.secret_values()?
            }
            SavedSecrets::Keyring(entries) => Self::keyring_entries_values(entries)?,
        };
        // The secret key reported to the write observer when its value changes.
        // A profile's credentials are reported by the profile's definition name
        // instead: their storage key names no provider.
        let mut changed_secret: Option<String> = None;
        let previous = match secret {
            SecretChange::Replace {
                key,
                expected,
                replacement,
            } => {
                if expected.is_some_and(|expected| values.get(key) != Some(expected)) {
                    return Ok(None);
                }
                if values.get(key) != replacement.as_ref() {
                    changed_secret = Some(key.to_string());
                }
                match replacement {
                    Some(value) => values.insert(key.to_string(), value),
                    None => values.remove(key),
                }
            }
            SecretChange::MergeProfile(key, patch) => {
                let mut credentials: BTreeMap<String, String> = values
                    .get(key)
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                credentials.extend(patch);
                values.insert(key.to_string(), serde_json::to_value(credentials)?)
            }
        };

        // The fallback file as it was just before this commit wrote it, if it did.
        let mut fallback_before: Option<SavedFile> = None;
        let profile_change = definition.as_ref().is_some_and(|change| change.profile);
        let mut secret_write_started = false;
        let committed = write_definition().and_then(|()| {
            secret_write_started = true;
            self.write_secret_values(&snapshot, &values, &mut fallback_before, !profile_change)
        });
        if committed.is_ok() {
            if fallback_before.is_some() && !profile_change {
                Self::select_file_storage_for_future_defaults();
            }
            *self.secrets_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some(values);
            self.notify_written(definition_name.into_iter().chain(changed_secret).collect());
            return Ok(previous);
        }

        let mut restored = restore_definition();
        if secret_write_started {
            restored &= match (&snapshot, &self.secrets) {
                (SavedSecrets::File(saved), SecretStorage::File { path }) => {
                    saved.restore(path, true)
                }
                (SavedSecrets::Keyring(entries), SecretStorage::Keyring { service }) => {
                    self.restore_raw_keyring(service, entries)
                }
                // The credential store was not written: only the fallback file was.
                _ => true,
            };
            if let Some(saved) = &fallback_before {
                restored &= saved.restore(&Self::secrets_file_path(), true);
            }
        }
        *self.secrets_cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if restored {
            committed.map(|()| previous)
        } else {
            Err(ConfigError::IndeterminateSavedState)
        }
    }

    fn saved_secrets_snapshot(&self) -> Result<SavedSecrets, ConfigError> {
        Ok(match &self.secrets {
            SecretStorage::File { path } => SavedSecrets::File(SavedFile::read(path)?),
            SecretStorage::Keyring { service } => match self.read_raw_keyring(service)? {
                Some(entries) => SavedSecrets::Keyring(entries),
                None => {
                    SavedSecrets::KeyringUnavailable(SavedFile::read(&Self::secrets_file_path())?)
                }
            },
        })
    }

    /// Write `values` as the whole secrets map to the backend `snapshot` was
    /// taken from. `fallback_before` receives the fallback file as it was when
    /// this write falls back to it, so a failure can put it back.
    fn write_secret_values(
        &self,
        snapshot: &SavedSecrets,
        values: &HashMap<String, Value>,
        fallback_before: &mut Option<SavedFile>,
        allow_keyring_write_fallback: bool,
    ) -> Result<(), ConfigError> {
        let write_fallback = |fallback_before: &mut Option<SavedFile>,
                              saved: SavedFile|
         -> Result<(), ConfigError> {
            tracing::warn!("Keyring unavailable. Using file storage for secrets.");
            *fallback_before = Some(saved);
            write_private_secrets_file(
                &Self::secrets_file_path(),
                &serde_yaml::to_string(values)?,
            )?;
            Ok(())
        };
        match (&self.secrets, snapshot) {
            (SecretStorage::File { path }, _) => {
                write_private_secrets_file(path, &serde_yaml::to_string(values)?)?;
                Ok(())
            }
            (SecretStorage::Keyring { .. }, SavedSecrets::KeyringUnavailable(saved)) => {
                write_fallback(fallback_before, saved.clone())
            }
            (SecretStorage::Keyring { service }, _) => {
                match self.keyring_write_blob(service, &serde_json::to_string(values)?) {
                    Ok(()) => Ok(()),
                    Err(error)
                        if allow_keyring_write_fallback
                            && self.is_keyring_availability_error(&error.to_string()) =>
                    {
                        write_fallback(
                            fallback_before,
                            SavedFile::read(&Self::secrets_file_path())?,
                        )
                    }
                    Err(error) => Err(error.into()),
                }
            }
        }
    }

    /// Run `operation` against the credential store this configuration writes
    /// to: the OS store, or in a test the replacement the test installed.
    fn with_keyring_store<T>(
        &self,
        service: &str,
        operation: impl FnOnce(&dyn KeyringBlobStore) -> T,
    ) -> T {
        #[cfg(test)]
        if let Some(store) = &self.test_keyring_store {
            return operation(store.as_ref());
        }
        operation(&OsKeyringStore { service })
    }

    /// One raw credential entry, `None` when it is absent.
    fn raw_keyring_entry(
        store: &dyn KeyringBlobStore,
        username: &str,
    ) -> Result<Option<String>, keyring::Error> {
        match store.get(username) {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The username of raw entry `index`: 0 is the main entry, the rest are the
    /// continuation entries of a chunked blob.
    fn keyring_entry_username(index: usize) -> String {
        if index == 0 {
            KEYRING_USERNAME.to_string()
        } else {
            Self::chunk_username(index)
        }
    }

    /// Every raw entry a secrets blob can occupy (see
    /// [`Self::keyring_entry_username`]), or `Ok(None)` when the credential
    /// store cannot be reached at all.
    ///
    /// All of them, not only the ones the current header counts: a write
    /// deletes stale continuation entries, so putting back a failed write needs
    /// each one exactly as it was.
    fn read_raw_keyring(&self, service: &str) -> Result<Option<Vec<Option<String>>>, ConfigError> {
        self.with_keyring_store(service, |store| {
            let main = match Self::raw_keyring_entry(store, KEYRING_USERNAME) {
                Ok(main) => main,
                Err(error) if self.is_keyring_availability_error(&error.to_string()) => {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            };
            let mut entries = Vec::with_capacity(KEYRING_MAX_CHUNKS + 1);
            entries.push(main);
            for index in 1..=KEYRING_MAX_CHUNKS {
                entries.push(Self::raw_keyring_entry(
                    store,
                    &Self::keyring_entry_username(index),
                )?);
            }
            Ok(Some(entries))
        })
    }

    /// The secrets map raw credential entries hold. Strict, unlike the read
    /// path: a header that does not parse, a missing chunk, or a blob that is
    /// not a map is an error, so a write never replaces secrets it could not
    /// read.
    fn keyring_entries_values(
        entries: &[Option<String>],
    ) -> Result<HashMap<String, Value>, ConfigError> {
        let Some(main) = entries.first().and_then(Option::as_deref) else {
            return Ok(HashMap::new());
        };
        let blob = match main.strip_prefix(KEYRING_CHUNK_MARKER) {
            None => main.to_string(),
            Some(count) => {
                let count: usize = count.trim().parse().map_err(|_| {
                    ConfigError::DeserializeError(
                        "the saved credential store has an invalid chunk header".to_string(),
                    )
                })?;
                entries
                    .iter()
                    .skip(1)
                    .take(count.min(KEYRING_MAX_CHUNKS))
                    .map(|chunk| {
                        chunk.as_deref().ok_or_else(|| {
                            ConfigError::DeserializeError(
                                "the saved credential store is missing a chunk".to_string(),
                            )
                        })
                    })
                    .collect::<Result<String, _>>()?
            }
        };
        match serde_json::from_str(&blob)? {
            Value::Object(values) => Ok(values.into_iter().collect()),
            _ => Err(ConfigError::DeserializeError(
                "the saved credential store is not a map".to_string(),
            )),
        }
    }

    /// Put every raw credential entry back as `entries` recorded it, then read
    /// each one back. `true` only when every entry matches.
    fn restore_raw_keyring(&self, service: &str, entries: &[Option<String>]) -> bool {
        self.with_keyring_store(service, |store| {
            // Continuation entries before the main one, the order a write uses,
            // so a restored header never names a chunk that is not back yet.
            let mut restored = true;
            for index in (1..entries.len()).chain(std::iter::once(0)) {
                let username = Self::keyring_entry_username(index);
                restored &= match &entries[index] {
                    Some(value) => store.set(&username, value).is_ok(),
                    None => matches!(
                        store.delete(&username),
                        Ok(()) | Err(keyring::Error::NoEntry)
                    ),
                };
            }
            restored
                && entries.iter().enumerate().all(|(index, expected)| {
                    Self::raw_keyring_entry(store, &Self::keyring_entry_username(index))
                        .is_ok_and(|actual| &actual == expected)
                })
        })
    }

    /// Set a secret value in the system keyring.
    ///
    /// This will store the value in a single JSON object in the system keyring,
    /// alongside any other secrets. The value can be any type that can be
    /// serialized to JSON.
    ///
    /// Note that this does not affect environment variables - those can only
    /// be set through the system environment.
    ///
    /// The value is merged into the store as it is saved now, and a write that
    /// fails puts back what was saved before (see [`Self::commit_saved_state`]).
    ///
    /// # Errors
    ///
    /// Returns a ConfigError if:
    /// - There is an error accessing the keyring
    /// - There is an error serializing the value
    /// - The saved store cannot be read as a map (it is left as it was)
    pub fn set_secret<V>(&self, key: &str, value: &V) -> Result<(), ConfigError>
    where
        V: Serialize,
    {
        // Serialized before anything is read or written, so a value that cannot
        // be serialized changes nothing.
        if is_reserved_profile_key(key) {
            return Err(ConfigError::NotFound(key.to_string()));
        }
        let value = serde_json::to_value(value)?;
        self.replace_saved_secret(key, value).map(|_| ())
    }

    pub(crate) fn replace_saved_secret(
        &self,
        key: &str,
        replacement: Value,
    ) -> Result<Option<Value>, ConfigError> {
        self.commit_saved_state(
            None,
            Some(SecretChange::Replace {
                key,
                expected: None,
                replacement: Some(replacement),
            }),
        )
    }

    /// Restore a provisional value only while this write still owns the key.
    pub(crate) fn restore_saved_secret_if_matches(
        &self,
        key: &str,
        written: &Value,
        previous: Option<Value>,
    ) -> Result<(), ConfigError> {
        self.commit_saved_state(
            None,
            Some(SecretChange::Replace {
                key,
                expected: Some(written),
                replacement: previous,
            }),
        )
        .map(|_| ())
    }

    /// Delete a secret from the system keyring.
    ///
    /// This will remove the specified key from the JSON object in the system keyring.
    /// Other secrets will remain unchanged.
    ///
    /// # Errors
    ///
    /// Returns a ConfigError if:
    /// - There is an error accessing the keyring
    /// - There is an error serializing the remaining values
    pub fn delete_secret(&self, key: &str) -> Result<(), ConfigError> {
        if is_reserved_profile_key(key) {
            return Err(ConfigError::NotFound(key.to_string()));
        }
        self.commit_saved_state(
            None,
            Some(SecretChange::Replace {
                key,
                expected: None,
                replacement: None,
            }),
        )
        .map(|_| ())
    }

    /// Review or delete only an installed extension's unshared saved credentials.
    /// Rechecking under the config writer mutex prevents an in-process config
    /// update between reference validation and the secret-store write.
    pub fn extension_credentials(
        &self,
        name: &str,
        provider_keys: &std::collections::BTreeMap<String, Vec<String>>,
        delete_keys: Option<&[String]>,
    ) -> anyhow::Result<Vec<super::extension_credentials::ExtensionCredential>> {
        let _provider_guard = super::declarative_providers::PROVIDER_CREDENTIAL_LOCK
            .lock()
            .unwrap();
        let _guard = self.guard.lock().unwrap();
        // Purge must read the actual file, not a last-good cached configuration
        // that may omit references introduced by an unreadable edit.
        let config: HashMap<String, Value> =
            serde_yaml::from_str(&std::fs::read_to_string(&self.config_path)?)?;
        let mut provider_keys = provider_keys.clone();
        for (key, provider) in super::declarative_providers::credential_references()? {
            provider_keys
                .entry(key.to_uppercase())
                .or_default()
                .push(format!("Provider: {}", provider));
        }
        // Another process may have saved credentials since this daemon loaded
        // its cache. Preserve those values in the read-modify-write operation.
        self.invalidate_secrets_cache();
        let mut secrets = self.all_secrets_including_profiles()?;
        let mut visible_secrets: HashMap<String, Value> = secrets
            .iter()
            .filter(|(key, _)| !is_reserved_profile_key(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let review =
            super::extension_credentials::review(name, &config, &visible_secrets, &provider_keys)?;
        if let Some(keys) = delete_keys {
            for key in keys {
                let credential =
                    review
                        .iter()
                        .find(|entry| &entry.key == key)
                        .ok_or_else(|| {
                            anyhow::anyhow!("Credential references changed; review them again")
                        })?;
                if !credential.used_by.is_empty() {
                    anyhow::bail!("A selected credential is shared or protected; review it again");
                }
            }
            let mut changed = false;
            for key in keys {
                changed |= secrets.remove(key).is_some();
                visible_secrets.remove(key);
            }
            if changed {
                self.persist_secrets(&secrets)?;
            }
        }
        super::extension_credentials::review(name, &config, &visible_secrets, &provider_keys)
    }

    /// Write the full secrets map to the active backend and keep the
    /// in-memory cache in sync. On success the cache holds the new values;
    /// on any failure (including keyring → file fallback) the cache is
    /// dropped so the next read consults the backing store.
    fn persist_secrets(&self, values: &HashMap<String, Value>) -> Result<(), ConfigError> {
        let result = match &self.secrets {
            SecretStorage::Keyring { service } => {
                let json_value = serde_json::to_string(values)?;
                match self.handle_keyring_operation(
                    || self.keyring_write_blob(service, &json_value),
                    Some(values),
                ) {
                    // The credential store is unusable (headless Linux with no
                    // Secret Service, a locked collection, WSL), and
                    // `handle_keyring_fallback_error` has already written every
                    // value to `secrets.yaml`, which each later read falls back
                    // to. That is the save succeeding, not failing: reporting it
                    // as an error answered every secret save on such a host 500
                    // while the key sat on disk (serve browser setup live test,
                    // 2026-11-14), and a retry hit the same unusable keyring.
                    Err(ConfigError::FallbackToFileStorage) => Ok(()),
                    other => other,
                }
            }
            SecretStorage::File { path } => {
                let yaml_value = serde_yaml::to_string(values)?;
                write_private_secrets_file(path, &yaml_value)?;
                Ok(())
            }
        };

        match &result {
            Ok(()) => *self.secrets_cache.lock().unwrap() = Some(values.clone()),
            Err(_) => *self.secrets_cache.lock().unwrap() = None,
        }
        result
    }

    /// Read secrets from a YAML file
    fn read_secrets_from_file(&self, path: &Path) -> Result<HashMap<String, Value>, ConfigError> {
        if path.exists() {
            let file_content = std::fs::read_to_string(path)?;
            let yaml_value: serde_yaml::Value = serde_yaml::from_str(&file_content)?;
            let json_value: Value = serde_json::to_value(yaml_value)?;
            match json_value {
                Value::Object(map) => Ok(map.into_iter().collect()),
                _ => Ok(HashMap::new()),
            }
        } else {
            Ok(HashMap::new())
        }
    }

    /// Get the path to the secrets storage file
    fn secrets_file_path() -> PathBuf {
        Paths::config_dir().join("secrets.yaml")
    }

    /// Perform fallback to file storage when keyring is unavailable
    fn fallback_to_file_storage(&self) -> Result<HashMap<String, Value>, ConfigError> {
        let path = Self::secrets_file_path();
        self.read_secrets_from_file(&path)
    }

    /// Write secrets to file storage (used for fallback)
    fn write_secrets_to_file(&self, values: &HashMap<String, Value>) -> Result<(), ConfigError> {
        let path = Self::secrets_file_path();
        let yaml_value = serde_yaml::to_string(values)?;
        write_private_secrets_file(&path, &yaml_value)?;
        Ok(())
    }

    /// Select file storage for Config instances created later in this process.
    ///
    /// Any value the variable already has selects the file store too (the test
    /// `Config::default` makes), so a value already there, perhaps the person's
    /// own, is left as it is rather than overwritten.
    fn select_file_storage_for_future_defaults() {
        if env::var("BIOROUTER_DISABLE_KEYRING").is_err() {
            std::env::set_var("BIOROUTER_DISABLE_KEYRING", "1");
        }
    }

    /// Check if an error string indicates a keyring availability issue that should trigger fallback
    fn is_keyring_availability_error(&self, error_str: &str) -> bool {
        // keyring::Error renders NoStorageAccess as "Couldn't access platform
        // secure storage: ..." and PlatformFailure as "Platform secure storage
        // failure: ..." — both mean the credential store is unusable (headless
        // Linux without a Secret Service daemon, locked collection, WSL, ...).
        let error_str = error_str.to_lowercase();
        error_str.contains("keyring")
            || error_str.contains("dbus error")
            || error_str.contains("org.freedesktop.secrets")
            || error_str.contains("couldn't access platform secure storage")
            || error_str.contains("platform secure storage failure")
    }

    /// Username for the i-th continuation entry of a chunked secrets blob.
    fn chunk_username(index: usize) -> String {
        format!("{}.{}", KEYRING_USERNAME, index)
    }

    /// Split a blob into pieces small enough for one credential entry,
    /// measured in UTF-16 code units (the unit Windows enforces its
    /// credential blob limit in). Always returns at least one piece.
    fn split_blob_into_chunks(blob: &str, limit: usize) -> Vec<String> {
        let mut chunks = Vec::new();
        let mut current = String::new();
        let mut current_units = 0usize;
        for ch in blob.chars() {
            let units = ch.len_utf16();
            if current_units + units > limit && !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
                current_units = 0;
            }
            current.push(ch);
            current_units += units;
        }
        if !current.is_empty() || chunks.is_empty() {
            chunks.push(current);
        }
        chunks
    }

    /// Read the secrets blob, reassembling continuation entries if the main
    /// entry holds a chunk-count header.
    fn keyring_read_blob(&self, service: &str) -> Result<String, keyring::Error> {
        #[cfg(test)]
        if let Some(store) = &self.test_keyring_store {
            return Self::read_blob_from(store.as_ref());
        }
        Self::read_blob_from(&OsKeyringStore { service })
    }

    /// Write the secrets blob, splitting it across continuation entries when
    /// it exceeds the per-credential limit (Windows only in practice).
    fn keyring_write_blob(&self, service: &str, blob: &str) -> Result<(), keyring::Error> {
        #[cfg(test)]
        if let Some(store) = &self.test_keyring_store {
            return Self::write_blob_to(store.as_ref(), blob, KEYRING_CHUNK_UTF16_LIMIT);
        }
        Self::write_blob_to(&OsKeyringStore { service }, blob, KEYRING_CHUNK_UTF16_LIMIT)
    }

    fn read_blob_from(store: &dyn KeyringBlobStore) -> Result<String, keyring::Error> {
        let main = store.get(KEYRING_USERNAME)?;
        let Some(count_str) = main.strip_prefix(KEYRING_CHUNK_MARKER) else {
            return Ok(main);
        };
        let count: usize = count_str.trim().parse().map_err(|_| {
            keyring::Error::Invalid("chunk header".to_string(), "not a number".to_string())
        })?;
        let count = count.min(KEYRING_MAX_CHUNKS);
        let mut blob = String::new();
        for i in 1..=count {
            blob.push_str(&store.get(&Self::chunk_username(i))?);
        }
        Ok(blob)
    }

    /// Write `blob` to the store, chunking when it exceeds `limit`, and
    /// remove any stale continuation entries left over from a larger
    /// previous write.
    fn write_blob_to(
        store: &dyn KeyringBlobStore,
        blob: &str,
        limit: usize,
    ) -> Result<(), keyring::Error> {
        let chunks = Self::split_blob_into_chunks(blob, limit);
        let stale_start = if chunks.len() == 1 {
            store.set(KEYRING_USERNAME, blob)?;
            1
        } else {
            for (i, chunk) in chunks.iter().enumerate() {
                store.set(&Self::chunk_username(i + 1), chunk)?;
            }
            // Write the header last so an interrupted write never leaves a
            // header pointing at missing chunks.
            store.set(
                KEYRING_USERNAME,
                &format!("{}{}", KEYRING_CHUNK_MARKER, chunks.len()),
            )?;
            chunks.len() + 1
        };
        for i in stale_start..=KEYRING_MAX_CHUNKS {
            match store.delete(&Self::chunk_username(i)) {
                Ok(()) => continue,
                Err(keyring::Error::NoEntry) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Handle keyring errors with automatic fallback to file storage
    fn handle_keyring_fallback_error<T>(
        &self,
        keyring_err: &keyring::Error,
        fallback_values: Option<&HashMap<String, Value>>,
    ) -> Result<T, ConfigError> {
        if self.is_keyring_availability_error(&keyring_err.to_string()) {
            Self::select_file_storage_for_future_defaults();
            tracing::warn!("Keyring unavailable. Using file storage for secrets.");

            if let Some(values) = fallback_values {
                self.write_secrets_to_file(values)?;
                Err(ConfigError::FallbackToFileStorage)
            } else {
                Err(ConfigError::FallbackToFileStorage)
            }
        } else {
            Err(ConfigError::KeyringError(keyring_err.to_string()))
        }
    }

    /// Handle keyring operation with automatic fallback to file storage
    fn handle_keyring_operation<T>(
        &self,
        operation: impl FnOnce() -> Result<T, keyring::Error>,
        fallback_values: Option<&HashMap<String, Value>>,
    ) -> Result<T, ConfigError> {
        match operation() {
            Ok(result) => Ok(result),
            Err(keyring_err) => self.handle_keyring_fallback_error(&keyring_err, fallback_values),
        }
    }
}

config_value!(BIOROUTER_SEARCH_PATHS, Vec<String>);
config_value!(BIOROUTER_MODE, BioRouterMode);
config_value!(BIOROUTER_PROVIDER, String);
config_value!(BIOROUTER_MODEL, String);
config_value!(BIOROUTER_MAX_ACTIVE_AGENTS, usize);

/// Load init-config.yaml from workspace root if it exists.
/// This function is shared between the config recovery and the init_config endpoint.
pub fn load_init_config_from_workspace() -> Result<Mapping, ConfigError> {
    let workspace_root = match std::env::current_exe() {
        Ok(mut exe_path) => {
            while let Some(parent) = exe_path.parent() {
                let cargo_toml = parent.join("Cargo.toml");
                if cargo_toml.exists() {
                    if let Ok(content) = std::fs::read_to_string(&cargo_toml) {
                        if content.contains("[workspace]") {
                            exe_path = parent.to_path_buf();
                            break;
                        }
                    }
                }
                exe_path = parent.to_path_buf();
            }
            exe_path
        }
        Err(_) => {
            return Err(ConfigError::FileError(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Could not determine executable path",
            )))
        }
    };

    let init_config_path = workspace_root.join("init-config.yaml");
    if !init_config_path.exists() {
        return Err(ConfigError::NotFound(
            "init-config.yaml not found".to_string(),
        ));
    }

    let init_content = std::fs::read_to_string(&init_config_path)?;
    parse_yaml_content(&init_content)
}

#[cfg(test)]
mod tests {
    struct FailOnceDeleteStore {
        inner: std::sync::Arc<MapStore>,
        armed: std::sync::Mutex<bool>,
        fired: std::sync::Mutex<bool>,
        main_writes: std::sync::atomic::AtomicUsize,
        main_writes_at_failure: std::sync::atomic::AtomicUsize,
    }

    impl FailOnceDeleteStore {
        fn new(inner: std::sync::Arc<MapStore>) -> Self {
            Self {
                inner,
                armed: std::sync::Mutex::new(false),
                fired: std::sync::Mutex::new(false),
                main_writes: std::sync::atomic::AtomicUsize::new(0),
                main_writes_at_failure: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn arm(&self) {
            *self.armed.lock().unwrap() = true;
        }

        fn fired(&self) -> bool {
            *self.fired.lock().unwrap()
        }
    }

    impl KeyringBlobStore for FailOnceDeleteStore {
        fn get(&self, username: &str) -> Result<String, keyring::Error> {
            self.inner.get(username)
        }

        fn set(&self, username: &str, value: &str) -> Result<(), keyring::Error> {
            if username == KEYRING_USERNAME {
                self.main_writes
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            self.inner.set(username, value)
        }

        fn delete(&self, username: &str) -> Result<(), keyring::Error> {
            if username == Config::chunk_username(1) && *self.armed.lock().unwrap() {
                *self.armed.lock().unwrap() = false;
                *self.fired.lock().unwrap() = true;
                self.main_writes_at_failure.store(
                    self.main_writes.load(std::sync::atomic::Ordering::SeqCst),
                    std::sync::atomic::Ordering::SeqCst,
                );
                return Err(keyring::Error::Invalid(
                    "synthetic delete failure".to_string(),
                    "one shot".to_string(),
                ));
            }
            self.inner.delete(username)
        }
    }

    #[test]
    fn saved_secret_failure_restores_raw_keyring_entries_and_old_value() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());

        let directory = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(MapStore::new());
        let old_blob = "{\"synthetic-old-key\":\"old-value\"}".to_string();
        store.set(KEYRING_USERNAME, &old_blob).unwrap();
        store
            .set(&Config::chunk_username(1), "synthetic-stale-continuation")
            .unwrap();
        let before = store.0.lock().unwrap().clone();
        let failing = std::sync::Arc::new(FailOnceDeleteStore::new(store.clone()));
        failing.arm();

        let mut config =
            Config::new(directory.path().join("config.yaml"), "synthetic-rollback").unwrap();
        config.test_keyring_store = Some(failing.clone());

        let result = config.set_secret("synthetic-old-key", &"new-value");
        assert!(result.is_err());
        assert!(
            failing.fired(),
            "the one-shot delete fault was not exercised"
        );
        assert_eq!(
            failing
                .main_writes_at_failure
                .load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the replacement main entry must have been written before stale deletion failed"
        );
        assert_eq!(*store.0.lock().unwrap(), before);

        config.invalidate_secrets_cache();
        let saved = config.all_secrets().unwrap();
        assert_eq!(
            saved.get("synthetic-old-key"),
            Some(&serde_json::Value::String("old-value".to_string()))
        );
    }

    /// A credential store whose main entry can never be written. The fault's text must not
    /// say "keyring": `is_keyring_availability_error` would route that to the file fallback
    /// instead of failing the write.
    struct StuckStore(std::sync::Arc<MapStore>);

    impl KeyringBlobStore for StuckStore {
        fn get(&self, username: &str) -> Result<String, keyring::Error> {
            self.0.get(username)
        }

        fn set(&self, username: &str, value: &str) -> Result<(), keyring::Error> {
            if username == KEYRING_USERNAME {
                return Err(keyring::Error::Invalid(
                    "synthetic".to_string(),
                    "persistent write failure".to_string(),
                ));
            }
            self.0.set(username, value)
        }

        fn delete(&self, username: &str) -> Result<(), keyring::Error> {
            self.0.delete(username)
        }
    }

    /// A credential store whose first main write lands, whose first stale-entry delete then
    /// fails, and which afterwards answers every main write `Ok` without storing it: the
    /// restore reports success while the old value never comes back.
    struct LyingStore {
        inner: std::sync::Arc<MapStore>,
        main_writes: std::sync::atomic::AtomicUsize,
        delete_failed: std::sync::atomic::AtomicBool,
    }

    impl KeyringBlobStore for LyingStore {
        fn get(&self, username: &str) -> Result<String, keyring::Error> {
            self.inner.get(username)
        }

        fn set(&self, username: &str, value: &str) -> Result<(), keyring::Error> {
            if username == KEYRING_USERNAME
                && self
                    .main_writes
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    > 0
            {
                return Ok(());
            }
            self.inner.set(username, value)
        }

        fn delete(&self, username: &str) -> Result<(), keyring::Error> {
            if username == Config::chunk_username(1)
                && !self
                    .delete_failed
                    .swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(keyring::Error::Invalid(
                    "synthetic delete failure".to_string(),
                    "one shot".to_string(),
                ));
            }
            self.inner.delete(username)
        }
    }

    /// When the write fails AND putting the old entries back fails, the commit cannot say
    /// what is saved, and must say so: `IndeterminateSavedState`, never the write's own
    /// error (which reads as "nothing changed"), and no cached secrets a later read could
    /// trust. Both arms of `restore_raw_keyring` are covered: a restore write that fails,
    /// and one that claims success while the read back shows the old value is not there.
    #[test]
    fn saved_secret_failure_with_failed_restore_is_indeterminate() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());
        let old_blob = "{\"synthetic-old-key\":\"old-value\"}";

        // The restore write itself fails.
        let directory = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(MapStore::new());
        store.set(KEYRING_USERNAME, old_blob).unwrap();
        let mut config = Config::new(
            directory.path().join("config.yaml"),
            "synthetic-indeterminate",
        )
        .unwrap();
        config.test_keyring_store = Some(std::sync::Arc::new(StuckStore(store.clone())));
        let result = config.set_secret("synthetic-old-key", &"new-value");
        assert!(
            matches!(result, Err(ConfigError::IndeterminateSavedState)),
            "{result:?}"
        );
        assert!(config.secrets_cache.lock().unwrap().is_none());
        assert_eq!(
            store.get(KEYRING_USERNAME).unwrap(),
            old_blob,
            "the stuck store never took the new value"
        );

        // The restore claims success, and the read back finds the new value still there.
        let directory = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(MapStore::new());
        store.set(KEYRING_USERNAME, old_blob).unwrap();
        let lying = std::sync::Arc::new(LyingStore {
            inner: store.clone(),
            main_writes: std::sync::atomic::AtomicUsize::new(0),
            delete_failed: std::sync::atomic::AtomicBool::new(false),
        });
        let mut config =
            Config::new(directory.path().join("config.yaml"), "synthetic-lying").unwrap();
        config.test_keyring_store = Some(lying.clone());
        let result = config.set_secret("synthetic-old-key", &"new-value");
        assert!(
            matches!(result, Err(ConfigError::IndeterminateSavedState)),
            "{result:?}"
        );
        assert!(lying
            .delete_failed
            .load(std::sync::atomic::Ordering::SeqCst));
        assert!(
            lying.main_writes.load(std::sync::atomic::Ordering::SeqCst) >= 2,
            "the restore wrote the main entry back"
        );
        assert_ne!(
            store.get(KEYRING_USERNAME).unwrap(),
            old_blob,
            "the precondition of this arm: the old value really is not back"
        );
        assert!(config.secrets_cache.lock().unwrap().is_none());

        // A custom provider commit: the definition is put back even though the secret
        // store's state cannot be told.
        let directory = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(MapStore::new());
        store.set(KEYRING_USERNAME, old_blob).unwrap();
        let definition = directory
            .path()
            .join("custom_providers")
            .join("synthetic.json");
        std::fs::create_dir_all(definition.parent().unwrap()).unwrap();
        std::fs::write(&definition, b"{\"name\":\"old\"}").unwrap();
        let mut config = Config::new(
            directory.path().join("config.yaml"),
            "synthetic-indeterminate-provider",
        )
        .unwrap();
        config.test_keyring_store = Some(std::sync::Arc::new(StuckStore(store.clone())));
        let result = config.commit_custom_provider(
            &definition,
            Some(b"{\"name\":\"old\"}"),
            Some(b"{\"name\":\"new\"}"),
            Some(("synthetic-old-key", "new-value")),
        );
        assert!(
            matches!(result, Err(ConfigError::IndeterminateSavedState)),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&definition).unwrap(), b"{\"name\":\"old\"}");
        assert!(config.secrets_cache.lock().unwrap().is_none());
    }

    #[test]
    fn saved_secret_replacement_preserves_fresh_unrelated_backing_values() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());

        let directory = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(MapStore::new());
        store
            .set(
                KEYRING_USERNAME,
                "{\"synthetic-primary\":\"old\",\"synthetic-unrelated\":\"before\"}",
            )
            .unwrap();

        let mut config =
            Config::new(directory.path().join("config.yaml"), "synthetic-fresh-read").unwrap();
        config.test_keyring_store = Some(store.clone());
        config.all_secrets().unwrap();

        store
            .set(
                KEYRING_USERNAME,
                "{\"synthetic-primary\":\"old\",\"synthetic-unrelated\":\"fresh\"}",
            )
            .unwrap();

        config.set_secret("synthetic-primary", &"new").unwrap();

        let raw = store.get(KEYRING_USERNAME).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(saved["synthetic-primary"], "new");
        assert_eq!(saved["synthetic-unrelated"], "fresh");

        let cached = config.all_secrets().unwrap();
        assert_eq!(cached["synthetic-primary"], serde_json::json!("new"));
        assert_eq!(cached["synthetic-unrelated"], serde_json::json!("fresh"));
    }

    #[test]
    fn saved_secret_replacement_refuses_malformed_saved_root_without_overwrite() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());

        let directory = tempfile::tempdir().unwrap();
        let config_path = directory.path().join("config.yaml");
        let secrets_path = directory.path().join("secrets.yaml");
        let before = b"- synthetic-unrelated-value\n".to_vec();
        std::fs::write(&secrets_path, &before).unwrap();

        let config = Config::new_with_file_secrets(&config_path, &secrets_path).unwrap();
        let result = config.set_secret("synthetic-primary", &"new-value");

        assert!(result.is_err());
        assert_eq!(std::fs::read(&secrets_path).unwrap(), before);
    }

    #[test]
    fn successful_secret_fallback_selects_file_storage_for_future_defaults(
    ) -> Result<(), ConfigError> {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return Ok(());
        }

        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());
        let _env = env_lock::lock_env([("BIOROUTER_DISABLE_KEYRING", None::<&str>)]);
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());

        let initial = Config::default();
        assert!(matches!(initial.secrets, SecretStorage::Keyring { .. }));

        struct FailingStore {
            inner: Arc<MapStore>,
            writes: Arc<std::sync::atomic::AtomicUsize>,
        }

        impl KeyringBlobStore for FailingStore {
            fn get(&self, username: &str) -> Result<String, keyring::Error> {
                self.inner.get(username)
            }

            fn set(&self, _: &str, _: &str) -> Result<(), keyring::Error> {
                self.writes
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(keyring::Error::PlatformFailure(
                    "no Secret Service on this host".into(),
                ))
            }

            fn delete(&self, username: &str) -> Result<(), keyring::Error> {
                self.inner.delete(username)
            }
        }

        let inner = Arc::new(MapStore::new());
        let old_key = "LUNA_FALLBACK_PARITY_OLD";
        let replacement_key = "LUNA_FALLBACK_PARITY_KEY";
        let mut old_values = HashMap::new();
        old_values.insert(old_key.to_string(), Value::String("old".to_string()));
        inner.0.lock().unwrap().insert(
            KEYRING_USERNAME.to_string(),
            serde_json::to_string(&old_values)?,
        );

        let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let config_dir = tempfile::tempdir().unwrap();
        let mut config = Config::new(config_dir.path().join("config.yaml"), "biorouter-test")?;
        config.test_keyring_store = Some(Arc::new(FailingStore {
            inner: Arc::clone(&inner),
            writes: Arc::clone(&writes),
        }));

        config.set_secret(replacement_key, &"replacement")?;
        assert!(
            writes.load(std::sync::atomic::Ordering::SeqCst) > 0,
            "the unavailable-keyring fallback was not exercised"
        );

        let expected = HashMap::from([
            (old_key.to_string(), Value::String("old".to_string())),
            (
                replacement_key.to_string(),
                Value::String("replacement".to_string()),
            ),
        ]);
        assert_eq!(config.all_secrets()?, expected);

        let fallback_path = Config::secrets_file_path();
        let on_disk: HashMap<String, Value> =
            serde_yaml::from_str(&std::fs::read_to_string(&fallback_path)?)?;
        assert_eq!(on_disk, expected);

        let future = Config::default();
        assert!(matches!(&future.secrets, SecretStorage::File { .. }));
        match &future.secrets {
            SecretStorage::File { path } => assert_eq!(path, &fallback_path),
            SecretStorage::Keyring { .. } => unreachable!(),
        }
        assert_eq!(future.all_secrets()?, expected);
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());
        Ok(())
    }

    #[test]
    fn successful_keyring_replacement_does_not_force_file_defaults() -> Result<(), ConfigError> {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return Ok(());
        }

        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());
        let _env = env_lock::lock_env([("BIOROUTER_DISABLE_KEYRING", None::<&str>)]);
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());

        let initial = Config::default();
        assert!(matches!(initial.secrets, SecretStorage::Keyring { .. }));

        let store = Arc::new(MapStore::new());
        let config_dir = tempfile::tempdir().unwrap();
        let mut config = Config::new(config_dir.path().join("config.yaml"), "biorouter-test")?;
        config.test_keyring_store = Some(store.clone());

        let key = "LUNA_KEYRING_PARITY_KEY";
        config.set_secret(key, &"replacement")?;

        let saved = store
            .0
            .lock()
            .unwrap()
            .get(KEYRING_USERNAME)
            .cloned()
            .expect("the successful keyring write should save the main blob");
        let saved: HashMap<String, Value> = serde_json::from_str(&saved)?;
        assert_eq!(
            saved.get(key),
            Some(&Value::String("replacement".to_string()))
        );
        assert_eq!(
            config.all_secrets()?.get(key),
            Some(&Value::String("replacement".to_string()))
        );
        assert!(std::env::var("BIOROUTER_DISABLE_KEYRING").is_err());

        let future = Config::default();
        assert!(matches!(&future.secrets, SecretStorage::Keyring { .. }));
        assert!(crate::config::test_binary_credentials::os_store_is_kept_off());
        Ok(())
    }
    use super::*;
    use serial_test::serial;
    use tempfile::NamedTempFile;

    #[test]
    fn dictionary_activation_write_failure_keeps_marker_and_extension_together() {
        let dir = tempfile::tempdir().unwrap();
        let config =
            Config::new(dir.path().join("config.yaml"), "dictionary-activation-test").unwrap();
        let marker = crate::dictation::activation::ACTIVATION_VERSION_KEY;
        crate::config::extensions::set_dictionary_activation_in(&config, false, marker, true)
            .unwrap();
        config.delete(marker).unwrap();
        let before = std::fs::read(config.path()).unwrap();

        config
            .io_faults
            .failing_stage_attempts
            .store(TRANSIENT_IO_ATTEMPTS, std::sync::atomic::Ordering::SeqCst);
        assert!(crate::config::extensions::set_dictionary_activation_in(
            &config, true, marker, true
        )
        .is_err());
        assert_eq!(std::fs::read(config.path()).unwrap(), before);
        assert!(matches!(
            config.get_param::<u8>(marker),
            Err(ConfigError::NotFound(_))
        ));
        let extensions: serde_yaml::Mapping = config.get_param("extensions").unwrap();
        let dictionary = extensions.get("dictionary").unwrap().clone();
        let entry: crate::config::extensions::ExtensionEntry =
            serde_yaml::from_value(dictionary).unwrap();
        assert!(!entry.enabled);
    }

    #[test]
    fn duplicate_activation_cannot_turn_a_saved_off_choice_back_on() {
        let dir = tempfile::tempdir().unwrap();
        let config =
            Config::new(dir.path().join("config.yaml"), "dictionary-activation-test").unwrap();
        let marker = crate::dictation::activation::ACTIVATION_VERSION_KEY;
        crate::config::extensions::set_dictionary_activation_in(&config, false, marker, true)
            .unwrap();
        let before = std::fs::read(config.path()).unwrap();
        config
            .io_faults
            .failing_stage_attempts
            .store(TRANSIENT_IO_ATTEMPTS, std::sync::atomic::Ordering::SeqCst);
        crate::config::extensions::set_dictionary_activation_in(&config, true, marker, true)
            .unwrap();
        assert_eq!(std::fs::read(config.path()).unwrap(), before);
        assert_eq!(config.get_param::<u8>(marker).unwrap(), 1);
        let extensions: serde_yaml::Mapping = config.get_param("extensions").unwrap();
        let entry: crate::config::extensions::ExtensionEntry =
            serde_yaml::from_value(extensions.get("dictionary").unwrap().clone()).unwrap();
        assert!(!entry.enabled);
    }

    /// The config file every config write follows is the one the diagnostics
    /// bundle redacts and ships. The bundle's own tests hand it a directory of
    /// their own (`session::diagnostics::tests::sources_in`), so nothing else
    /// pins this pairing: without it, `DiagnosticsSources::resolve()` could
    /// look somewhere else and every bundle would silently ship no
    /// `config.yaml`.
    ///
    /// Paths only, no file. The pin holds `BIOROUTER_PATH_ROOT` at the
    /// sandbox root, where `Config::global()` was frozen before `main`, so the
    /// bundle's resolution is taken against the same root.
    #[test]
    fn the_config_file_is_the_one_the_diagnostics_bundle_reads() {
        let _root = crate::test_sandbox::pin_sandbox_path_root();
        let written = Config::global().path();
        let sources = crate::session::DiagnosticsSources::resolve();
        assert_eq!(
            sources.config_path(),
            Path::new(&written),
            "config writes land in {written} but the diagnostics bundle reads {}",
            sources.config_path().display()
        );
    }

    /// `env_shadow` answers what `get_param` would read instead of the file: nothing while
    /// only the file holds the key, the environment once a variable is set, and a task
    /// override above both. The settings registry refuses a write the shadow would hide.
    #[test]
    #[serial]
    fn env_shadow_names_what_get_param_reads_before_the_file() -> Result<(), ConfigError> {
        let config = new_test_config();
        let key = "biorouter_test_config_shadow_key";
        config.set_param(key, "from_file")?;
        assert_eq!(Config::env_shadow(key), None);
        assert_eq!(config.get_param::<String>(key)?, "from_file");

        let _env = TestEnvVar::set("BIOROUTER_TEST_CONFIG_SHADOW_KEY", "from_env");
        assert_eq!(Config::env_shadow(key), Some(EnvShadow::Environment));
        assert_eq!(config.get_param::<String>(key)?, "from_env");
        Ok(())
    }

    #[tokio::test]
    #[serial]
    async fn env_shadow_puts_a_task_override_above_the_environment() {
        let key = "BIOROUTER_TEST_CONFIG_SHADOW_OVERRIDE";
        let _env = TestEnvVar::set(key, "from_env");
        let overrides = HashMap::from([(key.to_string(), "from_override".to_string())]);
        let (inside, read) = with_config_overrides(overrides, async {
            let config = new_test_config();
            (
                Config::env_shadow(key),
                config.get_param::<String>(key).unwrap(),
            )
        })
        .await;
        assert_eq!(inside, Some(EnvShadow::TaskOverride));
        assert_eq!(read, "from_override");
        assert_eq!(Config::env_shadow(key), Some(EnvShadow::Environment));
    }

    #[test]
    fn test_basic_config() -> Result<(), ConfigError> {
        let config = new_test_config();

        // Set a simple string value
        config.set_param("biorouter_test_config_basic_key", "test_value")?;

        // Test simple string retrieval
        let value: String = config.get_param("biorouter_test_config_basic_key")?;
        assert_eq!(value, "test_value");

        // Test with environment variable override. The key is test-private and
        // the write is undone on drop; before that this parked `TEST_KEY` in the
        // process environment and never removed it.
        let _env = TestEnvVar::set("BIOROUTER_TEST_CONFIG_BASIC_KEY", "env_value");
        let value: String = config.get_param("biorouter_test_config_basic_key")?;
        assert_eq!(value, "env_value");

        Ok(())
    }

    /// The settings UI writes every provider field as a quoted string, so a
    /// numeric or boolean key lands on disk as `LLAMACPP_PORT: '11543'`. A typed
    /// `get_param::<usize>()` used to fail on that, and every caller swallowed
    /// the error with `.ok()` / `.unwrap_or(default)` — the setting appeared to
    /// save and did nothing. The env-var branch of `get_param` had always
    /// repaired this via `parse_env_value`; only the config-FILE branch did not.
    #[test]
    #[serial]
    fn quoted_scalars_in_the_config_file_still_parse_as_their_real_type() -> Result<(), ConfigError>
    {
        let config = new_test_config();

        // Exactly the four shapes the Llama Server settings pane writes.
        config.set_param("LLAMACPP_PORT", "11543")?;
        config.set_param("LLAMACPP_CONTEXT_SIZE", "0")?;
        config.set_param("LLAMACPP_TIMEOUT", "600")?;
        config.set_param("LLAMACPP_ENABLE_THINKING", "false")?;

        assert_eq!(config.get_param::<usize>("LLAMACPP_PORT")?, 11543);
        assert_eq!(config.get_param::<usize>("LLAMACPP_CONTEXT_SIZE")?, 0);
        assert_eq!(config.get_param::<u64>("LLAMACPP_TIMEOUT")?, 600);
        assert!(!config.get_param::<bool>("LLAMACPP_ENABLE_THINKING")?);

        Ok(())
    }

    /// The repair above must run ONLY on the failure path. A string-typed key
    /// whose value merely looks numeric has to survive as a string — coercing it
    /// would corrupt real settings (an AWS profile named "12345", a numeric
    /// account id, a version string).
    #[test]
    #[serial]
    fn a_string_key_that_looks_numeric_is_not_coerced() -> Result<(), ConfigError> {
        let config = new_test_config();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let profile_key = format!("BIOROUTER_TEST_NUMERIC_PROFILE_{suffix}");
        let version_key = format!("BIOROUTER_TEST_NUMERIC_VERSION_{suffix}");
        config.set_param(&profile_key, "12345")?;
        config.set_param(&version_key, "2024")?;

        assert_eq!(config.get_param::<String>(&profile_key)?, "12345");
        assert_eq!(config.get_param::<String>(&version_key)?, "2024");
        Ok(())
    }

    /// A genuinely unparseable value must report the ORIGINAL type error, not a
    /// confusing secondary parse failure — the caller needs to know the key was
    /// the wrong type, not that some fallback parser also gave up.
    #[test]
    #[serial]
    fn an_uncoercible_value_still_errors() {
        let config = new_test_config();
        config.set_param("LLAMACPP_PORT", "not-a-port").unwrap();
        assert!(config.get_param::<usize>("LLAMACPP_PORT").is_err());
    }

    #[test]
    fn test_complex_type() -> Result<(), ConfigError> {
        #[derive(Deserialize, Debug, PartialEq)]
        struct TestStruct {
            field1: String,
            field2: i32,
        }

        let config = new_test_config();

        // Set a complex value
        config.set_param(
            "complex_key",
            serde_json::json!({
                "field1": "hello",
                "field2": 42
            }),
        )?;

        let value: TestStruct = config.get_param("complex_key")?;
        assert_eq!(value.field1, "hello");
        assert_eq!(value.field2, 42);

        Ok(())
    }

    #[test]
    fn test_missing_value() {
        let config = new_test_config();

        let result: Result<String, ConfigError> = config.get_param("nonexistent_key");
        assert!(matches!(result, Err(ConfigError::NotFound(_))));
    }

    #[test]
    fn test_yaml_formatting() -> Result<(), ConfigError> {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        let config = Config::new_with_file_secrets(config_file.path(), secrets_file.path())?;

        config.set_param("key1", "value1")?;
        config.set_param("key2", 42)?;

        // Read the file directly to check YAML formatting
        let content = std::fs::read_to_string(config_file.path())?;
        assert!(content.contains("key1: value1"));
        assert!(content.contains("key2: 42"));

        Ok(())
    }

    #[test]
    fn test_value_management() -> Result<(), ConfigError> {
        let config = new_test_config();

        config.set_param("test_key", "test_value")?;
        config.set_param("another_key", 42)?;
        config.set_param("third_key", true)?;

        let _values = config.load()?;

        let result: Result<String, ConfigError> = config.get_param("key");
        assert!(matches!(result, Err(ConfigError::NotFound(_))));

        Ok(())
    }

    #[test]
    fn test_file_based_secrets_management() -> Result<(), ConfigError> {
        let config = new_test_config();

        config.set_secret("key", &"value")?;

        let value: String = config.get_secret("key")?;
        assert_eq!(value, "value");

        config.delete_secret("key")?;

        let result: Result<String, ConfigError> = config.get_secret("key");
        assert!(matches!(result, Err(ConfigError::NotFound(_))));

        Ok(())
    }

    #[test]
    fn an_install_undo_preserves_a_newer_saved_credential() -> Result<(), ConfigError> {
        let config = new_test_config();
        let key = "fixture_shared_setting";
        let provisional = Value::String("while installing".into());
        config.set_secret(key, &"original")?;
        let before = config.replace_saved_secret(key, provisional.clone())?;
        assert_eq!(before, Some(Value::String("original".into())));
        config.set_secret(key, &"later edit")?;
        config.restore_saved_secret_if_matches(key, &provisional, before.clone())?;
        assert_eq!(
            config.all_secrets()?.get(key),
            Some(&Value::String("later edit".into()))
        );
        config.delete_secret(key)?;
        config.restore_saved_secret_if_matches(key, &provisional, before.clone())?;
        assert!(!config.all_secrets()?.contains_key(key));

        let absent = config.replace_saved_secret(key, provisional.clone())?;
        config.restore_saved_secret_if_matches(key, &provisional, absent)?;
        assert!(!config.all_secrets()?.contains_key(key));
        config.replace_saved_secret(key, provisional.clone())?;
        config.restore_saved_secret_if_matches(key, &provisional, before)?;
        assert_eq!(
            config.all_secrets()?.get(key),
            Some(&Value::String("original".into()))
        );
        Ok(())
    }

    #[test]
    #[serial]
    fn test_secret_management() -> Result<(), ConfigError> {
        let config = new_test_config();

        // Test setting and getting a simple secret
        config.set_secret(
            "biorouter_test_config_api_key",
            &Value::String("secret123".to_string()),
        )?;
        let value: String = config.get_secret("biorouter_test_config_api_key")?;
        assert_eq!(value, "secret123");

        // Test environment variable override. `API_KEY` is a name a provider
        // could plausibly resolve, so the key is namespaced to this test.
        {
            let _env = TestEnvVar::set("BIOROUTER_TEST_CONFIG_API_KEY", "env_secret");
            let value: String = config.get_secret("biorouter_test_config_api_key")?;
            assert_eq!(value, "env_secret");
        }

        // Test deleting a secret
        config.delete_secret("biorouter_test_config_api_key")?;
        let result: Result<String, ConfigError> =
            config.get_secret("biorouter_test_config_api_key");
        assert!(matches!(result, Err(ConfigError::NotFound(_))));

        Ok(())
    }

    #[test]
    fn test_multiple_secrets() -> Result<(), ConfigError> {
        let config = new_test_config();

        // Set multiple secrets
        config.set_secret("key1", &Value::String("secret1".to_string()))?;
        config.set_secret("key2", &Value::String("secret2".to_string()))?;

        // Verify both exist
        let value1: String = config.get_secret("key1")?;
        let value2: String = config.get_secret("key2")?;
        assert_eq!(value1, "secret1");
        assert_eq!(value2, "secret2");

        // Delete one secret
        config.delete_secret("key1")?;

        // Verify key1 is gone but key2 remains
        let result1: Result<String, ConfigError> = config.get_secret("key1");
        let value2: String = config.get_secret("key2")?;
        assert!(matches!(result1, Err(ConfigError::NotFound(_))));
        assert_eq!(value2, "secret2");

        Ok(())
    }

    #[test]
    fn test_concurrent_writes() -> Result<(), ConfigError> {
        use std::sync::{Arc, Barrier, Mutex};
        use std::thread;

        let config = Arc::new(new_test_config());
        let barrier = Arc::new(Barrier::new(3)); // For 3 concurrent threads
        let values = Arc::new(Mutex::new(Mapping::new()));
        let mut handles = vec![];

        // Initialize with empty values
        config.save_values(Default::default())?;

        // Spawn 3 threads that will try to write simultaneously
        for i in 0..3 {
            let config = Arc::clone(&config);
            let barrier = Arc::clone(&barrier);
            let values = Arc::clone(&values);
            let handle = thread::spawn(move || -> Result<(), ConfigError> {
                // Wait for all threads to reach this point
                barrier.wait();

                // Get the lock and update values
                let mut values = values.lock().unwrap();
                values.insert(
                    serde_yaml::to_value(format!("key{}", i)).unwrap(),
                    serde_yaml::to_value(format!("value{}", i)).unwrap(),
                );

                // Write all values
                config.save_values(values.clone())?;
                Ok(())
            });
            handles.push(handle);
        }

        // Wait for all threads to complete
        for handle in handles {
            handle.join().unwrap()?;
        }

        // Verify all values were written correctly
        let final_values = config.all_values()?;

        // Print the final values for debugging
        println!("Final values: {:?}", final_values);

        assert_eq!(
            final_values.len(),
            3,
            "Expected 3 values, got {}",
            final_values.len()
        );

        for i in 0..3 {
            let key = format!("key{}", i);
            let value = format!("value{}", i);
            assert!(
                final_values.contains_key(&key),
                "Missing key {} in final values",
                key
            );
            assert_eq!(
                final_values.get(&key).unwrap(),
                &Value::String(value),
                "Incorrect value for key {}",
                key
            );
        }

        Ok(())
    }

    #[test]
    fn test_config_recovery_from_backup() -> Result<(), ConfigError> {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        let config = Config::new_with_file_secrets(config_file.path(), secrets_file.path())?;

        // Create a valid config first
        config.set_param("key1", "value1")?;

        // Verify the backup was created by the first write
        let backup_paths = config.get_backup_paths();
        println!("Backup paths: {:?}", backup_paths);
        for (i, path) in backup_paths.iter().enumerate() {
            println!("Backup {} exists: {}", i, path.exists());
        }

        // Make another write to ensure backup is created
        config.set_param("key2", 42)?;

        // Check again
        for (i, path) in backup_paths.iter().enumerate() {
            println!(
                "After second write - Backup {} exists: {}",
                i,
                path.exists()
            );
        }

        // Corrupt the main config file
        std::fs::write(config_file.path(), "invalid: yaml: content: [unclosed")?;

        // Try to load values - should recover from backup
        let recovered_values = config.all_values()?;
        println!("Recovered values: {:?}", recovered_values);

        // Should have recovered the data
        assert!(
            !recovered_values.is_empty(),
            "Should have recovered at least one key"
        );

        Ok(())
    }

    #[test]
    fn test_config_recovery_creates_fresh_file() -> Result<(), ConfigError> {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        let config = Config::new_with_file_secrets(config_file.path(), secrets_file.path())?;

        // Create a corrupted config file with no backup
        std::fs::write(config_file.path(), "invalid: yaml: content: [unclosed")?;

        // Try to load values - should create a fresh default config
        let recovered_values = config.all_values()?;

        // Should return empty config
        assert_eq!(recovered_values.len(), 0);

        // Verify that a clean config file was written to disk
        let file_content = std::fs::read_to_string(config_file.path())?;

        // Should be valid YAML (empty object)
        let parsed: serde_yaml::Value = serde_yaml::from_str(&file_content)?;
        assert!(parsed.is_mapping());

        // Should be able to load it again without issues
        let reloaded_values = config.all_values()?;
        assert_eq!(reloaded_values.len(), 0);

        Ok(())
    }

    #[test]
    fn test_config_file_creation_when_missing() -> Result<(), ConfigError> {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        let config_path = config_file.path().to_path_buf();
        let config = Config::new_with_file_secrets(&config_path, secrets_file.path())?;

        // Delete the file to simulate it not existing
        std::fs::remove_file(&config_path)?;
        assert!(!config_path.exists());

        // Try to load values - should create a fresh default config file
        let values = config.all_values()?;

        // Should return empty config
        assert_eq!(values.len(), 0);

        // Verify that the config file was created
        assert!(config_path.exists());

        // Verify that it's valid YAML
        let file_content = std::fs::read_to_string(&config_path)?;
        let parsed: serde_yaml::Value = serde_yaml::from_str(&file_content)?;
        assert!(parsed.is_mapping());

        // Should be able to load it again without issues
        let reloaded_values = config.all_values()?;
        assert_eq!(reloaded_values.len(), 0);

        Ok(())
    }

    #[test]
    fn test_config_recovery_from_backup_when_missing() -> Result<(), ConfigError> {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        let config_path = config_file.path().to_path_buf();
        let config = Config::new_with_file_secrets(&config_path, secrets_file.path())?;

        // First, create a config with some data
        config.set_param("test_key_backup", "backup_value")?;
        config.set_param("another_key", 42)?;

        // Verify the backup was created
        let backup_paths = config.get_backup_paths();
        let primary_backup = &backup_paths[0]; // .bak file

        // Make sure we have a backup by doing another write
        config.set_param("third_key", true)?;
        assert!(primary_backup.exists(), "Backup should exist after writes");

        // Now delete the main config file to simulate it being lost
        std::fs::remove_file(&config_path)?;
        assert!(!config_path.exists());

        // Try to load values - should recover from backup
        let recovered_values = config.all_values()?;

        // Should have recovered the data from backup
        assert!(
            !recovered_values.is_empty(),
            "Should have recovered data from backup"
        );

        // Verify the main config file was restored
        assert!(config_path.exists(), "Main config file should be restored");

        // Verify we can load the data (using a key that won't conflict with env vars)
        if let Ok(backup_value) = config.get_param::<String>("test_key_backup") {
            // If we recovered the key, great!
            assert_eq!(backup_value, "backup_value");
        }
        // Note: Due to back up rotation, we might not get the exact same data,
        // but we should get some data back

        Ok(())
    }

    #[test]
    fn test_atomic_write_prevents_corruption() -> Result<(), ConfigError> {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        let config = Config::new_with_file_secrets(config_file.path(), secrets_file.path())?;

        // Set initial values
        config.set_param("key1", "value1")?;

        // Verify the config file exists and is valid
        assert!(config_file.path().exists());
        let content = std::fs::read_to_string(config_file.path())?;
        assert!(serde_yaml::from_str::<serde_yaml::Value>(&content).is_ok());

        // No staging file should survive a successful write. Asserting on one
        // fixed name would go vacuous the moment the staging path stopped being
        // a fixed name — which is exactly what it had to stop being — so look
        // for any `.tmp` sibling instead.
        let dir = config_file.path().parent().unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name.ends_with(".tmp")
                    && name.starts_with(
                        &config_file
                            .path()
                            .file_name()
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                    )
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "staging files should be cleaned up, found {leftovers:?}"
        );

        Ok(())
    }

    /// Two writers must never stage through the same path.
    ///
    /// It was `config_path.with_extension("tmp")` — one name for every writer
    /// in every process — and `save_values` holds an **exclusive lock** on
    /// whatever it opens there. Once one writer renames that shared file onto
    /// `config.yaml`, a second writer that already had it open is holding an
    /// exclusive lock on the live config file. Under `flock` (unix) that is
    /// advisory and invisible; under `LockFileEx` (Windows) it is mandatory,
    /// and a concurrent reader gets `ERROR_LOCK_VIOLATION` instead of the file.
    /// That read is how `ModelConfig::new` came back `Err` and panicked
    /// `test (windows-latest)` in tests that never touch the config layer.
    ///
    /// Asserted on the path rather than by racing threads, deliberately: the
    /// race needs an interleaving CI produces and a laptop rarely does, and on
    /// unix it cannot be observed at all. Uniqueness is the property, and it is
    /// checkable everywhere.
    #[test]
    fn two_writes_never_share_a_staging_path() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        let mut seen = std::collections::HashSet::new();
        for _ in 0..64 {
            let staged = config.staging_path();
            assert_eq!(
                staged.parent(),
                config_path.parent(),
                "staging must be a sibling of the config file or the rename is not atomic"
            );
            assert_ne!(staged, config_path, "staging must not BE the config file");
            assert!(
                staged.to_string_lossy().ends_with(".tmp"),
                "staging paths stay recognisable as staging: {}",
                staged.display()
            );
            assert!(
                seen.insert(staged.clone()),
                "two writes staged through {} — the second one can end up holding an \
                 exclusive lock on config.yaml after the first renames it into place",
                staged.display()
            );
        }
        assert!(
            seen.iter().all(|p| p
                .to_string_lossy()
                .contains(&std::process::id().to_string())),
            "the staging name must also separate PROCESSES: the daemon, the CLI and the \
             Electron host all write this directory"
        );
    }

    /// A reader must never see a config-layer failure that the config layer
    /// itself caused.
    ///
    /// This is the shape the flake took: many threads reach `Config::load` at
    /// once at start-up, `config.yaml` does not exist yet, and every one of
    /// them takes the create-and-save branch. The only answer any of them may
    /// give for a key that is not set is `NotFound` — never an I/O or lock
    /// error, which callers are entitled to read as "the value is broken".
    ///
    /// On unix this passes with or without the fix (`flock` is advisory), so it
    /// is not the fail-before test — `two_writes_never_share_a_staging_path` is.
    /// It is here because it is the assertion that runs on the platform where
    /// the bug actually happens.
    ///
    /// ⚠ It caught a **second** cause on Windows after the first was fixed, and
    /// that is the argument for keeping an assertion whose failure mode is
    /// platform-only: with the staging paths made unique, the storm's remaining
    /// hazard was the *renames themselves*, which make the destination name
    /// briefly unopenable. See
    /// [`Config::create_default_config_if_missing`] for that cause and
    /// `a_startup_storm_survives_the_denials_windows_answers_a_replacement_with`
    /// for the same assertion with the denial injected, which fails everywhere.
    #[test]
    fn a_startup_storm_on_a_missing_config_never_reports_anything_but_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let config = std::sync::Arc::new(
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap(),
        );

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
        let workers: Vec<_> = (0..16)
            .map(|_| {
                let config = std::sync::Arc::clone(&config);
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    (0..8)
                        .map(|_| config.get_param::<i32>("A_KEY_NOBODY_SET"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();

        for worker in workers {
            for outcome in worker.join().unwrap() {
                assert!(
                    matches!(outcome, Err(ConfigError::NotFound(_))),
                    "an unset key must read as NotFound even while other threads are creating \
                     the config file; got {outcome:?}"
                );
            }
        }
    }

    /// The three ways Windows says "this name is being replaced right now",
    /// and the failures that mean something else and must not be retried.
    #[test]
    fn a_name_being_replaced_is_transient_and_a_missing_file_is_not() {
        assert!(
            is_transiently_unavailable(&IoFaults::access_denied()),
            "ERROR_ACCESS_DENIED is what a read of a name mid-replacement gets, and it is \
             the error the Windows CI failure carried"
        );

        for kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::InvalidData,
            std::io::ErrorKind::UnexpectedEof,
        ] {
            assert!(
                !is_transiently_unavailable(&std::io::Error::new(kind, "settled")),
                "{kind:?} is an answer about the file, not about contention for its name"
            );
        }

        // ERROR_SHARING_VIOLATION / ERROR_LOCK_VIOLATION reach Rust with no
        // named ErrorKind, so they are recognised by raw code — and only on the
        // platform those codes belong to.
        for code in [32, 33] {
            assert_eq!(
                is_transiently_unavailable(&std::io::Error::from_raw_os_error(code)),
                cfg!(windows),
                "raw os error {code} is a Windows sharing/lock violation; on unix the same \
                 number means something else entirely"
            );
        }
    }

    /// An operation that fails the way a name mid-replacement fails is retried,
    /// and the caller is told about it only if it never settles.
    ///
    /// Injected, because the failure is Windows-only, sub-millisecond, and
    /// produced by an interleaving of concurrent renames that no test can
    /// arrange — on unix `rename(2)` is atomic and the seam does not exist.
    #[test]
    fn a_read_that_fails_the_way_windows_fails_is_retried_rather_than_reported() {
        let attempts = std::cell::Cell::new(0usize);
        let outcome = retry_while_transiently_unavailable(|| {
            attempts.set(attempts.get() + 1);
            if attempts.get() < 4 {
                return Err(IoFaults::access_denied());
            }
            Ok("BIOROUTER_PROVIDER: versa_azure\n")
        });

        assert_eq!(
            outcome.unwrap(),
            "BIOROUTER_PROVIDER: versa_azure\n",
            "a transient denial must not become the caller's answer"
        );
        assert_eq!(attempts.get(), 4, "the operation must be retried in place");
    }

    #[test]
    fn a_failure_that_is_not_a_replacement_in_progress_is_reported_at_once() {
        let attempts = std::cell::Cell::new(0usize);
        let outcome = retry_while_transiently_unavailable(|| -> std::io::Result<()> {
            attempts.set(attempts.get() + 1);
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no such file",
            ))
        });

        assert_eq!(outcome.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(
            attempts.get(),
            1,
            "retrying a settled answer only delays it; the budget is for contention alone"
        );
    }

    #[test]
    fn a_denial_that_never_lifts_is_reported_once_the_budget_is_spent() {
        let attempts = std::cell::Cell::new(0usize);
        let outcome = retry_while_transiently_unavailable(|| -> std::io::Result<()> {
            attempts.set(attempts.get() + 1);
            Err(IoFaults::access_denied())
        });

        assert_eq!(
            outcome.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied,
            "a config the user genuinely cannot read must still say so"
        );
        assert_eq!(attempts.get(), TRANSIENT_IO_ATTEMPTS);
    }

    /// The Windows failure, simulated on every platform: a start-up storm in
    /// which **every** read of the config file is first answered "Access is
    /// denied." three times, exactly as a read racing a sibling's rename is.
    ///
    /// This is the fail-before test for the tolerance half.
    /// [`a_startup_storm_on_a_missing_config_never_reports_anything_but_not_found`]
    /// above is the same assertion against the real filesystem, and it can only
    /// fail on the platform that produces the failure — which is why it took a
    /// CI run to catch, and why this one exists beside it.
    #[test]
    fn a_startup_storm_survives_the_denials_windows_answers_a_replacement_with() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        config.io_faults.failing_read_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS / 2);
        let config = std::sync::Arc::new(config);

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let config = std::sync::Arc::clone(&config);
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    (0..4)
                        .map(|_| config.get_param::<i32>("A_KEY_NOBODY_SET"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();

        for worker in workers {
            for outcome in worker.join().unwrap() {
                assert!(
                    matches!(outcome, Err(ConfigError::NotFound(_))),
                    "an unset key must read as NotFound even while every read of the config \
                     file is being denied the way Windows denies a name mid-replacement; \
                     got {outcome:?}"
                );
            }
        }
    }

    /// Creating a config that is missing must not overwrite a config that is
    /// not.
    ///
    /// This is the fail-before test for the root cause. Every thread in a
    /// start-up storm reaches the create path, and each one used to stage its
    /// own copy of the same default and rename it over whatever had landed
    /// meanwhile — turning one needed file creation into N replacements, each
    /// of which makes the destination name briefly unopenable on Windows.
    #[test]
    fn a_create_that_loses_the_race_adopts_the_winner_instead_of_clobbering_it() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        // Another writer got there between our existence check and our write.
        let sibling = "A_KEY_A_SIBLING_WROTE: 7\n";
        std::fs::write(&config_path, sibling).unwrap();

        let values = config
            .create_default_config_if_missing(Mapping::new())
            .unwrap();

        assert_eq!(
            values.get("A_KEY_A_SIBLING_WROTE"),
            Some(&serde_yaml::Value::from(7)),
            "the sibling's config is the answer, not the default we were about to write"
        );
        assert_eq!(
            std::fs::read_to_string(&config_path).unwrap(),
            sibling,
            "and it must still be on disk: a create-if-missing that replaces is a data loss"
        );
    }

    /// The narrow half of the same rule: the file appears *after* the existence
    /// check, so our write is the one that loses.
    #[test]
    fn a_write_that_loses_to_a_sibling_answers_with_the_siblings_config() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        // Our rename is denied the way Windows denies one against a name being
        // replaced — because that is exactly what happened: the sibling landed.
        let sibling = "A_KEY_A_SIBLING_WROTE: 7\n";
        config.io_faults.failing_rename_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS);
        *config
            .io_faults
            .sibling_lands_on_rename_fault
            .lock()
            .unwrap() = Some(sibling.to_string());

        let values = config
            .create_default_config_if_missing(Mapping::new())
            .unwrap();

        assert_eq!(
            values.get("A_KEY_A_SIBLING_WROTE"),
            Some(&serde_yaml::Value::from(7)),
            "a write that lost the race is answered by reading the winner, not by \
             reporting a failure or returning an empty default"
        );
        assert!(
            !config
                .staging_path()
                .parent()
                .unwrap()
                .read_dir()
                .unwrap()
                .any(|entry| entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")),
            "a failed write must not leave its staging file behind"
        );
    }

    /// A config file that has not moved is read from disk once.
    ///
    /// The assertion is the ATTEMPT COUNT, not the returned value: two reads
    /// that agree are indistinguishable from one read and a cache hit, and it
    /// is the second read that this exists to remove. `get_param` is on the
    /// path of `ModelConfig::new`, the privacy tier resolver, the extension map
    /// and the agent's turn loop, and before this every one of those lookups
    /// re-read and re-parsed the whole file.
    #[test]
    fn a_second_lookup_of_an_unchanged_config_reads_the_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "A_KEY_THAT_IS_SET: 7\n").unwrap();
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        assert_eq!(config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(), 7);
        let after_first = config.io_probe.read_attempts();
        assert_eq!(after_first, 1, "the first lookup must read the file");

        for _ in 0..32 {
            assert_eq!(config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(), 7);
            // A key that is absent still resolves through the same load.
            assert!(matches!(
                config.get_param::<i32>("A_KEY_NOBODY_SET"),
                Err(ConfigError::NotFound(_))
            ));
        }

        assert_eq!(
            config.io_probe.read_attempts(),
            after_first,
            "an unchanged config file must be read once, not once per lookup"
        );
    }

    /// A start-up storm on a missing config file creates it **once**.
    ///
    /// The width of that storm is the whole reason #188 and #197 exist: every
    /// thread reaching `load` while `config.yaml` is absent takes the create
    /// branch, so one needed file creation became N replacements of it, and on
    /// Windows each replacement makes the destination name briefly unopenable.
    /// Both PRs made the storm SURVIVABLE. This is the half that makes it stop
    /// happening: the single-flight gate means exactly one caller runs the
    /// create branch and the rest take its result.
    ///
    /// Deterministic despite the threads, because the count is bounded by the
    /// gate rather than by scheduling: a thread that arrives after the file
    /// exists reads it, and a thread that queued behind the winner finds the
    /// winner's answer under the same stamp it sampled.
    #[test]
    fn a_startup_storm_creates_the_config_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let config = std::sync::Arc::new(
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap(),
        );

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
        let workers: Vec<_> = (0..16)
            .map(|_| {
                let config = std::sync::Arc::clone(&config);
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    (0..8)
                        .map(|_| config.get_param::<i32>("A_KEY_NOBODY_SET"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();

        for worker in workers {
            for outcome in worker.join().unwrap() {
                assert!(
                    matches!(outcome, Err(ConfigError::NotFound(_))),
                    "an unset key must still read as NotFound; got {outcome:?}"
                );
            }
        }

        assert!(config_path.exists(), "the storm must still create the file");
        assert_eq!(
            config.io_probe.config_writes(),
            1,
            "128 lookups against a missing config file must produce ONE write, not one \
             per thread that saw it missing"
        );
    }

    /// A write made through this process is visible to the very next lookup —
    /// on every path that writes, not just the one that is easiest to test.
    ///
    /// ⚠ This is why invalidation lives in `save_values` and not in
    /// `set_param`. Four of that function's callers do not hold `guard`, and
    /// one of them is the create branch of `load` itself.
    #[test]
    fn every_write_path_is_visible_to_the_next_lookup() -> Result<(), ConfigError> {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let config = Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml"))?;

        // Warm the cache on a file that does not exist yet.
        assert!(config.all_values()?.is_empty());

        config.set_param("k_set", "one")?;
        assert_eq!(config.get_param::<String>("k_set")?, "one");

        config.update_param::<String, _, _>("k_set", |v| *v = "two".to_string())?;
        assert_eq!(config.get_param::<String>("k_set")?, "two");

        config.delete("k_set")?;
        assert!(matches!(
            config.get_param::<String>("k_set"),
            Err(ConfigError::NotFound(_))
        ));

        config.save_values(Mapping::from_iter([(
            serde_yaml::to_value("k_saved")?,
            serde_yaml::to_value("direct")?,
        )]))?;
        assert_eq!(config.get_param::<String>("k_saved")?, "direct");

        config.clear()?;
        assert!(
            config.all_values()?.is_empty(),
            "a cleared config must not be served out of the cache"
        );

        Ok(())
    }

    /// A change another process made is picked up without a restart.
    ///
    /// The desktop app and the CLI share one `config.yaml`, so this is a
    /// correctness requirement rather than a nicety: `BIOROUTER_PROVIDER` is a
    /// capability key the privacy tier resolver reads through `get_param`, and
    /// a stale answer there is a stale tier.
    #[test]
    fn a_change_made_outside_this_process_is_picked_up_by_the_next_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "A_SHARED_KEY: before\n").unwrap();
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        assert_eq!(
            config.get_param::<String>("A_SHARED_KEY").unwrap(),
            "before"
        );

        // Another process rewrites the file. Nothing tells us it happened.
        std::fs::write(&config_path, "A_SHARED_KEY: after-an-external-write\n").unwrap();

        assert_eq!(
            config.get_param::<String>("A_SHARED_KEY").unwrap(),
            "after-an-external-write",
            "a config file rewritten by another process must not be served from cache"
        );

        // And a file that is removed underneath us is not served either.
        std::fs::remove_file(&config_path).unwrap();
        assert!(matches!(
            config.get_param::<String>("A_SHARED_KEY"),
            Err(ConfigError::NotFound(_))
        ));
        assert!(
            config_path.exists(),
            "reading a missing config still re-creates it"
        );
    }

    /// A load that CREATED the config file must not be filed under the absence
    /// it replaced.
    ///
    /// The load path writes — it creates a missing config, restores a backup
    /// over one, replaces one that will not parse — so its result describes the
    /// state it produced and not the state it started from. The create branch
    /// is the instance where getting this wrong is most obviously wrong: the
    /// entry would read "the file is absent, the values are the default" and
    /// be stored *after* making the file exist, so a later deletion would find
    /// a cache entry that matches, answer from it, and neither notice nor
    /// re-create the file.
    #[test]
    fn a_load_that_created_the_file_is_not_cached_as_the_absence_it_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        assert!(config.all_values().unwrap().is_empty());
        assert!(config_path.exists(), "the first read creates the file");

        std::fs::remove_file(&config_path).unwrap();

        assert!(config.all_values().unwrap().is_empty());
        assert!(
            config_path.exists(),
            "the file is absent again and this read must act on that, not answer from an \
             entry describing the absence the previous read already ended"
        );
    }

    /// `POST /config/recover` is implemented as a forced re-read, so there has
    /// to be a way to force one.
    #[test]
    fn an_explicit_invalidation_forces_a_re_read() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "A_KEY_THAT_IS_SET: 1\n").unwrap();
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        assert_eq!(config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(), 1);
        let after_first = config.io_probe.read_attempts();

        config.invalidate_values_cache();
        assert_eq!(config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(), 1);

        assert!(
            config.io_probe.read_attempts() > after_first,
            "invalidating must actually send the next lookup to the disk"
        );
    }

    /// Nothing on the uncached load path may reach back through the cache.
    ///
    /// `load_shared` holds `values_read` across the whole of `load_uncached`,
    /// and a `std::sync::Mutex` is not reentrant — so a `get_param` or
    /// `all_values` added anywhere underneath it (a settings lookup inside a
    /// backup routine, an extension read while recovering) deadlocks the
    /// process against itself.
    ///
    /// ⚠ Asserted from the source rather than by running anything, because the
    /// failure mode is a **hung** `cargo test` and not a failing assertion —
    /// the most expensive shape a defect in this file can take, and one no
    /// green run can rule out. `load_uncached` writes (it creates a missing
    /// config), so the reachable set is much larger than it looks.
    #[test]
    fn nothing_on_the_uncached_load_path_reaches_back_through_the_cache() {
        /// The body of `fn <name>`, by brace matching from its declaration.
        ///
        /// `get` rather than `[..]` throughout: this file is full of non-ASCII
        /// prose, `clippy::string_slice` is denied, and a matcher that returns
        /// `None` where it would have panicked is caught by the non-vacuity
        /// floor below rather than taking the test run down.
        fn body<'a>(src: &'a str, name: &str) -> Option<&'a str> {
            let decl = ["(", "<"]
                .iter()
                .filter_map(|suffix| src.find(&format!("fn {name}{suffix}")))
                .min()?;
            let open = decl + src.get(decl..)?.find('{')?;
            let mut depth = 0usize;
            for (offset, ch) in src.get(open..)?.char_indices() {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return src.get(open..open + offset + 1);
                        }
                    }
                    _ => {}
                }
            }
            None
        }

        let source = include_str!("base.rs");
        let production = source
            .split_once("#[cfg(test)]\nmod tests {")
            .expect("this file ends with its test module")
            .0;
        // ⚠ Slicing at the FIRST `#[cfg(test)]` would cut the file off at
        // `IoFaults`, half way up the production half, and the scan would go
        // quietly vacuous. The floor below is what catches that if this
        // marker ever stops being the last one.

        // Two patterns, because one of them alone was measured to be blind to
        // the shape a future edit is MOST likely to take.
        //
        // `calls` walks the graph: `self.foo(` / `Self::foo(` for methods, and
        // a bare `foo(` for free functions — `load_init_config_if_exists` is a
        // one-line wrapper around one, and a config read added inside it would
        // otherwise be invisible. Bare calls match a great deal that is not a
        // function in this file (`format(`, `push(`, `min(`); `body` returns
        // `None` for every one of those, so they cost nothing.
        let method_calls = regex::Regex::new(r"(?:self\.|Self::)([a-z_][a-z0-9_]*)\s*\(")
            .expect("a compile-time-constant pattern");
        // ⚠ The leading `[^.\w:]` is consumed, not looked behind — the `regex`
        // crate has no lookbehind — and it is what stops `.load(` on an
        // `AtomicUsize` being read as a call to `Config::load`. That false
        // positive is not hypothetical: it fired on `IoFaults::failing_reads`
        // the first time this pattern was written without it.
        let free_calls = regex::Regex::new(r"(?:^|[^.\w:])([a-z_][a-z0-9_]*)\s*\(")
            .expect("a compile-time-constant pattern");
        // `reaching_back` is receiver-agnostic and is the assertion itself.
        // ⚠ `Config::global().get_param(...)` is the workspace's dominant idiom
        // for reading a setting — `model.rs`, `config/extensions.rs` and every
        // `get_biorouter_*` accessor use it — and it matches NEITHER arm of the
        // graph walk above, because the receiver is a call rather than `self`.
        // In production `Config::global()` and `self` are the same instance, so
        // it deadlocks exactly the same way. `Config::global()` is therefore
        // refused on this path outright, whatever is called on it.
        //
        // Plain `.load(` is deliberately NOT in here: `Config::load` is private
        // and every call to it is `self.load(`, which the graph walk above
        // catches, whereas `AtomicUsize::load` is all over this file.
        let reaching_back = regex::Regex::new(
            r"(?:Config::global\s*\(\s*\)|\.(?:get_param|all_values|load_shared)\s*(?:::<[^>]*>)?\s*\()",
        )
        .expect("a compile-time-constant pattern");

        let mut reachable = std::collections::BTreeSet::new();
        let mut frontier = vec!["load_uncached".to_string()];
        let mut scanned_bytes = 0usize;
        while let Some(name) = frontier.pop() {
            if !reachable.insert(name.clone()) {
                continue;
            }
            let Some(fn_body) = body(production, &name) else {
                continue;
            };
            scanned_bytes += fn_body.len();
            assert!(
                !reaching_back.is_match(fn_body),
                "{name} reads config through the cached path, and it runs while `values_read` \
                 is held — that is a self-deadlock, and it will show up as a HUNG test run \
                 rather than a failing one"
            );
            for found in method_calls
                .captures_iter(fn_body)
                .chain(free_calls.captures_iter(fn_body))
            {
                let callee = found[1].to_string();
                if !reachable.contains(&callee) && body(production, &callee).is_some() {
                    frontier.push(callee);
                }
            }
        }

        // Non-vacuity floor: a scan that walks nothing proves nothing, and the
        // shape it would take here is a body matcher that failed and returned
        // an empty set — `body` brace-matches without knowing about strings or
        // comments, so one unbalanced brace inside either would truncate a body
        // silently.
        for expected in [
            "save_values",
            "create_backup_if_needed",
            "create_default_config_if_missing",
            "try_restore_from_backup",
            "read_config_file",
            "install_staged_config",
            "load_init_config_from_workspace",
        ] {
            assert!(
                reachable.contains(expected),
                "the scan did not reach {expected}, so it is not measuring the load path: \
                 {reachable:?}"
            );
        }
        assert!(
            scanned_bytes > 4_000,
            "only {scanned_bytes} bytes of function bodies were scanned; the body matcher \
             is truncating and the assertions above are running on fragments"
        );

        for forbidden in ["load", "load_shared", "get_param", "all_values"] {
            assert!(
                !reachable.contains(forbidden),
                "{forbidden} is reachable from load_uncached, which runs while `values_read` \
                 is held — that is a self-deadlock, and it will show up as a HUNG test run \
                 rather than a failing one. Reached via: {reachable:?}"
            );
        }
    }

    /// A config the user genuinely cannot read spends the retry BUDGET once,
    /// while still attempting once per lookup.
    ///
    /// #197's retry admits `PermissionDenied` on every platform, because that
    /// is what Windows answers a read of a name mid-replacement with and the
    /// rule has to be testable where it can be tested. The cost it left behind
    /// is a config that genuinely cannot be read paying ~63 ms (8 attempts with
    /// backoff) per `get_param` to reach the same refusal. Narrowing the
    /// predicate to `cfg!(windows)` would make the retry rule untestable
    /// everywhere it matters, so its own follow-up asked for the verdict to be
    /// cached instead — and the predicate is untouched here.
    ///
    /// ⚠ The verdict, and not the error. See
    /// `a_read_failure_that_lifts_is_noticed_on_the_very_next_lookup` for what
    /// caching the error itself would have cost, and
    /// [`ValuesCache::retry_did_not_help_at`] for why that is the worse trade.
    #[test]
    fn an_unreadable_config_spends_the_retry_budget_once_not_once_per_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "A_KEY_THAT_IS_SET: 1\n").unwrap();
        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        // Denied more times than the budget allows, on every call: the failure
        // never lifts, which is the case retrying cannot help with.
        config.io_faults.failing_read_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS + 1);

        let first = config.get_param::<i32>("A_KEY_THAT_IS_SET");
        assert!(
            matches!(first, Err(ConfigError::FileError(_))),
            "a denial that never lifts is still reported; got {first:?}"
        );
        assert_eq!(
            config.io_probe.read_attempts(),
            TRANSIENT_IO_ATTEMPTS,
            "the first lookup spends the whole budget, exactly as before"
        );

        const FURTHER: usize = 16;
        for _ in 0..FURTHER {
            let repeated = config.get_param::<i32>("A_KEY_THAT_IS_SET");
            assert!(
                matches!(repeated, Err(ConfigError::FileError(_))),
                "the answer must not change; got {repeated:?}"
            );
        }

        assert_eq!(
            config.io_probe.read_attempts(),
            TRANSIENT_IO_ATTEMPTS + FURTHER,
            "each further lookup must make ONE attempt — not another whole {TRANSIENT_IO_ATTEMPTS}-attempt \
             budget ({} of them), and not zero, which would mean the refusal had been cached",
            TRANSIENT_IO_ATTEMPTS * (FURTHER + 1)
        );
    }

    /// A read failure that lifts is noticed on the very next lookup.
    ///
    /// ⚠ **This is the test that decides the shape of the whole cache.** The
    /// obvious way to stop re-spending the retry budget is to cache the error,
    /// and it is wrong: `is_transiently_unavailable` admits
    /// `ERROR_SHARING_VIOLATION`, which a virus scanner or indexer holding the
    /// file produces for longer than the ~63 ms budget, and a read can also
    /// fail from `EMFILE` on a daemon that spawns MCP subprocesses, or `EIO`,
    /// or `ESTALE` on a network config directory. **None of those moves the
    /// file's length or mtime**, so a cached error would be served for the rest
    /// of the process's life.
    ///
    /// And served to callers that all swallow it: `config/extensions.rs` reads
    /// a failed load as "no extensions", and every `get_biorouter_provider()`
    /// caller `.ok()`s it — so the privacy tier resolver's capability keys
    /// would read as unset. The process would run on defaults and look healthy.
    /// That is strictly worse than the ~63 ms this cache exists to remove.
    ///
    /// Nothing about the file changes here, deliberately: a fix that leaned on
    /// noticing a repair (permission bits in the [`FileStamp`], say) would pass
    /// a `chmod`-shaped test and still fail this one — and would be a fiction
    /// on Windows anyway, where a file is made unreadable by an ACL and
    /// `Permissions::readonly()` does not move when one is repaired.
    #[test]
    fn a_read_failure_that_lifts_is_noticed_on_the_very_next_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "A_KEY_THAT_IS_SET: 7\n").unwrap();
        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        config.io_faults.failing_read_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS + 1);

        let denied = config.get_param::<i32>("A_KEY_THAT_IS_SET");
        assert!(
            matches!(denied, Err(ConfigError::FileError(_))),
            "the read must fail first, or this test is asserting nothing; got {denied:?}"
        );
        let before = FileStamp::of(&config_path);

        // The scanner closes the file / the fd pressure passes. Nothing about
        // the FILE changed.
        config
            .io_faults
            .failing_read_attempts
            .store(0, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            FileStamp::of(&config_path),
            before,
            "the premise: nothing observable about the file moved, so a cached refusal \
             would never be revisited"
        );

        assert_eq!(
            config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(),
            7,
            "a transient read failure must not outlive the condition that caused it"
        );
    }

    /// A default config that could not be written is REPORTED, not swallowed.
    ///
    /// Both write paths returned `Ok` regardless, so an install running
    /// entirely on in-memory defaults — a config directory that cannot be
    /// written, a full disk — looked exactly like a healthy one, and every
    /// setting the user changed vanished at exit with nothing said.
    ///
    /// Reported out of band rather than returned: `load` staying answerable is
    /// what makes the start-up storm survivable, and
    /// `a_startup_storm_on_a_missing_config_never_reports_anything_but_not_found`
    /// asserts it directly.
    #[test]
    fn a_default_config_that_cannot_be_written_is_recorded_rather_than_swallowed() {
        let dir = tempfile::tempdir().unwrap();
        // The parent of the config file is a FILE, so creating the directory
        // fails. Portable, unlike a mode-0 directory: `chmod` does not mean the
        // same thing on Windows, and CI runs there.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "not a directory").unwrap();
        let config_path = blocked.join("config.yaml");
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        assert_eq!(config.last_write_error(), None, "nothing has failed yet");

        // The lookup still answers — that is deliberate and load-bearing.
        assert!(matches!(
            config.get_param::<i32>("A_KEY_NOBODY_SET"),
            Err(ConfigError::NotFound(_))
        ));

        let reported = config
            .last_write_error()
            .expect("a default config that could not be written must be reported somewhere");
        assert!(
            reported.contains("config directory"),
            "the report must name what actually failed; got {reported:?}"
        );

        // And it is not re-derived on every lookup either.
        for _ in 0..8 {
            let _ = config.get_param::<i32>("A_KEY_NOBODY_SET");
        }
        assert_eq!(
            config.io_probe.config_writes(),
            1,
            "an unwritable config directory must be hammered once, not once per lookup"
        );
    }

    /// **The provider and its model reach the file together or not at all.**
    ///
    /// `set_biorouter_provider` followed by `set_biorouter_model` is two
    /// `save_values` calls, and between them `config.yaml` holds the new
    /// provider beside the OLD model — measured at ~55 ms of `versa_azure`
    /// next to `gpt-6-astra` during one switch through
    /// `POST /config/set_provider`. A chat started in that window binds a pair
    /// nobody chose, and the provider is what decides the privacy capability a
    /// session starts at, so the mismatch is not cosmetic.
    ///
    /// The write COUNT is the assertion, because it is the mechanism: two
    /// writes is a window by construction and one write has none. Reading the
    /// file back cannot see this — the final state was always correct, which
    /// is exactly why the gap survived.
    #[test]
    fn the_default_provider_and_its_model_are_one_config_write() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::new_with_file_secrets(
            dir.path().join("config.yaml"),
            dir.path().join("secrets.yaml"),
        )
        .unwrap();
        config.set_param("A_KEY_ALREADY_HERE", "keep me").unwrap();

        let before = config.io_probe.config_writes();
        config
            .set_biorouter_provider_and_model("versa_azure", "gpt-6-astra")
            .unwrap();
        assert_eq!(
            config.io_probe.config_writes() - before,
            1,
            "the pair was written in more than one pass, so config.yaml held a mixed \
             provider/model pair in between"
        );

        assert_eq!(
            config.get_biorouter_provider().unwrap(),
            "versa_azure".to_string()
        );
        assert_eq!(
            config.get_biorouter_model().unwrap(),
            "gpt-6-astra".to_string()
        );
        assert_eq!(
            config.get_param::<String>("A_KEY_ALREADY_HERE").unwrap(),
            "keep me".to_string(),
            "one write for two keys must still be a read-modify-write of the whole file"
        );
    }

    /// A recorded write failure is cleared the moment a write succeeds.
    ///
    /// ⚠ Without this the record is permanent, and it is read by a **user-facing**
    /// surface: `POST /config/recover` warns "changes made in this session will
    /// not persist". A config directory can be unwritable at start-up — an
    /// unmounted volume, a full disk, a first-run permissions problem — and
    /// fine a minute later, and a warning that outlives its cause tells the
    /// user their settings are being lost while they are being saved. A false
    /// version of that message is worse than not having one.
    #[test]
    fn a_write_that_succeeds_clears_an_earlier_recorded_failure() {
        let dir = tempfile::tempdir().unwrap();
        // The config file's parent is a FILE, so the directory cannot be made.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "not a directory").unwrap();
        let config_path = blocked.join("config.yaml");
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        let _ = config.get_param::<i32>("A_KEY_NOBODY_SET");
        assert!(
            config.last_write_error().is_some(),
            "the premise: a write failure has been recorded"
        );

        // The volume mounts / the disk is emptied / the permission is fixed.
        std::fs::remove_file(&blocked).unwrap();
        config.set_param("A_KEY_THAT_IS_SET", 7).unwrap();

        assert_eq!(
            config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(),
            7,
            "the write really did land"
        );
        assert_eq!(
            config.last_write_error(),
            None,
            "settings are persisting again, so nothing may still be claiming they are not"
        );
    }

    /// A write that merely LOST A RACE is not a write failure.
    ///
    /// The two default-config paths need different answers here, which is why
    /// they are two functions: creating a missing config adopts whatever a
    /// sibling installed instead, and only a failure with no sibling to adopt
    /// is worth reporting. Recording the lost race as well would make every
    /// start-up storm report a write error.
    #[test]
    fn a_create_that_lost_a_race_is_not_recorded_as_a_write_failure() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        let sibling = "A_KEY_A_SIBLING_WROTE: 7\n";
        config.io_faults.failing_rename_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS);
        *config
            .io_faults
            .sibling_lands_on_rename_fault
            .lock()
            .unwrap() = Some(sibling.to_string());

        let values = config
            .create_default_config_if_missing(Mapping::new())
            .unwrap();

        assert_eq!(
            values.get("A_KEY_A_SIBLING_WROTE"),
            Some(&serde_yaml::Value::from(7))
        );
        assert_eq!(
            config.last_write_error(),
            None,
            "losing a race to a sibling is the expected outcome of a storm, not a fault \
             to report to the user"
        );
    }

    /// The M9 arm: a corrupted config with a usable backup, in a place the
    /// restore cannot be written.
    ///
    /// `try_restore_from_backup` logged its failed write and returned `Ok`, so
    /// the three recovery arms disagreed about the same condition: creating and
    /// replacing recorded it, restoring — the arm a corrupted `config.yaml`
    /// with a `.bak` beside it actually takes — did not. Measured on
    /// `332fdb2a`: `POST /config/recover` answered HTTP 200 `"Config recovery
    /// completed. Recovered 23 keys: …"` with no note, while `stat` still
    /// showed the 27 corrupt bytes.
    ///
    /// The write is failed by injection rather than by `chmod` so this runs on
    /// Windows too, where the retry machinery it passes through exists;
    /// `a_read_only_config_directory_is_the_condition_that_was_measured` below
    /// reproduces the literal permissions case on unix.
    #[test]
    fn a_backup_restored_over_a_config_that_could_not_be_written_is_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        // The exact 27 bytes of the measurement.
        std::fs::write(&config_path, "BIOROUTER_MODEL: [unclosed\n").unwrap();
        std::fs::write(
            dir.path().join("config.yaml.bak"),
            "BIOROUTER_MODEL: gpt-5.5\nA_KEY_THE_BACKUP_HAS: 7\n",
        )
        .unwrap();

        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        // Arming the whole budget spends it without a sibling landing, which is
        // how the write REPORTS rather than absorbs — see `IoFaults`.
        config.io_faults.failing_rename_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS);

        let values = config.all_values().expect("the backup is usable");
        assert_eq!(
            values.get("A_KEY_THE_BACKUP_HAS"),
            Some(&serde_json::json!(7)),
            "the recovery itself still has to work: the backup's values are what the \
             process runs on"
        );

        let reported = config.last_write_error().expect(
            "a backup that could not be written over the corrupt config must be reported \
             somewhere — this is the silence M9 measured",
        );
        assert!(
            !reported.is_empty(),
            "the record must carry the write error, not an empty marker"
        );

        assert_eq!(
            std::fs::read_to_string(&config_path).unwrap(),
            "BIOROUTER_MODEL: [unclosed\n",
            "and the claim the record makes must be true: the file on disk is still the \
             corrupt one, so every recovered key lives only in this process"
        );
    }

    /// A restore failure clears like any other, so the note cannot outlive it.
    ///
    /// The same requirement `a_write_that_succeeds_clears_an_earlier_recorded_failure`
    /// pins for the create path, asserted for the arm that now also records:
    /// `POST /config/recover` reads this, and a permanent "changes made in this
    /// session will not persist" tells the user their settings are being lost
    /// while they are being saved.
    #[test]
    fn a_write_that_succeeds_clears_a_failure_the_restore_path_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "BIOROUTER_MODEL: [unclosed\n").unwrap();
        std::fs::write(
            dir.path().join("config.yaml.bak"),
            "A_KEY_THE_BACKUP_HAS: 7\n",
        )
        .unwrap();

        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        config.io_faults.failing_rename_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS);

        let _ = config.all_values();
        assert!(
            config.last_write_error().is_some(),
            "the premise: the restore path recorded a write failure"
        );

        // ⚠ The fault is a count of attempts to fail applied PER CALL — the
        // atomic is never decremented — so it re-arms every write until it is
        // cleared here. The condition lifting is what this test is about.
        config.io_faults.failing_rename_attempts = std::sync::atomic::AtomicUsize::new(0);
        config.set_param("A_KEY_THAT_IS_SET", 9).unwrap();

        assert_eq!(
            config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(),
            9,
            "the write really did land"
        );
        assert_eq!(
            config.last_write_error(),
            None,
            "settings are persisting again, so nothing may still be claiming they are not"
        );
    }

    /// A restore that merely LOST A RACE is not a write failure.
    ///
    /// Reachable only from the missing-file arm of `load_uncached`: with the
    /// file present and corrupt there is nothing usable to adopt, which is why
    /// the M9 case above still records. Without this arm a start-up storm over
    /// a config directory holding a `.bak` would report a write error to a user
    /// whose settings are persisting perfectly well — the same false positive
    /// `a_create_that_lost_a_race_is_not_recorded_as_a_write_failure` exists to
    /// prevent one branch over.
    #[test]
    fn a_restore_that_lost_a_race_is_not_recorded_as_a_write_failure() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        // No config.yaml at all, so the restore runs from the missing-file arm.
        std::fs::write(
            dir.path().join("config.yaml.bak"),
            "A_KEY_THE_BACKUP_HAS: 7\n",
        )
        .unwrap();

        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        config.io_faults.failing_rename_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS);
        *config
            .io_faults
            .sibling_lands_on_rename_fault
            .lock()
            .unwrap() = Some("A_KEY_A_SIBLING_WROTE: 11\n".to_string());

        let values = config.all_values().unwrap();

        assert_eq!(
            values.get("A_KEY_A_SIBLING_WROTE"),
            Some(&serde_json::json!(11)),
            "what is on disk is the sibling's config, and that is what this process must run on"
        );
        assert_eq!(
            config.last_write_error(),
            None,
            "losing a race to a sibling is the expected outcome of a storm, not a fault \
             to report to the user"
        );
    }

    /// The literal condition M9 was measured under: `chmod 555` on the config
    /// directory, with a corrupt `config.yaml` and a usable `.bak` inside it.
    ///
    /// unix-only on purpose — a mode is not how Windows makes a directory
    /// unwritable, and the portable version of this assertion is
    /// `a_backup_restored_over_a_config_that_could_not_be_written_is_recorded`
    /// above. This one exists because that test injects the failure, and an
    /// injected failure is a statement about what the real one is believed to
    /// look like.
    #[cfg(unix)]
    #[test]
    fn a_read_only_config_directory_is_the_condition_that_was_measured() {
        use std::os::unix::fs::PermissionsExt;

        /// Restore the mode whatever happens: a `TempDir` whose directory is
        /// still 0o555 cannot delete its own contents, so a panic here would
        /// leak the directory rather than fail cleanly.
        struct RestoreMode(std::path::PathBuf);
        impl Drop for RestoreMode {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "BIOROUTER_MODEL: [unclosed\n").unwrap();
        std::fs::write(
            dir.path().join("config.yaml.bak"),
            "A_KEY_THE_BACKUP_HAS: 7\n",
        )
        .unwrap();

        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let _restore = RestoreMode(dir.path().to_path_buf());

        // Root ignores the mode, so the premise would be false and the test
        // would report a defect that is not there. Verify it instead.
        let probe = dir.path().join("writability-probe");
        if std::fs::write(&probe, "x").is_ok() {
            let _ = std::fs::remove_file(&probe);
            eprintln!("skipped: this process can write a 0o555 directory (running as root?)");
            return;
        }

        let values = config.all_values().expect("the backup is usable");
        assert_eq!(
            values.get("A_KEY_THE_BACKUP_HAS"),
            Some(&serde_json::json!(7)),
            "the recovery works; it is the reporting that did not"
        );
        assert!(
            config.last_write_error().is_some(),
            "an unwritable config directory must be reported, whatever made it unwritable"
        );
        assert_eq!(
            std::fs::read_to_string(&config_path).unwrap(),
            "BIOROUTER_MODEL: [unclosed\n",
            "the corrupt bytes are still there — `stat` said so in the measurement too"
        );
    }

    /// A recorded write failure is cleared once the config loads and can be
    /// written again — even though nothing has written it since.
    ///
    /// Finding F2 of the 2026-09-10 QA run on `7c96d796`: after one genuine
    /// write failure the permissions were restored and the file repaired, and
    /// three `POST /config/recover` calls on that healthy, writable, valid
    /// config all still answered `persisted: false` with the stale
    /// `Permission denied`. The clear lived only in `save_values`, and a config
    /// that loads needs no recovery, so the reload the route forces writes
    /// nothing and the record could only be cleared by an unrelated write.
    ///
    /// Portable on purpose: the parent directory is a FILE, as in
    /// `a_write_that_succeeds_clears_an_earlier_recorded_failure`, rather than a
    /// mode, which Windows does not have.
    #[test]
    fn a_recorded_write_failure_is_cleared_once_the_config_loads_and_can_be_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "not a directory").unwrap();
        let config_path = blocked.join("config.yaml");
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        let _ = config.all_values();
        assert!(
            config.last_write_error().is_some(),
            "the premise: a write failure has been recorded"
        );

        // Repaired the way F2 was, from OUTSIDE this process: the directory can
        // be written again and holds a config that loads.
        std::fs::remove_file(&blocked).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(&config_path, "A_KEY_ON_DISK: 7\n").unwrap();
        let writes_before = config.io_probe.config_writes();

        // What `POST /config/recover` does: drop the cache and reload.
        config.invalidate_values_cache();
        assert_eq!(
            config.all_values().unwrap().get("A_KEY_ON_DISK"),
            Some(&serde_json::json!(7))
        );
        assert_eq!(
            config.io_probe.config_writes(),
            writes_before,
            "the premise of F2: a config that loads needs no recovery, so the reload writes \
             nothing — and a clear that waits for a write never comes"
        );

        assert_eq!(
            config.last_write_error(),
            None,
            "the config loads and can be written, so nothing may still claim it cannot"
        );
    }

    /// A config whose write failed and was recorded, then was repaired from
    /// outside the process: its directory writable again and holding a config
    /// that loads. F2's state, reached portably — the config's parent starts
    /// out as a FILE, which fails the write the same way on every platform.
    fn a_config_that_could_not_be_written_and_was_repaired() -> (tempfile::TempDir, PathBuf, Config)
    {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "not a directory").unwrap();
        let config_path = blocked.join("config.yaml");
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        let _ = config.all_values();
        assert!(
            config.last_write_error.lock().unwrap().error.is_some(),
            "the premise: a write failure has been recorded"
        );

        std::fs::remove_file(&blocked).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(&config_path, "A_KEY_ON_DISK: 7\n").unwrap();
        (dir, config_path, config)
    }

    /// A config that still does not load keeps its record, however writable
    /// its directory has become.
    ///
    /// ⚠ The plausible wrong fix for F2 — "the directory accepts a new file
    /// now, so clear the record" — fails here, and it would reopen M9: the
    /// corrupt bytes are still on disk and every value in use is the backup's,
    /// held in this process alone, which is exactly what the record says. What
    /// retires it is the reload that retries the restore, by writing.
    #[test]
    fn a_config_that_still_does_not_load_keeps_its_record_however_writable_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "BIOROUTER_MODEL: [unclosed\n").unwrap();
        std::fs::write(
            dir.path().join("config.yaml.bak"),
            "A_KEY_THE_BACKUP_HAS: 7\n",
        )
        .unwrap();
        let mut config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        config.io_faults.failing_rename_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS);
        let _ = config.all_values();

        // The condition lifts, and nothing has retried the restore.
        config.io_faults.failing_rename_attempts = std::sync::atomic::AtomicUsize::new(0);

        let failure = config.outstanding_write_failure();
        assert!(
            matches!(failure, Some(ConfigWriteFailure::ValuesInMemoryOnly(_))),
            "the corrupt bytes are still on disk, so the values in use are in memory only, \
             whatever the directory would accept now; got {failure:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&config_path).unwrap(),
            "BIOROUTER_MODEL: [unclosed\n",
            "and checking must not have touched them"
        );

        // What does retire it: the reload `/config/recover` forces retries the
        // restore, and this time its write lands.
        config.invalidate_values_cache();
        assert_eq!(
            config.all_values().unwrap().get("A_KEY_THE_BACKUP_HAS"),
            Some(&serde_json::json!(7))
        );
        assert_eq!(config.outstanding_write_failure(), None);
    }

    /// A config that loads but still cannot be written is reported as a file
    /// that cannot be written — not as values held in memory — and the check
    /// agrees with the write it stands in for.
    ///
    /// ⚠ The other plausible wrong fix — "the config loads, so clear" — fails
    /// here: nothing about a config loading says a change to it would be saved.
    #[test]
    fn a_config_that_loads_but_still_cannot_be_written_is_reported_as_not_writable() {
        let (_dir, _config_path, mut config) =
            a_config_that_could_not_be_written_and_was_repaired();
        // The directory still refuses new files.
        config.io_faults.failing_stage_attempts =
            std::sync::atomic::AtomicUsize::new(TRANSIENT_IO_ATTEMPTS);

        assert_eq!(
            config.outstanding_write_failure(),
            Some(ConfigWriteFailure::NotWritable(
                "Config file I/O failed: Access is denied.".to_string()
            )),
            "the file loads, so the values in use are the file's, and the failure reported is \
             the one that holds NOW rather than the directory error recorded before the repair"
        );
        assert!(
            config.set_param("A_KEY_SET_NOW", 1).is_err(),
            "the check must agree with the write it stands in for"
        );

        config.io_faults.failing_stage_attempts = std::sync::atomic::AtomicUsize::new(0);
        assert_eq!(
            config.outstanding_write_failure(),
            None,
            "and once a write would land, nothing is reported"
        );
    }

    /// Checking whether the config can be written leaves it exactly as it was.
    ///
    /// The check stages and removes; it never renames. A rename would move
    /// `config.yaml`'s stamp — which the app's config watcher publishes as an
    /// outside change — and could revert a write another process landed
    /// between the read and the rename. So: the same bytes, the same stamp, no
    /// backup rotated, no staging file left behind, no write counted.
    #[test]
    fn checking_whether_the_config_can_be_written_leaves_it_exactly_as_it_was() {
        let (_dir, config_path, config) = a_config_that_could_not_be_written_and_was_repaired();
        let siblings = || -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(config_path.parent().unwrap())
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let bytes = std::fs::read(&config_path).unwrap();
        let stamp = FileStamp::of(&config_path);
        let listed = siblings();
        let writes = config.io_probe.config_writes();

        assert_eq!(
            config.outstanding_write_failure(),
            None,
            "the premise: the check ran, and passed"
        );

        assert_eq!(std::fs::read(&config_path).unwrap(), bytes);
        assert_eq!(
            FileStamp::of(&config_path),
            stamp,
            "the stamp must not move — the app would be told the config changed"
        );
        assert_eq!(siblings(), listed, "no backup rotated, no staging litter");
        assert_eq!(
            config.io_probe.config_writes(),
            writes,
            "and nothing went through save_values"
        );
    }

    /// With nothing recorded there is nothing to check, and nothing is read.
    ///
    /// Every surface that reports on persistence asks this, so it has to be
    /// free while the config is healthy: the check exists for the failure
    /// case and must not become a cost of the success one.
    #[test]
    fn a_config_with_nothing_recorded_is_not_checked_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "A_KEY_THAT_IS_SET: 1\n").unwrap();
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();
        assert_eq!(config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(), 1);
        let reads = config.io_probe.read_attempts();

        for _ in 0..8 {
            assert_eq!(config.outstanding_write_failure(), None);
            assert_eq!(config.last_write_error(), None);
        }

        assert_eq!(
            config.io_probe.read_attempts(),
            reads,
            "a healthy config must be answered from memory"
        );
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "and nothing staged"
        );
    }

    /// A failure recorded while the check was probing is not the one it
    /// clears.
    ///
    /// The check reads the record, probes with no lock held — probing is I/O,
    /// and holding `last_write_error` across it would stop that being a leaf
    /// lock — and clears afterwards. A failure recorded in between is one the
    /// probe never tested, and clearing it would make it silent, which is M9
    /// again. Injected, because the interleaving is microseconds wide and no
    /// test can arrange it.
    #[test]
    fn a_failure_recorded_while_the_check_probed_is_not_the_one_it_clears() {
        let (_dir, _config_path, config) = a_config_that_could_not_be_written_and_was_repaired();
        *config.io_faults.failure_recorded_mid_probe.lock().unwrap() =
            Some("No space left on device".to_string());

        assert_eq!(
            config.outstanding_write_failure(),
            Some(ConfigWriteFailure::NotWritable(
                "Failed to create config directory: No space left on device".to_string()
            )),
            "the failure that landed mid-probe stands, and is reported"
        );
        assert_eq!(
            config.outstanding_write_failure(),
            None,
            "and the next check, which does test it, retires it"
        );
    }

    /// The check agrees with the write it stands in for, in both directions,
    /// on the platform where a mode is how a directory becomes unwritable.
    ///
    /// ⚠ The second half is the one a tidy-looking check gets wrong. A `0o444`
    /// `config.yaml` in a writable directory is REPLACED by `save_values` —
    /// the rename needs the directory, not the file — so a check that looked
    /// at the file's own permission bits would report a failure the real write
    /// does not have, and F2 would be back for every read-only config.
    #[cfg(unix)]
    #[test]
    fn the_check_agrees_with_the_write_it_stands_in_for() {
        use std::os::unix::fs::PermissionsExt;

        /// A `TempDir` still at `0o555` cannot delete its own contents.
        struct RestoreModes(PathBuf, PathBuf);
        impl Drop for RestoreModes {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
                let _ = std::fs::set_permissions(&self.1, std::fs::Permissions::from_mode(0o644));
            }
        }
        let mode = |path: &Path, bits: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap()
        };

        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        std::fs::write(&config_path, "BIOROUTER_MODEL: [unclosed\n").unwrap();
        std::fs::write(
            dir.path().join("config.yaml.bak"),
            "A_KEY_THE_BACKUP_HAS: 7\n",
        )
        .unwrap();
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        let _restore = RestoreModes(dir.path().to_path_buf(), config_path.clone());
        mode(dir.path(), 0o555);
        // Root ignores the mode, and then every premise below is false.
        if std::fs::write(dir.path().join("writability-probe"), "x").is_ok() {
            eprintln!("skipped: this process can write a 0o555 directory (running as root?)");
            return;
        }
        let _ = config.all_values();

        // Repaired in place; the directory still refuses new files.
        std::fs::write(&config_path, "A_KEY_ON_DISK: 7\n").unwrap();
        let failure = config.outstanding_write_failure();
        assert!(
            matches!(&failure, Some(ConfigWriteFailure::NotWritable(e)) if e.contains("Permission denied")),
            "the file loads but the directory still refuses a write; got {failure:?}"
        );
        assert!(
            config.set_param("A_KEY_SET_NOW", 1).is_err(),
            "and the write it stands in for fails too"
        );

        // The directory writable again, the FILE read-only.
        mode(dir.path(), 0o755);
        mode(&config_path, 0o444);
        assert_eq!(
            config.outstanding_write_failure(),
            None,
            "a read-only file in a writable directory is no obstacle to the rename every write \
             ends in"
        );
        config
            .set_param("A_KEY_SET_NOW", 1)
            .expect("and the write it stands in for lands");
        assert_eq!(config.get_param::<i32>("A_KEY_SET_NOW").unwrap(), 1);
    }

    /// On Windows a read-only `config.yaml` is not called writable.
    ///
    /// The one platform where the step the check leaves out can fail when the
    /// rest passes: the rename every write ends in refuses a read-only
    /// destination. The premise is asserted rather than assumed, so a std that
    /// learns to replace read-only files turns this red instead of leaving the
    /// check reporting a failure that no longer exists.
    #[cfg(windows)]
    #[test]
    // Windows only, where `set_readonly(false)` clears the read-only attribute
    // and nothing else; the lint is about unix, where it means world-writable.
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_read_only_config_is_not_called_writable_on_windows() {
        fn set_readonly(path: &Path, readonly: bool) {
            let mut permissions = std::fs::metadata(path).unwrap().permissions();
            permissions.set_readonly(readonly);
            std::fs::set_permissions(path, permissions).unwrap();
        }
        /// A read-only file left behind would outlive the `TempDir` around it.
        struct Writable(PathBuf);
        impl Drop for Writable {
            fn drop(&mut self) {
                if let Ok(meta) = std::fs::metadata(&self.0) {
                    let mut permissions = meta.permissions();
                    permissions.set_readonly(false);
                    let _ = std::fs::set_permissions(&self.0, permissions);
                }
            }
        }

        let (_dir, config_path, config) = a_config_that_could_not_be_written_and_was_repaired();
        let _writable = Writable(config_path.clone());
        set_readonly(&config_path, true);

        let replacement = config_path.with_file_name("replacement.yaml");
        std::fs::write(&replacement, "A_KEY_ON_DISK: 8\n").unwrap();
        let replaced = std::fs::rename(&replacement, &config_path);
        let _ = std::fs::remove_file(&replacement);
        assert!(
            replaced.is_err(),
            "the premise of the read-only check in `probe_config_write`: a read-only config.yaml \
             cannot be replaced here. If std can now replace one, that check reports a failure \
             `save_values` no longer has, and it should go"
        );

        let failure = config.outstanding_write_failure();
        assert!(
            matches!(failure, Some(ConfigWriteFailure::NotWritable(_))),
            "got {failure:?}"
        );

        set_readonly(&config_path, false);
        assert_eq!(config.outstanding_write_failure(), None);
    }

    /// 1,000 `get_param` lookups against a warm config file on disk.
    ///
    /// Ignored because it measures rather than asserts. Run it with
    /// `cargo test -p biorouter --lib -- config::base::tests::measure --ignored --nocapture`.
    ///
    /// ⚠ It must use a config file that EXISTS. `new_test_config()` drops its
    /// `NamedTempFile`, so its path does not — a benchmark built on that
    /// measures the create branch and reports a number about a case that
    /// happens once per install.
    #[test]
    #[ignore = "a measurement, not an assertion"]
    fn measure_a_thousand_get_param_lookups() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.yaml");
        let mut body = String::from("BIOROUTER_MODEL: gpt-5.5\nextensions:\n");
        for i in 0..40 {
            body.push_str(&format!(
                "  ext_{i}:\n    enabled: true\n    type: stdio\n    cmd: biorouter\n    \
                 args: [mcp, developer]\n    envs: {{}}\n    timeout: 300\n"
            ));
        }
        body.push_str("A_KEY_THAT_IS_SET: 7\n");
        std::fs::write(&config_path, &body).unwrap();
        let config =
            Config::new_with_file_secrets(&config_path, dir.path().join("secrets.yaml")).unwrap();

        // Warm, so the number is about steady-state lookups.
        assert_eq!(config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(), 7);

        let started = std::time::Instant::now();
        for _ in 0..1000 {
            assert_eq!(config.get_param::<i32>("A_KEY_THAT_IS_SET").unwrap(), 7);
        }
        let elapsed = started.elapsed();
        println!(
            "1000 get_param lookups over a {} byte config: {elapsed:?} ({:?} each), \
             {} file reads",
            body.len(),
            elapsed / 1000,
            config.io_probe.read_attempts()
        );
    }

    #[test]
    fn test_backup_rotation() -> Result<(), ConfigError> {
        let config = new_test_config();

        // Create multiple versions to test rotation
        for i in 1..=7 {
            config.set_param("version", i)?;
        }

        let backup_paths = config.get_backup_paths();

        // Should have backups but not more than our limit
        let existing_backups: Vec<_> = backup_paths.iter().filter(|p| p.exists()).collect();
        assert!(
            existing_backups.len() <= 6,
            "Should not exceed backup limit"
        ); // .bak + .bak.1 through .bak.5

        Ok(())
    }

    #[test]
    fn test_env_var_parsing_strings() -> Result<(), ConfigError> {
        // Test unquoted strings
        let value = Config::parse_env_value("ANTHROPIC")?;
        assert_eq!(value, Value::String("ANTHROPIC".to_string()));

        // Test strings with spaces
        let value = Config::parse_env_value("hello world")?;
        assert_eq!(value, Value::String("hello world".to_string()));

        // Test JSON quoted strings
        let value = Config::parse_env_value("\"ANTHROPIC\"")?;
        assert_eq!(value, Value::String("ANTHROPIC".to_string()));

        // Test empty string
        let value = Config::parse_env_value("")?;
        assert_eq!(value, Value::String("".to_string()));

        Ok(())
    }

    #[test]
    fn test_env_var_parsing_numbers() -> Result<(), ConfigError> {
        // Test integers
        let value = Config::parse_env_value("42")?;
        assert_eq!(value, Value::Number(42.into()));

        let value = Config::parse_env_value("-123")?;
        assert_eq!(value, Value::Number((-123).into()));

        // Test floats
        let value = Config::parse_env_value("3.41")?;
        assert!(matches!(value, Value::Number(_)));
        if let Value::Number(n) = value {
            assert_eq!(n.as_f64().unwrap(), 3.41);
        }

        let value = Config::parse_env_value("0.01")?;
        assert!(matches!(value, Value::Number(_)));
        if let Value::Number(n) = value {
            assert_eq!(n.as_f64().unwrap(), 0.01);
        }

        // Test zero
        let value = Config::parse_env_value("0")?;
        assert_eq!(value, Value::Number(0.into()));

        let value = Config::parse_env_value("0.0")?;
        assert!(matches!(value, Value::Number(_)));
        if let Value::Number(n) = value {
            assert_eq!(n.as_f64().unwrap(), 0.0);
        }

        // Test numbers starting with decimal point
        let value = Config::parse_env_value(".5")?;
        assert!(matches!(value, Value::Number(_)));
        if let Value::Number(n) = value {
            assert_eq!(n.as_f64().unwrap(), 0.5);
        }

        let value = Config::parse_env_value(".00001")?;
        assert!(matches!(value, Value::Number(_)));
        if let Value::Number(n) = value {
            assert_eq!(n.as_f64().unwrap(), 0.00001);
        }

        Ok(())
    }

    #[test]
    fn test_env_var_parsing_booleans() -> Result<(), ConfigError> {
        // Test true variants
        let value = Config::parse_env_value("true")?;
        assert_eq!(value, Value::Bool(true));

        let value = Config::parse_env_value("True")?;
        assert_eq!(value, Value::Bool(true));

        let value = Config::parse_env_value("TRUE")?;
        assert_eq!(value, Value::Bool(true));

        // Test false variants
        let value = Config::parse_env_value("false")?;
        assert_eq!(value, Value::Bool(false));

        let value = Config::parse_env_value("False")?;
        assert_eq!(value, Value::Bool(false));

        let value = Config::parse_env_value("FALSE")?;
        assert_eq!(value, Value::Bool(false));

        Ok(())
    }

    #[test]
    fn test_env_var_parsing_json() -> Result<(), ConfigError> {
        // Test JSON objects
        let value = Config::parse_env_value("{\"host\": \"localhost\", \"port\": 8080}")?;
        assert!(matches!(value, Value::Object(_)));
        if let Value::Object(obj) = value {
            assert_eq!(
                obj.get("host"),
                Some(&Value::String("localhost".to_string()))
            );
            assert_eq!(obj.get("port"), Some(&Value::Number(8080.into())));
        }

        // Test JSON arrays
        let value = Config::parse_env_value("[1, 2, 3]")?;
        assert!(matches!(value, Value::Array(_)));
        if let Value::Array(arr) = value {
            assert_eq!(arr.len(), 3);
            assert_eq!(arr[0], Value::Number(1.into()));
            assert_eq!(arr[1], Value::Number(2.into()));
            assert_eq!(arr[2], Value::Number(3.into()));
        }

        // Test JSON null
        let value = Config::parse_env_value("null")?;
        assert_eq!(value, Value::Null);

        Ok(())
    }

    #[test]
    fn test_env_var_parsing_edge_cases() -> Result<(), ConfigError> {
        // Test whitespace handling
        let value = Config::parse_env_value(" 42 ")?;
        assert_eq!(value, Value::Number(42.into()));

        let value = Config::parse_env_value(" true ")?;
        assert_eq!(value, Value::Bool(true));

        // Test strings that look like numbers but aren't
        let value = Config::parse_env_value("123abc")?;
        assert_eq!(value, Value::String("123abc".to_string()));

        let value = Config::parse_env_value("abc123")?;
        assert_eq!(value, Value::String("abc123".to_string()));

        // Test strings that look like booleans but aren't
        let value = Config::parse_env_value("truthy")?;
        assert_eq!(value, Value::String("truthy".to_string()));

        let value = Config::parse_env_value("falsy")?;
        assert_eq!(value, Value::String("falsy".to_string()));

        Ok(())
    }

    #[test]
    fn test_env_var_parsing_numeric_edge_cases() -> Result<(), ConfigError> {
        // Test leading zeros (should be treated as integers, not octal)
        let value = Config::parse_env_value("007")?;
        assert_eq!(value, Value::Number(7.into()));

        // Test large numbers
        let value = Config::parse_env_value("9223372036854775807")?; // i64::MAX
        assert_eq!(value, Value::Number(9223372036854775807i64.into()));

        // Test scientific notation (JSON parsing should handle this correctly)
        let value = Config::parse_env_value("1e10")?;
        assert!(matches!(value, Value::Number(_)));
        if let Value::Number(n) = value {
            assert_eq!(n.as_f64().unwrap(), 1e10);
        }

        // Test infinity (should be treated as string)
        let value = Config::parse_env_value("inf")?;
        assert_eq!(value, Value::String("inf".to_string()));

        Ok(())
    }

    #[test]
    fn test_env_var_with_config_integration() -> Result<(), ConfigError> {
        let config = new_test_config();

        // `PROVIDER`, `PORT`, `ENABLED` and `CONFIG` were the names this test
        // used to park in the process environment. `get_param` upper-cases the
        // key it is handed, so any production `get_param("provider")` would have
        // resolved this test's value; each key is now test-private and restored
        // on drop.

        // Test string environment variable (the original issue case)
        let _provider = TestEnvVar::set("BIOROUTER_TEST_CONFIG_PROVIDER", "ANTHROPIC");
        let value: String = config.get_param("biorouter_test_config_provider")?;
        assert_eq!(value, "ANTHROPIC");

        // Test number environment variable
        let _port = TestEnvVar::set("BIOROUTER_TEST_CONFIG_PORT", "8080");
        let value: i32 = config.get_param("biorouter_test_config_port")?;
        assert_eq!(value, 8080);

        // Test boolean environment variable
        let _enabled = TestEnvVar::set("BIOROUTER_TEST_CONFIG_ENABLED", "true");
        let value: bool = config.get_param("biorouter_test_config_enabled")?;
        assert!(value);

        // Test JSON object environment variable
        let _json = TestEnvVar::set(
            "BIOROUTER_TEST_CONFIG_JSON",
            "{\"debug\": true, \"level\": 5}",
        );
        #[derive(Deserialize, Debug, PartialEq)]
        struct TestConfig {
            debug: bool,
            level: i32,
        }
        let value: TestConfig = config.get_param("biorouter_test_config_json")?;
        assert!(value.debug);
        assert_eq!(value.level, 5);

        Ok(())
    }

    #[test]
    fn test_env_var_precedence_over_config_file() -> Result<(), ConfigError> {
        let config = new_test_config();

        // Set value in config file
        config.set_param("biorouter_test_config_precedence", "file_value")?;

        // Verify file value is returned when no env var
        let value: String = config.get_param("biorouter_test_config_precedence")?;
        assert_eq!(value, "file_value");

        // Set environment variable. This rung of the precedence ladder can only
        // be proved with a real environment write, so the key is test-private
        // rather than converted to a task-local override — a task-local would
        // exercise a different rung.
        let _env = TestEnvVar::set("BIOROUTER_TEST_CONFIG_PRECEDENCE", "env_value");

        // Environment variable should take precedence
        let value: String = config.get_param("biorouter_test_config_precedence")?;
        assert_eq!(value, "env_value");

        Ok(())
    }

    #[test]
    fn get_secrets_primary_from_env_uses_env_for_secondary() {
        temp_env::with_vars(
            [
                ("TEST_PRIMARY", Some("primary_env")),
                ("TEST_SECONDARY", Some("secondary_env")),
            ],
            || {
                let config = new_test_config();
                let secrets = config
                    .get_secrets("TEST_PRIMARY", &["TEST_SECONDARY"])
                    .unwrap();

                assert_eq!(secrets["TEST_PRIMARY"], "primary_env");
                assert_eq!(secrets["TEST_SECONDARY"], "secondary_env");
            },
        );
    }

    #[test]
    fn get_secrets_primary_from_secret_uses_secret_for_secondary() {
        temp_env::with_vars(
            [("TEST_PRIMARY", None::<&str>), ("TEST_SECONDARY", None)],
            || {
                let config = new_test_config();
                config
                    .set_secret("TEST_PRIMARY", &"primary_secret")
                    .unwrap();
                config
                    .set_secret("TEST_SECONDARY", &"secondary_secret")
                    .unwrap();

                let secrets = config
                    .get_secrets("TEST_PRIMARY", &["TEST_SECONDARY"])
                    .unwrap();

                assert_eq!(secrets["TEST_PRIMARY"], "primary_secret");
                assert_eq!(secrets["TEST_SECONDARY"], "secondary_secret");
            },
        );
    }

    #[test]
    fn get_secrets_primary_missing_returns_error() {
        temp_env::with_vars([("TEST_PRIMARY", None::<&str>)], || {
            let config = new_test_config();

            let result = config.get_secrets("TEST_PRIMARY", &[]);

            assert!(matches!(result, Err(ConfigError::NotFound(_))));
        });
    }

    fn new_test_config() -> Config {
        let config_file = NamedTempFile::new().unwrap();
        let secrets_file = NamedTempFile::new().unwrap();
        Config::new_with_file_secrets(config_file.path(), secrets_file.path()).unwrap()
    }

    /// Sets one process environment variable for the lifetime of the guard and
    /// puts the previous value back on drop.
    ///
    /// Two rules make a write here safe, and both matter:
    ///
    /// 1. **The key is test-private.** `get_param`/`get_secret` upper-case the
    ///    key they are handed, so a test that parks `PROVIDER` or `PORT` owns
    ///    that name for every concurrent reader in the binary — and those
    ///    readers resolve it live, through `env::var`, without asking for any
    ///    lock. A `BIOROUTER_TEST_…` name cannot collide with a production
    ///    lookup, so no lock is needed to make the write safe. The namespace
    ///    is `BIOROUTER_TEST_CONFIG_`, not the shorter `BIOROUTER_TEST_`,
    ///    because the shorter one is already taken: `BIOROUTER_TEST_PROVIDER`
    ///    is read by `biorouter-cli`'s scenario runner
    ///    (`scenario_tests/scenario_runner.rs`). A different binary, so not a
    ///    race today — but picking a name someone already reads is the exact
    ///    mistake this guard exists to stop.
    /// 2. **The write is undone.** An unrestored write outlives its test and
    ///    poisons the rest of the process; `test_basic_config` leaked `TEST_KEY`
    ///    for exactly that reason.
    ///
    /// This is deliberately not `env_lock`: `env-lock` is one global mutex over
    /// the whole environment, so taking it here would serialise this test
    /// against every other environment writer while doing nothing about the
    /// unlocked readers that are the actual hazard.
    struct TestEnvVar {
        key: &'static str,
        previous: Option<String>,
    }

    impl TestEnvVar {
        fn set(key: &'static str, value: &str) -> Self {
            assert!(
                key.starts_with("BIOROUTER_TEST_CONFIG_"),
                "test env keys must be namespaced so no production reader resolves them, got {key}"
            );
            let previous = std::env::var(key).ok();
            std::env::set_var(key, value);
            Self { key, previous }
        }
    }

    impl Drop for TestEnvVar {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

    #[tokio::test]
    #[serial]
    async fn task_local_override_is_used_and_scoped() {
        let config = new_test_config();
        let key = "biorouter_test_config_task_local_only";
        let env_key = "BIOROUTER_TEST_CONFIG_TASK_LOCAL_ONLY";
        // No defensive `remove_var` here: the key is private to this test, so
        // nothing in the binary can have set it, and clearing it would itself be
        // an unguarded write to the process environment.

        // Outside any override scope the secret is simply absent.
        assert!(config.get_secret::<String>(key).is_err());

        // Inside the scope, the override is returned without touching env.
        let mut overrides = HashMap::new();
        overrides.insert(env_key.to_string(), "candidate-123".to_string());
        let observed = with_config_overrides(overrides, async {
            // The process environment must NOT have been mutated.
            assert!(std::env::var(env_key).is_err());
            config.get_secret::<String>(key).unwrap()
        })
        .await;
        assert_eq!(observed, "candidate-123");

        // After the scope the override is gone and env is still untouched.
        assert!(config.get_secret::<String>(key).is_err());
        assert!(std::env::var(env_key).is_err());
    }

    /// The text readers of the settings that were environment only: the variable first,
    /// verbatim, then a task-local override, then `config.yaml`, with a bool, a number or a
    /// list read back as the text the environment would have held.
    #[tokio::test]
    #[serial]
    async fn a_setting_read_as_text_prefers_the_environment_then_the_file() {
        let config = new_test_config();
        let key = "BIOROUTER_TEST_CONFIG_SETTING_TEXT";
        assert_eq!(config.get_param_text(key), None);

        config.set_param(key, serde_json::json!(8)).unwrap();
        assert_eq!(config.get_param_text(key).as_deref(), Some("8"));
        config.set_param(key, serde_json::json!(false)).unwrap();
        assert_eq!(config.get_param_text(key).as_deref(), Some("false"));
        config.set_param(key, serde_json::json!("strict")).unwrap();
        assert_eq!(config.get_param_text(key).as_deref(), Some("strict"));
        config
            .set_param(key, serde_json::json!(["target/**", "*.log"]))
            .unwrap();
        assert_eq!(
            config.get_param_text(key).as_deref(),
            Some("target/**,*.log")
        );

        let overrides = HashMap::from([(key.to_string(), "from-override".to_string())]);
        let inside =
            with_config_overrides(overrides.clone(), async { config.get_param_text(key) }).await;
        assert_eq!(inside.as_deref(), Some("from-override"));

        // The environment wins over both, exactly as the old readers had it.
        let _env = TestEnvVar::set(key, " off ");
        assert_eq!(config.get_param_text(key).as_deref(), Some(" off "));
        let inside = with_config_overrides(overrides, async { config.get_param_text(key) }).await;
        assert_eq!(inside.as_deref(), Some(" off "));
    }

    /// The process-wide configuration hands the sandbox crate its reader, so the developer
    /// server in this process reads its sandbox settings from `config.yaml` too.
    #[test]
    fn the_global_configuration_installs_the_sandbox_reader() {
        let _ = Config::global();
        assert!(biorouter_sandbox::host_settings::installed());
        if std::env::var(biorouter_sandbox::shell_sandbox::MODE_KEY).is_err() {
            assert_eq!(
                biorouter_sandbox::host_settings::setting_text(
                    biorouter_sandbox::shell_sandbox::MODE_KEY
                ),
                Config::global().get_param_text(biorouter_sandbox::shell_sandbox::MODE_KEY)
            );
        }
    }

    #[tokio::test]
    #[serial]
    async fn task_local_override_wins_over_env() {
        let config = new_test_config();
        let key = "biorouter_test_config_task_local_env";
        let env_key = "BIOROUTER_TEST_CONFIG_TASK_LOCAL_ENV";
        // A real environment write is the point of this test — it proves the
        // override beats env, not just that the override resolves — so the key
        // is namespaced and restored on drop rather than converted away.
        let _env = TestEnvVar::set(env_key, "real-env-value");

        let mut overrides = HashMap::new();
        overrides.insert(env_key.to_string(), "candidate-override".to_string());
        let inside = with_config_overrides(overrides, async {
            config.get_secret::<String>(key).unwrap()
        })
        .await;
        assert_eq!(inside, "candidate-override");

        // Outside the scope the real env value resolves again.
        assert_eq!(config.get_secret::<String>(key).unwrap(), "real-env-value");
    }

    #[tokio::test]
    async fn task_local_secret_bundle_never_falls_through_to_keyring() {
        struct PanicsOnRead;

        impl KeyringBlobStore for PanicsOnRead {
            fn get(&self, _username: &str) -> Result<String, keyring::Error> {
                panic!("task-local credential detection must not read the keyring")
            }

            fn set(&self, _username: &str, _value: &str) -> Result<(), keyring::Error> {
                unreachable!()
            }

            fn delete(&self, _username: &str) -> Result<(), keyring::Error> {
                unreachable!()
            }
        }

        let config_file = NamedTempFile::new().unwrap();
        let config = Config {
            config_path: config_file.path().to_path_buf(),
            secrets: SecretStorage::Keyring {
                service: "biorouter-test".to_string(),
            },
            guard: Mutex::new(()),
            secrets_cache: Mutex::new(None),
            secrets_read: Mutex::new(()),
            values_cache: Mutex::new(ValuesCache::default()),
            values_read: Mutex::new(()),
            last_write_error: Mutex::new(WriteFailureRecord::default()),
            write_observer: std::sync::OnceLock::new(),
            test_keyring_store: Some(std::sync::Arc::new(PanicsOnRead)),
            io_faults: IoFaults::default(),
            io_probe: IoProbe::default(),
        };
        let overrides = HashMap::from([
            (
                "TASK_OVERRIDE_BUNDLE_PRIMARY".to_string(),
                "candidate-primary".to_string(),
            ),
            (
                "TASK_OVERRIDE_BUNDLE_SECONDARY".to_string(),
                "candidate-secondary".to_string(),
            ),
        ]);

        let secrets = with_config_overrides(overrides, async {
            config
                .get_secrets(
                    "TASK_OVERRIDE_BUNDLE_PRIMARY",
                    &[
                        "TASK_OVERRIDE_BUNDLE_SECONDARY",
                        "TASK_OVERRIDE_BUNDLE_MISSING",
                    ],
                )
                .unwrap()
        })
        .await;

        assert_eq!(secrets["TASK_OVERRIDE_BUNDLE_PRIMARY"], "candidate-primary");
        assert_eq!(
            secrets["TASK_OVERRIDE_BUNDLE_SECONDARY"],
            "candidate-secondary"
        );
        assert!(!secrets.contains_key("TASK_OVERRIDE_BUNDLE_MISSING"));
    }

    #[test]
    fn test_split_blob_into_chunks() {
        assert_eq!(Config::split_blob_into_chunks("", 10), vec![String::new()]);

        let blob = "a".repeat(25);
        let chunks = Config::split_blob_into_chunks(&blob, 10);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks.concat(), blob);
        assert!(chunks.iter().all(|c| c.encode_utf16().count() <= 10));

        // Multibyte characters: each emoji is 2 UTF-16 units and must never
        // be split across chunks.
        let blob = "🌍".repeat(7);
        let chunks = Config::split_blob_into_chunks(&blob, 4);
        assert_eq!(chunks.concat(), blob);
        assert!(chunks.iter().all(|c| c.encode_utf16().count() <= 4));
    }

    /// In-memory KeyringBlobStore for exercising the chunking logic.
    struct MapStore(Mutex<HashMap<String, String>>);

    impl MapStore {
        fn new() -> Self {
            MapStore(Mutex::new(HashMap::new()))
        }
    }

    impl KeyringBlobStore for MapStore {
        fn get(&self, username: &str) -> Result<String, keyring::Error> {
            self.0
                .lock()
                .unwrap()
                .get(username)
                .cloned()
                .ok_or(keyring::Error::NoEntry)
        }
        fn set(&self, username: &str, value: &str) -> Result<(), keyring::Error> {
            self.0
                .lock()
                .unwrap()
                .insert(username.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, username: &str) -> Result<(), keyring::Error> {
            self.0
                .lock()
                .unwrap()
                .remove(username)
                .map(|_| ())
                .ok_or(keyring::Error::NoEntry)
        }
    }

    #[test]
    fn test_chunked_blob_roundtrip() {
        let store = MapStore::new();

        // Small blobs use a single entry, no header.
        Config::write_blob_to(&store, "{\"k\":\"v\"}", 1000).unwrap();
        assert_eq!(store.0.lock().unwrap().len(), 1);
        assert_eq!(Config::read_blob_from(&store).unwrap(), "{\"k\":\"v\"}");

        // A large blob is split across continuation entries (the Windows
        // Credential Manager case) and reassembles exactly.
        let big: String = (0..200)
            .map(|i| format!("\"key{i}\":\"value with ünïcode 🌍 {i}\","))
            .collect();
        let big = format!("{{{}}}", big.trim_end_matches(','));
        Config::write_blob_to(&store, &big, 1000).unwrap();
        assert!(store
            .get(KEYRING_USERNAME)
            .unwrap()
            .starts_with(KEYRING_CHUNK_MARKER));
        assert!(store
            .0
            .lock()
            .unwrap()
            .values()
            .all(|v| v.encode_utf16().count() <= 1000));
        assert_eq!(Config::read_blob_from(&store).unwrap(), big);

        // Shrinking back to a small blob removes stale continuation entries.
        Config::write_blob_to(&store, "{\"k\":\"v2\"}", 1000).unwrap();
        assert_eq!(Config::read_blob_from(&store).unwrap(), "{\"k\":\"v2\"}");
        assert_eq!(store.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_cold_cache_reads_the_credential_store_exactly_once_under_concurrency() {
        // `/config/providers` fans out over every provider at once, and each row
        // asks whether its keys are set. Before the single-flight gate the cache
        // could not collapse that: all of them missed together and all of them
        // read the store. On macOS each read is a potential Keychain prompt, and
        // a read that loses the race returns an error -- which is how one blob
        // produced a grid with `versa_azure` Configured and `versa_bedrock` not.
        struct CountingStore {
            blob: String,
            reads: std::sync::atomic::AtomicUsize,
        }
        impl KeyringBlobStore for CountingStore {
            fn get(&self, _username: &str) -> Result<String, keyring::Error> {
                self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // Slow enough that concurrent callers genuinely overlap; a fast
                // fake would let them serialise by luck and pass either way.
                std::thread::sleep(std::time::Duration::from_millis(40));
                Ok(self.blob.clone())
            }
            fn set(&self, _username: &str, _value: &str) -> Result<(), keyring::Error> {
                Ok(())
            }
            fn delete(&self, _username: &str) -> Result<(), keyring::Error> {
                Ok(())
            }
        }

        let store = std::sync::Arc::new(CountingStore {
            blob: "{\"VERSA_AZURE_API_KEY\":\"a\",\"VERSA_BEDROCK_ACCESS_KEY_ID\":\"b\"}"
                .to_string(),
            reads: std::sync::atomic::AtomicUsize::new(0),
        });
        let config_file = NamedTempFile::new().unwrap();
        let config = std::sync::Arc::new(Config {
            config_path: config_file.path().to_path_buf(),
            secrets: SecretStorage::Keyring {
                service: "biorouter-test".to_string(),
            },
            guard: Mutex::new(()),
            secrets_cache: Mutex::new(None),
            secrets_read: Mutex::new(()),
            values_cache: Mutex::new(ValuesCache::default()),
            values_read: Mutex::new(()),
            last_write_error: Mutex::new(WriteFailureRecord::default()),
            write_observer: std::sync::OnceLock::new(),
            test_keyring_store: Some(store.clone()),
            io_faults: IoFaults::default(),
            io_probe: IoProbe::default(),
        });

        let handles: Vec<_> = (0..24)
            .map(|_| {
                let config = config.clone();
                std::thread::spawn(move || config.all_secrets().map(|m| m.len()))
            })
            .collect();
        for handle in handles {
            // Every caller gets the whole blob, not just the winner.
            assert_eq!(handle.join().unwrap().unwrap(), 2);
        }
        assert_eq!(
            store.reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "24 concurrent cold readers must produce exactly one credential-store read"
        );
    }

    /// A secret saved where the credential store is unusable lands in
    /// `secrets.yaml` and the save SUCCEEDS. It used to return
    /// `FallbackToFileStorage` after writing the file, so on a headless Linux
    /// host every secret save over HTTP answered 500 (and every retry, because
    /// the configured storage stays `Keyring`), though the key was on disk.
    #[test]
    fn a_secret_saved_without_a_usable_keyring_falls_back_and_succeeds() -> Result<(), ConfigError>
    {
        struct NoSecretService;
        impl KeyringBlobStore for NoSecretService {
            fn get(&self, _: &str) -> Result<String, keyring::Error> {
                Err(keyring::Error::PlatformFailure(
                    "no Secret Service on this host".into(),
                ))
            }
            fn set(&self, _: &str, _: &str) -> Result<(), keyring::Error> {
                Err(keyring::Error::PlatformFailure(
                    "no Secret Service on this host".into(),
                ))
            }
            fn delete(&self, _: &str) -> Result<(), keyring::Error> {
                Err(keyring::Error::PlatformFailure(
                    "no Secret Service on this host".into(),
                ))
            }
        }
        let config_file = NamedTempFile::new().unwrap();
        let config = Config {
            config_path: config_file.path().to_path_buf(),
            secrets: SecretStorage::Keyring {
                service: "biorouter-test".to_string(),
            },
            guard: Mutex::new(()),
            secrets_cache: Mutex::new(None),
            secrets_read: Mutex::new(()),
            values_cache: Mutex::new(ValuesCache::default()),
            values_read: Mutex::new(()),
            last_write_error: Mutex::new(WriteFailureRecord::default()),
            write_observer: std::sync::OnceLock::new(),
            test_keyring_store: Some(std::sync::Arc::new(NoSecretService)),
            io_faults: IoFaults::default(),
            io_probe: IoProbe::default(),
        };

        let key = "SD17_HEADLESS_FALLBACK_TEST_KEY";
        config.set_secret(key, &"first")?;
        let stored: String = config.get_secret(key)?;
        assert_eq!(stored, "first");
        // And again: the configured storage is still `Keyring`, so the second
        // save meets the same unusable store and must succeed the same way.
        config.set_secret(key, &"second")?;
        config.invalidate_secrets_cache();
        let stored: String = config.get_secret(key)?;
        assert_eq!(stored, "second");
        let on_disk = std::fs::read_to_string(Config::secrets_file_path()).unwrap();
        assert!(
            on_disk.contains(key),
            "the fallback file does not hold the key"
        );
        config.delete_secret(key).ok();
        Ok(())
    }

    #[test]
    fn test_secrets_cache_serves_reads_and_tracks_writes() -> Result<(), ConfigError> {
        // The cache is what collapses N keychain reads (each a potential
        // macOS authorization prompt) into a single read per process.
        let config_file = NamedTempFile::new().unwrap();
        let store = std::sync::Arc::new(MapStore::new());
        let config = Config {
            config_path: config_file.path().to_path_buf(),
            secrets: SecretStorage::Keyring {
                service: "biorouter-test".to_string(),
            },
            guard: Mutex::new(()),
            secrets_cache: Mutex::new(None),
            secrets_read: Mutex::new(()),
            values_cache: Mutex::new(ValuesCache::default()),
            values_read: Mutex::new(()),
            last_write_error: Mutex::new(WriteFailureRecord::default()),
            write_observer: std::sync::OnceLock::new(),
            test_keyring_store: Some(store.clone()),
            io_faults: IoFaults::default(),
            io_probe: IoProbe::default(),
        };

        config.set_secret("cache_test_key", &"v1")?;
        let value: String = config.get_secret("cache_test_key")?;
        assert_eq!(value, "v1");

        // Mutate the underlying store directly; the cached value must be
        // served without another store read.
        store
            .set(KEYRING_USERNAME, "{\"cache_test_key\":\"external\"}")
            .unwrap();
        let value: String = config.get_secret("cache_test_key")?;
        assert_eq!(value, "v1");

        // Invalidation forces a re-read from the store.
        config.invalidate_secrets_cache();
        let value: String = config.get_secret("cache_test_key")?;
        assert_eq!(value, "external");

        // Writes go through to the store, not just the cache.
        config.set_secret("cache_test_key", &"v2")?;
        assert!(store.get(KEYRING_USERNAME).unwrap().contains("v2"));
        let value: String = config.get_secret("cache_test_key")?;
        assert_eq!(value, "v2");

        // Deletes persist and update the cache.
        config.delete_secret("cache_test_key")?;
        let missing: Result<String, _> = config.get_secret("cache_test_key");
        assert!(matches!(missing, Err(ConfigError::NotFound(_))));
        Ok(())
    }

    /// PROV-F3: with the keyring disabled, `POST /config/upsert` wrote `secrets.yaml` with a bare
    /// `std::fs::write`, and under umask `022` that is `-rw-r--r--` in `0755` folders: every
    /// provider key readable by any account that can traverse the home. The store must be
    /// created `0600` in a `0700` folder whatever the umask says, a looser store left by an
    /// older build must be tightened by its next write, and nothing staged may be left behind.
    #[cfg(unix)]
    #[test]
    #[serial]
    fn the_plaintext_secrets_store_is_private_to_this_account() -> Result<(), ConfigError> {
        use std::os::unix::fs::PermissionsExt;

        /// The umask the finding was measured under, restored however the test ends.
        struct Umask(libc::mode_t);
        impl Drop for Umask {
            fn drop(&mut self) {
                // SAFETY: `umask` only swaps the process's file-creation mask.
                unsafe { libc::umask(self.0) };
            }
        }
        // SAFETY: as above.
        let _umask = Umask(unsafe { libc::umask(0o022) });

        let mode = |path: &Path| -> u32 {
            std::fs::metadata(path)
                .expect("the path exists")
                .permissions()
                .mode()
                & 0o777
        };
        let dir = tempfile::tempdir()?;
        let config_path = dir.path().join("config.yaml");
        // A folder that does not exist yet, as on a first run.
        let secrets_path = dir.path().join("profile").join("secrets.yaml");
        let config = Config::new_with_file_secrets(&config_path, &secrets_path)?;

        config.set_secret("PROV_F3_API_KEY", &Value::String("not-a-real-key".into()))?;
        assert_eq!(mode(&secrets_path), 0o600, "a new store is owner-only");
        assert_eq!(
            mode(secrets_path.parent().expect("a parent")),
            0o700,
            "a folder the store needed is owner-only"
        );

        // A store an older build left readable by everyone.
        std::fs::set_permissions(&secrets_path, std::fs::Permissions::from_mode(0o644))?;
        config.set_secret("PROV_F3_OTHER_KEY", &Value::String("also-not-real".into()))?;
        assert_eq!(mode(&secrets_path), 0o600, "the next write tightens it");
        let kept: String = config.get_secret("PROV_F3_API_KEY")?;
        assert_eq!(
            kept, "not-a-real-key",
            "the earlier secret survives the rewrite"
        );

        // The staged copy was renamed into place, not left beside it.
        let entries: Vec<String> = std::fs::read_dir(secrets_path.parent().expect("a parent"))?
            .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<std::io::Result<_>>()?;
        assert_eq!(entries, vec!["secrets.yaml".to_string()]);

        // A store kept elsewhere behind a link stays a link, and the file it names is private.
        let elsewhere = dir.path().join("dotfiles");
        std::fs::create_dir(&elsewhere)?;
        let real = elsewhere.join("biorouter-secrets.yaml");
        std::fs::write(&real, "PROV_F3_LINKED_KEY: before\n")?;
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o644))?;
        let linked_path = dir.path().join("linked").join("secrets.yaml");
        std::fs::create_dir(linked_path.parent().expect("a parent"))?;
        std::os::unix::fs::symlink(&real, &linked_path)?;
        let linked = Config::new_with_file_secrets(&config_path, &linked_path)?;
        linked.set_secret("PROV_F3_LINKED_KEY", &Value::String("after".into()))?;
        assert!(std::fs::symlink_metadata(&linked_path)?
            .file_type()
            .is_symlink());
        assert_eq!(mode(&real), 0o600);
        assert!(std::fs::read_to_string(&real)?.contains("after"));
        Ok(())
    }

    /// The parser quotes what it found, and a configuration can hold a key.
    #[test]
    fn a_configuration_that_does_not_parse_stays_out_of_the_log() {
        use crate::test_tracing::{config_of, unmarked, MARKED};

        let (config, dir) = config_of(MARKED);
        std::fs::write(dir.path().join("config.yaml.bak"), MARKED).unwrap();
        unmarked(
            &[
                "attempting recovery: a value is not of the kind it should be",
                "is also corrupted: a value is not of the kind it should be",
                "Original error: a value is not of the kind it should be",
            ],
            || config.load_values_with_recovery().unwrap(),
        );
    }
}
