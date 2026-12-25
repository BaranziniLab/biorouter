//! F3: a revocation the workspace has not confirmed is asked again by the daemon itself.
//!
//! A revoke stops the grant on this device first and saves that ([`CrewManager::revoke_scope`]),
//! then asks the workspace to `run.revoke` the run. When the workspace cannot be reached, the
//! grant is recorded as stopped here but unconfirmed ([`Revocation::Unconfirmed`]): nothing on
//! this device can use it, but until the workspace revokes the run it still honors it until the
//! run expires. Before this, only a person pressing Retry ever asked again, and "Reconnect to
//! confirm" was not true: reconnecting confirmed nothing.
//!
//! Now the daemon asks again by itself, with no person involved:
//!
//! - **whenever the connection comes back**, through a person's Connect or the keeper's own dial:
//!   both arm the retries for that connection (`dial.rs`);
//! - **and, while it stays up, with growing gaps** ([`KeepaliveTiming::revocation_retry_first`],
//!   doubling up to [`KeepaliveTiming::revocation_retry_max`]) when an attempt fails for a reason
//!   a retry can fix, until the workspace confirms every unconfirmed stop on the connection.
//!
//! A pass stops when the connection is down (the next connect arms a new one), when nothing is
//! left unconfirmed, or when a newer pass replaces it; there is never more than one per
//! connection. A run the workspace *answered* and refused to revoke (it does not know it, or it
//! is not this account's) is not asked again in that pass: the workspace has spoken, and asking
//! every few minutes would only repeat its answer. It stays unconfirmed, is shown so, and is
//! asked again at the next reconnect. Revoking only takes authority away and is idempotent at the
//! workspace, so an attempt whose answer was lost is safe to repeat. Only a stop recorded as
//! unconfirmed is ever sent; a live grant, a confirmed stop or one the workspace ended itself
//! (D-1) never is.
//!
//! ⚠ **Grant and revocation state; needs human review.** A chat's grant is stored under its
//! session id, one per id, so an unconfirmed stop could be lost without anyone confirming it:
//! granting the same chat again replaced it, and a deleted chat's grant was pruned once another
//! chat held its id. Either way the only record that made the daemon ask again was gone, the
//! old run stayed live at the workspace until it lapsed, and the grants list stopped showing
//! it. Such a stop is now moved to [`Registry::replaced`] instead ([`Registry::keep_replaced`]):
//! asked about by the same retries, listed as `replaced_grants`, carried across processes like
//! any stop, and forgotten only once settled ([`Registry::forget_settled_replaced`]). It is never
//! authority — nothing asks it what a chat may do.

use super::{CrewManager, Registry, ReplacedGrant, Revocation, Scope};
use std::collections::HashSet;
use std::sync::Weak;
use std::time::Duration;

/// How long an earlier grant is kept past its run's own end (`expires_at`), confirmed or not:
/// by then the workspace no longer honors the run whatever it was told, and a task's ledger has
/// long had its chance to follow the confirmation (F3). A deleted chat's grant is kept as long
/// (CROSSCUT-8, [`CrewManager::forget_gone_grant`]).
pub(super) const REPLACED_KEPT_PAST_END: u64 = 7 * 24 * 60 * 60;

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

impl Scope {
    /// This grant, stopped on this device by something other than a revoke of it: a newer
    /// grant to the same chat replaced it, it was made to an earlier chat under the id
    /// (SCOPE-BIND), or its connection is being removed. A grant still live is stopped here
    /// now, and its revocation is unconfirmed until the workspace says otherwise, so the daemon
    /// asks the workspace to revoke the run (DAEMON-1, DAEMON-7). What the workspace already
    /// said about a stop stands: a confirmed revocation, or a run the workspace ended itself,
    /// is never asked about again.
    pub(super) fn into_stopped(mut self) -> Self {
        self.expired = true;
        if !matches!(
            self.revocation,
            Some(Revocation::Confirmed | Revocation::EndedByWorkspace)
        ) {
            self.revocation = Some(Revocation::Unconfirmed);
        }
        self
    }
}

