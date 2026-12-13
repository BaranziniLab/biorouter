use super::base::ConfigKey;
use crate::config::{paths::Paths, Config, ConfigError};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{self, Write};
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
    #[error("Change the default, worker or Crew task model before deleting this profile")]
    InUse,
    #[error("Could not access saved provider profiles")]
    Storage,
    #[error(
        "Use 1 to {ACCOUNT_NAME_LIMIT} letters, digits, spaces, dots, hyphens or underscores for the name"
    )]
    InvalidName,
    /// "You already have a Claude Code account named Lab."
    #[error("{0}")]
    NameTaken(String),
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
            .then(|| native_folder(&profile_root(), self.id))
            .and_then(|path| std::path::absolute(path).ok())
    }
}

/// Where an account's own folder is (P-12). On Windows a new account's folder is in the local
/// data folder, because `%APPDATA%` roams and a refresh token copied to a second machine breaks
/// both; an account whose folder already exists in the config folder keeps it. `root` is the
/// store's root, so a test's store keeps its folders beside it.
fn native_folder(root: &Path, id: Uuid) -> PathBuf {
    let in_config = root.join("native").join(id.to_string());
    #[cfg(windows)]
    {
        if root == profile_root() && !in_config.exists() {
            return Paths::in_local_data_dir("provider_profiles")
                .join("native")
                .join(id.to_string());
        }
    }
    in_config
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

/// The longest name a person may give an account, in characters.
pub const ACCOUNT_NAME_LIMIT: usize = 40;
/// The longest slug a name becomes, before any `-2` that tells two apart.
const SLUG_LIMIT: usize = 48;
/// Where names live: beside the definitions, never in them, so an older binary that rewrites
/// `<provider@alias>.json` without a field it does not know cannot drop a name.
const NAMES_FILE: &str = "names.json";

/// What the person calls each account. Accounts are keyed by their id, so an account removed by
/// an older binary and created again under the same slug starts unnamed; a main account is keyed
/// by its provider id (decision P-10). A name whose id no longer exists is ignored on read and
/// pruned on the next write.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountNames {
    #[serde(default)]
    pub accounts: BTreeMap<String, String>,
    #[serde(default)]
    pub main: BTreeMap<String, String>,
}

impl AccountNames {
    /// The name of a stored account, if the person gave it one.
    pub fn of(&self, profile: &ProviderProfile) -> Option<&str> {
        self.accounts
            .get(&profile.id.to_string())
            .map(String::as_str)
    }

    /// The name of a provider's main account, if the person gave it one.
    pub fn of_main(&self, provider: &str) -> Option<&str> {
        self.main.get(provider).map(String::as_str)
    }

    /// The word that tells an account apart beside its provider: its name, else its slug.
    pub fn label(&self, profile: &ProviderProfile) -> String {
        self.of(profile)
            .map_or_else(|| profile.alias.clone(), str::to_string)
    }
}

/// A name as it is stored: letters in any script, digits, spaces, `.`, `-` and `_`, the ends
/// trimmed and inner runs of space collapsed, 1 to [`ACCOUNT_NAME_LIMIT`] characters. No bracket,
/// quote, line break or other control or formatting character, so a name is safe in a card, as a
/// model name is (`card_model_name`).
pub fn clean_account_name(raw: &str) -> Result<String, ProfileError> {
    if !raw
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, ' ' | '.' | '-' | '_'))
    {
        return Err(ProfileError::InvalidName);
    }
    let name = raw
        .split(' ')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let length = name.chars().count();
    if length == 0 || length > ACCOUNT_NAME_LIMIT {
        return Err(ProfileError::InvalidName);
    }
    Ok(name)
}

