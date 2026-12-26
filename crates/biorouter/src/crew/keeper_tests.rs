//! The keeper with a made-up network and a clock that tests move. Tokio's paused time jumps from
//! one timer to the next, so a week of tries takes milliseconds, and the wall clock follows it
//! unless a test sets it.

use super::*;
use crate::crew::stay_connected::{Change, Choice};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use tokio::time::Instant;

const SECOND: Duration = Duration::from_secs(1);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

struct FakeClock {
    began: Instant,
    /// How far the wall clock was set, in milliseconds, and the forward steps alone.
    set: AtomicI64,
    skipped: AtomicI64,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            began: Instant::now(),
            set: AtomicI64::new(0),
            skipped: AtomicI64::new(0),
        }
    }
    fn step(&self, by_ms: i64) {
        self.set.fetch_add(by_ms, Ordering::SeqCst);
        self.skipped.fetch_add(by_ms.max(0), Ordering::SeqCst);
    }
    /// Time that passed for a server: a step back takes none away, and a step forward is what a
    /// sleep looks like.
    fn passed(&self) -> Duration {
        self.began.elapsed() + Duration::from_millis(self.skipped.load(Ordering::SeqCst) as u64)
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        let real = Duration::from_secs(1_766_400_000) + self.began.elapsed();
        Duration::from_millis((real.as_millis() as i64 + self.set.load(Ordering::SeqCst)) as u64)
    }
}

/// The choice file without a disk.
#[derive(Default)]
struct Memory {
    saved: Mutex<Saved>,
    broken: AtomicBool,
}

impl Store for Memory {
    fn read(&self) -> Arc<Saved> {
        Arc::new(self.saved.lock().unwrap().clone())
    }
    fn change(&self, edit: &mut dyn FnMut(&mut Saved)) -> Result<()> {
        let mut saved = self.saved.lock().unwrap();
        let mut next = saved.clone();
        edit(&mut next);
        anyhow::ensure!(!self.broken.load(Ordering::SeqCst), "the disk is full");
        *saved = next;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Works,
    Dead,
    Closes,
    Refuses,
    Silent,
    NoBroker,
    Says(Kind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    Running,
    Cancelled,
    /// Cut when the service ended, and counted as a silence.
    Crashed,
    Got(Result<(), Kind>),
}

#[derive(Clone, Debug)]
struct Dialled {
    id: String,
    by: By,
    /// `user@host` for each host on the route.
    route: Vec<String>,
    began: Duration,
    ended: Duration,
    ending: Ending,
    /// The host that ended it.
    at: String,
    wanted: bool,
    /// Which run of the service made it.
    service: u32,
    /// The clock or the network changed meanwhile.
    disturbed: bool,
}

/// Every server there is, and every dial that reached one.
struct World {
    clock: Arc<FakeClock>,
    store: Arc<dyn Store>,
    routes: Mutex<BTreeMap<String, Vec<String>>>,
    hosts: Mutex<HashMap<String, Host>>,
    dials: Mutex<Vec<Dialled>>,
    service: Mutex<u32>,
    /// Which network this computer is on, and the ones it reaches a single host over.
    local: Mutex<u8>,
    ways: Mutex<HashMap<String, u8>>,
    /// Bridges that were asked whether they still answer.
    checks: Mutex<Vec<String>>,
    /// Links that were said to read differently.
    shown: Mutex<Vec<String>>,
    verified: AtomicBool,
    /// What a look at the sign-ins finds, and whether nobody is dialled without one.
    sign_in: Mutex<SignIn>,
    looks: AtomicUsize,
    needs_sign_in: AtomicBool,
    sign_in_ended: AtomicBool,
}

fn host_of(login: &str) -> &str {
    login.rsplit_once('@').map_or(login, |(_, host)| host)
}

/// Notes how a dial ended also when its future is dropped.
struct Noted<'a>(&'a World, usize, u64);

impl Drop for Noted<'_> {
    fn drop(&mut self) {
        let dial = &mut self.0.dials.lock().unwrap()[self.1];
        dial.ended = self.0.clock.passed();
        dial.disturbed = self.2 != self.0.surroundings();
        if dial.ending == Ending::Running {
            dial.ending = Ending::Cancelled;
        }
    }
}

impl World {
    /// Changes with each clock step and each network.
    fn surroundings(&self) -> u64 {
        self.clock.set.load(Ordering::SeqCst) as u64 ^ u64::from(*self.local.lock().unwrap()) << 56
    }
    fn set(&self, host: &str, does: Host) {
        self.hosts.lock().unwrap().insert(host.into(), does);
    }
    fn does(&self, login: &str) -> Host {
        let hosts = self.hosts.lock().unwrap();
        hosts.get(host_of(login)).copied().unwrap_or(Host::Works)
    }
    /// The address of `host`: its place among those that were ever set.
    fn address_of(&self, host: &str) -> Option<IpAddr> {
        let hosts = self.hosts.lock().unwrap();
        let mut names: Vec<&String> = hosts.keys().collect();
        names.sort();
        let at = names.iter().position(|name| *name == host)?;
        Some(IpAddr::from([198, 51, 100, at as u8]))
    }
    fn dials(&self) -> Vec<Dialled> {
        self.dials.lock().unwrap().clone()
    }
    fn count(&self) -> usize {
        self.dials.lock().unwrap().len()
    }
    async fn until(&self, done: impl Fn(&[Dialled]) -> bool) {
        let until = Instant::now() + DAY;
        while !done(&self.dials()) {
            assert!(Instant::now() < until, "it never happened");
            tokio::time::sleep(SECOND).await;
        }
    }
    /// Wait until the next dial has ended.
    async fn next_failure(&self) {
        let before = self.count();
        let ended = |dial: &Dialled| dial.ending != Ending::Running;
        self.until(|dials| dials.get(before).is_some_and(ended))
            .await;
    }
}

fn stops(route: &[impl AsRef<str>]) -> Vec<Stop> {
    let stop = |login: &str| Stop {
        host: host_of(login).into(),
        server: host_of(login).into(),
        login: login.into(),
    };
    route.iter().map(|login| stop(login.as_ref())).collect()
}

#[async_trait]
impl Dialler for World {
    async fn route(&self, id: &str) -> Result<Route, Kind> {
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.looks.fetch_add(1, Ordering::SeqCst);
        let route = self.routes.lock().unwrap()[id].clone();
        Ok(Route {
            stops: stops(&route),
            needs_sign_in: self.needs_sign_in.load(Ordering::SeqCst),
            sign_in: *self.sign_in.lock().unwrap(),
            verified: self.verified.load(Ordering::SeqCst),
        })
    }

    async fn dial(&self, id: &str, route: &Route, _: u64, by: By) -> Tried {
        let logins: Vec<String> = route.logins().map(str::to_owned).collect();
        let now = self.clock.passed();
        let at = {
            let mut dials = self.dials.lock().unwrap();
            dials.push(Dialled {
                id: id.into(),
                by,
                route: logins.clone(),
                began: now,
                ended: Duration::MAX,
                ending: Ending::Running,
                at: String::new(),
                wanted: self.store.read().wants(id),
                service: *self.service.lock().unwrap(),
                disturbed: false,
            });
            dials.len() - 1
        };
        let _noted = Noted(self, at, self.surroundings());
        let mut tried = Tried::worked();
        tried.address = self.address_of(host_of(&logins[0]));
        tried.sign_in_ended = self.sign_in_ended.load(Ordering::SeqCst);
        for login in &logins {
            let (takes, result) = match self.does(login) {
                Host::Works => (300, Ok(())),
                Host::Dead => (30_000, Err(Kind::NoPath)),
                Host::Closes => (200, Err(Kind::ClosedEarly)),
                Host::Refuses => (500, Err(Kind::KeyRefused)),
                Host::Silent => (45_000, Err(Kind::Silent)),
                Host::NoBroker => (500, Err(Kind::BrokerDown)),
                Host::Says(kind) => (500, Err(kind)),
            };
            self.dials.lock().unwrap()[at].at = login.clone();
            tokio::time::sleep(Duration::from_millis(takes)).await;
            tried.result = result;
            if result.is_err() {
                break;
            }
            tried.passed += 1;
        }
        self.dials.lock().unwrap()[at].ending = Ending::Got(tried.result);
        tried
    }

    /// What a server says to new sign-ins changes nothing for a bridge that is there. A silent
    /// one is slow to answer it, and a dead one never does.
    async fn check(&self, id: &str) -> bool {
        self.checks.lock().unwrap().push(id.into());
        let route = self.routes.lock().unwrap()[id].clone();
        let does: Vec<Host> = route.iter().map(|login| self.does(login)).collect();
        let (takes, answers) = if does.contains(&Host::Dead) {
            (45_000, false)
        } else if does.contains(&Host::Silent) {
            (12_000, true)
        } else {
            (100, true)
        };
        tokio::time::sleep(Duration::from_millis(takes)).await;
        answers
    }

    fn shown(&self, id: &str) {
        self.shown.lock().unwrap().push(id.into());
    }
}

impl Addresses for World {
    fn local_for(&self, server: Option<IpAddr>) -> Option<IpAddr> {
        let ways = self.ways.lock().unwrap();
        let way = ways
            .iter()
            .find(|(host, _)| server.is_some() && self.address_of(host) == server);
        let network = way.map_or(*self.local.lock().unwrap(), |(_, way)| *way);
        Some(IpAddr::from([192, 0, 2, network]))
    }
}

/// One computer: its choice file, its clock, and the Biorouter service running now.
struct Bench {
    clock: Arc<FakeClock>,
    store: Arc<dyn Store>,
    world: Arc<World>,
    keeper: Arc<Keeper>,
    seed: u64,
}

impl Bench {
    /// Workspaces the person wants, each with the logins of its route. The first was up last.
    fn new(workspaces: &[(&str, &[&str])]) -> Self {
        let memory = Memory::default();
        for (at, (id, _)) in workspaces.iter().enumerate() {
            let choice = Choice {
                wanted: true,
                up_at: Some(1_000 - at as u64),
                ..Choice::default()
            };
            let mut saved = memory.saved.lock().unwrap();
            saved.connections.insert((*id).into(), choice);
        }
        Self::on(Arc::new(memory), workspaces, 1)
    }

    fn on(store: Arc<dyn Store>, workspaces: &[(&str, &[&str])], seed: u64) -> Self {
        let clock = Arc::new(FakeClock::new());
        let routes = workspaces.iter().map(|(id, route)| {
            let route = route.iter().map(|login| (*login).to_owned()).collect();
            ((*id).to_owned(), route)
        });
        let world = Arc::new(World {
            clock: clock.clone(),
            store: store.clone(),
            routes: Mutex::new(routes.collect()),
            hosts: Mutex::default(),
            dials: Mutex::default(),
            service: Mutex::new(0),
            local: Mutex::new(1),
            ways: Mutex::default(),
            checks: Mutex::default(),
            shown: Mutex::default(),
            verified: AtomicBool::new(true),
            sign_in: Mutex::default(),
            looks: AtomicUsize::new(0),
            needs_sign_in: AtomicBool::new(false),
            sign_in_ended: AtomicBool::new(false),
        });
        let keeper = service(&store, &world, seed);
        Self {
            clock,
            store,
            world,
            keeper,
            seed,
        }
    }