impl Registry {
    /// Keep `previous`, the grant `session` held until it was replaced or pruned just now, when
    /// it is a stop the workspace has not confirmed; anything else of it goes, as it always did.
    /// Answers whether it was kept, so the caller can ask the workspace again.
    pub(super) fn keep_replaced(&mut self, session: &str, previous: Scope) -> bool {
        self.forget_settled_replaced(unix_now());
        let unconfirmed = previous.expired && previous.revocation == Some(Revocation::Unconfirmed);
        let held = self
            .scopes
            .get(session)
            .is_some_and(|scope| scope.run_id == previous.run_id);
        if !unconfirmed || held {
            return false;
        }
        if !self
            .replaced
            .iter()
            .any(|kept| kept.scope.run_id == previous.run_id)
        {
            self.replaced.push(ReplacedGrant {
                session_id: session.to_owned(),
                scope: previous,
            });
        }
        true
    }

    /// Record the workspace's confirmation of revoking `run_id` on the earlier grant kept for
    /// it under `session`, if there is one.
    pub(super) fn confirm_replaced(&mut self, session: &str, run_id: &str) {
        for kept in self
            .replaced
            .iter_mut()
            .filter(|kept| kept.session_id == session && kept.scope.run_id == run_id)
        {
            kept.scope.revocation = Some(Revocation::Confirmed);
        }
        self.forget_settled_replaced(unix_now());
    }

    /// Forget the earlier grants that are settled: every one [`REPLACED_KEPT_PAST_END`] past
    /// its run's own end, and a confirmed one whose end was never recorded. An unconfirmed one
    /// whose end is unknown is kept until the workspace confirms it.
    pub(super) fn forget_settled_replaced(&mut self, now: u64) {
        self.replaced.retain(|kept| match kept.scope.expires_at {
            Some(end) => end.saturating_add(REPLACED_KEPT_PAST_END) > now,
            None => kept.scope.revocation != Some(Revocation::Confirmed),
        });
    }
}

/// What one pass over a connection's unconfirmed stops came to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RetryPass {
    /// Nothing is left to ask: every stop is confirmed, or the workspace refused the rest.
    Settled,
    /// The connection is down, or its device key was not read for the person yet. The next
    /// connect, or that first read, asks again.
    NotNow,
    /// Some stops are still unconfirmed for a reason a later try may fix.
    Pending,
}

