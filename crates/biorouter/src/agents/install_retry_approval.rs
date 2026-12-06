//! A one-chat grant for retries of one digest-pinned extension install.
//!
//! #594 lets a person allow the same exact read-only skill search for the rest
//! of a chat. This is the second grant the owner approved on 2026-12-01: retries
//! of the same marketplace install, pinned to the archive's SHA-256.
//!
//! 1. A person approves an install on its proof-backed card, as before. The
//!    transaction reads the archive and reports its SHA-256.
//! 2. When that attempt fails after reading the archive, the digest is pinned to
//!    this chat incarnation and to the install it was: the operation, the
//!    destination profile, the whole registry entry (id, version, origin,
//!    archive name) and the local installation it would replace.
//! 3. The next attempt at the same install shows every bound field on its
//!    card, with the pinned digest as what the last attempt read. That card,
//!    and only that one, offers "Allow for this session", for those bytes
//!    only. A person's proven answer there allows later retries of exactly
//!    that binding. The attempt itself installs as any install does once a
//!    person answered: other bytes end the pin and the grant.
//! 4. A retry under the grant shows no card for the pinned bytes, but only
//!    inside the one dispatch the agent's tool loop let past its ordinary
//!    card. Other bytes end the pin and the grant, and that attempt asks on
//!    the ordinary install card before anything is locked or written, as
//!    every install does. So does an attempt whose grant ended while it ran:
//!    it asks [`InstallRetryApprovals::grant_stands`] again before it
//!    downloads and once it has read the archive, so a revocation that
//!    cancelled no turn (a chat deleted from another surface, the agent's
//!    removal), another attempt's success or other bytes send it to the
//!    ordinary card first.
//!    The loop's skip (`Agent::reuse_install_retry_approval`) is the one place
//!    that checks a managed ask, an always-confirm rule, a security finding, a
//!    delegated or subagent chat and the tool's grade, and the one place that
//!    admits a call ([`InstallRetryApprovals::admit`]).
//!    Nothing is stored: the loop carries the admission on the admitted
//!    request's own dispatch ([`InstallRetryAdmission::carry`]), as a
//!    task-local around that dispatch's result. The scope is the whole
//!    binding: the admission records its tool request's id for the log only,
//!    and nothing compares it. It ends when that dispatch is refused before
//!    its handler, or when its result returns or is dropped, so a normally
//!    finished turn leaves none. One call holds one admission at a time in a
//!    chat incarnation: a second call of the same install while the first is
//!    in flight, such as a second one in the same reply, asks on its ordinary
//!    card as a call with no grant does.
//!    The extension spends it once, first ([`InstallRetryAdmission::take`]),
//!    and honours the grant only with it, on a live turn, for the same call in
//!    the same chat incarnation. A call that reaches the extension any other
//!    way (another request, the coding-agent bridge, a script, or the loop's
//!    Auto-mode path, which shows no ordinary card) holds none, so it asks on
//!    the pinned card. `POST /agent/call_tool` runs a tool with no person to
//!    ask, where a chat holds no grant at all.
//!
//! Nothing here refuses an install main makes. The grant ends with success, a
//! cancelled credential card or a changed archive, and with Stop, the chat's
//! deletion or a restart: it is held in memory only and never written to the
//! permission store. An attempt that was running under it when it ended asks
//! on the ordinary card before anything is locked or written, as an attempt
//! whose archive changed does. A registry entry that changed after the card
//! is refused as on every install. A destination or local installation that
//! changed after the card ends the pin, and the attempt goes on as any install
//! does, on the ordinary card first when it showed none. It never lifts a
//! deny, a privacy gate or the attach's own gate, and it lifts the extension's
//! card only behind the loop's guards above.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use futures::FutureExt;
use rmcp::model::{ErrorData, JsonObject};
use serde_json::Value;
use tokio::task::futures::TaskLocalFuture;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::extension_install::{InstallReport, InstallState};
use crate::marketplace::MarketplaceExtensionDescriptor;
use crate::pending_user_action::{DecisionAuthority, PendingUserActions, ResolveOutcome};
use crate::privacy::provenance::{ExtensionProvenance, MarketplaceInstallProvenance};
use crate::tool_inspection::InspectionResult;

use super::agent::ConfirmationOutcome;
use super::extension_manager_extension::InstallExtensionParams;
use super::session_confirmation::{
    only_the_plain_permission_ask, SessionKey, INSTALL_EXTENSION_TOOL,
};
use super::tool_execution::ToolCallResult;

/// The most pinned installs one chat keeps. Dropping one only means asking again.
const PINS_PER_CHAT: usize = 16;

/// An `install_extension` call, read by the same parser the extension uses: the
/// registry id as asked, and whether to attach to this chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InstallRetryCall {
    registry_id: String,
    attach: bool,
}

impl InstallRetryCall {
    pub(super) fn of(params: &InstallExtensionParams) -> Self {
        Self {
            registry_id: params.registry_id.clone(),
            attach: params.enable,
        }
    }

    fn exact(tool: &str, arguments: &JsonObject) -> Option<Self> {
        if tool != INSTALL_EXTENSION_TOOL {
            return None;
        }
        let params: InstallExtensionParams =
            serde_json::from_value(Value::Object(arguments.clone())).ok()?;
        Some(Self::of(&params))
    }

    /// The call, when the permission inspector's plain ask is its only ask (#594's
    /// rule). A managed ask, an always-confirm rule, a finding or a deny is never
    /// covered.
    pub(super) fn ordinary_prompt(
        tool: &str,
        arguments: &JsonObject,
        request_id: &str,
        inspections: &[InspectionResult],
    ) -> Option<Self> {
        if !only_the_plain_permission_ask(request_id, inspections) {
            return None;
        }
        Self::exact(tool, arguments)
    }
}

/// The local installation an install would replace, as this machine records it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalInstallation {
    /// Marketplace packages installed from this registry entry.
    packages: Vec<MarketplaceInstallProvenance>,
    /// The provenance of the extension the entry names, if it has one.
    named: Option<ExtensionProvenance>,
    /// Whether that extension's folder exists in the destination.
    named_folder: bool,
}

impl LocalInstallation {
    fn now(descriptor: &MarketplaceExtensionDescriptor, destination: &Path) -> Self {
        let mut packages = crate::privacy::provenance::marketplace_installs_for_registry_id(
            &descriptor.registry_id,
        );
        packages.sort_by(|a, b| {
            (a.config_key.as_str(), a.install_dir.as_str())
                .cmp(&(b.config_key.as_str(), b.install_dir.as_str()))
        });
        let name = descriptor.extension_name.as_str();
        // A name that is one plain path component, so the check stays inside
        // the destination.
        let plain = Path::new(name).file_name().and_then(|part| part.to_str()) == Some(name);
        Self {
            packages,
            named: crate::privacy::provenance::extension_provenance_for_key(
                &crate::config::extensions::name_to_key(name),
            ),
            named_folder: plain && destination.join(name).exists(),
        }
    }