    /// The service is started again, after it was stopped in the usual way or not.
    async fn restart(&mut self, crash: bool) {
        if crash {
            let (mut state, _) = self.keeper.state();
            state.stopped = true;
            for link in state.links.values() {
                if let Stage::Trying(this) = &link.stage {
                    this.task.abort();
                }
            }
        } else {
            self.keeper.stop().await;
        }
        // The dials end with it.
        tokio::time::sleep(Duration::from_millis(1)).await;
        let run = *self.world.service.lock().unwrap();
        let mut dials = self.world.dials.lock().unwrap();
        let unreached: HashSet<String> = dials
            .iter()
            .filter(|dial| dial.service == run && dial.ending == Ending::Got(Err(Kind::NoPath)))
            .map(|dial| host_of(&dial.at).to_owned())
            .collect();
        for dial in dials.iter_mut() {
            let just_now = dial.ended.saturating_add(Duration::from_millis(2));
            let cut = dial.ending == Ending::Cancelled && just_now > self.clock.passed();
            let mut hosts = dial.route.iter().map(|login| host_of(login));
            // It may have asked the person, on a way that was not known to be cut.
            let asked = dial.ended - dial.began > 11 * SECOND
                && !hosts.any(|host| unreached.contains(host));
            if (crash || asked) && dial.service == run && cut {
                dial.ending = Ending::Crashed;
            }
        }
        drop(dials);
        *self.world.service.lock().unwrap() += 1;
        self.seed += 1;
        self.keeper = service(&self.store, &self.world, self.seed);
    }

    /// The person presses Connect, and it ends like this. It meets the sign-in that is there.
    fn person_connects(&self, id: &str, tried: &Tried) {
        let route = self.world.routes.lock().unwrap()[id].clone();
        let route = Route {
            stops: stops(&route),
            needs_sign_in: false,
            sign_in: *self.world.sign_in.lock().unwrap(),
            verified: self.world.verified.load(Ordering::SeqCst),
        };
        self.choose(id, true);
        let generation = self.keeper.take_over(id);
        assert!(self
            .keeper
            .settle(id, generation, Some(route), tried, By::Person));
    }

    fn choose(&self, id: &str, wanted: bool) {
        let edit = &mut |saved: &mut Saved| {
            let choice = saved.connections.entry(id.into()).or_default();
            choice.wanted = wanted;
            choice.ended = None;
        };
        self.store.change(edit).unwrap();
    }

    fn sign_in_is(&self, found: SignIn) {
        *self.world.sign_in.lock().unwrap() = found;
    }

    /// How often it was looked at how a workspace is reached.
    fn looks(&self) -> usize {
        self.world.looks.load(Ordering::SeqCst)
    }

    /// Other logins used up what `server` may refuse in a day, a while ago.
    fn refused_others(&self, server: &str) {
        let at = self.clock.now().as_secs() - 60 * 60;
        let edit = &mut |saved: &mut Saved| {
            let server = saved.servers.entry(server.into()).or_default();
            server.refused_at.extend([at, at + 1, at + 2, at + 3]);
        };
        self.store.change(edit).unwrap();
    }

    /// The server refused `login` a second ago, as another service or an earlier run noted.
    fn refused_just_now(&self, login: &str) {
        let at = self.clock.now().as_secs() - 1;
        let edit = &mut |saved: &mut Saved| {
            let login = saved.logins.entry(login.into()).or_default();
            login.refused_at.push(at);
        };
        self.store.change(edit).unwrap();
    }

    /// Two dials of `login` got no answer, as another service or an earlier run noted.
    fn silent_twice(&self, login: &str) {
        let edit = &mut |saved: &mut Saved| {
            saved.logins.entry(login.into()).or_default().silent = 2;
        };
        self.store.change(edit).unwrap();
    }

    fn state_of(&self, id: &str) -> LinkState {
        self.keeper.view(id).state
    }

    /// Why `id` waits for the person, if it does.
    fn waits_for(&self, id: &str) -> Option<LinkReason> {
        let view = self.keeper.view(id);
        view.reason.filter(|_| view.state == LinkState::NeedsYou)
    }
}

fn service(store: &Arc<dyn Store>, world: &Arc<World>, seed: u64) -> Arc<Keeper> {
    let keeper = Keeper::start(Parts {
        store: store.clone(),
        dialler: world.clone(),
        clock: world.clock.clone(),
        addresses: world.clone(),
        pace: Pace::default(),
        seed,
    });
    keeper.keep_all();
    keeper
}

/// The time from the end of each dial to the start of the next.
fn gaps(dials: &[Dialled]) -> Vec<Duration> {
    dials
        .windows(2)
        .map(|pair| pair[1].began - pair[0].ended)
        .collect()
}

fn about(gap: Duration, wanted: Duration) -> bool {
    (wanted.mul_f64(0.8)..=wanted.mul_f64(1.2) + 2 * SECOND).contains(&gap)
}

/// The most of `times` within any `window`.
fn most_in(times: &[Duration], window: Duration) -> usize {
    (0..times.len())
        .map(|from| {
            let end = times[from] + window;
            times[from..].iter().take_while(|at| **at < end).count()
        })
        .max()
        .unwrap_or(0)
}

const EVENTS: [By; 5] = [By::Wake, By::Network, By::App, By::Crew, By::Request];

async fn minutes(minutes: u32) {
    tokio::time::sleep(minutes * MINUTE).await;
}

#[tokio::test(start_paused = true)]
async fn a_dead_server_is_tried_for_a_week_at_five_minutes() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Dead);
    tokio::time::sleep(7 * DAY).await;
    let gaps = gaps(&bench.world.dials());
    for (gap, wanted) in gaps.iter().zip([20, 60, 180]) {
        assert!(about(*gap, Duration::from_secs(wanted)), "{gap:?}");
    }
    for gap in &gaps[3..] {
        assert!(about(*gap, 5 * MINUTE), "{gap:?}");
    }
    // To the last minute of the week, and not one more often.
    let tries = bench.world.count();
    assert!((1_600..2_000).contains(&tries), "{tries}");
    assert_eq!(bench.state_of("a"), LinkState::Retrying);

    bench.world.set("lab", Host::Works);
    minutes(6).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

#[tokio::test(start_paused = true)]
async fn gaps_carry_jitter() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Dead);
    tokio::time::sleep(DAY).await;
    let late = &gaps(&bench.world.dials())[3..];
    let (least, most) = (late.iter().min().unwrap(), late.iter().max().unwrap());
    assert!(*least < Duration::from_secs(255), "{least:?}");
    assert!(*most > Duration::from_secs(345), "{most:?}");
    let distinct: HashSet<_> = late.iter().collect();
    assert!(distinct.len() > late.len() / 2);
}

#[tokio::test(start_paused = true)]
async fn closed_connections_stay_under_three_in_ten_minutes() {
    let workspaces = ["a", "b", "c", "d", "e"].map(|id| (id, &["me@lab"][..]));
    let bench = Bench::new(&workspaces);
    bench.world.set("lab", Host::Closes);
    // By itself: half a minute, 2, 8, then 10 minutes, and 30 after two hours, without end.
    tokio::time::sleep(DAY).await;
    let dials = bench.world.dials();
    let first = [30, 120, 480, 600, 600];
    for (gap, wanted) in gaps(&dials).iter().zip(first) {
        assert!(about(*gap, wanted * SECOND), "{gap:?}");
    }
    let late: Vec<_> = dials.into_iter().filter(|d| d.began > 3 * HOUR).collect();
    assert!((30..60).contains(&late.len()), "{}", late.len());
    for gap in gaps(&late) {
        assert!(about(gap, 30 * MINUTE), "{gap:?}");
    }
    // However often something happens here.
    for second in 0..6 * 60 {
        let by = EVENTS[second % EVENTS.len()];
        bench.keeper.event(by, About::Everything);
        tokio::time::sleep(10 * SECOND).await;
    }
    let closed: Vec<Duration> = bench.world.dials().iter().map(|d| d.ended).collect();
    assert_eq!(most_in(&closed, 10 * MINUTE), 3);
}

/// The Crew page asks for its workspace again and again while the server cannot be reached. That
/// may bring a try forward, and never makes the wait longer than the guide says: a try at once,
/// after 20 seconds, 1 minute and 3 minutes later, then every 5 minutes, each at most a fifth
/// longer.
#[tokio::test(start_paused = true)]
async fn asking_again_and_again_makes_no_wait_longer() {
    // For how long the server is away, and when it is connected again at the latest.
    let outages = [(8, 24), (35, 96), (110, 312), (400, 672)];
    for (seed, does) in (0..8).flat_map(|seed| [(seed, Kind::NoPath), (seed, Kind::Local)]) {
        for (away, back) in outages {
            let store = Bench::new(&[("a", &["me@lab"])]).store;
            let bench = Bench::on(store, &[("a", &["me@lab"])], seed);
            minutes(5).await;
            bench.world.set("lab", Host::Says(does));
            bench.keeper.dropped("a");
            // A dial takes half a second, and the first four tries come one after the other.
            let slack = 8;
            for second in 0..back + slack {
                if second == away {
                    bench.world.set("lab", Host::Works);
                }
                bench.keeper.event(By::Request, About::Link("a".into()));
                tokio::time::sleep(SECOND).await;
            }
            assert_eq!(
                bench.state_of("a"),
                LinkState::Connected,
                "seed {seed}, {does:?}, away for {away} s: {:?}",
                gaps(&bench.world.dials())
            );
        }
    }
}

