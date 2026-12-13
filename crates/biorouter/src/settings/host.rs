//! The settings host: one change call end to end (agent-settings design, "`settings__change`",
//! "The card", "Undo and the journal", "Live propagation").
//!
//! [`SettingsHost::set`] takes a chat's changes (1 to 10), validates each against the registry,
//! reads its live value, asks [`tier_for`] how it may happen, applies the direct ones with
//! [`Standing::Agent`], raises one card for every change that needs approval and applies those
//! with the person's standing on an allow, journals what applied, and publishes one catalog
//! event for the whole call. [`SettingsHost::undo`] reverts one journaled change of the calling
//! chat with the tier recomputed from live values, and [`SettingsHost::history`] lists the
//! calling chat's own changes.
//!
//! The host holds the daemon-owned stores itself (`config.yaml`, capability defaults,
//! `permission.yaml`, the calling chat's own state) and reaches the records other services own
//! through [`RecordStore`]s the daemon registers, behind each service's own gate. A window-owned
//! or main-owned setting goes through the daemon's [`WindowChannel`] instead: the app's windows
//! apply it with the owner's own function and answer, and the journal records what a window
//! reported (S4). Nothing here offers a tool to a model: the settings capability (S5) calls this
//! host, and so does the tool row's Undo route.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::appliers::{self, same, shown_text, ConfigGate, CoreConfigGate};
use super::approval::{self, CardChange, ReachCounts};
use super::effective::{effective, shown, stored, Effective, Source};
use super::journal::{new_change_id, Journal, JournalEntry, UndoClaim};
use super::policy::{
    tier_for, Decision, Process, StoreSet, DESKTOP_APP_CHANGE, DESKTOP_APP_SETTING,
};
use super::registry::{
    registry, Entry, Lock, Registry, Scope, Store, Surface, Tier, ValueType, UNLIMITED,
};
use super::render::{unknown_id, values_text};
use super::standing::{Approved, PersonApproved, Standing};
use super::unregistered;
use super::window::{self, answer_text, WindowAnswer, WindowChannel, NO_WINDOW};
use crate::agents::usage_limit::{self, ChatLimitOverride};
use crate::catalog::{CatalogChangeReason, CatalogEvents, CatalogExtensionChange, SettingDelta};
use crate::config::permission::PermissionManager;
use crate::config::{BioRouterMode, Config};
use crate::session::{SessionManager, SessionType};

/// The most changes one call may carry.
pub const MAX_CHANGES: usize = 10;
/// The registry id of the approval mode, which also moves the calling chat (decision O-4).
pub const APPROVAL_MODE: &str = "approvals.mode";

/// A record another service owns (`privacy_master_switch`, `usage`, `dictionary`, ...), reached
/// through the function its own door calls, with that door's gate.
#[async_trait]
pub trait RecordStore: Send + Sync {
    /// The field `entry` names, as Settings shows it.
    async fn read(&self, entry: &Entry) -> Result<Value, String>;
    /// Write it. Refuses with the door's own sentence when `standing` does not pass its gate.
    async fn write(&self, entry: &Entry, value: &Value, standing: Standing) -> Result<(), String>;
    /// Whether this record's own door, asked now, would refuse the chat's own standing
    /// ([`Standing::Agent`]) the move from `from` to `to`. When it would, the tier rule asks a
    /// card for a move its registry rule calls direct ([`Process::door_asks_person`]), so the
    /// chat is never weaker than the door and never offered a direct change the door refuses.
    /// Asked before the decision, so it reads the door's state, never a value.
    async fn door_asks_person(&self, _entry: &Entry, _from: &Value, _to: &Value) -> bool {
        false
    }
}

/// The calling chat's own state (`this_chat.*`).
#[async_trait]
pub trait ChatStore: Send + Sync {
    async fn read(&self, session_id: &str, entry: &Entry) -> Result<Value, String>;
    async fn write(
        &self,
        session_id: &str,
        entry: &Entry,
        value: &Value,
        standing: Standing,
    ) -> Result<(), String>;
}

/// What the daemon knows that the core does not: the unattended work a change reaches, the
/// live agent of a chat, the administrator's locks.
#[async_trait]
pub trait Surroundings: Send + Sync {
    /// The counts a card names.
    async fn reach_counts(&self) -> ReachCounts {
        ReachCounts::default()
    }
    /// The approval mode changed: the calling chat follows it at once (decision O-4). Other
    /// open chats keep theirs.
    async fn set_chat_mode(&self, _session_id: &str, _mode: BioRouterMode) {}
    /// Whether an administrator's lock holds an entry (for a keyed family, this key).
    fn locked(&self, lock: Lock, key: Option<&str>) -> bool {
        managed_lock(lock, key)
    }
}

/// The administrator's locks as the managed policy file states them now.
pub fn managed_lock(lock: Lock, key: Option<&str>) -> bool {
    let policy = crate::managed::ManagedPolicy::load();
    match lock {
        Lock::ManagedPermissions => key.is_some_and(|tool| policy.permission_for(tool).is_some()),
        Lock::ManagedDictation => policy.dictation().managed,
        Lock::HostManaged => false,
        // The managed policy's `allow_project_hooks` wins over the person's switch whichever
        // way it points.
        Lock::ManagedHooks => policy.project_hooks_override().is_some(),
    }
}

/// The surroundings of a host with no daemon around it.
pub struct NoSurroundings;

impl Surroundings for NoSurroundings {}

/// The chat state a daemon keeps on the session row: this chat's auto-compaction and usage
/// limit, written by the functions the composer's controls call.
pub struct SessionChatStore {
    sessions: Arc<SessionManager>,
}

impl SessionChatStore {
    pub fn new(sessions: Arc<SessionManager>) -> Self {
        Self { sessions }
    }

    async fn chat(&self, session_id: &str) -> Result<crate::session::Session, String> {
        self.sessions
            .get_session(session_id, false)
            .await
            .map_err(|_| "There is no such chat.".to_string())
    }
}

#[async_trait]
impl ChatStore for SessionChatStore {
    async fn read(&self, session_id: &str, entry: &Entry) -> Result<Value, String> {
        let Store::Chat { field } = &entry.store else {
            return Err("That setting is not kept on the chat.".into());
        };
        match field.as_str() {
            "auto_compact_threshold" => {
                let chat = self.chat(session_id).await?;
                Ok(crate::context_mgmt::chat_auto_compact_threshold(&chat)
                    .map(|fraction| shown(entry, Value::from(fraction)))
                    .unwrap_or(Value::Null))
            }
            "usage_limit" => {
                let stored = usage_limit::for_session(&self.sessions, session_id)
                    .await
                    .map_err(|_| "This chat's usage limit could not be read.".to_string())?;
                Ok(limit_value(stored))
            }
            _ => Err("That setting is not kept on the chat.".into()),
        }
    }

    async fn write(
        &self,
        session_id: &str,
        entry: &Entry,
        value: &Value,
        standing: Standing,
    ) -> Result<(), String> {
        let Store::Chat { field } = &entry.store else {
            return Err("That setting is not kept on the chat.".into());
        };
        let chat = self.chat(session_id).await?;
        if chat.session_type == SessionType::SubAgent {
            return Err(format!(
                "{} can't be set on a subagent's chat; nothing changed.",
                entry.label
            ));
        }
        match field.as_str() {
            "auto_compact_threshold" => {
                let threshold = match stored(entry, value.clone()) {
                    Value::Null => None,
                    other => Some(
                        other
                            .as_f64()
                            .ok_or_else(|| format!("{} takes a percent.", entry.label))?,
                    ),
                };
                let incarnation = self
                    .sessions
                    .session_incarnation(session_id)
                    .await
                    .ok()
                    .flatten()
                    .ok_or_else(|| "There is no such chat.".to_string())?;
                let written = crate::context_mgmt::set_chat_auto_compact_threshold(
                    &self.sessions,
                    session_id,
                    incarnation,
                    threshold,
                )
                .await
                .map_err(|error| format!("{error}; nothing changed."))?;
                if !written {
                    return Err("The chat changed while this was saved; nothing changed.".into());
                }
                Ok(())
            }
            "usage_limit" => {
                // Its door asks the person both ways; so does this.
                if !standing.is_person() {
                    return Err(format!(
                        "{} needs your approval; nothing changed.",
                        entry.label
                    ));
                }
                let limit = appliers::chat_usage_limit(entry, value)?;
                match usage_limit::set_for_session(&self.sessions, session_id, limit).await {
                    Ok(true) => Ok(()),
                    Ok(false) => Err("There is no such chat.".into()),
                    Err(error) => Err(format!("{error}; nothing changed.")),
                }
            }
            _ => Err("That setting is not kept on the chat.".into()),
        }
    }
}

