mod commands;
mod configuration;
mod error;
mod logging;
mod openapi;
mod routes;
mod state;
mod tunnel;
// `main.rs` re-declares the module tree rather than using the lib, so the bin's
// dead-code analysis walks only from `main` and does not see the accessors the
// lib's own tests use (`observer_count`, `is_closed`, `next_seq`, `session_id`).
// Same situation, same remedy, as `mod workspace` below.
#[allow(dead_code)]
mod turn_stream;
// BR-71 Task 6: the daemon compiles the turn runner, but nothing reachable from
// `main` calls it until Task 8 switches `/reply` onto it. `main.rs` re-declares
// the module tree rather than using the lib, so the bin's dead-code analysis
// walks only from `main` and would otherwise reject the whole runner. Drop this
// `allow` with the Task 8 cutover.
#[allow(dead_code)]
mod workspace;

/// `main.rs` re-declares the module tree, so `cargo test` runs a *second* copy
/// of the route tests inside the `biorouterd` binary. Sandbox it exactly like
/// the lib's copy, or that copy alone keeps writing to the real `sessions.db`.
#[cfg(test)]
mod test_sandbox;

use biorouter::config::paths::Paths;
use biorouter_mcp::{
    mcp_server_runner::{serve, McpCommand},
    AutoVisualiserRouter, ComputerControllerServer, DeveloperServer, MemoryServer,
};
use clap::{Parser, Subcommand};

// Tuned jemalloc as the global allocator for the long-running daemon (default-on
// `jemalloc` feature). Returns freed pages to the OS far more readily than the
// system allocator under the agent's per-turn allocation churn.
#[cfg(all(feature = "jemalloc", not(target_os = "windows")))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Named for the binary it is installed as: `biorouterd --version` printed
/// `biorouter-server 1.91.2`, the package's name, beside `biorouter 1.91.2` (SF-F8).
#[derive(Parser)]
#[command(name = "biorouterd", author, version, about, long_about = None)]
#[command(propagate_version = true)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Hold the install locks for the bundled desktop until its pipe closes.
    #[command(hide = true)]
    ExtensionLease {
        #[arg(long)]
        registry_id: Option<String>,
        #[arg(long)]
        declared_name: Vec<String>,
        name: String,
    },
    /// Run the agent server
    Agent {
        /// Stop when process PID is no longer this daemon's parent.
        ///
        /// `biorouter serve` passes its own pid, so a daemon it started cannot
        /// outlive it even when it is killed outright. Opt-in: the desktop app
        /// and a hand-started daemon do not pass it. Unix only.
        #[arg(long, value_name = "PID")]
        exit_with_parent: Option<u32>,
    },
    /// Run the MCP server
    Mcp {
        #[arg(value_parser = clap::value_parser!(McpCommand))]
        server: McpCommand,
    },
    /// Print the key a browser's saved cookies are encrypted with, masked with the request on
    /// standard input (BB-23).
    ///
    /// The desktop app runs this only when the person imports Chrome logins into the Biorouter
    /// Browser; the operating system asks the person before the key is read. It refuses any
    /// caller but the desktop app's main process (`biorouter::browser_key::caller`).
    #[command(hide = true)]
    BrowserKey {
        #[arg(long, value_parser = ["chrome"])]
        source: String,
    },
}

/// ⚠ **Not `#[tokio::main]`.** That macro builds a runtime with tokio's default
/// worker stack, which is `std::thread`'s 2 MiB, and a `workspace__subagent`
/// spawn polls the CHILD's `Agent::reply` inline on the PARENT's stack. Two
/// agent state machines on one 2 MiB worker overflowed it: every delegation
/// took this daemon down about 2.3 s in, and Electron does not respawn it, so
/// the app read "Backend disconnected" and never came back.
///
/// See `biorouter::execution::runtime` for the measurement and the size.
/// ⚠ The body runs on a thread this sizes, not on the main thread: `block_on`
/// drives the future on the calling thread, and Windows pins the main thread's
/// stack at 1 MiB in the executable header, where no runtime setting can reach
/// it. The CLI hit that limit outright; the daemon shares the shape, so it
/// shares the fix. See `biorouter::execution::runtime::run_on_agent_stack`.
///
/// The dictation worker (DD-4) is answered right after the libnotify step and before
/// everything else, so a worker never starts the runtime, logging or configuration.
fn main() -> anyhow::Result<()> {
    biorouter::fork_safety::complete_libnotify_init(); // before any thread; see fork_safety
    #[cfg(feature = "local-dictation")]
    biorouter_dictation::worker::run_if_invoked(); // returns only when argv[1] is not the marker
    biorouter::execution::runtime::run_on_agent_stack(|| {
        biorouter::execution::runtime::build_agent_runtime()?.block_on(async_main())
    })?
}

