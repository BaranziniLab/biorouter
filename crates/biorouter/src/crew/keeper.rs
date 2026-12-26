//! Keeps the connections a person wants up: when each is dialled again, and when it is not.
//!
//! One keeper per process holds every link. It knows no `ssh`: a [`Dialler`] reads routes and
//! dials, a [`Clock`] says when, and [`Addresses`] says whether the network changed, so the same
//! rules run on every system and a test can let a week pass.
//!
//! **Who waits.** Most failures are the server's or the login's, not the workspace's. The wait is
//! then kept for that server or login ([`Scope`]), one workspace tries for all of them, and its
//! success lets the others follow. A route has every host on it, so a jump host's refusal holds
//! every workspace behind it.
//!
//! **What a server sees.** A server may lock out an address or an account that is refused or cut
//! too often, so those limits are counted in `stay-connected.json`, read and marked under its
//! lock before each dial: a restart, a crash and a second Biorouter share one count. A dial that
//! cannot be marked is not made.
//!
//! **The person goes first.** [`Keeper::take_over`] ends a dial in progress and raises the link's
//! generation; what an older generation brings back changes nothing.
//!
//! Times are wall-clock times since 1970, so sleep cannot stretch a wait. A clock that is set
//! back takes every time kept here with it. No lock is held while anything is awaited.

use super::keepalive::KeepaliveTiming;
use super::link_state::{at_rest, LinkReason, LinkState, LinkView, Told};
use super::stay_connected::{Choice, Ended, Login, Saved, Server, StayConnected};
use super::{SshFailure, SshFailureKind, SshPolicyRefused, WorkspaceIdentityError};
use anyhow::Result;
use async_trait::async_trait;
use rand::{rngs::StdRng, Rng, SeedableRng};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;
use tokio::task::{spawn_blocking, AbortHandle};

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// Every number the keeper goes by.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pace {
    /// The gaps after the first failures that say nothing against this computer, and the gap
    /// from then on, without end.
    pub(super) retry_delays: [Duration; 3],
    pub(super) late_retry_every: Duration,
    /// The gap while the workspace's server is not running, and for how long: its host
    /// starting it again is the likely next event.
    pub(super) broker_down_every: Duration,
    pub(super) broker_down_for: Duration,
    /// The gaps after a connection the server closed before the sign-in: the first ones, the
    /// next ones until `closed_for` is over, and the gap from then on. The first is short,
    /// because a server that goes down or comes up closes connections for a moment.
    pub(super) closed_delays: [Duration; 3],
    pub(super) closed_every: Duration,
    pub(super) closed_for: Duration,
    pub(super) closed_late_every: Duration,
    /// Each gap is multiplied by a random number between these.
    pub(super) jitter: (f64, f64),
    /// A dropped link is dialled at once, but not sooner than this after its last dial.
    pub(super) after_own_dial: Duration,
    /// A link up for less than this makes the next gap longer: one that keeps breaking would fill
    /// the workspace's places for this account.
    pub(super) steady_after: Duration,
    /// Dials at once, for how long one counts among them, and the most `ssh` at any moment.
    pub(super) places: usize,
    pub(super) place_for: Duration,
    pub(super) most_dials: usize,
    /// Two of them never start closer together, also when everything is due at once.
    pub(super) dials_apart: Duration,
    /// From the start of `ssh` to a verified `hello`.
    pub(super) dial_limit: Duration,
    /// Events that come together are one.
    pub(super) join_events: Duration,
    /// Dials an event may bring forward for one server, in `event_window`.
    pub(super) event_dials: usize,
    pub(super) event_window: Duration,
    /// How long after a closed connection an event may bring the next dial forward.
    pub(super) event_rest: Duration,
    /// Sign-ins a server may refuse in `refused_window` with nobody at the computer: for one
    /// login, and for all logins there.
    pub(super) refused_per_login: usize,
    pub(super) refused_per_server: usize,
    pub(super) refused_window: Duration,
    /// For how long a server may hold a refusal against this address. That long it counts for the
    /// server also when the person has shown since that a key is enough there.
    pub(super) refused_lingers: Duration,
    /// The least time between two of them, and how long the server is left alone after one.
    pub(super) refused_apart: Duration,
    pub(super) refused_rest: Duration,
    /// Connections one server may close before the sign-in, in `closed_window`.
    pub(super) closed_most: usize,
    pub(super) closed_window: Duration,
    /// The least time before a login that did not answer is tried once more.
    pub(super) silent_rest: Duration,
    /// How long a workspace this computer has never verified is tried after the person's
    /// Connect: its address may be wrong.
    pub(super) unverified_for: Duration,
    /// How long a person's own action holds a link that nothing settled since.
    pub(super) person_for: Duration,
    /// How long a bridge that is asked after a sleep may say nothing before another is dialled
    /// beside it.
    pub(super) silent_for: Duration,
    /// How often the clock and the network are looked at while something is wanted, and a
    /// sign-in that did not say in time that it is there.
    pub(super) tick: Duration,
    /// How many times in a row such a sign-in is asked again before it is as good as gone.
    pub(super) sign_in_asks: u32,
    /// A wall clock this far ahead of a tick means that the computer slept.
    pub(super) slept: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        let timing = KeepaliveTiming::default();
        Self {
            retry_delays: timing.retry_delays,
            late_retry_every: timing.late_retry_every,
            broker_down_every: timing.broker_down_every,
            broker_down_for: 10 * MINUTE,
            closed_delays: [Duration::from_secs(30), 2 * MINUTE, 8 * MINUTE],
            closed_every: 10 * MINUTE,
            closed_for: 2 * HOUR,
            closed_late_every: 30 * MINUTE,
            jitter: (0.8, 1.2),
            after_own_dial: Duration::from_secs(20),
            steady_after: 2 * MINUTE,
            places: 4,
            place_for: Duration::from_secs(10),
            most_dials: 12,
            dials_apart: Duration::from_millis(500),
            dial_limit: Duration::from_secs(45),
            join_events: Duration::from_secs(1),
            event_dials: 4,
            event_window: 10 * MINUTE,
            event_rest: 2 * MINUTE,
            refused_per_login: 2,
            refused_per_server: 4,
            refused_window: 24 * HOUR,
            refused_lingers: 10 * MINUTE,
            refused_apart: 20 * MINUTE,
            refused_rest: MINUTE,
            closed_most: 3,
            closed_window: 10 * MINUTE,
            silent_rest: 10 * MINUTE,
            unverified_for: HOUR,
            person_for: 2 * MINUTE,
            silent_for: Duration::from_secs(10),
            tick: Duration::from_secs(15),
            sign_in_asks: 3,
            slept: MINUTE,
        }
    }
}

impl From<KeepaliveTiming> for Pace {
    /// The same pace, with the gaps `timing` has. A shorter first gap (a test's) shortens what
    /// comes before it too.
    fn from(timing: KeepaliveTiming) -> Self {
        let pace = Self::default();
        let first = timing.retry_delays[0];
        Self {
            retry_delays: timing.retry_delays,
            late_retry_every: timing.late_retry_every,
            broker_down_every: timing.broker_down_every,
            after_own_dial: first,
            dials_apart: pace.dials_apart.min(first),
            join_events: pace.join_events.min(first),
            silent_for: pace.silent_for.min(first),
            tick: timing.tick / 2,
            ..pace
        }
    }
}

/// The time of day, as every process on this computer sees it.
pub(super) trait Clock: Send + Sync {
    /// Since 1970.
    fn now(&self) -> Duration;
}

pub(super) struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Duration {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
    }
}

/// Which network a server is reached over.
pub(super) trait Addresses: Send + Sync {
    /// The local address this computer would use now for `server`, or for a server whose address
    /// is not known yet. Sends nothing and does not wait.
    fn local_for(&self, server: Option<IpAddr>) -> Option<IpAddr>;
}

/// `stay-connected.json`, or what stands in for it in a test.
pub(super) trait Store: Send + Sync {
    fn read(&self) -> Arc<Saved>;
    /// Change the file under its lock. An error means that nothing was saved.
    fn change(&self, edit: &mut dyn FnMut(&mut Saved)) -> Result<()>;
    /// Whether a choice of the person still has to be saved, which any change does.
    fn has_unsaved(&self) -> bool {
        false
    }
}

impl Store for StayConnected {
    fn read(&self) -> Arc<Saved> {
        StayConnected::read(self)
    }
    fn change(&self, edit: &mut dyn FnMut(&mut Saved)) -> Result<()> {
        StayConnected::change(self, |saved| edit(saved))
    }
    fn has_unsaved(&self) -> bool {
        StayConnected::has_unsaved(self)
    }
}

/// One host on a route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stop {
    /// Its resolved name, to match what `ssh` prints. Never logged.
    pub(super) host: String,
    /// What stands for the server and for the login there in the file.
    pub(super) server: String,
    pub(super) login: String,
}

/// What is known, just before a dial, of the sign-ins the person made that it can go over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SignIn {
    /// None is there, so `ssh` signs in afresh.
    #[default]
    None,
    /// One is there, so no host on the route is asked for another.
    Live,
    /// The workspace's own did not say in time. `ssh` goes over it if it is there.
    OwnDidNotSay,
    /// That of another workspace did not say in time. `ssh` signs in afresh.
    OtherDidNotSay,
}

impl SignIn {
    /// Whether the next look may still find one there.
    fn may_be_there(self) -> bool {
        matches!(self, Self::OwnDidNotSay | Self::OtherDidNotSay)
    }

    /// Whether a dial that worked shows that `ssh` signed in with nobody there.
    fn was_afresh(self) -> bool {
        matches!(self, Self::None | Self::OtherDidNotSay)
    }
}

/// How a workspace is reached, as the person's settings say now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Route {
    /// In the order they are reached; the last is the workspace's server.
    pub(super) stops: Vec<Stop>,
    /// This route can only be dialled over a sign-in the person already made.
    pub(super) needs_sign_in: bool,
    pub(super) sign_in: SignIn,
    /// This computer has verified the workspace before.
    pub(super) verified: bool,
}

impl Route {
    pub(super) fn is_over_sign_in(&self) -> bool {
        self.sign_in == SignIn::Live
    }

    fn servers(&self) -> impl Iterator<Item = &str> {
        self.stops.iter().map(|stop| stop.server.as_str())
    }
    fn logins(&self) -> impl Iterator<Item = &str> {
        self.stops.iter().map(|stop| stop.login.as_str())
    }
}

/// How one dial ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tried {
    pub(super) result: Result<(), Kind>,
    /// How many hosts, from the first, accepted the sign-in.
    pub(super) passed: usize,
    /// The host `ssh` named as the one that refused, when it named one.
    pub(super) named: Option<String>,
    /// Where the first host was reached.
    pub(super) address: Option<IpAddr>,
    /// It went over a sign-in made earlier, and that did not carry it as far as the workspace:
    /// no server or login was asked for anything, so none is held for it.
    pub(super) sign_in_ended: bool,
}

