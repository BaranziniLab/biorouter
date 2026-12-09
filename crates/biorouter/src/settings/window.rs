//! The channel to the app's windows (agent-settings design, "Window-owned and main-owned
//! settings").
//!
//! The daemon never writes a window's local storage or the desktop's `settings.json`. It
//! publishes each change on the catalog feed as a [`SettingDelta`] that carries the value, and
//! waits. Every window applies it through the owner's own function (the renderer's applier
//! registry, `ui/desktop/src/settings/appliers.ts`) and answers on `PUT /settings/client-state`
//! with a [`ClientState`]: what it applied, what it skipped and why, and a snapshot of its
//! window-owned and main-owned values.
//!
//! The first window that applied a change answers it, and its `before` is what the journal
//! records. A skip answers a change only once every window heard from in the last minute has
//! answered it, so a window without the chat open never speaks for one that has it. A window
//! that already holds the value answers too ([`SkipReason::Already`]), so a change the windows
//! already show is answered at once rather than after [`WAIT`], and the window that applied it,
//! when one did, still wins. With no
//! answer in [`WAIT`] the change answers "No Biorouter window answered", and the [`EXPIRY`] the
//! delta carries keeps a slow window from applying it afterwards. The snapshots are what a read
//! of a window-owned value answers from, with their age.
//!
//! The route that feeds [`WindowChannel::accept`] asks the user-action proof (or, on a keyless
//! `biorouter serve`, the person in the served page: SD-23) and, for a chat-scoped change, the
//! chat's reach through [`WindowChannel::chat_of`]. Nothing here trusts a window's words: an
//! answer counts only for a change id this channel issued and still waits on, a snapshot names
//! only reportable entries, and every value is checked against the registry.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use utoipa::ToSchema;

use super::appliers::same;
use super::journal::new_change_id;
use super::registry::{registry, Entry, Rule, Scope, Store, ValueType};
use crate::catalog::{
    server_now_ms, CatalogChangeReason, CatalogEvents, SettingDelta, SettingOwner,
};

/// How long a change waits for a window.
pub const WAIT: Duration = Duration::from_secs(5);
/// How long after it is published a window may still apply a change. Shorter than [`WAIT`], so
/// no window applies a change the daemon already answered "no window" for.
pub const EXPIRY: Duration = Duration::from_secs(4);
/// How recent a window's snapshot must be for the window to count as open.
pub const FRESH: Duration = Duration::from_secs(60);

/// No window answered within [`WAIT`], or none is open.
pub const NO_WINDOW: &str = "No Biorouter window answered; nothing changed.";
/// The call's Stop came before any window answered.
pub const STOPPED: &str =
    "Stopped before a Biorouter window answered; a window may still apply it.";
/// A window could not apply the change (a value its registry refuses, a setting it does not
/// hold).
pub const WINDOW_REFUSED: &str = "A Biorouter window could not apply this; nothing changed.";

/// The most applied or skipped entries one report may carry, and the most snapshot values.
const MAX_ANSWERS: usize = 32;
const MAX_SNAPSHOT: usize = 64;
/// The most windows remembered at once.
const MAX_CLIENTS: usize = 64;

/// What the windows answered for one change.
#[derive(Debug, Clone, PartialEq)]
pub enum WindowAnswer {
    /// A window applied it; `before` is what that window held.
    Applied { before: Value, after: Value },
    /// No window answered in time, or none is open.
    NoWindow,
    /// A chat-scoped change, and no open window has that chat open.
    ChatNotOpen,
    /// No window applied it because a window already holds the value: nothing to change.
    Already { value: Value },
    /// The value moved away from `expected_before` while the card waited.
    Moved { now: Value },
    /// The owner's function ran and the value did not move.
    Unmoved,
    /// Not applied, with the sentence that says why.
    Refused(String),
}

/// Which surface a window runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ClientSurface {
    /// A window of the desktop app, with a main process behind it.
    Desktop,
    /// A `biorouter serve` page in a browser: no main process.
    Served,
}

/// A change a window applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppliedChange {
    pub change_id: String,
    /// What the window held before it applied the change.
    pub before: Value,
    /// What it holds now, read back after the owner's function ran.
    pub after: Value,
}