impl CrewManager {
    /// Arm the retries of `id`'s unconfirmed revocations and start them. Arming replaces any
    /// earlier pass's token, so that one stops before its next try. A manager built without
    /// [`CrewManager::shared`], or outside a runtime, starts nothing.
    pub(super) fn schedule_revocation_retries(&self, id: &str) {
        let Some(manager) = self.this.get().cloned() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let token = rand::random::<u64>();
        self.revocation_retries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), token);
        runtime.spawn(revocation_retries(manager, id.to_owned(), token));
    }

    /// Record `scope` as `session`'s grant, in memory even when the saved registry cannot be
    /// written (the error returned is then the file's). The chat's earlier grant, on another
    /// run, is stopped by it ([`Scope::into_stopped`]): kept for its revocation, never replaced
    /// away ([`Registry::keep_replaced`]), and asked about again now, while the connection is
    /// known to be up — whether or not the save succeeded, since the stop holds here either
    /// way (F3).
    ///
    /// ⚠ **Grant and revocation state; needs human review.** An earlier grant still live when
    /// the chat was granted again (DAEMON-1: another context channel added, or "Grant access
    /// again" after a settings change the workspace had not yet seen) used to be dropped here
    /// with no `run.revoke`: the workspace honored its run until it lapsed, a remote job
    /// started under it kept running, and it was listed nowhere, so nothing on this device
    /// could revoke it. Its run credential is already gone by now (the new grant's replaced
    /// it), so nothing here can use it either way.
    pub(super) async fn record_grant(&self, session: &str, scope: Scope) -> anyhow::Result<()> {
        let mut kept = None;
        let run_id = scope.run_id.clone();
        let recorded = self
            .update_registry_keeping(|r| {
                if let Some(previous) = r.scopes.insert(session.into(), scope) {
                    let connection = previous.connection_id.clone();
                    let previous = if previous.run_id == run_id {
                        previous
                    } else {
                        previous.into_stopped()
                    };
                    if r.keep_replaced(session, previous) {
                        kept = Some(connection);
                    }
                }
                Ok(())
            })
            .await;
        if let Some(connection) = kept {
            self.schedule_revocation_retries(&connection);
        }
        recorded?
    }

    /// AO-11: forget what removed connections left behind, failing closed. A grant of a
    /// removed connection goes, with its `run:{session}` credential, only when all of these
    /// hold:
    ///
    /// - its connection is gone;
    /// - it is recorded in this process's own session store ([`super::GrantStore::Here`]) and
    ///   bound to the chat it was made to (its incarnation is recorded);
    /// - that store answers that the chat does not exist (not an error, not a busy store);
    /// - it has settled ([`super::gone_grant_settled`]): a week past its run's end, which
    ///   removal put within the hour.
    ///
    /// A grant whose chat still exists is kept: it is that chat's privacy restriction, which
    /// lasts for good. The `completed_preparations` entries, seen devices, staged rekeys and
    /// read consents of gone connections are forgotten in the same update. Runs at daemon
    /// start, after a removal and after deleted chats are retired; never on a read, and never
    /// while the saved registry cannot be read, so nothing is pruned from a copy that may not
    /// be the file's. A save that fails prunes nothing here either.
    ///
    /// ⚠ **Grant and revocation state; needs human review.**
    pub async fn sweep_removed_connections(&self) {
        if self.is_unreadable() {
            return;
        }
        self.refresh_registry().await;
        if self.is_unreadable() {
            return;
        }
        let now = unix_now();
        let candidates: Vec<(String, Scope)> = {
            let registry = self.registry.lock().await;
            registry
                .scopes
                .iter()
                .filter(|(_, scope)| {
                    !registry
                        .connections
                        .iter()
                        .any(|connection| connection.id == scope.connection_id)
                        && scope.session_incarnation.is_some()
                        && super::gone_grant_settled(scope, now)
                })
                .map(|(session, scope)| (session.clone(), scope.clone()))
                .collect()
        };
        let mut gone = Vec::new();
        for (session, scope) in candidates {
            if self.grant_store(&scope) != super::GrantStore::Here {
                continue;
            }
            match self.chat_incarnation(&session).await {
                Ok(None) => gone.push((session, scope)),
                // The chat still exists: its grant is its privacy restriction.
                Ok(Some(_)) => {}
                Err(error) => {
                    tracing::debug!(session, %error, "Couldn't confirm a removed Crew connection's chat is gone; keeping its grant");
                }
            }
        }
        let mut swept = Vec::new();
        let saved = self
            .update_registry(|r| {
                let connections: HashSet<String> =
                    r.connections.iter().map(|c| c.id.clone()).collect();
                for (session, scope) in &gone {
                    let still = r.scopes.get(session).is_some_and(|saved| {
                        saved.run_id == scope.run_id
                            && saved.session_incarnation == scope.session_incarnation
                            && saved.session_store == scope.session_store
                            && !connections.contains(&saved.connection_id)
                    });
                    if still {
                        r.scopes.remove(session);
                        swept.push(session.clone());
                    }
                }
                r.completed_preparations
                    .retain(|preparation, _| connections.contains(preparation));
                r.seen_devices.retain(|id, _| connections.contains(id));
                r.pending_rekeys.retain(|id, _| connections.contains(id));
                for consents in r.person_reads.values_mut() {
                    consents.retain(|consent| connections.contains(&consent.connection_id));
                }
                r.person_reads.retain(|_, consents| !consents.is_empty());
                Ok(())
            })
            .await;
        if let Err(error) = saved {
            tracing::debug!(%error, "Couldn't sweep what removed Crew connections left; nothing was pruned");
            return;
        }
        for session in swept {
            self.forget_run_reads(&session);
            self.forget_live_admission(&session);
            if let Err(error) = self.delete_credential(&format!("run:{session}")) {
                tracing::warn!(session, %error, "couldn't delete a swept Crew grant's run credential");
            }
            tracing::info!(
                session,
                "forgot the settled Crew grant of a removed connection's deleted chat"
            );
        }
    }

    fn revocation_retry_armed(&self, id: &str, token: u64) -> bool {
        self.revocation_retries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            == Some(&token)
    }

    fn disarm_revocation_retries_if(&self, id: &str, token: u64) {
        let mut armed = self
            .revocation_retries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if armed.get(id) == Some(&token) {
            armed.remove(id);
        }
    }

    /// The grants on `id` stopped here whose revocation the workspace has not confirmed, as
    /// `(session, run_id)`: chats' grants, and the earlier grants kept for their revocation
    /// ([`ReplacedGrant`]). Each run once.
    pub(super) async fn unconfirmed_revocations(&self, id: &str) -> Vec<(String, String)> {
        let unconfirmed = |scope: &Scope| {
            scope.connection_id == id
                && scope.expired
                && scope.revocation == Some(Revocation::Unconfirmed)
        };
        let registry = self.registry.lock().await;
        let mut pending: Vec<(String, String)> = registry
            .scopes
            .iter()
            .filter(|(_, scope)| unconfirmed(scope))
            .map(|(session, scope)| (session.clone(), scope.run_id.clone()))
            .chain(
                registry
                    .replaced
                    .iter()
                    .filter(|kept| unconfirmed(&kept.scope))
                    .map(|kept| (kept.session_id.clone(), kept.scope.run_id.clone())),
            )
            .collect();
        drop(registry);
        pending.sort();
        let mut seen = HashSet::new();
        pending.retain(|(_, run_id)| seen.insert(run_id.clone()));
        // A run whose `run.revoke` is on its way now (a person's Stop) is that request's to
        // confirm; asking beside it sent a second revoke for one Stop (W2-DMN-13). If it fails,
        // it arms a pass of its own.
        let in_flight = self
            .revoking
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        pending.retain(|(_, run_id)| !in_flight.contains(run_id));
        pending
    }

    /// One pass: ask the workspace to revoke each unconfirmed stop on `id` that it has not
    /// refused in this round (`refused`), while the connection is up and this pass is still
    /// the armed one.
    pub(super) async fn retry_unconfirmed_revocations(
        &self,
        id: &str,
        token: u64,
        refused: &mut HashSet<String>,
    ) -> RetryPass {
        let mut pending = self.unconfirmed_revocations(id).await;
        pending.retain(|(_, run_id)| !refused.contains(run_id));
        if pending.is_empty() {
            return RetryPass::Settled;
        }
        // The person's first use of the workspace here arms a pass of its own.
        if !self.background_reads(id) {
            return RetryPass::NotNow;
        }
        let mut outcome = RetryPass::Settled;
        for (session, run_id) in pending {
            if !self.revocation_retry_armed(id, token) {
                return RetryPass::Pending;
            }
            // A connection that is down is not dialled from here: bringing it back is the
            // keepalive's or a person's, and that connect arms a pass of its own. (A bridge
            // that is up but stale is checked before use, as for every request.)
            if !self.transports.lock().await.contains_key(id) {
                return RetryPass::NotNow;
            }
            match self.confirm_revocation(id, &session, &run_id).await {
                Ok(_) => {
                    tracing::info!(
                        connection = id,
                        session,
                        run_id,
                        "The workspace confirmed a Crew revocation the daemon asked for again"
                    );
                }
                Err(error) if super::refused_by_workspace(&error) => {
                    tracing::warn!(
                        connection = id,
                        session,
                        run_id,
                        %error,
                        "The workspace refused to revoke a Crew run; asking again at the next reconnect"
                    );
                    refused.insert(run_id);
                }
                Err(error) => {
                    tracing::debug!(
                        connection = id,
                        session,
                        run_id,
                        %error,
                        "A Crew revocation is still unconfirmed; asking again later"
                    );
                    outcome = RetryPass::Pending;
                }
            }
        }
        outcome
    }
}

/// The retries one arming started with `token`: a pass now, then after each gap (doubling from
/// the first to the largest) while some stop is still unconfirmed for a reason a retry may fix.
/// Ends when the pass settles, when the connection is down, or when a newer arming replaced it;
/// disarms only its own token.
async fn revocation_retries(manager: Weak<CrewManager>, id: String, token: u64) {
    let mut refused = HashSet::new();
    let mut gap: Option<Duration> = None;
    loop {
        if let Some(delay) = gap {
            tokio::time::sleep(delay).await;
        }
        let Some(strong) = manager.upgrade() else {
            return;
        };
        if !strong.revocation_retry_armed(&id, token) {
            return;
        }
        match strong
            .retry_unconfirmed_revocations(&id, token, &mut refused)
            .await
        {
            RetryPass::Pending => {}
            RetryPass::Settled | RetryPass::NotNow => break,
        }
        let timing = strong.keepalive_timing();
        gap = Some(
            match gap {
                None => timing.revocation_retry_first,
                Some(previous) => previous.saturating_mul(2).min(timing.revocation_retry_max),
            }
            .max(Duration::from_millis(1)),
        );
    }
    if let Some(strong) = manager.upgrade() {
        strong.disarm_revocation_retries_if(&id, token);
    }
}
