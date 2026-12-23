//! D-KEEPALIVE: an idle Crew connection stays up, and one that is gone is noticed.
//!
//! The broker drops a bridge that sends nothing for 300 s (`serve_client`'s read timeout in
//! `biorouter-crew/src/broker.rs`), and nothing observes while Crew is off screen (Q2-01). So
//! while a bridge is this connection's live one, a task started by the connect sends `hello` over
//! it whenever it has been idle for [`KeepaliveTiming::idle`], well inside those 300 s. The answer
//! is verified exactly as a refresh verifies it (the pinned workspace key and node, over a fresh
//! nonce), so it is also a check that the bridge still reaches the workspace it pinned. It needs
//! no device key and writes nothing to the workspace.
//!
//! **An ended bridge is noticed within [`KeepaliveTiming::ended_check`] (Q4-08).** Between ticks
//! the task looks, every few seconds, at whether its bridge's `ssh` has exited: local process
//! state, nothing is sent.
//!
//! **A bridge found gone is retired, and the keeper dials again** (`keeper.rs` says when,
//! `dial.rs` how). Whoever finds it does the same: this task, a request that finds it before
//! writing, or a request it broke under ([`CrewManager::retire_dropped`]). That request is never
//! sent again: its outcome is unknown.
//!
//! **A request never dials and never checks a bridge itself** ([`CrewManager::live_bridge`]).
//! One that finds the bridge gone, or unused for longer than
//! [`KeepaliveTiming::probe_before_use`] (this computer slept), waits up to
//! [`KeepaliveTiming::request_wait`] for the keeper's dial, or for a check that goes on without
//! it, and is then told that the connection is coming back, with nothing sent.
//!
//! Only a bridge that is **gone** is dialled again. A heartbeat the bridge carried and whose
//! answer was refused (a different node, a `hello` that lost the v2 signature it had, one that
//! does not verify, the broker refusing it) says nothing about the network: another dial would
//! only take a second answer from the same place, and `connect` accepts a v1-only `hello`, so a
//! downgrade the refresh path refuses would be adopted without a word. That refusal is final
//! instead: the bridge is retired with it, and it is left showing.
//!
//! **A membership that ended stops everything (Q3-12).** A heartbeat is a keyless `hello`, so
//! it cannot see that the workspace revoked this computer: a revoked device's bridge used to be
//! heartbeated and re-dialled indefinitely, and read `connected`, while every read was refused.
//! Now a person-signed request the workspace refuses because it no longer knows this device
//! (`unauthorized: unknown device`, a device whose account is gone, `principal_revoked`) is
//! identity-final, like a workspace that no longer verifies: the bridge is retired (so its
//! keepalive ends), and the connection reads disconnected with [`MEMBERSHIP_ENDED`] beside its
//! `last_error`. Nothing dials it again by itself; a person's Connect still may, and verifies
//! from scratch. Only a device the workspace accepted in this process can have a membership that
//! *ended*: one it never knew is still joining (the join page keeps its bridge up while the host
//! approves), and its refusals change nothing here. So that a revocation is noticed without
//! waiting for someone to use Crew, every dial of the keeper that connects such a device is
//! followed by one person-signed read.
//!
//! **A deleted workspace stops everything too (L6, L7).** When its host deletes it, the
//! workspace's server answers `workspace_deleted` for 30 s, then erases it and stops, leaving a
//! tombstone where its socket was. A member whose daemon sent nothing in those 30 s (the
//! heartbeat waits [`KeepaliveTiming::idle`]), or who was offline, used to meet only a server
//! that was not running. Now a dial whose bridge reads the tombstone
//! ([`SshFailureKind::WorkspaceDeleted`](super::SshFailureKind)), a verified `hello` that says
//! `deleted`, and a request the workspace refuses as deleted each mark the connection deleted:
//! nothing dials it again (a person's Connect included), and every request is answered
//! `crew_workspace_deleted`.

use super::keeper::Kind;
use super::stay_connected::Ended;
use super::{
    keeper, transport, CancellationToken, CrewManager, SshFailure, WorkspaceIdentityError,
};
use anyhow::Result;
use std::collections::HashMap;
use std::sync::{Arc, PoisonError, Weak};
use std::time::Duration;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