/// Why a window did not apply a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The change is for a chat this window does not have open.
    ChatNotOpen,
    /// The window holds a value other than the delta's `expected_before`.
    Moved,
    /// The owner's function ran and the value read back unchanged.
    Unmoved,
    /// The window cannot apply it.
    Refused,
    /// The window already holds the change's value, so there was nothing to apply.
    Already,
}

/// A change a window did not apply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkippedChange {
    pub change_id: String,
    pub reason: SkipReason,
    /// For [`SkipReason::Moved`], the value the window holds. A `null` here is a value (the
    /// setting is unset), kept apart from a field that is absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub now: Option<Value>,
}

/// A field that is present, `null` included, as `Some`.
fn present<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

/// One window's report (`PUT /settings/client-state`). It names no chat: a chat-scoped change's
/// chat is the one the daemon recorded when it issued the change id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientState {
    /// The window's own id for this run, kept in memory only.
    pub client_id: String,
    pub surface: ClientSurface,
    #[serde(default)]
    pub applied: Vec<AppliedChange>,
    #[serde(default)]
    pub skipped: Vec<SkippedChange>,
    /// The window's window-owned and main-owned values by registry id. Never a sensitive,
    /// person-only, held or chat-scoped entry.
    #[serde(default)]
    pub snapshot: BTreeMap<String, Value>,
}

/// The timings a channel keeps; tests shorten them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub wait: Duration,
    pub expiry: Duration,
    pub fresh: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            wait: WAIT,
            expiry: EXPIRY,
            fresh: FRESH,
        }
    }
}

/// One change the channel issued and still waits on.
struct Wait {
    entry: &'static Entry,
    value: Value,
    session_id: Option<String>,
    answer: Option<WindowAnswer>,
    /// The skips heard so far, by window: they answer the change once every open window has answered.
    skips: HashMap<String, WindowAnswer>,
    /// The windows whose answer was dropped because they do not reach the change's chat: they
    /// will never answer it, so they are not waited on.
    excused: HashSet<String>,
}

/// The newest values one window reported.
struct Snapshot {
    at: Instant,
    values: BTreeMap<String, Value>,
}

#[derive(Default)]
struct Inner {
    waits: HashMap<String, Wait>,
    snapshots: HashMap<String, Snapshot>,
}

/// The daemon's channel to the app's windows.
pub struct WindowChannel {
    catalog: Arc<CatalogEvents>,
    inner: Mutex<Inner>,
    answered: Notify,
    timing: Timing,
}

impl WindowChannel {
    pub fn new(catalog: Arc<CatalogEvents>) -> Self {
        Self::with_timing(catalog, Timing::default())
    }