/// A chat's stored limit as the `limit` type shows it, whole: every unit that is set, and
/// [`UNLIMITED`] for the chat's explicit no limit, each a value [`appliers::chat_usage_limit`]
/// writes back as it was. So a card names everything a change removes, and Undo puts back
/// exactly what was there.
fn limit_value(stored: Option<ChatLimitOverride>) -> Value {
    match stored.map(ChatLimitOverride::normalized) {
        None => Value::Null,
        Some(ChatLimitOverride::Unlimited) => Value::from(UNLIMITED),
        Some(ChatLimitOverride::Limit {
            max_tokens,
            max_usd,
        }) => {
            // `normalized` keeps a `Limit` only with at least one unit set.
            let mut shown = serde_json::Map::new();
            if let Some(usd) = max_usd {
                shown.insert("dollars".into(), Value::from(usd));
            }
            if let Some(tokens) = max_tokens {
                shown.insert("tokens".into(), Value::from(tokens));
            }
            Value::Object(shown)
        }
    }
}

/// One change a chat asks for: a registry id (`id[key]` for one key of a keyed family) and a
/// value as Settings shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeAsked {
    pub id: String,
    pub value: Value,
}

/// What a call did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SetOutcome {
    /// What the model reads, one line per change.
    pub text: String,
    /// The changes that applied, in the order they did, for the tool row's Undo.
    pub applied: Vec<JournalEntry>,
}

/// Who asks for an Undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoBy {
    /// The chat that made the change asks (`settings__change undo`): the model's standing, so
    /// a reverse that needs approval raises its card.
    Chat,
    /// The person clicked Undo on the tool row, with the user-action proof: the click is the
    /// approval, so a direct or card reverse applies without a card. The route mints the
    /// token only after `auth::user_action_proof` answered `Proven`.
    ToolRow(PersonApproved),
    /// The tool row on a keyless served page: only a direct reverse.
    ToolRowWithoutProof,
}

/// What an Undo did.
#[derive(Debug, Clone, PartialEq)]
pub struct UndoOutcome {
    /// "Undone: Approval mode is back to Manual"; the route appends it to the chat.
    pub note: String,
    pub entry: JournalEntry,
}

/// One change that passed `SettingsHost::validate`.
struct Validated {
    entry: &'static Entry,
    /// The key, for a keyed family.
    key: Option<String>,
    /// The value asked for, in its canonical form ([`ValueType::normalize`]); the default for a
    /// reset.
    value: Value,
    /// A reset of a `config.yaml` setting: the key is removed, so the setting follows its
    /// default (and a later change of the default), rather than holding today's default.
    reset: bool,
}

/// One parsed, validated change.
struct Planned<'r> {
    entry: &'r Entry,
    key: Option<String>,
    from: Value,
    to: Value,
    decision: Decision,
    /// A `config.yaml` reset: the key is removed rather than written ([`Validated::reset`]).
    reset: bool,
    /// A reset whose key `config.yaml` holds at the default's value: nothing moves, but the
    /// key is still removed, so the setting follows a later change of its default.
    removes_key: bool,
    /// Why the call made this change without naming it: the other of the menu bar and Dock
    /// icons turned back on, so one of them stays on ([`SettingsHost::keep_one_icon`]).
    because: Option<&'static str>,
}

/// The settings host every door shares: the daemon's (with its records), and in-process CLI
/// hosts (core stores only).
pub struct SettingsHost {
    registry: &'static Registry,
    config: &'static Config,
    permissions: Arc<PermissionManager>,
    journal: Arc<Journal>,
    catalog: Arc<CatalogEvents>,
    stores: StoreSet,
    cards: bool,
    os_auth: bool,
    acp: bool,
    gate: Arc<dyn ConfigGate>,
    records: BTreeMap<String, Arc<dyn RecordStore>>,
    chats: Option<Arc<dyn ChatStore>>,
    surroundings: Arc<dyn Surroundings>,
    /// The app's windows, for window-owned and main-owned settings.
    windows: Option<Arc<WindowChannel>>,
    /// A `biorouter serve` daemon: the windows are browser pages, with no main process.
    served: bool,
    /// The chats with a settings card open: one at a time per chat.
    open_cards: Mutex<HashSet<String>>,
}

impl SettingsHost {
    /// A host over this process's own stores: `config.yaml`, capability defaults and
    /// `permission.yaml`. Records and chat state are added with [`Self::with_record`] and
    /// [`Self::with_chats`].
    pub fn core() -> Self {
        Self {
            registry: registry(),
            config: Config::global(),
            permissions: PermissionManager::instance(),
            journal: Arc::new(Journal::standard()),
            catalog: CatalogEvents::global().clone(),
            stores: StoreSet {
                chat: false,
                ..StoreSet::core()
            },
            cards: true,
            // The sign-in itself refuses where no prompter exists, before anything is written.
            os_auth: true,
            acp: false,
            gate: Arc::new(CoreConfigGate),
            records: BTreeMap::new(),
            chats: None,
            surroundings: Arc::new(NoSurroundings),
            windows: None,
            served: false,
            open_cards: Mutex::new(HashSet::new()),
        }
    }

    pub fn with_config(mut self, config: &'static Config) -> Self {
        self.config = config;
        self
    }

    pub fn with_permissions(mut self, permissions: Arc<PermissionManager>) -> Self {
        self.permissions = permissions;
        self
    }

    pub fn with_journal(mut self, journal: Arc<Journal>) -> Self {
        self.journal = journal;
        self
    }

    pub fn with_catalog(mut self, catalog: Arc<CatalogEvents>) -> Self {
        self.catalog = catalog;
        self
    }

    /// The gate a `config` write passes: the server's `config_write_refusal`.
    pub fn with_config_gate(mut self, gate: Arc<dyn ConfigGate>) -> Self {
        self.gate = gate;
        self
    }

    /// Whether this host can raise a card at all (a terminal without a person cannot).
    pub fn with_cards(mut self, cards: bool) -> Self {
        self.cards = cards;
        self
    }

    pub fn with_os_auth(mut self, os_auth: bool) -> Self {
        self.os_auth = os_auth;
        self
    }

    /// An ACP host: reads, cosmetic changes and tightening only (decision O-8).
    pub fn with_acp(mut self, acp: bool) -> Self {
        self.acp = acp;
        self
    }

    pub fn with_record(mut self, record: &str, store: Arc<dyn RecordStore>) -> Self {
        self.stores.records.insert(record.to_string());
        self.records.insert(record.to_string(), store);
        self
    }

    /// The two privacy records, whose owners live in this crate: the master switch
    /// (`privacy.tiers`) and the cross-institution mixing policy (`privacy.mixing`), each
    /// written through its owner behind the configuration routes' chain
    /// ([`super::records`]). Over this host's configuration, so call it after
    /// [`Self::with_config`].
    pub fn with_privacy_records(self) -> Self {
        let config = self.config;
        self.with_record(
            super::records::PRIVACY_MASTER_SWITCH,
            Arc::new(super::records::PrivacySwitchRecord::new(config)),
        )
        .with_record(
            super::records::PRIVACY_MIXING,
            Arc::new(super::records::MixingRecord::new(config)),
        )
    }

    pub fn with_chats(mut self, chats: Arc<dyn ChatStore>) -> Self {
        self.stores.chat = true;
        self.chats = Some(chats);
        self
    }

    pub fn with_surroundings(mut self, surroundings: Arc<dyn Surroundings>) -> Self {
        self.surroundings = surroundings;
        self
    }