/// A server that goes down closes the connection that reaches it at that moment. The workspaces
/// on it still come back soon after it, and none of them waits for minutes.
#[tokio::test(start_paused = true)]
async fn a_connection_closed_while_a_server_restarts_costs_no_long_wait() {
    let ids = ["a", "b", "c"];
    for seed in 0..20 {
        let memory: Arc<dyn Store> = Bench::new(&ids.map(|id| (id, &["me@lab"][..]))).store;
        let bench = Bench::on(memory, &ids.map(|id| (id, &["me@lab"][..])), seed);
        minutes(5).await;
        bench.world.set("lab", Host::Closes);
        for id in ids {
            bench.keeper.dropped(id);
        }
        bench.world.next_failure().await;
        // It takes sign-ins again, and a little later its workspaces are started.
        bench.world.set("lab", Host::NoBroker);
        tokio::time::sleep(45 * SECOND).await;
        bench.world.set("lab", Host::Works);
        tokio::time::sleep(45 * SECOND).await;
        for id in ids {
            assert_eq!(
                bench.state_of(id),
                LinkState::Connected,
                "seed {seed}: {id}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn ten_workspaces_on_a_dead_server_cost_one_dial_at_a_time() {
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let bench = Bench::new(&ids.map(|id| (id, &["me@lab"][..])));
    bench.world.set("lab", Host::Dead);
    minutes(60).await;
    let dials = bench.world.dials();
    for pair in dials.windows(2) {
        assert!(pair[0].ended <= pair[1].began, "{pair:?}");
    }
    // As many as one workspace would make.
    assert!((10..=16).contains(&dials.len()), "{}", dials.len());
    // Then all of them, without waiting for a turn each.
    bench.world.set("lab", Host::Works);
    minutes(7).await;
    for id in ids {
        assert_eq!(bench.state_of(id), LinkState::Connected, "{id}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_reachable_server_does_not_wait_behind_nine_silent_ones() {
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let logins: Vec<String> = ids.iter().map(|id| format!("me@{id}.lab")).collect();
    let routes: Vec<[&str; 1]> = logins.iter().map(|login| [login.as_str()]).collect();
    let mut workspaces: Vec<(&str, &[&str])> = ids
        .iter()
        .zip(&routes)
        .map(|(id, route)| (*id, &route[..]))
        .collect();
    workspaces.push(("fine", &["me@fine.lab"]));
    let bench = Bench::new(&workspaces);
    for login in &logins {
        bench.world.set(host_of(login), Host::Silent);
    }
    tokio::time::sleep(25 * SECOND).await;
    assert_eq!(bench.state_of("fine"), LinkState::Connected);
    // Nor did they all start at once.
    let begun: Vec<Duration> = bench.world.dials().iter().map(|d| d.began).collect();
    assert_eq!(most_in(&begun, 9 * SECOND), 4);
}

#[tokio::test(start_paused = true)]
async fn twenty_silent_servers_never_cost_more_than_twelve_dials_at_once() {
    let ids: Vec<String> = (10..30).map(|n| format!("w{n}")).collect();
    let logins: Vec<String> = ids.iter().map(|id| format!("me@{id}.lab")).collect();
    let routes: Vec<[&str; 1]> = logins.iter().map(|login| [login.as_str()]).collect();
    let workspaces: Vec<(&str, &[&str])> = ids
        .iter()
        .zip(&routes)
        .map(|(id, route)| (id.as_str(), &route[..]))
        .collect();
    let bench = Bench::new(&workspaces);
    for login in &logins {
        bench.world.set(host_of(login), Host::Silent);
    }
    let mut most = 0;
    for _ in 0..90 {
        tokio::time::sleep(SECOND).await;
        let dials = bench.world.dials();
        let running = dials.iter().filter(|dial| dial.ending == Ending::Running);
        most = most.max(running.count());
    }
    assert_eq!(most, 12);
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 20);
    for pair in dials.windows(2) {
        assert!(pair[1].began - pair[0].began >= Duration::from_millis(500));
    }
}

#[tokio::test(start_paused = true)]
async fn a_silent_login_is_tried_once_more_then_waits() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["me@lab"])]);
    bench.world.set("lab", Host::Silent);
    for turn in 0..3 * 24 * 60 {
        let by = EVENTS[turn % EVENTS.len()];
        bench.keeper.event(by, About::Everything);
        minutes(1).await;
    }
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 2, "{dials:?}");
    assert!(gaps(&dials)[0] >= 10 * MINUTE);
    for id in ["a", "b"] {
        let view = bench.keeper.view(id);
        assert_eq!(view.state, LinkState::NeedsYou, "{id}");
        assert_eq!(view.reason, Some(LinkReason::Stalled), "{id}");
        assert_eq!(view.next_try, None, "{id}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_connect_leaves_a_silent_login_one_try() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Silent);
    minutes(60).await;
    assert_eq!(bench.world.count(), 2);

    // The person answers it once. After the next drop it is asked once, not twice.
    bench.person_connects("a", &Tried::worked());
    minutes(30).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    bench.keeper.dropped("a");
    minutes(5).await;
    assert_eq!(bench.world.count(), 3);
    assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
    tokio::time::sleep(DAY).await;
    assert_eq!(bench.world.count(), 3);

    // One that was only stuck is normal again after that one try.
    bench.person_connects("a", &Tried::worked());
    bench.world.set("lab", Host::Works);
    minutes(30).await;
    bench.keeper.dropped("a");
    minutes(1).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    assert_eq!(bench.store.read().logins.get("me@lab"), None);
}

/// A choice file on disk, with every one of `workspaces` wanted.
fn on_disk(dir: &tempfile::TempDir, workspaces: &[&str]) -> Arc<dyn Store> {
    let store = StayConnected::new(dir.path().join("crew"));
    for id in workspaces {
        store.choose(id, Change::Want).unwrap();
    }
    Arc::new(store)
}

#[tokio::test(start_paused = true)]
async fn the_refused_budget_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut bench = Bench::on(on_disk(&dir, &["a"]), &[("a", &["me@lab"])], 1);
    bench.world.set("lab", Host::Refuses);
    for restart in 0..30 {
        bench.keeper.event(By::App, About::Everything);
        minutes(7).await;
        bench.restart(restart % 2 == 0).await;
    }
    minutes(1).await;
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 2, "{dials:?}");
    assert!(gaps(&dials)[0] >= 20 * MINUTE);
    // The file does not say what the server wanted, so nothing is said about that.
    assert_eq!(bench.waits_for("a"), Some(LinkReason::RefusedEarlier));
    // The next day there is room for one more, and the last start still waits for it.
    tokio::time::sleep(DAY).await;
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 3, "{dials:?}");
    assert!(dials[2].began - dials[0].ended >= DAY);
    assert_eq!(bench.waits_for("a"), Some(LinkReason::KeyRefused));
}

/// A home folder that is not always there: the server refuses the key now and then, and takes it
/// again when the person connects. What it refused before that does not hold the workspace for the
/// rest of the day, and the server still never sees many refusals close together.
#[tokio::test(start_paused = true)]
async fn a_key_that_works_again_is_tried_however_often_it_was_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut bench = Bench::on(on_disk(&dir, &["a"]), &[("a", &["me@lab"])], 1);
    minutes(1).await;
    let refuse_once = async |bench: &Bench| {
        let before = bench.world.count();
        bench.world.set("lab", Host::Refuses);
        bench.keeper.dropped("a");
        bench.world.until(|dials| dials.len() > before).await;
        minutes(1).await;
        assert_eq!(bench.world.count(), before + 1);
        assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
        // The person connects, and the key is enough.
        bench.world.set("lab", Host::Works);
        bench.person_connects("a", &Tried::worked());
        minutes(1).await;
    };
    for _ in 0..4 {
        refuse_once(&bench).await;
    }

    // The next drop waits until the server can have forgotten the first of them, and nobody is
    // told to sign in meanwhile.
    let before = bench.world.count();
    bench.keeper.dropped("a");
    tokio::time::sleep(5 * SECOND).await;
    let view = bench.keeper.view("a");
    assert_eq!(bench.world.count(), before);
    assert_eq!(view.state, LinkState::Reconnecting);
    assert_ne!(view.reason, Some(LinkReason::SignInNeeded));
    assert!(view.next_try.is_some());
    minutes(10).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);

    // The next start, and a fifth time the same day, need no wait.
    bench.restart(false).await;
    minutes(1).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    refuse_once(&bench).await;
    bench.keeper.dropped("a");
    minutes(1).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

/// Without that, the limit of the day stands for every login there, also for one that the
/// server has refused nothing yet.
#[tokio::test(start_paused = true)]
async fn four_refused_sign_ins_hold_a_server_until_a_key_works_there() {
    let workspaces: [(&str, &[&str]); 3] = [
        ("a", &["me@lab"]),
        ("b", &["other@lab"]),
        ("c", &["third@lab"]),
    ];
    let bench = Bench::new(&workspaces);
    bench.world.set("lab", Host::Refuses);
    bench.choose("c", false);
    for _ in 0..12 {
        bench.keeper.event(By::App, About::Everything);
        minutes(10).await;
    }
    assert_eq!(bench.world.count(), 4, "{:?}", bench.world.dials());
    bench.world.set("lab", Host::Works);
    bench.choose("c", true);
    minutes(120).await;
    assert_eq!(bench.world.count(), 4);
    // The server was never asked about this login. What it said about the others is known.
    assert_eq!(bench.waits_for("c"), Some(LinkReason::RefusedEarlier));
    for id in ["a", "b"] {
        assert_eq!(bench.waits_for(id), Some(LinkReason::KeyRefused), "{id}");
    }

    bench.person_connects("c", &Tried::worked());
    minutes(5).await;
    bench.keeper.dropped("c");
    minutes(1).await;
    assert_eq!(bench.state_of("c"), LinkState::Connected);
    // The other two were refused twice each, and nobody has signed in to them since.
    assert_eq!(bench.world.count(), 5);
    for id in ["a", "b"] {
        assert_eq!(bench.state_of(id), LinkState::NeedsYou, "{id}");
    }
}

/// A key that the server takes only now and then. That it was enough with nobody there gives no
/// new tries: the server refuses two in a day, however often the key works in between.
#[tokio::test(start_paused = true)]
async fn a_key_that_works_by_itself_does_not_start_the_limits_anew() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    minutes(1).await;
    for _ in 0..30 {
        bench.world.set("lab", Host::Refuses);
        bench.keeper.dropped("a");
        minutes(1).await;
        bench.world.set("lab", Host::Works);
        minutes(25).await;
        bench.keeper.event(By::App, About::Everything);
        minutes(1).await;
    }
    let dials = bench.world.dials();
    let refused = |dial: &&Dialled| dial.ending == Ending::Got(Err(Kind::KeyRefused));
    assert_eq!(dials.iter().filter(refused).count(), 2, "{dials:?}");
}

/// A host on the way had refused the key. The person then signed in through it with nothing typed,
/// which says the same about each login on the way, the jump host's and the last one.
#[tokio::test(start_paused = true)]
async fn a_key_that_works_again_on_a_jump_host_is_tried_there_again() {
    for host in ["gate", "inner"] {
        let bench = Bench::new(&[("a", &["me@gate", "me@inner"])]);
        minutes(1).await;
        bench.world.set(host, Host::Refuses);
        bench.keeper.dropped("a");
        minutes(1).await;
        assert_eq!(bench.state_of("a"), LinkState::NeedsYou, "{host}");
        bench.world.set(host, Host::Works);
        let mut tried = Tried::worked();
        tried.passed = 2;
        bench.person_connects("a", &tried);
        minutes(2).await;
        bench.keeper.dropped("a");
        minutes(1).await;
        assert_eq!(bench.state_of("a"), LinkState::Connected, "{host}");
    }
}