/// Two names are the same name when they match with case folded (the ends and inner spaces
/// are already normalised by [`clean_account_name`]).
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The slug a first name becomes, once, for the account's fixed id. Lowercase ASCII letters and
/// digits are kept; every other run of characters becomes one `-`; the result is cut to
/// [`SLUG_LIMIT`]. A taken slug gets `-2`, `-3` and so on, and a name with no ASCII letter or
/// digit becomes `account-<n>`. Every result passes `valid_component`.
pub fn slug_for_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut base = String::new();
    let mut gap = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if gap && !base.is_empty() {
                base.push('-');
            }
            gap = false;
            base.push(ch.to_ascii_lowercase());
        } else {
            gap = true;
        }
    }
    base.truncate(SLUG_LIMIT);
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        return (1..)
            .map(|n| format!("account-{n}"))
            .find(|slug| !taken(slug))
            .expect("an unbounded range finds a free slug");
    }
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|slug| !taken(slug))
        .expect("an unbounded range finds a free slug")
}

/// How an account reads beside its provider: "Claude Code (Lab)".
pub fn account_display_name(provider_display: &str, label: &str) -> String {
    format!("{provider_display} ({label})")
}

/// "You already have a Claude Code account named Lab."
fn name_taken(provider_display: &str, name: &str) -> ProfileError {
    let article = match provider_display.chars().next() {
        Some(first) if "AEIOUaeiou".contains(first) => "an",
        _ => "a",
    };
    ProfileError::NameTaken(format!(
        "You already have {article} {provider_display} account named {name}."
    ))
}

