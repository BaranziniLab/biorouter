//! Every dial of a connection, and what the keeper is told about it.
//!
//! A dial has two halves. In the first, `ssh` starts and the workspace proves who it is; that
//! can take 45 s. In the second, the new bridge becomes the connection's, under its lifecycle
//! guard, in milliseconds.
//!
//! - **A person's dial** runs both halves under the guard, in a [`PersonsTurn`]: Connect, an
//!   edit, setup, a finished sign-in.
//! - **The keeper's dial** ([`Dials`]) holds nothing during the first half, so a list, a request
//!   and the person never wait for it. The second half looks again at everything the person may
//!   have changed meanwhile.
//!
//! Each action of a person begins with [`CrewManager::take_over`], before it waits for the
//! guard, and that ends the keeper's dial. What an ended dial still brings back is of an older
//! generation and changes nothing.
//!
//! Background dials sign nothing and read no key, so they never raise a credential prompt.

use super::authentication::{AccountRole, AccountStatus};
use super::changes::{self, ChangeIds};
use super::keepalive::MembershipOver;
use super::keeper::{About, By, Dialler, Keeper, Kind, Pace, Parts, Route, Stop, Tried, WallClock};
use super::link_state::LinkState;
use super::ssh_policy::{Hop, Unattended};
use super::stay_connected::{Change, Ended};
use super::transport::{self, Transport};
use super::wakeups::ThisComputer;
use super::{
    authentication, bridge_said_deleted, hello_nonce, hello_says_deleted, refusal, BridgeState,
    Connection, CrewManager, CrewRefusal, Registry, Unsaved, VerifiedHello,
    REMOTE_ACCESS_CAPABILITY,
};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime};
use tokio::runtime::Handle;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// How long the keeper's dial waits for the bridge's own answer after the workspace's. The
/// `hello` has its own limit ([`transport::REQUEST_DEADLINE`]).
const GREETING_LIMIT: Duration = Duration::from_secs(48);
/// How long the keeper's dial waits for its turn to publish.
const PUBLISH_LIMIT: Duration = Duration::from_secs(4);
/// How long a sign-in has to answer. It runs on this computer, which may be busy.
const SIGN_IN_ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// The descriptor a direct request authorized, and the token that ends the request.
pub(super) type Bound<'a> = Option<(&'a Connection, &'a CancellationToken)>;

/// A workspace that proved to be the pinned one, and what it and the bridge said.
struct Greeting {
    verified: VerifiedHello,
    bridge: BridgeState,
}

/// What the second half of the keeper's dial came to.
enum Published {
    Ours,
    /// Somebody's bridge was already there.
    Theirs,
    /// The person changed something meanwhile.
    NotNow,
}

/// A sign-in the person made, as [`CrewManager::sign_in_for`] finds it.
enum SignIn {
    /// The control socket of a live one.
    Live(PathBuf),
    /// The connection's own did not answer in time whether it is there.
    OwnDidNotSay,
    None,
}

impl SignIn {
    fn live(&self) -> Option<&Path> {
        match self {
            Self::Live(control) => Some(control),
            Self::OwnDidNotSay | Self::None => None,
        }
    }
}

/// What a person's dial learnt about the way there.
#[derive(Default)]
struct Way {
    hops: Vec<Hop>,
    over_sign_in: bool,
    verified: bool,
}

impl Way {
    fn route(&self) -> Option<Route> {
        let route = route_over(&self.hops, false, self.over_sign_in, self.verified);
        (!self.hops.is_empty()).then_some(route)
    }
}

pub(super) fn stops_of(hops: &[Hop]) -> Vec<Stop> {
    hops.iter()
        .map(|hop| Stop {
            host: hop.hostname.clone(),
            server: hop.server(),
            login: hop.login(),
        })
        .collect()
}

fn route_over(hops: &[Hop], needs_sign_in: bool, over_sign_in: bool, verified: bool) -> Route {
    Route {
        stops: stops_of(hops),
        needs_sign_in,
        over_sign_in,
        verified,
    }
}

/// How a dial that failed with `error` reads to the keeper.
fn tried(error: &anyhow::Error, passed: usize, hosts: usize) -> Tried {
    match CrewRefusal::find(error).map(CrewRefusal::code) {
        Some(refusal::WORKSPACE_DELETED) => Tried::failed(Kind::Ended(Ended::WorkspaceDeleted)),
        _ if error.is::<MembershipOver>() => Tried::failed(Kind::Ended(Ended::Membership)),
        // One computer never mixes institutions on one server; only an edit changes that.
        Some(refusal::INSTITUTION_MISMATCH) => Tried::failed(Kind::PolicyRefused),
        _ => Tried::from_error(error, passed, hosts),
    }
}

