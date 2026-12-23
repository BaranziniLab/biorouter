//! A slow program a Developer server runs when it starts stops no other chat, and a slow `git`
//! holds up its own chat's start for a bounded time.
//!
//! Every Developer server runs programs when it starts: `git`, for the branch and the uncommitted
//! changes its instructions name, and `ps`, when a crashed Biorouter process left background jobs
//! to stop. There is one server for each chat and each subagent, all in one process. Run on an
//! async thread, a program that is slow (a network home folder, a very large repository, a loaded
//! computer) stopped every chat on that thread.
//!
//! The tests own `PATH`, so they have a binary of their own and take turns.

#[path = "support/path_sandbox.rs"]
mod path_sandbox;

#[path = "../../biorouter/tests/executable_support/mod.rs"]
mod executable_support;

#[cfg(unix)]
mod slow_programs {
    use std::ffi::OsString;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use biorouter_mcp::DeveloperServer;
    use rmcp::ServiceExt as _;
    use serial_test::serial;

    /// A `git` that writes down its process id, then runs for 30 seconds unless it is ended.
    /// `exec`, so the process that sleeps is the one that was started.
    const SLOW_GIT: &str = "#!/bin/sh\nprintf '%s\\n' \"$$\" > \"$0.pid\"\nexec /bin/sleep 30\n";

    /// A `ps` that prints nothing and ends when a file named `ps.end` is beside it, or after at
    /// least 30 seconds.
    const SLOW_PS: &str = "#!/bin/sh\n: > \"$0.started\"\nn=0\n\
         while [ ! -e \"$0.end\" ] && [ $n -lt 300 ]; do n=$((n+1)); /bin/sleep 0.1; done\n";

    /// Far more than a start needs on a loaded computer, and half of what the programs take.
    const SOON: Duration = Duration::from_secs(15);

    /// Puts the variable back, also when an assertion fails.
    struct Restore(&'static str, Option<OsString>);

    impl Drop for Restore {
        fn drop(&mut self) {
            match self.1.take() {
                Some(value) => std::env::set_var(self.0, value),
                None => std::env::remove_var(self.0),
            }
        }
    }

    fn set_var(name: &'static str, value: &Path) -> Restore {
        let restore = Restore(name, std::env::var_os(name));
        std::env::set_var(name, value);
        restore
    }

    /// The instructions a client reads from a Developer server that starts in `folder`.
    async fn start(folder: &Path) -> String {
        let (client_io, server_io) = tokio::io::duplex(65536);
        let server = DeveloperServer::new().with_working_dir(folder.to_path_buf());
        let serving =
            tokio::spawn(async move { server.serve(server_io).await.unwrap().waiting().await });
        let client = ().serve(client_io).await.unwrap();
        let instructions = client.peer_info().unwrap().instructions.clone().unwrap();
        client.cancel().await.unwrap();
        serving.await.unwrap().unwrap();
        instructions
    }

    /// [`start`] beside another chat on the same thread, which wakes every 10 ms. Fails when
    /// either waited for the slow program.
    async fn start_beside_another_task(folder: &Path) -> String {
        let began = Instant::now();
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        let other = tokio::spawn(async move {
            let (mut last, mut longest) = (began, Duration::ZERO);
            loop {
                let wait = tokio::time::timeout(Duration::from_millis(10), &mut stopped).await;
                longest = longest.max(last.elapsed());
                last = Instant::now();
                if wait.is_ok() {
                    return longest;
                }
            }
        });
        let instructions = start(folder).await;
        let start_took = began.elapsed();
        stop.send(()).unwrap();
        let longest_pause = other.await.unwrap();
        assert!(
            longest_pause < SOON,
            "another task on the thread stood still for {longest_pause:?}"
        );
        assert!(start_took < SOON, "the server took {start_took:?} to start");
        instructions
    }

    /// Waits until `done`, for longer than a loaded computer needs.
    async fn wait_until(what: &str, done: impl Fn() -> bool) {
        let give_up = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < give_up, "not in 20 seconds: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Whether `pid` is running, or has ended and was not collected yet.
    fn is_a_process(pid: libc::pid_t) -> bool {
        let answer = unsafe { libc::kill(pid, 0) };
        answer == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial]
    async fn a_slow_git_stops_neither_other_tasks_nor_the_start() {
        let folder = tempfile::tempdir().unwrap();
        let programs = tempfile::tempdir().unwrap();
        let _path = set_var("PATH", programs.path());

        // With no `git` at all: everything the server says but the git lines.
        let without_git = start(folder.path()).await;
        assert!(!without_git.contains("Version control ("), "{without_git}");

        let git = programs.path().join("git");
        crate::executable_support::write_executable(&git, SLOW_GIT, 0o755);
        let with_slow_git = start_beside_another_task(folder.path()).await;
        assert_eq!(
            with_slow_git, without_git,
            "only the git lines may be missing"
        );

        // A very loaded computer can have `git` ended before it wrote its id down: start again.
        let give_up = Instant::now() + Duration::from_secs(20);
        let pid = loop {
            let written = std::fs::read_to_string(programs.path().join("git.pid"));
            if let Ok(pid) = written.unwrap_or_default().trim().parse() {
                break pid;
            }
            assert!(Instant::now() < give_up, "the server never asked git");
            start(folder.path()).await;
        };
        wait_until("the slow git ended and collected", || !is_a_process(pid)).await;
    }

    #[tokio::test(flavor = "current_thread")]
    #[serial]
    async fn a_slow_look_at_a_crashed_process_s_jobs_stops_no_other_task() {
        let folder = tempfile::tempdir().unwrap();
        let programs = tempfile::tempdir().unwrap();
        let records = tempfile::tempdir().unwrap();
        // A job a Biorouter process that is gone left running.
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        let mut job = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let record = records
            .path()
            .join(format!("{}-{}.pid", gone.id(), job.id()));
        std::fs::write(&record, job.id().to_string()).unwrap();

        let ps = programs.path().join("ps");
        crate::executable_support::write_executable(&ps, SLOW_PS, 0o755);
        let _path = set_var("PATH", programs.path());
        let _records = set_var("BIOROUTER_DEVELOPER_RUN_DIR", records.path());
        start_beside_another_task(folder.path()).await;

        // `ps` ends without an answer: the record goes, and the process it named is left alone.
        let ps_started = programs.path().join("ps.started");
        wait_until("ps asked about the job", || ps_started.exists()).await;
        std::fs::write(programs.path().join("ps.end"), "").unwrap();
        wait_until("the record removed", || !record.exists()).await;
        let still_running = job.try_wait().unwrap().is_none();
        job.kill().unwrap();
        job.wait().unwrap();
        assert!(still_running, "a process nothing had identified was ended");
    }
}
