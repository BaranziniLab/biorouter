//! One Claude Code or Codex account at a time: what its folder holds, a short
//! hint of the address for whoever is not the person, sign-out and removal.
//!
//! Every door (the page's routes, the chat's actions, the CLI) calls these, so
//! the main-account refusal, the folder proof and the order of a removal are
//! one rule. Nothing here logs an address or a CLI's output.
//!
//! Reading an account spawns its vendor CLI, so a read that must never spawn
//! (`models__read accounts`) uses [`cached_status`] and [`list_cached`] only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::discovery::{self, AccountReading, AuthState, CodingAgentKind};
use crate::providers::provider_profiles::{self, ProfileError, ProviderProfile};

/// A probe result younger than this answers the next request without a spawn.
const REUSE: Duration = Duration::from_secs(2);

/// The account list probes an account with no state at most this often.
const COLD_PROBE_SPACING: Duration = Duration::from_secs(30);

/// What one account's folder holds, as a word the interface and a model read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodingAgentAccountState {
    /// Nothing has read the folder since the daemon started.
    NotChecked,
    NotInstalled,
    NotSignedIn,
    SignedIn,
    /// Signed in with an API key, which a Claude Code or Codex account in
    /// Biorouter does not use (P-6).
    SignedInApiKey,
    Unknown,
}

/// One account's row. `address` and `folder` are the person's only:
/// [`crate::model_setup::reduce_address`] drops them for everyone else.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CodingAgentAccount {
    /// `provider@slug`, or the bare provider id for the main account.
    pub account: String,
    pub provider: String,
    /// "Claude Code (Lab)", or "Claude Code" for an unnamed main account.
    pub display_name: String,
    pub name: Option<String>,
    pub main: bool,
    pub state: CodingAgentAccountState,
    pub plan: Option<String>,
    pub address: Option<String>,
    /// The first character and the domain of the address (P-4).
    pub hint: Option<String>,
    /// The display name of another account signed in to the same vendor
    /// account (P-11), told from the full addresses inside the daemon.
    pub same_account_as: Option<String>,
    pub checked_at: Option<DateTime<Utc>>,
    pub folder: Option<String>,
    pub detail: Option<String>,
    /// The command a person runs to sign this account in.
    pub login_command: String,
}

impl CodingAgentAccount {
    /// Keep the hint, drop the address and the folder.
    pub fn keep_only_the_hint(&mut self) {
        self.address = None;
        self.folder = None;
    }
}

/// The address shortened to its first character and its domain:
/// `a…@example.com`. Never the whole address.
pub fn account_hint(address: &str) -> Option<String> {
    let address = address.trim();
    let first = address.chars().next()?;
    match address.rsplit_once('@') {
        Some((local, domain)) if !local.is_empty() && !domain.is_empty() => {
            Some(format!("{first}…@{domain}"))
        }
        _ => Some(format!("{first}…")),
    }
}

/// Why an account could not be signed out or removed. Each sentence is for a
/// person and names no address and no folder.
#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    /// A bare `claude_code` or `codex`: the person's own setup, used outside
    /// Biorouter too.
    #[error("Biorouter does not sign out your main {0} account. It is yours to sign out, in your own terminal.")]
    MainAccount(&'static str),
    #[error("That is not a Claude Code or Codex account.")]
    NotAnAccount,
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error("{0} is not installed on this computer, so Biorouter could not sign the account out.")]
    NotInstalled(&'static str),
    #[error(
        "Biorouter could not confirm that {0} reads its own folder, so it did not sign it out."
    )]
    FolderUnproven(String),
    #[error("{0} did not confirm the sign-out.")]
    SignOutFailed(String),
    #[error("Could not change the account's folder.")]
    Storage,
}

impl AccountError {
    /// A removal refused for this reason may go ahead without the sign-out
    /// when the person says so ("Remove anyway").
    pub fn may_remove_anyway(&self) -> bool {
        matches!(
            self,
            Self::NotInstalled(_) | Self::FolderUnproven(_) | Self::SignOutFailed(_)
        )
    }
}

/// Whether a removal signs the account out first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignOut {
    First,
    /// "Remove anyway": the sign-in may keep working until it ends.
    Skip,
}

/// What a sign-out found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignOutOutcome {
    SignedOut,
    WasNotSignedIn,
}

