use super::base::ConfigKey;
use crate::config::{paths::Paths, Config, ConfigError};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;
use uuid::Uuid;

pub use crate::config::is_reserved_profile_key;

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("A provider profile selector must have the form provider@alias")]
    InvalidSelector,
    #[error("A configuration field is not available for this provider profile")]
    InvalidConfigKey,
    #[error("The provider profile does not exist")]
    NotFound,
    #[error("The provider profile changed or has been replaced")]
    Changed,
    #[error("Change the default or worker provider before deleting this profile")]
    InUse,
    #[error("Could not access saved provider profiles")]
    Storage,
}

impl From<io::Error> for ProfileError {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

impl From<ConfigError> for ProfileError {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::StaleProviderState => Self::Changed,
            ConfigError::ProviderProfileInUse => Self::InUse,
            _ => Self::Storage,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderProfile {
    pub provider: String,
    pub alias: String,
    pub id: Uuid,
    pub settings: BTreeMap<String, String>,
    pub configured_secrets: BTreeSet<String>,
}

impl ProviderProfile {
    pub fn selector(&self) -> String {
        format!("{}@{}", self.provider, self.alias)
    }

    pub fn native_home(&self) -> Option<PathBuf> {
        native_provider(&self.provider)
            .then(|| profile_root().join("native").join(self.id.to_string()))
            .and_then(|path| std::path::absolute(path).ok())
    }
}

fn native_provider(provider: &str) -> bool {
    matches!(provider, "claude_code" | "codex")
}

fn valid_component(value: &str, max_len: usize) -> bool {
    fn alphanumeric(byte: u8) -> bool {
        byte.is_ascii_lowercase() || byte.is_ascii_digit()
    }
    let bytes = value.as_bytes();
    bytes.len() <= max_len
        && bytes.first().is_some_and(|&byte| alphanumeric(byte))
        && bytes.last().is_some_and(|&byte| alphanumeric(byte))
        && bytes
            .iter()
            .all(|&byte| alphanumeric(byte) || matches!(byte, b'-' | b'_'))
}

pub fn parse_profile_selector(selector: &str) -> Result<Option<(&str, &str)>, ProfileError> {
    let Some((provider, alias)) = selector.split_once('@') else {
        return Ok(None);
    };
    if !valid_component(provider, 128) || !valid_component(alias, 64) {
        return Err(ProfileError::InvalidSelector);
    }
    Ok(Some((provider, alias)))
}

pub(crate) fn canonical_provider_name(selector: &str) -> &str {
    parse_profile_selector(selector)
        .ok()
        .flatten()
        .map_or(selector, |(provider, _)| provider)
}

fn profile_root() -> PathBuf {
    Paths::config_dir().join("provider_profiles")
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

struct ProfileStore<'a> {
    root: PathBuf,
    config: &'a Config,
}

impl<'a> ProfileStore<'a> {
    fn new(config: &'a Config) -> Self {
        Self {
            root: profile_root(),
            config,
        }
    }

    fn lock(&self) -> Result<File, ProfileError> {
        ensure_private_dir(&self.root)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".lock"))?;
        FileExt::lock_exclusive(&lock)?;
        Ok(lock)
    }