impl Tried {
    pub(super) fn worked() -> Self {
        Self::ended(Ok(()))
    }
    pub(super) fn failed(kind: Kind) -> Self {
        Self::ended(Err(kind))
    }
    fn ended(result: Result<(), Kind>) -> Self {
        Self {
            result,
            passed: 0,
            named: None,
            address: None,
            sign_in_ended: false,
        }
    }

    /// Whether a sign-in made earlier did not carry this dial, which then met nobody.
    pub(super) fn lost_its_sign_in(&self) -> bool {
        self.sign_in_ended && self.result.is_err_and(Kind::is_on_the_way)
    }

    /// Read a dial's error. `passed` is how many of the route's `hosts` accepted the sign-in.
    pub(super) fn from_error(error: &anyhow::Error, passed: usize, hosts: usize) -> Self {
        let failure = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<SshFailure>());
        Self {
            passed,
            named: failure.and_then(|failure| failure.host.clone()),
            ..Self::failed(Kind::of(error, failure, passed >= hosts))
        }
    }
}

/// Makes the dials. Dropping a future ends what it started.
#[async_trait]
pub(super) trait Dialler: Send + Sync + 'static {
    /// How `id` is reached now. Reads settings only and connects to nothing.
    async fn route(&self, id: &str) -> Result<Route, Kind>;
    /// Dial `id` over `route` and, if it answers as the workspace it is pinned to, make that its
    /// connection, unless `generation` is no longer the link's.
    async fn dial(&self, id: &str, route: &Route, generation: u64, by: By) -> Tried;
    /// `id` is up, and nothing here says that the person wants it. End its bridge if they
    /// disconnected or removed it in another Biorouter, and tell [`Keeper::dropped`].
    async fn close(&self, _id: &str) {}
    /// This computer slept, or went to another network, while `id` was up. Whether its bridge
    /// still answers, however long that takes; one that does not is ended.
    async fn check(&self, id: &str) -> bool;
    /// `id` reads differently now, whoever or whatever changed it.
    fn shown(&self, _id: &str) {}
}

/// Why a link is not up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// The server cannot be reached, or the connection was cut after the sign-in.
    NoPath,
    /// A connection that was up has ended.
    BridgeEnded,
    /// The workspace's server does not run.
    BrokerDown,
    /// The server closed the connection before the sign-in and did not say why.
    ClosedEarly,
    /// The workspace has no place left for this account.
    AccountFull,
    /// Crew ran on the server and ended for a reason not known here.
    BridgeFailed,
    /// Nothing answered in time while `ssh` still ran. The login may wait for the person.
    Silent,
    /// This computer could not start the dial.
    Local,
    /// Crew cannot be run in the account there.
    BridgeMissing,
    SignInNeeded,
    KeyRefused,
    /// The server has refused as many unattended sign-ins as it may, this login's or others'. What
    /// it wants of this login is not known here.
    RefusedEarlier,
    HostKeyUnknown,
    HostKeyChanged,
    IdentityMismatch,
    PolicyRefused,
    Ended(Ended),
}

/// Whose wait a failure is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holds {
    Link,
    Server,
    Login,
}