/// How the keepalive paces itself. The defaults keep every idle gap under the broker's 300 s:
/// a bridge idle for `idle` is noticed within `tick`, so the longest silence is about 150 s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeepaliveTiming {
    /// How often the keepalive task looks at its bridge.
    pub tick: Duration,
    /// How long a bridge may sit idle before a heartbeat is sent.
    pub idle: Duration,
    /// A bridge idle this long (the heartbeat was not running: this computer slept) is checked
    /// with a heartbeat before a request is written to it.
    pub probe_before_use: Duration,
    /// How long a request waits for a connection that is coming back, or for that check.
    pub request_wait: Duration,
    /// The gaps after the first dials that failed for a network reason.
    pub retry_delays: [Duration; 3],
    /// Once `retry_delays` are spent, how often to try again, without end (Q3-11).
    pub late_retry_every: Duration,
    /// While the last try met no workspace server (`crew_broker_not_running`: the host stopped
    /// or restarted it, or its computer rebooted), how often to try again at first instead of
    /// the growing gaps (T3-BE-15): its host restarting it is the likely next event.
    pub broker_down_every: Duration,
    /// How often, between ticks, the keepalive checks whether its bridge's `ssh` has exited:
    /// local process state only, never a request (Q4-08).
    pub ended_check: Duration,
    /// The first gap before an unconfirmed revocation is asked again while the connection
    /// stays up (F3, `revocation.rs`); each later gap doubles.
    pub revocation_retry_first: Duration,
    /// The largest gap between those tries.
    pub revocation_retry_max: Duration,
    /// How long a connection the person does not want stays up for a look at it.
    pub look_for: Duration,
}

impl Default for KeepaliveTiming {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(30),
            idle: Duration::from_secs(120),
            probe_before_use: Duration::from_secs(170),
            request_wait: Duration::from_secs(4),
            retry_delays: [
                Duration::from_secs(20),
                Duration::from_secs(60),
                Duration::from_secs(180),
            ],
            late_retry_every: Duration::from_secs(5 * 60),
            broker_down_every: Duration::from_secs(30),
            ended_check: Duration::from_secs(5),
            revocation_retry_first: Duration::from_secs(5),
            revocation_retry_max: Duration::from_secs(5 * 60),
            look_for: Duration::from_secs(20),
        }
    }
}

impl KeepaliveTiming {
    /// How long the keepalive sleeps between looks at its bridge: [`Self::ended_check`], never
    /// longer than a tick, and never zero.
    fn nap(&self) -> Duration {
        let nap = if self.ended_check.is_zero() {
            self.tick
        } else {
            self.ended_check.min(self.tick)
        };
        nap.max(Duration::from_millis(1))
    }
}

/// How often a request that waits for its bridge looks again.
pub(super) const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// `id`'s published bridge, held for one request.
pub(super) struct LiveBridge {
    pub(super) bridge: Arc<Mutex<transport::Transport>>,
    pub(super) held: OwnedMutexGuard<transport::Transport>,
}

/// How long one request has left to wait, from its first wait on.
pub(super) struct Patience {
    limit: Duration,
    until: Option<Instant>,
}

impl Patience {
    fn left(&mut self) -> Duration {
        let now = Instant::now();
        let until = *self.until.get_or_insert(now + self.limit);
        until.saturating_duration_since(now)
    }
}

/// What a check of a bridge came to.
pub(super) enum Checked {
    /// It is fine, or somebody replaced it meanwhile.
    Alive,
    /// Gone, and retired.
    Gone,
    /// Its answer was refused, and it was retired with that.
    Refused(anyhow::Error),
}

/// Marks a bridge as being checked while it is kept.
struct Checking<'a>(&'a CrewManager, usize);

impl Drop for Checking<'_> {
    fn drop(&mut self) {
        let mut checking = self.0.checking.lock();
        let checking = checking
            .as_mut()
            .unwrap_or_else(|poisoned| poisoned.get_mut());
        checking.remove(&self.1);
    }
}