    fn summary(&self) -> Value {
        let mut folders: Vec<String> = self
            .packages
            .iter()
            .map(|package| package.install_dir.clone())
            .collect();
        if let Some(folder) = self
            .named
            .as_ref()
            .and_then(|named| named.install_dir.clone())
        {
            folders.push(folder);
        }
        folders.sort();
        folders.dedup();
        if folders.is_empty() && !self.named_folder {
            Value::String("nothing".to_owned())
        } else if folders.is_empty() {
            Value::String("a package folder with no marketplace record".to_owned())
        } else {
            serde_json::json!(folders)
        }
    }
}

/// Everything a retry grant binds apart from the archive's SHA-256.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InstallRetryScope {
    /// The call as asked: the registry id and whether to attach.
    requested: InstallRetryCall,
    /// The destination profile: the extensions folder of this configuration.
    destination: PathBuf,
    /// The whole registry entry: id, name, version, origin and archive name.
    descriptor: MarketplaceExtensionDescriptor,
    /// What is installed now.
    installation: LocalInstallation,
}

impl InstallRetryScope {
    pub(super) fn now(descriptor: &MarketplaceExtensionDescriptor, call: InstallRetryCall) -> Self {
        Self::at(
            descriptor,
            call,
            crate::extension_install::brxt::extensions_root(),
        )
    }

    fn at(
        descriptor: &MarketplaceExtensionDescriptor,
        call: InstallRetryCall,
        destination: PathBuf,
    ) -> Self {
        let installation = LocalInstallation::now(descriptor, &destination);
        Self {
            requested: call,
            destination,
            descriptor: descriptor.clone(),
            installation,
        }
    }

    /// What a pinned retry's card shows: every field the grant binds.
    pub(super) fn card_fields(&self, sha256: &str) -> JsonObject {
        let fields = serde_json::json!({
            "operation": if self.requested.attach {
                "install, then attach to this chat"
            } else {
                "install"
            },
            "destinationProfile": self.destination.display().to_string(),
            "extensionId": self.descriptor.registry_id,
            "version": self.descriptor.version,
            "origin": self.descriptor.download_url.as_str(),
            "archive": self.descriptor.filename,
            "lastAttemptArchiveSha256": sha256,
            "allowForThisSessionCovers": "retries that read this same archive",
            "installedNow": self.installation.summary(),
        });
        fields.as_object().cloned().unwrap_or_default()
    }

    pub(super) fn destination(&self) -> &Path {
        &self.destination
    }
}

/// What the next attempt at one install needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InstallApproval {
    /// No archive is pinned for this install in this chat: the ordinary card.
    Fresh,
    /// An earlier attempt pinned this archive. The card shows it as what that
    /// attempt read and may offer the grant. If the attempt reads other bytes,
    /// the pin ends and the person's answer installs them as any install does.
    Pinned { sha256: String },
    /// The person allowed retries of this exact archive in this chat: no card.
    /// If the attempt reads other bytes, the pin and the grant end and the
    /// attempt asks on the ordinary card before it installs them.
    Granted { sha256: String },
}

/// Taken before an attempt and handed back to [`InstallRetryApprovals::settle`].
#[derive(Clone, Debug)]
pub(super) struct InstallTicket {
    session: SessionKey,
    scope: InstallRetryScope,
    revocations: u64,
    pinned: Option<String>,
}

impl InstallTicket {
    pub(super) fn scope(&self) -> &InstallRetryScope {
        &self.scope
    }

    /// The archive this attempt is held to, if one is pinned.
    pub(super) fn pinned(&self) -> Option<&str> {
        self.pinned.as_deref()
    }
}

#[derive(Debug)]
struct Pin {
    scope: InstallRetryScope,
    sha256: String,
    granted: bool,
}

#[derive(Debug, Default)]
struct ChatPins {
    incarnation: i64,
    pins: Vec<Pin>,
}

impl ChatPins {
    fn grants(&self, call: &InstallRetryCall) -> bool {
        self.pins
            .iter()
            .any(|pin| pin.granted && pin.scope.requested == *call)
    }
}

tokio::task_local! {
    /// The admission the dispatch being polled holds. Set only around that
    /// dispatch's own result ([`InstallRetryAdmission::carry`]).
    static LOOP_ADMISSION: InstallRetryAdmission;
}

/// One call the agent's tool loop let past its ordinary card under a grant:
/// one attempt, by one tool request. It is never stored. It lives in the
/// dispatch of that request ([`Self::carry`]) and ends with it, so nothing
/// another door or another request runs can spend it.
#[derive(Debug)]
pub(super) struct InstallRetryAdmission {
    session: SessionKey,
    call: InstallRetryCall,
    /// The tool request whose dispatch carries it, for the log only. Nothing
    /// compares it when the admission is spent: what ties the admission to
    /// that dispatch is the task-local scope [`Self::carry`] puts around the
    /// dispatch's result, which no other request's future runs inside.
    request_id: String,
    turn: CancellationToken,
    spent: AtomicBool,
    /// Marks this call in flight in its chat incarnation until the admission
    /// drops, with its dispatch ([`InstallRetryApprovals::admit`]).
    _in_flight: Arc<()>,
}

impl InstallRetryAdmission {
    /// Run `dispatch` holding this admission, so the extension handler polled
    /// inside it can spend it. A future polled beside it, in the same task or
    /// another, holds none.
    pub(super) fn scope<F: Future>(self, dispatch: F) -> TaskLocalFuture<Self, F> {
        LOOP_ADMISSION.scope(self, dispatch)
    }

    /// Put this admission on the result of the dispatch it was made for, the
    /// moment that dispatch returns. A dispatch refused before its handler
    /// drops it here; otherwise it ends when the result returns or is dropped.
    ///
    /// Only the result is wrapped, because the extension manager builds the
    /// call to its handler into that future, and the handler spends the
    /// admission first, before anything it starts. Code polled on another
    /// task holds none, so a handler moved off this future would ask on the
    /// pinned card rather than skip it. No admitted install moves there: an
    /// install cannot be started in the background.
    pub(super) fn carry(
        self,
        dispatched: Result<ToolCallResult, ErrorData>,
    ) -> Result<ToolCallResult, ErrorData> {
        let ToolCallResult {
            result,
            notification_stream,
        } = dispatched?;
        Ok(ToolCallResult {
            result: Box::new(self.scope(result).boxed()),
            notification_stream,
        })
    }

    /// Spend the admission the running dispatch holds, if it is for `call` in
    /// this chat incarnation and its turn is live. Once: the extension asks
    /// this first in each attempt, so a later ask finds nothing. Outside an
    /// admitted dispatch it is always `false`. The grant itself is read again
    /// afterwards: an admission whose grant has ended skips no card.
    pub(super) fn take(session: &SessionKey, call: &InstallRetryCall) -> bool {
        LOOP_ADMISSION
            .try_with(|admission| {
                let spent = admission.session == *session
                    && admission.call == *call
                    && !admission.turn.is_cancelled()
                    && !admission.spent.swap(true, Ordering::SeqCst);
                if spent {
                    tracing::debug!(
                        request_id = %admission.request_id,
                        "install retry admission spent by its own dispatch"
                    );
                }
                spent
            })
            .unwrap_or(false)
    }

