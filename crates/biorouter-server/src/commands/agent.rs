use crate::configuration;
use crate::state;
use anyhow::Result;
use axum::middleware;
use biorouter_server::auth::check_token;
use http::HeaderValue;
use tokio_util::sync::CancellationToken;
use tower_http::compression::{
    predicate::{DefaultPredicate, NotForContentType, Predicate},
    CompressionLayer,
};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tracing::info;

/// How often a daemon started with `--exit-with-parent` checks that the process
/// that launched it is still there.
#[cfg(unix)]
const PARENT_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// How long an orphaned daemon gives its own graceful shutdown before it exits
/// regardless.
///
/// Only the orphan has a deadline. Everywhere else, whoever sent the signal is
/// still there to escalate if the daemon does not finish — `biorouter serve`
/// does, after a grace of the same length. An orphan has nobody left to, and
/// a graceful shutdown waits for open connections to finish: a browser tab that
/// outlived `serve` holds some that never do.
#[cfg(unix)]
const ORPHAN_EXIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

// Graceful shutdown signal
#[cfg(unix)]
async fn shutdown_signal(orphaned: CancellationToken) {
    use tokio::signal::unix::{signal, SignalKind};

    let mut sigint = signal(SignalKind::interrupt()).expect("failed to install SIGINT handler");
    let mut sigterm = signal(SignalKind::terminate()).expect("failed to install SIGTERM handler");

    tokio::select! {
        _ = sigint.recv() => {},
        _ = sigterm.recv() => {},
        _ = orphaned.cancelled() => {},
    }
}

#[cfg(not(unix))]
async fn shutdown_signal(orphaned: CancellationToken) {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = orphaned.cancelled() => {},
    }
}

/// Resolve once process `expected` is no longer this process's parent.
///
/// Compared with the pid the launcher named, not with 1. An orphan is
/// re-parented to the nearest *subreaper*, and that is init only when there is
/// no other: under `systemd --user`, beneath a container's init shim, or below
/// anything that set `PR_SET_CHILD_SUBREAPER`, `getppid() == 1` is never true
/// and the daemon would outlive its launcher indefinitely. Nor can the daemon
/// read its parent's pid for itself at startup, because a launcher that died
/// before that read would be recorded as the subreaper that inherited it.
#[cfg(unix)]
async fn until_orphaned(expected: u32) {
    let mut tick = tokio::time::interval(PARENT_POLL);
    loop {
        tick.tick().await;
        if std::os::unix::process::parent_id() != expected {
            return;
        }
    }
}

/// Cancel the returned token once the launcher named by `--exit-with-parent`
/// has gone, and make sure this process follows it.
///
/// This is the second layer of `biorouter serve`'s supervision. The first is
/// `serve` itself stopping its daemon on every way it can exit; this covers
/// the ways it cannot run any code at all — SIGKILL, a crash. Started before
/// anything slow, so a daemon whose launcher is already gone does not finish
/// a startup nobody will use.
#[cfg(unix)]
fn watch_parent(expected: u32) -> CancellationToken {
    let orphaned = CancellationToken::new();
    let token = orphaned.clone();
    tokio::spawn(async move {
        until_orphaned(expected).await;
        // Armed before the graceful shutdown begins, and on a plain OS thread
        // rather than a task: what it guards against includes the runtime
        // itself never finishing — a drain parked on a connection that will not
        // close, or a runtime drop waiting on a blocking task.
        std::thread::spawn(|| {
            std::thread::sleep(ORPHAN_EXIT_DEADLINE);
            std::process::exit(1);
        });
        token.cancel();
        tracing::warn!(
            "the process that started this daemon (pid {expected}) is gone; shutting down, \
             and exiting regardless in {}s",
            ORPHAN_EXIT_DEADLINE.as_secs()
        );
    });
    orphaned
}

#[cfg(not(unix))]
fn watch_parent(expected: u32) -> CancellationToken {
    tracing::warn!(
        "--exit-with-parent {expected} is not supported on this platform; this daemon will \
         not watch its parent"
    );
    CancellationToken::new()
}

/// Why this daemon came up holding no user-action digest.
///
/// Four causes, kept apart because they mean very different things and only one
/// [`read_user_action_digest`] returns is a *mistake*. Before SD-11 they were one
/// `None`, which was survivable while a keyless daemon simply refused every
/// control that needed the proof: the failure was loud at the first click. Now
/// three of the four turn-control routes fall back to the reach gate there
/// (`routes::reply::authorize_turn_control`), so a desktop launcher that misses
/// the 2 s window comes up **quietly** weaker than the one the user installed
/// rather than visibly broken. Naming the cause is what keeps that from being a
/// silent degradation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoUserActionKey {
    /// stdin is a terminal: a person started this daemon at a prompt
    /// (`just run-server`, `biorouterd agent` by hand). Expected.
    HandStarted,
    /// stdin closed with nothing on it. `biorouter serve` spawns its daemon with
    /// `Stdio::null()` precisely so that this happens (SD-7). Expected.
    NoneOffered,
    /// ⚠ A writer held the pipe open and put no digest on it inside the bound.
    /// Nothing Biorouter ships does that on purpose, so this is the arm that
    /// means a launcher is broken or the machine was too loaded to make the
    /// window — the one case where a keyless daemon is an accident.
    TimedOut,
    /// ⚠ A line arrived and was not 32 bytes of hex. Also a launcher fault.
    Malformed,
}