    /// The app's windows: window-owned settings are delivered through `channel`, and so are
    /// main-owned ones when `main` (a desktop daemon). A `biorouter serve` daemon passes `false`:
    /// its windows are browser pages, so a setting the served page does not show answers "This
    /// is a desktop app setting."
    pub fn with_windows(mut self, channel: Arc<WindowChannel>, main: bool) -> Self {
        self.stores.app_window = true;
        self.stores.main = main;
        self.served = !main;
        self.windows = Some(channel);
        self
    }

    /// The channel to the app's windows, when this host has one.
    pub fn windows(&self) -> Option<&Arc<WindowChannel>> {
        self.windows.as_ref()
    }

    /// The freshest value an open window reported for a window-owned or main-owned setting, and
    /// its age; `None` when no window reported within a minute (`no_window`). A chat-scoped
    /// setting is never reported: a window does not say which chats it has open.
    pub fn window_value(&self, id: &str) -> Option<(Value, Duration)> {
        self.windows.as_ref()?.value(id)
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// The stores this host writes.
    pub fn stores(&self) -> &StoreSet {
        &self.stores
    }

    fn cards_now(&self) -> bool {
        self.cards && crate::pending_user_action::user_proof_available()
    }

    /// Whether a change that needs the person's card can be approved here: this host raises
    /// cards and a person's proof can be obtained. The settings capability offers its change
    /// tool's no-proof description where it cannot.
    pub fn cards_available(&self) -> bool {
        self.cards_now()
    }

    /// Whether this is an ACP host, which takes cosmetic changes and tightening only: its
    /// reads say so (L6).
    pub fn is_acp(&self) -> bool {
        self.acp
    }

    /// `entry`'s value for a chat's read, and where it came from: `config.yaml`, a capability
    /// default and the environment as [`effective`] reads them, and every other store through
    /// its owner ([`Self::read`]). A store this host cannot read says so, a window-owned value
    /// no window reported in the last minute says `no_window`, and a `biorouter serve` daemon
    /// says a setting only the desktop app holds is the desktop app's.
    pub async fn effective_of(&self, session_id: &str, entry: &Entry) -> Effective {
        match &entry.store {
            Store::Config { .. }
            | Store::ExtensionDefault { .. }
            | Store::Env { .. }
            | Store::Pointer { .. }
            | Store::Action => effective(entry, self.config),
            // A keyed family is read one key at a time ([`Self::key_levels`]).
            Store::Permission { .. } => Effective::of(None, Source::NotReadHere),
            Store::AppWindow { .. } | Store::Main { .. } => match self.window_read(entry) {
                // A chat's own window value is held by the window that has the chat open.
                Ok(_) if entry.scope == Scope::Chat => Effective::of(None, Source::ChatWindow),
                Ok(value) => Effective::of(Some(value), Source::Window),
                Err(text) if text == DESKTOP_APP_SETTING => Effective::of(None, Source::DesktopApp),
                Err(text) if text == NO_WINDOW => Effective::of(None, Source::NoWindow),
                Err(_) => Effective::of(None, Source::NotReadHere),
            },
            Store::Record { .. } | Store::Chat { .. } => {
                match self.read(session_id, entry, None).await {
                    Ok(value) => Effective::of(Some(value), Source::Stored),
                    Err(_) => Effective::of(None, Source::NotReadHere),
                }
            }
        }
    }

    /// The level each of `keys` holds in a keyed family, `None` where it is unset or not read
    /// here.
    pub async fn key_levels(
        &self,
        session_id: &str,
        entry: &Entry,
        keys: &[String],
    ) -> Vec<(String, Option<String>)> {
        let mut levels = Vec::with_capacity(keys.len());
        for key in keys {
            let level = match self.read(session_id, entry, Some(key)).await {
                Ok(Value::String(level)) => Some(level),
                _ => None,
            };
            levels.push((key.clone(), level));
        }
        levels
    }

    /// The approval mode new chats start in, for a tool permission that is unset.
    fn mode_in_force(&self) -> BioRouterMode {
        self.registry
            .entry(APPROVAL_MODE)
            .and_then(|entry| effective(entry, self.config).value)
            .and_then(|value| value.as_str()?.parse().ok())
            .unwrap_or(BioRouterMode::Auto)
    }

    async fn decide(
        &self,
        entry: &Entry,
        key: Option<&str>,
        from: &Value,
        to: &Value,
        offered_tool: &(dyn Fn(&str) -> bool + Sync),
    ) -> Decision {
        self.decide_with_cards(entry, key, from, to, offered_tool, self.cards_now())
            .await
    }

    /// [`Self::decide`] with `cards` saying whether a card tier can be met here. The tool
    /// row's Undo passes `true`: there the person's click is the approval, or, on a page that
    /// cannot prove a click, the card tier is refused with the row's own sentence.
    async fn decide_with_cards(
        &self,
        entry: &Entry,
        key: Option<&str>,
        from: &Value,
        to: &Value,
        offered_tool: &(dyn Fn(&str) -> bool + Sync),
        cards: bool,
    ) -> Decision {
        let door_asks_person = match &entry.store {
            Store::Record { record, .. } => match self.records.get(record) {
                Some(store) => store.door_asks_person(entry, from, to).await,
                None => false,
            },
            _ => false,
        };
        let shadow = |key: &str| Config::env_shadow(key);
        let surroundings = self.surroundings.clone();
        let locked = move |lock: Lock, key: Option<&str>| surroundings.locked(lock, key);
        let process = Process {
            stores: &self.stores,
            cards,
            os_auth: self.os_auth,
            acp: self.acp,
            mode: self.mode_in_force(),
            offered_tool,
            shadow: &shadow,
            locked: &locked,
            door_asks_person,
            served: self.served,
        };
        tier_for(self.registry, entry, key, from, to, &process)
    }

    /// The live value of `entry` (one key of it), as Settings shows it. `Null` is unset.
    pub async fn read(
        &self,
        session_id: &str,
        entry: &Entry,
        key: Option<&str>,
    ) -> Result<Value, String> {
        match &entry.store {
            Store::Config { .. } => Ok(appliers::config_value(entry, self.config)),
            Store::ExtensionDefault { .. } => {
                Ok(appliers::extension_default_value(entry, self.config))
            }
            Store::Permission { family } => Ok(appliers::permission_value(
                &self.permissions,
                *family,
                key.unwrap_or_default(),
            )),
            Store::Record { record, .. } => match self.records.get(record) {
                Some(store) => store.read(entry).await,
                None => Err("That setting is not read here.".into()),
            },
            Store::Chat { .. } => match &self.chats {
                Some(chats) => chats.read(session_id, entry).await,
                None => Err("That setting is not read here.".into()),
            },
            Store::AppWindow { .. } | Store::Main { .. } => self.window_read(entry),
            _ => Err("That setting is not read here.".into()),
        }
    }

    /// A window-owned or main-owned value, from the freshest window snapshot: [`NO_WINDOW`] when
    /// no window reported within a minute, so a change answers before any card is raised. A
    /// chat-scoped one reads unset while a window is open; the window that has the chat open
    /// checks its own value.
    fn window_read(&self, entry: &Entry) -> Result<Value, String> {
        let Some(windows) = &self.windows else {
            return Err("That setting is not read here.".into());
        };
        // A served page never reports a setting it does not show: say where it lives instead of
        // waiting on a window that will never answer for it.
        if self.served && !entry.surfaces.contains(&Surface::Served) {
            return Err(DESKTOP_APP_SETTING.into());
        }
        if entry.scope == Scope::Chat {
            return if windows.has_fresh_window() {
                Ok(Value::Null)
            } else {
                Err(NO_WINDOW.into())
            };
        }
        windows
            .value(&entry.id)
            .map(|(value, _)| value)
            .ok_or_else(|| NO_WINDOW.into())
    }

    /// Write one change through its owner's applier.
    async fn write(
        &self,
        session_id: &str,
        planned: &Planned<'_>,
        to: &Value,
        standing: Standing,
    ) -> Result<Option<CatalogExtensionChange>, String> {
        let entry = planned.entry;
        match &entry.store {
            // A reset removes the key (`apply_config` deletes on `null`, then checks the
            // default reads back).
            Store::Config { .. } => appliers::apply_config(
                entry,
                self.config,
                self.gate.as_ref(),
                standing,
                &planned.from,
                if planned.reset { &Value::Null } else { to },
                &self.catalog,
            )
            .await
            .map(|()| None),
            Store::ExtensionDefault { .. } => appliers::apply_extension_default(
                entry,
                self.config,
                standing,
                &planned.from,
                to,
                &self.catalog,
            ),
            Store::Permission { .. } => appliers::apply_permission(
                entry,
                &self.permissions,
                planned.key.as_deref().unwrap_or_default(),
                &planned.from,
                to,
            )
            .map(|()| None),
            Store::Record { record, .. } => {
                let store = self
                    .records
                    .get(record)
                    .ok_or_else(|| "That setting is not written here.".to_string())?;
                let now = store.read(entry).await?;
                if !same(&now, &planned.from) {
                    return Err(appliers::moved(entry, &now));
                }
                store.write(entry, to, standing).await?;
                if !same(&store.read(entry).await?, to) {
                    return Err(appliers::unmoved(entry));
                }
                Ok(None)
            }
            Store::Chat { .. } => {
                let chats = self
                    .chats
                    .as_ref()
                    .ok_or_else(|| "That setting is not written here.".to_string())?;
                let now = chats.read(session_id, entry).await?;
                if !same(&now, &planned.from) {
                    return Err(appliers::moved(entry, &now));
                }
                chats.write(session_id, entry, to, standing).await?;
                if !same(&chats.read(session_id, entry).await?, to) {
                    return Err(appliers::unmoved(entry));
                }
                Ok(None)
            }
            _ => Err("That setting is not written here.".into()),
        }
    }

    /// Parse `id` or `id[key]` against the registry.
    fn address(&self, asked: &str) -> Result<(&'static Entry, Option<String>), String> {
        static KEY: OnceLock<Regex> = OnceLock::new();
        let (id, key) = match asked.split_once('[') {
            Some((id, rest)) => match rest.strip_suffix(']') {
                Some(key) => (id, Some(key)),
                None => return Err(unknown_id(self.registry, asked)),
            },
            None => (asked, None),
        };
        // A key the registry leaves out on purpose (`OLLAMA_HOST`) says why and where it is
        // changed, as a read of it does (L5).
        let entry = self.registry.entry(id).ok_or_else(|| {
            unregistered::answer(id).unwrap_or_else(|| unknown_id(self.registry, id))
        })?;
        let keyed = matches!(entry.value_type, Some(ValueType::Keyed { .. }));
        match (keyed, key) {
            (true, Some(key)) => {
                let pattern =
                    KEY.get_or_init(|| Regex::new(Entry::KEY_PATTERN).expect("the key pattern"));
                if !pattern.is_match(key) || key.len() > 128 {
                    return Err(format!(
                        "{} takes a tool name such as developer__shell.",
                        entry.label
                    ));
                }
                Ok((entry, Some(key.to_string())))
            }
            // A family asked for with no key is often "every tool", which only the mode sets
            // (preview 6, E11 and E18), so the refusal names it.
            (true, None) => Err(format!(
                "{} is set one tool at a time: {}[developer__shell]. For every tool at once, set {}.",
                entry.label,
                entry.id,
                super::search::EVERY_TOOL_SETTING
            )),
            (false, Some(_)) => Err(format!("{} takes no key.", entry.id)),
            (false, None) => Ok((entry, None)),
        }
    }

    /// Apply a chat's changes. `offered_tool` says whether a tool is offered in the calling
    /// chat (for pointers); `cancel` is the call's Stop.
    pub async fn set(
        &self,
        session_id: &str,
        changes: &[ChangeAsked],
        offered_tool: &(dyn Fn(&str) -> bool + Sync),
        cancel: Option<&CancellationToken>,
    ) -> SetOutcome {
        self.change_all(session_id, changes, false, offered_tool, cancel)
            .await
    }

    /// Reset a chat's settings, each `changes` value the one its reset leaves (the default, or
    /// unset for a keyed family): a `config.yaml` setting has its key removed, whatever value
    /// the file held, so it follows its default from then on.
    pub async fn reset(
        &self,
        session_id: &str,
        changes: &[ChangeAsked],
        offered_tool: &(dyn Fn(&str) -> bool + Sync),
        cancel: Option<&CancellationToken>,
    ) -> SetOutcome {
        self.change_all(session_id, changes, true, offered_tool, cancel)
            .await
    }

    /// The tier one change gets through this host's own steps (validate, read, decide), for a
    /// test that asks what a whole call would decide without applying it.
    #[cfg(test)]
    pub(crate) async fn decided(
        &self,
        session_id: &str,
        change: &ChangeAsked,
    ) -> Result<Tier, String> {
        let parsed = self.validate(std::slice::from_ref(change), false)?;
        let mut lines = Vec::new();
        let plans = self
            .plan_all(session_id, parsed, &|_| false, &mut lines)
            .await;
        plans
            .into_iter()
            .next()
            .map(|plan| plan.decision.tier)
            .ok_or_else(|| lines.join("\n"))
    }

    async fn change_all(
        &self,
        session_id: &str,
        changes: &[ChangeAsked],
        resetting: bool,
        offered_tool: &(dyn Fn(&str) -> bool + Sync),
        cancel: Option<&CancellationToken>,
    ) -> SetOutcome {
        let parsed = match self.validate(changes, resetting) {
            Ok(parsed) => parsed,
            Err(text) => {
                return SetOutcome {
                    text,
                    applied: Vec::new(),
                }
            }
        };
        let mut done = Progress::default();
        let mut plans = self
            .plan_all(session_id, parsed, offered_tool, &mut done.lines)
            .await;
        self.keep_one_icon(session_id, &mut plans, offered_tool, &mut done.lines)
            .await;
        let (direct, carded) = sort_plans(plans, &mut done.lines);
        let (direct_windows, direct): (Vec<_>, Vec<_>) =
            direct.into_iter().partition(|plan| is_window(plan.entry));

        self.apply_all(
            session_id,
            &direct,
            Standing::Agent,
            Approved::None,
            &mut done,
        )
        .await;
        // Phase one: the direct window changes, as one event, before any card is raised.
        self.deliver_all(
            session_id,
            &direct_windows,
            Approved::None,
            false,
            cancel,
            &mut done,
        )
        .await;
        if !carded.is_empty() {
            match self.with_card(session_id, &carded, cancel).await {
                Ok(standing) => {
                    let approved = if carded
                        .iter()
                        .any(|plan| plan.decision.tier == Tier::CardAndOsAuth)
                    {
                        Approved::CardAndOsAuth
                    } else {
                        Approved::Card
                    };
                    let (carded_windows, carded): (Vec<_>, Vec<_>) =
                        carded.into_iter().partition(|plan| is_window(plan.entry));
                    self.apply_all(session_id, &carded, standing, approved, &mut done)
                        .await;
                    // Phase two: the approved window changes, each expecting the value the
                    // card showed.
                    self.deliver_all(
                        session_id,
                        &carded_windows,
                        approved,
                        true,
                        cancel,
                        &mut done,
                    )
                    .await;
                }
                Err(refusal) => {
                    let names: Vec<String> = carded.iter().map(label_of).collect();
                    done.lines.push(format!(
                        "Not applied ({}): {refusal}{}",
                        names.join(", "),
                        self.where_changed(&carded)
                    ));
                }
            }
        }

        self.finish(session_id, &done.applied, done.rows).await;
        if let Some(mode) = done.mode_moved {
            self.surroundings.set_chat_mode(session_id, mode).await;
        }
        SetOutcome {
            text: done.lines.join("\n"),
            applied: done.applied,
        }
    }

    /// Read each validated change's live value and decide its tier against it: every tier is
    /// decided against the value read at the start of the call. A change whose value cannot be
    /// read here answers with a line in `lines` and is not planned.
    async fn plan_all(
        &self,
        session_id: &str,
        parsed: Vec<Validated>,
        offered_tool: &(dyn Fn(&str) -> bool + Sync),
        lines: &mut Vec<String>,
    ) -> Vec<Planned<'static>> {
        let mut plans = Vec::with_capacity(parsed.len());
        for Validated {
            entry,
            key,
            value: to,
            reset,
        } in parsed
        {
            let from = match self.read(session_id, entry, key.as_deref()).await {
                Ok(value) => value,
                Err(_) if !self.stores.writes(&entry.store) => Value::Null,
                Err(refusal) => {
                    lines.push(format!("{}: {refusal}", entry.label));
                    continue;
                }
            };
            let decision = self
                .decide(entry, key.as_deref(), &from, &to, offered_tool)
                .await;
            let removes_key = reset
                && same(&from, &to)
                && match &entry.store {
                    Store::Config { key } => self
                        .config
                        .all_values()
                        .is_ok_and(|values| values.contains_key(key)),
                    _ => false,
                };
            plans.push(Planned {
                entry,
                key,
                from,
                to,
                decision,
                reset,
                removes_key,
                because: None,
            });
        }
        plans
    }