#[derive(Clone)]
struct Cached {
    reading: AccountReading,
    checked_at: DateTime<Utc>,
    at: Instant,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<String, Cached>,
    /// When the account list last tried to read an account with no state.
    attempted: HashMap<String, Instant>,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

fn with_cache<T>(f: impl FnOnce(&mut Cache) -> T) -> T {
    f(&mut cache().lock().unwrap_or_else(PoisonError::into_inner))
}

/// One probe in flight per account.
fn flight(account: &str) -> Arc<tokio::sync::Mutex<()>> {
    static FLIGHTS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    FLIGHTS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(account.to_string())
        .or_default()
        .clone()
}

fn record(account: &str, reading: AccountReading) {
    with_cache(|cache| {
        cache.entries.insert(
            account.to_string(),
            Cached {
                reading,
                checked_at: Utc::now(),
                at: Instant::now(),
            },
        );
    });
}

/// Forget what was read about one account: after a sign-in, sign-out or
/// removal, the next read probes again. That includes the sign-in answer kept
/// for its folder by `discovery`, which `GET /config/providers` reads, so a
/// folder just signed out is not offered as signed in for the next 30 seconds.
pub fn invalidate(account: &str) {
    if let Ok(Target::Stored { kind, home, .. }) = target(account) {
        discovery::forget_account_probes(kind, &home);
    }
    with_cache(|cache| {
        cache.entries.remove(account);
        cache.attempted.remove(account);
    });
}

/// Forget every account's state (`model_setup::changed`).
pub fn invalidate_all() {
    with_cache(|cache| {
        cache.entries.clear();
        cache.attempted.clear();
    });
}

/// Keep what `/coding_agents/status` read about a main account, so a stored
/// account signed in to the same vendor account can say so.
pub fn record_main(kind: CodingAgentKind, auth: &AuthState) {
    record(
        kind.provider_id(),
        main_reading(kind, auth.clone(), &discovery::codex_home()),
    );
}

/// What a main account's probe found, as a reading [`same_account_as`] can
/// compare. Claude Code's `auth status` names the address. Codex's `login
/// status` names neither the address nor the workspace, so for a ChatGPT
/// sign-in both come from its own `auth.json` in `codex_home`, read in memory
/// with no spawn: the file and the claims a stored Codex account's workspace
/// is read from ([`AccountReading::workspace`]).
fn main_reading(kind: CodingAgentKind, auth: AuthState, codex_home: &Path) -> AccountReading {
    let from_file = match kind {
        CodingAgentKind::Codex if auth.is_subscription() => {
            discovery::codex_reading_from_auth_file(codex_home)
        }
        _ => None,
    };
    from_file.unwrap_or(AccountReading {
        auth,
        config_directory: None,
        workspace: None,
    })
}

/// Which account an id names.
enum Target {
    Main(CodingAgentKind),
    Stored {
        kind: CodingAgentKind,
        profile: ProviderProfile,
        home: PathBuf,
    },
}

fn target(account: &str) -> Result<Target, AccountError> {
    match provider_profiles::parse_profile_selector(account)? {
        None => CodingAgentKind::from_provider_id(account)
            .map(Target::Main)
            .ok_or(AccountError::NotAnAccount),
        Some((provider, _)) => {
            let kind =
                CodingAgentKind::from_provider_id(provider).ok_or(AccountError::NotAnAccount)?;
            let profile = provider_profiles::get_profile(account)?;
            let home = profile.native_home().ok_or(AccountError::NotAnAccount)?;
            Ok(Target::Stored {
                kind,
                profile,
                home,
            })
        }
    }
}

/// A stored Claude Code or Codex account; a main account is refused with the
/// sentence every door shows.
fn stored(account: &str) -> Result<(CodingAgentKind, ProviderProfile, PathBuf), AccountError> {
    match target(account)? {
        Target::Main(kind) => Err(AccountError::MainAccount(kind.display_name())),
        Target::Stored {
            kind,
            profile,
            home,
        } => Ok((kind, profile, home)),
    }
}

/// "Claude Code (Lab)" for a stored account, "Claude Code" or "Claude Code
/// (Home)" for the main account.
fn display_of(
    account: &str,
    kind: CodingAgentKind,
    names: &provider_profiles::AccountNames,
) -> (String, Option<String>) {
    let name = match provider_profiles::get_profile(account) {
        Ok(profile) => Some(names.label(&profile)),
        Err(_) => names.of_main(account).map(str::to_string),
    };
    let display = match &name {
        Some(name) => format!("{} ({name})", kind.display_name()),
        None => kind.display_name().to_string(),
    };
    (display, name)
}

fn kind_of(account: &str) -> Option<CodingAgentKind> {
    CodingAgentKind::from_provider_id(provider_profiles::canonical_provider_name(account))
}

/// Who a reading is signed in as, for telling two folders of one vendor
/// account apart: the address, case folded, and for Codex the workspace too
/// (the account id its `auth.json` names), since one ChatGPT login can hold a
/// personal and a team workspace.
fn identity(kind: CodingAgentKind, reading: &AccountReading) -> Option<(String, Option<String>)> {
    let AuthState::SignedInSubscription {
        account: Some(address),
        ..
    } = &reading.auth
    else {
        return None;
    };
    let workspace = match kind {
        CodingAgentKind::Codex => reading.workspace.clone(),
        CodingAgentKind::ClaudeCode => None,
    };
    Some((address.trim().to_lowercase(), workspace))
}

/// The display name of another account whose cached reading is the same
/// vendor account.
fn same_account_as(
    account: &str,
    kind: CodingAgentKind,
    reading: &AccountReading,
    entries: &HashMap<String, Cached>,
    names: &provider_profiles::AccountNames,
) -> Option<String> {
    let mine = identity(kind, reading)?;
    let mut others: Vec<&String> = entries
        .iter()
        .filter(|(other, _)| other.as_str() != account)
        .filter(|(other, _)| kind_of(other) == Some(kind))
        .filter(|(_, cached)| identity(kind, &cached.reading).as_ref() == Some(&mine))
        .map(|(other, _)| other)
        .collect();
    // The main account first, then stored accounts in id order, so the line
    // does not change from one read to the next.
    others.sort_by_key(|other| (other.contains('@'), other.to_string()));
    others.first().map(|other| display_of(other, kind, names).0)
}

fn status_of(
    account: &str,
    kind: CodingAgentKind,
    folder: Option<&Path>,
    names: &provider_profiles::AccountNames,
) -> CodingAgentAccount {
    let (display_name, name) = display_of(account, kind, names);
    let main = !account.contains('@');
    let login_command = if main {
        kind.login_command().to_string()
    } else {
        format!("biorouter models profile login {account}")
    };
    let (cached, same) = with_cache(|cache| {
        let cached = cache.entries.get(account).cloned();
        let same = cached.as_ref().and_then(|cached| {
            same_account_as(account, kind, &cached.reading, &cache.entries, names)
        });
        (cached, same)
    });
    let mut status = CodingAgentAccount {
        account: account.to_string(),
        provider: kind.provider_id().to_string(),
        display_name,
        name,
        main,
        state: CodingAgentAccountState::NotChecked,
        plan: None,
        address: None,
        hint: None,
        same_account_as: same,
        checked_at: cached.as_ref().map(|cached| cached.checked_at),
        folder: folder.map(|folder| folder.display().to_string()),
        detail: None,
        login_command,
    };
    let Some(cached) = cached else {
        return status;
    };
    match cached.reading.auth {
        AuthState::NotInstalled => status.state = CodingAgentAccountState::NotInstalled,
        AuthState::SignedOut => status.state = CodingAgentAccountState::NotSignedIn,
        AuthState::SignedInSubscription { plan, account } => {
            status.state = CodingAgentAccountState::SignedIn;
            status.plan = plan;
            status.hint = account.as_deref().and_then(account_hint);
            status.address = account;
        }
        AuthState::SignedInWithApiKey => status.state = CodingAgentAccountState::SignedInApiKey,
        AuthState::Indeterminate { detail } => {
            status.state = CodingAgentAccountState::Unknown;
            status.detail = Some(detail);
        }
    }
    status
}

/// One account's row from what is already known. Never spawns: an account
/// nothing has read yet is [`CodingAgentAccountState::NotChecked`].
pub fn cached_status(account: &str) -> Result<CodingAgentAccount, AccountError> {
    let names = provider_profiles::account_names();
    match target(account)? {
        Target::Main(kind) => Ok(status_of(account, kind, None, &names)),
        Target::Stored { kind, home, .. } => Ok(status_of(account, kind, Some(&home), &names)),
    }
}

/// Every stored Claude Code and Codex account, oldest id order.
pub fn stored_accounts() -> Vec<String> {
    let mut accounts: Vec<String> = provider_profiles::list_profiles()
        .unwrap_or_default()
        .into_iter()
        .filter(|profile| profile.native_home().is_some())
        .map(|profile| profile.selector())
        .collect();
    accounts.sort();
    accounts
}

/// Every account's row from the cache, never spawning. With `include_main`,
/// the two main accounts come first.
pub fn list_cached(include_main: bool) -> Vec<CodingAgentAccount> {
    let main = [CodingAgentKind::ClaudeCode, CodingAgentKind::Codex]
        .into_iter()
        .filter(|_| include_main)
        .map(|kind| kind.provider_id().to_string());
    main.chain(stored_accounts())
        .filter_map(|account| cached_status(&account).ok())
        .collect()
}

/// Read one account's folder now, or reuse a reading younger than two
/// seconds. One probe runs per account at a time.
pub async fn probe_status(account: &str) -> Result<CodingAgentAccount, AccountError> {
    let target = target(account)?;
    let flight = flight(account);
    let _flight = flight.lock().await;
    let fresh = with_cache(|cache| {
        cache
            .entries
            .get(account)
            .is_some_and(|cached| cached.at.elapsed() < REUSE)
    });
    if !fresh {
        let reading = match &target {
            Target::Main(kind) => {
                let availability = discovery::probe(*kind).await;
                main_reading(*kind, availability.auth, &discovery::codex_home())
            }
            Target::Stored { kind, home, .. } => discovery::probe_account(*kind, home).await,
        };
        tracing::debug!(
            state = state_word(&reading.auth),
            "coding-agent account read"
        );
        record(account, reading);
    }
    cached_status(account)
}

fn state_word(auth: &AuthState) -> &'static str {
    match auth {
        AuthState::NotInstalled => "not_installed",
        AuthState::SignedOut => "not_signed_in",
        AuthState::SignedInSubscription { .. } => "signed_in",
        AuthState::SignedInWithApiKey => "signed_in_api_key",
        AuthState::Indeterminate { .. } => "unknown",
    }
}