impl NoUserActionKey {
    /// One sentence saying what happened and, always, what it costs.
    ///
    /// Every arm names **both** consequences, because a reader who has just
    /// learnt their daemon is keyless needs to know what that daemon now does
    /// differently, not only what it refuses. `unit_tests` below asserts it of
    /// each arm rather than leaving it to whoever edits one of them.
    fn warning(self) -> String {
        let cause = match self {
            Self::HandStarted => {
                "no user-action key: stdin is a terminal, so this daemon was started by hand"
            }
            Self::NoneOffered => {
                "no user-action key: stdin closed without one, which is how `biorouter serve` \
                 starts its daemon"
            }
            Self::TimedOut => {
                "no user-action key: something held stdin open and wrote no digest within 2s. \
                 If this is the desktop application's daemon, its launcher FAILED to hand the \
                 key over and this daemon is weaker than the one you installed — restart it"
            }
            Self::Malformed => {
                "no user-action key: the line on stdin was not a 32-byte hex digest. If this is \
                 the desktop application's daemon, its launcher is broken — restart it"
            }
        };
        format!(
            "{cause}. This daemon cannot verify that a request came from the person at the \
             keyboard, so it will refuse every request that raises a session's privacy \
             capability, including one made by that person; and Stop, Stop-and-Send and the \
             continuation routes answer to the reach gate instead of to the proof (serve \
             decision SD-11), which admits any caller holding the daemon secret to the chats \
             that gate admits. Mid-turn steering stays refused."
        )
    }
}

/// The digest, or why there is none, from the line stdin produced — `None` for a
/// read that did not finish inside the bound.
///
/// Split out from the I/O so the mapping is testable: the whole point of the
/// four arms is that they are told apart, and a classification that lives inside
/// an `async fn` reading real stdin is one nothing can check.
#[cfg(test)]
fn classify_digest_line(line: Option<String>) -> Result<[u8; 32], NoUserActionKey> {
    classify_launch_digest_line(line).map(|(_, digest)| digest)
}

fn classify_launch_digest_line(line: Option<String>) -> Result<(bool, [u8; 32]), NoUserActionKey> {
    let Some(line) = line else {
        return Err(NoUserActionKey::TimedOut);
    };
    let line = line.trim();
    if line.is_empty() {
        return Err(NoUserActionKey::NoneOffered);
    }
    let (computer_use_only, line) = match line.strip_prefix("computer-use:") {
        Some(digest) => (true, digest),
        None => (false, line),
    };
    let bytes = hex::decode(line).map_err(|_| NoUserActionKey::Malformed)?;
    let digest = <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| NoUserActionKey::Malformed)?;
    Ok((computer_use_only, digest))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct LaunchActionDigests {
    user: Option<[u8; 32]>,
    computer_use: Option<[u8; 32]>,
    folder_access: Option<[u8; 32]>,
}

fn classify_launch_digests(line: Option<String>) -> Result<LaunchActionDigests, NoUserActionKey> {
    let Some(line) = line else {
        return Err(NoUserActionKey::TimedOut);
    };
    if let Some(scoped) = line.trim().strip_prefix("scoped-v1:") {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct ScopedDigests {
            computer_use: Option<String>,
            folder_access: Option<String>,
        }
        let scoped: ScopedDigests =
            serde_json::from_str(scoped).map_err(|_| NoUserActionKey::Malformed)?;
        let decode = |value: Option<String>| -> Result<Option<[u8; 32]>, NoUserActionKey> {
            value
                .map(|value| {
                    let bytes = hex::decode(value).map_err(|_| NoUserActionKey::Malformed)?;
                    <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| NoUserActionKey::Malformed)
                })
                .transpose()
        };
        let digests = LaunchActionDigests {
            user: None,
            computer_use: decode(scoped.computer_use)?,
            folder_access: decode(scoped.folder_access)?,
        };
        if digests.computer_use.is_none() && digests.folder_access.is_none() {
            return Err(NoUserActionKey::Malformed);
        }
        Ok(digests)
    } else {
        let (computer_use, digest) = classify_launch_digest_line(Some(line))?;
        Ok(if computer_use {
            LaunchActionDigests {
                computer_use: Some(digest),
                ..Default::default()
            }
        } else {
            LaunchActionDigests {
                user: Some(digest),
                ..Default::default()
            }
        })
    }
}

/// Read the launcher's SHA-256 user-action digest off stdin, as one hex line
/// (issue #56, DR-16).
///
/// The pipe is at EOF once this returns, so every process the daemon later
/// spawns inherits an fd 0 that carries nothing: the digest is not re-readable
/// by a child, and the raw key was never there to begin with.
///
/// It must **never block a hand-started daemon**, so it is guarded twice.
///
/// ⚠ The 2 s bound is unchanged. It is not raised here because nothing measured
/// says the desktop launcher misses it; what changed is that missing it is now
/// *reported* rather than folded into the three expected ways of holding no key.
async fn read_user_action_digest() -> Result<LaunchActionDigests, NoUserActionKey> {
    use std::io::IsTerminal;
    // (1) A terminal is a human at a prompt, not a launcher with a key. Reading
    //     it would hang `just run-server` forever waiting for a line.
    if std::io::stdin().is_terminal() {
        return Err(NoUserActionKey::HandStarted);
    }
    // (2) And a pipe whose writer never closes would hang just as hard, so the
    //     read is bounded. 2s is far longer than a local `write` + `end`.
    //
    //     On a PLAIN OS THREAD rather than `spawn_blocking`, because a blocking
    //     read cannot be cancelled: on the timeout path the reader stays parked
    //     in `read_line`, holding `stdin().lock()`, for the life of the process.
    //     A tokio runtime waits for started blocking tasks when it drops, so a
    //     launcher that opens the pipe and never closes it would convert this
    //     bound from a 2s delay at startup into a hang at SHUTDOWN — the exact
    //     case this guard exists for. A detached thread is not the runtime's to
    //     wait on.
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut line)
            .ok()
            .map(|_| line);
        // The receiver is gone on the timeout path; nothing to report to.
        let _ = tx.send(read);
    });
    // A timeout, a dropped sender and a failed `read_line` are all "no line
    // arrived inside the bound", which is the one arm that means a launcher
    // wrote nothing it promised.
    let line = tokio::time::timeout(std::time::Duration::from_secs(2), rx)
        .await
        .ok()
        .and_then(Result::ok)
        .flatten();
    classify_launch_digests(line)
}