    fn read_lock(&self) -> Result<Option<File>, ProfileError> {
        let lock = match File::open(self.root.join(".lock")) {
            Ok(lock) => lock,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        FileExt::lock_shared(&lock)?;
        Ok(Some(lock))
    }

    fn path(&self, selector: &str) -> Result<PathBuf, ProfileError> {
        parse_profile_selector(selector)?.ok_or(ProfileError::InvalidSelector)?;
        Ok(self.root.join(format!("{selector}.json")))
    }

    fn read(path: &Path, selector: &str) -> Result<(ProviderProfile, Vec<u8>), ProfileError> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ProfileError::NotFound);
            }
            Err(error) => return Err(error.into()),
        };
        let profile: ProviderProfile =
            serde_json::from_slice(&bytes).map_err(|_| ProfileError::Storage)?;
        if profile.selector() != selector {
            return Err(ProfileError::Storage);
        }
        Ok((profile, bytes))
    }

    fn list(&self) -> Result<Vec<ProviderProfile>, ProfileError> {
        let items = match fs::read_dir(&self.root) {
            Ok(items) => items,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut profiles = Vec::new();
        for item in items {
            let path = item?.path();
            let Some(selector) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".json"))
                .filter(|selector| matches!(parse_profile_selector(selector), Ok(Some(_))))
            else {
                continue;
            };
            match Self::read(&path, selector) {
                Ok((profile, _)) => profiles.push(profile),
                Err(ProfileError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        profiles.sort_by(|a, b| (&a.provider, &a.alias).cmp(&(&b.provider, &b.alias)));
        Ok(profiles)
    }

    fn get(&self, selector: &str) -> Result<ProviderProfile, ProfileError> {
        Self::read(&self.path(selector)?, selector).map(|(profile, _)| profile)
    }

    fn save(
        &self,
        provider: &str,
        alias: &str,
        config_keys: &[ConfigKey],
        values: BTreeMap<String, String>,
    ) -> Result<ProviderProfile, ProfileError> {
        let selector = format!("{provider}@{alias}");
        let path = self.path(&selector)?;
        let (mut settings, credentials) = split_values(provider, config_keys, values)?;
        // Decision P-3: a value equal to a default the provider falls back to is not
        // saved, so the account reads "not set", follows the shipped default, and its
        // restore digest does not change when that default does.
        let fields = super::setup_fields::first_setup_fields_for(provider, config_keys);
        for (key, value) in settings.iter_mut() {
            if super::setup_fields::is_implicit_default(&fields, key, value) {
                value.clear();
            }
        }
        let _lock = self.lock()?;
        let (mut profile, previous) = match Self::read(&path, &selector) {
            Ok((profile, old)) => (profile, Some(old)),
            Err(ProfileError::NotFound) => (
                ProviderProfile {
                    provider: provider.to_string(),
                    alias: alias.to_string(),
                    id: Uuid::new_v4(),
                    settings: BTreeMap::new(),
                    configured_secrets: BTreeSet::new(),
                },
                None,
            ),
            Err(error) => return Err(error),
        };
        for (key, value) in settings {
            if value.trim().is_empty() {
                profile.settings.remove(&key);
            } else {
                profile.settings.insert(key, value);
            }
        }
        profile
            .configured_secrets
            .extend(credentials.keys().cloned());
        let definition = serde_json::to_vec(&profile).map_err(|_| ProfileError::Storage)?;
        self.config.commit_profile(
            &path,
            previous.as_deref(),
            Some(&definition),
            profile.id,
            credentials,
            !profile.configured_secrets.is_empty(),
        )?;
        Ok(profile)
    }

    fn delete(&self, selector: &str) -> Result<(), ProfileError> {
        let path = self.path(selector)?;
        let _lock = self.lock()?;
        let (profile, previous) = Self::read(&path, selector)?;
        self.config.commit_profile(
            &path,
            Some(&previous),
            None,
            profile.id,
            BTreeMap::new(),
            !profile.configured_secrets.is_empty(),
        )?;
        Ok(())
    }

    fn current(&self, profile: &ProviderProfile) -> Result<ProviderProfile, ProfileError> {
        let saved = self.get(&profile.selector())?;
        if saved.id != profile.id || saved.settings != profile.settings {
            return Err(ProfileError::Changed);
        }
        Ok(saved)
    }

    fn native_home(&self, profile: &ProviderProfile) -> Result<Option<PathBuf>, ProfileError> {
        if !native_provider(&profile.provider) {
            return Ok(None);
        }
        let parent = self.root.join("native");
        ensure_private_dir(&parent)?;
        let home = parent.join(profile.id.to_string());
        ensure_private_dir(&home)?;
        Ok(Some(std::path::absolute(home)?))
    }

    fn scope(
        &self,
        profile: &ProviderProfile,
        config_keys: &[ConfigKey],
    ) -> Result<ProfileScope, ProfileError> {
        let _lock = self.lock()?;
        let saved = self.current(profile)?;
        let home = self.native_home(&saved)?;
        let mut credentials = if saved.configured_secrets.is_empty() {
            BTreeMap::new()
        } else {
            self.config.read_profile_credentials(saved.id)?
        };
        if credentials.keys().ne(saved.configured_secrets.iter()) {
            return Err(ProfileError::Storage);
        }
        let mut settings = saved.settings;
        let values = config_keys
            .iter()
            .filter(|key| profile_key_allowed(&saved.provider, key))
            .map(|key| {
                let value = if key.secret {
                    credentials.remove(&key.name)
                } else {
                    settings.remove(&key.name)
                };
                (key.name.to_ascii_uppercase(), value)
            })
            .collect();
        Ok(ProfileScope { values, home })
    }
}

impl ProfileStore<'_> {
    /// A sealed scope for checking values that are not saved yet, so a candidate build
    /// for an account never reads the first account's settings or the global store.
    ///
    /// - For a new account (`saved` is `None`) it holds the typed values, then the
    ///   declared defaults, and marks every other declared key "not set".
    /// - For an existing account it holds that account's saved settings with the typed
    ///   values over them; a secret left empty reads that account's own grouped secret
    ///   when `read_saved_secrets` (a caller that proved a person), else "not set".
    ///
    /// Nothing in it is read from the global configuration, and nothing is written.
    fn candidate_scope(
        &self,
        provider: &str,
        saved: Option<&str>,
        typed: ProfileValues,
        config_keys: &[ConfigKey],
        read_saved_secrets: bool,
    ) -> Result<ProfileScope, ProfileError> {
        let (typed_settings, typed_secrets) = split_values(provider, config_keys, typed)?;
        let (mut settings, mut secrets) = match saved {
            None => (BTreeMap::new(), BTreeMap::new()),
            Some(selector) => {
                let _lock = self.read_lock()?;
                let profile = self.get(selector)?;
                if profile.provider != provider {
                    return Err(ProfileError::InvalidSelector);
                }
                let secrets = if read_saved_secrets && !profile.configured_secrets.is_empty() {
                    self.config.read_profile_credentials(profile.id)?
                } else {
                    BTreeMap::new()
                };
                (profile.settings, secrets)
            }
        };
        for (key, value) in typed_settings {
            if value.trim().is_empty() {
                settings.remove(&key);
            } else {
                settings.insert(key, value);
            }
        }
        secrets.extend(typed_secrets);
        let values = config_keys
            .iter()
            .filter(|key| profile_key_allowed(provider, key))
            .map(|key| {
                let value = if key.secret {
                    secrets.remove(&key.name)
                } else {
                    settings.remove(&key.name).or_else(|| {
                        saved
                            .is_none()
                            .then(|| key.default.clone())
                            .flatten()
                            .filter(|value| !value.is_empty())
                    })
                };
                (key.name.to_ascii_uppercase(), value)
            })
            .collect();
        Ok(ProfileScope { values, home: None })
    }
}

