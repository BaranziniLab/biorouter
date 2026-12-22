use biorouter::agents::turn_abort::{exit as abort_exit, TurnFailed};
use biorouter_cli::cli::{cli, read_command_line};
use biorouter_cli::commands::needs_terminal::{self, NeedsTerminal};
use biorouter_cli::commands::run_report::{self, DeliverablesMissing, StoreIncomplete};
use biorouter_cli::commands::supervision_stop::{self, SupervisionStopped};
use std::process::ExitCode;

// Tuned jemalloc as the global allocator (default-on `jemalloc` feature). The
// long-running CLI/TUI churns conversation buffers per turn; jemalloc returns
// freed pages to the OS far more readily than the system allocator's retained
// arenas.
#[cfg(all(feature = "jemalloc", not(target_os = "windows")))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// ⚠ Not `#[tokio::main]`: the CLI hosts agent turns too, and a subagent spawn
/// polls the child's reply on the parent's stack. See
/// `biorouter::execution::runtime`.
///
/// ⚠ And not run on the main thread either. `block_on` drives the future on the
/// *calling* thread, and Windows pins the main thread's stack at 1 MiB in the
/// executable header — too small for `async_main`'s future alone, so every
/// `biorouter.exe` invocation (`--version` included) died with "thread 'main'
/// has overflowed its stack". `run_on_agent_stack` gives the body the same
/// 16 MiB the runtime's workers get.
///
/// The dictation worker (DD-4) is answered right after the libnotify step and before
/// everything else, so a worker never starts the runtime, logging or configuration. The
/// terminal's microphone child (`capture`, DD-5) is answered before both: only this binary
/// links it, and `biorouterd`'s `run_if_invoked` answers the role with exit 2 (P-10). It
/// reads only argv when the role is not asked, starting no thread and forking nothing, so
/// every process that goes on still makes the libnotify call before any thread exists; and
/// the worker entry stays the statement right after that call, as `worker_entry_runs_first`
/// in the leaf crate pins.
fn main() -> ExitCode {
    #[cfg(feature = "dictation")]
    biorouter_dictation_capture::run_if_invoked(); // only the capture role; returns otherwise
    biorouter::fork_safety::complete_libnotify_init(); // before any thread; see fork_safety
    #[cfg(feature = "local-dictation")]
    biorouter_dictation::worker::run_if_invoked(); // returns only when argv[1] is not the marker
    biorouter::figure_worker::run_if_invoked(); // the plot dry run's worker (generic-plot.md 9.3)
    biorouter::figure_worker::install_runner(); // so a plot is dry-run in that worker, never here
    biorouter::execution::runtime::run_on_agent_stack(|| {
        biorouter::execution::runtime::build_agent_runtime()
            .expect("build the agent runtime")
            .block_on(async_main())
    })
    .expect("spawn the sized host thread")
}