/// A sign-in the person made passes what the server refused before. One that is too slow to say
/// that it is there is asked again before Crew waits for the person.
#[tokio::test(start_paused = true)]
async fn a_sign_in_too_slow_to_say_is_asked_again() {
    for needs_sign_in in [false, true] {
        for slow in [SignIn::OwnDidNotSay, SignIn::OtherDidNotSay] {
            let bench = Bench::new(&[("a", &["me@lab"])]);
            minutes(3).await;
            bench.refused_just_now("me@lab");
            let needs = &bench.world.needs_sign_in;
            needs.store(needs_sign_in, Ordering::SeqCst);
            *bench.world.sign_in.lock().unwrap() = slow;
            bench.keeper.dropped("a");
            tokio::time::sleep(20 * SECOND).await;
            assert_eq!(bench.state_of("a"), LinkState::Reconnecting, "{slow:?}");
            assert_eq!(bench.world.count(), 1, "{slow:?}");

            *bench.world.sign_in.lock().unwrap() = SignIn::Live;
            tokio::time::sleep(20 * SECOND).await;
            assert_eq!(bench.state_of("a"), LinkState::Connected, "{slow:?}");
        }
    }
}

/// One that never says is as good as gone, and is not asked without end.
#[tokio::test(start_paused = true)]
async fn a_sign_in_that_never_says_leaves_it_to_the_person() {
    for needs_sign_in in [false, true] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        minutes(3).await;
        bench.refused_just_now("me@lab");
        let needs = &bench.world.needs_sign_in;
        needs.store(needs_sign_in, Ordering::SeqCst);
        *bench.world.sign_in.lock().unwrap() = SignIn::OwnDidNotSay;
        let looks = || bench.world.looks.load(Ordering::SeqCst);
        let before = looks();
        bench.keeper.dropped("a");
        minutes(2).await;
        assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
        assert_eq!(looks() - before, 4);
        tokio::time::sleep(DAY).await;
        assert_eq!(looks() - before, 4);
        assert_eq!(bench.world.count(), 1);
    }
}

/// What holds the login already may be passed too, once something happened here.
#[tokio::test(start_paused = true)]
async fn an_event_waits_for_a_sign_in_too_slow_to_say() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    minutes(3).await;
    bench.world.set("lab", Host::Refuses);
    bench.keeper.dropped("a");
    minutes(3).await;
    assert_eq!(bench.waits_for("a"), Some(LinkReason::KeyRefused));
    *bench.world.sign_in.lock().unwrap() = SignIn::OwnDidNotSay;
    bench.keeper.event(By::App, About::Everything);
    tokio::time::sleep(5 * SECOND).await;
    bench.world.set("lab", Host::Works);
    *bench.world.sign_in.lock().unwrap() = SignIn::Live;
    tokio::time::sleep(20 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

/// Nor does one that is there wait for the gap after connections that the server closed.
#[tokio::test(start_paused = true)]
async fn a_sign_in_too_slow_to_say_does_not_wait_for_a_gap() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["me@lab"])]);
    let sign_in = |found| *bench.world.sign_in.lock().unwrap() = found;
    minutes(3).await;
    sign_in(SignIn::Live);
    bench.keeper.dropped("b");
    minutes(1).await;
    assert_eq!(bench.state_of("b"), LinkState::Connected);

    sign_in(SignIn::None);
    bench.world.set("lab", Host::Closes);
    bench.keeper.dropped("a");
    minutes(4).await;
    bench.world.set("lab", Host::Works);
    let before = bench.world.count();
    sign_in(SignIn::OwnDidNotSay);
    bench.keeper.dropped("b");
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(bench.world.count(), before);
    sign_in(SignIn::Live);
    tokio::time::sleep(20 * SECOND).await;
    assert_eq!(bench.state_of("b"), LinkState::Connected);
}

/// The person connected over a sign-in that did not say that it is there, so all that is known of
/// it is that it may be. A limit that other logins used up meanwhile does not matter to it: it is
/// looked at again as soon as the bridge ends, or says nothing after a sleep.
#[tokio::test(start_paused = true)]
async fn a_drop_looks_again_at_a_sign_in_that_did_not_say() {
    for asleep in [false, true] {
        let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["other@lab"])]);
        minutes(3).await;
        bench.sign_in_is(SignIn::OwnDidNotSay);
        bench.person_connects("a", &Tried::worked());
        bench.sign_in_is(SignIn::None);
        bench.refused_others("lab");
        bench.keeper.dropped("b");
        minutes(5).await;
        assert_eq!(bench.waits_for("b"), Some(LinkReason::RefusedEarlier));

        bench.sign_in_is(SignIn::Live);
        if asleep {
            // The bridge answers late, and the dial beside it is faster.
            bench.world.set("lab", Host::Silent);
            bench.keeper.event(By::Wake, About::Link("a".into()));
            tokio::time::sleep(12 * SECOND).await;
            assert_eq!(bench.world.count(), 3, "beside the silent bridge");
        } else {
            bench.keeper.dropped("a");
            tokio::time::sleep(5 * SECOND).await;
            assert_eq!(bench.state_of("a"), LinkState::Connected);
        }
    }
}

/// The same while the person has the sign-in window open and then closes it.
#[tokio::test(start_paused = true)]
async fn a_drop_during_the_persons_turn_looks_again_too() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["other@lab"])]);
    minutes(3).await;
    bench.sign_in_is(SignIn::OwnDidNotSay);
    bench.person_connects("a", &Tried::worked());
    bench.sign_in_is(SignIn::None);
    bench.refused_others("lab");
    bench.keeper.dropped("b");
    minutes(5).await;

    bench.sign_in_is(SignIn::Live);
    let generation = bench.keeper.take_over("a");
    bench.keeper.dropped("a");
    bench.keeper.let_go("a", generation);
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

/// The same where the bridge over it did not come up.
#[tokio::test(start_paused = true)]
async fn a_failed_try_looks_again_too() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["other@lab"])]);
    minutes(3).await;
    bench.sign_in_is(SignIn::OwnDidNotSay);
    bench.world.set("lab", Host::Says(Kind::BridgeFailed));
    bench.keeper.dropped("a");
    tokio::time::sleep(3 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Reconnecting);
    bench.sign_in_is(SignIn::None);
    bench.refused_others("lab");
    bench.keeper.dropped("b");
    tokio::time::sleep(3 * SECOND).await;
    assert_eq!(bench.waits_for("b"), Some(LinkReason::RefusedEarlier));

    bench.sign_in_is(SignIn::Live);
    bench.world.set("lab", Host::Works);
    minutes(5).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

/// Where the last look found a sign-in, or none, a drop reads nothing again while something holds
/// it that only an event or the person ends.
#[tokio::test(start_paused = true)]
async fn a_drop_does_not_look_again_at_a_sign_in_that_did_say() {
    for sign_in in [SignIn::None, SignIn::Live] {
        let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["other@lab", "me@lab"])]);
        bench.sign_in_is(sign_in);
        minutes(3).await;
        if sign_in == SignIn::None {
            bench.refused_others("lab");
        } else {
            // The one thing that a live sign-in does not pass.
            bench.silent_twice("me@lab");
        }
        bench.keeper.dropped("b");
        minutes(5).await;
        assert_eq!(bench.state_of("b"), LinkState::NeedsYou, "{sign_in:?}");

        let before = bench.looks();
        bench.keeper.dropped("a");
        minutes(5).await;
        assert_eq!(bench.state_of("a"), LinkState::NeedsYou, "{sign_in:?}");
        assert_eq!(bench.looks() - before, 0, "{sign_in:?}");
    }
}

/// The person pointed it at another server while it was up. What holds the old one when it drops
/// does not keep it from going there.
#[tokio::test(start_paused = true)]
async fn a_drop_after_an_edit_reads_the_route_again() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["other@lab"])]);
    minutes(3).await;
    let elsewhere = vec!["me@elsewhere".to_owned()];
    let routes = &bench.world.routes;
    routes.lock().unwrap().insert("a".into(), elsewhere);
    bench.keeper.changed("a");
    bench.refused_others("lab");
    bench.keeper.dropped("b");
    minutes(5).await;
    assert_eq!(bench.waits_for("b"), Some(LinkReason::RefusedEarlier));

    bench.keeper.dropped("a");
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    let last = bench.world.dials().pop().unwrap();
    assert_eq!((last.id.as_str(), last.at.as_str()), ("a", "me@elsewhere"));
}

/// Each time a sign-in is slow it is asked as often again, whether it said so in the end or not.
#[tokio::test(start_paused = true)]
async fn a_slow_sign_in_is_asked_as_often_the_next_time() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    minutes(3).await;
    bench.refused_just_now("me@lab");
    // It says so when it is asked for the last time.
    bench.sign_in_is(SignIn::OwnDidNotSay);
    let before = bench.looks();
    bench.keeper.dropped("a");
    tokio::time::sleep(40 * SECOND).await;
    assert_eq!(bench.looks() - before, 3);
    bench.sign_in_is(SignIn::Live);
    minutes(3).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);

    // The next time it never does, and the time after that neither.
    bench.sign_in_is(SignIn::OwnDidNotSay);
    let before = bench.looks();
    bench.keeper.dropped("a");
    minutes(5).await;
    assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
    assert_eq!(bench.looks() - before, 4);
    bench.keeper.event(By::App, About::Everything);
    minutes(5).await;
    assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
    assert_eq!(bench.looks() - before, 8);
}

/// So it is where the asking was cut short: by the person's Connect, however it ended, by a
/// Disconnect, or by a bridge that had only been silent.
#[tokio::test(start_paused = true)]
async fn a_slow_sign_in_is_asked_as_often_after_the_asking_was_cut_short() {
    let mut asked = Vec::new();
    for by in [
        "a Connect",
        "a failed Connect",
        "a Disconnect",
        "its bridge",
    ] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        minutes(3).await;
        bench.refused_just_now("me@lab");
        bench.sign_in_is(SignIn::OwnDidNotSay);
        let before = bench.looks();
        if by == "its bridge" {
            // It answers 2 s after the first look at the way there.
            bench.world.set("lab", Host::Silent);
            bench.keeper.event(By::Wake, About::Everything);
            tokio::time::sleep(30 * SECOND).await;
            assert_eq!(bench.looks() - before, 1, "{by}");
            assert_eq!(bench.state_of("a"), LinkState::Connected, "{by}");
        } else {
            bench.keeper.dropped("a");
            tokio::time::sleep(40 * SECOND).await;
            assert_eq!(bench.looks() - before, 3, "{by}");
        }

        let before = bench.looks();
        match by {
            "a Connect" => bench.person_connects("a", &Tried::worked()),
            "a failed Connect" => {
                bench.person_connects("a", &Tried::failed(Kind::BridgeFailed));
            }
            "a Disconnect" => {
                bench.choose("a", false);
                minutes(1).await;
                assert_eq!(bench.state_of("a"), LinkState::Off);
                // Connected again in another Biorouter on this profile, which this one sees at
                // its next turn.
                bench.choose("a", true);
                bench.keeper.wake.notify_one();
            }
            _ => {}
        }
        if bench.state_of("a") == LinkState::Connected {
            minutes(3).await;
            assert_eq!(bench.looks() - before, 0, "{by}");
            bench.keeper.dropped("a");
        }
        minutes(5).await;
        assert_eq!(bench.state_of("a"), LinkState::NeedsYou, "{by}");
        asked.push((by, bench.looks() - before));
    }
    assert!(asked.iter().all(|(_, looks)| *looks == 4), "{asked:?}");
}