impl Kind {
    fn of(error: &anyhow::Error, failure: Option<&SshFailure>, all_passed: bool) -> Self {
        let is_a = |test: fn(&(dyn std::error::Error + 'static)) -> bool| error.chain().any(test);
        if is_a(|cause| cause.is::<WorkspaceIdentityError>()) {
            return Self::IdentityMismatch;
        }
        if is_a(|cause| cause.is::<SshPolicyRefused>()) {
            return Self::PolicyRefused;
        }
        let Some(failure) = failure else {
            return Self::Local;
        };
        match failure.kind {
            SshFailureKind::AuthRequired => Self::SignInNeeded,
            SshFailureKind::KeyRefused => Self::KeyRefused,
            SshFailureKind::HostKeyUnknown => Self::HostKeyUnknown,
            SshFailureKind::HostKeyChanged => Self::HostKeyChanged,
            SshFailureKind::Unreachable => Self::NoPath,
            SshFailureKind::BridgeMissing => Self::BridgeMissing,
            SshFailureKind::BrokerNotRunning => Self::BrokerDown,
            SshFailureKind::WorkspaceDeleted => Self::Ended(Ended::WorkspaceDeleted),
            SshFailureKind::Other => {
                let said = |words: &str| {
                    let detail = failure.detail.as_deref().unwrap_or_default();
                    detail.lines().any(|line| line.starts_with(words))
                };
                if failure.stalled() {
                    Self::Silent
                } else if failure.code == "ssh_response_id_mismatch"
                    || said("Error: quota_exceeded:")
                {
                    Self::AccountFull
                } else if said("Error: identity_mismatch") {
                    Self::IdentityMismatch
                } else if failure.status != "exit_255" {
                    // The remote side ended by itself, so the server took the sign-in.
                    Self::BridgeFailed
                } else if all_passed {
                    Self::NoPath
                } else {
                    Self::ClosedEarly
                }
            }
        }
    }

    /// Whether a failure like this is the way's, and not the workspace's.
    pub(super) fn is_on_the_way(self) -> bool {
        self.holds() != Holds::Link
    }

    fn holds(self) -> Holds {
        match self {
            Self::NoPath | Self::ClosedEarly | Self::HostKeyUnknown | Self::HostKeyChanged => {
                Holds::Server
            }
            Self::Silent | Self::SignInNeeded | Self::KeyRefused | Self::RefusedEarlier => {
                Holds::Login
            }
            _ => Holds::Link,
        }
    }

    fn refused(self) -> bool {
        matches!(
            self,
            Self::SignInNeeded | Self::KeyRefused | Self::RefusedEarlier
        )
    }

    /// Whether a failure like this says nothing against this computer, so that a server has no
    /// reason to count it.
    fn is_harmless(self) -> bool {
        matches!(self, Self::NoPath | Self::BridgeEnded | Self::Local)
    }

    /// The gap after `failures` in a row, the first of them `since` ago. `None` waits for the
    /// person or for an event.
    fn gap(self, failures: u32, since: Duration, pace: &Pace) -> Option<Duration> {
        let growing = |gaps: [Duration; 3]| gaps.get(failures.saturating_sub(1) as usize).copied();
        match self {
            _ if self.is_harmless() => {
                Some(growing(pace.retry_delays).unwrap_or(pace.late_retry_every))
            }
            Self::BrokerDown if since < pace.broker_down_for => Some(pace.broker_down_every),
            Self::BrokerDown => Some(pace.late_retry_every),
            Self::ClosedEarly | Self::AccountFull | Self::BridgeFailed | Self::BridgeMissing => {
                Some(
                    growing(pace.closed_delays).unwrap_or(if since < pace.closed_for {
                        pace.closed_every
                    } else {
                        pace.closed_late_every
                    }),
                )
            }
            _ => None,
        }
    }

    /// Whether `by` may bring the next dial forward. A server that says no is not asked again
    /// because a window came to the front of another chat.
    fn woken_by(self, by: By) -> bool {
        match self {
            Self::Silent | Self::Ended(_) => false,
            Self::SignInNeeded | Self::KeyRefused | Self::RefusedEarlier => {
                matches!(by, By::Start | By::Network | By::App | By::Crew)
            }
            // `ssh` checks the host key before it offers a key, and a hotel's sign-in page is a
            // common cause.
            Self::HostKeyUnknown
            | Self::HostKeyChanged
            | Self::IdentityMismatch
            | Self::PolicyRefused => by == By::Network,
            _ => true,
        }
    }

    /// How long after the last failure an event has to wait.
    fn event_rest(self, pace: &Pace) -> Duration {
        match self {
            Self::ClosedEarly | Self::AccountFull | Self::BridgeFailed | Self::BridgeMissing => {
                pace.event_rest
            }
            _ => Duration::ZERO,
        }
    }
}

/// What started a dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum By {
    Start,
    Timer,
    Wake,
    Network,
    App,
    Crew,
    Request,
    SignIn,
    Sibling,
    Person,
    Edit,
}

/// Which links an event is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum About {
    Everything,
    Link(String),
    /// The links whose route begins at this server.
    Server(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Scope {
    Link(String),
    Server(String),
    Login(String),
}

/// What keeps everything in one [`Scope`] from being dialled.
#[derive(Clone, Debug)]
struct Hold {
    kind: Kind,
    /// Failures of this kind in a row that made the gap longer, and when the first and the last
    /// failure were.
    failures: u32,
    first_at: Duration,
    last_at: Duration,
    /// When it is tried again by itself; `None` waits for an event or the person.
    due: Option<Duration>,
    /// An event that may bring that forward, and the earliest time a limit lets it.
    event: Option<By>,
    event_from: Duration,
}

struct Link {
    /// A person connected it in this process, so it is this process's to keep.
    kept: bool,
    wanted: bool,
    ended: Option<Ended>,
    up_at: Option<u64>,
    /// Only what carries the current one changes anything.
    generation: u64,
    stage: Stage,
    /// As it was last read.
    route: Option<Route>,
    /// Read the route again before a hold on it counts: the person may have changed it.
    look_again: bool,
    /// How many times in a row its sign-in was asked again. A dial, a person's Connect or
    /// Disconnect, and a bridge that answers after all start it anew.
    sign_in_asks: u32,
    /// Failed dials and short lives in a row.
    failures: u32,
    /// The short lives alone, since it was last up for longer. A dial that never got through
    /// took none of the workspace's places, so only these make the gap after a drop longer.
    short_lives: u32,
    last_dial: Option<Duration>,
    /// Another service is dialling the same login, or its server is to be left alone.
    not_before: Duration,
    /// What the next dial is due to when nothing holds it.
    by: By,
    /// An event that came during a dial.
    missed: Option<By>,
    /// When the person last connected it here.
    person_at: Option<Duration>,
    /// Its bridge is asked whether it still answers.
    check: Option<Check>,
    told: Reading,
}

/// What a link was last said to read as, and what happened to it since.
#[derive(Clone, Copy)]
struct Reading {
    state: LinkState,
    reason: Option<LinkReason>,
    since: Duration,
    /// What brought about the next change.
    by: By,
    /// Dials since it was last up, and how long the last of them took.
    tries: u32,
    took: Option<Duration>,
    /// When it was no longer up.
    down_at: Option<Duration>,
}

/// A bridge that is asked whether it lived through a sleep or a change of network.
struct Check {
    /// Only this one's answer counts.
    number: u64,
    started: bool,
    by: By,
    since: Duration,
    /// It said nothing for too long, so the link reads as down and is dialled beside it. Holds
    /// since when the link had been up, for an answer that still comes: the first of the two
    /// is kept.
    silent: Option<Duration>,
}

enum Stage {
    Rest,
    /// A person's own action has it.
    Person {
        /// At the latest: nothing may have told how the action ended.
        until: Duration,
        /// Since when it is up, while the action has not ended its bridge.
        up: Option<Duration>,
    },
    Trying(Try),
    Up(Duration),
}

/// A dial in progress.
struct Try {
    task: AbortHandle,
    /// When its current part began: reading the route, then dialling.
    since: Duration,
    /// Set once it dials: the time of its marks in the file.
    mark: Option<u64>,
    sign_in: SignIn,
    local: Option<IpAddr>,
}

/// What is to be written about a try that is over.
#[derive(Clone, Debug)]
struct Record {
    /// The logins it marked, and when.
    marks: Vec<String>,
    at: u64,
    fact: Fact,
}

#[derive(Clone, Debug)]
enum Fact {
    Nothing,
    Worked {
        id: String,
        stops: Vec<Stop>,
        /// The person was there, so it says nothing about how a login answers without them.
        by_person: bool,
        /// Each host accepted a new sign-in just now.
        afresh: bool,
        address: Option<(String, IpAddr)>,
        at: u64,
    },
    /// Login and server of each host that may have refused.
    Refused(Vec<(String, String)>, u64),
    Silent(String, u64),
    Closed(String, u64),
    /// The person signed in there with their key alone.
    KeyWorked(Vec<Stop>, u64),
    Ended(String, Ended),
}

impl Record {
    fn apply(&self, saved: &mut Saved) {
        saved.unmark(self.marks.iter().map(String::as_str), self.at);
        match &self.fact {
            Fact::Nothing => {}
            Fact::Worked {
                id,
                stops,
                by_person,
                afresh,
                address,
                at,
            } => {
                if let Some(choice) = saved.connections.get_mut(id) {
                    choice.up_at = Some(*at);
                }
                if *by_person && *afresh {
                    key_worked(saved, stops, *at);
                }
                for stop in stops {
                    let Some(login) = saved.logins.get_mut(&stop.login) else {
                        continue;
                    };
                    if *by_person {
                        // One automatic try after the next drop, at once: a login that asks
                        // each time then asks once, and one that was only stuck is normal again.
                        login.silent = login.silent.min(1);
                        login.silent_at = None;
                    } else if *afresh {
                        login.silent = 0;
                        login.silent_at = None;
                    }
                }
                if let Some((server, address)) = address {
                    saved.servers.entry(server.clone()).or_default().address = Some(*address);
                }
            }
            Fact::Refused(hosts, at) => {
                for (login, server) in hosts {
                    let login = saved.logins.entry(login.clone()).or_default();
                    login.refused_at.push(*at);
                    let server = saved.servers.entry(server.clone()).or_default();
                    server.refused_at.push(*at);
                }
            }
            Fact::Silent(login, at) => {
                let login = saved.logins.entry(login.clone()).or_default();
                login.count_silence(*at);
            }
            Fact::Closed(server, at) => {
                let server = saved.servers.entry(server.clone()).or_default();
                server.closed_at.push(*at);
            }
            Fact::KeyWorked(stops, at) => key_worked(saved, stops, *at),
            Fact::Ended(id, ended) => {
                if let Some(choice) = saved.connections.get_mut(id) {
                    choice.end(*ended);
                }
            }
        }
    }
}

/// At `at`, the person needed nothing but their key at `stops`. So what was refused before says
/// nothing about their logins now, and [`allows`] says for how long it still counts for a server.
/// A refusal since then stays: this may be written late, and another service writes too.
fn key_worked(saved: &mut Saved, stops: &[Stop], at: u64) {
    for stop in stops {
        if let Some(login) = saved.logins.get_mut(&stop.login) {
            login.refused_at.retain(|refused| *refused > at);
        }
        if let Some(server) = saved.servers.get_mut(&stop.server) {
            server.key_worked_at = Some(at);
        }
    }
}

/// Why the file does not allow a dial now.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// Not wanted any more.
    Unwanted,
    /// Wait until then; it says nothing about the link.
    Busy(Duration),
    /// This login or server has used up what it allows. A dial may follow by itself at `due`,
    /// or for an event from `event_from`.
    Spent {
        scope: Scope,
        kind: Kind,
        due: Option<Duration>,
        event_from: Duration,
    },
}

/// The time at which the `most` last of `times` are no longer all within `window`, if they are.
/// Saved times are whole seconds, so one more keeps the real gap from being shorter.
fn full_until(times: &[u64], most: usize, window: Duration, now: Duration) -> Option<Duration> {
    let oldest = times.len().checked_sub(most).and_then(|at| times.get(at))?;
    let until = Duration::from_secs(oldest + 1) + window;
    (until > now).then_some(until)
}

/// Whether the limits in the file let `id` be dialled over `route` now.
fn allows(
    saved: &Saved,
    id: &str,
    route: &Route,
    now: Duration,
    pace: &Pace,
) -> Result<(), Refusal> {
    if !saved.wants(id) {
        return Err(Refusal::Unwanted);
    }
    let mut busy = None;
    for stop in &route.stops {
        let login = saved.logins.get(&stop.login).cloned().unwrap_or_default();
        let server = saved.servers.get(&stop.server).cloned().unwrap_or_default();
        let spent = |scope, kind, due, event_from| Refusal::Spent {
            scope,
            kind,
            due,
            event_from,
        };
        let this_login = || Scope::Login(stop.login.clone());
        let this_server = || Scope::Server(stop.server.clone());
        if login.silent > 1 {
            return Err(spent(this_login(), Kind::Silent, None, now));
        }
        if login.silent == 1 {
            let last: Vec<u64> = login.silent_at.into_iter().collect();
            if let Some(until) = full_until(&last, 1, pace.silent_rest, now) {
                return Err(spent(this_login(), Kind::Silent, Some(until), until));
            }
        }
        if login.is_dialling(now.as_secs()) {
            busy = busy.max(Some(now + pace.tick));
        }
        if route.is_over_sign_in() {
            continue;
        }
        let refused = &login.refused_at;
        let until = full_until(refused, pace.refused_per_login, pace.refused_window, now)
            .max(full_until(refused, 1, pace.refused_apart, now));
        if let Some(until) = until {
            return Err(spent(this_login(), Kind::RefusedEarlier, None, until));
        }
        let refused = &server.refused_at;
        let most = pace.refused_per_server;
        // Only what came after a key was last enough there is a reason to wait for the person.
        let known = refused.partition_point(|at| Some(*at) < server.key_worked_at);
        if let Some(until) = full_until(&refused[known..], most, pace.refused_window, now) {
            return Err(spent(this_server(), Kind::RefusedEarlier, None, until));
        }
        busy = busy
            .max(full_until(refused, 1, pace.refused_rest, now))
            .max(full_until(refused, most, pace.refused_lingers, now));
        let closed = &server.closed_at;
        if let Some(until) = full_until(closed, pace.closed_most, pace.closed_window, now) {
            return Err(spent(this_server(), Kind::ClosedEarly, Some(until), until));
        }
    }
    busy.map_or(Ok(()), |until| Err(Refusal::Busy(until)))
}

/// Forget what no limit counts any more.
fn prune(saved: &mut Saved, now: u64, pace: &Pace) {
    let within = |window: Duration| move |at: &u64| now.saturating_sub(*at) <= window.as_secs() + 1;
    let keep = |times: &mut Vec<u64>, window| {
        times.retain(within(window));
        // A clock that was set back may have left them out of order.
        times.sort_unstable();
    };
    for login in saved.logins.values_mut() {
        keep(&mut login.refused_at, pace.refused_window);
    }
    for server in saved.servers.values_mut() {
        keep(&mut server.refused_at, pace.refused_window);
        keep(&mut server.closed_at, pace.closed_window);
    }
}

/// Which of the links that the person wants are dialled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keeps {
    /// Those a person connected here.
    Own,
    /// As `Own`, and soon all of them.
    AllSoon,
    All,
}

/// A sign-in window the person has open.
struct SigningIn {
    /// What it signs in to. Its link may have no route yet, or one of older settings.
    logins: Vec<String>,
    until: Duration,
}

struct State {
    pace: Pace,
    links: BTreeMap<String, Link>,
    holds: HashMap<Scope, Hold>,
    keeps: Keeps,
    stopped: bool,
    /// When this keeper was made.
    began: Duration,
    generation: u64,
    /// When an event brought a dial forward, for each server.
    event_dials: HashMap<String, Vec<Duration>>,
    /// Events that wait for more of their kind, until the time.
    events: Vec<(By, About)>,
    events_at: Option<Duration>,
    /// The open sign-in windows, by the link each is for.
    signing_in: HashMap<String, SigningIn>,
    unwritten: Vec<Record>,
    /// The local address last seen for each first server, by what was known of its own.
    local: HashMap<(String, Option<IpAddr>), Option<IpAddr>>,
    /// When the last try began.
    last_start: Option<Duration>,
    /// The latest time seen, to notice a clock that was set back.
    seen: Duration,
    rng: StdRng,
}

/// What a [`Keeper`] works with.
pub(super) struct Parts {
    pub(super) store: Arc<dyn Store>,
    pub(super) dialler: Arc<dyn Dialler>,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) addresses: Arc<dyn Addresses>,
    pub(super) pace: Pace,
    /// For the jitter.
    pub(super) seed: u64,
}

pub(super) struct Keeper {
    parts: Parts,
    state: Mutex<State>,
    wake: Arc<Notify>,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        // Its task waits on this without holding the keeper.
        self.wake.notify_one();
    }
}

impl Keeper {
    /// A keeper that dials nothing until a person connects something or [`Self::keep_all`].
    /// Runs until it is dropped or stopped; must be made inside a Tokio runtime.
    pub(super) fn start(parts: Parts) -> Arc<Self> {
        let state = State {
            pace: parts.pace,
            links: BTreeMap::new(),
            holds: HashMap::new(),
            keeps: Keeps::Own,
            stopped: false,
            began: parts.clock.now(),
            generation: 0,
            event_dials: HashMap::new(),
            events: Vec::new(),
            events_at: None,
            signing_in: HashMap::new(),
            unwritten: Vec::new(),
            local: HashMap::new(),
            last_start: None,
            seen: parts.clock.now(),
            rng: StdRng::seed_from_u64(parts.seed),
        };
        let keeper = Arc::new(Self {
            parts,
            state: Mutex::new(state),
            wake: Arc::new(Notify::new()),
        });
        tokio::spawn(run(Arc::downgrade(&keeper), keeper.wake.clone()));
        keeper
    }

    /// Whether [`Self::keep_all`] comes in a moment: until then what the person wants reads as
    /// coming back, and not as off.
    pub(super) fn keep_all_soon(&self, soon: bool) {
        self.state().0.keeps = if soon { Keeps::AllSoon } else { Keeps::Own };
    }

