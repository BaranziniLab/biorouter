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
        let (settings, credentials) = split_values(provider, config_keys, values)?;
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
mod tests {
    use super::*;
    use crate::config::with_config_overrides;

    const API_KEY: &str = "PROFILE_TEST_API_KEY";
    const HEADERS: &str = "PROFILE_TEST_HEADERS";
    const HOST: &str = "PROFILE_TEST_HOST";
    const UNRELATED: &str = "PROFILE_TEST_UNRELATED";

    fn keys() -> Vec<ConfigKey> {
        vec![
            ConfigKey::new(API_KEY, true, true, None),
            ConfigKey::new(HEADERS, false, true, None),
            ConfigKey::new(HOST, false, false, None),
        ]
    }

    fn fixture(dir: &tempfile::TempDir) -> Config {
        Config::new_with_file_secrets(
            dir.path().join("config.yaml"),
            dir.path().join("secrets.yaml"),
        )
        .unwrap()
    }

    #[test]
    fn rejects_noncanonical_selectors() {
        assert_eq!(parse_profile_selector("openai").unwrap(), None);
        assert_eq!(
            parse_profile_selector("openai@team_1-prod").unwrap(),
            Some(("openai", "team_1-prod"))
        );
        for selector in [
            "openai@",
            "openai@-test",
            "openai@test_",
            "openai@Test",
            "openai@te/st",
            "openai@../test",
            "openai@test@more",
            "openai@name.txt",
            "../openai@test",
        ] {
            assert!(matches!(
                parse_profile_selector(selector),
                Err(ProfileError::InvalidSelector)
            ));
        }
    }

    #[tokio::test]
    async fn profile_reads_and_grouped_secrets_never_fall_through() {
        let dir = tempfile::tempdir().unwrap();
        let config = fixture(&dir);
        let store = ProfileStore {
            root: dir.path().join("profiles"),
            config: &config,
        };
        let keys = keys();
        config.set_secret(API_KEY, &"global-key").unwrap();
        config.set_secret(HEADERS, &"global-headers").unwrap();
        config.set_param(HOST, &"global-host").unwrap();
        config.set_param(UNRELATED, &"unrelated-value").unwrap();
        let a = store
            .save(
                "openai",
                "first",
                &keys,
                [(API_KEY.to_string(), "123456".to_string())].into(),
            )
            .unwrap();
        let b = store
            .save(
                "openai",
                "second",
                &keys,
                [
                    (HEADERS.to_string(), "second-headers".to_string()),
                    (HOST.to_string(), "second-host".to_string()),
                ]
                .into(),
            )
            .unwrap();

        let a_scope = store.scope(&a, &keys).unwrap();
        let b_scope = store.scope(&b, &keys).unwrap();
        let overrides = [
            (API_KEY.to_string(), "override-key".to_string()),
            (HOST.to_string(), "override-host".to_string()),
        ]
        .into();
        tokio::join!(
            ACTIVE_PROFILE.scope(
                a_scope,
                with_config_overrides(overrides, async {
                    tokio::task::yield_now().await;
                    assert_eq!(config.get_secret::<String>(API_KEY).unwrap(), "123456");
                    assert_eq!(
                        config.get_secrets(API_KEY, &[HEADERS]).unwrap(),
                        [(API_KEY.to_string(), "123456".to_string())].into()
                    );
                    assert!(matches!(
                        config.get_param::<String>(HOST),
                        Err(ConfigError::NotFound(_))
                    ));
                    assert_eq!(
                        config.get_param::<String>(UNRELATED).unwrap(),
                        "unrelated-value"
                    );
                }),
            ),
            ACTIVE_PROFILE.scope(b_scope, async {
                tokio::task::yield_now().await;
                assert_eq!(
                    config.get_secret::<String>(HEADERS).unwrap(),
                    "second-headers"
                );
                assert_eq!(config.get_param::<String>(HOST).unwrap(), "second-host");
                assert!(matches!(
                    config.get_secrets(API_KEY, &[HEADERS]),
                    Err(ConfigError::NotFound(_))
                ));
            }),
        );
        assert_eq!(config.get_secret::<String>(API_KEY).unwrap(), "global-key");
    }