fn lock<T>(shared: &StdMutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ask the sign-in behind `control` for `what`, and whether it did it: `None` when it did not say
/// in time. `c` only gives `ssh` the arguments it wants.
async fn ask_master(c: &Connection, control: &Path, what: &str) -> Option<bool> {
    let mut args = transport::ssh_args(c, control);
    args.extend(["-O".into(), what.into(), c.ssh_target.clone()]);
    let mut command = tokio::process::Command::new("ssh");
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::subprocess::prepare_agent_child_command(&mut command);
    let asked = tokio::time::timeout(SIGN_IN_ANSWER_LIMIT, command.status()).await;
    let did = asked.ok()?;
    Some(did.is_ok_and(|status| status.success()))
}

pub(super) fn since_1970() -> Duration {
    std::time::UNIX_EPOCH.elapsed().unwrap_or_default()
}

/// Something happened on this computer that may let a waiting workspace connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TryNow {
    /// It woke up, or the person unlocked it.
    Woke,
    /// The network is back.
    Network,
    /// The person came to Biorouter.
    App,
    /// The person opened Crew.
    Crew,
}

/// Whether `transport` can still carry something. One in use can, as far as anyone knows.
fn is_live(transport: &Arc<Mutex<Transport>>) -> bool {
    transport
        .try_lock()
        .map_or(true, |mut transport| !transport.has_ended())
}

/// One action of a person on a connection. While it lasts the keeper leaves the connection
/// alone, and it always learns how the action ended, also when the action is dropped halfway.
pub(super) struct PersonsTurn<'a> {
    manager: &'a CrewManager,
    id: String,
    /// `None` when there is nobody to tell: no keeper, or it knows.
    generation: Option<u64>,
    dialling: bool,
}

impl PersonsTurn<'_> {
    /// Connect. The caller holds the connection's lifecycle guard.
    pub(super) async fn connect(mut self, bound: Bound<'_>) -> Result<Connection> {
        self.dialling = true;
        let (route, how, connected) = self.dial(bound).await;
        self.settle(route, &how);
        connected
    }

    /// Connect what the person may not want connected ([`CrewManager::look`]). The caller holds
    /// the connection's lifecycle guard.
    async fn look(mut self) -> Result<Connection> {
        let (route, how, connected) = self.dial(None).await;
        // The keeper is not told of a bridge that nobody wants: it would end it at once.
        if connected.is_err() || self.manager.choices.read().wants(&self.id) {
            self.settle(route, &how);
        }
        connected
    }

    async fn dial(&self, bound: Bound<'_>) -> (Option<Route>, Tried, Result<Connection>) {
        let mut way = Way::default();
        let connected = self.manager.connect_locked(&self.id, bound, &mut way).await;
        let how = match &connected {
            Ok(_) => Tried::worked(),
            Err(error) => tried(error, 0, way.hops.len()),
        };
        (way.route(), how, connected)
    }

    fn settle(&mut self, route: Option<Route>, how: &Tried) {
        let keeper = self.manager.keeper.get();
        if let (Some(keeper), Some(generation)) = (keeper, self.generation.take()) {
            keeper.settle(&self.id, generation, route, how, By::Person);
        }
    }
}

impl Drop for PersonsTurn<'_> {
    fn drop(&mut self) {
        if self.dialling {
            // Whoever asked for it is gone; the person still wants it.
            self.settle(None, &Tried::failed(Kind::Local));
        } else if let (Some(keeper), Some(generation)) =
            (self.manager.keeper.get(), self.generation.take())
        {
            keeper.let_go(&self.id, generation);
        }
    }
}

impl CrewManager {
    /// The keeper of this manager's connections, started on first use. `None` for a manager
    /// built without [`CrewManager::shared`], which keeps nothing up.
    pub(super) fn keeper(&self) -> Option<&Arc<Keeper>> {
        if let Some(keeper) = self.keeper.get() {
            return Some(keeper);
        }
        let parts = self.keepers_parts()?;
        let runtime = self.keepers_runtime()?;
        let _entered = runtime.enter();
        Some(self.keeper.get_or_init(|| Keeper::start(parts)))
    }

    /// What this manager's keeper works with.
    pub(super) fn keepers_parts(&self) -> Option<Parts> {
        Some(Parts {
            store: self.choices.clone(),
            dialler: Arc::new(Dials {
                manager: self.this.get()?.clone(),
                ways: StdMutex::default(),
                not_carried: StdMutex::default(),
            }),
            clock: Arc::new(WallClock),
            addresses: Arc::new(ThisComputer),
            pace: Pace::from(self.keepalive_timing()),
            seed: rand::random(),
        })
    }