    /// Dial every connection the person wants, also those nobody connected in this process.
    pub(super) fn keep_all(&self) {
        let saved = self.parts.store.read();
        let (mut state, now) = self.state();
        state.keeps = Keeps::All;
        // At once, so that none of them reads as off meanwhile.
        state.follow(&saved, now);
        drop(state);
        self.wake.notify_one();
        let count = |is: fn(&Choice) -> bool| saved.connections.values().filter(|c| is(c)).count();
        tracing::info!(
            "crew keeper: started wanted={} off={} ended={}",
            count(|choice| choice.wanted && choice.ended.is_none()),
            count(|choice| !choice.wanted && choice.ended.is_none()),
            count(|choice| choice.ended.is_some()),
        );
    }

    /// Something happened that may let a waiting link connect.
    pub(super) fn event(&self, by: By, about: About) {
        let (mut state, now) = self.state();
        state.events.push((by, about));
        state
            .events_at
            .get_or_insert(now + self.parts.pace.join_events);
        drop(state);
        self.wake.notify_one();
    }

    /// A person acts on `id`: end its dial and keep others from starting. What follows is told
    /// with the generation returned here, by [`Self::settle`].
    pub(super) fn take_over(&self, id: &str) -> u64 {
        let (mut state, now) = self.state();
        let generation = state.cancel(id);
        let link = state.link(id);
        let up = match link.stage {
            Stage::Up(since) => Some(since),
            Stage::Person { up, .. } => up,
            Stage::Rest | Stage::Trying(_) => None,
        };
        link.stage = Stage::Person {
            until: now + self.parts.pace.person_for,
            up,
        };
        drop(state);
        self.wake.notify_one();
        generation
    }

    /// The person's action on `id` is over and dialled nothing: the link goes on as it was,
    /// unless it was taken over again since.
    pub(super) fn let_go(&self, id: &str, generation: u64) {
        let (mut state, _) = self.state();
        let Some(link) = state.links.get_mut(id) else {
            return;
        };
        if link.generation != generation {
            return;
        }
        if let Stage::Person { up, .. } = link.stage {
            link.stage = up.map_or(Stage::Rest, Stage::Up);
        }
        drop(state);
        self.wake.notify_one();
    }

    /// Whether what `generation` brings back still counts for `id`.
    pub(super) fn is_current(&self, id: &str, generation: u64) -> bool {
        let (state, _) = self.state();
        state.links.get(id).map(|link| link.generation) == Some(generation)
    }

    /// How a connect of `id` ended, whoever started it. Nothing changes when `generation` is no
    /// longer the link's. False then.
    pub(super) fn settle(
        &self,
        id: &str,
        generation: u64,
        route: Option<Route>,
        tried: &Tried,
        by: By,
    ) -> bool {
        let saved = self.parts.store.read();
        let local = route
            .as_ref()
            .and_then(|route| self.local_address(&saved, route));
        let (mut state, now) = self.state();
        if state.links.get(id).map(|link| link.generation) != Some(generation) {
            return false;
        }
        state.settle(id, route, tried, by, now, local, &saved);
        drop(state);
        self.wake.notify_one();
        true
    }

    /// The bridge of `id` has ended by itself.
    pub(super) fn dropped(&self, id: &str) {
        let (mut state, now) = self.state();
        state.dropped(id, now);
        drop(state);
        self.wake.notify_one();
    }

    /// What check `number` of `id`'s bridge found.
    fn checked(&self, id: &str, number: u64, answered: bool) {
        let (mut state, now) = self.state();
        state.checked(id, number, answered, now);
        drop(state);
        self.wake.notify_one();
    }

    /// The bridge of `id` was ended here because of what the workspace answered, which another
    /// dial would not change.
    pub(super) fn refused(&self, id: &str, kind: Kind) {
        let saved = self.parts.store.read();
        let (mut state, now) = self.state();
        let Some(link) = state.links.get_mut(id) else {
            return;
        };
        // An answer that came late counts as much as one that came in time.
        let late = link
            .check
            .take()
            .is_some_and(|check| check.silent.is_some());
        let over = late || matches!(kind, Kind::Ended(_));
        match &mut link.stage {
            // The person's action brings its own answer.
            Stage::Person { up, .. } => *up = None,
            Stage::Up(_) => {
                state.settle(id, None, &Tried::failed(kind), By::Timer, now, None, &saved);
            }
            Stage::Rest | Stage::Trying(_) if over => {
                state.cut(id, now);
                state.settle(id, None, &Tried::failed(kind), By::Timer, now, None, &saved);
            }
            Stage::Rest | Stage::Trying(_) => {}
        }
        drop(state);
        self.wake.notify_one();
    }

    /// A person connects `id` here: from now on it is this process's to keep. An end that was
    /// noticed and not saved yet must not be saved over the choice they make now.
    pub(super) fn keep(&self, id: &str) {
        let (mut state, _) = self.state();
        let link = state.link(id);
        link.kept = true;
        link.told.by = By::Person;
        for record in &mut state.unwritten {
            if matches!(&record.fact, Fact::Ended(ended, _) if ended == id) {
                record.fact = Fact::Nothing;
            }
        }
    }

    /// The person changed what `id` waited for: its settings, or a host key they trust now.
    pub(super) fn changed(&self, id: &str) {
        let (mut state, _) = self.state();
        state.holds.remove(&Scope::Link(id.into()));
        let stops = state.link(id).stops();
        state.release(&stops, By::Edit);
        let link = state.link(id);
        link.look_again = true;
        link.due_to(By::Edit);
        drop(state);
        self.wake.notify_one();
    }