/// Read the launcher's proof-of-user digest, say what holding none costs, and
/// pin the launch configuration (SD-12).
///
/// Split out of [`run`] so the block's two decisions — the LEVEL of the report
/// and the launch-state pin — stay beside the read they both depend on, and so
/// `run` stays under `clippy::too_many_lines`. The pin must still land before
/// `AppState::new()` and before any route is mounted; the one call site is
/// where the inline block was.
async fn install_user_action_proof() -> Option<[u8; 32]> {
    // SD-12, Finding 3. Holding no key is TWO situations wearing one name: a
    // deployment where no proof can ever exist, and a launcher that meant to
    // send one and did not. The launcher says which (`launch::USER_ACTION_EXPECTED_ENV`),
    // and the difference decides both what is logged here and — in
    // `routes::agent::new_chat_bind_decision` — whether SD-12's exemption applies
    // at all. A desktop daemon that lost its key is a fault to repair, not a
    // headless deployment, so it keeps the refusal.
    let launcher_declared_a_key =
        biorouter_server::launch::launcher_declared_a_user_action_key_in_env();
    let digest = match read_user_action_digest().await {
        Ok(digests) => {
            biorouter_server::auth::install_computer_use_action_digest(digests.computer_use);
            biorouter_server::auth::install_folder_access_action_digest(digests.folder_access);
            digests.user
        }
        Err(reason) => {
            // ⚠ One line, and it names every consequence. `reason.warning()`
            // carries SD-11's — before SD-11 a keyless desktop daemon announced
            // itself at the first click, because Stop answered 403; now Stop
            // works there, so the misconfiguration is silent unless this says
            // so — and SD-12's new-chat sentence is appended. The LEVEL is the
            // launcher's declaration: a deployment that can hold no key is a
            // warning, a launcher that dropped one is an error.
            if launcher_declared_a_key {
                tracing::error!(
                    "{} This daemon's launcher declared it would send a key ({}=set), so this is \
                     a fault and not a deployment: a new chat on a private model will be refused \
                     rather than started (SD-12). The key was either never generated or the \
                     bounded 2s stdin read timed out. Quit and reopen Biorouter.",
                    reason.warning(),
                    biorouter_server::launch::USER_ACTION_EXPECTED_ENV
                );
            } else {
                tracing::warn!(
                    "{} A new chat still starts on the provider this daemon was LAUNCHED with, \
                     and is refused if that configuration has changed since (SD-12).",
                    reason.warning()
                );
            }
            None
        }
    };
    // SD-12: pin the operator's declaration. Before `AppState::new()` and before
    // any route is mounted, so no request is ever served against an unrecorded
    // launch state, and so the sample predates anything this process could write
    // to `config.yaml` itself.
    // SD-16 rides the same pin: the operator's opt-in to public decision models
    // on a keyless daemon is read here, once, and never again.
    biorouter_server::launch::record_launch_state_with(
        launcher_declared_a_key,
        biorouter_server::launch::operator_allowed_public_decision_models_in_env(),
    );
    // SD-8 for Biorouter Copilot: with neither the person's key nor a `serve
    // --computer-use-approval` passphrase, no answer to its card can land, so the
    // model is not offered it and a direct call is refused before a card is raised.
    biorouter::security::computer_use::set_consent_available(
        biorouter_server::auth::computer_use_approval_possible(digest.is_some()),
    );
    digest
}

/// The tier SD-1 pins for every session a serve daemon runs: the DECLARED tier
/// of the provider the operator configured. Lead/worker mode, which reduced it
/// with `least` over a lead provider, is retired, and its setup was carried
/// onto `BIOROUTER_PROVIDER` at the top of [`run`]; a subagent's default worker
/// model never changes a chat's tier, so it is not folded in either.
///
/// Read ONCE, at launch. The operator made this choice at the terminal before
/// anyone opened a tab (SD-1), and `config.yaml` is agent-writable (DR-17), so a
/// value re-read per request would be one a model could raise by editing a file.
/// Unconfigured, and a name this install does not publish, both read Public —
/// the fail-safe side, and the reach this interface had for every private chat
/// before it had any.
async fn served_operator_capability() -> biorouter::privacy::ProviderTier {
    use biorouter::privacy::ProviderTier;
    use biorouter::workflow::privacy::declared_provider_tier;
    let config = biorouter::config::Config::global();
    let Ok(provider) = config.get_biorouter_provider() else {
        return ProviderTier::Public;
    };
    declared_provider_tier(&provider).await
}

fn response_compression() -> CompressionLayer<impl Predicate> {
    // Keep event streams uncompressed so clients receive each frame promptly.
    // The default predicate already excludes SSE; Crew uses NDJSON.
    CompressionLayer::new().compress_when(
        DefaultPredicate::new().and(NotForContentType::const_new("application/x-ndjson")),
    )
}