/// A login that said nothing twice may be asking the person each time. No sign-in passes that, so
/// a slow one is not asked again, and nobody is told that Crew reconnects.
#[tokio::test(start_paused = true)]
async fn a_slow_sign_in_does_not_pass_a_silent_login() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    minutes(3).await;
    bench.silent_twice("me@lab");
    bench.sign_in_is(SignIn::OwnDidNotSay);
    let before = bench.looks();
    bench.keeper.dropped("a");
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(bench.waits_for("a"), Some(LinkReason::Stalled));
    minutes(5).await;
    assert_eq!(bench.looks() - before, 1);
    assert_eq!(bench.world.count(), 1);
}

/// The person's Connect shows that the key is enough only where `ssh` signed in with it. It did
/// beside a slow sign-in of another workspace, and may not have where the slow one is its own.
#[tokio::test(start_paused = true)]
async fn a_key_that_worked_beside_anothers_slow_sign_in_worked() {
    for (sign_in, left) in [
        (SignIn::None, 0),
        (SignIn::Live, 1),
        (SignIn::OwnDidNotSay, 1),
        (SignIn::OtherDidNotSay, 0),
    ] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        minutes(3).await;
        bench.refused_just_now("me@lab");
        tokio::time::sleep(5 * SECOND).await;
        bench.sign_in_is(sign_in);
        let mut tried = Tried::worked();
        tried.passed = 1;
        bench.person_connects("a", &tried);
        minutes(1).await;
        let saved = bench.store.read();
        let refused = saved.logins.get("me@lab").map_or(0, |l| l.refused_at.len());
        assert_eq!(refused, left, "{sign_in:?}");
    }
}

/// Another service may have written a refusal by the time this is. What the server refused after
/// the key worked still counts.
#[test]
fn a_refusal_after_the_key_worked_still_counts() {
    let mut saved = Saved::default();
    let login = saved.logins.entry("me@lab".into()).or_default();
    login.refused_at = vec![100, 200, 300];
    let record = Record {
        marks: Vec::new(),
        at: 0,
        fact: Fact::KeyWorked(stops(&["me@lab"]), 200),
    };
    record.apply(&mut saved);
    assert_eq!(saved.logins["me@lab"].refused_at, [300]);
}

#[tokio::test(start_paused = true)]
async fn a_dial_cut_by_a_crash_counts_as_a_silence() {
    let dir = tempfile::tempdir().unwrap();
    let mut bench = Bench::on(on_disk(&dir, &["a"]), &[("a", &["me@lab"])], 1);
    bench.world.set("lab", Host::Silent);
    // A service that stops this soon takes its mark back.
    tokio::time::sleep(5 * SECOND).await;
    bench.restart(false).await;
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(bench.world.count(), 2);

    // One that is killed cannot.
    bench.restart(true).await;
    minutes(9).await;
    assert_eq!(bench.world.count(), 2);
    minutes(5).await;
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 3, "{dials:?}");
    assert!(dials[2].began - dials[1].began >= 10 * MINUTE);
    tokio::time::sleep(DAY).await;
    assert_eq!(bench.world.count(), 3);
    assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
}

/// A login may ask the person each time, on their phone for one, and each start of the service
/// dials. So a dial that was cut when the last one stopped counts too, once it may have asked.
#[tokio::test(start_paused = true)]
async fn a_silent_dial_cut_by_a_stop_counts_as_a_silence() {
    let dir = tempfile::tempdir().unwrap();
    let mut bench = Bench::on(on_disk(&dir, &["a"]), &[("a", &["me@lab"])], 1);
    bench.world.set("lab", Host::Silent);
    for _ in 0..10 {
        tokio::time::sleep(30 * SECOND).await;
        bench.restart(false).await;
    }
    tokio::time::sleep(DAY).await;
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 2, "{dials:?}");
    assert!(dials[1].began - dials[0].began >= 10 * MINUTE);
    assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
}