    fn keepers_runtime(&self) -> Option<Handle> {
        // Each test has a runtime of its own, and the process's one manager outlives them.
        #[cfg(test)]
        if let Some(runtime) = self.keepers_runtime.get() {
            return Some(runtime.clone());
        }
        Handle::try_current().ok()
    }

    /// A person acts on `id`: the keeper's dial of it ends, and none begins until the turn is
    /// over. Comes before the wait for the connection's guard.
    pub(super) fn take_over(&self, id: &str) -> PersonsTurn<'_> {
        PersonsTurn {
            manager: self,
            id: id.to_owned(),
            generation: self.keeper().map(|keeper| keeper.take_over(id)),
            dialling: false,
        }
    }

    /// [`Self::take_over`] for an action that says whether the person wants `id` up, and
    /// whether that could be saved. Both at once: of two actions, the later one is then also
    /// the choice that stays.
    pub(super) async fn take_over_and_choose(
        &self,
        id: &str,
        change: Change,
    ) -> (PersonsTurn<'_>, Result<()>) {
        self.take_over_and_choose_as_of(id, change, SystemTime::now())
            .await
    }

    async fn take_over_and_choose_as_of(
        &self,
        id: &str,
        change: Change,
        at: SystemTime,
    ) -> (PersonsTurn<'_>, Result<()>) {
        let in_order = self.choosing.clone().lock_owned().await;
        let turn = self.take_over(id);
        if let (Change::Want, Some(keeper)) = (change, self.keeper.get()) {
            keeper.keep(id);
        }
        let (choices, id) = (self.choices.clone(), id.to_owned());
        let saved = tokio::task::spawn_blocking(move || {
            let _in_order = in_order;
            choices.choose_as_of(&id, change, at)
        })
        .await
        .unwrap_or_else(|error| Err(error.into()));
        (turn, saved)
    }

    /// `id`'s bridge is gone, or was ended for the person.
    pub(super) fn tell_keeper_dropped(&self, id: &str) {
        if let Some(keeper) = self.keeper.get() {
            keeper.dropped(id);
        }
    }

    /// `id`'s bridge was ended, or a dial of it was, for a reason another dial would not change.
    pub(super) fn tell_keeper_refused(&self, id: &str, kind: Kind) {
        if let Some(keeper) = self.keeper.get() {
            keeper.refused(id, kind);
        }
    }

    /// The person opened a sign-in to `stops` for `id`, or typed in it: nothing is dialled over
    /// their logins for this long, unless [`Self::sign_in_over`] says so sooner.
    pub(super) fn sign_in_open(&self, id: &str, stops: &[Stop], for_long: Duration) {
        if let Some(keeper) = self.keeper.get() {
            keeper.signing_in(id, stops, since_1970() + for_long);
        }
    }

    /// That sign-in is over. `kept` when its shared sign-in is there to dial over.
    pub(super) fn sign_in_over(&self, id: &str, kept: bool) {
        if let Some(keeper) = self.keeper.get() {
            keeper.signed_in(id, kept);
        }
    }

    /// The person signed in to `stops` with their key alone.
    pub(super) fn key_worked(&self, stops: &[Stop]) {
        if let Some(keeper) = self.keeper.get() {
            keeper.key_worked(stops);
        }
    }

    /// The person saved other settings for `id`.
    pub(super) fn settings_changed(&self, id: &str) {
        if let Some(keeper) = self.keeper.get() {
            keeper.changed(id);
        }
    }

    /// Try what waits to connect again, as far as the limits allow. Changes no choice of the
    /// person, and waits for nothing.
    pub fn try_now(&self, why: TryNow) {
        let by = match why {
            TryNow::Woke => By::Wake,
            TryNow::Network => By::Network,
            TryNow::App => By::App,
            TryNow::Crew => By::Crew,
        };
        if let Some(keeper) = self.keeper.get() {
            keeper.event(by, About::Everything);
        }
    }

    /// The person trusts the key of the server with one of these `names`: what waited for that
    /// is dialled now.
    pub(super) fn host_key_trusted(&self, names: &[&str]) {
        if let Some(keeper) = self.keeper.get() {
            keeper.host_key_trusted(names);
        }
    }

    /// While `id` is being connected by itself, or will be: how long until the next dial, when
    /// that is known. `None` when it waits for the person, or is off.
    pub(super) fn comes_back(&self, id: &str) -> Option<Option<Duration>> {
        let link = self.keeper.get()?.view(id);
        matches!(
            link.state,
            LinkState::Connected | LinkState::Reconnecting | LinkState::Retrying
        )
        .then(|| link.next_try.map(|at| at.saturating_sub(since_1970())))
    }

    /// `id` was removed: nothing is kept about it.
    pub(super) async fn forget_choice(&self, id: &str) {
        let (_, saved) = self.take_over_and_choose(id, Change::Forget).await;
        if let Err(error) = saved {
            tracing::warn!(connection = id, %error, "Couldn't delete what was kept about a removed Crew connection");
        }
    }

    /// The person said at `asked` that they want `id` connected. It is not wanted if they
    /// disconnected it after that.
    pub(super) async fn take_over_to_connect(
        &self,
        id: &str,
        asked: SystemTime,
    ) -> PersonsTurn<'_> {
        let (turn, saved) = self
            .take_over_and_choose_as_of(id, Change::Want, asked)
            .await;
        if let Err(error) = saved {
            // It holds in this process, and is saved with the next choice that can be.
            tracing::warn!(connection = id, %error, "Couldn't save that this Crew connection is to stay connected");
        }
        turn
    }

    /// Connect `id` only to ask its workspace something. That says nothing about what the
    /// person wants: one they do not want connected is disconnected again after a short while,
    /// whatever became of whoever asked for the look.
    pub async fn look(self: &Arc<Self>, id: &str) -> Result<Connection> {
        let (manager, id) = (Arc::clone(self), id.to_owned());
        // On its own, or a caller that gives up halfway could leave a bridge that nothing ends.
        tokio::spawn(async move {
            let (connected, bridge) = manager.look_now(&id).await?;
            let look_for = manager.keepalive_timing().look_for;
            let manager = Arc::downgrade(&manager);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(look_for).await;
                    match manager.upgrade() {
                        Some(manager) if !manager.end_look(&id, &bridge).await => {}
                        _ => return,
                    }
                }
            });
            Ok(connected)
        })
        .await?
    }

    async fn look_now(&self, id: &str) -> Result<(Connection, Weak<Mutex<Transport>>)> {
        let turn = self.take_over(id);
        let _lifecycle = self.connection_guard(id).await?;
        authentication::ensure_connect_available(id)?;
        let connected = turn.look().await?;
        let transports = self.transports.lock().await;
        let bridge = transports.get(id).map(Arc::downgrade);
        Ok((connected, bridge.unwrap_or_default()))
    }

    /// The look at `id` over `bridge` is over. False while the person signs in to `id`, which
    /// would end with it.
    async fn end_look(&self, id: &str, bridge: &Weak<Mutex<Transport>>) -> bool {
        let Ok(_lifecycle) = self.connection_guard(id).await else {
            return true;
        };
        if authentication::ensure_connect_available(id).is_err() {
            return false;
        }
        let up = self.transports.lock().await.get(id).map(Arc::downgrade);
        // Connected meanwhile, or gone already.
        if self.choices.read().wants(id) || !up.is_some_and(|up| up.ptr_eq(bridge)) {
            return true;
        }
        if let Err(error) = self.disconnect_locked(id).await {
            tracing::warn!(connection = id, %error, "Couldn't end a Crew connection after a look at it");
        }
        link_changed(id);
        true
    }

    /// The live sign-in the person made that a dial of `c` over `hops` can go over: its own,
    /// else that of another workspace behind the same hosts, accounts and keys. The bridge over
    /// it still proves which workspace it is.
    async fn sign_in_for(&self, c: &Connection, hops: &[Hop]) -> Result<SignIn> {
        let logins: Vec<String> = hops.iter().map(Hop::login).collect();
        let own = self.control_path(&c.id)?;
        let mut own_may_be_there = false;
        match self.is_signed_in(c, &own).await {
            Some(true) => {
                self.sign_ins().entry(c.id.clone()).or_insert(logins);
                return Ok(SignIn::Live(own));
            }
            Some(false) => drop(self.sign_ins().remove(&c.id)),
            // It may be there for the next dial, and has to be ended with the last workspace.
            None => own_may_be_there = true,
        }
        for other in self.sign_ins_through(&logins) {
            let control = self.control_path(&other)?;
            match self.is_signed_in(c, &control).await {
                Some(true) => return Ok(SignIn::Live(control)),
                Some(false) => drop(self.sign_ins().remove(&other)),
                None => {}
            }
        }
        Ok(if own_may_be_there {
            SignIn::OwnDidNotSay
        } else {
            SignIn::None
        })
    }

    fn sign_ins(&self) -> MutexGuard<'_, HashMap<String, Vec<String>>> {
        lock(&self.sign_ins)
    }

    fn sign_ins_through(&self, logins: &[String]) -> Vec<String> {
        let sign_ins = self.sign_ins();
        let same = sign_ins.iter().filter(|(_, through)| **through == logins);
        same.map(|(id, _)| id.clone()).collect()
    }

    /// The sign-in at `id`'s control socket is a new one.
    pub(super) fn signed_in_anew(&self, id: &str) {
        self.sign_ins().remove(id);
    }

    /// End the sign-ins that nothing uses once `id` is gone: its own, and one that was kept for
    /// it when the workspace it was made for was disconnected.
    pub(super) async fn end_sign_ins(&self, id: &str) -> Result<()> {
        let logins = self.keeper.get().map(|keeper| keeper.logins_of(id));
        let mut ends = self.sign_ins_through(&logins.unwrap_or_default());
        let choices = self.choices.read();
        ends.retain(|other| other != id && !choices.wants(other));
        ends.push(id.to_owned());
        for end in ends {
            self.sign_ins().remove(&end);
            authentication::cancel_connection(&end);
            let Ok(c) = self.connection(id).await else {
                continue;
            };
            let control = self.control_path(&end)?;
            if control.exists() {
                ask_master(&c, &control, "exit").await;
            }
        }
        Ok(())
    }

    /// Whether a sign-in is live behind `control`, or `None` when it did not say.
    async fn is_signed_in(&self, c: &Connection, control: &Path) -> Option<bool> {
        if !control.exists() {
            return Some(false);
        }
        ask_master(c, control, "check").await
    }

    /// The first half of a dial, over an `ssh` just started: the workspace proves that it is
    /// the one `c` pinned, and the bridge says what it can do.
    async fn greet(&self, id: &str, c: &Connection, transport: &mut Transport) -> Result<Greeting> {
        let challenge_nonce = hello_nonce();
        let hello = match transport
            .request(
                "hello",
                json!({"challenge_nonce":challenge_nonce}),
                None,
                None,
                None,
            )
            .await
        {
            Ok(hello) => hello,
            // L7: the bridge found no server, only the tombstone it left when the host deleted
            // the workspace: a member idle through the grace period, or offline then. The
            // refusal replaces the SSH failure, so every door answers the same 409.
            Err(error) if bridge_said_deleted(&error) => {
                return Err(self.note_workspace_deleted(id).await.into());
            }
            Err(error) => return Err(error),
        };
        let verified = Self::verify_workspace_identity(c, &hello, &challenge_nonce)?;
        // A server counting down to its erase answers nothing but `hello` (OW-5).
        if hello_says_deleted(&hello) {
            return Err(self.note_workspace_deleted(id).await.into());
        }
        let broker_takes_full = verified
            .broker
            .capabilities
            .iter()
            .any(|capability| capability == REMOTE_ACCESS_CAPABILITY);
        // OW-6: what the person's own bridge can do, asked once per verified connect, before
        // the connection reads as connected. A bridge that broke answering leaves the transport
        // ended, which is then found as any bridge that ended.
        let hello = Self::ask_bridge(transport).await;
        Ok(Greeting {
            verified,
            bridge: BridgeState {
                hello,
                broker_takes_full,
            },
        })
    }

    /// A person's dial, both halves, under the connection's lifecycle guard.
    async fn connect_locked(
        &self,
        id: &str,
        bound: Bound<'_>,
        way: &mut Way,
    ) -> Result<Connection> {
        // Its host deleted the workspace, whose server has stopped for good: a dial, a person's
        // or the keeper's own, could only learn that again (L6, L7).
        if self.workspace_deleted(id) {
            return Err(self.workspace_deleted_refusal(id).await.into());
        }
        let c = self.connection(id).await?;
        self.require_bound_connection(&c, bound)?;
        let own = self.control_path(id)?;
        way.verified = c.node_id.is_some();
        way.hops = Transport::route(&c, &own).await?;
        let over = self.sign_in_for(&c, &way.hops).await?;
        way.over_sign_in = over.live().is_some();
        let mut transport = Transport::connect_over(&c, over.live().unwrap_or(&own))?;
        let Greeting { verified, bridge } = self.greet(id, &c, &mut transport).await?;
        let connected = self.adopt_verified_hello(id, &c, verified).await?;
        way.verified = true;
        // `ssh` goes over its own sign-in also when that one was too slow to say that it is
        // there. So nothing shows that the key alone was enough.
        way.over_sign_in |= matches!(over, SignIn::OwnDidNotSay);
        self.remember_bridge(id, bridge);
        let transport = Arc::new(Mutex::new(transport));
        let replaced = self
            .transports
            .lock()
            .await
            .insert(id.into(), Arc::clone(&transport));
        if let Some(replaced) = replaced {
            // Its keepalive sees it is no longer current and stops; its `ssh` ends here, or
            // when a request still holding it lets go.
            self.end_check(&replaced);
            if let Ok(mut old) = replaced.try_lock() {
                old.close().await;
            }
        }
        // An ended membership's code went with the error this connect cleared.
        self.clear_error_code(id);
        self.start_keepalive(id, &transport);
        self.ask_again_for_revocations(id).await;
        Ok(connected)
    }

    /// Whoever connected, a revocation the workspace has not confirmed is asked again (F3).
    pub(super) async fn ask_again_for_revocations(&self, id: &str) {
        if !self.unconfirmed_revocations(id).await.is_empty() {
            self.schedule_revocation_retries(id);
        }
    }

    /// The keeper's dial of `id` over `way`, both halves.
    async fn dial_unattended(
        &self,
        id: &str,
        way: &Unattended,
        over_sign_in: bool,
        generation: u64,
    ) -> Tried {
        let hosts = way.hops.len();
        let Ok(c) = self.connection(id).await else {
            return Tried::failed(Kind::Local);
        };
        let mut transport = match Transport::connect_unattended(&c, way) {
            Ok(transport) => transport,
            Err(error) => {
                self.note_failed_dial(id, Some(generation), &error).await;
                return tried(&error, 0, hosts);
            }
        };
        let greeted = async {
            let greeting = self.greet(id, &c, &mut transport).await?;
            self.check_membership(id, &greeting, &mut transport).await?;
            Ok(greeting)
        };
        let greeted = tokio::time::timeout(GREETING_LIMIT, greeted).await;
        let greeted = match greeted {
            Ok(greeted) => greeted,
            Err(_) => Err(transport.give_up().await),
        };
        let signed_in = transport.signed_in();
        let address = signed_in.first().and_then(|host| host.address);
        let greeting = match greeted {
            Ok(greeting) => greeting,
            Err(error) => {
                // Over a sign-in made earlier `ssh` prints no line about any host.
                let passed = if over_sign_in {
                    hosts
                } else {
                    way.passed(&signed_in)
                };
                let tried = Tried {
                    address,
                    sign_in_ended: over_sign_in,
                    ..tried(&error, passed, hosts)
                };
                // What `ssh` says when its sign-in is gone tells nobody anything.
                if !tried.lost_its_sign_in() {
                    self.note_failed_dial(id, Some(generation), &error).await;
                }
                return tried;
            }
        };
        let publish = self.publish(id, &c, greeting, transport, generation);
        match tokio::time::timeout(PUBLISH_LIMIT, publish).await {
            Ok(Ok(Published::Ours)) => {
                self.look_around_after_a_dial(id);
                Tried {
                    address,
                    ..Tried::worked()
                }
            }
            Ok(Ok(Published::Theirs)) => Tried::worked(),
            Ok(Ok(Published::NotNow)) | Err(_) => Tried::failed(Kind::Local),
            Ok(Err(error)) => {
                self.note_failed_dial(id, Some(generation), &error).await;
                tried(&error, hosts, hosts)
            }
        }
    }

    /// Ask a workspace that accepted this device before whether it still counts the account in:
    /// it may have ended the membership while Biorouter was not running. Not signed, because the
    /// device key may be behind a question. An answer that cannot be read ends nothing.
    async fn check_membership(
        &self,
        id: &str,
        greeting: &Greeting,
        transport: &mut Transport,
    ) -> Result<()> {
        let broker = &greeting.verified.broker;
        let can_say = broker
            .capabilities
            .iter()
            .any(|capability| capability == authentication::ACCOUNT_IDENTITY_CAPABILITY);
        if !can_say || !self.was_member(id) {
            return Ok(());
        }
        let answer = transport
            .request("account.status", json!({}), None, None, None)
            .await;
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) if transport.has_ended() => return Err(error),
            Err(_) => return Ok(()),
        };
        let role = AccountStatus::read(&answer).map(|status| status.role);
        if !matches!(role, Ok(AccountRole::Removed | AccountRole::None)) {
            return Ok(());
        }
        self.forget_member(id);
        let signed_name = broker.workspace_name.clone();
        let workspace = match signed_name.filter(|name| biorouter_crew::workspace_name_valid(name))
        {
            Some(name) => name,
            None => self.workspace_label(id).await,
        };
        Err(MembershipOver(workspace).into())
    }

    /// The second half of the keeper's dial: make `transport` the bridge of `id`, if the person
    /// still wants that and everything it was dialled with still holds. Otherwise its `ssh` ends
    /// here.
    async fn publish(
        &self,
        id: &str,
        c: &Connection,
        greeting: Greeting,
        transport: Transport,
        generation: u64,
    ) -> Result<Published> {
        let _lifecycle = self.connection_guard(id).await?;
        // Another process may have edited or removed it.
        self.refresh_registry().await;
        if authentication::ensure_connect_available(id).is_err() {
            return Ok(Published::NotNow);
        }
        let mut registry = self.registry.lock().await;
        let mut transports = self.transports.lock().await;
        // Nothing is awaited from here on, so an action of the person that ends this dial finds
        // either all of it done or nothing.
        let current = self
            .keeper
            .get()
            .is_some_and(|keeper| keeper.is_current(id, generation));
        if !current || !self.choices.read().wants(id) || self.is_unreadable() {
            return Ok(Published::NotNow);
        }
        if self.is_in_the_way(transports.get(id)) {
            return Ok(Published::Theirs);
        }
        let Greeting { verified, bridge } = greeting;
        let VerifiedHello { node_id, broker } = verified;
        self.adopt_without_waiting(&mut registry, id, c, &node_id)?;
        self.remember_broker(id, broker);
        self.remember_bridge(id, bridge);
        let transport = Arc::new(Mutex::new(transport));
        if let Some(silent) = transports.insert(id.into(), Arc::clone(&transport)) {
            self.end_check(&silent);
        }
        self.clear_error_code(id);
        self.start_keepalive(id, &transport);
        Ok(Published::Ours)
    }

    /// Whether a bridge that is there already is to be kept. One that is still being asked
    /// whether it answers is not: another that did answer takes its place.
    fn is_in_the_way(&self, bridge: Option<&Arc<Mutex<Transport>>>) -> bool {
        bridge.is_some_and(|bridge| is_live(bridge) && !self.is_being_checked(bridge))
    }

    /// [`CrewManager::adopt_verified_hello`]'s edit for a dial nobody waits for. What describes
    /// this process alone is not written, and a file another process is writing is not waited
    /// for: everything that reads the registry would wait too.
    fn adopt_without_waiting(
        &self,
        registry: &mut Registry,
        id: &str,
        c: &Connection,
        node_id: &str,
    ) -> Result<()> {
        let mut adopted = registry.clone();
        Self::adopt_node(&mut adopted, id, c, node_id.to_owned())?;
        let mut to_save = adopted.clone();
        for (saved, here) in to_save.connections.iter_mut().zip(&registry.connections) {
            saved.status.clone_from(&here.status);
            saved.last_error.clone_from(&here.last_error);
        }
        if serde_json::to_value(&to_save)? == serde_json::to_value(&*registry)? {
            *registry = adopted;
            return Ok(());
        }
        let lock = self.try_lock_saved_registry();
        self.edit_saved_registry(registry, lock, Unsaved::Discard, |registry| {
            Self::adopt_node(registry, id, c, node_id.to_owned())
        })??;
        Ok(())
    }

    /// Leave `error` showing on `id`, unless `generation` is over.
    pub(super) async fn note_failed_dial(
        &self,
        id: &str,
        generation: Option<u64>,
        error: &anyhow::Error,
    ) {
        let message = error.to_string();
        let mut registry = self.registry.lock().await;
        let over = generation.is_some_and(|generation| {
            let keeper = self.keeper.get();
            !keeper.is_some_and(|keeper| keeper.is_current(id, generation))
        });
        if over {
            return;
        }
        if let Some(connection) = registry.connections.iter_mut().find(|c| c.id == id) {
            connection.status = "disconnected".into();
            connection.last_error = Some(message.clone());
        }
        self.note_error_code(id, error, &message);
    }

    /// Save, for the next start, that `id`'s workspace accepted this device. Nobody waits.
    pub(super) fn save_member(&self, id: &str) {
        let (choices, choosing, id) = (self.choices.clone(), self.choosing.clone(), id.to_owned());
        tokio::spawn(async move {
            let in_order = choosing.lock_owned().await;
            // Unsaved, it holds here and is saved with the next choice that can be.
            let _ = tokio::task::spawn_blocking(move || {
                let _in_order = in_order;
                choices.choose(&id, Change::Member)
            })
            .await;
        });
    }

    /// End `id`'s bridge if the person disconnected or removed it in another Biorouter.
    async fn close_unwanted(&self, id: &str) -> Result<()> {
        let _lifecycle = self.connection_guard(id).await?;
        let choices = self.choices.read();
        let unwanted = if choices.connections.contains_key(id) {
            !choices.wants(id)
        } else {
            // Removed, or nothing about anybody could be read, which ends nothing.
            self.refresh_registry().await;
            self.connection(id).await.is_err()
        };
        if unwanted {
            self.disconnect_locked(id).await?;
        }
        Ok(())
    }

    /// After the keeper connected `id`: ask again about what is unconfirmed there, and find out
    /// whether this computer is still a member. On its own, since both send requests.
    fn look_around_after_a_dial(&self, id: &str) {
        let Some(manager) = self.this.get().and_then(Weak::upgrade) else {
            return;
        };
        let id = id.to_owned();
        tokio::spawn(async move {
            manager.ask_again_for_revocations(&id).await;
            manager.probe_membership(&id).await;
        });
    }
}