/// What stands for `bridge` while something holds on to it.
fn address_of(bridge: &Arc<Mutex<transport::Transport>>) -> usize {
    Arc::as_ptr(bridge) as usize
}

/// What one heartbeat found.
#[derive(Debug)]
pub(super) enum Heartbeat {
    /// A `hello` that verified against the pinned workspace and node, over this bridge.
    Alive,
    /// The bridge could not carry the `hello` (it ended, timed out or broke): another dial may
    /// help.
    Gone,
    /// The bridge carried the `hello` and its answer was refused. Final: never re-dialled.
    Refused(anyhow::Error),
}

/// The last-error text of a bridge found gone, until the next dial says more.
const IDLE_DROPPED: &str = "The connection to this workspace dropped while it was idle.";

/// `last_error_code` of a connection whose device the workspace no longer knows (Q3-12): the
/// shared contract `GET /crew/connections` serves and the desktop reads, so it never has to
/// match `last_error`'s words.
pub const MEMBERSHIP_ENDED: &str = "crew_membership_ended";

/// The read that follows a dial of the keeper, to learn whether the workspace still knows this device:
/// the cheapest a device can sign (one account lookup), and the one the join status already
/// uses to tell a member from a stranger.
const MEMBERSHIP_PROBE: &str = "profile.suggest";

/// That read on a connection whose account devices this computer
/// watches (AO-10): the snapshot, whose `actor.devices` is how new devices are seen.
const DEVICES_PROBE: &str = "workspace.snapshot";

/// The broker's `{code, message}` for a refusal it answered, from the transport's error.
pub(super) fn broker_refusal(error: &anyhow::Error) -> Option<(String, String)> {
    let text = error.to_string();
    let envelope: serde_json::Value =
        serde_json::from_str(text.strip_prefix("Crew broker refused request: ")?).ok()?;
    Some((
        envelope.get("code")?.as_str()?.to_owned(),
        envelope.get("message")?.as_str()?.to_owned(),
    ))
}

/// Whether the workspace refused a person-signed request because it no longer knows this
/// device or its account (identity-final). `unauthorized` is also the code of a consumed
/// challenge or a missing signature, which a retry fixes, so only the texts that name the
/// device or account count, and `principal_revoked` for a broker that says so outright.
pub(super) fn membership_refused(error: &anyhow::Error) -> bool {
    let Some((code, message)) = broker_refusal(error) else {
        return false;
    };
    code == "principal_revoked"
        || (code == "unauthorized"
            && matches!(
                message.as_str(),
                "unauthorized: unknown device" | "unauthorized"
            ))
}

