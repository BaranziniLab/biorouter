//! What happens when the server is told to end (SIGTERM or SIGINT, Ctrl-C on Windows).
//!
//! A shell command runs in a process group of its own, so a signal to this program or to its
//! group never reaches the command: it has to be ended from here. A turn that runs is stopped
//! the way a Stop does it, and its chat is told that it did not finish. All of it fits well
//! inside the five seconds that clients such as Jupyter AI wait before they kill the process.

use anyhow::Result;
use biorouter::agents::stopped_turn;
use biorouter_mcp::active_work::{ActiveWorkKind, ActiveWorkRegistry};
use futures::{future::Either, FutureExt as _};
use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// How long a turn has to end its command gently before the command is killed.
const KILL_AFTER: Duration = Duration::from_secs(2);
/// How long the process waits for its turns and commands in all.
const LEAVE_AFTER: Duration = Duration::from_secs(3);
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// The signals that end this process, watched from the moment this is made.
#[cfg(unix)]
pub(crate) struct Told {
    terminate: tokio::signal::unix::Signal,
    interrupt: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Told {
    pub(crate) fn listen() -> Result<Self> {
        use tokio::signal::unix::{signal, SignalKind};
        Ok(Self {
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
        })
    }

    /// The status a shell gives a program that the signal ended.
    async fn wait(&mut self) -> i32 {
        let signal = tokio::select! {
            _ = self.terminate.recv() => libc::SIGTERM,
            _ = self.interrupt.recv() => libc::SIGINT,
        };
        128 + signal
    }

    /// Let the signals end the process again. Without this they do nothing once nobody waits
    /// for them, and a process that is slow to leave could only be killed.
    fn stop_listening(self) {
        for signal in [libc::SIGTERM, libc::SIGINT] {
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
}

#[cfg(not(unix))]
pub(crate) struct Told;

#[cfg(not(unix))]
impl Told {
    pub(crate) fn listen() -> Result<Self> {
        Ok(Self)
    }

    async fn wait(&mut self) -> i32 {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
        130
    }

    fn stop_listening(self) {}
}

/// Serve until the connection ends, or until the process is told to end. Then this ends the
/// turns and their commands and leaves the process, and does not return.
///
/// `stopping` stops every prompt, and `turns` finishes once none runs.
pub(crate) async fn serve_until_told(
    mut told: Told,
    serving: impl Future<Output = Result<()>>,
    stopping: &CancellationToken,
    turns: impl Future<Output = ()>,
) -> Result<()> {
    let mut serving = Box::pin(serving);
    let ended = signal_or_served(told.wait(), &mut serving).await;
    // Either way the process leaves now, so what stops from here on was not cancelled.
    stopped_turn::process_ends();
    let status = match ended {
        Either::Left(status) => status,
        Either::Right(served) => {
            told.stop_listening();
            return served;
        }
    };
    tracing::info!("told to end; stopping every turn and command");
    let work = biorouter_mcp::active_work::active_work();
    end_work(serving, stopping, turns, work).await;
    // Its owner is a static, so nothing else ends it (`stop_local_model_server` in the CLI).
    let sidecar = biorouter::providers::llamacpp_sidecar::global().stop();
    let _ = tokio::time::timeout(Duration::from_secs(1), sidecar).await;
    // Not a return: the runtime would wait for the thread that reads stdin, and the client may
    // keep its end open.
    std::process::exit(status)
}

/// What comes first. A signal that came together with the end of the connection counts as
/// first, because the turns and commands still have to be ended then.
async fn signal_or_served(
    signal: impl Future<Output = i32>,
    serving: impl Future<Output = Result<()>>,
) -> Either<i32, Result<()>> {
    tokio::select! {
        biased;
        status = signal => Either::Left(status),
        served = serving => Either::Right(served),
    }
}

/// Stop every turn and end every command they started. The connection is served meanwhile,
/// because a turn runs inside it and ends only while it is polled.
async fn end_work(
    serving: impl Future<Output = Result<()>>,
    stopping: &CancellationToken,
    turns: impl Future<Output = ()>,
    work: &ActiveWorkRegistry,
) {
    let started = Instant::now();
    stopping.cancel();
    let mut serving = std::pin::pin!(serving.fuse());
    let mut turns = std::pin::pin!(turns.fuse());
    let mut turns_run = true;
    let mut asked = HashSet::new();
    loop {
        let waited = started.elapsed();
        let commands_run = end_commands(work, waited >= KILL_AFTER, &mut asked)
            || biorouter_mcp::developer::stopped_jobs_still_run();
        if !(turns_run || commands_run) {
            return;
        }
        if waited >= LEAVE_AFTER {
            tracing::warn!("leaving with a turn or a command that did not end in time");
            return;
        }
        tokio::select! {
            () = &mut turns => turns_run = false,
            _ = &mut serving => {}
            () = tokio::time::sleep(LOOK_EVERY) => {}
        }
    }
}

/// Ask each running command to end, once. A turn ends its own foreground command, so that one
/// is only killed when `kill` says its time is over. Returns whether any still runs.
fn end_commands(work: &ActiveWorkRegistry, kill: bool, asked: &mut HashSet<String>) -> bool {
    let mut any = false;
    for item in work.list() {
        let ask = match item.kind {
            ActiveWorkKind::ForegroundCommand => kill,
            ActiveWorkKind::BackgroundJob
            | ActiveWorkKind::BackgroundTool
            | ActiveWorkKind::Subagent => true,
            // No program of their own: they end with this process.
            ActiveWorkKind::DetachedTurn
            | ActiveWorkKind::JobWatch
            | ActiveWorkKind::ModelCheck => continue,
        };
        any = true;
        if ask && asked.insert(item.id.clone()) {
            work.cancel(&item.id);
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A piece of work that counts how often it was asked to end and, when it `obeys`, ends.
    fn start(
        work: &Arc<ActiveWorkRegistry>,
        kind: ActiveWorkKind,
        obeys: bool,
    ) -> Arc<AtomicUsize> {
        let asked = Arc::new(AtomicUsize::new(0));
        let id = Arc::new(std::sync::OnceLock::<String>::new());
        let end = {
            let (asked, id, work) = (asked.clone(), id.clone(), Arc::downgrade(work));
            move || {
                asked.fetch_add(1, Ordering::SeqCst);
                if let (true, Some(id), Some(work)) = (obeys, id.get(), work.upgrade()) {
                    work.deregister(id);
                }
            }
        };
        let registered = work.register(kind, "work", None, None, Some(Arc::new(end)));
        id.set(registered).unwrap();
        asked
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_signals_end_the_process_again_once_nobody_waits_for_them() {
        Told::listen().unwrap().stop_listening();
        for signal in [libc::SIGTERM, libc::SIGINT] {
            let set = unsafe { libc::signal(signal, libc::SIG_DFL) };
            assert_eq!(set, libc::SIG_DFL);
        }
    }

    #[tokio::test]
    async fn a_signal_wins_over_a_connection_that_ends_with_it() {
        for _ in 0..64 {
            let signal = std::future::ready(143);
            let first = signal_or_served(signal, async { Ok(()) }).await;
            assert!(matches!(first, Either::Left(143)), "the commands run on");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn work_that_does_not_end_cannot_hold_the_process() {
        let work = Arc::new(ActiveWorkRegistry::default());
        let command = start(&work, ActiveWorkKind::ForegroundCommand, false);
        let stopping = CancellationToken::new();
        let started = Instant::now();
        end_work(pending(), &stopping, pending(), &work).await;
        assert!(stopping.is_cancelled());
        assert!(started.elapsed() < Duration::from_secs(4));
        assert_eq!(command.load(Ordering::SeqCst), 1, "killed once, at the end");
    }

    #[tokio::test(start_paused = true)]
    async fn a_background_job_is_ended_at_once_and_a_turns_command_by_its_turn() {
        let work = Arc::new(ActiveWorkRegistry::default());
        let job = start(&work, ActiveWorkKind::BackgroundJob, true);
        let command = start(&work, ActiveWorkKind::ForegroundCommand, true);
        let stopping = CancellationToken::new();
        // The turn ends its command half a second after it was stopped.
        let turn = async {
            stopping.cancelled().await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            for item in work.list() {
                work.deregister(&item.id);
            }
        };
        let started = Instant::now();
        end_work(pending(), &stopping, turn, &work).await;
        assert!(started.elapsed() < KILL_AFTER);
        assert_eq!(job.load(Ordering::SeqCst), 1);
        assert_eq!(command.load(Ordering::SeqCst), 0, "the turn ended it");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_ends_first_does_not_cut_the_wait_short() {
        let work = Arc::new(ActiveWorkRegistry::default());
        let stopping = CancellationToken::new();
        let turn = tokio::time::sleep(Duration::from_millis(500));
        let started = Instant::now();
        end_work(async { Ok(()) }, &stopping, turn, &work).await;
        assert!(started.elapsed() >= Duration::from_millis(500));
    }
}