fn profile_key_allowed(provider: &str, key: &ConfigKey) -> bool {
    !native_provider(provider) && !key.oauth_flow && !is_reserved_profile_key(&key.name)
}

pub fn profile_config_keys(provider: &str, keys: &[ConfigKey]) -> Vec<ConfigKey> {
    keys.iter()
        .filter(|key| profile_key_allowed(provider, key))
        .cloned()
        .collect()
}

type ProfileValues = BTreeMap<String, String>;

fn split_values(
    provider: &str,
    keys: &[ConfigKey],
    values: ProfileValues,
) -> Result<(ProfileValues, ProfileValues), ProfileError> {
    let mut settings = BTreeMap::new();
    let mut credentials = BTreeMap::new();
    for (name, value) in values {
        let key = keys
            .iter()
            .find(|key| key.name == name && profile_key_allowed(provider, key))
            .ok_or(ProfileError::InvalidConfigKey)?;
        if key.secret {
            if value.trim().is_empty() {
                return Err(ProfileError::InvalidConfigKey);
            }
            credentials.insert(name, value);
        } else {
            if endpoint_with_credentials(&name, &value) {
                return Err(ProfileError::InvalidConfigKey);
            }
            settings.insert(name, value);
        }
    }
    Ok((settings, credentials))
}