impl CrewManager {
    pub(super) fn keepalive_timing(&self) -> KeepaliveTiming {
        *self
            .keepalive
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn set_keepalive_timing(&self, timing: KeepaliveTiming) {
        if let Some(keeper) = self.keeper.get() {
            keeper.set_pace(keeper::Pace::from(timing));
        }
        *self
            .keepalive
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = timing;
    }

    /// Keep `transport`, `id`'s bridge from now on, alive while it stays `id`'s bridge. A
    /// manager built without [`CrewManager::shared`] starts nothing.
    pub(super) fn start_keepalive(&self, id: &str, transport: &Arc<Mutex<transport::Transport>>) {
        let Some(manager) = self.this.get().cloned() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(keepalive(manager, id.to_owned(), Arc::downgrade(transport)));
    }

    /// Whether `transport` is still `id`'s published bridge.
    pub(super) async fn is_current_transport(
        &self,
        id: &str,
        transport: &Arc<Mutex<transport::Transport>>,
    ) -> bool {
        self.transports
            .lock()
            .await
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, transport))
    }

    /// One verified `hello` over `transport`, `held` for it (see [`CrewManager::hello_over`]).
    /// Retires nothing. Whether a failure is [`Heartbeat::Gone`] or [`Heartbeat::Refused`] is the
    /// bridge's own word: it is gone when it can no longer carry a request, and an answer it
    /// carried that was refused leaves it usable.
    pub(super) async fn heartbeat(
        &self,
        id: &str,
        transport: &Arc<Mutex<transport::Transport>>,
        held: OwnedMutexGuard<transport::Transport>,
    ) -> Heartbeat {
        let c = match self.connection(id).await {
            Ok(c) => c,
            Err(error) => return Heartbeat::Refused(error),
        };
        let Some(pinned) = c.node_id.clone() else {
            return Heartbeat::Refused(anyhow::anyhow!("Connect to this workspace first."));
        };
        match self.hello_over(id, &c, &pinned, transport, held).await {
            (Ok(_), true) => Heartbeat::Alive,
            (_, false) => Heartbeat::Gone,
            (Err(error), true) => Heartbeat::Refused(error),
        }
    }

    /// A heartbeat over `refused` was answered and the answer refused: retire the bridge with
    /// that reason, left showing, and dial nothing. `false` (and nothing changed) when it is no
    /// longer `id`'s bridge: someone connected, disconnected, edited or removed it meanwhile.
    pub(super) async fn retire_refused(
        &self,
        id: &str,
        refused: &Arc<Mutex<transport::Transport>>,
        error: &anyhow::Error,
    ) -> Result<bool> {
        let _lifecycle = self.connection_guard(id).await?;
        if !self.is_current_transport(id, refused).await {
            return Ok(false);
        }
        self.retire_locked(id, refused, &error.to_string()).await;
        if !self.workspace_deleted(id) {
            self.tell_keeper_refused(id, Kind::IdentityMismatch);
        }
        Ok(true)
    }

    /// `id`'s bridge, held for one request: usable as far as this computer can tell, and checked
    /// first when it may have gone while nobody was looking (it sat idle past
    /// [`KeepaliveTiming::probe_before_use`]). Dials nothing and checks nothing itself: it asks
    /// the keeper, or starts a check that goes on without it, and gives up after
    /// [`KeepaliveTiming::request_wait`]. While another request is on the bridge, this one
    /// queues.
    ///
    /// Every request over a connection's bridge takes it from here, so none is ever written to
    /// a bridge the broker already dropped. The caller must not hold the connection's lifecycle
    /// guard: what it waits for needs that.
    pub(super) async fn live_bridge(&self, id: &str) -> Result<LiveBridge> {
        let timing = self.keepalive_timing();
        let mut patience = self.patience();
        let mut asked = false;
        loop {
            let published = self.transports.lock().await.get(id).cloned();
            let Some(bridge) = published else {
                self.wait_for_a_dial(id, patience.left(), &mut asked)
                    .await?;
                continue;
            };
            let Some(mut held) = self.wait_for_a_turn(&bridge, &mut patience).await else {
                return Err(self.coming_back(id).await);
            };
            if !self.is_current_transport(id, &bridge).await {
                continue;
            }
            let ended = held.has_ended() || !held.is_usable();
            if !ended && held.idle_for() < timing.probe_before_use {
                return Ok(LiveBridge { bridge, held });
            }
            let left = patience.left();
            if left.is_zero() {
                return Err(self.coming_back(id).await);
            }
            if ended {
                drop(held);
                self.retire_dropped(id, &bridge, IDLE_DROPPED, left).await;
                continue;
            }
            let checked = match self.this.get().and_then(Weak::upgrade) {
                Some(manager) => {
                    let (id, bridge) = (id.to_owned(), bridge.clone());
                    let task = tokio::spawn(async move { manager.check(&id, &bridge, held).await });
                    let done = tokio::time::timeout(left, task).await;
                    done.map(|done| done.unwrap_or_else(|error| Err(error.into())))
                }
                None => tokio::time::timeout(left, self.check(id, &bridge, held)).await,
            };
            match checked {
                Ok(Ok(Checked::Alive | Checked::Gone)) => {}
                Ok(Ok(Checked::Refused(error)) | Err(error)) => return Err(error),
                Err(_) => return Err(self.coming_back(id).await),
            }
        }
    }

    pub(super) fn patience(&self) -> Patience {
        Patience {
            limit: self.keepalive_timing().request_wait,
            until: None,
        }
    }

    /// `id`'s bridge as it is, held for one request of a caller that holds the connection's
    /// lifecycle guard. That caller waits for a check with [`Self::wait_for_a_check`] first.
    pub(super) async fn published_bridge(
        &self,
        id: &str,
        patience: &mut Patience,
    ) -> Result<LiveBridge> {
        let bridge = self.transport(id).await?;
        match self.wait_for_a_turn(&bridge, patience).await {
            Some(held) => Ok(LiveBridge { bridge, held }),
            None => Err(self.coming_back(id).await),
        }
    }

    /// Wait until `id`'s bridge is not being checked any more, no longer than `patience`. For a
    /// caller that is about to take the connection's lifecycle guard: with that held, nobody
    /// could disconnect meanwhile, nor could a dial replace a bridge that stays silent.
    pub(super) async fn wait_for_a_check(&self, id: &str, patience: &mut Patience) -> Result<()> {
        loop {
            let bridge = self.transports.lock().await.get(id).cloned();
            if !bridge.is_some_and(|bridge| self.is_being_checked(&bridge)) {
                return Ok(());
            }
            let left = patience.left();
            if left.is_zero() {
                return Err(self.coming_back(id).await);
            }
            tokio::time::sleep(LOOK_AGAIN.min(left)).await;
        }
    }

    /// Ask the keeper for `id`, once, and look again in a moment. An error when it will not be
    /// connected within `left`.
    async fn wait_for_a_dial(&self, id: &str, left: Duration, asked: &mut bool) -> Result<()> {
        let keeper = self.keeper.get().filter(|_| !self.workspace_deleted(id));
        if let Some(keeper) = keeper {
            // A dial that is on its way, or due now, answers this request too.
            let waits = || {
                self.comes_back(id)
                    .flatten()
                    .is_some_and(|wait| !wait.is_zero())
            };
            if !std::mem::replace(asked, true) && waits() {
                keeper.event(keeper::By::Request, keeper::About::Link(id.to_owned()));
            }
            if !left.is_zero() && keeper.may_connect_within(id, left) {
                tokio::time::sleep(LOOK_AGAIN.min(left)).await;
                return Ok(());
            }
        }
        // Published in this moment, if it is there after all.
        self.transport(id).await.map(drop)
    }

    /// Wait for `bridge`: as long as other requests are on it, but no longer than `patience`
    /// while it is being checked. `None` then.
    async fn wait_for_a_turn(
        &self,
        bridge: &Arc<Mutex<transport::Transport>>,
        patience: &mut Patience,
    ) -> Option<OwnedMutexGuard<transport::Transport>> {
        let mut turn = std::pin::pin!(bridge.clone().lock_owned());
        loop {
            if let Ok(held) = tokio::time::timeout(LOOK_AGAIN, &mut turn).await {
                return Some(held);
            }
            if self.is_being_checked(bridge) && patience.left().is_zero() {
                return None;
            }
        }
    }

    /// Whether `bridge` is held to find out if it still answers, and by no request.
    pub(super) fn is_being_checked(&self, bridge: &Arc<Mutex<transport::Transport>>) -> bool {
        let checking = self.checking.lock().unwrap_or_else(PoisonError::into_inner);
        checking.contains_key(&address_of(bridge))
    }

    /// End a check of `bridge`, whose answer nobody needs any more: it lets go of it now.
    pub(super) fn end_check(&self, bridge: &Arc<Mutex<transport::Transport>>) {
        let checking = self.checking.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(check) = checking.get(&address_of(bridge)) {
            check.cancel();
        }
    }

    /// Whether `bridge`, idle for a while and `held` for this, still reaches the workspace. One
    /// that does not is retired. The caller does not hold the connection's lifecycle guard.
    pub(super) async fn check(
        &self,
        id: &str,
        bridge: &Arc<Mutex<transport::Transport>>,
        held: OwnedMutexGuard<transport::Transport>,
    ) -> Result<Checked> {
        let ended = CancellationToken::new();
        let checking = Checking(self, address_of(bridge));
        self.checking
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(address_of(bridge), ended.clone());
        let heard = tokio::select! {
            heard = self.heartbeat(id, bridge, held) => heard,
            () = ended.cancelled() => return Ok(Checked::Alive),
        };
        drop(checking);
        match heard {
            Heartbeat::Alive => Ok(Checked::Alive),
            // Not about the network: final, shown, and never dialled again.
            Heartbeat::Refused(error) => Ok(if self.retire_refused(id, bridge, &error).await? {
                Checked::Refused(error)
            } else {
                Checked::Alive
            }),
            Heartbeat::Gone => {
                self.retire_gone(id, bridge, IDLE_DROPPED).await?;
                Ok(Checked::Gone)
            }
        }
    }

    /// `gone`, which carries nothing any more: retire it with `message` while it is still `id`'s
    /// bridge, and have the keeper dial again.
    async fn retire_gone(
        &self,
        id: &str,
        gone: &Arc<Mutex<transport::Transport>>,
        message: &str,
    ) -> Result<()> {
        let _lifecycle = self.connection_guard(id).await?;
        if self.retire_locked(id, gone, message).await {
            self.tell_keeper_dropped(id);
        }
        Ok(())
    }

    /// [`Self::retire_gone`], which goes on without the caller after `wait`: a person may be
    /// connecting, and holds the connection's lifecycle guard for as long as that takes.
    pub(super) async fn retire_dropped(
        &self,
        id: &str,
        gone: &Arc<Mutex<transport::Transport>>,
        message: &'static str,
        wait: Duration,
    ) {
        let _ = match self.this.get().and_then(Weak::upgrade) {
            Some(manager) => {
                let (id, gone) = (id.to_owned(), gone.clone());
                let task =
                    tokio::spawn(async move { manager.retire_gone(&id, &gone, message).await });
                tokio::time::timeout(wait, task).await.map(drop)
            }
            None => tokio::time::timeout(wait, self.retire_gone(id, gone, message))
                .await
                .map(drop),
        };
    }

    /// Keep `error`'s typed code beside the `last_error` it was saved as (`saved`), so the
    /// saved connection says why it is down in a code as well as a sentence (W2-DMN-5, CLI-7).
    /// Only an SSH failure or a workspace that no longer verifies has one; any other error
    /// leaves the map alone, and a later `last_error` retires the code by not matching it.
    pub(super) fn note_error_code(&self, id: &str, error: &anyhow::Error, saved: &str) {
        let code = if error
            .chain()
            .any(|cause| cause.is::<WorkspaceIdentityError>())
        {
            Some("crew_workspace_identity_mismatch")
        } else if error.is::<MembershipOver>() {
            Some(MEMBERSHIP_ENDED)
        } else {
            error
                .chain()
                .find_map(|cause| cause.downcast_ref::<SshFailure>())
                .map(SshFailure::api_code)
        };
        if let Some(code) = code {
            self.error_codes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(id.to_owned(), (code, saved.to_owned()));
        }
    }

    /// What a person-signed request's answer says about membership. An accepted request
    /// records that the workspace knows this device; a refusal that says it no longer does ends
    /// the connection for good, for a device it accepted before ([`Self::end_membership`]).
    /// The `auth.*` requests (and the join door's) are answered before authentication, so
    /// only their success speaks: this device was just enrolled.
    ///
    /// `join_door` is the join's and the account join's (AO-9): both send `auth.*` requests
    /// answered before authentication. `may_end` is `false` when the workspace said the account
    /// is still its host or a member, or could not say ([`Self::recognize_device`]): only an
    /// account the workspace calls removed, or a stranger, ends the membership there.
    pub(super) async fn heed_membership(
        &self,
        join_door: bool,
        id: &str,
        method: &str,
        answer: &Result<serde_json::Value>,
        may_end: bool,
        transport: &Arc<Mutex<transport::Transport>>,
    ) {
        match answer {
            Ok(_) => self.note_member(id),
            Err(error)
                if may_end
                    && !join_door
                    && !method.starts_with("auth.")
                    && membership_refused(error)
                    && self.was_member(id) =>
            {
                if let Err(ending) = self.end_membership(id, transport).await {
                    tracing::warn!(connection = id, error = %ending, "Couldn't end a Crew connection whose membership ended");
                }
            }
            Err(_) => {}
        }
    }

    /// AO-9: on a server whose `hello` advertises `account_identity_v1`, a person-signed request
    /// refused as `unauthorized: unknown device` is followed by an unsigned `account.status`.
    /// While the workspace still calls the account its host or a member, the refusal becomes
    /// `crew_device_not_recognized`, which Add this computer again repairs, and the membership
    /// does not end. Only `removed` or `none` may end it ([`Self::heed_membership`]); an answer
    /// that cannot be read ends nothing. Answers the result to go on with and whether the
    /// membership may end. Without the capability, and for every other refusal, nothing changes.
    pub(super) async fn recognize_device(
        &self,
        door: super::SignedDoor,
        id: &str,
        method: &str,
        result: Result<serde_json::Value>,
    ) -> (Result<serde_json::Value>, bool) {
        let error = match result {
            Err(error)
                if matches!(
                    door,
                    super::SignedDoor::Generic | super::SignedDoor::WorkspaceDelete
                ) && !method.starts_with("auth.")
                    && device_unknown(&error)
                    && self.offers_account_identity(id) =>
            {
                error
            }
            other => return (other, true),
        };
        match self.account_status_of(id).await {
            Ok(status) if status.role.is_member() => {
                let workspace = self.workspace_label(id).await;
                tracing::info!(
                    connection = id,
                    "The Crew workspace no longer knows this device, and still lists this account"
                );
                (
                    Err(error.context(super::CrewRefusal::device_not_recognized(&workspace))),
                    false,
                )
            }
            Ok(_) => (Err(error), true),
            Err(status_error) => {
                tracing::debug!(connection = id, error = %status_error, "Couldn't ask the Crew workspace whether this account is still a member");
                (Err(error), false)
            }
        }
    }

    /// Record that the workspace accepted a person-signed request from `id`'s device, here and
    /// for the next start.
    pub(super) fn note_member(&self, id: &str) {
        let known = self.members_here().insert(id.to_owned(), true);
        if known != Some(true) && !self.choices.read().was_member(id) {
            self.save_member(id);
        }
    }

    /// Whether the workspace accepted this device before, in this process or an earlier one.
    pub(super) fn was_member(&self, id: &str) -> bool {
        let here = self.members_here().get(id).copied();
        here.unwrap_or_else(|| self.choices.read().was_member(id))
    }

    /// The membership ended, so what an earlier process saved no longer counts either.
    pub(super) fn forget_member(&self, id: &str) {
        self.members_here().insert(id.to_owned(), false);
    }

    fn members_here(&self) -> std::sync::MutexGuard<'_, HashMap<String, bool>> {
        self.members
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The typed code beside `connection`'s `last_error`, while that error is still the one
    /// it was set with (a connect, a later failure or a reload replaces it).
    pub fn last_error_code(&self, connection: &super::Connection) -> Option<&'static str> {
        let codes = self
            .error_codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (code, message) = codes.get(&connection.id)?;
        (connection.status == "disconnected"
            && connection.last_error.as_deref() == Some(message.as_str()))
        .then_some(*code)
    }

    pub(super) fn clear_error_code(&self, id: &str) {
        self.error_codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
    }

    /// The workspace's name for `id`, as a person would call it: the signed `hello`'s name,
    /// else this device's name for the connection.
    pub(super) async fn workspace_label(&self, id: &str) -> String {
        if let Some(name) = self
            .broker_hello(id)
            .and_then(|hello| hello.workspace_name)
            .filter(|name| biorouter_crew::workspace_name_valid(name))
        {
            return name;
        }
        self.connection(id)
            .await
            .map(|c| super::plain_label(&c.name))
            .ok()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "this workspace".to_owned())
    }

    /// The workspace refused `refused`'s device as no longer a member (see the module
    /// documentation). Identity-final: nothing dials it again by itself, and the bridge, while it is
    /// still `id`'s, is retired with a sentence and [`MEMBERSHIP_ENDED`], which ends its
    /// keepalive. `false` (and the bridge, and this device's membership, left alone) when a
    /// person's Connect already replaced it: that bridge answers for itself, still as a member,
    /// so its own refusal ends it too rather than reading as a computer still joining.
    pub(super) async fn end_membership(
        &self,
        id: &str,
        refused: &Arc<Mutex<transport::Transport>>,
    ) -> Result<bool> {
        let _lifecycle = self.connection_guard(id).await?;
        // A late refusal from a bridge already replaced says nothing about the one that
        // replaced it: that bridge keeps its standing, so its own refusal still ends it.
        if !self.is_current_transport(id, refused).await {
            return Ok(false);
        }
        // A person's Connect verifies from scratch: until the workspace accepts this device
        // again, its refusals are those of a computer still joining.
        self.forget_member(id);
        let message = MembershipOver(self.workspace_label(id).await).to_string();
        tracing::warn!(
            connection = id,
            "The Crew workspace no longer knows this device; disconnecting and not dialling again"
        );
        self.error_codes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), (MEMBERSHIP_ENDED, message.clone()));
        self.retire_locked(id, refused, &message).await;
        self.tell_keeper_refused(id, Kind::Ended(Ended::Membership));
        Ok(true)
    }

    /// After the keeper connected `id`: one person-signed read, so that a device the workspace
    /// revoked while this computer slept or was offline is noticed now rather than at the next
    /// request someone makes. Only for a device the workspace accepted before, and only when
    /// reading its key asks nobody ([`CrewManager::background_reads`]). The read's refusal, if
    /// any, is handled where every signed request's is.
    ///
    /// For a connection whose account devices this computer watches, the read is the snapshot
    /// itself ([`DEVICES_PROBE`]): it is refused for a device the workspace no longer knows
    /// exactly as [`MEMBERSHIP_PROBE`] is, and it reports a device added while the bridge was
    /// down (AO-10), still with one request per dial.
    pub(super) async fn probe_membership(&self, id: &str) {
        if !self.was_member(id) || !self.background_reads(id) {
            return;
        }
        let probe = if self.watches_devices(id).await {
            DEVICES_PROBE
        } else {
            MEMBERSHIP_PROBE
        };
        if let Err(error) = self
            .signed_request(id, probe, serde_json::json!({}), None)
            .await
        {
            tracing::debug!(connection = id, error = %error, "Crew membership check after a re-dial failed");
        }
    }
}