    /// The tool request this admission was made for.
    #[cfg(test)]
    pub(super) fn request_id(&self) -> &str {
        &self.request_id
    }
}

struct Offer {
    session: SessionKey,
    scope: InstallRetryScope,
    sha256: String,
    cancellation: CancellationToken,
}

/// An admitted call whose admission has not dropped yet.
struct InFlight {
    session: SessionKey,
    call: InstallRetryCall,
    admission: Weak<()>,
}

#[derive(Default)]
struct State {
    chats: HashMap<String, ChatPins>,
    offers: HashMap<Uuid, Offer>,
    /// Bumped by every revocation, so an attempt that was running when it came
    /// cannot pin again on its way out.
    revocations: HashMap<String, u64>,
    /// Admitted calls still in flight, so one call holds one admission at a
    /// time ([`InstallRetryApprovals::admit`]).
    in_flight: Vec<InFlight>,
}

impl State {
    fn revocations(&self, session_id: &str) -> u64 {
        self.revocations.get(session_id).copied().unwrap_or(0)
    }

    fn pin(&self, session: &SessionKey, scope: &InstallRetryScope) -> Option<&Pin> {
        let chat = self.chats.get(&session.id)?;
        if chat.incarnation != session.incarnation {
            return None;
        }
        chat.pins.iter().find(|pin| pin.scope == *scope)
    }

    fn pin_mut(&mut self, session: &SessionKey, scope: &InstallRetryScope) -> Option<&mut Pin> {
        let chat = self.chats.get_mut(&session.id)?;
        if chat.incarnation != session.incarnation {
            return None;
        }
        chat.pins.iter_mut().find(|pin| pin.scope == *scope)
    }

    fn pin_archive(&mut self, session: &SessionKey, scope: &InstallRetryScope, sha256: &str) {
        let chat = self.chats.entry(session.id.clone()).or_default();
        if chat.incarnation != session.incarnation {
            chat.incarnation = session.incarnation;
            chat.pins.clear();
        }
        if let Some(pin) = chat.pins.iter_mut().find(|pin| pin.scope == *scope) {
            if !pin.sha256.eq_ignore_ascii_case(sha256) {
                pin.sha256 = sha256.to_owned();
                pin.granted = false;
            }
            return;
        }
        if chat.pins.len() >= PINS_PER_CHAT {
            chat.pins.remove(0);
        }
        chat.pins.push(Pin {
            scope: scope.clone(),
            sha256: sha256.to_owned(),
            granted: false,
        });
    }

    fn forget(&mut self, session: &SessionKey, scope: &InstallRetryScope) {
        if let Some(chat) = self.chats.get_mut(&session.id) {
            if chat.incarnation == session.incarnation {
                chat.pins.retain(|pin| pin.scope != *scope);
            }
        }
    }
}

/// One chat's pinned install archives and the retries a person allowed for
/// them. In memory only.
#[derive(Default)]
pub(super) struct InstallRetryApprovals {
    state: Mutex<State>,
}

impl InstallRetryApprovals {
    /// What the next attempt at `scope` in this chat needs. A poisoned store
    /// plans an ordinary card and never settles.
    pub(super) fn plan(
        &self,
        session: &SessionKey,
        scope: InstallRetryScope,
    ) -> (InstallApproval, InstallTicket) {
        let (approval, revocations) = match self.state.lock() {
            Ok(state) => (
                match state.pin(session, &scope) {
                    Some(pin) if pin.granted => InstallApproval::Granted {
                        sha256: pin.sha256.clone(),
                    },
                    Some(pin) => InstallApproval::Pinned {
                        sha256: pin.sha256.clone(),
                    },
                    None => InstallApproval::Fresh,
                },
                state.revocations(&session.id),
            ),
            Err(_) => (InstallApproval::Fresh, u64::MAX),
        };
        let pinned = match &approval {
            InstallApproval::Fresh => None,
            InstallApproval::Pinned { sha256 } | InstallApproval::Granted { sha256 } => {
                Some(sha256.clone())
            }
        };
        (
            approval,
            InstallTicket {
                session: session.clone(),
                scope,
                revocations,
                pinned,
            },
        )
    }

    /// Register a pinned card's offer under `token`, before the card is
    /// published, so an instant answer finds it. `false` when nothing is pinned.
    pub(super) fn offer(
        &self,
        token: Uuid,
        ticket: &InstallTicket,
        cancellation: &CancellationToken,
    ) -> bool {
        let Some(sha256) = ticket.pinned.clone() else {
            return false;
        };
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        state.offers.insert(
            token,
            Offer {
                session: ticket.session.clone(),
                scope: ticket.scope.clone(),
                sha256,
                cancellation: cancellation.clone(),
            },
        );
        true
    }

    pub(super) fn forget_offer(&self, token: &Uuid) {
        if let Ok(mut state) = self.state.lock() {
            state.offers.remove(token);
        }
    }

    /// A person's "Allow for this session" on a pinned install card. `None`
    /// when `token` is no install offer. The parked card is released through the
    /// proof choke point, and the grant is made only when that card received the
    /// approval.
    pub(super) fn approve_offer(
        &self,
        actions: &PendingUserActions,
        session: &SessionKey,
        token: &Uuid,
        authority: DecisionAuthority,
    ) -> Option<ConfirmationOutcome> {
        let Ok(mut state) = self.state.lock() else {
            return None;
        };
        let (scope, sha256, live) = {
            let offer = state.offers.get(token)?;
            (
                offer.scope.clone(),
                offer.sha256.clone(),
                offer.session == *session && !offer.cancellation.is_cancelled(),
            )
        };
        if !authority.is_proven_person() || !live {
            return Some(ConfirmationOutcome::Unproven);
        }
        // The pin must still stand: success, a changed archive or a revocation
        // since the card was drawn has ended it.
        if state
            .pin(session, &scope)
            .is_none_or(|pin| pin.sha256 != sha256)
        {
            return Some(ConfirmationOutcome::Unknown);
        }
        match actions.resolve_session_approval_offer(&session.id, &token.to_string(), authority) {
            ResolveOutcome::Delivered => {}
            ResolveOutcome::Unproven => return Some(ConfirmationOutcome::Unproven),
            ResolveOutcome::Unknown | ResolveOutcome::Rejected => {
                return Some(ConfirmationOutcome::Unknown)
            }
        }
        state.offers.remove(token);
        if let Some(pin) = state.pin_mut(session, &scope) {
            pin.granted = true;
        }
        Some(ConfirmationOutcome::Delivered)
    }