/// The address a reverse proxy serves this daemon's interface at, as its launcher declared it in
/// `BIOROUTER_PUBLIC_URL`, checked and logged; `None` when there is none or this daemon serves no
/// interface (`serve_ui`).
fn declared_public_url(serve_ui: Option<&str>) -> Result<Option<crate::routes::PublicUrl>> {
    // The address a reverse proxy serves this daemon's interface at, which
    // `biorouter serve --public-url` declares (issue #402). `serve` checks it
    // before it starts the daemon; a launcher that did not is refused here
    // rather than having its declaration quietly ignored, which would leave the
    // live views refusing their own page with nothing on screen to say why.
    // Only on a daemon that serves the interface: the desktop application hands
    // its daemon its whole environment, and a value someone exported must
    // neither stop that daemon starting nor widen its socket gates.
    let declared = std::env::var(crate::routes::PUBLIC_URL_ENV).ok();
    let public_url = match crate::routes::public_url_from(serve_ui, declared.as_deref()) {
        Some(parsed) => {
            Some(parsed.map_err(|e| anyhow::anyhow!("{}: {e}", crate::routes::PUBLIC_URL_ENV))?)
        }
        None => {
            if declared.is_some_and(|value| !value.trim().is_empty()) {
                tracing::warn!(
                    "{} is ignored: this daemon does not serve the web interface",
                    crate::routes::PUBLIC_URL_ENV
                );
            }
            None
        }
    };
    if let Some(public) = public_url.as_ref() {
        info!(
            "the interface is reached through {}{}; the WebSocket gates admit that origin",
            public.origin(),
            public.path()
        );
    }
    Ok(public_url)
}

/// Crew account ownership AO-11: forget the chat-access records of connections removed since
/// the last start. Called once this process's own session store is resolved: before that,
/// Crew can confirm no chat is gone, so every grant reads as kept in another store and only the
/// records that name no chat would be pruned. Off the startup path, since it asks the store
/// about each candidate chat; it changes nothing when Crew's saved settings cannot be read.
fn spawn_crew_sweep() {
    let _ = biorouter::session::SessionManager::shared_store_root();
    tokio::spawn(async {
        match biorouter::crew::manager() {
            Ok(crew) => crew.sweep_removed_connections().await,
            Err(error) => tracing::debug!(%error, "Crew is unavailable; nothing to sweep"),
        }
    });
}

/// SD-19: install this daemon's browser updater when `serve` started it with the restart
/// contract, and start its background check.
fn spawn_serve_updater(settings: &configuration::Settings, exit_with_parent: Option<u32>) {
    use biorouter::serve_update::{self, feed::Feed, updater};
    let supervised = std::env::var(serve_update::SUPERVISOR_ENV).ok().as_deref()
        == Some(serve_update::SUPERVISOR_CONTRACT);
    let (true, Some(_), Some(serve_pid)) =
        (supervised, settings.serve_ui.as_ref(), exit_with_parent)
    else {
        return;
    };
    let feed = match Feed::from_env() {
        Ok(feed) => feed,
        Err(error) => {
            tracing::warn!(%error, "browser updates are off: the update feed setting is not usable");
            return;
        }
    };
    if feed.overridden {
        info!(
            "browser updates read releases from {}",
            serve_update::feed::FEED_ENV
        );
    }
    let Ok(daemon_exe) = std::env::current_exe() else {
        tracing::warn!("browser updates are off: this daemon cannot find its own executable");
        return;
    };
    match updater::Updater::new(feed, settings.socket_addr().port(), serve_pid, daemon_exe) {
        Ok(updater) => {
            updater.spawn_background();
            updater::install_global(updater);
        }
        Err(error) => tracing::warn!(%error, "browser updates are off"),
    }
}

/// `app` with the web interface attached when this daemon was asked to serve one from the
/// folder `serve_ui` names, unchanged otherwise. The caller adds it after `check_token`, so the
/// shell and the static bundle sit outside that middleware (see `run`).
async fn attach_web_ui(
    app: axum::Router,
    serve_ui: Option<&str>,
    bind_address: std::net::SocketAddr,
    secret_key: &str,
    public_url: Option<&crate::routes::PublicUrl>,
) -> Result<axum::Router> {
    let Some(dir) = serve_ui else {
        return Ok(app);
    };
    let web_dir = std::path::PathBuf::from(dir);
    // A browser token is minted by whoever launched this daemon --
    // `biorouter serve` -- and refused outright for a non-loopback bind
    // there, so its absence here means a loopback bind whose launcher
    // chose not to require one.
    let browser_token = std::env::var("BIOROUTER_BROWSER_TOKEN").ok();
    // Issue #56, QA 2026-09-10 (SD-10): the interface this daemon serves is
    // the operator's, and SD-1 pins the provider every session here runs
    // on — so that provider's tier is the reach the listing and
    // knowledge-base gates give a request carrying the served document's
    // cookie. Without a token there is no such cookie, and the interface
    // cannot be told from any other local caller, so it gets none.
    if let Some(token) = browser_token.as_deref().filter(|t| !t.is_empty()) {
        let capability = served_operator_capability().await;
        info!(
            ?capability,
            "the served interface is given the configured provider's tier on listings \
             and knowledge bases"
        );
        biorouter_server::auth::install_served_operator(token.to_string(), capability);
    }
    let tokenless_loopback = browser_token.is_none() && bind_address.ip().is_loopback();
    let ui = crate::routes::web_ui::WebUi::new(
        &web_dir,
        secret_key,
        browser_token,
        public_url.map(crate::routes::PublicUrl::path),
    )
    .map_err(|e| {
        anyhow::anyhow!(
            "could not read the web interface at {}: {e}",
            web_dir.display()
        )
    })?;
    info!("serving the web interface from {}", web_dir.display());
    let app = if tokenless_loopback {
        // Explicit tokenless serving trusts access to the local port.
        app.layer(axum::Extension(
            crate::routes::shell::TokenlessServedPackageRemoval,
        ))
    } else {
        app
    };
    Ok(crate::routes::web_ui::attach(app, web_dir, ui))
}