/// Which name a write sets: a stored account's, or a provider's main account's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameOwner<'a> {
    Account(Uuid),
    Main(&'a str),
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

    /// The settings and secrets a save writes, checked, with every value equal to a default the
    /// provider falls back to cleared. Read nothing from the store, so it runs before the lock.
    fn prepare(
        provider: &str,
        config_keys: &[ConfigKey],
        values: ProfileValues,
    ) -> Result<(ProfileValues, ProfileValues), ProfileError> {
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
        Ok((settings, credentials))
    }

    fn save(
        &self,
        provider: &str,
        alias: &str,
        config_keys: &[ConfigKey],
        values: BTreeMap<String, String>,
    ) -> Result<ProviderProfile, ProfileError> {
        let (settings, credentials) = Self::prepare(provider, config_keys, values)?;
        let _lock = self.lock()?;
        self.save_locked(provider, alias, settings, credentials)
    }

    /// Write one account. The caller holds [`Self::lock`]: a second exclusive lock taken
    /// through another handle of the same file would wait on the first forever.
    fn save_locked(
        &self,
        provider: &str,
        alias: &str,
        settings: ProfileValues,
        credentials: ProfileValues,
    ) -> Result<ProviderProfile, ProfileError> {
        let selector = format!("{provider}@{alias}");
        let path = self.path(&selector)?;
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

    /// Add an account the person named: its slug is derived once from the name, and the name is
    /// stored beside it. Refused when the provider already has an account, or a named main
    /// account, of that name.
    fn create(
        &self,
        provider: &str,
        provider_display: &str,
        name: &str,
        config_keys: &[ConfigKey],
        values: ProfileValues,
    ) -> Result<ProviderProfile, ProfileError> {
        let name = clean_account_name(name)?;
        if !valid_component(provider, 128) {
            return Err(ProfileError::InvalidSelector);
        }
        let (settings, credentials) = Self::prepare(provider, config_keys, values)?;
        let _lock = self.lock()?;
        let mut names = self.read_names()?;
        let profiles = self.list()?;
        if Self::name_in_use(&names, &profiles, provider, &name, None) {
            return Err(name_taken(provider_display, &name));
        }
        let alias = slug_for_name(&name, |slug| {
            profiles
                .iter()
                .any(|profile| profile.provider == provider && profile.alias == slug)
        });
        let profile = self.save_locked(provider, &alias, settings, credentials)?;
        names.accounts.insert(profile.id.to_string(), name);
        self.write_names(&names)?;
        Ok(profile)
    }

    /// The cleaned `name` when the provider has no account or named main account of that name
    /// yet. A card asks this before its candidate check; [`Self::create`] asks again under the
    /// lock, so a name taken in between is still refused.
    fn available_name(
        &self,
        provider: &str,
        provider_display: &str,
        name: &str,
    ) -> Result<String, ProfileError> {
        let name = clean_account_name(name)?;
        let _lock = self.read_lock()?;
        let names = self.read_names()?;
        let profiles = self.list()?;
        if Self::name_in_use(&names, &profiles, provider, &name, None) {
            return Err(name_taken(provider_display, &name));
        }
        Ok(name)
    }

    /// Save `values` to the account `drawn` names, refused with [`ProfileError::Changed`]
    /// when its id or settings moved since `drawn` was read (a card drawn before an edit or a
    /// removal and re-creation never writes over the newer account).
    fn save_unchanged(
        &self,
        drawn: &ProviderProfile,
        config_keys: &[ConfigKey],
        values: ProfileValues,
    ) -> Result<ProviderProfile, ProfileError> {
        let (settings, credentials) = Self::prepare(&drawn.provider, config_keys, values)?;
        let _lock = self.lock()?;
        self.current(drawn)?;
        self.save_locked(&drawn.provider, &drawn.alias, settings, credentials)
    }

    /// Rename a stored account (`provider@slug`) or a provider's main account (a bare provider
    /// id). Only the stored name changes: the id, the slug, the folder and the settings digest
    /// stay, so old chats, the default and the worker setting still name the account (P-2).
    fn rename(&self, target: &str, provider_display: &str, name: &str) -> Result<(), ProfileError> {
        let name = clean_account_name(name)?;
        let _lock = self.lock()?;
        let mut names = self.read_names()?;
        let profiles = self.list()?;
        let (provider, owner) = match parse_profile_selector(target)? {
            Some((provider, _)) => {
                let profile = profiles
                    .iter()
                    .find(|profile| profile.selector() == target)
                    .ok_or(ProfileError::NotFound)?;
                (provider, NameOwner::Account(profile.id))
            }
            None if valid_component(target, 128) => (target, NameOwner::Main(target)),
            None => return Err(ProfileError::InvalidSelector),
        };
        if Self::name_in_use(&names, &profiles, provider, &name, Some(owner)) {
            return Err(name_taken(provider_display, &name));
        }
        match owner {
            NameOwner::Account(id) => names.accounts.insert(id.to_string(), name),
            NameOwner::Main(provider) => names.main.insert(provider.to_string(), name),
        };
        self.write_names(&names)
    }

    /// Whether `name` is already the provider's: an account's name (an unnamed account counts by
    /// its slug) or the main account's name, other than the one `except` names.
    fn name_in_use(
        names: &AccountNames,
        profiles: &[ProviderProfile],
        provider: &str,
        name: &str,
        except: Option<NameOwner<'_>>,
    ) -> bool {
        let accounts = profiles
            .iter()
            .filter(|profile| profile.provider == provider)
            .filter(|profile| except != Some(NameOwner::Account(profile.id)))
            .map(|profile| names.label(profile));
        let main = names
            .of_main(provider)
            .filter(|_| except != Some(NameOwner::Main(provider)))
            .map(str::to_string);
        accounts.chain(main).any(|taken| same_name(&taken, name))
    }

    fn names_path(&self) -> PathBuf {
        self.root.join(NAMES_FILE)
    }

    /// The stored names. A missing file is no names; one that does not parse is refused, never
    /// read as empty, so a write cannot drop names it failed to read.
    fn read_names(&self) -> Result<AccountNames, ProfileError> {
        match fs::read(self.names_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| ProfileError::Storage),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(AccountNames::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Write the names under the caller's [`Self::lock`]: mode 0600, through a temporary file
    /// renamed over the old one. A name whose account is gone is pruned.
    fn write_names(&self, names: &AccountNames) -> Result<(), ProfileError> {
        let live: BTreeSet<String> = self
            .list()?
            .into_iter()
            .map(|profile| profile.id.to_string())
            .collect();
        let mut names = names.clone();
        names.accounts.retain(|id, _| live.contains(id));
        let bytes = serde_json::to_vec_pretty(&names).map_err(|_| ProfileError::Storage)?;
        let temporary = self.root.join(".names.json.tmp");
        {
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        fs::rename(&temporary, self.names_path())?;
        Ok(())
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
        // The account is gone; its name goes with it. A names file that cannot be read or
        // written keeps the removal: the name is ignored on read and pruned on the next write.
        if let Ok(names) = self.read_names() {
            if names.accounts.contains_key(&profile.id.to_string()) {
                if let Err(error) = self.write_names(&names) {
                    tracing::warn!(%error, "Failed to prune a removed account's name");
                }
            }
        }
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
        let home = native_folder(&self.root, profile.id);
        if let Some(parent) = home.parent() {
            ensure_private_dir(parent)?;
        }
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

/// Whether the account is the default, worker or Crew task model, which removal refuses. Asked
/// before a removal signs anything out, so a refused removal changes nothing.
pub fn account_in_use(selector: &str) -> Result<bool, ProfileError> {
    Ok(Config::global().is_provider_default(selector)?)
}

/// Add an account the person named. `provider_display` is the provider's display name, for the
/// refusal of a name the provider already has.
pub fn create_account(
    provider: &str,
    provider_display: &str,
    name: &str,
    config_keys: &[ConfigKey],
    values: BTreeMap<String, String>,
) -> Result<ProviderProfile, ProfileError> {
    ProfileStore::new(Config::global()).create(
        provider,
        provider_display,
        name,
        config_keys,
        values,
    )
}

/// The cleaned `name` if the provider has no account of that name yet: see
/// `ProfileStore::available_name`.
pub fn available_account_name(
    provider: &str,
    provider_display: &str,
    name: &str,
) -> Result<String, ProfileError> {
    ProfileStore::new(Config::global()).available_name(provider, provider_display, name)
}

/// Save `values` to the account `drawn` names, only if it is still the account that was read.
pub fn save_account_unchanged(
    drawn: &ProviderProfile,
    config_keys: &[ConfigKey],
    values: BTreeMap<String, String>,
) -> Result<ProviderProfile, ProfileError> {
    ProfileStore::new(Config::global()).save_unchanged(drawn, config_keys, values)
}

/// Rename a stored account (`provider@slug`) or name a provider's main account (its id).
pub fn rename_account(
    target: &str,
    provider_display: &str,
    name: &str,
) -> Result<(), ProfileError> {
    ProfileStore::new(Config::global()).rename(target, provider_display, name)
}

/// Every stored name. Names only label rows, so a names file that cannot be read reads as no
/// names, and every account shows its slug, as an older binary shows it.
pub fn account_names() -> AccountNames {
    let store = ProfileStore::new(Config::global());
    let read = store.read_lock().and_then(|_lock| store.read_names());
    read.unwrap_or_else(|error| {
        tracing::warn!(%error, "Failed to read provider account names");
        AccountNames::default()
    })
}

/// What tells an account apart beside its provider: a stored account's name, else its alias; a
/// main account's name, else `None`.
pub fn account_label_for(provider_or_selector: &str) -> Option<String> {
    match parse_profile_selector(provider_or_selector) {
        Ok(Some(_)) => {
            let profile = get_profile(provider_or_selector).ok()?;
            Some(account_names().label(&profile))
        }
        Ok(None) => main_account_name(provider_or_selector),
        Err(_) => None,
    }
}

/// The name of a provider's main account, if the person gave it one.
pub fn main_account_name(provider: &str) -> Option<String> {
    account_names().of_main(provider).map(str::to_string)
}

/// Forget a main account's name, so a test that named one leaves the shared store as it was.
#[cfg(test)]
pub(crate) fn clear_main_account_name(provider: &str) -> Result<(), ProfileError> {
    let store = ProfileStore::new(Config::global());
    let _lock = store.lock()?;
    let mut names = store.read_names()?;
    names.main.remove(provider);
    store.write_names(&names)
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