    #[test]
    fn upsert_keeps_credentials_private_and_recreated_aliases_get_new_ids() {
        let dir = tempfile::tempdir().unwrap();
        let config = fixture(&dir);
        let store = ProfileStore {
            root: dir.path().join("profiles"),
            config: &config,
        };
        let keys = keys();
        let profile = store
            .save(
                "openai",
                "work",
                &keys,
                [
                    (API_KEY.to_string(), "initial-key".to_string()),
                    (HEADERS.to_string(), "initial-headers".to_string()),
                ]
                .into(),
            )
            .unwrap();
        let selector = profile.selector();
        let updated = store
            .save(
                "openai",
                "work",
                &keys,
                [(API_KEY.to_string(), "replacement-key".to_string())].into(),
            )
            .unwrap();
        assert_eq!(profile.id, updated.id);
        assert_eq!(store.list().unwrap(), vec![updated.clone()]);
        assert_eq!(
            config.read_profile_credentials(profile.id).unwrap(),
            [
                (API_KEY.to_string(), "replacement-key".to_string()),
                (HEADERS.to_string(), "initial-headers".to_string()),
            ]
            .into()
        );

        let persisted = fs::read_to_string(store.path(&selector).unwrap()).unwrap();
        assert!(!persisted.contains("replacement-key"));
        assert!(!persisted.contains("initial-headers"));
        let reserved = format!("__BIOROUTER_PROVIDER_PROFILE_{}", profile.id);
        assert!(config.all_secrets().unwrap().is_empty());
        assert!(config.get_secret::<String>(&reserved).is_err());
        assert!(config.set_secret(&reserved, &"injected").is_err());
        assert!(config.delete_secret(&reserved).is_err());

        store.delete(&selector).unwrap();
        assert!(config
            .read_profile_credentials(profile.id)
            .unwrap()
            .is_empty());
        assert!(matches!(store.get(&selector), Err(ProfileError::NotFound)));
        let recreated = store
            .save("openai", "work", &keys, BTreeMap::new())
            .unwrap();
        assert_ne!(recreated.id, profile.id);
        assert!(matches!(
            store.scope(&profile, &keys),
            Err(ProfileError::Changed)
        ));
    }

    #[test]
    fn configured_default_and_worker_profiles_cannot_be_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let config = fixture(&dir);
        let store = ProfileStore {
            root: dir.path().join("profiles"),
            config: &config,
        };
        let keys = keys();
        let profile = store
            .save("openai", "work", &keys, BTreeMap::new())
            .unwrap();
        for key in [
            "BIOROUTER_PROVIDER",
            crate::agents::default_worker::WORKER_PROVIDER_KEY,
        ] {
            config.set_param(key, &profile.selector()).unwrap();
            assert!(matches!(
                store.delete(&profile.selector()),
                Err(ProfileError::InUse)
            ));
            config.set_param(key, &"openai").unwrap();
        }
        store.delete(&profile.selector()).unwrap();
    }

    #[test]
    fn rejects_credentials_in_nonsecret_endpoints() {
        for value in [
            "https://user:password@example.test",
            "https:///user:password@example.test",
            "http://user@example.test",
            "user:password@example.test",
            "https://example.test/api?key=token",
            "https://example.test/#token",
        ] {
            assert!(matches!(
                split_values(
                    "openai",
                    &keys(),
                    [(HOST.to_string(), value.to_string())].into()
                ),
                Err(ProfileError::InvalidConfigKey)
            ));
        }
        for value in [
            "https://example.test/api",
            "localhost:1234",
            "http://[::1]:8080",
        ] {
            assert!(split_values(
                "openai",
                &keys(),
                [(HOST.to_string(), value.to_string())].into(),
            )
            .is_ok());
        }
        assert!(!endpoint_with_credentials(
            "PROVIDER_ORGANIZATION",
            "a@b?c#d"
        ));
        assert!(endpoint_with_credentials(
            "AWS_ENDPOINT_URL_BEDROCK_RUNTIME",
            "https://example.test/runtime?access_token=synthetic"
        ));
    }

    #[test]
    fn failed_secret_store_read_preserves_profile_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let config = fixture(&dir);
        let store = ProfileStore {
            root: dir.path().join("profiles"),
            config: &config,
        };
        let keys = keys();
        let profile = store
            .save("openai", "work", &keys, BTreeMap::new())
            .unwrap();
        fs::write(dir.path().join("secrets.yaml"), "invalid: [").unwrap();
        let result = store.save(
            "openai",
            "work",
            &keys,
            [
                (API_KEY.to_string(), "new-key".to_string()),
                (HOST.to_string(), "new-host".to_string()),
            ]
            .into(),
        );
        assert!(matches!(result, Err(ProfileError::Storage)));
        assert_eq!(store.get(&profile.selector()).unwrap(), profile);
    }
}