fn endpoint_with_credentials(key: &str, value: &str) -> bool {
    let is_endpoint = key == "AWS_ENDPOINT_URL_BEDROCK_RUNTIME"
        || ["_HOST", "_ENDPOINT", "_BASE_URL", "_API_URL", "_URL"]
            .iter()
            .any(|suffix| key.ends_with(suffix));
    let is_endpoint_path = key.ends_with("_BASE_PATH") || key.ends_with("_MODELS_PATH");
    if !is_endpoint && !is_endpoint_path {
        return false;
    }
    if value.contains(['?', '#']) {
        return true;
    }
    let value = value.trim();
    let authority = match value.split_once("://") {
        Some((_, authority)) => authority,
        None if is_endpoint || value.starts_with("//") => value,
        None => return false,
    };
    authority
        .trim_start_matches(['/', '\\'])
        .split(['/', '\\'])
        .next()
        .is_some_and(|part| part.contains('@'))
}

pub fn list_profiles() -> Result<Vec<ProviderProfile>, ProfileError> {
    let store = ProfileStore::new(Config::global());
    let _lock = store.read_lock()?;
    store.list()
}

pub fn get_profile(selector: &str) -> Result<ProviderProfile, ProfileError> {
    let store = ProfileStore::new(Config::global());
    let _lock = store.read_lock()?;
    store.get(selector)
}

pub fn save_profile(
    provider: &str,
    alias: &str,
    config_keys: &[ConfigKey],
    values: BTreeMap<String, String>,
) -> Result<ProviderProfile, ProfileError> {
    ProfileStore::new(Config::global()).save(provider, alias, config_keys, values)
}

pub fn delete_profile(selector: &str) -> Result<(), ProfileError> {
    ProfileStore::new(Config::global()).delete(selector)
}

pub fn provision_native_home(profile: &ProviderProfile) -> Result<Option<PathBuf>, ProfileError> {
    let store = ProfileStore::new(Config::global());
    let _lock = store.lock()?;
    store.native_home(&store.current(profile)?)
}

/// Run `future` with a candidate account in scope: see `ProfileStore::candidate_scope`.
/// `saved` names an existing account by its selector, or is `None` for a new one.
pub async fn with_candidate_profile_config<F: Future>(
    provider: &str,
    saved: Option<&str>,
    typed: BTreeMap<String, String>,
    config_keys: &[ConfigKey],
    read_saved_secrets: bool,
    future: F,
) -> Result<F::Output, ProfileError> {
    let scope = ProfileStore::new(Config::global()).candidate_scope(
        provider,
        saved,
        typed,
        config_keys,
        read_saved_secrets,
    )?;
    Ok(ACTIVE_PROFILE.scope(scope, future).await)
}

struct ProfileScope {
    values: BTreeMap<String, Option<String>>,
    home: Option<PathBuf>,
}

tokio::task_local! {
    static ACTIVE_PROFILE: ProfileScope;
}

pub(crate) fn scoped_value(key: &str, secret: bool) -> Option<Option<String>> {
    ACTIVE_PROFILE
        .try_with(|profile| {
            profile
                .values
                .get(key)
                .cloned()
                .or_else(|| secret.then_some(None))
        })
        .ok()
        .flatten()
}

pub fn active_native_home() -> Option<PathBuf> {
    ACTIVE_PROFILE
        .try_with(|profile| profile.home.clone())
        .ok()
        .flatten()
}

#[cfg(feature = "aws-providers")]
pub(super) fn profile_config_is_active() -> bool {
    ACTIVE_PROFILE.try_with(|_| ()).is_ok()
}

pub async fn with_profile_config<F: Future>(
    profile: &ProviderProfile,
    config_keys: &[ConfigKey],
    future: F,
) -> Result<F::Output, ProfileError> {
    let scope = ProfileStore::new(Config::global()).scope(profile, config_keys)?;
    Ok(ACTIVE_PROFILE.scope(scope, future).await)
}

#[cfg(test)]
#[path = "../../tests/fixtures/provider_profiles_unit.rs"]
mod tests;