pub async fn run(exit_with_parent: Option<u32>) -> Result<()> {
    crate::logging::setup_logging(Some("biorouterd"))?;
    biorouter_mcp::app_folder::report_once();
    biorouter::session::SessionManager::instance().validate_storage()?;
    // The decision log: every decision this daemon makes is a row in its chats' store.
    // Before anything that could run a turn or a scheduled job, so none goes unlogged.
    biorouter::decision::log::install_global_sink(std::sync::Arc::new(
        biorouter::session::SessionManager::instance(),
    ));

    // Opt-in: only `biorouter serve` passes the flag. See `watch_parent`.
    let orphaned = match exit_with_parent {
        Some(pid) => watch_parent(pid),
        None => CancellationToken::new(),
    };

    let settings = configuration::Settings::new()?;

    // Issue #56 Task 30, hardening measure (3): the master privacy switch is
    // read ONCE, here, and the authoritative value then lives in daemon memory
    // for the life of the process. The FIRST of the toggle's exactly two
    // writers; the second is `/config/upsert`'s gated arm, which is the channel
    // Settings > Privacy uses.
    //
    // ⚠ Task 42 (DR-22): the value comes from `privacy-tiers.json` beside
    // `config.yaml`, NOT from `config.yaml` itself — a key in that file was a
    // next-launch disable for anything that could write files. This call also
    // runs the one-time migration that carries a pre-DR-22 key across and
    // retires it, which is why it must stay before anything that could serve a
    // request.
    //
    // It is deliberately not read through `Config::get_param`, whose middle
    // branch resolves an environment variable: the agent holds
    // `developer__shell`, so an env-readable value would make
    // `BIOROUTER_PRIVACY_TIERS=off biorouterd` — or a line in the user's shell
    // profile — a one-token disable of the control the agent is subject to. See
    // `biorouter::privacy::load_privacy_tiers_from_config`.
    //
    // Before `AppState::new()` and before any route is mounted, so no request
    // can be served against the fail-safe default when the user turned the
    // feature off, and none against `off` when they did not.
    biorouter::privacy::load_privacy_tiers_from_config();
    // Issue #56 Task 52 (DR-27), and here for the same three reasons: it reads
    // its own record beside `config.yaml` rather than the agent-writable file,
    // it is never resolved through an environment variable, and it lands before
    // any route is mounted so no request is served against `standard` on a
    // machine whose user chose `strict`.
    biorouter::privacy::load_mixing_policy_from_record();
    // A configuration write drops the stored model check result of every
    // target that reads the key, whichever door wrote it. Registered before
    // the migrations below, so a setting they move counts as a change.
    biorouter::model_setup::observe_config_writes();
    // Lead/worker mode is retired: carry an old setup onto the chat model and
    // the default worker model before anything reads the default provider,
    // and before `install_user_action_proof` pins the capability keys this
    // daemon was launched with (SD-12), so the pin records the migrated values.
    biorouter::config::retired_lead_worker::migrate_on_start();
    // A renamed extension id (`gptragent` -> `gptr`): its config entry, install
    // folder and provenance record move to the current id once, before any chat
    // loads an extension. Only the daemon moves anything; the command line
    // tool reads an unmoved install through the same projection.
    biorouter::extension_rename::migrate_on_start();
    // AD-19: the retired Copilot engine's macOS agent, left running by an earlier version of
    // this installation, is ended once. Off the start path: it reads the process table.
    tokio::task::spawn_blocking(biorouter_mcp::computer_use::retired::end_retired_engine_agent);

    let secret_key = std::env::var("BIOROUTER_SERVER__SECRET_KEY").unwrap_or_else(|_| {
        let bytes: [u8; 16] = rand::random();
        let key = hex::encode(bytes);
        tracing::warn!(
            "BIOROUTER_SERVER__SECRET_KEY not set; using randomly generated key for this session"
        );
        key
    });

    // Issue #56 DR-16. The proof-of-user, minted by whoever launched this
    // daemon and handed over on **stdin** — never in the environment and never
    // on argv, because AR-11 measured both to be recoverable in-process by any
    // tool that reads a caller-named path (`/proc/self/environ`) or, on macOS,
    // by `sysctl(KERN_PROCARGS2)`, which is not a path at all and which no
    // sandbox profile can gate.
    let user_action_digest = install_user_action_proof().await;
    // A tool whose approval can never be granted must not be offered. `serve`
    // spawns this daemon with `Stdio::null()`, so it holds no key and every
    // proof-backed approval refuses forever — the install and delete tools take
    // themselves off the surface rather than letting the model propose something
    // whose card has three buttons that cannot work.
    biorouter::pending_user_action::set_user_proof_available(user_action_digest.is_some());
    biorouter_server::auth::install_user_action_digest(user_action_digest);

    let shared_runtime = if std::env::var(biorouter::daemon_runtime::SHARED_ENV).as_deref()
        == Ok("1")
    {
        anyhow::ensure!(user_action_digest.is_some(), "Shared daemon started without a user-action key. Start it from the Biorouter desktop app or with biorouter crew daemon start.");
        let runtime = biorouter::daemon_runtime::RuntimeOwner::acquire(secret_key.clone(), true)?;
        biorouter_server::daemon_service::install(runtime.descriptor.identity())?;
        Some(runtime)
    } else {
        None
    };
    let app_state = state::AppState::new().await?;
    spawn_crew_sweep();

    // BR-71: publish the daemon's platform services to the `biorouter` crate so
    // the workspace extension's tools can reach the turn lock, the detached turn
    // runner and (Slice 2) the GUI bridge. Without this the tools degrade to
    // their headless behaviour even inside the daemon.
    crate::workspace::services::install_workspace_services(app_state.clone());
    // AO-12: a chat's person tools (`crew__read`, `crew__change`) run through the same
    // functions as the Crew routes. Without this the `crew` extension does not offer them.
    crate::routes::crew_tools::install(app_state.clone());
    // Models PR 4: a chat's Model setup tools (`models__read`, `models__change`). Without
    // this the `models` extension offers neither.
    crate::routes::models_tools::install(app_state.clone());
    // Agent settings S3: the settings host chats and the tool row's Undo share. It offers no
    // tool by itself; the settings capability calls it. S4: its windows are the desktop app's
    // (with main) unless this daemon serves the browser interface.
    crate::routes::settings_tools::install(app_state.clone(), settings.serve_ui.is_none());
    crate::workspace::services::restore_job_watches(app_state.clone()).await;

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            crate::routes::is_local_origin(origin.to_str().unwrap_or(""))
        }))
        .allow_methods(Any)
        .allow_headers(Any)
        // D1: without a max-age every POST from the renderer — a steer, a Stop,
        // a `/reply` — paid a preflight first, two requests on a connection
        // pool that was already the bottleneck. Ten minutes is Chromium's cap.
        .max_age(std::time::Duration::from_secs(600));

    // The WebSocket gates admit the daemon's own origin and, beside it, at most
    // one renderer origin its launcher declared: the dev renderer's vite page
    // (QA-D F7). Resolved here rather than at the first upgrade, so a bad
    // declaration is warned about at startup, and so the log says which origin
    // a refused dev socket should have presented.
    if let Some(renderer) = crate::routes::declared_renderer_origin() {
        info!("the WebSocket gates admit the declared renderer origin {renderer}");
    }

    let public_url = declared_public_url(settings.serve_ui.as_deref())?;

    let app = crate::routes::configure(app_state.clone(), secret_key.clone())
        .layer(middleware::from_fn_with_state(
            secret_key.clone(),
            check_token,
        ))
        .layer(cors);

    // The web interface, when this daemon was asked to serve one. It is added
    // AFTER `check_token` on purpose: `Router::layer` wraps only what was added
    // before it, so the shell and the static bundle sit structurally outside
    // that middleware rather than being exempted from it by path. See
    // `routes::web_ui` for what gates them instead, and
    // `docs/deployment/serve-architecture.md` for why the daemon serves them at
    // all rather than a separate binary proxying to it.
    let bind_address = settings.socket_addr();
    let app = attach_web_ui(
        app,
        settings.serve_ui.as_deref(),
        bind_address,
        &secret_key,
        public_url.as_ref(),
    )
    .await?;

    let app = app.layer(response_compression());

    // SD-19: the browser page may update this daemon, but only when `serve`
    // started it and declared it will restart it on the exit code an update
    // ends with. Anything else (the desktop app's daemon, a hand-started one)
    // never offers an update it could not come back from.
    spawn_serve_updater(&settings, exit_with_parent);

    // Not `tokio::net::TcpListener::bind`: on Windows that socket is inherited by
    // every MCP extension, shell and coding agent this daemon spawns, and any one
    // of them that outlives the daemon keeps the port listening, which on a fixed
    // port stops the next daemon from binding it. See
    // `biorouter::net::bind_non_inheritable`.
    let listener = biorouter::net::bind_non_inheritable(bind_address).await?;
    let local_addr = listener.local_addr()?;
    info!("listening on {}", local_addr);
    // Publish the base URL so in-process MCP tools (e.g. Application Drafter's
    // `launch_app`) can emit absolute http://host:port/apps/<id>/ URLs.
    std::env::set_var("BIOROUTER_APP_BASE_URL", format!("http://{local_addr}"));
    // Publish the same base to the coding-agent tool bridge, so a bridged child
    // (`claude`, `codex`) can be handed an absolute URL for the session's tools.
    // Until this is set no grant can be issued at all, which is the correct
    // behaviour in a CLI process with no HTTP server: there would be nothing for a
    // child to connect to, and the providers then run tool-less rather than failing.
    biorouter::providers::coding_agent::bridge::publish_base_url(format!("http://{local_addr}"));

    let tunnel_manager = app_state.tunnel_manager.clone();
    tokio::spawn(async move {
        tunnel_manager.check_auto_start().await;
    });

    // Issue #112. Watch `config.yaml` for extension changes made outside this
    // process — a `biorouter extension install` run in another terminal, a deep
    // link, a hand edit. The daemon's own writes announce themselves through
    // the config choke points; this is the only thing that can see the others,
    // and without it a running app needs a restart to notice them.
    biorouter::catalog::spawn_config_watcher();

    // Baseten's models and prices change between releases. While Baseten is
    // configured, fetch the keyless feed published beside registry.json at
    // most twice a day; with it not configured, nothing is requested. Until a
    // feed answers, the last good copy on disk or the bundled catalog stands.
    biorouter::providers::live_catalog::spawn_refresher();

    // The declarations channel (`declarations.json`, published beside
    // registry.json) carries item data a release cannot compile in: version
    // floors, tool kinds and credential rows. Fetch it once now, in the
    // background, so no request waits on it. Until it answers, the last good
    // copy on disk or the copy this release embeds stands.
    biorouter::marketplace_declarations::spawn_refresh();

    // BAAM skills follow their published releases (docs/extensions/skill-updates.md):
    // the leftover repair now, the first run once the fetch above is in, then
    // every 24 hours, deferring while a turn runs. Every daemon, the desktop's
    // and `biorouter serve`'s alike, so a skill stays current with nobody there.
    biorouter_server::skill_updates::spawn(app_state.clone());

    // QA 2026-09-10, F2 — the same problem for `schedule.json`. A schedule
    // another process writes (`biorouter schedule add` when it cannot reach this
    // daemon, which from an agent's shell it never can; a terminal session's
    // `/loop`) used to stay invisible here until a restart: absent from the
    // Scheduler page and `manage_schedule list`, undeletable through either, and
    // never fired — after the CLI had printed "Scheduled job added".
    app_state.agent_manager.watch_schedule_file();

    // `biorouter serve` has its own person and page, and with no user-action key nobody could
    // disconnect here what this daemon connected.
    let keeps_crew = settings.serve_ui.is_none() && user_action_digest.is_some();
    serve(app, listener, shared_runtime, orphaned, keeps_crew).await
}