/// A server that could not be reached the last time has asked nobody: the next start does not
/// wait because of it.
#[tokio::test(start_paused = true)]
async fn a_dial_to_an_unreachable_server_cut_by_a_stop_counts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut bench = Bench::on(on_disk(&dir, &["a"]), &[("a", &["me@lab"])], 1);
    bench.world.set("lab", Host::Dead);
    bench.world.next_failure().await;
    bench.world.until(|dials| dials.len() == 2).await;
    tokio::time::sleep(20 * SECOND).await;
    bench.restart(false).await;
    assert_eq!(bench.world.dials()[1].ending, Ending::Cancelled);
    bench.world.set("lab", Host::Works);
    tokio::time::sleep(5 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

#[tokio::test(start_paused = true)]
async fn two_services_share_one_refused_budget() {
    let dir = tempfile::tempdir().unwrap();
    let bench = Bench::on(
        on_disk(&dir, &["a", "b"]),
        &[("a", &["me@lab"]), ("b", &["me@lab"])],
        1,
    );
    bench.world.set("lab", Host::Refuses);
    // Another process: its own copy of the file and its own memory.
    let store: Arc<dyn Store> = Arc::new(StayConnected::new(dir.path().join("crew")));
    let other = service(&store, &bench.world, 2);
    for _ in 0..12 * 23 {
        for keeper in [&bench.keeper, &other] {
            keeper.event(By::Crew, About::Everything);
        }
        minutes(5).await;
    }
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 2, "{dials:?}");
    assert!(gaps(&dials)[0] >= 20 * MINUTE);
    for keeper in [&bench.keeper, &other] {
        assert_eq!(keeper.view("a").state, LinkState::NeedsYou);
        assert_eq!(keeper.view("b").state, LinkState::NeedsYou);
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_jump_host_holds_every_workspace_behind_it() {
    let bench = Bench::new(&[
        ("a", &["me@gate", "me@one"]),
        ("b", &["me@gate", "me@two"]),
        ("c", &["me@gate", "me@three"]),
        ("other", &["me@four"]),
    ]);
    bench.world.set("gate", Host::Refuses);
    tokio::time::sleep(2 * DAY).await;
    let behind = |dial: &&Dialled| dial.id != "other";
    assert_eq!(bench.world.dials().iter().filter(behind).count(), 1);
    for id in ["a", "b", "c"] {
        let view = bench.keeper.view(id);
        assert_eq!(view.state, LinkState::NeedsYou, "{id}");
        assert_eq!(view.reason, Some(LinkReason::KeyRefused), "{id}");
    }
    assert_eq!(bench.state_of("other"), LinkState::Connected);

    // The person signs in for one of them.
    bench.world.set("gate", Host::Works);
    bench.keeper.signed_in("b", true);
    tokio::time::sleep(5 * SECOND).await;
    for id in ["a", "b", "c"] {
        assert_eq!(bench.state_of(id), LinkState::Connected, "{id}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_early_event_runs_when_the_limit_allows() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Refuses);
    minutes(5).await;
    assert_eq!(bench.world.count(), 1);
    // Too early for a login that was just refused, and not forgotten.
    bench.keeper.event(By::App, About::Everything);
    minutes(14).await;
    assert_eq!(bench.world.count(), 1);
    minutes(3).await;
    let dials = bench.world.dials();
    assert_eq!(dials.len(), 2);
    assert_eq!(dials[1].by, By::App);
    assert!(gaps(&dials)[0] >= 20 * MINUTE);

    // A server that cannot be reached is tried when something changes, four times in ten
    // minutes; the fifth runs when the first is ten minutes old.
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Dead);
    minutes(30).await;
    let before = bench.world.count();
    for _ in 0..8 {
        bench.keeper.event(By::Network, About::Link("a".into()));
        tokio::time::sleep(35 * SECOND).await;
    }
    let early = |dials: &[Dialled]| -> Vec<Duration> {
        let dials = dials[before..].iter().filter(|dial| dial.by == By::Network);
        dials.map(|dial| dial.began).collect()
    };
    assert_eq!(early(&bench.world.dials()).len(), 4);
    minutes(15).await;
    let dials = early(&bench.world.dials());
    assert!(most_in(&dials, 10 * MINUTE) <= 4, "{dials:?}");
}

#[tokio::test(start_paused = true)]
async fn a_clock_set_back_delays_no_try() {
    for does in [Host::Dead, Host::Closes] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        bench.world.set("lab", does);
        minutes(50).await;
        let before = bench.world.count();
        bench.clock.step(-30 * DAY.as_millis() as i64);
        minutes(60).await;
        let dials = bench.world.dials();
        assert!(dials.len() >= before + 4, "{does:?}: {}", dials.len());
        for gap in &gaps(&dials)[before - 1..] {
            assert!(*gap <= 12 * MINUTE + 2 * SECOND, "{does:?}: {gap:?}");
        }
    }
}

/// A link that keeps breaking takes the workspace's places for this account, so it does not get
/// a new first try each time.
#[tokio::test(start_paused = true)]
async fn a_short_life_keeps_the_gap() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    let until = Instant::now() + 10 * MINUTE;
    while Instant::now() < until {
        tokio::time::sleep(10 * SECOND).await;
        bench.keeper.dropped("a");
    }
    let flapping = bench.world.count();
    assert!((3..8).contains(&flapping), "{flapping}");

    minutes(10).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    let before = bench.world.count();
    bench.keeper.dropped("a");
    tokio::time::sleep(SECOND).await;
    assert_eq!(bench.world.count(), before + 1);
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

/// A dial that never got through took none of the workspace's places, so a long outage says
/// nothing about how soon a link that came back and broke may be dialled again.
#[tokio::test(start_paused = true)]
async fn an_outage_does_not_lengthen_the_gap_after_a_short_life() {
    for does in [Host::Dead, Host::Closes] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        bench.world.set("lab", does);
        minutes(3 * 60).await;
        bench.world.set("lab", Host::Works);
        minutes(40).await;
        assert_eq!(bench.state_of("a"), LinkState::Connected, "{does:?}");
        // Up for a while, away for hours again, and back.
        bench.world.set("lab", does);
        bench.keeper.dropped("a");
        minutes(3 * 60).await;
        bench.world.set("lab", Host::Works);
        let before = bench.world.count();
        bench.world.until(|dials| dials.len() > before).await;
        tokio::time::sleep(5 * SECOND).await;
        assert_eq!(bench.state_of("a"), LinkState::Connected, "{does:?}");

        bench.keeper.dropped("a");
        assert_eq!(bench.state_of("a"), LinkState::Reconnecting, "{does:?}");
        tokio::time::sleep(25 * SECOND).await;
        assert_eq!(bench.state_of("a"), LinkState::Connected, "{does:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn what_the_person_does_ends_a_dial_and_its_result() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Silent);
    tokio::time::sleep(20 * SECOND).await;
    bench.choose("a", false);
    let generation = bench.keeper.take_over("a");
    tokio::time::sleep(SECOND).await;
    assert_eq!(bench.world.dials()[0].ending, Ending::Cancelled);
    assert_eq!(bench.state_of("a"), LinkState::Off);
    // Nothing is left of it that a later start would count.
    assert_eq!(bench.store.read().logins.get("me@lab"), None);
    tokio::time::sleep(DAY).await;
    assert_eq!(bench.world.count(), 1);

    bench.keeper.take_over("a");
    let late = Tried::worked();
    assert!(!bench.keeper.settle("a", generation, None, &late, By::Timer));
    assert_eq!(bench.state_of("a"), LinkState::Off);
}

/// Another service on this profile disconnects it while this one is about to dial.
#[tokio::test(start_paused = true)]
async fn a_choice_made_elsewhere_stops_a_dial_that_was_about_to_start() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    // The route is being read.
    tokio::time::sleep(Duration::from_millis(10)).await;
    bench.choose("a", false);
    tokio::time::sleep(DAY).await;
    assert_eq!(bench.world.count(), 0);
    assert_eq!(bench.state_of("a"), LinkState::Off);
    // Also when the choice comes after the last look at it.
    let route = bench.world.route("a").await.unwrap();
    let (saved, now) = (bench.store.read(), bench.clock.now());
    let allowed = allows(&saved, "a", &route, now, &Pace::default());
    assert_eq!(allowed, Err(Refusal::Unwanted));
}

/// A computer that sleeps in the middle of a dial, or moves to another network, makes it silent
/// without any login asking for something. So does an earlier sign-in that had just ended, and
/// that one can look like a refusal too.
#[tokio::test(start_paused = true)]
async fn a_failure_with_another_cause_counts_nothing() {
    for cause in ["sleep", "network", "a sign-in that had ended"] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        bench.world.set("lab", Host::Silent);
        if cause == "a sign-in that had ended" {
            bench.world.sign_in_ended.store(true, Ordering::SeqCst);
        }
        for _ in 0..4 {
            let running = |dial: &Dialled| dial.ending == Ending::Running;
            let last = |dials: &[Dialled]| dials.last().is_some_and(running);
            bench.world.until(last).await;
            let this = bench.world.count() - 1;
            match cause {
                "sleep" => bench.clock.step(5 * MINUTE.as_millis() as i64),
                "network" => *bench.world.local.lock().unwrap() ^= 1,
                _ => {}
            }
            bench.world.until(|dials| !running(&dials[this])).await;
            let saved = bench.store.read();
            let silent = saved.logins.get("me@lab").map(|login| login.silent);
            assert_eq!(silent.unwrap_or(0), 0, "{cause}");
            assert_ne!(bench.state_of("a"), LinkState::NeedsYou, "{cause}");
        }
    }
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.sign_in_ended.store(true, Ordering::SeqCst);
    for does in [Host::Closes, Host::Refuses] {
        bench.world.set("lab", does);
        bench.world.next_failure().await;
    }
    tokio::time::sleep(SECOND).await;
    let saved = bench.store.read();
    assert!(saved.logins.is_empty() && saved.servers.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_dial_that_cannot_be_marked_is_not_made() {
    let memory = Arc::new(Memory::default());
    memory.broken.store(true, Ordering::SeqCst);
    let choice = Choice {
        wanted: true,
        ..Choice::default()
    };
    memory
        .saved
        .lock()
        .unwrap()
        .connections
        .insert("a".into(), choice);
    let bench = Bench::on(memory.clone(), &[("a", &["me@lab"])], 1);
    minutes(30).await;
    assert_eq!(bench.world.count(), 0);
    assert_eq!(bench.keeper.view("a").reason, Some(LinkReason::LocalFault));
    memory.broken.store(false, Ordering::SeqCst);
    minutes(6).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

/// The workspace is not tried again, and does not read as if it were, until the end is saved.
#[tokio::test(start_paused = true)]
async fn an_end_that_cannot_be_saved_holds_and_is_saved_later() {
    let memory = Arc::new(Memory::default());
    let member = Choice {
        wanted: true,
        member: true,
        ..Choice::default()
    };
    let connections = [("a".to_owned(), member)];
    memory.saved.lock().unwrap().connections = connections.into();
    let bench = Bench::on(memory.clone(), &[("a", &["me@lab"])], 1);
    minutes(1).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    memory.broken.store(true, Ordering::SeqCst);
    bench.keeper.refused("a", Kind::Ended(Ended::Membership));
    minutes(30).await;
    assert_eq!(bench.state_of("a"), LinkState::Ended);
    assert_eq!(bench.store.read().connections["a"].ended, None);
    memory.broken.store(false, Ordering::SeqCst);
    minutes(1).await;
    let saved = bench.store.read();
    assert_eq!(saved.connections["a"].ended, Some(Ended::Membership));
    assert!(!saved.was_member("a"));
    assert_eq!(bench.state_of("a"), LinkState::Ended);
    assert_eq!(bench.world.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_new_network_and_a_wake_try_at_once() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Dead);
    minutes(60).await;
    bench.world.next_failure().await;
    bench.world.set("lab", Host::Works);
    *bench.world.local.lock().unwrap() = 2;
    tokio::time::sleep(20 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    assert_eq!(bench.world.dials().last().unwrap().by, By::Network);

    // Asleep while the server went away and came back.
    let bench = Bench::new(&[("a", &["me@lab"])]);
    bench.world.set("lab", Host::Closes);
    minutes(180).await;
    bench.world.next_failure().await;
    minutes(3).await;
    bench.world.set("lab", Host::Works);
    bench.clock.step((5 * MINUTE).as_millis() as i64);
    tokio::time::sleep(20 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
}

/// A VPN that comes up changes the way to one server and leaves the others alone.
#[tokio::test(start_paused = true)]
async fn a_route_change_to_one_server_tries_that_server() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["me@other"])]);
    let settled = [("lab", Host::Works), ("other", Host::Works)];
    for (host, does) in settled {
        bench.world.set(host, does);
    }
    minutes(5).await;
    // What was learnt about a server is no change of network.
    assert!(bench.world.checks.lock().unwrap().is_empty());
    let over = |network: u8| {
        bench
            .world
            .ways
            .lock()
            .unwrap()
            .insert("lab".into(), network)
    };
    over(7);
    tokio::time::sleep(20 * SECOND).await;
    assert_eq!(*bench.world.checks.lock().unwrap(), ["a"]);
    assert_eq!(bench.world.count(), 2);

    for host in ["lab", "other"] {
        bench.world.set(host, Host::Dead);
    }
    for id in ["a", "b"] {
        bench.keeper.dropped(id);
    }
    minutes(60).await;
    // Right after a try of both, so that no timer is near.
    let before = bench.world.count();
    bench.world.until(|dials| dials.len() >= before + 2).await;
    minutes(1).await;
    let before = bench.world.count();
    over(8);
    tokio::time::sleep(25 * SECOND).await;
    let dials = bench.world.dials();
    let tried: Vec<(&str, By)> = dials[before..]
        .iter()
        .map(|dial| (dial.id.as_str(), dial.by))
        .collect();
    assert_eq!(tried, [("a", By::Network)]);
}

/// A hotel's sign-in page answers in place of the server. The next network may be the right
/// one, so each new one is worth one try and no more.
#[tokio::test(start_paused = true)]
async fn a_new_network_retries_a_held_workspace_once() {
    for kind in [
        Kind::HostKeyUnknown,
        Kind::HostKeyChanged,
        Kind::IdentityMismatch,
        Kind::PolicyRefused,
    ] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        bench.world.set("lab", Host::Says(kind));
        minutes(60).await;
        for by in [By::Wake, By::App, By::Crew, By::Request] {
            bench.keeper.event(by, About::Everything);
            minutes(60).await;
        }
        assert_eq!(bench.world.count(), 1, "{kind:?}");
        assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
        for tries in 2..4 {
            *bench.world.local.lock().unwrap() += 1;
            tokio::time::sleep(DAY).await;
            assert_eq!(bench.world.count(), tries, "{kind:?}");
        }
        bench.world.set("lab", Host::Works);
        *bench.world.local.lock().unwrap() += 1;
        minutes(1).await;
        assert_eq!(bench.state_of("a"), LinkState::Connected);
        assert_eq!(bench.world.dials().last().unwrap().by, By::Network);
    }
}

/// After a sleep each bridge is asked. One that answers late is kept, and what was dialled
/// beside it meanwhile ends and counts for nothing.
#[tokio::test(start_paused = true)]
async fn a_bridge_that_is_silent_after_a_sleep_is_dialled_beside() {
    let sleep = (5 * MINUTE).as_millis() as i64;
    let bench = Bench::new(&[("a", &["me@lab"])]);
    minutes(5).await;
    bench.clock.step(sleep);
    minutes(1).await;
    assert_eq!(*bench.world.checks.lock().unwrap(), ["a"]);
    assert_eq!(bench.world.count(), 1, "it answered at once");

    bench.world.set("lab", Host::Silent);
    bench.clock.step(sleep);
    bench.world.until(|dials| dials.len() == 2).await;
    assert_eq!(bench.state_of("a"), LinkState::Reconnecting);
    tokio::time::sleep(3 * SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    assert_eq!(bench.world.dials()[1].ending, Ending::Cancelled);
    minutes(1).await;
    assert_eq!(bench.store.read().logins.get("me@lab"), None);

    // Dead for good: the dial beside it waits for no limit of the old one.
    bench.world.set("lab", Host::Dead);
    bench.clock.step(sleep);
    bench.world.until(|dials| dials.len() == 3).await;
    bench.world.set("lab", Host::Works);
    minutes(2).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    let dials = bench.world.dials();
    assert_eq!(dials[2].by, By::Wake);
    let beside = dials[2].began - dials[1].ended;
    assert!(beside < 2 * MINUTE + 5 * MINUTE, "{beside:?}");
}

/// A choice file that is slow to write, so that something can happen meanwhile.
#[derive(Default)]
struct SlowToSave {
    memory: Memory,
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Store for SlowToSave {
    fn read(&self) -> Arc<Saved> {
        self.memory.read()
    }
    fn change(&self, edit: &mut dyn FnMut(&mut Saved)) -> Result<()> {
        if let Some(happens) = self.meanwhile.lock().unwrap().take() {
            happens();
        }
        self.memory.change(edit)
    }
}

/// The computer sleeps just after the person connected their only workspace: before the keeper,
/// which had nothing to wait for until then, looks at it, or while it saves that it is up. The
/// bridge is asked after that as after any other sleep.
#[tokio::test(start_paused = true)]
async fn a_sleep_just_after_a_connect_is_noticed() {
    let mut asked = Vec::new();
    for when in ["before the keeper looks", "while it saves"] {
        let store = Arc::new(SlowToSave::default());
        let bench = Bench::on(store.clone(), &[("a", &["me@lab"])], 1);
        minutes(60).await;
        assert_eq!(bench.keeper.turn().await, None, "nothing to wait for");

        bench.person_connects("a", &Tried::worked());
        let clock = bench.clock.clone();
        let sleep = move || clock.step((5 * MINUTE).as_millis() as i64);
        if when == "while it saves" {
            *store.meanwhile.lock().unwrap() = Some(Box::new(sleep));
        } else {
            sleep();
        }
        minutes(1).await;
        assert!(store.meanwhile.lock().unwrap().is_none(), "it slept");
        assert_eq!(bench.state_of("a"), LinkState::Connected);
        assert_eq!(bench.world.count(), 0, "it is not dialled again");
        asked.push((when, bench.world.checks.lock().unwrap().len()));
    }
    assert_eq!(
        asked,
        [("before the keeper looks", 1), ("while it saves", 1)]
    );
}

/// A keeper that waited for days with nothing to do did not sleep: a workspace the person
/// connects then is not asked at once whether it is there.
#[tokio::test(start_paused = true)]
async fn a_connect_after_days_with_nothing_to_do_is_no_wake() {
    let store = Bench::new(&[]).store;
    let bench = Bench::on(store, &[("a", &["me@lab"])], 1);
    tokio::time::sleep(3 * DAY).await;
    bench.person_connects("a", &Tried::worked());
    minutes(60).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    assert!(bench.world.checks.lock().unwrap().is_empty());
}

/// The workspace's answer is refused, however late it comes: another dial must not take a second
/// one from the same place.
#[tokio::test(start_paused = true)]
async fn a_late_refusal_of_a_silent_bridge_is_final() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    minutes(5).await;
    bench.world.set("lab", Host::Dead);
    bench.clock.step((5 * MINUTE).as_millis() as i64);
    bench.world.until(|dials| dials.len() == 2).await;
    bench.keeper.refused("a", Kind::IdentityMismatch);
    minutes(60).await;
    assert_eq!(bench.world.count(), 2);
    assert_eq!(bench.world.dials()[1].ending, Ending::Cancelled);
    let view = bench.keeper.view("a");
    let expected = (LinkState::NeedsYou, Some(LinkReason::IdentityMismatch));
    assert_eq!((view.state, view.reason), expected);
}

/// A silent bridge ends the dial beside it when it speaks after all, whatever it says. That dial
/// may have asked the person for something by then, so its marks stay.
#[tokio::test(start_paused = true)]
async fn a_dial_cut_by_a_silent_bridge_that_speaks_leaves_its_marks() {
    for (what, cut_after, kept) in [
        ("answers", 20 * SECOND, true),
        ("refuses", 20 * SECOND, true),
        ("answers", 3 * SECOND, false),
        ("refuses", 3 * SECOND, false),
    ] {
        let bench = Bench::new(&[("a", &["me@lab"])]);
        minutes(5).await;
        // The bridge says nothing yet, and neither does the dial beside it.
        bench.world.set("lab", Host::Dead);
        bench.clock.step((5 * MINUTE).as_millis() as i64);
        let asked = || !bench.world.checks.lock().unwrap().is_empty();
        bench.world.until(|_| asked()).await;
        bench.world.set("lab", Host::Silent);
        bench.world.until(|dials| dials.len() == 2).await;
        tokio::time::sleep(cut_after).await;
        if what == "answers" {
            let check = |state: &State| state.links["a"].check.as_ref().unwrap().number;
            let number = check(&bench.keeper.state().0);
            bench.keeper.checked("a", number, true);
            assert_eq!(bench.state_of("a"), LinkState::Connected);
        } else {
            bench.keeper.refused("a", Kind::IdentityMismatch);
            assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
        }
        tokio::time::sleep(SECOND).await;
        assert_eq!(bench.world.dials()[1].ending, Ending::Cancelled);
        let saved = bench.store.read();
        let login = saved.logins.get("me@lab");
        let marked = login.is_some_and(|login| login.dialing.is_some());
        assert_eq!(marked, kept, "{what} after {cut_after:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_unverified_workspace_is_tried_for_an_hour() {
    let bench = Bench::new(&[("a", &["me@typo"])]);
    bench.world.set("typo", Host::Dead);
    bench.world.verified.store(false, Ordering::SeqCst);
    bench.person_connects("a", &Tried::failed(Kind::NoPath));
    tokio::time::sleep(DAY).await;
    let dials = bench.world.dials();
    assert!((8..=14).contains(&dials.len()), "{}", dials.len());
    assert!(dials.last().unwrap().began < HOUR);
    assert_eq!(bench.state_of("a"), LinkState::NeedsYou);
}

#[tokio::test(start_paused = true)]
async fn an_open_sign_in_keeps_its_logins_free() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["me@lab"]), ("c", &["me@two"])]);
    for host in ["lab", "two"] {
        bench.world.set(host, Host::Dead);
    }
    minutes(30).await;
    let now = bench.keeper.state().1;
    bench
        .keeper
        .signing_in("a", &stops(&["me@lab"]), now + 15 * MINUTE);
    let before = bench.world.dials();
    minutes(14).await;
    let ids: HashSet<String> = bench.world.dials()[before.len()..]
        .iter()
        .map(|dial| dial.id.clone())
        .collect();
    assert_eq!(ids, HashSet::from(["c".to_owned()]));
    // A window left open does not hold them for ever.
    minutes(8).await;
    let after = bench.world.dials();
    assert!(after[before.len()..].iter().any(|dial| dial.id != "c"));
}