    /// End the pin and the grant `ticket` was planned under: the archive its
    /// attempt read is not the pinned one, or what the pin was bound to moved.
    /// A revocation since the ticket was taken has ended them already, and a
    /// pin made after it is left alone.
    pub(super) fn end(&self, ticket: &InstallTicket) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.revocations(&ticket.session.id) == ticket.revocations {
            state.forget(&ticket.session, &ticket.scope);
        }
    }

    /// Whether the grant `ticket` was planned under still stands: no
    /// revocation (Stop, the chat's deletion, the agent's removal) came since
    /// the ticket was taken, whether or not it cancelled a turn, and the chat
    /// still allows retries of the same archive for this install. Another
    /// attempt's success or other bytes have ended it otherwise. A poisoned
    /// store answers no, which asks on a card.
    pub(super) fn grant_stands(&self, ticket: &InstallTicket) -> bool {
        let Some(sha256) = ticket.pinned.as_deref() else {
            return false;
        };
        let Ok(state) = self.state.lock() else {
            return false;
        };
        state.revocations(&ticket.session.id) == ticket.revocations
            && state
                .pin(&ticket.session, &ticket.scope)
                .is_some_and(|pin| pin.granted && pin.sha256.eq_ignore_ascii_case(sha256))
    }

    /// Record what an attempt learned. A revocation since the ticket was taken,
    /// or a cancelled turn, leaves everything as the revocation left it.
    pub(super) fn settle(&self, ticket: &InstallTicket, report: &InstallReport, cancelled: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if cancelled || state.revocations(&ticket.session.id) != ticket.revocations {
            return;
        }
        match (
            &report.state,
            ticket.pinned.as_deref(),
            report.archive_sha256.as_deref(),
        ) {
            // Failed after reading the pinned archive, or a first archive: pin
            // it. A pin of the same bytes keeps its grant.
            (InstallState::Failed { .. }, pinned, Some(read))
                if pinned.is_none_or(|pinned| pinned.eq_ignore_ascii_case(read)) =>
            {
                state.pin_archive(&ticket.session, &ticket.scope, read)
            }
            // Failed before any archive was read: nothing learned.
            (InstallState::Failed { .. }, _, None) => {}
            // Success, a changed archive, a cancelled credential card or a
            // missing value: this install's pin and grant end.
            _ => state.forget(&ticket.session, &ticket.scope),
        }
    }

    /// Whether a retry grant for the same registry id and operation stands in
    /// this chat incarnation.
    #[cfg(test)]
    pub(super) fn has_grant_for_call(&self, session: &SessionKey, call: &InstallRetryCall) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        state
            .chats
            .get(&session.id)
            .is_some_and(|chat| chat.incarnation == session.incarnation && chat.grants(call))
    }

    /// The agent's tool loop skips the ordinary card for `call`, made by the
    /// tool request `request_id` on `turn`: when a retry grant for the same
    /// registry id and operation stands in this chat incarnation, admit that
    /// one attempt. Nothing is stored. The loop carries the admission on that
    /// request's own dispatch ([`InstallRetryAdmission::carry`]), where the
    /// extension spends it, checks the whole binding and the archive itself,
    /// and asks again on any change. Only the loop's skip, behind its own
    /// guards, calls this.
    ///
    /// One call holds one admission at a time in a chat incarnation. The loop
    /// admits every call of a reply before any dispatch runs, so a second call
    /// of the same install in that reply, or one made while the first
    /// dispatch still runs, is not admitted: it asks on its ordinary card, as
    /// a call with no grant does. The call is admitted again once the first
    /// admission drops with its dispatch.
    pub(super) fn admit(
        &self,
        session: &SessionKey,
        call: &InstallRetryCall,
        request_id: &str,
        turn: &CancellationToken,
    ) -> Option<InstallRetryAdmission> {
        let mut state = self.state.lock().ok()?;
        let chat = state.chats.get(&session.id)?;
        if chat.incarnation != session.incarnation || turn.is_cancelled() || !chat.grants(call) {
            return None;
        }
        state
            .in_flight
            .retain(|entry| entry.admission.strong_count() > 0);
        if state
            .in_flight
            .iter()
            .any(|entry| entry.session == *session && entry.call == *call)
        {
            return None;
        }
        let in_flight = Arc::new(());
        state.in_flight.push(InFlight {
            session: session.clone(),
            call: call.clone(),
            admission: Arc::downgrade(&in_flight),
        });
        Some(InstallRetryAdmission {
            session: session.clone(),
            call: call.clone(),
            request_id: request_id.to_owned(),
            turn: turn.clone(),
            spent: AtomicBool::new(false),
            _in_flight: in_flight,
        })
    }

    /// End every pin, grant and offer of `session_id`: Stop, deletion or the
    /// agent's removal.
    pub(super) fn revoke(&self, session_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.chats.remove(session_id);
        state
            .offers
            .retain(|_, offer| offer.session.id != session_id);
        *state.revocations.entry(session_id.to_owned()).or_default() += 1;
    }
}

/// An inert registry entry, for tests elsewhere in the agent.
#[cfg(test)]
pub(super) fn fixture_descriptor() -> MarketplaceExtensionDescriptor {
    MarketplaceExtensionDescriptor {
        registry_id: "retry-fixture".into(),
        extension_name: "retry-fixture".into(),
        advertises_name: true,
        name: "Retry Fixture".into(),
        organization: "Example".into(),
        version: "v1.0.0".into(),
        description: "Inert fixture".into(),
        tags: vec!["fixture".into()],
        download_url: url::Url::parse(
            "https://example.invalid/releases/download/v1.0.0/retry-fixture.brxt",
        )
        .unwrap(),
        filename: "retry-fixture.brxt".into(),
        license: "Apache-2.0".into(),
        privacy: crate::privacy::ProviderTier::Public,
        // Any institution, by its default: this module only carries a registry
        // entry's affiliation and never names or compares one
        // (`tests/privacy_capability.rs` keeps that list of files short).
        affiliation: Default::default(),
    }
}

/// The scope of [`fixture_descriptor`]'s install, attached, under `destination`.
#[cfg(test)]
pub(super) fn fixture_scope(destination: &Path) -> InstallRetryScope {
    InstallRetryScope::at(
        &fixture_descriptor(),
        InstallRetryCall {
            registry_id: "retry-fixture".into(),
            attach: true,
        },
        destination.to_path_buf(),
    )
}