async fn serve(
    app: axum::Router,
    listener: tokio::net::TcpListener,
    shared_runtime: Option<biorouter::daemon_runtime::RuntimeOwner>,
    orphaned: CancellationToken,
    keeps_crew: bool,
) -> Result<()> {
    // `into_make_service_with_connect_info` is what puts the real peer address
    // in request extensions, so the auth throttle can key on it instead of the
    // client-supplied `x-forwarded-for` header.
    let stop = biorouter_server::daemon_service::shutdown_token();
    let stop_signal = stop.clone();
    let mut shutdown_task = tokio::spawn(async move {
        tokio::select! {
            _ = shutdown_signal(orphaned) => {},
            _ = stop_signal.cancelled() => {},
        }
        biorouter::crew::authentication::shutdown();
        stop_signal.cancel();
        crate::routes::crew::shutdown_owned_runs().await;
    });
    #[cfg(unix)]
    let local_server = if let Some(runtime) = &shared_runtime {
        let local_listener = runtime.bind()?;
        let local_app = app.clone();
        let local_stop = stop.clone();
        let task = tokio::spawn(async move {
            axum::serve(local_listener, local_app)
                .with_graceful_shutdown(local_stop.cancelled_owned())
                .await
        });
        runtime.publish()?;
        Some(task)
    } else {
        None
    };
    // From here on a client can reach this daemon, and none waits for a workspace.
    let crew = keeps_crew.then(|| biorouter::crew::keep_connected(stop.clone()));
    let tcp_server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(stop.clone().cancelled_owned());
    let tcp_server = std::future::IntoFuture::into_future(tcp_server);
    tokio::pin!(tcp_server);
    tokio::select! {
        result = &mut tcp_server => { result?; stop.cancel(); },
        _ = stop.cancelled() => {
            // SD-19: a restart for an update has already stopped what it had to,
            // and every open page is waiting for it to come back, so it waits two
            // seconds for open requests rather than ten.
            let drain = if biorouter::serve_update::updater::restart_requested() { 2 } else { 10 };
            if let Ok(result) = tokio::time::timeout(std::time::Duration::from_secs(drain), &mut tcp_server).await { result?; }
        }
    }
    #[cfg(unix)]
    if let Some(mut task) = local_server {
        if let Ok(result) = tokio::time::timeout(std::time::Duration::from_secs(2), &mut task).await
        {
            result??;
        } else {
            task.abort();
        }
    }

    // It ended its dials when `stop` came, and still writes down that they are over.
    if let Some(crew) = crew {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), crew).await;
    }

    // A decision request whose caller stopped waiting (a timed-out monitor, a
    // dropped HTTP request) still runs on its own task, and its answer is
    // stored and billed when it comes. No new request arrives now, so give the
    // ones in flight a few seconds to finish rather than lose their usage.
    let unsettled =
        biorouter::decision::settle_late_answers(std::time::Duration::from_secs(5)).await;
    if unsettled > 0 {
        tracing::warn!(
            unsettled,
            "decision requests were still running at shutdown; if their provider bills them, \
             that usage is not counted"
        );
    }

    // Take the llama-server sidecar down with us.
    //
    // The sidecar is a child process owned by a `OnceLock` static, and statics
    // never drop — so tokio's `kill_on_drop` cannot cover process exit, and a
    // llama-server holding 5-20 GB of weights and KV cache outlived every app
    // quit. Nothing reclaimed it until the NEXT `ensure()` in some future
    // Biorouter process ran `reap_orphans`, which meant quitting the app left
    // the memory pinned indefinitely.
    //
    // This is the graceful path only, and that is fine: the pidfile written at
    // spawn is what covers SIGKILL, a panic, or a crash, and `reap_orphans`
    // still collects those on the next launch. This just stops the common case
    // — an ordinary quit — from relying on that later sweep.
    if tokio::time::timeout(
        std::time::Duration::from_secs(5),
        biorouter::providers::llamacpp_sidecar::global().stop(),
    )
    .await
    .is_err()
    {
        tracing::warn!("sidecar shutdown is unconfirmed; retained ownership record requires recovery on the next launch");
    }
    match tokio::time::timeout(std::time::Duration::from_secs(2), &mut shutdown_task).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(
                "owned task cancellation failed during daemon shutdown: {}",
                biorouter::logging::task_error(&error)
            )
        }
        Err(_) => {
            shutdown_task.abort();
            tracing::warn!("owned task cancellation is unconfirmed during daemon shutdown");
        }
    }

    drop(shared_runtime);
    info!("server shutdown complete");
    Ok(())
}