/// A workspace that is only being set up, or was never dialled here, has no route yet. Its
/// sign-in keeps the login free all the same.
#[tokio::test(start_paused = true)]
async fn a_sign_in_for_an_unknown_workspace_keeps_its_logins_free() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["me@two"])]);
    for host in ["lab", "two"] {
        bench.world.set(host, Host::Dead);
    }
    minutes(30).await;
    let now = bench.keeper.state().1;
    bench
        .keeper
        .signing_in("new", &stops(&["me@lab"]), now + 15 * MINUTE);
    let before = bench.world.count();
    minutes(14).await;
    let since: HashSet<String> = bench.world.dials()[before..]
        .iter()
        .map(|dial| dial.id.clone())
        .collect();
    assert_eq!(since, HashSet::from(["b".to_owned()]));
    bench.keeper.signed_in("new", false);
    minutes(8).await;
    let after = bench.world.dials();
    assert!(after[before..].iter().any(|dial| dial.id == "a"));
}

/// Every window reads its list again when it is told, so a try that changes nothing says nothing.
#[tokio::test(start_paused = true)]
async fn a_change_is_told_once_however_often_it_is_tried() {
    let bench = Bench::new(&[("a", &["me@lab"]), ("b", &["me@home"])]);
    let told = |id: &str| {
        let shown = bench.world.shown.lock().unwrap();
        shown.iter().filter(|shown| *shown == id).count()
    };
    bench.world.set("lab", Host::Dead);
    minutes(24 * 60).await;
    assert!(bench.world.count() > 200);
    // It is tried, the server cannot be reached, and it stays so.
    assert_eq!((bench.state_of("a"), told("a")), (LinkState::Retrying, 3));
    // It is tried, and it is up.
    assert_eq!((bench.state_of("b"), told("b")), (LinkState::Connected, 2));

    bench.world.set("lab", Host::Works);
    minutes(7).await;
    assert_eq!((bench.state_of("a"), told("a")), (LinkState::Connected, 4));
    bench.choose("a", false);
    minutes(1).await;
    assert_eq!((bench.state_of("a"), told("a")), (LinkState::Connected, 4));
    bench.keeper.dropped("a");
    minutes(1).await;
    assert_eq!((bench.state_of("a"), told("a")), (LinkState::Off, 5));
    assert_eq!(told("b"), 2);
}

/// With nothing wanted there is no timer at all.
#[tokio::test(start_paused = true)]
async fn an_idle_keeper_sets_no_timer() {
    let bench = Bench::new(&[("a", &["me@lab"])]);
    tokio::time::sleep(SECOND).await;
    assert_eq!(bench.state_of("a"), LinkState::Connected);
    assert!(bench.keeper.turn().await.is_some());
    bench.choose("a", false);
    bench.keeper.take_over("a");
    assert_eq!(bench.keeper.turn().await, None);
}

#[test]
fn what_ssh_said_decides_the_kind() {
    let failure = |kind, code: &str, status: &str, detail: &str| {
        let failure = SshFailure {
            kind,
            code: code.into(),
            status: status.into(),
            description: String::new(),
            detail: Some(detail.into()),
            host: Some("[gate]:2222".into()),
            outcome_unknown: false,
        };
        anyhow::Error::new(failure).context("connecting")
    };
    let other = SshFailureKind::Other;
    let kind = |error: &anyhow::Error, passed| Tried::from_error(error, passed, 2).result;
    let cut = failure(other, "ssh_eof", "exit_255", "Connection to lab closed.");
    assert_eq!(kind(&cut, 2), Err(Kind::NoPath));
    assert_eq!(kind(&cut, 1), Err(Kind::ClosedEarly));
    let silent = failure(other, "ssh_timeout", "running", "");
    assert_eq!(kind(&silent, 2), Err(Kind::Silent));
    for (error, expected) in [
        (
            failure(other, "ssh_response_id_mismatch", "running", ""),
            Kind::AccountFull,
        ),
        (
            failure(other, "ssh_eof", "exit_1", "Error: quota_exceeded: 8 open"),
            Kind::AccountFull,
        ),
        (
            failure(other, "ssh_eof", "exit_1", "Error: identity_mismatch: UID"),
            Kind::IdentityMismatch,
        ),
        (
            failure(other, "ssh_eof", "exit_1", "Error: something"),
            Kind::BridgeFailed,
        ),
        (
            failure(SshFailureKind::Unreachable, "ssh_eof", "exit_255", ""),
            Kind::NoPath,
        ),
        (
            failure(SshFailureKind::WorkspaceDeleted, "ssh_eof", "exit_1", ""),
            Kind::Ended(Ended::WorkspaceDeleted),
        ),
        (
            anyhow::anyhow!("Crew SSH configuration preflight timed out"),
            Kind::Local,
        ),
    ] {
        assert_eq!(kind(&error, 0), Err(expected));
    }
    let refused = failure(SshFailureKind::KeyRefused, "ssh_eof", "exit_255", "");
    let refused = Tried::from_error(&refused, 0, 2);
    assert_eq!(refused.result, Err(Kind::KeyRefused));
    assert_eq!(bare_host(&refused.named.unwrap()), "gate");
}