    /// Validate every change of a call before anything applies: 1 to [`MAX_CHANGES`] of them,
    /// each a known id (with a key for a keyed family), asked for once, held where this host
    /// runs, with a value its entry takes and its store can hold. A value is taken in any
    /// spelling the search, describe and refusal lines show (`"off"`, `"Automatic"`,
    /// `"$200"`) and kept in its canonical form from here on. `resetting` makes every
    /// `config.yaml` setting a reset. `Err` is the whole answer, ending "Nothing changed."
    fn validate(&self, changes: &[ChangeAsked], resetting: bool) -> Result<Vec<Validated>, String> {
        if changes.is_empty() || changes.len() > MAX_CHANGES {
            return Err(format!("Send 1 to {MAX_CHANGES} changes; nothing changed."));
        }
        let mut seen = BTreeSet::new();
        let mut addressed = Vec::with_capacity(changes.len());
        // A served daemon answers a setting only the desktop app holds before any value of the
        // call is judged: no value would make it apply here (SV-2), and a bad value elsewhere
        // in the call must not hide where it is changed.
        let mut desktop_only = Vec::new();
        for change in changes {
            let (entry, key) = self
                .address(&change.id)
                .map_err(|refusal| format!("{refusal} Nothing changed."))?;
            let address = match &key {
                Some(key) => format!("{}[{key}]", entry.id),
                None => entry.id.clone(),
            };
            if !seen.insert(address.clone()) {
                return Err(format!("{address} is asked for twice; nothing changed."));
            }
            if self.desktop_app_only(entry) {
                desktop_only.push(format!("{}: {DESKTOP_APP_CHANGE}", entry.label));
                continue;
            }
            addressed.push((entry, key, change));
        }
        if !desktop_only.is_empty() {
            desktop_only.push("Nothing changed.".into());
            return Err(desktop_only.join("\n"));
        }
        let mut parsed = Vec::with_capacity(addressed.len());
        for (entry, key, change) in addressed {
            let mut value = match &entry.value_type {
                Some(value_type) => value_type.normalize(&change.value),
                None => change.value.clone(),
            };
            // A reset of a `config.yaml` setting removes the key, so the setting follows its
            // default; so does `null` for one that takes no `null` of its own.
            let config = matches!(entry.store, Store::Config { .. }) && !entry.is_keyed();
            let reset = config
                && entry
                    .default
                    .as_ref()
                    .is_some_and(|default| !default.is_null())
                && (resetting
                    || (value.is_null()
                        && entry
                            .value_type
                            .as_ref()
                            .is_some_and(|value_type| !value_type.accepts(&Value::Null))));
            if reset {
                value = entry.default.clone().unwrap_or(Value::Null);
            }
            // A reset of one key of a keyed family clears that key, so the tool follows its
            // mode again; the plan's tier decides whether that waits for a card (preview 5).
            let clears_key = resetting && entry.is_keyed() && value.is_null();
            if let Some(value_type) = &entry.value_type {
                if !clears_key && !value_type.accepts(&value) {
                    let takes = values_text(entry)
                        .map(|values| format!(" It takes {values}."))
                        .unwrap_or_default();
                    return Err(format!(
                        "That is not a value {} takes.{takes} Nothing changed.",
                        entry.label
                    ));
                }
            }
            if let Some(refusal) = appliers::store_refusal(entry, &value) {
                return Err(format!("{refusal} Nothing changed."));
            }
            parsed.push(Validated {
                entry,
                key,
                value,
                reset,
            });
        }
        Ok(parsed)
    }