/// The account behind this computer is no longer in the workspace of this name.
#[derive(Debug, thiserror::Error)]
#[error("This computer is no longer a member of {0}.")]
pub(super) struct MembershipOver(pub(super) String);

/// Whether the workspace refused a person-signed request because it does not know the device
/// that signed it (`unauthorized: unknown device`), the one refusal AO-9 asks `account.status`
/// about.
pub(super) fn device_unknown(error: &anyhow::Error) -> bool {
    broker_refusal(error).is_some_and(|(code, message)| {
        code == "unauthorized" && message == "unauthorized: unknown device"
    })
}

/// The keepalive of one bridge: heartbeat it while it is idle, and retire it when it is gone.
/// Between ticks it checks, every [`KeepaliveTiming::ended_check`], whether the bridge's `ssh`
/// has exited (Q4-08); idleness is only looked at on a tick. Ends when the bridge is no longer
/// the connection's (a disconnect, a reconnect, a removal).
async fn keepalive(
    manager: Weak<CrewManager>,
    id: String,
    transport: Weak<Mutex<transport::Transport>>,
) {
    let mut since_tick = Duration::ZERO;
    loop {
        let Some(timing) = manager.upgrade().map(|manager| manager.keepalive_timing()) else {
            return;
        };
        let nap = timing.nap();
        tokio::time::sleep(nap).await;
        since_tick += nap;
        let (Some(manager), Some(transport)) = (manager.upgrade(), transport.upgrade()) else {
            return;
        };
        if !manager.is_current_transport(&id, &transport).await {
            return;
        }
        let tick = since_tick >= timing.tick;
        if tick {
            since_tick = Duration::ZERO;
        }
        // A bridge in use is neither ended nor idle; look again next time.
        let Ok(mut held) = transport.clone().try_lock_owned() else {
            continue;
        };
        if held.has_ended() {
            drop(held);
            let _ = manager.retire_gone(&id, &transport, IDLE_DROPPED).await;
            return;
        }
        if !tick || held.idle_for() < timing.idle {
            continue;
        }
        match manager.check(&id, &transport, held).await {
            Ok(Checked::Alive) => {}
            _ => return,
        }
    }
}
