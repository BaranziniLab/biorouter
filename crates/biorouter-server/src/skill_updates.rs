//! The daemon's skill update schedule (`docs/extensions/skill-updates.md`).
//!
//! The engine lives in `biorouter::agents::skill_package::update`; this module
//! decides when it runs inside `biorouterd`, so the desktop app, `biorouter
//! serve` and a daemon nobody is looking at all keep BAAM skills current:
//!
//! - **At start**, the leftover repair runs at once. The first run waits for
//!   the declarations fetch the daemon already makes at start
//!   (`marketplace_declarations::spawn_refresh`), for at most 60 seconds, and
//!   starts no earlier than 30 seconds after the server is listening. It never
//!   fetches the declarations a second time.
//! - **Every 24 hours** while the daemon runs, and **one hour** after a run
//!   that had no live copy, each with a fresh `refresh()`.
//! - **While a turn runs** in this daemon, applying is deferred: the run
//!   computes states for display, then re-checks every 5 minutes for up to 2
//!   hours and leaves it for the next run if turns never stop. A run looks at
//!   the turns again before each folder it changes, so one that starts mid-run
//!   defers the rest the same way.
//!
//! Each scheduled run claims the cadence before it fetches
//! (`update::claim_scheduled_run`), so a terminal session that opens meanwhile
//! does not make the same run. This schedule keeps its own timer and is never
//! held back by such a claim.
//!
//! On-demand checks (`POST /skills/updates/check`) share the deferral when no
//! person asked, through [`defer_apply`], and the last result through
//! [`recent_report`].

use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use biorouter::agents::skill_package::update::{self, RunMode, RunReport, Turns, UpdateEnv};
use biorouter::marketplace_declarations::{self, DeclarationsLoad};

use crate::state::AppState;

/// When the schedule's steps happen. [`Timing::DAEMON`] is the real one;
/// tests shrink it.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// No run starts earlier than this after the server is listening.
    pub first_delay: Duration,
    /// The longest the first run waits for the startup declarations fetch.
    pub startup_wait: Duration,
    /// Between two runs that had a live copy.
    pub every: Duration,
    /// After a run that had no live copy.
    pub after_offline: Duration,
    /// How often a deferred apply looks at the turns again.
    pub defer_step: Duration,
    /// How long a deferred apply waits for the turns to stop.
    pub defer_limit: Duration,
}

impl Timing {
    /// The cadence and the deferral limit are the engine's, which a terminal
    /// session keeps too (`update::scheduled_run_due`).
    pub const DAEMON: Timing = Timing {
        first_delay: Duration::from_secs(30),
        startup_wait: Duration::from_secs(60),
        every: update::SCHEDULED_EVERY,
        after_offline: update::OFFLINE_RETRY,
        defer_step: Duration::from_secs(5 * 60),
        defer_limit: update::DEFER_LIMIT,
    };
}

/// A result an on-demand check may reuse instead of running again.
pub const REUSE_WITHIN: Duration = Duration::from_secs(60);

struct Recent {
    at: Instant,
    report: RunReport,
}

static RECENT: LazyLock<Mutex<Option<Recent>>> = LazyLock::new(|| Mutex::new(None));

/// One deferred apply at a time: a second unproven check while one waits
/// joins it rather than starting another.
static DEFERRING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Remember a run's result for [`recent_report`].
pub fn remember(report: &RunReport) {
    *RECENT.lock().unwrap_or_else(|p| p.into_inner()) = Some(Recent {
        at: Instant::now(),
        report: report.clone(),
    });
}

/// The last result when it is under a minute old and answers the caller: a
/// person's check reuses only a run that could act on everything, since a run
/// that only computed states (offline, or deferring for a turn) or that left
/// some for a turn is what the person is asking to get past.
pub fn recent_report(person: bool) -> Option<RunReport> {
    let recent = RECENT.lock().unwrap_or_else(|p| p.into_inner());
    let recent = recent.as_ref()?;
    let whole = recent.report.acted && !recent.report.deferred;
    (recent.at.elapsed() < REUSE_WITHIN && (whole || !person)).then(|| recent.report.clone())
}