    /// A channel with other timings, for tests.
    pub fn with_timing(catalog: Arc<CatalogEvents>, timing: Timing) -> Self {
        Self {
            catalog,
            inner: Mutex::new(Inner::default()),
            answered: Notify::new(),
            timing,
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publish `deltas` as one catalog event and wait up to [`WAIT`] for the windows. Every
    /// delta needs a change id and a value; one without, or for a setting no window owns,
    /// answers [`WINDOW_REFUSED`] and is not published. Answers in the order asked.
    pub async fn deliver(
        &self,
        deltas: Vec<SettingDelta>,
        cancel: Option<&CancellationToken>,
    ) -> Vec<(String, WindowAnswer)> {
        let expires_at_ms = server_now_ms() + self.timing.expiry.as_millis() as u64;
        let mut order = Vec::with_capacity(deltas.len());
        let mut publish = Vec::with_capacity(deltas.len());
        {
            let mut inner = self.inner();
            for mut delta in deltas {
                let change_id = delta.change_id.clone().unwrap_or_default();
                let issued = window_entry(&delta.id).and_then(|entry| {
                    let value = delta.value.clone()?;
                    (owner_of(entry) == Some(delta.owner)
                        && !change_id.is_empty()
                        && !inner.waits.contains_key(&change_id)
                        && (entry.scope == Scope::Chat) == delta.session_id.is_some())
                    .then_some((entry, value))
                });
                let Some((entry, value)) = issued else {
                    order.push((
                        change_id,
                        Some(WindowAnswer::Refused(WINDOW_REFUSED.into())),
                    ));
                    continue;
                };
                delta.expires_at_ms = Some(expires_at_ms);
                inner.waits.insert(
                    change_id.clone(),
                    Wait {
                        entry,
                        value,
                        session_id: delta.session_id.clone(),
                        answer: None,
                        skips: HashMap::new(),
                        excused: HashSet::new(),
                    },
                );
                order.push((change_id, None));
                publish.push(delta);
            }
        }
        if publish.is_empty() {
            return order
                .into_iter()
                .map(|(id, answer)| (id, answer.unwrap_or(WindowAnswer::NoWindow)))
                .collect();
        }
        let ids: Vec<String> = publish
            .iter()
            .filter_map(|delta| delta.change_id.clone())
            .collect();
        // A call dropped mid-wait leaves no wait behind.
        let _issued = Issued {
            channel: self,
            ids: &ids,
        };
        self.catalog
            .publish_settings(CatalogChangeReason::Settings, Vec::new(), publish, None);

        let deadline = Instant::now() + self.timing.wait;
        let mut stopped = false;
        loop {
            // Created before the look, so an answer that lands in between still wakes us.
            let answered = self.answered.notified();
            if self.all_answered(&ids) {
                break;
            }
            tokio::select! {
                _ = answered => {}
                _ = tokio::time::sleep_until(deadline) => break,
                _ = stop(cancel) => {
                    stopped = true;
                    break;
                }
            }
        }

        let mut inner = self.inner();
        order
            .into_iter()
            .map(|(id, answer)| {
                let answer = answer.unwrap_or_else(|| {
                    let wait = inner.waits.remove(&id);
                    match wait {
                        Some(Wait {
                            answer: Some(answer),
                            ..
                        }) => answer,
                        // The deadline: a skip heard from some windows answers, else no window.
                        Some(wait) if !stopped => {
                            best_skip(&wait.skips).unwrap_or(WindowAnswer::NoWindow)
                        }
                        _ => WindowAnswer::Refused(STOPPED.into()),
                    }
                });
                (id, answer)
            })
            .collect()
    }

    fn all_answered(&self, ids: &[String]) -> bool {
        let inner = self.inner();
        ids.iter()
            .all(|id| inner.waits.get(id).is_none_or(|wait| wait.answer.is_some()))
    }

    /// The chat a chat-scoped change was issued for, while the change still waits. `None` for a
    /// change that is not chat-scoped, already answered, or unknown.
    pub fn chat_of(&self, change_id: &str) -> Option<String> {
        let inner = self.inner();
        let wait = inner.waits.get(change_id)?;
        if wait.answer.is_some() {
            return None;
        }
        wait.session_id.clone()
    }

    /// Take one window's report. `Err` is the sentence a malformed report is refused with; the
    /// route answers it as a 400 and nothing of the report counts.
    pub fn accept(&self, state: ClientState) -> Result<(), &'static str> {
        self.accept_excusing(state, &[])
    }

    /// [`Self::accept`], where the route dropped this window's answers to `excused` changes
    /// because the window does not reach their chat. The window is not waited on for them, so
    /// the windows that can answer decide the change without waiting out the deadline.
    pub fn accept_excusing(
        &self,
        state: ClientState,
        excused: &[String],
    ) -> Result<(), &'static str> {
        check_report(&state)?;
        let desktop = state.surface == ClientSurface::Desktop;
        let values: BTreeMap<String, Value> = state
            .snapshot
            .into_iter()
            .filter(|(id, value)| {
                let Some(entry) = window_entry(id) else {
                    return false;
                };
                // A browser has no main process, so it cannot speak for main's values.
                (desktop || !matches!(entry.store, Store::Main { .. })) && holds(entry, value)
            })
            .collect();

        let now = Instant::now();
        let mut inner = self.inner();
        let fresh = self.timing.fresh;
        inner
            .snapshots
            .retain(|_, snapshot| now.duration_since(snapshot.at) <= fresh);
        inner
            .snapshots
            .insert(state.client_id.clone(), Snapshot { at: now, values });
        while inner.snapshots.len() > MAX_CLIENTS {
            let oldest = inner
                .snapshots
                .iter()
                .min_by_key(|(_, snapshot)| snapshot.at)
                .map(|(id, _)| id.clone());
            match oldest {
                Some(id) => inner.snapshots.remove(&id),
                None => break,
            };
        }

        for applied in state.applied {
            let Some(wait) = inner.waits.get_mut(&applied.change_id) else {
                continue;
            };
            if wait.answer.is_some()
                || (!desktop && matches!(wait.entry.store, Store::Main { .. }))
                || !holds(wait.entry, &applied.before)
                || !same(&applied.after, &wait.value)
            {
                continue;
            }
            wait.answer = Some(WindowAnswer::Applied {
                before: applied.before,
                after: applied.after,
            });
        }

        for skipped in state.skipped {
            let Some(wait) = inner.waits.get_mut(&skipped.change_id) else {
                continue;
            };
            if wait.answer.is_some() {
                continue;
            }
            let answer = match (skipped.reason, skipped.now) {
                (SkipReason::ChatNotOpen, _) if wait.session_id.is_some() => {
                    WindowAnswer::ChatNotOpen
                }
                (SkipReason::Moved, Some(now)) if holds(wait.entry, &now) => {
                    WindowAnswer::Moved { now }
                }
                (SkipReason::Unmoved, _) => WindowAnswer::Unmoved,
                (SkipReason::Already, _) => WindowAnswer::Already {
                    value: wait.value.clone(),
                },
                _ => WindowAnswer::Refused(WINDOW_REFUSED.into()),
            };
            wait.skips.insert(state.client_id.clone(), answer);
        }
        for change_id in excused {
            if let Some(wait) = inner.waits.get_mut(change_id) {
                wait.excused.insert(state.client_id.clone());
            }
        }

        // A skip answers once every open window has spoken.
        let open: HashSet<String> = inner
            .snapshots
            .iter()
            .filter(|(_, snapshot)| now.duration_since(snapshot.at) <= fresh)
            .map(|(id, _)| id.clone())
            .collect();
        for wait in inner.waits.values_mut() {
            if wait.answer.is_none()
                && !wait.skips.is_empty()
                && open
                    .iter()
                    .all(|client| wait.skips.contains_key(client) || wait.excused.contains(client))
            {
                wait.answer = best_skip(&wait.skips);
            }
        }
        drop(inner);
        self.answered.notify_waiters();
        Ok(())
    }