#[cfg(test)]
#[test]
fn daemon_restores_job_observations_after_registering_services() {
    let startup = crate::routes::body_of(include_str!("agent.rs"), "pub async fn run(");
    let workspace = startup.find("install_workspace_services(").unwrap();
    let crew = startup.find("crew_tools::install(").unwrap();
    let models = startup.find("models_tools::install(").unwrap();
    let settings = startup.find("settings_tools::install(").unwrap();
    let restore = startup
        .find("restore_job_watches(app_state.clone()).await")
        .unwrap();
    let router = startup.find("let cors").unwrap();
    assert!(
        workspace < restore
            && crew < restore
            && models < restore
            && settings < restore
            && restore < router
    );
}

/// The keyless-startup report, on every platform (unlike the `unix`-only module
/// below).
#[cfg(test)]
mod keyless_report_tests {
    use super::{classify_digest_line, NoUserActionKey};

    #[test]
    fn scoped_startup_supports_both_keys_without_installing_general_authority() {
        let line = format!(
            "scoped-v1:{}",
            serde_json::json!({"computer_use": "a".repeat(64), "folder_access": "b".repeat(64)})
        );
        let digests = super::classify_launch_digests(Some(line)).unwrap();
        assert_eq!(digests.user, None);
        assert_eq!(digests.computer_use, Some([0xaa; 32]));
        assert_eq!(digests.folder_access, Some([0xbb; 32]));
        for value in [
            serde_json::json!({}),
            serde_json::json!({"user": "a".repeat(64)}),
            serde_json::json!({"folder_access":"bad"}),
        ] {
            assert_eq!(
                super::classify_launch_digests(Some(format!("scoped-v1:{value}"))),
                Err(NoUserActionKey::Malformed)
            );
        }
    }