async fn async_main() -> anyhow::Result<()> {
    // BR-69: if this process was re-exec'd as the shell-sandbox helper (hidden
    // `__br-sandbox` marker, Linux only), apply the in-process Landlock/seccomp
    // restrictions and `execve` the target program. Never returns in that case;
    // a normal invocation falls straight through. Must run before `Cli::parse`,
    // which would otherwise reject the hidden marker as an unknown subcommand.
    biorouter_mcp::run_shell_sandbox_helper_if_invoked();
    tune_allocator();
    let cli = Cli::parse();

    match cli.command {
        Commands::ExtensionLease {
            name,
            registry_id,
            declared_name,
        } => {
            use std::io::Write;
            let lease = biorouter::extension_install::transaction::acquire_package_lease(&name)?;
            let check = || -> anyhow::Result<()> {
                for declared in &declared_name {
                    biorouter::extension_rename::check_package_target(&name, declared)?;
                }
                if let Some(registry) = registry_id.as_deref() {
                    biorouter::extension_rename::check_marketplace_identity(&name, registry)?;
                }
                Ok(())
            };
            if let Err(error) = check() {
                writeln!(
                    std::io::stdout(),
                    "{}",
                    serde_json::json!({"error": error.to_string()})
                )?;
                return Ok(());
            }
            writeln!(
                std::io::stdout(),
                "{}",
                serde_json::json!({"marker":lease.marker(),"generation":lease.generation()})
            )?;
            std::io::stdout().flush()?;
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())?;
        }
        Commands::BrowserKey { source } => {
            // No logging, configuration or network: one line of hex on stdout, or an exit code.
            let source = biorouter::browser_key::KeySource::parse(&source)
                .ok_or_else(|| anyhow::anyhow!("unknown key source"))?;
            let code = biorouter::browser_key::run(
                source,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout().lock(),
                &mut std::io::stderr().lock(),
            );
            std::process::exit(code);
        }
        Commands::Agent { exit_with_parent } => {
            // R-31: on Windows, move the app folder out of the one earlier
            // releases used, before logging creates its first directory there.
            // Only here: the daemon owns the folder for its whole life. The
            // move does not happen while any other Biorouter process is using
            // the old folder. `run` reports it once logging is up.
            biorouter_mcp::app_folder::move_for_this_process();
            commands::agent::run(exit_with_parent).await?;
            // SD-19: an update installed from the browser ends the daemon with the
            // code `biorouter serve` answers by restarting it on the new version.
            if biorouter::serve_update::updater::restart_requested() {
                std::process::exit(biorouter::serve_update::RESTART_EXIT_CODE);
            }
        }
        Commands::Mcp { server } => {
            // A child of the daemon: it resolves, and never moves.
            logging::setup_logging(Some(&format!("mcp-{}", server.name())))?;
            match server {
                McpCommand::AutoVisualiser => serve(AutoVisualiserRouter::new()).await?,
                McpCommand::ComputerController => serve(ComputerControllerServer::new()).await?,
                McpCommand::WebDocuments => serve(biorouter_mcp::WebDocumentsServer::new()).await?,
                McpCommand::Memory => serve(MemoryServer::new()).await?,
                McpCommand::Developer => {
                    let bash_env = Paths::config_dir().join(".bash_env");
                    serve(
                        DeveloperServer::new()
                            .extend_path_with_shell(true)
                            .bash_env_file(Some(bash_env)),
                    )
                    .await?
                }
            }
        }
    }

    Ok(())
}

/// Lower jemalloc's dirty/muzzy decay so freed pages return to the OS within
/// ~1s instead of being retained (jemalloc's own defaults retain aggressively).
/// Applied to all current arenas (`MALLCTL_ARENAS_ALL` = 4096) and as the
/// default for future arenas. Errors are ignored (`background_thread` is
/// unsupported on macOS). Set `BIOROUTER_DEBUG_ALLOC=1` to print applied values.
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

#[cfg(test)]
mod browser_key_tests {
    use clap::{CommandFactory, Parser};

    /// BB-23: the key helper takes exactly one known source and stays out of `--help`.
    #[test]
    fn the_key_helper_takes_a_known_source_and_is_hidden() {
        let parsed =
            super::Cli::try_parse_from(["biorouterd", "browser-key", "--source", "chrome"])
                .expect("chrome is a source");
        assert!(matches!(
            parsed.command,
            super::Commands::BrowserKey { ref source } if source == "chrome"
        ));
        assert!(
            super::Cli::try_parse_from(["biorouterd", "browser-key", "--source", "brave"]).is_err()
        );
        assert!(super::Cli::try_parse_from(["biorouterd", "browser-key"]).is_err());
        let help = super::Cli::command().render_help().to_string();
        assert!(!help.contains("browser-key"), "{help}");
    }
}

#[cfg(test)]
mod version_tests {
    use clap::CommandFactory;

    /// SF-F8: the daemon names itself as it is installed, not by its package's name.
    #[test]
    fn the_version_names_the_installed_binary() {
        assert_eq!(
            super::Cli::command().render_version(),
            format!("biorouterd {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
}