    /// The freshest value a window reported for `id` within [`FRESH`], and its age.
    pub fn value(&self, id: &str) -> Option<(Value, Duration)> {
        let now = Instant::now();
        let inner = self.inner();
        inner
            .snapshots
            .values()
            .filter_map(|snapshot| {
                let age = now.duration_since(snapshot.at);
                (age <= self.timing.fresh)
                    .then(|| snapshot.values.get(id).map(|value| (value.clone(), age)))
                    .flatten()
            })
            .min_by_key(|(_, age)| *age)
    }

    /// Whether any window reported within [`FRESH`].
    pub fn has_fresh_window(&self) -> bool {
        let now = Instant::now();
        self.inner()
            .snapshots
            .values()
            .any(|snapshot| now.duration_since(snapshot.at) <= self.timing.fresh)
    }
}

/// The waits one `deliver` issued; removed when it ends, however it ends.
struct Issued<'a> {
    channel: &'a WindowChannel,
    ids: &'a [String],
}

impl Drop for Issued<'_> {
    fn drop(&mut self) {
        let mut inner = self.channel.inner();
        for id in self.ids {
            inner.waits.remove(id);
        }
    }
}

/// Whether a window-owned or main-owned delta for `id` (`id[key]` too) is withheld from a
/// catalog caller without private standing: its value is a secret (`sensitive_value`) or a
/// free-form identifier (a text value, such as the microphone's device id), so it reaches only
/// a caller that is the person's own window, as a private chat's delta does.
pub fn withheld_from_public(id: &str) -> bool {
    let id = id.split('[').next().unwrap_or(id);
    window_entry(id).is_some_and(|entry| {
        entry.sensitive_value || matches!(entry.value_type, Some(ValueType::Text { .. }))
    })
}