/// The turns this daemon is running: what its own runs keep clear of. A turn in
/// another Biorouter (a terminal session of its own) is not seen here.
pub fn turns(state: &Arc<AppState>) -> Turns {
    let state = state.clone();
    Turns::new(move || state.has_active_turns())
}

/// Start the schedule. Called once, from `commands/agent.rs`, beside
/// `marketplace_declarations::spawn_refresh`.
pub fn spawn(state: Arc<AppState>) {
    tokio::spawn(async move {
        run_schedule(state, Timing::DAEMON).await;
    });
}

async fn run_schedule(state: Arc<AppState>, timing: Timing) {
    let env = UpdateEnv::biorouter();
    let repair_env = env.clone();
    if let Err(error) =
        tokio::task::spawn_blocking(move || update::repair_at_start(&repair_env)).await
    {
        tracing::warn!(%error, "the skill folder repair at start stopped");
    }
    claim_the_cadence(&env).await;
    wait_for_startup_fetch(&timing, marketplace_declarations::first_refresh_done()).await;
    // The first run reads the copy the startup fetch left: no second fetch.
    let mut load = marketplace_declarations::current_load();
    loop {
        let live = load.is_live_within(update::LIVE_WITHIN);
        scheduled_run(&state, &env, &load, &timing).await;
        tokio::time::sleep(if live {
            timing.every
        } else {
            timing.after_offline
        })
        .await;
        claim_the_cadence(&env).await;
        marketplace_declarations::refresh().await;
        load = marketplace_declarations::current_load();
    }
}

/// Say that this daemon is making the next scheduled run, so that a terminal
/// session opened meanwhile does not fetch for one of its own. This daemon
/// runs whatever the answer.
async fn claim_the_cadence(env: &UpdateEnv) {
    let env = env.clone();
    let claimed = tokio::task::spawn_blocking(move || update::claim_scheduled_run(&env)).await;
    if let Ok(Err(error)) = claimed {
        tracing::debug!(%error, "could not claim the skill update run");
    }
}

/// Wait until the startup fetch is done, for at most `startup_wait`, and in
/// any case at least `first_delay`.
pub(crate) async fn wait_for_startup_fetch(timing: &Timing, done: impl Future<Output = ()>) {
    let fetch = tokio::time::timeout(timing.startup_wait, done);
    let _ = tokio::join!(tokio::time::sleep(timing.first_delay), fetch);
}

/// One scheduled run: applies at once when no turn runs, otherwise computes
/// states now and applies once the turns stop, and the rest of it once a turn
/// that started meanwhile does. Silent on every failure but the log; a run
/// another Biorouter holds is skipped.
async fn scheduled_run(
    state: &Arc<AppState>,
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    timing: &Timing,
) {
    let live = load.is_live_within(update::LIVE_WITHIN);
    if live && state.has_active_turns() {
        log_result(
            update::check_now(
                env,
                load,
                RunMode::DISPLAY,
                None,
                Some(state.session_manager()),
            )
            .await,
        );
    }
    apply_between_turns(state, env, load, timing).await;
}

/// The applying half of a scheduled run and of a deferred check: nothing is
/// changed while a turn runs in this daemon.
async fn apply_between_turns(
    state: &Arc<AppState>,
    env: &UpdateEnv,
    load: &DeclarationsLoad,
    timing: &Timing,
) {
    let run = update::run_between_turns(
        env,
        load,
        Some(state.session_manager()),
        &turns(state),
        timing.defer_step,
        timing.defer_limit,
    )
    .await;
    let left = match &run {
        None => true,
        Some(Ok(report)) => report.deferred,
        Some(Err(_)) => false,
    };
    if left {
        tracing::info!("skill updates waited two hours for turns to finish; left for the next run");
    }
    if let Some(result) = run {
        log_result(result);
    }
}