async fn async_main() -> ExitCode {
    // BR-69: if this process was re-exec'd as the shell-sandbox helper (hidden
    // `__br-sandbox` marker, Linux only), apply the in-process Landlock/seccomp
    // restrictions and `execve` the target program. Never returns in that case;
    // a normal invocation falls straight through. Must run before any real work.
    biorouter_mcp::run_shell_sandbox_helper_if_invoked();
    // Before logging and the privacy loads below, every one of which writes: `--help`,
    // `--version` and a usage mistake are answered here, and touch nothing on disk (SF-F8).
    let command_line = read_command_line();
    tune_allocator();
    // R-31: the command line tool never moves the Windows app folder out of
    // the one earlier releases used; the daemon does, as it starts. While this
    // process uses that folder it holds its lock (`platform_dirs`), so no
    // move happens under the paths it freezes here and below.
    if let Err(e) = biorouter_cli::logging::setup_logging(command_line.log_name(), None) {
        eprintln!("Warning: Failed to initialize logging: {}", e);
    }

    // Issue #56 Task 30. The CLI is a SECOND host of the same agent library, and
    // it loaded this switch nowhere: a user who turned privacy tiers off in
    // Settings got every gate still enforcing in the terminal, because the
    // fail-safe default is ON and nothing here ever read their config.
    //
    // That direction is safe, which is why it was invisible — but DR-15's
    // promise is "nothing will be impacted", not "nothing except the CLI", and a
    // control that silently applies where the user cannot see they turned it off
    // is worse than one that does not exist. Refusals here name Settings >
    // Privacy, which they had already visited.
    //
    // ⚠ NOT a third writer of the atomic. `load_privacy_tiers_from_config` is
    // the same one function `biorouterd` calls; `set_privacy_tiers_enabled` is
    // still spoken in exactly two places tree-wide, which is what Task 30's
    // Step 5 (2) counts.
    //
    // Before `cli()`, so no subcommand can run a turn against the default when
    // the user turned the feature off — and after logging, so a config failure
    // is reported rather than swallowed.
    biorouter::privacy::load_privacy_tiers_from_config();
    // Issue #56 Task 52 (DR-27). Beside the master switch's load rather than
    // anywhere else, because the omission this pair guards against is a host
    // that loads ONE of them: the CLI already skipped the master switch for a
    // whole round, and the direction it failed in was safe enough to be
    // invisible. `strict` failing quietly back to `standard` would be the same
    // kind of silence.
    biorouter::privacy::load_mixing_policy_from_record();
    // A configuration write drops the stored model check result of every
    // target that reads the key (`biorouter configure`, `models set`, ...).
    biorouter::model_setup::observe_config_writes();
    // Lead/worker mode is retired: carry an old setup onto the chat model and
    // the default worker model before any subcommand reads the default
    // provider. The daemon does the same as it starts; whichever runs first
    // moves it, and the other finds nothing left to move.
    biorouter::config::retired_lead_worker::migrate_on_start();

    let result = cli(command_line).await;
    stop_local_model_server().await;
    match result {
        Ok(()) => ExitCode::from(abort_exit::OK),
        Err(e) => {
            // A command that needs a person at a terminal and was run without
            // one declined to start; nothing failed. Its sentence says what to
            // run instead, so it is printed alone, and it exits 2 — the usage
            // error status — rather than the generic 1 (QA-D F9).
            if let Some(refusal) = e.downcast_ref::<NeedsTerminal>() {
                eprintln!("{refusal}");
                return ExitCode::from(needs_terminal::EXIT_CODE);
            }
            // A run its chat's supervision stopped (a monitor) or holds (a
            // gate, a blocked phase) did not fail either: its one line says
            // what stopped it and how to carry on, and it exits 3 (H-6).
            if let Some(stopped) = e.downcast_ref::<SupervisionStopped>() {
                eprintln!("{stopped}");
                return ExitCode::from(supervision_stop::EXIT_CODE);
            }
            // A run told to leave files behind (`--require-file`) that ended
            // without them (#535): one line naming them, exit 4.
            if let Some(missing) = e.downcast_ref::<DeliverablesMissing>() {
                eprintln!("{missing}");
                return ExitCode::from(run_report::DELIVERABLES_EXIT_CODE);
            }
            // A run that finished while its session store could not save
            // every row (#549): one line saying so, exit 5.
            if let Some(incomplete) = e.downcast_ref::<StoreIncomplete>() {
                eprintln!("{incomplete}");
                return ExitCode::from(run_report::STORE_INCOMPLETE_EXIT_CODE);
            }
            eprintln!("Error: {e:?}");
            // A turn that ran but did not complete its work gets its own exit
            // code, so a caller can tell "the provider rejected our key" (75)
            // from "the agent ran and disagreed with you" (0) — which is what a
            // 403 used to look like. Everything else keeps the historical rc 1.
            match e.downcast_ref::<TurnFailed>() {
                Some(failed) => ExitCode::from(failed.exit_code()),
                None => ExitCode::from(abort_exit::GENERIC),
            }
        }
    }
}

/// Stop the Llama Server this run started, if it started one (PROV-F11).
///
/// Its owner is a static, and statics never drop, so the child's `kill_on_drop` never fires at
/// exit: `biorouter run --provider llamacpp` left a llama-server holding 4 to 6.5 GB behind,
/// reaped only by the next local-model start under the same data root. `biorouterd` stops it
/// the same way on its way out. Every return from a command passes here, a turn stopped with
/// Ctrl-C included; a terminal's Ctrl-C at any other moment reaches the server too, as it runs
/// in the same process group; and a kill is left to the pidfile the server's start wrote.
async fn stop_local_model_server() {
    let stop = biorouter::providers::llamacpp_sidecar::global().stop();
    if tokio::time::timeout(std::time::Duration::from_secs(5), stop)
        .await
        .is_err()
    {
        eprintln!(
            "Warning: Llama Server did not stop in time; the next local model start stops it."
        );
    }
}

/// Lower jemalloc's dirty/muzzy decay so freed pages return to the OS within
/// ~1s instead of being retained (jemalloc's own defaults — `muzzy_decay_ms:0`,
/// `retain:true` — retain aggressively). Applied to all current arenas
/// (`MALLCTL_ARENAS_ALL` = 4096) and as the default for future arenas. Errors
/// are ignored (`background_thread` is unsupported on macOS). Set
/// `BIOROUTER_DEBUG_ALLOC=1` to print the applied values.
#[cfg(all(feature = "jemalloc", not(target_os = "windows")))]
fn tune_allocator() {
    use tikv_jemalloc_ctl::raw;
    unsafe {
        let _ = raw::write(b"arena.4096.dirty_decay_ms\0", 1000_isize);
        let _ = raw::write(b"arena.4096.muzzy_decay_ms\0", 1000_isize);
        let _ = raw::write(b"arenas.dirty_decay_ms\0", 1000_isize);
        let _ = raw::write(b"arenas.muzzy_decay_ms\0", 1000_isize);
        let _ = raw::write(b"background_thread\0", true);
        if std::env::var_os("BIOROUTER_DEBUG_ALLOC").is_some() {
            let d: isize = raw::read(b"arenas.dirty_decay_ms\0").unwrap_or(-1);
            let m: isize = raw::read(b"arenas.muzzy_decay_ms\0").unwrap_or(-1);
            eprintln!("[alloc] jemalloc active; dirty_decay_ms={d} muzzy_decay_ms={m}");
        }
    }
}

#[cfg(not(all(feature = "jemalloc", not(target_os = "windows"))))]
fn tune_allocator() {}