/// The keeper's way to dial this manager's connections.
struct Dials {
    manager: Weak<CrewManager>,
    /// Each route as last read, until it is dialled.
    ways: StdMutex<HashMap<String, Unattended>>,
    /// Whose last dial a live sign-in did not carry. A server lets only so many share one.
    not_carried: StdMutex<HashSet<String>>,
}

#[async_trait]
impl Dialler for Dials {
    async fn route(&self, id: &str) -> Result<Route, Kind> {
        let manager = self.manager.upgrade().ok_or(Kind::Local)?;
        if manager.workspace_deleted(id) {
            return Err(Kind::Ended(Ended::WorkspaceDeleted));
        }
        manager.refresh_registry().await;
        let c = manager.connection(id).await.map_err(|_| Kind::Local)?;
        let read = async {
            let own = manager.control_path(id)?;
            let mut way = Transport::unattended_route(&c, &own, &manager.root).await?;
            let over = manager.sign_in_for(&c, &way.hops).await?;
            let alone = !way.needs_sign_in && lock(&self.not_carried).contains(id);
            match over.live() {
                Some(control) if !alone => way.go_over(control),
                Some(_) => way.go_alone(),
                None => {}
            }
            anyhow::Ok((way, over.live().is_some() && !alone))
        };
        match read.await {
            Ok((way, over_sign_in)) => {
                let route = route_over(
                    &way.hops,
                    way.needs_sign_in,
                    over_sign_in,
                    c.node_id.is_some(),
                );
                lock(&self.ways).insert(id.to_owned(), way);
                Ok(route)
            }
            Err(error) => {
                manager.note_failed_dial(id, None, &error).await;
                Err(tried(&error, 0, 0).result.err().unwrap_or(Kind::Local))
            }
        }
    }