    /// " The person can change it in Settings > Chats > Approval mode.": where the settings of a card
    /// that did not apply are changed by hand, so a reply after a Deny names a place that exists
    /// (S5-4) rather than one the model guesses.
    fn where_changed(&self, plans: &[Planned<'_>]) -> String {
        let mut places: Vec<&str> = Vec::new();
        for plan in plans {
            if let Some(place) = self.registry.place_of(plan.entry) {
                if !places.contains(&place) {
                    places.push(place);
                }
            }
        }
        match places.as_slice() {
            [] => String::new(),
            [place] => format!(
                " The person can change {} in {place}.",
                if plans.len() == 1 { "it" } else { "them" }
            ),
            [rest @ .., last] => format!(
                " The person can change them in {} and {last}.",
                rest.join(", ")
            ),
        }
    }

    /// Whether `entry` is held only by the desktop app while this host is a served daemon: its
    /// windows are browser pages, which neither show nor hold it.
    fn desktop_app_only(&self, entry: &Entry) -> bool {
        self.served
            && matches!(entry.store, Store::AppWindow { .. } | Store::Main { .. })
            && !entry.surfaces.contains(&Surface::Served)
    }

    /// One of the menu bar icon and the Dock icon stays on, or the app has no visible handle
    /// (SL-4). A call that hides one while the other is off turns the other back on in the same
    /// delivery, so the result and the history name both values; a call that hides both is
    /// answered with a line and neither moves. The renderer keeps the same rule as a backstop
    /// (`menuBarDock.ts`).
    async fn keep_one_icon<'r>(
        &self,
        session_id: &str,
        plans: &mut Vec<Planned<'r>>,
        offered_tool: &(dyn Fn(&str) -> bool + Sync),
        lines: &mut Vec<String>,
    ) {
        // The plan that hides `id`, where this host could make the change at all.
        let hiding = |plans: &[Planned<'_>], id: &str| {
            plans
                .iter()
                .find(|plan| {
                    plan.entry.id == id
                        && plan.to == Value::Bool(false)
                        && plan.from != Value::Bool(false)
                        && hiding_needs_the_other(id)
                        && matches!(
                            plan.decision.tier,
                            Tier::Direct | Tier::Card | Tier::CardAndOsAuth
                        )
                })
                .map(|plan| plan.decision.clone())
        };
        let names = |plans: &[Planned<'_>], id: &str| plans.iter().any(|plan| plan.entry.id == id);
        if names(plans, MENU_BAR_ICON)
            && names(plans, DOCK_ICON)
            && plans
                .iter()
                .filter(|plan| plan.entry.id == MENU_BAR_ICON || plan.entry.id == DOCK_ICON)
                .all(|plan| plan.to == Value::Bool(false))
        {
            plans.retain(|plan| plan.entry.id != MENU_BAR_ICON && plan.entry.id != DOCK_ICON);
            lines.push(format!("{BOTH_ICONS_OFF} Nothing changed for either."));
            return;
        }
        for (hidden, other) in [(DOCK_ICON, MENU_BAR_ICON), (MENU_BAR_ICON, DOCK_ICON)] {
            let Some(leader) = hiding(plans, hidden) else {
                continue;
            };
            if names(plans, other) {
                continue;
            }
            let Some(entry) = self.registry.entry(other) else {
                continue;
            };
            // Only a value a window reported decides; without one the renderer's rule stands.
            if self.read(session_id, entry, None).await != Ok(Value::Bool(false)) {
                continue;
            }
            let (from, to) = (Value::Bool(false), Value::Bool(true));
            // The other icon goes with the hide: on its card, or not at all. Its own tier only
            // decides when it asks more than the hide does.
            let own = self.decide(entry, None, &from, &to, offered_tool).await;
            let decision = if own.tier == Tier::Direct {
                leader
            } else {
                own
            };
            plans.push(Planned {
                entry,
                key: None,
                from,
                to,
                decision,
                reset: false,
                removes_key: false,
                because: Some(ONE_ICON_STAYS_ON),
            });
        }
    }

    /// Apply `plans` with one standing, recording each applied change and each refusal in
    /// `done`.
    async fn apply_all(
        &self,
        session_id: &str,
        plans: &[Planned<'_>],
        standing: Standing,
        approved: Approved,
        done: &mut Progress,
    ) {
        for plan in plans {
            match self.apply_one(session_id, plan, standing, approved).await {
                Ok((journal, row)) => {
                    done.lines.push(applied_line(plan, &journal));
                    done.rows.extend(row);
                    done.mode_moved = done.mode_moved.or(mode_of(plan));
                    done.applied.push(journal);
                }
                Err(refusal) => done.lines.push(format!("{}: {refusal}", label_of(plan))),
            }
        }
    }

    /// Deliver one phase's window-owned and main-owned changes to the windows as one event, and
    /// journal what a window applied, with the value that window held before. `after_card`
    /// makes each delta expect the value the card showed, so a window holding another refuses.
    async fn deliver_all(
        &self,
        session_id: &str,
        plans: &[Planned<'_>],
        approved: Approved,
        after_card: bool,
        cancel: Option<&CancellationToken>,
        done: &mut Progress,
    ) {
        if plans.is_empty() {
            return;
        }
        let Some(windows) = &self.windows else {
            for plan in plans {
                done.lines.push(format!(
                    "{}: That setting is not written here.",
                    label_of(plan)
                ));
            }
            return;
        };
        let mut deltas = Vec::with_capacity(plans.len());
        let mut issued = Vec::with_capacity(plans.len());
        for plan in plans {
            let expected =
                (after_card && plan.entry.scope != Scope::Chat).then(|| plan.from.clone());
            match window::window_delta(plan.entry, plan.to.clone(), expected, Some(session_id)) {
                Some(delta) => {
                    issued.push((delta.change_id.clone().unwrap_or_default(), plan));
                    deltas.push(delta);
                }
                None => done.lines.push(format!(
                    "{}: That setting is not written here.",
                    label_of(plan)
                )),
            }
        }
        let answers: HashMap<String, WindowAnswer> =
            windows.deliver(deltas, cancel).await.into_iter().collect();
        let first = done.applied.len();
        let mut companions = Vec::new();
        for (change_id, plan) in issued {
            let answer = answers
                .get(&change_id)
                .cloned()
                .unwrap_or(WindowAnswer::NoWindow);
            match answer {
                WindowAnswer::Applied { before, after } => {
                    let journal = JournalEntry {
                        change_id,
                        at_ms: crate::catalog::server_now_ms(),
                        session_id: session_id.to_string(),
                        setting: plan.entry.id.clone(),
                        key: plan.key.clone(),
                        before,
                        after,
                        tier: plan.decision.tier,
                        approved,
                        undoes: None,
                        follows: None,
                    };
                    done.lines.push(applied_line(plan, &journal));
                    if plan.because == Some(ONE_ICON_STAYS_ON) {
                        companions.push(done.applied.len());
                    }
                    done.applied.push(journal);
                }
                // The window already shows it: the line a daemon store's "already so" reads,
                // and nothing journaled.
                WindowAnswer::Already { value } => done.lines.push(format!(
                    "{} is already {}.",
                    label_of(plan),
                    shown_text(plan.entry, &value)
                )),
                other => done.lines.push(format!(
                    "{}: {}",
                    label_of(plan),
                    answer_text(plan.entry, &other).unwrap_or_default()
                )),
            }
        }
        // An icon turned back on follows the hide that needed it, so one Undo reverts both.
        for index in companions {
            let other = other_icon(&done.applied[index].setting);
            let leader = done.applied[first..]
                .iter()
                .find(|change| change.setting == other)
                .map(|change| change.change_id.clone());
            done.applied[index].follows = leader;
        }
    }

    /// Raise one card for `plans` in `session_id` and wait for the person.
    async fn with_card(
        &self,
        session_id: &str,
        plans: &[Planned<'_>],
        cancel: Option<&CancellationToken>,
    ) -> Result<Standing, String> {
        let _open = OpenCard::claim(&self.open_cards, session_id).ok_or_else(|| {
            "Another settings change in this chat is waiting for your approval; answer it first."
                .to_string()
        })?;
        let counts = if plans.iter().any(|plan| !plan.entry.reaches.is_empty()) {
            self.surroundings.reach_counts().await
        } else {
            ReachCounts::default()
        };
        let changes: Vec<CardChange<'_>> = plans
            .iter()
            .map(|plan| CardChange {
                entry: plan.entry,
                key: plan.key.as_deref(),
                from: &plan.from,
                to: &plan.to,
                tier: plan.decision.tier,
                open_chats_keep: plan.entry.id == APPROVAL_MODE,
            })
            .collect();
        let card = approval::card(&changes, counts)?;
        let approved = approval::approve(&card, session_id, cancel).await?;
        Ok(Standing::PersonApproved(approved))
    }

    async fn apply_one(
        &self,
        session_id: &str,
        plan: &Planned<'_>,
        standing: Standing,
        approved: Approved,
    ) -> Result<(JournalEntry, Option<CatalogExtensionChange>), String> {
        let row = self.write(session_id, plan, &plan.to, standing).await?;
        let journal = JournalEntry {
            change_id: new_change_id(),
            at_ms: crate::catalog::server_now_ms(),
            session_id: session_id.to_string(),
            setting: plan.entry.id.clone(),
            key: plan.key.clone(),
            before: plan.from.clone(),
            after: plan.to.clone(),
            tier: plan.decision.tier,
            approved,
            undoes: None,
            follows: None,
        };
        Ok((journal, row))
    }

    /// Journal what applied and publish the call's one catalog event.
    async fn finish(
        &self,
        session_id: &str,
        applied: &[JournalEntry],
        rows: Vec<CatalogExtensionChange>,
    ) {
        if applied.is_empty() {
            return;
        }
        if let Err(error) = self.journal.append(applied) {
            tracing::warn!(%error, "Could not record a settings change in the journal");
        }
        // A window-owned or main-owned change already reached the windows as its own delta.
        let deltas: Vec<SettingDelta> = applied
            .iter()
            .filter(|change| !self.registry.entry(&change.setting).is_some_and(is_window))
            .map(|change| {
                let mut delta =
                    SettingDelta::daemon(change.address(), Some(change.change_id.clone()));
                if self
                    .registry
                    .entry(&change.setting)
                    .is_some_and(|entry| matches!(entry.store, Store::Chat { .. }))
                {
                    delta.session_id = Some(session_id.to_string());
                }
                delta
            })
            .collect();
        // Each applier already brought the watcher's baseline up to date right after its write,
        // so a card's wait never lets the watcher announce a change a second time. Nothing to
        // say (window changes only) is not an event.
        self.catalog
            .publish_settings(CatalogChangeReason::Settings, rows, deltas, None);
    }

    /// Revert one change the journal holds.
    pub async fn undo(
        &self,
        session_id: &str,
        change_id: &str,
        by: UndoBy,
        cancel: Option<&CancellationToken>,
    ) -> Result<UndoOutcome, String> {
        let entries = self.journal.entries();
        let Some(original) = entries.iter().find(|entry| entry.change_id == change_id) else {
            return Err("There is no settings change with that id.".into());
        };
        if original.session_id != session_id {
            return Err("That change was made in another chat.".into());
        }
        // One Undo per change, across every process that writes the journal: the claim is
        // taken under the journal's file lock against the journal as it is now, and held until
        // the reverse is journaled (or nothing changed), so two racing clicks apply once.
        let _claim = self.journal.claim_undo(change_id)?;
        let entry = self
            .registry
            .entry(&original.setting)
            .ok_or_else(|| "That setting no longer exists.".to_string())?;
        let key = original.key.as_deref();
        // A chat's own window value is checked by the window that has the chat open, against
        // the change's `after`; here only that a window is open at all.
        let live = if is_window(entry) && entry.scope == Scope::Chat {
            self.window_read(entry)?;
            original.after.clone()
        } else {
            self.read(session_id, entry, key).await?
        };
        if !same(&live, &original.after) {
            return Err(format!(
                "It was changed again since (now {}); nothing changed.",
                shown_text(entry, &live)
            ));
        }
        // The tier is recomputed from live values; the journal's own fields never decide.
        let cards = match by {
            UndoBy::Chat => self.cards_now(),
            UndoBy::ToolRow(_) | UndoBy::ToolRowWithoutProof => true,
        };
        let decision = self
            .decide_with_cards(entry, key, &live, &original.before, &|_| false, cards)
            .await;
        let plan = Planned {
            entry,
            key: original.key.clone(),
            from: live,
            to: original.before.clone(),
            decision,
            reset: false,
            removes_key: false,
            because: None,
        };
        self.refuse_hiding_both_icons(session_id, &plan, original)
            .await?;
        let (standing, approved) = self.undo_standing(session_id, &plan, by, cancel).await?;
        let (row, before, after, new_id) = if is_window(entry) {
            let (before, after, new_id) = self
                .deliver_undo(session_id, &plan, &original.after, cancel)
                .await?;
            (None, before, after, new_id)
        } else {
            let row = self.write(session_id, &plan, &plan.to, standing).await?;
            (row, plan.from.clone(), plan.to.clone(), new_change_id())
        };
        let journal = JournalEntry {
            change_id: new_id,
            at_ms: crate::catalog::server_now_ms(),
            session_id: session_id.to_string(),
            setting: entry.id.clone(),
            key: plan.key.clone(),
            before,
            after,
            tier: plan.decision.tier,
            approved,
            undoes: Some(change_id.to_string()),
            follows: None,
        };
        let mut note = format!(
            "Undone: {} is back to {}",
            label_of(&plan),
            shown_text(entry, &plan.to)
        );
        let mut reverted = vec![journal.clone()];
        // The changes this one made without naming them (the menu bar icon it turned back on)
        // are reverted with it, once its own reverse has applied. Each claim is held until its
        // reverse is journaled, as this change's own is.
        let mut claims = Vec::new();
        for companion in entries.iter().filter(|candidate| {
            candidate.follows.as_deref() == Some(change_id) && candidate.session_id == session_id
        }) {
            if let Some((reverse, line, claim)) =
                self.undo_companion(session_id, companion, by, cancel).await
            {
                note.push_str(&format!(", and {line}"));
                reverted.push(reverse);
                claims.push(claim);
            }
        }
        self.finish(session_id, &reverted, row.into_iter().collect())
            .await;
        drop(claims);
        if let Some(mode) = mode_of(&plan) {
            self.surroundings.set_chat_mode(session_id, mode).await;
        }
        Ok(UndoOutcome {
            note,
            entry: journal,
        })
    }

    /// An Undo that would leave both the menu bar icon and the Dock icon off is refused: the
    /// renderer would turn the other back on behind the journal's back (SL-4). An icon turned
    /// back on by a hide is reverted with that hide's Undo, which the refusal names.
    async fn refuse_hiding_both_icons(
        &self,
        session_id: &str,
        plan: &Planned<'_>,
        original: &JournalEntry,
    ) -> Result<(), String> {
        if plan.to != Value::Bool(false) || !hiding_needs_the_other(&plan.entry.id) {
            return Ok(());
        }
        let Some(other) = self.registry.entry(other_icon(&plan.entry.id)) else {
            return Ok(());
        };
        if self.read(session_id, other, None).await != Ok(Value::Bool(false)) {
            return Ok(());
        }
        let instead = original
            .follows
            .as_ref()
            .map(|_| {
                format!(
                    " Undo the change to {} instead; it reverts both.",
                    other.label
                )
            })
            .unwrap_or_default();
        Err(format!("{BOTH_ICONS_OFF}{instead} Nothing changed."))
    }

    /// Revert a change another change made without naming it, after that change's own Undo
    /// applied: its reverse, "Show in menu bar is back to off" and the claim to hold until the
    /// reverse is journaled, or `None` when it was undone already, moved since, or its reverse
    /// did not apply (the change it followed stays undone).
    async fn undo_companion(
        &self,
        session_id: &str,
        companion: &JournalEntry,
        by: UndoBy,
        cancel: Option<&CancellationToken>,
    ) -> Option<(JournalEntry, String, UndoClaim)> {
        let claim = self.journal.claim_undo(&companion.change_id).ok()?;
        let entry = self.registry.entry(&companion.setting)?;
        let live = self.read(session_id, entry, None).await.ok()?;
        if !same(&live, &companion.after) {
            return None;
        }
        let cards = match by {
            UndoBy::Chat => self.cards_now(),
            UndoBy::ToolRow(_) | UndoBy::ToolRowWithoutProof => true,
        };
        let decision = self
            .decide_with_cards(entry, None, &live, &companion.before, &|_| false, cards)
            .await;
        let plan = Planned {
            entry,
            key: None,
            from: live,
            to: companion.before.clone(),
            decision,
            reset: false,
            removes_key: false,
            because: None,
        };
        let (_, approved) = self
            .undo_standing(session_id, &plan, by, cancel)
            .await
            .ok()?;
        let (before, after, change_id) = self
            .deliver_undo(session_id, &plan, &companion.after, cancel)
            .await
            .ok()?;
        let reverse = JournalEntry {
            change_id,
            at_ms: crate::catalog::server_now_ms(),
            session_id: session_id.to_string(),
            setting: entry.id.clone(),
            key: None,
            before,
            after,
            tier: plan.decision.tier,
            approved,
            undoes: Some(companion.change_id.clone()),
            follows: None,
        };
        let line = format!(
            "{} is back to {}",
            label_of(&plan),
            shown_text(entry, &plan.to)
        );
        Some((reverse, line, claim))
    }

    /// An Undo's reverse of a window-owned or main-owned change, through the windows: the
    /// delta expects the change's `after`, so a window holding another value refuses. The
    /// window's `before` and `after` and the new change id, or the sentence that says why
    /// nothing changed.
    async fn deliver_undo(
        &self,
        session_id: &str,
        plan: &Planned<'_>,
        expected: &Value,
        cancel: Option<&CancellationToken>,
    ) -> Result<(Value, Value, String), String> {
        let windows = self
            .windows
            .as_ref()
            .ok_or_else(|| "That setting is not written here.".to_string())?;
        let delta = window::window_delta(
            plan.entry,
            plan.to.clone(),
            Some(expected.clone()),
            Some(session_id),
        )
        .ok_or_else(|| "That setting is not written here.".to_string())?;
        let change_id = delta.change_id.clone().unwrap_or_default();
        let answer = windows
            .deliver(vec![delta], cancel)
            .await
            .into_iter()
            .next()
            .map(|(_, answer)| answer)
            .unwrap_or(WindowAnswer::NoWindow);
        match answer {
            WindowAnswer::Applied { before, after } => Ok((before, after, change_id)),
            // Already back where the Undo would put it: a daemon store's Undo says the same.
            WindowAnswer::Moved { now: value } | WindowAnswer::Already { value } => Err(format!(
                "It was changed again since (now {}); nothing changed.",
                shown_text(plan.entry, &value)
            )),
            other => Err(answer_text(plan.entry, &other).unwrap_or_default()),
        }
    }

    /// Who writes an Undo's reverse, and how it was approved: the chat's own standing for a
    /// direct reverse, a card for a chat's reverse that needs one, and the person's click on the
    /// tool row, which is the approval. `Err` is the sentence that says why nothing changed.
    async fn undo_standing(
        &self,
        session_id: &str,
        plan: &Planned<'_>,
        by: UndoBy,
        cancel: Option<&CancellationToken>,
    ) -> Result<(Standing, Approved), String> {
        let tier = plan.decision.tier;
        match (tier, by) {
            (Tier::Direct, UndoBy::Chat) => Ok((Standing::Agent, Approved::None)),
            (Tier::Direct, UndoBy::ToolRow(person)) => {
                Ok((Standing::PersonApproved(person), Approved::ToolRow))
            }
            (Tier::Direct, UndoBy::ToolRowWithoutProof) => Ok((Standing::Agent, Approved::ToolRow)),
            (Tier::Card | Tier::CardAndOsAuth, UndoBy::ToolRow(person)) => {
                Ok((Standing::PersonApproved(person), Approved::ToolRow))
            }
            (Tier::Card | Tier::CardAndOsAuth, UndoBy::Chat) => {
                let standing = self
                    .with_card(session_id, std::slice::from_ref(plan), cancel)
                    .await?;
                let approved = if tier == Tier::CardAndOsAuth {
                    Approved::CardAndOsAuth
                } else {
                    Approved::Card
                };
                Ok((standing, approved))
            }
            (Tier::Card | Tier::CardAndOsAuth, UndoBy::ToolRowWithoutProof) => Err(format!(
                "Undoing this needs your approval, which this page can't give. Change it \
                 in {}.",
                self.registry.place_of(plan.entry).unwrap_or("Settings")
            )),
            _ => Err(plan
                .decision
                .reason
                .clone()
                .unwrap_or_else(|| "Change it in Settings.".into())),
        }
    }

    /// The calling chat's own changes, newest first: never another chat's, never a chat id,
    /// and "changed" for a sensitive value.
    pub fn history(&self, session_id: &str) -> String {
        let mine = self.journal.made_by(session_id);
        if mine.is_empty() {
            return "This chat has changed no settings.".into();
        }
        let undone: HashSet<&str> = mine
            .iter()
            .filter_map(|entry| entry.undoes.as_deref())
            .collect();
        mine.iter()
            .map(|change| {
                let Some(entry) = self.registry.entry(&change.setting) else {
                    return format!("{} {}", change.change_id, change.address());
                };
                let label = match &change.key {
                    Some(key) => format!("{} ({key})", entry.label),
                    None => entry.label.clone(),
                };
                let what = if entry.sensitive_value {
                    "changed".to_string()
                } else {
                    format!(
                        "from {} to {}",
                        shown_text(entry, &change.before),
                        shown_text(entry, &change.after)
                    )
                };
                let mark = if change.undoes.is_some() {
                    " (an undo)"
                } else if undone.contains(change.change_id.as_str()) {
                    " (undone)"
                } else {
                    ""
                };
                format!("{} {label}: {what}{mark}", change.change_id)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The settings card a chat has open; released when dropped.
struct OpenCard<'a> {
    open: &'a Mutex<HashSet<String>>,
    session_id: String,
}

impl<'a> OpenCard<'a> {
    fn claim(open: &'a Mutex<HashSet<String>>, session_id: &str) -> Option<Self> {
        let mut held = open.lock().unwrap_or_else(PoisonError::into_inner);
        held.insert(session_id.to_string()).then(|| Self {
            open,
            session_id: session_id.to_string(),
        })
    }
}

impl Drop for OpenCard<'_> {
    fn drop(&mut self) {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.session_id);
    }
}

/// What one `set` call has done so far: the model's lines, the changes that applied, the
/// capability rows they moved and the approval mode, when it moved.
#[derive(Default)]
struct Progress {
    lines: Vec<String>,
    applied: Vec<JournalEntry>,
    rows: Vec<CatalogExtensionChange>,
    mode_moved: Option<BioRouterMode>,
}

/// Sort a call's decided plans into the direct ones and the ones one card approves. Every
/// other plan answers with a line in `lines`: already so, ask for it on its own, or the
/// decision's reason.
fn sort_plans<'r>(
    plans: Vec<Planned<'r>>,
    lines: &mut Vec<String>,
) -> (Vec<Planned<'r>>, Vec<Planned<'r>>) {
    let several = plans.len() > 1;
    let mut direct = Vec::new();
    let mut carded = Vec::new();
    for plan in plans {
        // "Already so" only where this host could have made the change: a pointer, the
        // person's own setting or a refusal answers with its reason whatever the values.
        if same(&plan.from, &plan.to)
            && !plan.removes_key
            && matches!(
                plan.decision.tier,
                Tier::Direct | Tier::Card | Tier::CardAndOsAuth
            )
        {
            lines.push(format!(
                "{} is already {}.",
                label_of(&plan),
                shown_text(plan.entry, &plan.to)
            ));
            continue;
        }
        match plan.decision.tier {
            Tier::Direct => direct.push(plan),
            Tier::Card => carded.push(plan),
            Tier::CardAndOsAuth if several => lines.push(format!(
                "{}: Ask for this change on its own.",
                label_of(&plan)
            )),
            Tier::CardAndOsAuth => carded.push(plan),
            Tier::Person | Tier::Delegated | Tier::Refused => lines.push(format!(
                "{}: {}",
                label_of(&plan),
                plan.decision.reason.clone().unwrap_or_default()
            )),
        }
    }
    (direct, carded)
}

/// Whether the app's windows (or main) hold `entry`'s value.
fn is_window(entry: &Entry) -> bool {
    window::owner_of(entry).is_some()
}

fn label_of(plan: &Planned<'_>) -> String {
    match &plan.key {
        Some(key) => format!("{} ({key})", plan.entry.label),
        None => plan.entry.label.clone(),
    }
}

/// "Applied: ..." with the values the journal records: what a window held before, for a
/// window-owned change.
fn applied_line(plan: &Planned<'_>, journal: &JournalEntry) -> String {
    let what = if plan.entry.sensitive_value {
        "changed".to_string()
    } else if plan.removes_key {
        format!(
            "reset to its default, {}",
            shown_text(plan.entry, &journal.after)
        )
    } else {
        // "from X to Y": a bare "not set to Ask before" read as a refusal (preview 5).
        format!(
            "from {} to {}",
            shown_text(plan.entry, &journal.before),
            shown_text(plan.entry, &journal.after)
        )
    };
    let because = plan
        .because
        .map(|because| format!(" ({because})"))
        .unwrap_or_default();
    format!(
        "Applied: {}: {what}{because}, applies {}. Change id {}.",
        label_of(plan),
        plan.entry
            .effect_of(&journal.before, &journal.after)
            .phrase(),
        journal.change_id
    )
}

/// The menu bar icon and the Dock icon, one of which stays on (SL-4).
const MENU_BAR_ICON: &str = "general.menu_bar_icon";
const DOCK_ICON: &str = "general.dock_icon";
/// Why a call that hid one icon turned the other back on.
const ONE_ICON_STAYS_ON: &str = "turned back on: one of Show in menu bar and Show in Dock stays on";
/// The answer to a change that would leave both icons off.
const BOTH_ICONS_OFF: &str =
    "Show in menu bar and Show in Dock can't both be off: one of them stays on.";

/// Whether hiding the icon `id` turns the other one back on when it is off: hiding the Dock
/// icon always does, and hiding the menu bar icon does on macOS, where the Dock icon exists
/// (the renderer's `menuBarDock.ts` rule).
fn hiding_needs_the_other(id: &str) -> bool {
    id == DOCK_ICON || (id == MENU_BAR_ICON && cfg!(target_os = "macos"))
}

/// The other of the menu bar icon and the Dock icon.
fn other_icon(id: &str) -> &'static str {
    if id == DOCK_ICON {
        MENU_BAR_ICON
    } else {
        DOCK_ICON
    }
}

/// The approval mode a plan moves to, when it is the approval mode.
fn mode_of(plan: &Planned<'_>) -> Option<BioRouterMode> {
    (plan.entry.id == APPROVAL_MODE)
        .then(|| plan.to.as_str()?.parse().ok())
        .flatten()
}

static HOST: OnceLock<Arc<SettingsHost>> = OnceLock::new();

#[cfg(test)]
tokio::task_local! {
    static TEST_HOST: Option<Arc<SettingsHost>>;
}

/// Install this process's host. First install wins. **Production only**; a unit test uses
/// [`with_host_for_tests`].
pub fn install(host: Arc<SettingsHost>) {
    let _ = HOST.set(host);
}

/// The installed host, or `None`.
pub fn get() -> Option<Arc<SettingsHost>> {
    #[cfg(test)]
    {
        if let Ok(over) = TEST_HOST.try_with(Clone::clone) {
            return over;
        }
    }
    HOST.get().cloned()
}

/// Run `f` as though `host` were installed, for this future only.
#[cfg(test)]
pub(crate) async fn with_host_for_tests<F: std::future::Future>(
    host: Option<Arc<SettingsHost>>,
    f: F,
) -> F::Output {
    TEST_HOST.scope(host, f).await
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