    /// The person trusts the key of a server that has one of these `names` now.
    pub(super) fn host_key_trusted(&self, names: &[&str]) {
        let (mut state, _) = self.state();
        let State { links, holds, .. } = &mut *state;
        let mut freed = HashSet::new();
        for stop in links.values().flat_map(Link::stops) {
            let scope = Scope::Server(stop.server.clone());
            let its_key =
                |hold: &Hold| matches!(hold.kind, Kind::HostKeyUnknown | Kind::HostKeyChanged);
            let named = names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&stop.host));
            if named && holds.get(&scope).is_some_and(its_key) {
                holds.remove(&scope);
                freed.insert(stop.server);
            }
        }
        for link in links.values_mut() {
            let passes_one = link
                .route
                .iter()
                .flat_map(Route::servers)
                .any(|server| freed.contains(server));
            if passes_one {
                link.due_to(By::Edit);
            }
        }
        drop(state);
        self.wake.notify_one();
    }

    /// The person is signing in to `stops` for `id`: nothing else is dialled over their logins
    /// until `until`.
    pub(super) fn signing_in(&self, id: &str, stops: &[Stop], until: Duration) {
        let logins = stops.iter().map(|stop| stop.login.clone()).collect();
        let sign_in = SigningIn { logins, until };
        self.state().0.signing_in.insert(id.into(), sign_in);
    }

    /// The sign-in for `id` is over. When it `worked`, everything that goes through its logins
    /// may be dialled again.
    pub(super) fn signed_in(&self, id: &str, worked: bool) {
        let (mut state, _) = self.state();
        state.signing_in.remove(id);
        if worked {
            let stops = state.link(id).stops();
            state.release(&stops, By::SignIn);
        }
        drop(state);
        self.wake.notify_one();
    }

    /// The person signed in to `stops` with their key alone.
    pub(super) fn key_worked(&self, stops: &[Stop]) {
        let (mut state, now) = self.state();
        state.unwritten.push(Record {
            marks: Vec::new(),
            at: 0,
            fact: Fact::KeyWorked(stops.to_vec(), now.as_secs()),
        });
        drop(state);
        self.wake.notify_one();
    }

    /// The connections whose sign-in holds its logins now.
    #[cfg(test)]
    pub(super) fn open_sign_ins(&self) -> Vec<String> {
        self.state().0.signing_in.keys().cloned().collect()
    }

    /// Whether another connection the person wants goes through the same logins as `id`, so that
    /// one sign-in is enough for both.
    pub(super) fn shares_logins(&self, id: &str) -> bool {
        let (state, _) = self.state();
        let logins = state.links.get(id).map(Link::logins).unwrap_or_default();
        !logins.is_empty()
            && state
                .links
                .iter()
                .any(|(other, link)| other != id && link.wanted && link.logins() == logins)
    }

    /// The logins on the way to `id`, as last read.
    pub(super) fn logins_of(&self, id: &str) -> Vec<String> {
        let (state, _) = self.state();
        state.links.get(id).map(Link::logins).unwrap_or_default()
    }

    /// Whether `id` may be up again within `wait`: it is being dialled, or will be by then.
    pub(super) fn may_connect_within(&self, id: &str, wait: Duration) -> bool {
        let (state, now) = self.state();
        let Some(link) = state.links.get(id) else {
            return false;
        };
        match link.stage {
            Stage::Rest if !link.wanted || state.signing_in.contains_key(id) => false,
            Stage::Rest => {
                !state.events.is_empty()
                    || state.due(id, now).is_some_and(|(at, ..)| at <= now + wait)
            }
            Stage::Person { .. } | Stage::Trying(_) | Stage::Up(_) => true,
        }
    }

    /// What `id` reads as now.
    pub(super) fn view(&self, id: &str) -> LinkView {
        let saved = self.parts.store.read();
        let (state, now) = self.state();
        state.view(&saved, id, now)
    }

    /// End every dial and take back its marks, so the next start does not read them as silences.
    /// All but those of a dial that may have asked the person for something ([`State::cut`]).
    pub(super) async fn stop(self: &Arc<Self>) {
        {
            let (mut state, now) = self.state();
            state.stopped = true;
            let ids: Vec<String> = state.links.keys().cloned().collect();
            for id in ids {
                state.cut(&id, now);
            }
        }
        self.wake.notify_one();
        self.write_records().await;
    }

    #[cfg(test)]
    pub(super) fn set_pace(&self, pace: Pace) {
        self.state().0.pace = pace;
    }

    /// When this keeper last dialled `id` itself.
    #[cfg(test)]
    pub(super) fn last_dial(&self, id: &str) -> Option<Duration> {
        self.state().0.links.get(id)?.last_dial
    }

    /// The state, with the time. Every time in it is brought back with a clock that was.
    fn state(&self) -> (MutexGuard<'_, State>, Duration) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let now = self.parts.clock.now();
        if now < state.seen {
            let step = state.seen - now;
            state.set_back(step);
        }
        state.seen = now;
        (state, now)
    }

    fn local_address(&self, saved: &Saved, route: &Route) -> Option<IpAddr> {
        let first = route.stops.first()?;
        let known = saved.servers.get(&first.server);
        self.parts
            .addresses
            .local_for(known.and_then(|server| server.address))
    }

    /// Change the file, with what earlier tries still have to tell it written first. The edit
    /// sees the state as it is under the file's lock, so a dial that a person ended meanwhile
    /// leaves no mark.
    fn write(&self, mut edit: impl FnMut(&mut Saved, &State, Duration)) -> Result<()> {
        let mut records = Vec::new();
        let written = self.parts.store.change(&mut |saved| {
            let (mut state, now) = self.state();
            records.append(&mut state.unwritten);
            for record in &records {
                record.apply(saved);
            }
            edit(saved, &state, now);
            saved.logins.retain(|_, login| *login != Login::default());
            saved
                .servers
                .retain(|_, server| *server != Server::default());
        });
        if written.is_err() {
            let (mut state, _) = self.state();
            records.append(&mut state.unwritten);
            state.unwritten = records;
        }
        written
    }

    async fn write_records(self: &Arc<Self>) {
        if self.state().0.unwritten.is_empty() && !self.parts.store.has_unsaved() {
            return;
        }
        let keeper = self.clone();
        // What cannot be written stays, and is tried again on each tick and before each dial.
        let _ = spawn_blocking(move || keeper.write(|_, _, _| ())).await;
    }

    /// Look at everything once and start what is due. How long to sleep; `None` until woken.
    async fn turn(self: &Arc<Self>) -> Option<Duration> {
        self.write_records().await;
        let saved = self.parts.store.read();
        let (mut state, now) = self.state();
        if state.stopped {
            return None;
        }
        state.follow(&saved, now);
        for id in state.up_unwanted() {
            let dialler = self.parts.dialler.clone();
            tokio::spawn(async move { dialler.close(&id).await });
        }
        if state.look_at_addresses(&saved, &*self.parts.addresses, now) {
            tracing::info!("crew keeper: network changed");
        }
        if state.events_at.is_some_and(|at| at <= now) {
            state.events_at = None;
            for (by, about) in std::mem::take(&mut state.events) {
                state.wake(by, &about, now);
            }
        }
        state.leave_silent(now);
        for (id, number) in state.checks_to_start() {
            let keeper = self.clone();
            tokio::spawn(async move {
                let answered = keeper.parts.dialler.check(&id).await;
                keeper.checked(&id, number, answered);
            });
        }
        if let Some(id) = state.next_to_start(now) {
            state.last_start = Some(now);
            let generation = state.next_generation();
            let link = state.link(&id);
            link.generation = generation;
            let task = tokio::spawn(self.clone().attempt(id, generation));
            link.stage = Stage::Trying(Try {
                task: task.abort_handle(),
                since: now,
                mark: None,
                sign_in: SignIn::None,
                local: None,
            });
        }
        for (id, line) in state.tell(&saved, now) {
            tracing::info!("{line}");
            self.parts.dialler.shown(&id);
        }
        state.next_look(now, self.parts.store.has_unsaved())
    }

    /// Ask whatever is up whether it still answers, if this computer slept since the clock was
    /// looked at last, at `looked`. Between the two the keeper took a turn and then waited, for
    /// `wait` at most or without a timer. The time now, from which the next look counts: a sleep
    /// may fall in a turn too, which writes to the disk, so no moment is left out.
    fn look_for_a_sleep(&self, looked: Duration, wait: Option<Duration>) -> Duration {
        let (state, now) = self.state();
        let (since, wait) = match wait {
            Some(wait) => (looked, wait),
            // It may have waited for days. Nothing was up then, and what is up now woke it.
            None => (state.first_up_since().unwrap_or(now), Duration::ZERO),
        };
        drop(state);
        // Not measured with a monotonic clock: on Windows that one goes on during sleep.
        let gap = now.saturating_sub(since);
        if gap > wait + self.parts.pace.slept {
            tracing::info!("crew keeper: woke gap_s={}", gap.as_secs());
            self.event(By::Wake, About::Everything);
        }
        now
    }

    /// One try, from reading the route to its result.
    async fn attempt(self: Arc<Self>, id: String, generation: u64) {
        // The dialler bounds both parts itself; these only keep a broken one from holding a link.
        let slack = Duration::from_secs(5);
        let limit = self.parts.pace.dial_limit + slack;
        let route = tokio::time::timeout(limit, self.parts.dialler.route(&id)).await;
        let route = match route.unwrap_or(Err(Kind::Local)) {
            Ok(route) => route,
            Err(kind) => {
                self.settle(&id, generation, None, &Tried::failed(kind), By::Timer);
                return;
            }
        };
        let Some(by) = self.reserve(&id, generation, &route) else {
            return;
        };
        let claimed = {
            let (keeper, id, route) = (self.clone(), id.clone(), route.clone());
            spawn_blocking(move || keeper.claim(&id, generation, &route, by)).await
        };
        if !claimed.unwrap_or(false) {
            return;
        }
        let dial = self.parts.dialler.dial(&id, &route, generation, by.0);
        let tried = tokio::time::timeout(limit, dial).await;
        let tried = tried.unwrap_or_else(|_| Tried::failed(Kind::Silent));
        self.settle(&id, generation, Some(route), &tried, by.0);
        self.write_records().await;
    }

    /// Check a route just read against everything known here, and take its servers. What the
    /// dial is due to, and whether that was an event that beat a wait. `None` leaves the link
    /// waiting.
    fn reserve(&self, id: &str, generation: u64, route: &Route) -> Option<(By, bool)> {
        let local = self.local_address(&self.parts.store.read(), route);
        let (mut state, now) = self.state();
        let link = state.links.get_mut(id)?;
        if link.generation != generation {
            return None;
        }
        link.look_again = false;
        link.route = Some(route.clone());
        // Out of the way, so that it is judged like any other link that waits.
        let Stage::Trying(mut this) = std::mem::replace(&mut link.stage, Stage::Rest) else {
            return None;
        };
        self.wake.notify_one();
        if route.needs_sign_in && !route.is_over_sign_in() {
            if !state.ask_sign_in_again(id, route.sign_in, now) {
                state.hold(Scope::Link(id.into()), Kind::SignInNeeded, now);
            }
            return None;
        }
        let ready = |due: &(Duration, By, bool)| due.0 <= now;
        let Some((_, by, early)) = state.due(id, now).filter(ready) else {
            if state.due_over(id, now, true).is_some_and(|due| ready(&due)) {
                state.ask_sign_in_again(id, route.sign_in, now);
            }
            return None;
        };
        if !state.may_start(id, now) {
            return None;
        }
        this.since = now;
        this.mark = Some(now.as_secs());
        this.sign_in = route.sign_in;
        this.local = local;
        state.link(id).stage = Stage::Trying(this);
        Some((by, early))
    }

    /// Ask the file whether this dial may be made, and mark it there. False leaves the link
    /// waiting for what the file says.
    fn claim(&self, id: &str, generation: u64, route: &Route, (by, early): (By, bool)) -> bool {
        let pace = &self.parts.pace;
        let mut allowed = Err(Refusal::Unwanted);
        let written = self.write(|saved, state, now| {
            let mark = match state.links.get(id) {
                Some(Link {
                    generation: current,
                    stage: Stage::Trying(this),
                    ..
                }) if *current == generation => this.mark,
                _ => None,
            };
            saved.catch_up(now.as_secs());
            prune(saved, now.as_secs(), pace);
            allowed = allows(saved, id, route, now, pace);
            if let (Some(mark), Ok(())) = (mark, &allowed) {
                saved.mark(route.logins(), mark);
            }
        });
        let (mut state, now) = self.state();
        let Some(link) = state.links.get_mut(id) else {
            return false;
        };
        if link.generation != generation {
            return false;
        }
        match (written, allowed) {
            (Ok(()), Ok(())) => {
                link.last_dial = Some(now);
                link.sign_in_asks = 0;
                if early {
                    for server in route.servers() {
                        state
                            .event_dials
                            .entry(server.into())
                            .or_default()
                            .push(now);
                    }
                }
                return true;
            }
            // Without the mark a restart could forget this dial.
            (Err(_), _) => {
                link.stage = Stage::Rest;
                link.failures += 1;
                state.hold(Scope::Link(id.into()), Kind::Local, now);
            }
            (_, Err(refusal)) => {
                link.stage = Stage::Rest;
                match refusal {
                    Refusal::Unwanted => link.wanted = false,
                    Refusal::Busy(until) => link.not_before = until,
                    Refusal::Spent { kind, .. }
                        if kind != Kind::Silent
                            && state.ask_sign_in_again(id, route.sign_in, now) => {}
                    Refusal::Spent {
                        scope,
                        kind,
                        due,
                        event_from,
                    } => {
                        let event = Some(by).filter(|by| kind.woken_by(*by));
                        let hold = state.holds.entry(scope).or_insert(Hold::new(kind, now));
                        // What the server said is worth more than what the file remembers.
                        if hold.kind.refused() != kind.refused() {
                            *hold = Hold::new(kind, now);
                        }
                        hold.due = due;
                        hold.event_from = event_from;
                        hold.event = event.or(hold.event);
                    }
                }
            }
        }
        drop(state);
        self.wake.notify_one();
        false
    }
}

/// The keeper's task. It holds the keeper only while it works.
async fn run(keeper: Weak<Keeper>, wake: Arc<Notify>) {
    let Some(mut looked) = keeper.upgrade().map(|this| this.parts.clock.now()) else {
        return;
    };
    loop {
        let Some(this) = keeper.upgrade() else { return };
        let wait = this.turn().await;
        if this.state().0.stopped {
            return;
        }
        drop(this);
        match wait {
            Some(wait) => tokio::select! {
                () = wake.notified() => {}
                () = tokio::time::sleep(wait) => {}
            },
            None => wake.notified().await,
        }
        let Some(this) = keeper.upgrade() else { return };
        looked = this.look_for_a_sleep(looked, wait);
    }
}

impl Hold {
    fn new(kind: Kind, now: Duration) -> Self {
        Self {
            kind,
            failures: 0,
            first_at: now,
            last_at: now,
            due: None,
            event: None,
            event_from: Duration::ZERO,
        }
    }
}

impl Link {
    fn new() -> Self {
        Self {
            kept: false,
            wanted: false,
            ended: None,
            up_at: None,
            generation: 0,
            stage: Stage::Rest,
            route: None,
            look_again: false,
            sign_in_asks: 0,
            failures: 0,
            short_lives: 0,
            last_dial: None,
            not_before: Duration::ZERO,
            by: By::Start,
            missed: None,
            person_at: None,
            check: None,
            told: Reading {
                state: LinkState::Off,
                reason: None,
                since: Duration::ZERO,
                by: By::Start,
                tries: 0,
                took: None,
                down_at: None,
            },
        }
    }

    /// The next dial, and what the link reads as from now on, are due to `by`.
    fn due_to(&mut self, by: By) {
        self.by = by;
        self.told.by = by;
    }