    async fn dial(&self, id: &str, route: &Route, generation: u64, _by: By) -> Tried {
        let way = lock(&self.ways).remove(id);
        let (Some(manager), Some(way)) = (self.manager.upgrade(), way) else {
            return Tried::failed(Kind::Local);
        };
        if manager.is_in_the_way(manager.transports.lock().await.get(id)) {
            return Tried::worked();
        }
        let tried = manager
            .dial_unattended(id, &way, route.over_sign_in, generation)
            .await;
        // One that only said nothing may be waiting for the network to come back.
        let turned_away = tried.lost_its_sign_in() && tried.result != Err(Kind::Silent);
        let mut not_carried = lock(&self.not_carried);
        if turned_away {
            not_carried.insert(id.to_owned());
        } else {
            not_carried.remove(id);
        }
        tried
    }

    async fn check(&self, id: &str) -> bool {
        match self.manager.upgrade() {
            Some(manager) => manager.answers(id).await,
            None => false,
        }
    }

    async fn close(&self, id: &str) {
        let Some(manager) = self.manager.upgrade() else {
            return;
        };
        if let Err(error) = manager.close_unwanted(id).await {
            tracing::warn!(connection = id, %error, "Couldn't end a Crew connection that was disconnected in another Biorouter");
        }
    }

    fn shown(&self, id: &str) {
        link_changed(id);
    }
}

/// Every open Crew view reads how `id` stands again.
fn link_changed(id: &str) {
    let ids = ChangeIds {
        connection_id: Some(id.into()),
        ..ChangeIds::default()
    };
    changes::publish("link", ids);
}

/// For the keeper of the one manager that every test of this process shares: its tasks must not
/// end with the runtime of the test that used it first.
#[cfg(test)]
pub(super) fn runtime_for_all_tests() -> Handle {
    static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> = std::sync::LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime for the shared keeper")
    });
    RUNTIME.handle().clone()
}