/// Every stored account's row for the person's page. An account with no
/// state is read, at most once per account every 30 seconds; the rest come
/// from the cache.
pub async fn list_for_page() -> Vec<CodingAgentAccount> {
    let accounts = stored_accounts();
    let cold: Vec<String> = with_cache(|cache| {
        accounts
            .iter()
            .filter(|account| !cache.entries.contains_key(account.as_str()))
            .filter(|account| {
                cache
                    .attempted
                    .get(account.as_str())
                    .is_none_or(|at| at.elapsed() >= COLD_PROBE_SPACING)
            })
            .cloned()
            .collect()
    });
    with_cache(|cache| {
        for account in &cold {
            cache.attempted.insert(account.clone(), Instant::now());
        }
    });
    futures::future::join_all(cold.iter().map(|account| probe_status(account))).await;
    accounts
        .iter()
        .filter_map(|account| cached_status(account).ok())
        .collect()
}

/// Holds an account's lock (the one the Codex copy-back takes) from another
/// thread, so an async caller can hold it across a sign-out without making
/// its future `!Send`.
struct AccountLockHold {
    release: Option<std::sync::mpsc::Sender<()>>,
}

impl AccountLockHold {
    async fn take(folder: &Path) -> Self {
        let lock = crate::providers::codex::account_lock(folder);
        let (held_tx, held_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = held_tx.send(());
            let _ = release_rx.recv();
        });
        let _ = held_rx.await;
        Self {
            release: Some(release_tx),
        }
    }
}