    /// The servers a dial in progress has to itself, by the route as last read.
    fn taken(&self) -> impl Iterator<Item = &str> {
        let trying = matches!(self.stage, Stage::Trying(_));
        let route = self.route.iter().filter(move |_| trying);
        route.flat_map(Route::servers)
    }

    fn stops(&self) -> Vec<Stop> {
        let route = self.route.as_ref();
        route.map(|route| route.stops.clone()).unwrap_or_default()
    }
}

impl State {
    fn link(&mut self, id: &str) -> &mut Link {
        self.links.entry(id.into()).or_insert_with(Link::new)
    }

    fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// End the dial of `id`, if any, and let nothing it still brings back count.
    fn cancel(&mut self, id: &str) -> u64 {
        let generation = self.next_generation();
        let link = self.link(id);
        link.generation = generation;
        if let Stage::Trying(this) = &link.stage {
            this.task.abort();
            let record = this.mark.map(|at| Record {
                marks: link.logins(),
                at,
                fact: Fact::Nothing,
            });
            link.stage = Stage::Rest;
            self.unwritten.extend(record);
        }
        generation
    }

    /// [`Self::cancel`] where it is not the person who acts on `id`. A dial that may have asked
    /// them for something, on their phone for one, leaves its marks: they count as a silence
    /// once they are too old to be a running try's. Else each start of the service could ask
    /// once more, without end.
    fn cut(&mut self, id: &str, now: Duration) {
        let may_have_asked = self.may_have_asked(id, now);
        if let Stage::Trying(this) = &mut self.link(id).stage {
            this.mark = this.mark.filter(|_| !may_have_asked);
        }
        self.cancel(id);
    }

    /// Whether the dial of `id` has run long enough to be waiting for the person's answer. Not
    /// one over a live sign-in, one that this computer slept through, or one to a server that
    /// could not be reached the last time.
    fn may_have_asked(&self, id: &str, now: Duration) -> bool {
        let Some(link) = self.links.get(id) else {
            return false;
        };
        let Stage::Trying(this) = &link.stage else {
            return false;
        };
        let pace = &self.pace;
        let ran = now.saturating_sub(this.since);
        let unreachable = link.taken().any(|server| {
            let hold = self.holds.get(&Scope::Server(server.into()));
            hold.is_some_and(|hold| hold.kind == Kind::NoPath)
        });
        (pace.place_for..=pace.dial_limit + pace.slept).contains(&ran)
            && this.sign_in != SignIn::Live
            && !unreachable
    }

    /// Follow the person's choices, and notice a try that ended without a word.
    fn follow(&mut self, saved: &Saved, now: Duration) {
        // An end that could not be saved yet holds here all the same.
        let unsaved_ends: HashMap<String, Ended> = self
            .unwritten
            .iter()
            .filter_map(|record| match &record.fact {
                Fact::Ended(id, why) => Some((id.clone(), *why)),
                _ => None,
            })
            .collect();
        for (id, choice) in &saved.connections {
            let ended = choice.ended.or(unsaved_ends.get(id).copied());
            let wanted = choice.wanted && ended.is_none();
            if self.keeps == Keeps::All && wanted {
                self.link(id).kept = true;
            }
            let Some(link) = self.links.get_mut(id) else {
                continue;
            };
            link.up_at = choice.up_at;
            link.ended = ended;
            if link.wanted && !choice.wanted {
                link.told.by = By::Person;
            }
            // Another process may keep it, and here only its settings were changed.
            link.wanted = wanted && link.kept;
        }
        let ids: Vec<String> = self.links.keys().cloned().collect();
        for id in ids {
            if !saved.connections.contains_key(&id) {
                self.link(&id).wanted = false;
            }
            let link = self.link(&id);
            if !link.wanted {
                // Its own waits go with it; what a server said about a login does not.
                link.failures = 0;
                link.short_lives = 0;
                link.sign_in_asks = 0;
                if matches!(link.stage, Stage::Trying(_)) {
                    self.cancel(&id);
                }
                self.holds.remove(&Scope::Link(id));
                continue;
            }
            match &link.stage {
                Stage::Person { until, up } if *until <= now => {
                    link.stage = up.map_or(Stage::Rest, Stage::Up);
                }
                Stage::Trying(this) if this.task.is_finished() => {
                    let tried = Tried::failed(Kind::Local);
                    self.settle(&id, None, &tried, By::Timer, now, None, saved);
                }
                _ => {}
            }
        }
        self.signing_in.retain(|_, sign_in| sign_in.until > now);
        let window = self.pace.event_window;
        for dials in self.event_dials.values_mut() {
            dials.retain(|at| *at + window > now);
        }
    }

    /// Since when a link that the person wants has been up, for the first of them.
    fn first_up_since(&self) -> Option<Duration> {
        let wanted = self.links.values().filter(|link| link.wanted);
        wanted
            .filter_map(|link| match link.stage {
                Stage::Up(since) => Some(since),
                _ => None,
            })
            .min()
    }

