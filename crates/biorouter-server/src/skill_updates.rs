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
//!   hours and leaves it for the next run if turns never stop.
//!
//! On-demand checks (`POST /skills/updates/check`) share the deferral when no
//! person asked, through [`defer_apply`], and the last result through
//! [`recent_report`].

use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use biorouter::agents::skill_package::update::{self, RunMode, RunReport, UpdateEnv};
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
    pub const DAEMON: Timing = Timing {
        first_delay: Duration::from_secs(30),
        startup_wait: Duration::from_secs(60),
        every: Duration::from_secs(24 * 3600),
        after_offline: Duration::from_secs(3600),
        defer_step: Duration::from_secs(5 * 60),
        defer_limit: Duration::from_secs(2 * 3600),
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
/// person's check reuses only a run that could act, since a run that only
/// computed states (offline, or deferring for a turn) is what the person is
/// asking to get past.
pub fn recent_report(person: bool) -> Option<RunReport> {
    let recent = RECENT.lock().unwrap_or_else(|p| p.into_inner());
    let recent = recent.as_ref()?;
    (recent.at.elapsed() < REUSE_WITHIN && (recent.report.acted || !person))
        .then(|| recent.report.clone())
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
        marketplace_declarations::refresh().await;
        load = marketplace_declarations::current_load();
    }
}

/// Wait until the startup fetch is done, for at most `startup_wait`, and in
/// any case at least `first_delay`.
pub(crate) async fn wait_for_startup_fetch(timing: &Timing, done: impl Future<Output = ()>) {
    let fetch = tokio::time::timeout(timing.startup_wait, done);
    let _ = tokio::join!(tokio::time::sleep(timing.first_delay), fetch);
}

/// Wait until `busy` answers false, looking every `defer_step` for up to
/// `defer_limit`. Returns whether it became idle.
pub(crate) async fn wait_until_idle(busy: impl Fn() -> bool, timing: &Timing) -> bool {
    let started = tokio::time::Instant::now();
    while busy() {
        if started.elapsed() >= timing.defer_limit {
            return false;
        }
        tokio::time::sleep(timing.defer_step).await;
    }
    true
}

/// One scheduled run: applies at once when no turn runs, otherwise computes
/// states now and applies once the turns stop. Silent on every failure but
/// the log; a run another Biorouter holds is skipped.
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
        let state_for_wait = state.clone();
        if !wait_until_idle(move || state_for_wait.has_active_turns(), timing).await {
            tracing::info!(
                "skill updates waited two hours for turns to finish; left for the next run"
            );
            return;
        }
    }
    log_result(
        update::check_now(
            env,
            load,
            RunMode::SCHEDULED,
            None,
            Some(state.session_manager()),
        )
        .await,
    );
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
        let probe = state.clone();
        if !wait_until_idle(move || probe.has_active_turns(), &Timing::DAEMON).await {
            return;
        }
        let env = UpdateEnv::biorouter();
        log_result(
            update::check_now(
                &env,
                &load,
                RunMode::SCHEDULED,
                None,
                Some(state.session_manager()),
            )
            .await,
        );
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
        let idle =
            wait_until_idle(move || counted.fetch_add(1, Ordering::SeqCst) < 3, &timing).await;
        assert!(idle);
        assert!(about(started.elapsed(), 150), "{:?}", started.elapsed());
        assert_eq!(looks.load(Ordering::SeqCst), 4);

        let started = Instant::now();
        assert!(!wait_until_idle(|| true, &timing).await);
        assert!(about(started.elapsed(), 600), "{:?}", started.elapsed());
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
        *RECENT.lock().unwrap() = None;
    }
}