/// Two days at a time of random failures, events, restarts, networks and clock steps, and what no
/// server may ever see of them.
#[test]
fn no_server_sees_more_than_the_limits() {
    for seed in 0..5 {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        runtime.block_on(random_days(seed));
    }
}

/// Several on one server, some behind one jump host, and enough others to fill every place.
const WORKSPACES: [(&str, &[&str]); 20] = [
    ("a", &["me@lab"]),
    ("b", &["me@lab"]),
    ("c", &["other@lab"]),
    ("d", &["third@lab"]),
    ("e", &["me@gate", "me@inner"]),
    ("f", &["me@gate", "me@deep"]),
    ("g", &["me@one"]),
    ("h", &["me@two"]),
    ("i", &["me@three"]),
    ("j", &["me@four"]),
    ("k", &["me@five"]),
    ("l", &["me@six"]),
    ("m", &["me@seven"]),
    ("n", &["me@eight"]),
    ("o", &["me@nine"]),
    ("p", &["me@ten"]),
    ("q", &["me@eleven"]),
    ("r", &["me@twelve"]),
    ("s", &["me@thirteen"]),
    ("t", &["me@fourteen"]),
];

async fn random_days(seed: u64) {
    let mut rng = StdRng::seed_from_u64(seed);
    let memory = Arc::new(Memory::default());
    for (id, _) in WORKSPACES {
        let choice = Choice {
            wanted: true,
            ..Choice::default()
        };
        let mut saved = memory.saved.lock().unwrap();
        saved.connections.insert(id.into(), choice);
    }
    let mut bench = Bench::on(memory.clone(), &WORKSPACES, seed * 1_000);
    let mut person: Vec<(String, Duration)> = Vec::new();
    let hosts: Vec<&str> = WORKSPACES
        .iter()
        .flat_map(|(_, route)| route.iter().map(|login| host_of(login)))
        .collect();
    for _ in 0..400 {
        let (id, route) = WORKSPACES[rng.gen_range(0..WORKSPACES.len())];
        match rng.gen_range(0..20) {
            0..=5 => {
                let all = [
                    Host::Works,
                    Host::Dead,
                    Host::Closes,
                    Host::Refuses,
                    Host::Silent,
                    Host::NoBroker,
                ];
                // Now and then the same for all of them, as when a network goes away.
                let does = all[rng.gen_range(0..all.len())];
                let one = rng.gen_range(0..hosts.len());
                let every = rng.gen_bool(0.1);
                for (at, host) in hosts.iter().enumerate() {
                    if every || at == one {
                        bench.world.set(host, does);
                    }
                }
            }
            6..=8 => bench.keeper.dropped(id),
            9..=12 => {
                let by = EVENTS[rng.gen_range(0..EVENTS.len())];
                let about = match rng.gen_range(0..3) {
                    0 => About::Link(id.into()),
                    1 => About::Server(host_of(route[0]).into()),
                    _ => About::Everything,
                };
                bench.keeper.event(by, about);
            }
            13 => {
                let hours = rng.gen_range(-6.0..6.0);
                let by: f64 = hours * 3_600_000.0;
                bench.clock.step(by as i64);
            }
            14 => {
                *bench.world.local.lock().unwrap() ^= 1;
            }
            15 => {
                let broken = !memory.broken.load(Ordering::SeqCst);
                memory.broken.store(broken, Ordering::SeqCst);
            }
            16 | 17 if !memory.broken.load(Ordering::SeqCst) => {
                bench.keeper.write_records().await;
                bench.restart(rng.gen_bool(0.5)).await;
            }
            18 if !memory.broken.load(Ordering::SeqCst) => {
                bench.choose(id, false);
                bench.keeper.take_over(id);
            }
            19 if !memory.broken.load(Ordering::SeqCst) => {
                let mut tried = Tried::worked();
                tried.passed = route.len();
                bench.person_connects(id, &tried);
                bench.keeper.write_records().await;
                for login in route {
                    person.push(((*login).into(), bench.clock.passed()));
                }
            }
            _ => {}
        }
        let slow = [SignIn::None, SignIn::OwnDidNotSay, SignIn::OtherDidNotSay];
        *bench.world.sign_in.lock().unwrap() = slow[rng.gen_range(0..slow.len())];
        let wait = 10f64.powf(rng.gen_range(-1.0..3.2));
        tokio::time::sleep(Duration::from_secs_f64(wait)).await;
    }
    check(seed, &bench.world.dials(), &person);

    // And no server that answers is left behind.
    memory.broken.store(false, Ordering::SeqCst);
    *bench.world.sign_in.lock().unwrap() = SignIn::None;
    for host in hosts {
        bench.world.set(host, Host::Works);
    }
    minutes(75).await;
    for (id, _) in WORKSPACES {
        let view = bench.keeper.view(id);
        let wanted = bench.store.read().wants(id);
        let expected = match view.state {
            LinkState::NeedsYou => matches!(
                view.reason,
                Some(
                    LinkReason::SignInNeeded
                        | LinkReason::KeyRefused
                        | LinkReason::RefusedEarlier
                        | LinkReason::Stalled
                )
            ),
            LinkState::Connected => true,
            LinkState::Off => !wanted,
            _ => false,
        };
        assert!(expected, "seed {seed}: {id} is {view:?}, wanted {wanted}");
    }
}

fn check(seed: u64, dials: &[Dialled], person: &[(String, Duration)]) {
    let since_person = |login: &str, at: Duration| {
        person
            .iter()
            .filter(|(who, when)| who == login && *when <= at)
            .count()
    };
    let hosts: HashSet<&str> = dials
        .iter()
        .flat_map(|dial| dial.route.iter().map(|login| host_of(login)))
        .collect();
    let logins: HashSet<&String> = dials.iter().flat_map(|dial| &dial.route).collect();
    let at = |dial: &Dialled| format!("seed {seed}: {dial:?}");
    for dial in dials {
        assert!(dial.wanted, "{}", at(dial));
    }
    // At once: one for a server, twelve in all, four of them new.
    for dial in dials {
        let now = dial.began;
        let running: Vec<_> = dials
            .iter()
            .filter(|other| other.began <= now && now < other.ended)
            .collect();
        assert!(running.len() <= 12, "{}", at(dial));
        let young = running
            .iter()
            .filter(|other| other.began + 10 * SECOND > now);
        assert!(young.count() <= 4, "{}", at(dial));
        for host in &dial.route {
            let same = running
                .iter()
                .filter(|other| other.route.iter().any(|h| host_of(h) == host_of(host)));
            assert_eq!(same.count(), 1, "{}", at(dial));
        }
    }
    for host in hosts {
        let through = |dial: &&Dialled| dial.route.iter().any(|login| host_of(login) == host);
        let ended = |kind: Kind| -> Vec<Duration> {
            dials
                .iter()
                .filter(|dial| dial.ending == Ending::Got(Err(kind)) && host_of(&dial.at) == host)
                .map(|dial| dial.ended)
                .collect()
        };
        let closed = most_in(&ended(Kind::ClosedEarly), 10 * MINUTE);
        assert!(closed <= 3, "seed {seed}: {closed} closed by {host}");
        let refused = ended(Kind::KeyRefused);
        let most = most_in(&refused, 10 * MINUTE);
        assert!(most <= 4, "seed {seed}: {most} refused by {host} at once");
        // The person signed in there in between: what was refused before counts no longer.
        let signed_in = person.iter().filter(|(who, _)| host_of(who) == host);
        let mut signed_in: Vec<Duration> = signed_in.map(|(_, when)| *when).collect();
        signed_in.sort();
        for since in refused.chunk_by(|a, b| !signed_in.iter().any(|at| a < at && at <= b)) {
            let most = most_in(since, DAY);
            assert!(most <= 4, "seed {seed}: {most} refused by {host}");
        }
        for dial in dials.iter().filter(through) {
            let rested = refused
                .iter()
                .all(|when| dial.began < *when || dial.began >= *when + MINUTE);
            assert!(rested, "{}", at(dial));
        }
        // Counted in memory, so for each run of the service.
        let runs: HashSet<u32> = dials.iter().map(|dial| dial.service).collect();
        for run in runs {
            let early: Vec<Duration> = dials
                .iter()
                .filter(through)
                .filter(|dial| dial.service == run && EVENTS.contains(&dial.by))
                .map(|dial| dial.began)
                .collect();
            let most = most_in(&early, 10 * MINUTE);
            assert!(most <= 4, "seed {seed}: {most} event dials to {host}");
        }
    }
    for login in logins {
        let ended_there = |dial: &&Dialled| dial.at == *login;
        let refused: Vec<&Dialled> = dials
            .iter()
            .filter(ended_there)
            .filter(|dial| dial.ending == Ending::Got(Err(Kind::KeyRefused)))
            .collect();
        for (index, dial) in refused.iter().enumerate() {
            // The person signed in with it in between: what was refused before says nothing.
            let era = since_person(login, dial.ended);
            let before: Vec<_> = refused[..index]
                .iter()
                .filter(|other| since_person(login, other.ended) == era)
                .filter(|other| other.ended + DAY > dial.began)
                .collect();
            assert!(before.len() < 2, "{}", at(dial));
            if let Some(last) = before.last() {
                assert!(dial.began - last.ended >= 20 * MINUTE, "{}", at(dial));
            }
        }
        // Silences in a row, the end of the service in the middle of a dial included.
        let mut row: Vec<&Dialled> = Vec::new();
        for dial in dials.iter().filter(|dial| dial.route.contains(login)) {
            let silent = dial.at == *login && dial.ending == Ending::Got(Err(Kind::Silent));
            match dial.ending {
                Ending::Got(Ok(())) => row.clear(),
                _ if dial.disturbed => {}
                _ if silent || dial.ending == Ending::Crashed => {
                    if let Some(last) = row.last() {
                        if since_person(login, dial.ended) > since_person(login, last.ended) {
                            // One is left after the person connected.
                            row.truncate(1);
                        } else {
                            assert!(dial.began - last.began >= 10 * MINUTE, "{}", at(dial));
                        }
                    }
                    row.push(dial);
                    assert!(row.len() <= 2, "{}", at(dial));
                }
                _ => {}
            }
        }
    }
}