fn log_result(result: anyhow::Result<RunReport>) {
    match result {
        Ok(report) => {
            remember(&report);
            if !report.changed.is_empty() || report.failed {
                tracing::info!(
                    changed = ?report.changed,
                    failed = report.failed,
                    source = %report.source,
                    "skill update run"
                );
            }
        }
        Err(error) if error.downcast_ref::<update::RunBusy>().is_some() => {
            tracing::debug!("another Biorouter is updating skills; this run is skipped");
        }
        Err(error) => tracing::warn!(error = %format!("{error:#}"), "skill update run failed"),
    }
}

/// An unproven on-demand check that found a turn running: apply once the
/// turns stop, in the background, exactly as the schedule would. A second
/// call while one waits does nothing more.
pub fn defer_apply(state: Arc<AppState>, load: DeclarationsLoad) {
    let Ok(guard) = DEFERRING.try_lock() else {
        return;
    };
    tokio::spawn(async move {
        let _guard = guard;
        apply_between_turns(&state, &UpdateEnv::biorouter(), &load, &Timing::DAEMON).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The schedule in milliseconds: tokio's paused clock needs `test-util`,
    /// which this crate's tests do not enable, so real time stands in.
    fn quick() -> Timing {
        Timing {
            first_delay: Duration::from_millis(300),
            startup_wait: Duration::from_millis(1500),
            every: Duration::from_secs(24 * 3600),
            after_offline: Duration::from_secs(3600),
            defer_step: Duration::from_millis(50),
            defer_limit: Duration::from_millis(600),
        }
    }

    /// At least `expected_ms`, and well short of the next step: generous on
    /// the late side, because a busy machine delays timers.
    fn about(elapsed: Duration, expected_ms: u64) -> bool {
        let ms = elapsed.as_millis() as u64;
        ms >= expected_ms && ms < expected_ms + 700
    }

    /// The first run starts at the first delay when the startup fetch is
    /// already done, when it finishes after that, and at the startup wait at
    /// the latest.
    #[tokio::test]
    async fn the_startup_run_waits_for_the_startup_fetch_and_does_not_fetch_again() {
        let timing = quick();
        let started = Instant::now();
        wait_for_startup_fetch(&timing, async {}).await;
        assert!(about(started.elapsed(), 300), "{:?}", started.elapsed());

        let started = Instant::now();
        wait_for_startup_fetch(&timing, tokio::time::sleep(Duration::from_millis(800))).await;
        assert!(about(started.elapsed(), 800), "{:?}", started.elapsed());

        let started = Instant::now();
        wait_for_startup_fetch(&timing, std::future::pending()).await;
        assert!(about(started.elapsed(), 1500), "{:?}", started.elapsed());

        // The schedule's first run reads the standing copy; only the later
        // runs call `refresh()`.
        let src = include_str!("skill_updates.rs");
        let body = crate::routes::body_of(
            src,
            "async fn run_schedule(state: Arc<AppState>, timing: Timing) {",
        );
        let first_wait = body.find("wait_for_startup_fetch(").expect("startup wait");
        let first_read = body.find("current_load()").expect("first read");
        let refresh = body.find("refresh().await").expect("later refresh");
        assert!(first_wait < first_read && first_read < refresh, "{body}");
        assert_eq!(body.matches("refresh().await").count(), 1);
        // Negative control: the extractor stopped at the end of the function.
        assert!(!body.contains("fn wait_for_startup_fetch"));
    }

    /// A deferral looks again every step and gives up at the limit.
    #[tokio::test]
    async fn a_deferred_apply_rechecks_and_gives_up_at_the_limit() {
        let timing = quick();
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = looks.clone();
        let started = Instant::now();
        let wait = |busy: Box<dyn Fn() -> bool>| {
            update::wait_until_idle(busy, timing.defer_step, timing.defer_limit)
        };
        assert!(
            wait(Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst) < 3
            }))
            .await
        );
        assert!(about(started.elapsed(), 150), "{:?}", started.elapsed());
        assert_eq!(looks.load(Ordering::SeqCst), 4);

        let started = Instant::now();
        assert!(!wait(Box::new(|| true)).await);
        assert!(about(started.elapsed(), 600), "{:?}", started.elapsed());
    }

    /// The daemon's own runs keep clear of its own turns: a turn in any chat is
    /// seen while it runs, nothing is applied under one, and once it ends the
    /// run is made. The cadence a terminal session reads is claimed before the
    /// daemon fetches, at the start and before every later fetch.
    #[tokio::test]
    async fn the_schedule_applies_between_this_daemons_turns() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let sandbox = tempfile::tempdir().unwrap();
        let _env = crate::test_sandbox::relocate_path_root(sandbox.path());
        let state = AppState::new().await.unwrap();
        let env = UpdateEnv {
            root: sandbox.path().join("skills"),
            seeded_root: sandbox.path().join("seeded"),
            state_dir: sandbox.path().join("state"),
            legacy: Default::default(),
        };
        std::fs::create_dir_all(&env.root).unwrap();
        let load = DeclarationsLoad {
            declarations: Default::default(),
            source: biorouter::marketplace::MarketplaceCatalogSource::Live,
            fetched_at: Some(std::time::SystemTime::now()),
        };
        let seen = turns(&state);
        assert!(!seen.running());

        let turn = state
            .try_begin_turn_idempotent("a-chat", tokio_util::sync::CancellationToken::new(), None)
            .unwrap_or_else(|_| panic!("the turn starts"));
        assert!(seen.running(), "a running turn is not seen");
        apply_between_turns(&state, &env, &load, &quick()).await;
        assert!(
            update::scheduled_run_due(&env),
            "a run was made under a turn"
        );
        drop(turn);
        assert!(!seen.running(), "a turn that ended is still seen");
        claim_the_cadence(&env).await;
        assert!(!update::scheduled_run_due(&env), "the run is not claimed");
        // Its own claim, or a terminal session's, never holds the daemon back.
        apply_between_turns(&state, &env, &load, &quick()).await;
        assert!(!update::scheduled_run_due_at(
            &env,
            chrono::Utc::now() + chrono::Duration::hours(23)
        ));

        // Every fetch of the schedule's comes after a claim.
        let body = crate::routes::body_of(
            include_str!("skill_updates.rs"),
            "async fn run_schedule(state: Arc<AppState>, timing: Timing) {",
        );
        let claims: Vec<usize> = body
            .match_indices("claim_the_cadence(&env).await;")
            .map(|(at, _)| at)
            .collect();
        assert_eq!(claims.len(), 2, "{body}");
        let startup = body.find("wait_for_startup_fetch(").unwrap();
        let refresh = body.find("refresh().await").unwrap();
        assert!(claims[0] < startup && startup < claims[1] && claims[1] < refresh);
    }

    /// A person's check reuses only a run that could act.
    #[test]
    fn a_recent_result_is_reused_only_when_it_answers_the_caller() {
        let display = RunReport {
            source: "live".into(),
            acted: false,
            ..RunReport::default()
        };
        remember(&display);
        assert!(recent_report(false).is_some());
        assert!(recent_report(true).is_none());
        let acted = RunReport {
            acted: true,
            ..display
        };
        remember(&acted);
        assert!(recent_report(true).is_some());
        // One a turn stopped part way is not the whole answer either.
        remember(&RunReport {
            deferred: true,
            ..acted
        });
        assert!(recent_report(false).is_some());
        assert!(recent_report(true).is_none());
        *RECENT.lock().unwrap() = None;
    }
}