/// A delta for one window-owned or main-owned change, with a new change id. `None` for a
/// setting no window owns. [`WindowChannel::deliver`] stamps its expiry.
pub fn window_delta(
    entry: &Entry,
    value: Value,
    expected_before: Option<Value>,
    session_id: Option<&str>,
) -> Option<SettingDelta> {
    let owner = owner_of(entry)?;
    let group = match &entry.store {
        Store::AppWindow { group, .. } | Store::Main { group, .. } => group.clone(),
        _ => return None,
    };
    Some(SettingDelta {
        id: entry.id.clone(),
        owner,
        group: Some(group),
        value: Some(value),
        expected_before,
        change_id: Some(new_change_id()),
        expires_at_ms: None,
        session_id: (entry.scope == Scope::Chat)
            .then(|| session_id.map(str::to_string))
            .flatten(),
    })
}

/// The sentence a window answer that did not apply reads with, for `entry`. `None` for an
/// applied change.
pub fn answer_text(entry: &Entry, answer: &WindowAnswer) -> Option<String> {
    match answer {
        WindowAnswer::Applied { .. } => None,
        WindowAnswer::NoWindow => Some(NO_WINDOW.into()),
        WindowAnswer::ChatNotOpen => Some(format!(
            "Open this chat to change its {}; nothing changed.",
            entry.label.to_lowercase()
        )),
        WindowAnswer::Moved { now } => Some(super::appliers::moved(entry, now)),
        WindowAnswer::Unmoved => Some(super::appliers::unmoved(entry)),
        WindowAnswer::Already { value } => Some(format!(
            "It is already {}; nothing changed.",
            super::appliers::shown_text(entry, value)
        )),
        WindowAnswer::Refused(text) => Some(text.clone()),
    }
}

/// Who applies `entry`'s value, when a window or main does.
pub fn owner_of(entry: &Entry) -> Option<SettingOwner> {
    match entry.store {
        Store::AppWindow { .. } => Some(SettingOwner::AppWindow),
        Store::Main { .. } => Some(SettingOwner::Main),
        _ => None,
    }
}

/// Whether a window may report `entry` in a snapshot: window-owned or main-owned, not a
/// sensitive value, not a setting only the person changes, not held, not one chat's.
pub fn reportable(entry: &Entry) -> bool {
    owner_of(entry).is_some()
        && !entry.sensitive_value
        && !matches!(entry.rule, Rule::Person | Rule::Delegated)
        && entry.held.is_none()
        && entry.scope != Scope::Chat
}

/// A registry entry a window or main owns.
fn window_entry(id: &str) -> Option<&'static Entry> {
    registry()
        .entry(id)
        .filter(|entry| owner_of(entry).is_some())
}

/// Whether `value` is one `entry` can hold: unset, or a value its type takes.
fn holds(entry: &Entry, value: &Value) -> bool {
    value.is_null()
        || entry
            .value_type
            .as_ref()
            .is_some_and(|value_type| value_type.accepts(value))
}

/// Refuse a report that is malformed or names what a window may not report.
/// [`WindowChannel::accept`] asks it too; the route asks it first, before it reads any chat.
pub fn check_report(state: &ClientState) -> Result<(), &'static str> {
    let id = &state.client_id;
    if !(8..=64).contains(&id.len())
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err("A client id is 8 to 64 letters, digits, '-' or '_'.");
    }
    if state.applied.len() > MAX_ANSWERS
        || state.skipped.len() > MAX_ANSWERS
        || state.snapshot.len() > MAX_SNAPSHOT
    {
        return Err("That report is too large.");
    }
    let reportable_id = |id: &str| registry().entry(id).is_some_and(reportable);
    if !state.snapshot.keys().all(|id| reportable_id(id)) {
        return Err("A client snapshot names a setting a window may not report.");
    }
    Ok(())
}

/// The skip that answers a change no window applied: a moved value first, then an unmoved
/// one, a window that already holds the value, a refusal, and last a chat no window has open.
/// A window that holds the value outranks one without the chat open, so the window that has the
/// chat open answers for it.
fn best_skip(skips: &HashMap<String, WindowAnswer>) -> Option<WindowAnswer> {
    let rank = |answer: &WindowAnswer| match answer {
        WindowAnswer::Moved { .. } => 0,
        WindowAnswer::Unmoved => 1,
        WindowAnswer::Already { .. } => 2,
        WindowAnswer::Refused(_) => 3,
        _ => 4,
    };
    skips.values().min_by_key(|answer| rank(answer)).cloned()
}

async fn stop(cancel: Option<&CancellationToken>) {
    match cancel {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