/// [`fixture_scope`]'s call.
#[cfg(test)]
pub(super) fn fixture_call() -> InstallRetryCall {
    InstallRetryCall {
        registry_id: "retry-fixture".into(),
        attach: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pending_user_action::{ToolApprovalRequest, UserActionOutcome, UserActionRequest};
    use std::sync::Arc;

    fn descriptor() -> MarketplaceExtensionDescriptor {
        fixture_descriptor()
    }

    fn call(attach: bool) -> InstallRetryCall {
        InstallRetryCall {
            registry_id: "retry-fixture".into(),
            attach,
        }
    }

    fn scope_at(destination: &Path) -> InstallRetryScope {
        InstallRetryScope::at(&descriptor(), call(true), destination.to_path_buf())
    }

    fn key(id: &str, incarnation: i64) -> SessionKey {
        SessionKey {
            id: id.into(),
            incarnation,
        }
    }

    fn report(state: InstallState, archive: Option<&str>) -> InstallReport {
        InstallReport {
            install_id: "install-fixture".into(),
            state,
            extension_name: None,
            display_name: None,
            configured_keys: Vec::new(),
            skills: Vec::new(),
            enabled: false,
            operator_pinned_off: false,
            archive_sha256: archive.map(str::to_owned),
            dependencies_unpinned: false,
            registry_notice: None,
        }
    }

    fn failed(archive: Option<&str>) -> InstallReport {
        report(
            InstallState::Failed {
                reason: "inert failure".into(),
            },
            archive,
        )
    }

    const FIRST: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const OTHER: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn pinned_card() -> UserActionRequest {
        UserActionRequest::ToolApproval(ToolApprovalRequest {
            tool_name: "install_extension".into(),
            arguments: JsonObject::new(),
            prompt: None,
            risk: None,
            preview: None,
            requires_user_proof: true,
        })
    }

    /// Plan, settle a failure, and park the pinned card's offer: what a chat
    /// holds just before a person answers the second card.
    fn pinned_offer(
        approvals: &InstallRetryApprovals,
        actions: &Arc<PendingUserActions>,
        session: &SessionKey,
        scope: &InstallRetryScope,
        cancellation: &CancellationToken,
    ) -> (Uuid, crate::pending_user_action::PendingUserAction) {
        let (_, first) = approvals.plan(session, scope.clone());
        approvals.settle(&first, &failed(Some(FIRST)), false);
        let (approval, ticket) = approvals.plan(session, scope.clone());
        assert_eq!(
            approval,
            InstallApproval::Pinned {
                sha256: FIRST.into()
            }
        );
        let token = Uuid::new_v4();
        assert!(approvals.offer(token, &ticket, cancellation));
        let parked =
            actions.park_offering_session_approval(&session.id, pinned_card(), &token.to_string());
        (token, parked)
    }

    #[test]
    fn a_failed_attempt_pins_its_archive_and_the_next_card_shows_it() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("pin-chat", 1);
        let approvals = InstallRetryApprovals::default();

        let (first, ticket) = approvals.plan(&session, scope.clone());
        assert_eq!(first, InstallApproval::Fresh);
        assert_eq!(ticket.pinned(), None);
        // A failure before any archive was read teaches nothing.
        approvals.settle(&ticket, &failed(None), false);
        assert_eq!(
            approvals.plan(&session, scope.clone()).0,
            InstallApproval::Fresh
        );

        approvals.settle(&ticket, &failed(Some(FIRST)), false);
        let (second, ticket) = approvals.plan(&session, scope.clone());
        assert_eq!(
            second,
            InstallApproval::Pinned {
                sha256: FIRST.into()
            }
        );
        assert_eq!(ticket.pinned(), Some(FIRST));
        let fields = scope.card_fields(FIRST);
        for field in [
            "operation",
            "destinationProfile",
            "extensionId",
            "version",
            "origin",
            "archive",
            "lastAttemptArchiveSha256",
            "allowForThisSessionCovers",
            "installedNow",
        ] {
            assert!(fields.contains_key(field), "{field}");
        }
        assert_eq!(fields["lastAttemptArchiveSha256"], FIRST);
        assert_eq!(fields["installedNow"], "nothing");
        // A pin is not a grant: the ordinary card still shows.
        assert!(!approvals.has_grant_for_call(&session, &call(true)));
    }

    #[tokio::test]
    async fn only_a_proven_answer_in_the_same_chat_incarnation_grants_retries() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("grant-chat", 7);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let cancellation = CancellationToken::new();
        let (token, parked) = pinned_offer(&approvals, &actions, &session, &scope, &cancellation);
        let proven = DecisionAuthority::for_test_proven();

        // An unproven surface (a served browser, a model posting through HTTP).
        assert_eq!(
            approvals.approve_offer(&actions, &session, &token, DecisionAuthority::unproven()),
            Some(ConfirmationOutcome::Unproven)
        );
        // Another incarnation of the same chat id, and another chat.
        assert_eq!(
            approvals.approve_offer(&actions, &key("grant-chat", 8), &token, proven),
            Some(ConfirmationOutcome::Unproven)
        );
        assert_eq!(
            approvals.approve_offer(&actions, &key("another-chat", 7), &token, proven),
            Some(ConfirmationOutcome::Unproven)
        );
        // An unknown token is not an install offer at all.
        assert_eq!(
            approvals.approve_offer(&actions, &session, &Uuid::new_v4(), proven),
            None
        );
        assert!(actions.is_pending(parked.id()));
        assert!(!approvals.has_grant_for_call(&session, &call(true)));

        assert_eq!(
            approvals.approve_offer(&actions, &session, &token, proven),
            Some(ConfirmationOutcome::Delivered)
        );
        assert!(!actions.is_pending(parked.id()));
        assert_eq!(
            parked.wait(std::time::Duration::from_secs(5), None).await,
            UserActionOutcome::Approved {
                permission: crate::permission::Permission::AllowOnce
            }
        );
        // One use: a replay finds no offer.
        assert_eq!(
            approvals.approve_offer(&actions, &session, &token, proven),
            None
        );

        assert_eq!(
            approvals.plan(&session, scope.clone()).0,
            InstallApproval::Granted {
                sha256: FIRST.into()
            }
        );
        assert!(approvals.has_grant_for_call(&session, &call(true)));
        // Never across chats or incarnations, nor for the other operation.
        assert!(!approvals.has_grant_for_call(&key("grant-chat", 8), &call(true)));
        assert!(!approvals.has_grant_for_call(&key("another-chat", 7), &call(true)));
        assert!(!approvals.has_grant_for_call(&session, &call(false)));
        assert_eq!(
            approvals.plan(&key("grant-chat", 8), scope.clone()).0,
            InstallApproval::Fresh
        );
    }

    #[tokio::test]
    async fn a_grant_binds_the_archive_the_destination_and_the_whole_install() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("binding-chat", 3);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let cancellation = CancellationToken::new();
        let (token, _parked) = pinned_offer(&approvals, &actions, &session, &scope, &cancellation);
        assert_eq!(
            approvals.approve_offer(
                &actions,
                &session,
                &token,
                DecisionAuthority::for_test_proven()
            ),
            Some(ConfirmationOutcome::Delivered)
        );

        // Another destination profile.
        let elsewhere = tempfile::tempdir().unwrap();
        assert_eq!(
            approvals.plan(&session, scope_at(elsewhere.path())).0,
            InstallApproval::Fresh
        );
        // Another version, origin or archive name of the entry.
        let mut newer = descriptor();
        newer.version = "v1.0.1".into();
        newer.download_url =
            url::Url::parse("https://example.invalid/releases/download/v1.0.1/retry-fixture.brxt")
                .unwrap();
        assert_eq!(
            approvals
                .plan(
                    &session,
                    InstallRetryScope::at(&newer, call(true), destination.path().to_path_buf())
                )
                .0,
            InstallApproval::Fresh
        );
        // The other operation.
        assert_eq!(
            approvals
                .plan(
                    &session,
                    InstallRetryScope::at(
                        &descriptor(),
                        call(false),
                        destination.path().to_path_buf()
                    )
                )
                .0,
            InstallApproval::Fresh
        );
        // Another local installation: a folder appeared under the destination.
        std::fs::create_dir(destination.path().join("retry-fixture")).unwrap();
        let installed = scope_at(destination.path());
        assert_ne!(installed, scope);
        assert_eq!(
            approvals.plan(&session, installed).0,
            InstallApproval::Fresh
        );
        std::fs::remove_dir(destination.path().join("retry-fixture")).unwrap();

        // Another archive: the attempt read other bytes, so the pin and the
        // grant end and the next attempt asks afresh.
        let (granted, ticket) = approvals.plan(&session, scope.clone());
        assert_eq!(
            granted,
            InstallApproval::Granted {
                sha256: FIRST.into()
            }
        );
        approvals.settle(&ticket, &failed(Some(OTHER)), false);
        assert_eq!(
            approvals.plan(&session, scope.clone()).0,
            InstallApproval::Fresh
        );
        assert!(!approvals.has_grant_for_call(&session, &call(true)));
    }

    #[tokio::test]
    async fn success_cancellation_and_revocation_end_the_grant() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let proven = DecisionAuthority::for_test_proven();
        let grant = |session: &SessionKey| {
            if matches!(
                approvals.plan(session, scope.clone()).0,
                InstallApproval::Granted { .. }
            ) {
                return;
            }
            let cancellation = CancellationToken::new();
            let (token, _parked) =
                pinned_offer(&approvals, &actions, session, &scope, &cancellation);
            assert_eq!(
                approvals.approve_offer(&actions, session, &token, proven),
                Some(ConfirmationOutcome::Delivered)
            );
        };

        // A retry that failed again on the same bytes keeps its grant.
        let session = key("lifecycle-chat", 1);
        grant(&session);
        let (_, ticket) = approvals.plan(&session, scope.clone());
        approvals.settle(&ticket, &failed(Some(FIRST)), false);
        assert!(approvals.has_grant_for_call(&session, &call(true)));

        for ending in [
            InstallState::Attached,
            InstallState::Installed,
            InstallState::Cancelled,
            InstallState::NeedsCredentials {
                keys: vec!["FIXTURE_KEY".into()],
            },
        ] {
            grant(&session);
            let (_, ticket) = approvals.plan(&session, scope.clone());
            approvals.settle(&ticket, &report(ending.clone(), Some(FIRST)), false);
            assert_eq!(
                approvals.plan(&session, scope.clone()).0,
                InstallApproval::Fresh,
                "{ending:?}"
            );
        }

        // Stop (or deletion) during an attempt: the attempt cannot pin again on
        // its way out, cancelled or not.
        for cancelled in [false, true] {
            grant(&session);
            let (_, ticket) = approvals.plan(&session, scope.clone());
            approvals.revoke(&session.id);
            approvals.settle(&ticket, &failed(Some(FIRST)), cancelled);
            assert_eq!(
                approvals.plan(&session, scope.clone()).0,
                InstallApproval::Fresh
            );
            assert!(!approvals.has_grant_for_call(&session, &call(true)));
        }

        // A cancelled turn never pins.
        let (_, ticket) = approvals.plan(&session, scope.clone());
        approvals.settle(&ticket, &failed(Some(FIRST)), true);
        assert_eq!(
            approvals.plan(&session, scope.clone()).0,
            InstallApproval::Fresh
        );
    }

    /// Bring `scope` in `session` to a standing grant, through the door.
    fn granted(
        approvals: &InstallRetryApprovals,
        actions: &Arc<PendingUserActions>,
        session: &SessionKey,
        scope: &InstallRetryScope,
    ) {
        let (token, _parked) = pinned_offer(
            approvals,
            actions,
            session,
            scope,
            &CancellationToken::new(),
        );
        assert_eq!(
            approvals.approve_offer(
                actions,
                session,
                &token,
                DecisionAuthority::for_test_proven()
            ),
            Some(ConfirmationOutcome::Delivered)
        );
    }

    /// What an attempt that showed no card asks before it goes on: whether the
    /// grant its ticket was planned under still stands. A revocation (Stop,
    /// the chat's deletion, the agent's removal) ends it whether or not a turn
    /// was cancelled, and a grant made again after it is not the one the
    /// ticket holds. Another attempt's success or other bytes end it too. A
    /// retry that failed again on the same bytes keeps it.
    #[tokio::test]
    async fn a_tickets_grant_stands_until_a_revocation_or_its_pin_ends() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("standing-chat", 9);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());

        // No pin, and a pin a person has not allowed retries of: no grant.
        let (_, fresh) = approvals.plan(&session, scope.clone());
        assert!(!approvals.grant_stands(&fresh));
        approvals.settle(&fresh, &failed(Some(FIRST)), false);
        let (_, pinned) = approvals.plan(&session, scope.clone());
        assert!(!approvals.grant_stands(&pinned));

        // Granted, it stands, and a retry that failed again on the same bytes
        // keeps it.
        granted(&approvals, &actions, &session, &scope);
        let (_, ticket) = approvals.plan(&session, scope.clone());
        assert!(approvals.grant_stands(&ticket));
        let (_, again) = approvals.plan(&session, scope.clone());
        approvals.settle(&again, &failed(Some(FIRST)), false);
        assert!(approvals.grant_stands(&ticket));
        // Never for another chat incarnation of the same id.
        let (_, elsewhere) = approvals.plan(&key("standing-chat", 10), scope.clone());
        assert!(!approvals.grant_stands(&elsewhere));

        // A revocation ends it, and a grant made again afterwards is another.
        approvals.revoke(&session.id);
        assert!(!approvals.grant_stands(&ticket));
        granted(&approvals, &actions, &session, &scope);
        assert!(!approvals.grant_stands(&ticket));

        // Another attempt's success ends it.
        let (_, ticket) = approvals.plan(&session, scope.clone());
        assert!(approvals.grant_stands(&ticket));
        let (_, success) = approvals.plan(&session, scope.clone());
        approvals.settle(
            &success,
            &report(InstallState::Installed, Some(FIRST)),
            false,
        );
        assert!(!approvals.grant_stands(&ticket));

        // Another attempt that read other bytes ends it.
        granted(&approvals, &actions, &session, &scope);
        let (_, ticket) = approvals.plan(&session, scope.clone());
        assert!(approvals.grant_stands(&ticket));
        let (_, other) = approvals.plan(&session, scope.clone());
        approvals.settle(&other, &failed(Some(OTHER)), false);
        assert!(!approvals.grant_stands(&ticket));
    }

    /// What the extension does with the admission its dispatch holds: spend it
    /// once, first, and find nothing on a second ask.
    async fn spend_once(session: SessionKey) -> bool {
        InstallRetryAdmission::take(&session, &call(true))
            && !InstallRetryAdmission::take(&session, &call(true))
    }

    /// The tool loop admits an attempt only behind a standing grant for the
    /// same call, in the same chat incarnation, on a live turn, and the
    /// admission names the request it was made for. Admitting stores nothing,
    /// so Stop leaves nothing behind to end.
    #[tokio::test]
    async fn an_admission_is_made_only_behind_a_standing_grant() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("admission-chat", 4);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let turn = CancellationToken::new();
        let admit = |session: &SessionKey, call: InstallRetryCall, turn: &CancellationToken| {
            approvals.admit(session, &call, "request-a", turn)
        };

        // No pin, and a pin alone, admit nothing.
        assert!(admit(&session, call(true), &turn).is_none());
        let (token, _parked) = pinned_offer(&approvals, &actions, &session, &scope, &turn);
        assert!(admit(&session, call(true), &turn).is_none(), "a pin alone");
        assert_eq!(
            approvals.approve_offer(
                &actions,
                &session,
                &token,
                DecisionAuthority::for_test_proven()
            ),
            Some(ConfirmationOutcome::Delivered)
        );

        // Never for the other operation, another incarnation or a stopped turn.
        assert!(admit(&session, call(false), &turn).is_none());
        assert!(admit(&key("admission-chat", 5), call(true), &turn).is_none());
        let stopped = CancellationToken::new();
        stopped.cancel();
        assert!(admit(&session, call(true), &stopped).is_none());

        // Behind the grant: one admission, for exactly this request.
        let admission = admit(&session, call(true), &turn).expect("a granted call is admitted");
        assert_eq!(admission.request_id(), "request-a");

        // Stop ends the grant, and nothing admits after it.
        approvals.revoke(&session.id);
        assert!(admit(&session, call(true), &turn).is_none());
        drop(admission);
    }

    /// An admission is spent only while the dispatch that holds it runs, once,
    /// for its own call in its own chat incarnation, on a live turn. Another
    /// door (the coding-agent bridge, a script, a sibling future in the same
    /// task) never finds it, and nothing is left once its dispatch returns.
    #[tokio::test]
    async fn an_admission_is_spent_once_and_only_inside_its_own_dispatch() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("admission-chat", 4);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let turn = CancellationToken::new();
        granted(&approvals, &actions, &session, &scope);
        let admit = |request: &str, turn: &CancellationToken| {
            approvals
                .admit(&session, &call(true), request, turn)
                .expect("a granted call is admitted")
        };
        let take = |session: &SessionKey, call: &InstallRetryCall| {
            InstallRetryAdmission::take(session, call)
        };

        // Made, but held by no dispatch: nothing outside it can spend it.
        let held = admit("request-a", &turn);
        assert!(!take(&session, &call(true)));

        // Inside its dispatch: never for another call, incarnation or chat (and
        // those asks do not use it up), then once for its own call.
        let spent = held
            .scope(async {
                let refused = [
                    take(&session, &call(false)),
                    take(&key("admission-chat", 5), &call(true)),
                    take(&key("another-chat", 4), &call(true)),
                ];
                (
                    refused,
                    take(&session, &call(true)),
                    take(&session, &call(true)),
                )
            })
            .await;
        assert_eq!(spent, ([false; 3], true, false));
        // Its dispatch returned: nothing is left to spend.
        assert!(!take(&session, &call(true)));

        // A future polled beside the dispatch, in the same task, holds none.
        let (inside, beside) = tokio::join!(
            admit("request-a", &turn).scope(async {
                tokio::task::yield_now().await;
                take(&session, &call(true))
            }),
            async { take(&session, &call(true)) }
        );
        assert!(inside && !beside);

        // Two dispatches, one after the other, each spend their own admission,
        // once.
        assert!(
            admit("request-a", &turn)
                .scope(spend_once(session.clone()))
                .await
        );
        assert!(
            admit("request-b", &turn)
                .scope(spend_once(session.clone()))
                .await
        );

        // A turn stopped before the handler asks spends nothing.
        let ended = CancellationToken::new();
        let admission = admit("request-c", &ended);
        ended.cancel();
        assert!(!admission.scope(async { take(&session, &call(true)) }).await);
    }

    /// One install call holds at most one admission at a time in a chat
    /// incarnation. Two calls of the same install in one reply are both
    /// admitted before either dispatch runs, so the second would skip its card
    /// beside the first: it is not admitted, and asks on its ordinary card, as
    /// a call with no grant does. The next call is admitted once the first
    /// dispatch has ended, spent or refused.
    #[tokio::test]
    async fn one_install_call_is_admitted_once_at_a_time() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("in-flight-chat", 6);
        let other = key("in-flight-other-chat", 6);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let turn = CancellationToken::new();
        granted(&approvals, &actions, &session, &scope);
        granted(&approvals, &actions, &other, &scope);
        let admit = |session: &SessionKey, request: &str| {
            approvals.admit(session, &call(true), request, &turn)
        };

        // The first call is admitted. A second call of the same install, while
        // the first is in flight, is not. Another chat's grant is its own.
        let first = admit(&session, "request-a").expect("a granted call is admitted");
        assert!(
            admit(&session, "request-b").is_none(),
            "a second call of the same install while the first is in flight"
        );
        let beside = admit(&other, "request-c").expect("another chat's call is its own");
        drop(beside);

        // Spent, the admission is still in flight until its dispatch ends.
        let mut dispatch =
            Box::pin(first.scope(async { InstallRetryAdmission::take(&session, &call(true)) }));
        assert!((&mut dispatch).await, "the dispatch spends its admission");
        assert!(
            admit(&session, "request-b").is_none(),
            "a call while the first dispatch still runs"
        );
        drop(dispatch);
        let next = admit(&session, "request-b").expect("admitted once the first dispatch ended");

        // A dispatch refused before its handler releases it at once.
        let refused = next.carry(Err(ErrorData::new(
            rmcp::model::ErrorCode::INVALID_REQUEST,
            "refused fixture",
            None,
        )));
        assert!(refused.is_err());
        assert!(
            admit(&session, "request-c").is_some(),
            "admitted once the refused dispatch dropped its admission"
        );
    }

    /// The tool loop carries an admission on the result of the dispatch it was
    /// made for. A dispatch refused before its handler drops it at once, and a
    /// result that ran leaves nothing behind it.
    #[tokio::test]
    async fn a_carried_admission_ends_with_its_dispatch() {
        use super::super::tool_execution::ToolCallResult;
        use futures::FutureExt;
        use rmcp::model::{CallToolResult, ErrorCode, ErrorData};
        use std::sync::atomic::{AtomicBool, Ordering};

        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("admission-chat", 4);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let turn = CancellationToken::new();
        granted(&approvals, &actions, &session, &scope);
        let admit = |request: &str| {
            approvals
                .admit(&session, &call(true), request, &turn)
                .expect("a granted call is admitted")
        };

        // Refused before the handler was reached: nothing is left.
        let refused = admit("request-a").carry(Err(ErrorData::new(
            ErrorCode::INVALID_REQUEST,
            "refused fixture",
            None,
        )));
        assert!(refused.is_err());
        assert!(!InstallRetryAdmission::take(&session, &call(true)));

        // Dispatched: the handler, run by the result, spends it there.
        let spent = Arc::new(AtomicBool::new(false));
        let handler = {
            let spent = spent.clone();
            let session = session.clone();
            async move {
                spent.store(
                    InstallRetryAdmission::take(&session, &call(true)),
                    Ordering::SeqCst,
                );
                Ok::<_, ErrorData>(CallToolResult::success(Vec::new()))
            }
        };
        let Ok(carried) = admit("request-b").carry(Ok(ToolCallResult {
            result: Box::new(handler.boxed()),
            notification_stream: None,
        })) else {
            panic!("a dispatched call keeps its result");
        };
        assert!(!InstallRetryAdmission::take(&session, &call(true)));
        assert!(carried.result.await.is_ok());
        assert!(spent.load(Ordering::SeqCst));
        assert!(!InstallRetryAdmission::take(&session, &call(true)));
    }

    /// The admission rides only its dispatch's result
    /// ([`InstallRetryAdmission::carry`]), the future the extension's handler
    /// runs in, and the handler spends it first. Nothing moves an admitted
    /// install's handler onto another task, where it would hold none: an
    /// install can never be started in the background, and a call that carries
    /// the background option is not an exact install call, so the loop never
    /// admits one.
    #[test]
    fn an_admitted_install_never_runs_on_another_task() {
        use super::super::reply_parts::{can_request_background, BACKGROUND_FIELD};

        assert!(!can_request_background(INSTALL_EXTENSION_TOOL));
        let mut arguments = serde_json::json!({"registry_id": "retry-fixture"})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(
            InstallRetryCall::exact(INSTALL_EXTENSION_TOOL, &arguments),
            Some(call(true))
        );
        arguments.insert(BACKGROUND_FIELD.to_owned(), Value::Bool(true));
        assert_eq!(
            InstallRetryCall::exact(INSTALL_EXTENSION_TOOL, &arguments),
            None
        );
    }

    #[tokio::test]
    async fn an_offer_ends_with_its_turn_its_pin_or_a_revocation() {
        let destination = tempfile::tempdir().unwrap();
        let scope = scope_at(destination.path());
        let session = key("offer-chat", 2);
        let approvals = InstallRetryApprovals::default();
        let actions = Arc::new(PendingUserActions::default());
        let proven = DecisionAuthority::for_test_proven();

        // The turn was stopped while the card waited.
        let cancellation = CancellationToken::new();
        let (token, parked) = pinned_offer(&approvals, &actions, &session, &scope, &cancellation);
        cancellation.cancel();
        assert_eq!(
            approvals.approve_offer(&actions, &session, &token, proven),
            Some(ConfirmationOutcome::Unproven)
        );
        assert!(actions.is_pending(parked.id()));
        assert!(!approvals.has_grant_for_call(&session, &call(true)));

        // The chat was revoked (Stop, deletion) while the card waited.
        let cancellation = CancellationToken::new();
        let (token, parked) = pinned_offer(&approvals, &actions, &session, &scope, &cancellation);
        approvals.revoke(&session.id);
        assert_eq!(
            approvals.approve_offer(&actions, &session, &token, proven),
            None
        );
        assert!(actions.is_pending(parked.id()));
        assert!(!approvals.has_grant_for_call(&session, &call(true)));

        // Another attempt at the same install ended the pin (it succeeded)
        // while this card waited: the offer grants nothing.
        let cancellation = CancellationToken::new();
        let (token, parked) = pinned_offer(&approvals, &actions, &session, &scope, &cancellation);
        let (_, other_attempt) = approvals.plan(&session, scope.clone());
        approvals.settle(
            &other_attempt,
            &report(InstallState::Installed, Some(FIRST)),
            false,
        );
        assert_eq!(
            approvals.approve_offer(&actions, &session, &token, proven),
            Some(ConfirmationOutcome::Unknown)
        );
        assert!(actions.is_pending(parked.id()));
        assert!(!approvals.has_grant_for_call(&session, &call(true)));
        approvals.forget_offer(&token);

        // The card's own Allow once answered it: the offer is gone with it.
        let cancellation = CancellationToken::new();
        let (token, parked) = pinned_offer(&approvals, &actions, &session, &scope, &cancellation);
        assert_eq!(
            actions.resolve_in_session(
                &session.id,
                parked.id(),
                UserActionOutcome::Approved {
                    permission: crate::permission::Permission::AllowOnce
                },
                proven,
            ),
            ResolveOutcome::Delivered
        );
        approvals.forget_offer(&token);
        assert_eq!(
            approvals.approve_offer(&actions, &session, &token, proven),
            None
        );
        assert!(!approvals.has_grant_for_call(&session, &call(true)));
    }

    #[test]
    fn only_the_ordinary_permission_ask_on_an_exact_install_call_is_eligible() {
        use crate::tool_inspection::InspectionAction;
        let inspection = |name: &str, action: InspectionAction| InspectionResult {
            tool_request_id: "request-a".into(),
            action,
            reason: String::new(),
            confidence: 1.0,
            inspector_name: name.into(),
            finding_id: None,
        };
        let ordinary = inspection("permission", InspectionAction::RequireApproval(None));
        let eligible = |tool: &str, arguments: Value, results: &[InspectionResult]| {
            InstallRetryCall::ordinary_prompt(
                tool,
                arguments.as_object().unwrap(),
                "request-a",
                results,
            )
        };
        assert_eq!(
            eligible(
                INSTALL_EXTENSION_TOOL,
                serde_json::json!({"registry_id": "retry-fixture"}),
                std::slice::from_ref(&ordinary)
            ),
            Some(call(true))
        );
        assert_eq!(
            eligible(
                INSTALL_EXTENSION_TOOL,
                serde_json::json!({"registryId": "retry-fixture", "enable": false}),
                std::slice::from_ref(&ordinary)
            ),
            Some(call(false))
        );
        let args = serde_json::json!({"registry_id": "retry-fixture"});
        assert_eq!(
            eligible(
                "extensionmanager__delete_extension_package",
                args.clone(),
                std::slice::from_ref(&ordinary)
            ),
            None
        );
        assert_eq!(
            eligible(
                INSTALL_EXTENSION_TOOL,
                serde_json::json!({"registry_id": "retry-fixture", "extra": true}),
                std::slice::from_ref(&ordinary)
            ),
            None
        );
        assert_eq!(eligible(INSTALL_EXTENSION_TOOL, args.clone(), &[]), None);
        assert_eq!(
            eligible(
                INSTALL_EXTENSION_TOOL,
                args.clone(),
                &[
                    ordinary.clone(),
                    inspection("managed", InspectionAction::RequireApproval(None))
                ]
            ),
            None
        );
        assert_eq!(
            eligible(
                INSTALL_EXTENSION_TOOL,
                args.clone(),
                &[inspection(
                    "permission",
                    InspectionAction::RequireApproval(Some("Always confirm".into()))
                )]
            ),
            None
        );
        assert_eq!(
            eligible(
                INSTALL_EXTENSION_TOOL,
                args,
                &[inspection("permission", InspectionAction::Deny)]
            ),
            None
        );
    }
}