impl Drop for AccountLockHold {
    fn drop(&mut self) {
        drop(self.release.take());
    }
}

fn marker(home: &Path) -> PathBuf {
    home.join(crate::providers::codex::SIGNED_OUT_MARKER)
}

/// Clear the sign-out marker, so a new sign-in's refreshed token is saved
/// again. Called by `biorouter models profile login` before the vendor's own
/// sign-in runs.
pub fn clear_signed_out_marker(home: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(marker(home)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Sign one account's folder out with the vendor's own command, after
/// proving the CLI reads that folder and not the person's own sign-in.
///
/// Claude Code: `claude auth status` with the account's environment must name
/// the folder as its `configDirectory`. Codex: `codex login status` under an
/// empty `CODEX_HOME` must read "Not logged in", and the folder must hold an
/// `auth.json`. Holds the account's lock, and writes the `.signed-out` marker
/// before the logout runs, so a Codex turn ending meanwhile cannot copy a
/// token back.
pub(crate) async fn sign_out_folder(
    kind: CodingAgentKind,
    exe: &Path,
    home: &Path,
    label: &str,
) -> Result<SignOutOutcome, AccountError> {
    if discovery::folder_never_signed_in(home) {
        return Ok(SignOutOutcome::WasNotSignedIn);
    }
    match kind {
        CodingAgentKind::ClaudeCode => {
            let reading = discovery::probe_claude_account(exe, home).await;
            if reading.auth == AuthState::SignedOut {
                return Ok(SignOutOutcome::WasNotSignedIn);
            }
            let proven = reading
                .config_directory
                .as_deref()
                .is_some_and(|dir| discovery::same_folder(dir, home));
            if !proven {
                return Err(AccountError::FolderUnproven(label.to_string()));
            }
        }
        CodingAgentKind::Codex => {
            if !home.join("auth.json").exists() {
                return Ok(SignOutOutcome::WasNotSignedIn);
            }
            if !discovery::codex_honours_its_home(exe).await {
                return Err(AccountError::FolderUnproven(label.to_string()));
            }
        }
    }
    let _hold = AccountLockHold::take(home).await;
    std::fs::write(marker(home), b"").map_err(|_| AccountError::Storage)?;
    let ran = discovery::run_account_logout(kind, exe, home).await;
    let gone = match kind {
        CodingAgentKind::Codex => !home.join("auth.json").exists(),
        CodingAgentKind::ClaudeCode => {
            discovery::probe_claude_account(exe, home).await.auth == AuthState::SignedOut
        }
    };
    if ran && gone {
        Ok(SignOutOutcome::SignedOut)
    } else {
        // Still signed in: let a refreshed token be saved again.
        let _ = clear_signed_out_marker(home);
        Err(AccountError::SignOutFailed(label.to_string()))
    }
}

/// Sign a stored account out on this computer. A main account is refused
/// before anything runs.
pub async fn sign_out(account: &str) -> Result<CodingAgentAccount, AccountError> {
    let (kind, _profile, home) = stored(account)?;
    if !discovery::folder_never_signed_in(&home) {
        let names = provider_profiles::account_names();
        let (label, _) = display_of(account, kind, &names);
        let exe = discovery::resolve_configured(kind)
            .ok_or(AccountError::NotInstalled(kind.display_name()))?;
        let outcome = sign_out_folder(kind, &exe, &home, &label).await;
        invalidate(account);
        outcome?;
    }
    invalidate(account);
    probe_status(account).await
}

/// Remove a stored account: refused while it is the default, worker or Crew
/// task model; a Claude Code or Codex account is signed out first (unless
/// `sign_out` is [`SignOut::Skip`]), then its definition, its folder and its
/// name go. Every door's removal is this one.
pub async fn remove_account(account: &str, sign_out: SignOut) -> Result<(), AccountError> {
    if provider_profiles::parse_profile_selector(account)?.is_none() {
        return Err(match CodingAgentKind::from_provider_id(account) {
            Some(kind) => AccountError::MainAccount(kind.display_name()),
            None => ProfileError::InvalidSelector.into(),
        });
    }
    let profile = provider_profiles::get_profile(account)?;
    if provider_profiles::account_in_use(account)? {
        return Err(ProfileError::InUse.into());
    }
    let Some(home) = profile.native_home() else {
        provider_profiles::delete_profile(account)?;
        return Ok(());
    };
    let kind = kind_of(account).ok_or(AccountError::NotAnAccount)?;
    if sign_out == SignOut::First && !discovery::folder_never_signed_in(&home) {
        let names = provider_profiles::account_names();
        let (label, _) = display_of(account, kind, &names);
        let exe = discovery::resolve_configured(kind)
            .ok_or(AccountError::NotInstalled(kind.display_name()))?;
        sign_out_folder(kind, &exe, &home, &label).await?;
    }
    let _hold = AccountLockHold::take(&home).await;
    if home.is_dir() {
        let _ = std::fs::write(marker(&home), b"");
    }
    provider_profiles::delete_profile(account)?;
    // The profile is gone, so `invalidate` can no longer find the folder.
    discovery::forget_account_probes(kind, &home);
    invalidate(account);
    match std::fs::remove_dir_all(&home) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(%error, "Removed an account but not its folder");
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(address: &str, workspace: Option<&str>) -> AccountReading {
        AccountReading {
            auth: AuthState::SignedInSubscription {
                plan: Some("max".into()),
                account: Some(address.into()),
            },
            config_directory: None,
            workspace: workspace.map(str::to_string),
        }
    }

    fn cached(reading: AccountReading) -> Cached {
        Cached {
            reading,
            checked_at: Utc::now(),
            at: Instant::now(),
        }
    }

    #[test]
    fn the_hint_is_the_first_character_and_the_domain() {
        assert_eq!(
            account_hint("ada@example.com").as_deref(),
            Some("a…@example.com")
        );
        assert_eq!(
            account_hint(" Bo@lab.example.com ").as_deref(),
            Some("B…@lab.example.com")
        );
        assert_eq!(account_hint("no-at-sign").as_deref(), Some("n…"));
        assert_eq!(account_hint("@example.com").as_deref(), Some("@…"));
        assert_eq!(account_hint("  "), None);
        let hint = account_hint("someone.long@example.com").unwrap();
        assert!(!hint.contains("someone.long"));
    }

    #[test]
    fn the_same_account_is_told_by_address_and_for_codex_by_workspace() {
        let names = provider_profiles::AccountNames::default();
        let mut entries = HashMap::new();
        entries.insert(
            "claude_code".to_string(),
            cached(reading("Ada@Example.com", None)),
        );
        entries.insert(
            "codex".to_string(),
            cached(reading("ada@example.com", Some("Personal"))),
        );
        let mine = reading("ada@example.com", None);
        assert_eq!(
            same_account_as(
                "claude_code@lab",
                CodingAgentKind::ClaudeCode,
                &mine,
                &entries,
                &names
            )
            .as_deref(),
            Some("Claude Code")
        );
        let team = reading("ada@example.com", Some("Team"));
        assert_eq!(
            same_account_as("codex@lab", CodingAgentKind::Codex, &team, &entries, &names),
            None
        );
        let personal = reading("ada@example.com", Some("Personal"));
        assert_eq!(
            same_account_as(
                "codex@lab",
                CodingAgentKind::Codex,
                &personal,
                &entries,
                &names
            )
            .as_deref(),
            Some("Codex")
        );
        let other = reading("bo@example.com", None);
        assert_eq!(
            same_account_as(
                "claude_code@lab",
                CodingAgentKind::ClaudeCode,
                &other,
                &entries,
                &names
            ),
            None
        );
    }

    /// A Codex folder signed in with ChatGPT: `email`, and the workspace as
    /// `chatgpt_account_id`, in its `auth.json`'s `id_token`.
    fn codex_folder(email: &str, workspace: &str) -> tempfile::TempDir {
        use base64::Engine;
        let claims = serde_json::json!({
            "email": email,
            "sub": "one-login",
            "https://api.openai.com/auth": {"chatgpt_plan_type": "pro", "chatgpt_account_id": workspace}
        });
        let jwt = format!(
            "e30.{}.sig",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let folder = tempfile::tempdir().unwrap();
        let auth = serde_json::json!({
            "auth_mode": "chatgpt",
            "tokens": {"id_token": jwt, "access_token": "a", "refresh_token": "r"}
        });
        std::fs::write(folder.path().join("auth.json"), auth.to_string()).unwrap();
        folder
    }

    /// Codex's `login status` names neither the address nor the workspace, so
    /// the main Codex reading takes both from its own `auth.json`, the file a
    /// stored account's workspace is read from. A stored account in the same
    /// workspace of the same login is then the same account; one in another
    /// workspace is not. Claude Code's main reading reads no file.
    #[test]
    fn the_main_codex_reading_names_the_address_and_workspace_its_file_names() {
        let names = provider_profiles::AccountNames::default();
        let main_home = codex_folder("Ada@Example.com", "acct-personal");
        let login_status = AuthState::SignedInSubscription {
            plan: None,
            account: None,
        };
        let main = main_reading(
            CodingAgentKind::Codex,
            login_status.clone(),
            main_home.path(),
        );
        assert_eq!(
            main.auth,
            AuthState::SignedInSubscription {
                plan: Some("pro".into()),
                account: Some("Ada@Example.com".into())
            }
        );
        assert_eq!(main.workspace.as_deref(), Some("acct-personal"));

        let mut entries = HashMap::new();
        entries.insert("codex".to_string(), cached(main));
        let same = codex_folder("ada@example.com", "acct-personal");
        let stored = discovery::codex_reading_from_auth_file(same.path()).unwrap();
        assert_eq!(
            same_account_as(
                "codex@c2",
                CodingAgentKind::Codex,
                &stored,
                &entries,
                &names
            )
            .as_deref(),
            Some("Codex")
        );
        let team = codex_folder("ada@example.com", "acct-team");
        let stored = discovery::codex_reading_from_auth_file(team.path()).unwrap();
        assert_eq!(
            same_account_as(
                "codex@team",
                CodingAgentKind::Codex,
                &stored,
                &entries,
                &names
            ),
            None
        );

        // Not signed in with a plan: the state stands and no file is read.
        let signed_out = main_reading(
            CodingAgentKind::Codex,
            AuthState::SignedOut,
            main_home.path(),
        );
        assert_eq!(signed_out.auth, AuthState::SignedOut);
        assert_eq!(signed_out.workspace, None);
        // No readable sign-in file: the state the login reported, no address.
        let empty = tempfile::tempdir().unwrap();
        let bare = main_reading(CodingAgentKind::Codex, login_status.clone(), empty.path());
        assert_eq!(bare.auth, login_status);
        // Claude Code's `auth status` already names the address.
        let claude = main_reading(
            CodingAgentKind::ClaudeCode,
            login_status.clone(),
            main_home.path(),
        );
        assert_eq!(claude.auth, login_status);
        assert_eq!(claude.workspace, None);
    }

    #[tokio::test]
    async fn a_main_account_is_never_signed_out_or_removed() {
        for (account, display) in [("claude_code", "Claude Code"), ("codex", "Codex")] {
            let error = sign_out(account).await.unwrap_err();
            assert!(matches!(error, AccountError::MainAccount(name) if name == display));
            assert_eq!(
                error.to_string(),
                format!("Biorouter does not sign out your main {display} account. It is yours to sign out, in your own terminal.")
            );
            let error = remove_account(account, SignOut::Skip).await.unwrap_err();
            assert!(matches!(error, AccountError::MainAccount(_)));
        }
        assert!(matches!(
            sign_out("openai").await.unwrap_err(),
            AccountError::NotAnAccount
        ));
    }

    #[test]
    fn a_cold_account_reads_not_checked_without_a_spawn() {
        let status = cached_status("claude_code").unwrap();
        // Another test may have read it; a fresh entry is never invented.
        if status.checked_at.is_none() {
            assert_eq!(status.state, CodingAgentAccountState::NotChecked);
            assert!(status.address.is_none());
        }
        assert!(status.main);
        assert_eq!(status.login_command, "claude auth login");
    }

    #[test]
    fn a_folder_nobody_signed_in_to_has_nothing_to_sign_out() {
        let home = tempfile::tempdir().unwrap();
        assert!(discovery::folder_never_signed_in(home.path()));
        std::fs::create_dir(home.path().join("anthropic")).unwrap();
        std::fs::write(home.path().join(".signed-out"), "").unwrap();
        assert!(discovery::folder_never_signed_in(home.path()));
        assert!(discovery::folder_never_signed_in(
            &home.path().join("absent")
        ));
        std::fs::write(home.path().join(".claude.json"), "{}").unwrap();
        assert!(!discovery::folder_never_signed_in(home.path()));
    }

    #[test]
    fn keeping_only_the_hint_drops_the_address_and_the_folder() {
        let mut status = CodingAgentAccount {
            account: "claude_code@lab".into(),
            provider: "claude_code".into(),
            display_name: "Claude Code (Lab)".into(),
            name: Some("Lab".into()),
            main: false,
            state: CodingAgentAccountState::SignedIn,
            plan: Some("max".into()),
            address: Some("ada@example.com".into()),
            hint: account_hint("ada@example.com"),
            same_account_as: None,
            checked_at: None,
            folder: Some("/x/native/1".into()),
            detail: None,
            login_command: "biorouter models profile login claude_code@lab".into(),
        };
        status.keep_only_the_hint();
        let text = serde_json::to_string(&status).unwrap();
        assert!(!text.contains("ada@example.com"));
        assert!(!text.contains("/x/native/1"));
        assert!(text.contains("a…@example.com"));
    }

    #[cfg(unix)]
    mod fake_cli {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;

        /// A `claude` that answers `auth status` from a `signed-in` file in
        /// `CLAUDE_CONFIG_DIR` (naming `$REPORTED_DIR` as its folder when set),
        /// and whose `auth logout` removes it. Every call is logged.
        fn fake_claude(dir: &Path, reported: Option<&Path>) -> PathBuf {
            let path = dir.join("claude");
            let reported = reported
                .map(|dir| dir.display().to_string())
                .unwrap_or_else(|| "$CLAUDE_CONFIG_DIR".into());
            let script = format!(
                r#"#!/bin/sh
echo "$*" >> "{log}"
if [ "$1 $2" = "auth status" ]; then
  if [ -f "$CLAUDE_CONFIG_DIR/signed-in" ]; then
    printf '{{"loggedIn":true,"authMethod":"claude.ai","email":"ada@example.com","subscriptionType":"max","configDirectory":"%s"}}\n' "{reported}"
    exit 0
  fi
  printf '{{"loggedIn":false,"configDirectory":"%s"}}\n' "{reported}"
  exit 1
fi
if [ "$1 $2" = "auth logout" ]; then rm -f "$CLAUDE_CONFIG_DIR/signed-in"; exit 0; fi
exit 2
"#,
                log = dir.join("calls").display()
            );
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        /// A `codex` that reads `CODEX_HOME/auth.json` for `login status`
        /// (or always says logged in when `ignores_home`), and whose `logout`
        /// removes it.
        fn fake_codex(dir: &Path, ignores_home: bool) -> PathBuf {
            let path = dir.join("codex");
            let status = if ignores_home {
                "echo 'Logged in using ChatGPT'; exit 0".to_string()
            } else {
                r#"if [ -f "$CODEX_HOME/auth.json" ]; then echo 'Logged in using ChatGPT'; exit 0; fi; echo 'Not logged in'; exit 1"#.to_string()
            };
            let script = format!(
                r#"#!/bin/sh
while [ "$1" = "-c" ]; do shift 2; done
echo "$*" >> "{log}"
if [ "$1 $2" = "login status" ]; then {status}; fi
if [ "$1" = "logout" ]; then rm -f "$CODEX_HOME/auth.json"; exit 0; fi
exit 2
"#,
                log = dir.join("calls").display()
            );
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn calls(dir: &Path) -> String {
            std::fs::read_to_string(dir.join("calls")).unwrap_or_default()
        }

        /// `invalidate`, which every sign-in, sign-out and removal calls,
        /// forgets the sign-in answer `discovery` keeps for the account's
        /// folder, so `GET /config/providers` does not offer a folder just
        /// signed out as signed in. Takes the update tests' lock, because a
        /// kind-wide forget beside it would drop the seeded answer early.
        #[tokio::test]
        async fn invalidating_an_account_forgets_its_folders_kept_sign_in() {
            use crate::providers::provider_profiles::{delete_profile, save_profile};
            let _serial = crate::providers::coding_agent::update::UPDATE_TEST_LOCK
                .lock()
                .await;
            let bin = tempfile::tempdir().unwrap();
            let exe = fake_claude(bin.path(), None);
            let profile =
                save_profile("claude_code", "forgets-probes", &[], Default::default()).unwrap();
            let account = profile.selector();
            let home = profile.native_home().unwrap();
            std::fs::create_dir_all(&home).unwrap();
            std::fs::write(home.join("signed-in"), "").unwrap();
            let kind = CodingAgentKind::ClaudeCode;

            let kept = discovery::probe_auth(kind, &exe, Some(home.as_path())).await;
            let seeded = discovery::keeps_an_answer_for(kind, &home);
            invalidate(&account);
            let forgotten = !discovery::keeps_an_answer_for(kind, &home);
            delete_profile(&account).unwrap();
            let _ = std::fs::remove_dir_all(&home);

            assert!(kept.is_subscription(), "{kept:?}");
            assert!(seeded, "the probe kept its answer for the folder");
            assert!(forgotten, "invalidate forgot the folder's kept answer");
        }

        #[tokio::test]
        async fn a_claude_folder_is_signed_out_once_it_is_proven() {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("signed-in"), "").unwrap();
            let exe = fake_claude(bin.path(), None);
            let outcome = sign_out_folder(
                CodingAgentKind::ClaudeCode,
                &exe,
                home.path(),
                "Claude Code (Lab)",
            )
            .await
            .unwrap();
            assert_eq!(outcome, SignOutOutcome::SignedOut);
            assert!(calls(bin.path()).contains("auth logout"));
            assert!(home.path().join(".signed-out").exists());
        }

        #[tokio::test]
        async fn a_claude_cli_reading_another_folder_is_never_signed_out() {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            let elsewhere = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("signed-in"), "").unwrap();
            let exe = fake_claude(bin.path(), Some(elsewhere.path()));
            let error = sign_out_folder(
                CodingAgentKind::ClaudeCode,
                &exe,
                home.path(),
                "Claude Code (Lab)",
            )
            .await
            .unwrap_err();
            assert!(matches!(error, AccountError::FolderUnproven(_)));
            assert!(error.may_remove_anyway());
            assert!(!calls(bin.path()).contains("logout"));
            assert!(home.path().join("signed-in").exists());
        }

        #[tokio::test]
        async fn a_signed_out_claude_folder_runs_no_logout() {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            let exe = fake_claude(bin.path(), None);
            let outcome = sign_out_folder(
                CodingAgentKind::ClaudeCode,
                &exe,
                home.path(),
                "Claude Code (Lab)",
            )
            .await
            .unwrap();
            assert_eq!(outcome, SignOutOutcome::WasNotSignedIn);
            assert!(!calls(bin.path()).contains("logout"));
        }

        #[tokio::test]
        async fn a_codex_folder_is_signed_out_once_codex_honours_its_home() {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("auth.json"), "{}").unwrap();
            let exe = fake_codex(bin.path(), false);
            let outcome = sign_out_folder(CodingAgentKind::Codex, &exe, home.path(), "Codex (Lab)")
                .await
                .unwrap();
            assert_eq!(outcome, SignOutOutcome::SignedOut);
            assert!(!home.path().join("auth.json").exists());
            assert!(home.path().join(".signed-out").exists());
        }

        #[tokio::test]
        async fn a_codex_cli_ignoring_its_home_is_never_signed_out() {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("auth.json"), "{}").unwrap();
            let exe = fake_codex(bin.path(), true);
            let error = sign_out_folder(CodingAgentKind::Codex, &exe, home.path(), "Codex (Lab)")
                .await
                .unwrap_err();
            assert!(matches!(error, AccountError::FolderUnproven(_)));
            assert!(!calls(bin.path()).contains("logout"));
            assert!(home.path().join("auth.json").exists());
            assert!(!home.path().join(".signed-out").exists());
        }

        #[tokio::test]
        async fn a_codex_folder_with_no_sign_in_runs_nothing() {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            let exe = fake_codex(bin.path(), false);
            let outcome = sign_out_folder(CodingAgentKind::Codex, &exe, home.path(), "Codex (Lab)")
                .await
                .unwrap();
            assert_eq!(outcome, SignOutOutcome::WasNotSignedIn);
            assert_eq!(calls(bin.path()), "");
        }

        #[tokio::test]
        async fn a_claude_account_folder_reads_its_address_plan_and_folder() {
            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("signed-in"), "").unwrap();
            let exe = fake_claude(bin.path(), None);
            let reading = discovery::probe_claude_account(&exe, home.path()).await;
            assert_eq!(
                reading.auth,
                AuthState::SignedInSubscription {
                    plan: Some("max".into()),
                    account: Some("ada@example.com".into())
                }
            );
            let elsewhere = tempfile::tempdir().unwrap();
            let exe = fake_claude(bin.path(), Some(elsewhere.path()));
            let reading = discovery::probe_claude_account(&exe, home.path()).await;
            assert_eq!(
                reading.auth,
                AuthState::Indeterminate {
                    detail: discovery::OTHER_FOLDER.into()
                }
            );
        }

        /// Formatted tracing output, for a test that reads what was logged.
        #[derive(Clone, Default)]
        struct CapturedLogs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

        impl std::io::Write for CapturedLogs {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLogs {
            type Writer = CapturedLogs;
            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        /// A probe, a probe of a folder the CLI does not read, and a sign-out each log at
        /// most a state word: never the account's address.
        #[tokio::test]
        async fn probes_log_no_address() {
            let logs = CapturedLogs::default();
            let subscriber = tracing_subscriber::fmt()
                .with_writer(logs.clone())
                .with_max_level(tracing::Level::TRACE)
                .with_ansi(false)
                .finish();
            let _guard = tracing::subscriber::set_default(subscriber);
            // The instrument: a line logged here must be read back below.
            tracing::debug!("probes_log_no_address starts");

            let bin = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            std::fs::write(home.path().join("signed-in"), "").unwrap();
            let exe = fake_claude(bin.path(), None);
            let reading = discovery::probe_claude_account(&exe, home.path()).await;
            assert!(reading.auth.is_subscription());
            // A CLI that reads another folder, in its own bin folder so `exe` stays the first.
            let elsewhere = tempfile::tempdir().unwrap();
            let other_bin = tempfile::tempdir().unwrap();
            let other = fake_claude(other_bin.path(), Some(elsewhere.path()));
            let _ = discovery::probe_claude_account(&other, home.path()).await;
            let outcome = sign_out_folder(
                CodingAgentKind::ClaudeCode,
                &exe,
                home.path(),
                "Claude Code (Lab)",
            )
            .await
            .unwrap();
            assert_eq!(outcome, SignOutOutcome::SignedOut);

            let text = String::from_utf8_lossy(&logs.0.lock().unwrap()).to_string();
            assert!(text.contains("probes_log_no_address starts"), "{text}");
            assert!(!text.contains("ada@example.com"), "{text}");
            assert!(!text.contains("@example.com"), "{text}");
        }
    }
}