    /// The links that are up although nobody is known to want them.
    fn up_unwanted(&self) -> Vec<String> {
        self.links
            .iter()
            .filter(|(_, link)| !link.wanted && matches!(link.stage, Stage::Up(_)))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Notice a network change by the address this computer would use for each first server.
    /// Whether there was one.
    fn look_at_addresses(
        &mut self,
        saved: &Saved,
        addresses: &dyn Addresses,
        now: Duration,
    ) -> bool {
        let mut changed = false;
        let firsts: HashSet<&String> = self
            .links
            .values()
            .filter(|link| link.wanted)
            .filter_map(|link| Some(&link.route.as_ref()?.stops.first()?.server))
            .collect();
        let mut local = HashMap::new();
        for first in firsts {
            let known = saved.servers.get(first).and_then(|server| server.address);
            local.insert((first.clone(), known), addresses.local_for(known));
        }
        for (way, address) in &local {
            // No address is no network: worth nothing until there is one again.
            if address.is_some() && self.local.get(way).is_some_and(|last| last != address) {
                let (server, _) = way;
                self.events
                    .push((By::Network, About::Server(server.clone())));
                self.events_at.get_or_insert(now + self.pace.join_events);
                changed = true;
            }
        }
        self.local = local;
        changed
    }

    /// Everything that can hold `id`, with its route as last read.
    fn scopes(&self, id: &str) -> Vec<Scope> {
        let mut scopes = vec![Scope::Link(id.into())];
        if let Some(route) = self.links.get(id).and_then(|link| link.route.as_ref()) {
            for stop in &route.stops {
                scopes.push(Scope::Server(stop.server.clone()));
                scopes.push(Scope::Login(stop.login.clone()));
            }
        }
        scopes
    }

    fn holds_of(&self, id: &str) -> impl Iterator<Item = &Hold> {
        self.scopes(id)
            .into_iter()
            .filter_map(|scope| self.holds.get(&scope))
    }

    /// `stops` are known to be fine: let go of their holds, so that whatever waited for them is
    /// dialled now, and so is a link that waited for a sign-in to one of them.
    fn release(&mut self, stops: &[Stop], by: By) {
        let mut freed = HashSet::new();
        for stop in stops {
            for (key, scope) in [
                (&stop.server, Scope::Server(stop.server.clone())),
                (&stop.login, Scope::Login(stop.login.clone())),
            ] {
                if self.holds.remove(&scope).is_some() {
                    freed.insert(key);
                }
            }
        }
        for (id, link) in &mut self.links {
            let Some(route) = &link.route else { continue };
            let shares = |stop: &Stop| stops.iter().any(|known| known.login == stop.login);
            let own = Scope::Link(id.clone());
            let waited_for_sign_in = route.stops.iter().any(shares)
                && self.holds.get(&own).is_some_and(|hold| hold.kind.refused());
            if waited_for_sign_in {
                self.holds.remove(&own);
            }
            let waited = |stop: &Stop| freed.contains(&stop.server) || freed.contains(&stop.login);
            if waited_for_sign_in || route.stops.iter().any(waited) {
                link.due_to(by);
            }
        }
    }

    /// An event reached `about`: whatever holds it may be brought forward, and what is up may
    /// have to show that it still is.
    fn wake(&mut self, by: By, about: &About, now: Duration) {
        let ids: Vec<String> = self
            .links
            .iter()
            .filter(|(id, link)| {
                link.wanted
                    && match about {
                        About::Everything => true,
                        About::Link(about) => about == *id,
                        About::Server(server) => link
                            .route
                            .as_ref()
                            .and_then(|route| route.stops.first())
                            .is_some_and(|first| first.server == *server),
                    }
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let scopes = self.scopes(&id);
            let number = self.next_generation();
            let link = self.link(&id);
            match link.stage {
                Stage::Trying(_) => link.missed = Some(by),
                Stage::Rest => {
                    let mut waits_for_person = false;
                    for scope in &scopes {
                        let Some(hold) = self.holds.get_mut(scope) else {
                            continue;
                        };
                        if hold.kind.woken_by(by) {
                            hold.event = Some(by);
                            waits_for_person |= hold.due.is_none();
                        }
                    }
                    // The person may have changed the settings that failed.
                    self.link(&id).look_again |= waits_for_person;
                }
                Stage::Up(_) if matches!(by, By::Wake | By::Network) => {
                    link.check.get_or_insert(Check {
                        number,
                        started: false,
                        by,
                        since: now,
                        silent: None,
                    });
                }
                Stage::Person { .. } | Stage::Up(_) => {}
            }
        }
    }

    fn checks_to_start(&mut self) -> Vec<(String, u64)> {
        let mut start = Vec::new();
        for (id, link) in &mut self.links {
            if let Some(check) = link.check.as_mut().filter(|check| !check.started) {
                check.started = true;
                start.push((id.clone(), check.number));
            }
        }
        start
    }

    /// Dial beside every bridge that was asked too long ago. An event brought that about, so it
    /// is counted as one.
    fn leave_silent(&mut self, now: Duration) {
        let pace = self.pace;
        for link in self.links.values_mut() {
            let (Stage::Up(since), Some(check)) = (&link.stage, &mut link.check) else {
                continue;
            };
            if !link.wanted || check.silent.is_some() || check.since + pace.silent_for > now {
                continue;
            }
            check.silent = Some(*since);
            let by = check.by;
            link.due_to(by);
            let rested = link.last_dial.map(|at| at + pace.after_own_dial);
            link.not_before = rested.unwrap_or_default();
            link.is_down();
            link.stage = Stage::Rest;
        }
    }

    fn checked(&mut self, id: &str, number: u64, answered: bool, now: Duration) {
        let Some(link) = self.links.get_mut(id) else {
            return;
        };
        let Some(check) = link.check.take_if(|check| check.number == number) else {
            return;
        };
        if !answered {
            link.check = Some(check);
            self.dropped(id, now);
            return;
        }
        let Some(since) = check.silent else { return };
        link.sign_in_asks = 0;
        if let Stage::Person { up, .. } = &mut link.stage {
            *up = Some(since);
            return;
        }
        // It was only slow: the dial beside it ends, and nothing the server said counts.
        self.cut(id, now);
        self.link(id).stage = Stage::Up(since);
        self.holds.remove(&Scope::Link(id.into()));
    }

    /// When an event may bring a dial over `route` forward, by how many did lately.
    fn events_allow(&self, route: Option<&Route>) -> Duration {
        route
            .into_iter()
            .flat_map(Route::servers)
            .filter_map(|server| {
                let dials = self.event_dials.get(server)?;
                let oldest = dials.get(dials.len().checked_sub(self.pace.event_dials)?)?;
                Some(*oldest + self.pace.event_window)
            })
            .max()
            .unwrap_or_default()
    }

    /// A sign-in of `id` did not say in time whether it is there, and what is in the way does
    /// not matter to one that is. So look again soon. False when that is not so, or when it was
    /// asked often enough: one that never says is as good as gone.
    fn ask_sign_in_again(&mut self, id: &str, sign_in: SignIn, now: Duration) -> bool {
        let (soon, most) = (now + self.pace.tick, self.pace.sign_in_asks);
        let link = self.link(id);
        if !sign_in.may_be_there() || link.sign_in_asks >= most {
            link.sign_in_asks = 0;
            return false;
        }
        link.sign_in_asks += 1;
        link.look_again = true;
        link.not_before = soon;
        true
    }

    /// When `id` may be dialled, what that is due to, and whether an event beat a wait for it.
    /// `None` waits for an event or the person.
    fn due(&self, id: &str, now: Duration) -> Option<(Duration, By, bool)> {
        let route = self.links.get(id)?.route.as_ref();
        self.due_over(id, now, route.is_some_and(Route::is_over_sign_in))
    }

    /// [`Self::due`], with a live sign-in there or not.
    fn due_over(
        &self,
        id: &str,
        now: Duration,
        over_sign_in: bool,
    ) -> Option<(Duration, By, bool)> {
        let link = self.links.get(id)?;
        let route = link.route.as_ref();
        if route.is_some_and(|route| !route.verified) {
            // It may be the wrong address, and nobody would know.
            let until = link.person_at? + self.pace.unverified_for;
            if until <= now {
                return None;
            }
        }
        let silent = |check: &Check| check.silent.is_some() && check.by == link.by;
        let beside = link.check.as_ref().is_some_and(silent);
        let mut found = (link.not_before, link.by, beside);
        if beside {
            found.0 = found.0.max(self.events_allow(route));
        }
        for scope in self.scopes(id) {
            let Some(hold) = self.holds.get(&scope) else {
                continue;
            };
            // A live sign-in passes what a server refused, and a route read again may not go
            // that way at all.
            let passes = link.look_again || over_sign_in && hold.kind != Kind::Silent;
            if passes && !matches!(scope, Scope::Link(_)) {
                continue;
            }
            let event = hold.event.map(|by| {
                let at = (hold.last_at + hold.kind.event_rest(&self.pace))
                    .max(hold.event_from)
                    .max(self.events_allow(route));
                (at, by, true)
            });
            let timer = hold.due.map(|at| (at, By::Timer, false));
            let next = match (timer, event) {
                (Some(timer), Some(event)) if event.0 < timer.0 && now < timer.0 => event,
                (Some(timer), _) => timer,
                (None, event) => event?,
            };
            if next.0 >= found.0 || next.2 {
                found = (next.0.max(found.0), next.1, next.2 | found.2);
            }
        }
        Some(found)
    }

    /// Whether nothing else is in the way of a link that is due: a sign-in, another dial to one
    /// of its servers, or too many dials.
    fn may_start(&self, id: &str, now: Duration) -> bool {
        let pace = &self.pace;
        let tries = || {
            self.links.values().filter_map(|link| match &link.stage {
                Stage::Trying(this) => Some(this),
                _ => None,
            })
        };
        let young = tries().filter(|this| this.since + pace.place_for > now);
        if tries().count() >= pace.most_dials || young.count() >= pace.places {
            return false;
        }
        let Some(link) = self.links.get(id) else {
            return false;
        };
        let route = link.route.as_ref();
        let signing_in = self.signing_in.iter().any(|(other, sign_in)| {
            let is_signed_in_to = |login| sign_in.logins.iter().any(|l| l == login);
            other == id || route.is_some_and(|route| route.logins().any(is_signed_in_to))
        });
        let taken = self
            .links
            .values()
            .flat_map(Link::taken)
            .any(|server| route.is_some_and(|route| route.servers().any(|s| s == server)));
        !signing_in && !taken
    }

    /// When the next try may begin.
    fn next_start(&self) -> Option<Duration> {
        Some(self.last_start? + self.pace.dials_apart)
    }

    /// The link to dial now: of those that are due and free to go, the one that was up last.
    fn next_to_start(&self, now: Duration) -> Option<String> {
        if self.next_start().is_some_and(|at| at > now) {
            return None;
        }
        self.links
            .iter()
            .filter(|(id, link)| {
                link.wanted
                    && matches!(link.stage, Stage::Rest)
                    && self.due(id, now).is_some_and(|(at, ..)| at <= now)
                    && self.may_start(id, now)
            })
            .max_by_key(|(id, link)| (link.up_at, Reverse(*id)))
            .map(|(id, _)| id.clone())
    }

    /// How long until something is due; `None` while nothing is wanted, up or still to be saved.
    /// What is due and cannot go yet waits for another dial to end, which wakes the keeper.
    fn next_look(&self, now: Duration, unsaved: bool) -> Option<Duration> {
        let tick = now + self.pace.tick;
        let wanted = || self.links.iter().filter(|(_, link)| link.wanted);
        let mut times: Vec<Duration> = wanted()
            .filter_map(|(id, link)| match &link.stage {
                Stage::Trying(this) => Some(this.since + self.pace.place_for),
                Stage::Rest => self.due(id, now).map(|(at, ..)| at),
                Stage::Person { until, .. } => Some(*until),
                Stage::Up(_) => link
                    .check
                    .as_ref()
                    .map(|check| check.since + self.pace.silent_for),
            })
            .chain(self.signing_in.values().map(|sign_in| sign_in.until))
            .chain(self.events_at)
            .chain(self.next_start())
            .collect();
        let is_up = |link: &Link| matches!(link.stage, Stage::Up(_));
        if self.links.values().any(|link| link.wanted || is_up(link))
            || !self.unwritten.is_empty()
            || unsaved
        {
            times.push(tick);
        }
        times
            .into_iter()
            .filter(|at| *at > now)
            .min()
            .map(|at| at - now)
    }

    /// Put `kind` on `scope` as one more failure now.
    fn hold(&mut self, scope: Scope, kind: Kind, now: Duration) -> &mut Hold {
        let pace = self.pace;
        let (least, most) = pace.jitter;
        let jitter = self.rng.gen_range(least..=most);
        let hold = self.holds.entry(scope).or_insert(Hold::new(kind, now));
        if hold.kind != kind {
            *hold = Hold::new(kind, now);
        }
        hold.last_at = now;
        hold.event = None;
        hold.event_from = Duration::ZERO;
        // A try that came before its time is one more, and not the next step: the Crew page asks
        // again and again, and would use up the short gaps in the first moments of an outage.
        if kind.is_harmless() && hold.due.is_some_and(|due| due > now) {
            return hold;
        }
        hold.failures = hold.failures.saturating_add(1);
        hold.due = kind
            .gap(hold.failures, now.saturating_sub(hold.first_at), &pace)
            .map(|gap| now + gap.mul_f64(jitter));
        hold
    }

    /// Hold `scopes` for `kind`. `missed` came while the dial that ran into it was out.
    fn hold_all(
        &mut self,
        scopes: Vec<Scope>,
        kind: Kind,
        missed: Option<By>,
        now: Duration,
        saved: &Saved,
    ) {
        let pace = self.pace;
        for scope in scopes {
            let before = match &scope {
                Scope::Login(login) => saved.logins.get(login).map_or(0, |l| l.silent),
                _ => 0,
            };
            let hold = self.hold(scope, kind, now);
            if kind.refused() {
                hold.event_from = now + pace.refused_apart;
            }
            if kind == Kind::Silent && before == 0 {
                hold.due = Some(now + pace.silent_rest);
            }
            hold.event = missed.filter(|by| kind.woken_by(*by));
        }
    }

    /// Take in how a dial of `id` ended.
    #[allow(clippy::too_many_arguments)]
    fn settle(
        &mut self,
        id: &str,
        route: Option<Route>,
        tried: &Tried,
        by: By,
        now: Duration,
        local: Option<IpAddr>,
        saved: &Saved,
    ) {
        let pace = self.pace;
        let link = self.link(id);
        if route.is_some() {
            link.route = route;
        }
        let stops = link.stops();
        let missed = link.missed.take();
        let ended = std::mem::replace(&mut link.stage, Stage::Rest);
        let began = match &ended {
            Stage::Trying(this) => Some(this.since),
            Stage::Person { until, .. } => Some(until.saturating_sub(pace.person_for)),
            Stage::Rest | Stage::Up(_) => None,
        };
        if let Some(began) = began {
            link.told.tries = link.told.tries.saturating_add(1);
            link.told.took = Some(now.saturating_sub(began));
        }
        let by_person = by == By::Person;
        if by_person {
            link.person_at = Some(now);
            link.sign_in_asks = 0;
            // The choice they just made, which no turn has followed yet.
            link.kept = true;
            link.wanted = saved.wants(id);
            link.ended = saved.connections.get(id).and_then(|choice| choice.ended);
        }
        let mut record = Record {
            marks: Vec::new(),
            at: 0,
            fact: Fact::Nothing,
        };
        let mut disturbed = false;
        let mut sign_in = link
            .route
            .as_ref()
            .map_or(SignIn::None, |route| route.sign_in);
        if let Stage::Trying(this) = &ended {
            sign_in = this.sign_in;
            if let Some(mark) = this.mark {
                record.marks = link.logins();
                record.at = mark;
                // The computer slept, or went to another network, in the middle of it.
                disturbed = now.saturating_sub(this.since) > pace.dial_limit + pace.slept
                    || local != this.local;
            }
        }
        let at = now.as_secs();
        match tried.result {
            Ok(()) => {
                link.stage = Stage::Up(now);
                link.check = None;
                link.not_before = Duration::ZERO;
                if by_person {
                    link.short_lives = 0;
                }
                link.failures = link.short_lives;
                record.fact = Fact::Worked {
                    id: id.into(),
                    stops: stops.clone(),
                    by_person,
                    afresh: sign_in.was_afresh(),
                    address: stops
                        .first()
                        .and_then(|first| Some((first.server.clone(), tried.address?))),
                    at,
                };
                self.holds.remove(&Scope::Link(id.into()));
                self.release(&stops, By::Sibling);
            }
            Err(Kind::Ended(why)) => {
                link.check = None;
                link.wanted = false;
                link.ended = Some(why);
                record.fact = Fact::Ended(id.into(), why);
            }
            Err(kind) => {
                let lost = tried.lost_its_sign_in();
                let kind = if lost || kind == Kind::Silent && disturbed {
                    Kind::BridgeEnded
                } else {
                    kind
                };
                link.failures = link.failures.saturating_add(1);
                // A host that took the sign-in is fine, whatever comes after it. One whose
                // sign-in is gone was not asked.
                let passed = if lost { 0 } else { tried.passed };
                let passed = passed.min(stops.len());
                self.release(&stops[..passed], By::Sibling);
                let link = self.link(id);
                link.by = By::Timer;
                link.is_down();
                let (scopes, fact) = stopped(id, kind, &stops, passed, tried.named.as_deref(), at);
                if !by_person {
                    record.fact = fact;
                }
                self.hold_all(scopes, kind, missed, now, saved);
            }
        }
        // Letting go of the holds it shares with others counted it as one of them.
        self.link(id).told.by = by;
        if !record.marks.is_empty() || !matches!(record.fact, Fact::Nothing) {
            self.unwritten.push(record);
        }
    }

    fn dropped(&mut self, id: &str, now: Duration) {
        let pace = self.pace;
        let Some(link) = self.links.get_mut(id) else {
            return;
        };
        let check = link.check.take();
        let by = check.as_ref().map_or(By::Timer, |check| check.by);
        let silent = check.and_then(|check| check.silent);
        let held = self.holds.contains_key(&Scope::Link(id.into()));
        let since = match (&mut link.stage, silent) {
            (Stage::Up(since), _) => *since,
            (Stage::Person { up, .. }, _) => {
                *up = None;
                link.is_down();
                return;
            }
            // It had only been silent, and nothing was dialled beside it yet.
            (Stage::Rest, Some(since)) if !held => since,
            (Stage::Rest | Stage::Trying(_), _) => return,
        };
        link.is_down();
        link.stage = Stage::Rest;
        link.by = By::Timer;
        link.told.by = by;
        link.not_before = Duration::ZERO;
        let rested = link.last_dial.map_or(now, |at| at + pace.after_own_dial);
        let short = now.saturating_sub(since) < pace.steady_after;
        let before = if short { link.short_lives } else { 0 };
        link.short_lives = before + u32::from(short);
        link.failures = link.short_lives;
        if before == 0 && rested <= now {
            return;
        }
        let scope = Scope::Link(id.into());
        let mut hold = Hold::new(Kind::BridgeEnded, now);
        // The first short life was dialled again at once, so the gaps begin at the second.
        hold.failures = before.saturating_sub(1);
        self.holds.insert(scope.clone(), hold);
        let hold = self.hold(scope, Kind::BridgeEnded, now);
        // Whatever asks for it: a bridge that breaks under each request would be dialled as
        // fast as they come.
        hold.event_from = rested;
        hold.due = if before == 0 {
            Some(rested)
        } else {
            hold.due.max(Some(rested))
        };
    }

    fn view(&self, saved: &Saved, id: &str, now: Duration) -> LinkView {
        let (state, reason, next_try) = self.reads_as(saved, id, now);
        let since = match self.links.get(id) {
            // It changed just now, and nobody was told yet.
            Some(link) if link.told.state != state => now,
            Some(link) => link.told.since.max(self.began),
            None => self.began,
        };
        LinkView {
            state,
            reason,
            since,
            next_try,
        }
    }

    fn reads_as(
        &self,
        saved: &Saved,
        id: &str,
        now: Duration,
    ) -> (LinkState, Option<LinkReason>, Option<Duration>) {
        let link = self.links.get(id);
        if let Some(why) = link.and_then(|link| link.ended) {
            return (LinkState::Ended, Some(Kind::Ended(why).into()), None);
        }
        let up =
            |link: &Link| matches!(link.stage, Stage::Up(_) | Stage::Person { up: Some(_), .. });
        if link.is_some_and(up) {
            return (LinkState::Connected, None, None);
        }
        let soon = self.keeps == Keeps::AllSoon && saved.wants(id);
        let Some(link) = link.filter(|link| link.wanted) else {
            if soon {
                return (LinkState::Reconnecting, None, None);
            }
            let (state, reason) = at_rest(saved, id);
            return (state, reason, None);
        };
        // What waits for the person says more than what will be tried again anyway, and what the
        // server said more than a limit that was reached.
        let worst = self.holds_of(id).max_by_key(|hold| {
            let said = hold.kind != Kind::RefusedEarlier;
            (hold.due.is_none(), said, hold.last_at)
        });
        let silent = |check: &Check| check.silent.is_some();
        let reason = match worst {
            Some(hold) => Some(hold.kind.into()),
            None if link.check.as_ref().is_some_and(silent) => Some(LinkReason::Stalled),
            // Nothing holds it any more, and it is still down for the same reason.
            None => match link.told.state {
                LinkState::Connected => Some(LinkReason::BridgeEnded),
                LinkState::Reconnecting | LinkState::Retrying => link.told.reason,
                LinkState::NeedsYou | LinkState::Off | LinkState::Ended => None,
            },
        };
        let failures = self
            .holds_of(id)
            .map(|hold| hold.failures)
            .fold(link.failures, u32::max);
        let next = self.due(id, now).map(|(at, ..)| at);
        let waits = next.is_none() || worst.is_some_and(|hold| hold.due.is_none());
        let next = next.filter(|_| matches!(link.stage, Stage::Rest));
        let state = match (waits, failures) {
            (true, _) => LinkState::NeedsYou,
            (_, 0..=2) => LinkState::Reconnecting,
            _ => LinkState::Retrying,
        };
        (state, reason, next)
    }

    /// The links that read differently than they were last said to, each with its line for the
    /// log. A try that changes nothing adds none; the next line counts it.
    fn tell(&mut self, saved: &Saved, now: Duration) -> Vec<(String, String)> {
        let mut changed = Vec::new();
        let ids: Vec<String> = self.links.keys().cloned().collect();
        for id in ids {
            let view = self.view(saved, &id, now);
            let last = &mut self.link(&id).told;
            let same_reason = last.reason == view.reason || view.state == LinkState::Off;
            if last.state == view.state && same_reason {
                continue;
            }
            let up = view.state == LinkState::Connected;
            let told = Told {
                id: &id,
                from: last.state,
                to: view.state,
                reason: if up { last.reason } else { view.reason },
                by: last.by,
                tries: last.tries,
                took: last.took,
                down: last.down_at.filter(|_| up).map(|at| now.saturating_sub(at)),
            };
            let line = told.to_string();
            if up {
                (last.tries, last.took, last.down_at) = (0, None, None);
            } else if last.state == LinkState::Connected {
                last.down_at = Some(now);
            }
            last.state = view.state;
            last.reason = view.reason;
            last.since = view.since;
            changed.push((id, line));
        }
        changed
    }

    /// The clock was set back by `step`: so is every time kept here, or each wait would last
    /// until the clock is there again.
    fn set_back(&mut self, step: Duration) {
        let back = |time: &mut Duration| *time = time.saturating_sub(step);
        for link in self.links.values_mut() {
            back(&mut link.not_before);
            link.last_dial.iter_mut().for_each(back);
            link.person_at.iter_mut().for_each(back);
            back(&mut link.told.since);
            link.told.down_at.iter_mut().for_each(back);
            if let Some(check) = &mut link.check {
                back(&mut check.since);
                check.silent.iter_mut().for_each(back);
            }
            match &mut link.stage {
                Stage::Rest => {}
                Stage::Person { until, up } => {
                    back(until);
                    up.iter_mut().for_each(back);
                }
                Stage::Trying(this) => back(&mut this.since),
                Stage::Up(since) => back(since),
            }
        }
        for hold in self.holds.values_mut() {
            back(&mut hold.first_at);
            back(&mut hold.last_at);
            back(&mut hold.event_from);
            hold.due.iter_mut().for_each(back);
        }
        back(&mut self.began);
        self.event_dials.values_mut().flatten().for_each(back);
        let sign_ins = self.signing_in.values_mut();
        sign_ins.for_each(|sign_in| back(&mut sign_in.until));
        self.events_at.iter_mut().for_each(back);
        self.last_start.iter_mut().for_each(back);
    }
}

impl Link {
    /// It is not up. A sign-in that did not say in time when its route was read may be there, so
    /// it is looked at again before a hold counts that would not matter to one.
    fn is_down(&mut self) {
        let may_be_there = |route: &Route| route.sign_in.may_be_there();
        self.look_again |= self.route.as_ref().is_some_and(may_be_there);
    }

    fn logins(&self) -> Vec<String> {
        self.route
            .iter()
            .flat_map(Route::logins)
            .map(str::to_owned)
            .collect()
    }
}

/// What holds the next dial of `id`, which got past `passed` of `stops` and then ran into
/// `kind`, and what to write down about it. `named` is the host that `ssh` named, if it did.
fn stopped(
    id: &str,
    kind: Kind,
    stops: &[Stop],
    passed: usize,
    named: Option<&str>,
    at: u64,
) -> (Vec<Scope>, Fact) {
    let mut rest = stops.iter().skip(passed);
    let next = rest.clone().next();
    let named = named
        .map(bare_host)
        .and_then(|name| rest.find(|stop| stop.host.eq_ignore_ascii_case(name)));
    if matches!(kind, Kind::SignInNeeded | Kind::KeyRefused) {
        // With no name and every host passed, any of them may have refused.
        let refused: Vec<&Stop> = match named.or(next) {
            Some(stop) => vec![stop],
            None => stops.iter().collect(),
        };
        let whom = refused
            .iter()
            .map(|stop| (stop.login.clone(), stop.server.clone()));
        let logins = refused.iter().map(|stop| Scope::Login(stop.login.clone()));
        return (logins.collect(), Fact::Refused(whom.collect(), at));
    }
    match (kind.holds(), named.or(next).or(stops.last())) {
        (Holds::Server, Some(stop)) => {
            let fact = if kind == Kind::ClosedEarly {
                Fact::Closed(stop.server.clone(), at)
            } else {
                Fact::Nothing
            };
            (vec![Scope::Server(stop.server.clone())], fact)
        }
        (Holds::Login, Some(stop)) => (
            vec![Scope::Login(stop.login.clone())],
            Fact::Silent(stop.login.clone(), at),
        ),
        _ => (vec![Scope::Link(id.into())], Fact::Nothing),
    }
}

/// The name in `ssh`'s `[name]:port`.
fn bare_host(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .map_or(host, |(name, _)| name)
}

#[cfg(test)]
#[path = "keeper_tests.rs"]
mod tests;