    #[test]
    fn computer_use_launch_digest_remains_scoped() {
        let digest = "a".repeat(64);
        assert_eq!(
            super::classify_launch_digest_line(Some(format!("computer-use:{digest}\n"))),
            Ok((true, [0xaa; 32]))
        );
        assert_eq!(
            super::classify_launch_digest_line(Some(digest)),
            Ok((false, [0xaa; 32]))
        );
        assert_eq!(
            super::classify_launch_digest_line(Some("computer-use:bad".into())),
            Err(NoUserActionKey::Malformed)
        );
    }

    /// The four causes are told apart. They were one `None` until SD-11 made a
    /// keyless daemon behave differently rather than merely refuse more, at
    /// which point a launcher that misses the window stops being visible.
    #[test]
    fn the_four_ways_of_holding_no_key_are_distinguishable() {
        let digest = "a".repeat(64);
        assert_eq!(
            classify_digest_line(Some(format!("{digest}\n"))),
            Ok([0xaa; 32])
        );
        // Nothing arrived inside the bound: a writer held the pipe open. The
        // only arm that means something is wrong.
        assert_eq!(classify_digest_line(None), Err(NoUserActionKey::TimedOut));
        // `Stdio::null()`, which is how `biorouter serve` starts its daemon: the
        // read succeeds at EOF and yields nothing.
        for empty in ["", "\n", "   \n"] {
            assert_eq!(
                classify_digest_line(Some(empty.to_string())),
                Err(NoUserActionKey::NoneOffered),
                "{empty:?}"
            );
        }
        // Present and wrong, which a launcher fault also looks like: not hex at
        // all, and hex of the wrong length in both directions.
        let short = "a".repeat(62);
        let long = "a".repeat(66);
        for bad in ["not-hex", "abcd", short.as_str(), long.as_str()] {
            assert_eq!(
                classify_digest_line(Some(bad.to_string())),
                Err(NoUserActionKey::Malformed),
                "{bad:?}"
            );
        }
    }

    /// Every arm names BOTH consequences — what this daemon refuses, and what it
    /// now admits instead (SD-11) — and the two launcher faults say they are
    /// faults. A reader who has just learnt their daemon is keyless needs the
    /// second half as much as the first.
    #[test]
    fn every_warning_names_what_a_keyless_daemon_does_differently() {
        for reason in [
            NoUserActionKey::HandStarted,
            NoUserActionKey::NoneOffered,
            NoUserActionKey::TimedOut,
            NoUserActionKey::Malformed,
        ] {
            let warning = reason.warning();
            assert!(
                warning.contains("privacy capability"),
                "{reason:?} does not name what it refuses: {warning}"
            );
            assert!(
                warning.contains("SD-11") && warning.contains("reach gate"),
                "{reason:?} does not name what it admits instead: {warning}"
            );
            assert!(
                warning.contains("Mid-turn steering stays refused"),
                "{reason:?} does not say steering is still refused: {warning}"
            );
        }
        // The two that mean a launcher is broken say so, and say what to do.
        for fault in [NoUserActionKey::TimedOut, NoUserActionKey::Malformed] {
            let warning = fault.warning();
            assert!(
                warning.contains("restart it"),
                "{fault:?} is a misconfiguration and must be actionable: {warning}"
            );
        }
        // …and the two expected ones do not, so the WARN cannot cry wolf on
        // every `biorouter serve` start.
        for expected in [NoUserActionKey::HandStarted, NoUserActionKey::NoneOffered] {
            assert!(!expected.warning().contains("restart it"), "{expected:?}");
        }
    }
}

/// Only [`until_orphaned`], never [`watch_parent`]: the latter arms a
/// `process::exit`, which would take the test binary down with it.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_daemon_notices_that_its_named_parent_is_not_its_parent() {
        // No process has this pid, so it cannot be the parent: this is exactly
        // what a daemon sees once `serve` has been killed and it was re-parented.
        tokio::time::timeout(Duration::from_secs(5), until_orphaned(u32::MAX))
            .await
            .expect("an orphan must notice within a few polls");
    }

    /// Paired with the test above, so a watch that fired unconditionally —
    /// which would stop every `serve` daemon half a second after it started —
    /// fails here rather than passing both.
    #[tokio::test]
    async fn a_daemon_whose_parent_is_still_there_keeps_running() {
        let parent = std::os::unix::process::parent_id();
        assert!(
            tokio::time::timeout(PARENT_POLL * 4, until_orphaned(parent))
                .await
                .is_err(),
            "a daemon whose launcher is alive must not shut itself down"
        );
    }
}

#[cfg(test)]
#[path = "agent_compression_tests.rs"]
mod compression_tests;
