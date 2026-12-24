//! SSH authentication handoff and workspace admission.
//!
//! **SSH authentication handoff.** Human-only daemon PTYs: a person types their password or
//! verification code into an OpenSSH master this daemon owns, and [`handoff`] adopts that master
//! only after the exact owned process and a verified Crew broker behind it are confirmed. HTTP
//! adapters must prove human authority on every operation. A failed handoff is a
//! [`HandoffFailed`] (`crew_handoff_failed`), whose words are for a person; the older diagnostic
//! text stays reachable through [`HandoffFailed::log_message`].
//!
//! **Workspace admission (S3a).** Joining a workspace by a host's invitation and a device code,
//! as `docs/crew/design/naming-design.md` ("Joining a workspace (S3a)", "The
//! invitation", "The device code") specifies. The `impl CrewManager` blocks below add:
//!
//! - [`CrewManager::connection_from_invitation`]: parse a pasted `brcrew1:` invitation (or the
//!   legacy `biorouter-crew status` JSON) and either preview it or save a connection pinned
//!   exactly as it says, through the ordinary save path.
//! - [`CrewManager::invitation_for`]: build the invitation a host sends, from the host's own
//!   verified connection, the workspace's own word about its name and privacy, and `ssh -G`
//!   (never a local alias, never the connection's local name).
//! - [`CrewManager::join_status`]: ask the workspace, unsigned and before authentication, as
//!   `hello` is asked, whether this account is invited, and show the device code **computed
//!   here** from the saved device key and the pinned workspace key.
//! - [`CrewManager::join`]: send `auth.join`, signed with the saved device key, only when the
//!   workspace says the host approved and this computer's own claim was not already refused
//!   under that approval, and only through `CrewManager::signed_join_request`.
//!
//! Nothing the broker returns can change the code this computer shows: a process in the bridge
//! path can relay, drop or fake every answer here, which can only mislead this screen. To have
//! its own key bound it would need a key whose 80-bit code equals the one shown here.
use super::server_label::{own_alias_for_login, OwnAlias};
use super::{
    hex, institution, manager, refusal, safe_atom, transport, unhex, AuthenticationPlan,
    ClusterMode, Connection, CrewManager, CrewRefusal, LiveBridge, RemoteAccess, SaveConnection,
};
use anyhow::{ensure, Context, Result};
use biorouter_crew::invitation::{self as crew_invitation, ParsedInvitation, WorkspaceInvitation};
use ed25519_dalek::SigningKey;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fmt,
    io::{Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, LazyLock, Mutex, PoisonError,
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::mpsc;

pub const ATTACH_FAILURE_CODE: &str = "authentication_attach_failed";
/// The code older adapters send for a failed handoff. Kept so an older renderer or CLI still
/// maps it; new adapters answer [`HANDOFF_FAILED_CODE`].
pub const HANDOFF_FAILURE_CODE: &str = "authentication_handoff_failed";
pub const ATTACH_FAILURE_MESSAGE: &str = "SSH authentication terminal could not be attached. Close any existing authentication session, verify the daemon's SSH configuration, and try again.";
/// The diagnostic text of a failed handoff, for logs and for [`HANDOFF_FAILURE_CODE`].
pub const HANDOFF_FAILURE_MESSAGE: &str = "SSH authentication could not be handed off to a verified Crew broker. Verify ~/.local/bin/biorouter-crew is installed on the target host and check the saved broker socket/workspace identity, then reconnect.";
/// The typed code of a failed handoff ([`HandoffFailed`]).
pub const HANDOFF_FAILED_CODE: &str = "crew_handoff_failed";
/// What a person reads when sign-in worked but Crew did not start behind it.
pub const HANDOFF_FAILED_MESSAGE: &str =
    "Signed in, but Crew couldn't start on the server. Crew may not be set up for your account there.";

pub fn terminal_failure_message(code: &str) -> Option<&'static str> {
    match code {
        ATTACH_FAILURE_CODE => Some(ATTACH_FAILURE_MESSAGE),
        HANDOFF_FAILURE_CODE => Some(HANDOFF_FAILURE_MESSAGE),
        HANDOFF_FAILED_CODE => Some(HANDOFF_FAILED_MESSAGE),
        _ => None,
    }
}

/// Sign-in succeeded, but adopting the signed-in master or starting Crew behind it failed.
///
/// [`fmt::Display`] is [`HANDOFF_FAILED_MESSAGE`], written for a person; the cause and the older
/// diagnostic text stay out of it and are reachable through [`Self::log_message`] and
/// [`Self::cause`]. A route answers [`Self::api_code`].
#[derive(Debug)]
pub struct HandoffFailed {
    cause: anyhow::Error,
}

impl HandoffFailed {
    /// `cause` as a failed handoff, as [`handoff`] answers one: also what an adapter's tests
    /// build its terminal frame from.
    pub fn wrap(cause: anyhow::Error) -> anyhow::Error {
        anyhow::Error::new(Self { cause })
    }
    /// Always [`HANDOFF_FAILED_CODE`].
    pub fn api_code(&self) -> &'static str {
        HANDOFF_FAILED_CODE
    }
    /// Why the handoff failed, unchanged, e.g. an [`super::SshFailure`] or a
    /// [`super::WorkspaceIdentityError`] from the connect that followed sign-in.
    pub fn cause(&self) -> &anyhow::Error {
        &self.cause
    }
    /// Whether the broker behind the signed-in master is not the workspace this connection
    /// pinned. A route may prefer `crew_workspace_identity_mismatch` for this cause: it is a
    /// trust problem, not a missing installation.
    pub fn workspace_identity_mismatch(&self) -> bool {
        self.cause
            .downcast_ref::<super::WorkspaceIdentityError>()
            .is_some()
    }
    /// Whether sign-in worked but the server has no Crew program for this account
    /// (`crew_bridge_missing`). The signed-in master is kept then, adopted, so setting Crew up
    /// (`POST /crew/setup`, design OW-9) rides it with no second password. [`Self::api_code`]
    /// stays `crew_handoff_failed`, which older clients map; the connection's
    /// `last_error_code` says `crew_bridge_missing`.
    pub fn bridge_missing(&self) -> bool {
        missing_bridge(&self.cause)
    }
    /// The diagnostic text for logs: [`HANDOFF_FAILURE_MESSAGE`] and the cause.
    pub fn log_message(&self) -> String {
        format!("{HANDOFF_FAILURE_MESSAGE} Cause: {:#}", self.cause)
    }
}

impl fmt::Display for HandoffFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(HANDOFF_FAILED_MESSAGE)
    }
}

impl std::error::Error for HandoffFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

/// Whether `cause` is the server running no Crew program for this account.
fn missing_bridge(cause: &anyhow::Error) -> bool {
    cause
        .chain()
        .filter_map(|link| link.downcast_ref::<super::SshFailure>())
        .any(|failure| failure.kind == super::SshFailureKind::BridgeMissing)
}

static SESSIONS: LazyLock<Mutex<HashMap<String, Arc<AuthSession>>>> =
    LazyLock::new(Default::default);
static INSTANCE: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());

/// A prepared terminal sign-in (`POST /crew/connections/{id}/authentication`). Open its
/// terminal with the same controller.
#[derive(Clone, Serialize, utoipa::ToSchema)]
pub struct AuthenticationSession {
    pub authentication_id: String,
    pub connection_id: String,
    pub controller_id: String,
    pub instance_id: String,
}
pub enum TerminalEvent {
    Data(Vec<u8>),
    Exit(Option<u32>),
}
struct Runtime {
    child: Arc<Mutex<OwnedChild>>,
    master: Box<dyn MasterPty + Send>,
    input: std::sync::mpsc::SyncSender<Vec<u8>>,
    pid: u32,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.child.lock().unwrap().kill();
    }
}
// portable-pty may reap inside kill; all signals and status checks share this
// mutex, and a terminal or uncertain outcome permanently disarms the PID.
struct OwnedChild {
    child: Box<dyn Child + Send>,
    terminal_status: Option<Option<u32>>,
}
impl OwnedChild {
    fn kill(&mut self) {
        if self.poll_reap().is_some() {
            return;
        }
        let failed = self.child.kill().is_err();
        if self.poll_reap().is_none() && failed {
            self.terminal_status = Some(None);
        }
    }
    fn poll_reap(&mut self) -> Option<Option<u32>> {
        if self.terminal_status.is_some() {
            return self.terminal_status;
        }
        self.terminal_status = match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => Some(Some(status.exit_code())),
            Err(_) => Some(None),
        };
        self.terminal_status
    }
}
/// How long a sign-in may wait for its window.
const ATTACH_WITHIN: Duration = Duration::from_secs(60);
/// A sign-in window nobody typed in for this long was left open, and stops nothing any more.
const LEFT_OPEN_AFTER: Duration = Duration::from_secs(15 * 60);

struct AuthSession {
    info: AuthenticationSession,
    request_id: String,
    binding: Mutex<Vec<u8>>,
    adopted: Arc<AtomicBool>,
    plan: AuthenticationPlan,
    /// The logins on the way there, which nothing else is dialled over meanwhile.
    logins: Vec<String>,
    created: Instant,
    /// When it was opened, or last typed in.
    used: Mutex<SystemTime>,
    /// Whether the person typed anything in it.
    typed: AtomicBool,
    size: PtySize,
    started: Mutex<bool>,
    runtime: Mutex<Option<Runtime>>,
    purpose: Purpose,
}
/// What a sign-in is for. `info.connection_id` is its SSH control key either way: the saved
/// connection's ID, or a setup job's (a connection's, or a pending host setup's preparation ID,
/// which the connection it becomes will have), so one key never has two sign-ins.
#[derive(Clone)]
enum Purpose {
    /// A saved connection's sign-in: adopted once a verified Crew broker answers behind it.
    Connection,
    /// A setup job's (design OW-9): adopted once its master is up, with no broker behind it
    /// yet. It is bound to the job's route, not to a saved connection, and connects nothing:
    /// the job runs its fixed commands over it, and a later Connect verifies the broker.
    Setup {
        job_id: String,
        route: Vec<u8>,
        target: String,
    },
}
impl AuthSession {
    /// Whether the person may still be signing in with it.
    fn is_pending(&self) -> bool {
        let unused = self.used.lock().unwrap().elapsed().unwrap_or_default();
        !self.adopted.load(Ordering::Acquire) && unused < LEFT_OPEN_AFTER
    }
    /// Whether its `ssh` runs.
    fn is_running(&self) -> bool {
        let runtime = self.runtime.lock().unwrap();
        runtime
            .as_ref()
            .is_some_and(|runtime| runtime.child.lock().unwrap().poll_reap().is_none())
    }
}
/// The manager whose control paths and lifecycle a sign-in uses: a setup job's own while the
/// job is known, else the daemon's.
fn session_manager(session: &AuthSession) -> Result<Arc<super::CrewManager>> {
    match &session.purpose {
        Purpose::Setup { job_id, .. } => match super::setup::sign_in_manager(job_id) {
            Some(manager) => Ok(manager),
            None => manager(),
        },
        Purpose::Connection => manager(),
    }
}
fn foreground_plan(mut plan: AuthenticationPlan) -> AuthenticationPlan {
    for argument in &mut plan.args {
        if argument.starts_with("ControlPersist=") {
            *argument = "ControlPersist=no".into();
        }
    }
    plan
}

fn dimensions(cols: u16, rows: u16) -> Result<PtySize> {
    ensure!(
        (20..=500).contains(&cols) && (5..=200).contains(&rows),
        "Invalid authentication terminal size"
    );
    Ok(PtySize {
        cols,
        rows,
        pixel_width: 0,
        pixel_height: 0,
    })
}
async fn binding(connection: &str) -> Result<Vec<u8>> {
    let connection = manager()?.connection(connection).await?;
    Ok(
        Sha256::digest(serde_json::to_vec(&super::connection_binding(
            &connection,
        )?)?)
        .to_vec(),
    )
}

pub async fn prepare(
    connection: &str,
    request: &str,
    controller: &str,
    cols: u16,
    rows: u16,
) -> Result<AuthenticationSession> {
    uuid::Uuid::parse_str(request)?;
    uuid::Uuid::parse_str(controller)?;
    let size = dimensions(cols, rows)?;
    let manager = manager()?;
    let _turn = manager.take_over(connection);
    let _lifecycle = manager.connection_guard(connection).await?;
    let (plan, logins) = manager.sign_in_plan(connection).await?;
    let plan = foreground_plan(plan);
    let binding = binding(connection).await?;
    // A finished sign-in that ended, or that does not carry this connection any more, is of no
    // use to the person who asks for another.
    let is_up = manager.transports.lock().await.contains_key(connection);
    end_sessions(|_, session| {
        session.info.connection_id == connection
            && session.request_id != request
            && session.adopted.load(Ordering::Acquire)
            && !(is_up && session.is_running())
    });
    let mut sessions = SESSIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("Authentication state unavailable"))?;
    sessions.retain(|_, session| {
        session.created.elapsed() < ATTACH_WITHIN || *session.started.lock().unwrap()
    });
    for session in sessions.values() {
        if session.request_id == request && session.info.controller_id == controller {
            ensure!(
                session.info.connection_id == connection
                    && *session.binding.lock().unwrap() == binding,
                "Authentication request changed; use a fresh request ID"
            );
            manager.sign_in_open(connection, &session.logins, ATTACH_WITHIN);
            return Ok(session.info.clone());
        }
        ensure!(session.info.connection_id != connection, "This connection already has an authentication controller; close it before opening another");
    }
    ensure!(
        sessions.len() < 32,
        "Close an existing SSH authentication session first"
    );
    let info = AuthenticationSession {
        authentication_id: uuid::Uuid::new_v4().to_string(),
        connection_id: connection.into(),
        controller_id: controller.into(),
        instance_id: INSTANCE.clone(),
    };
    sessions.insert(
        info.authentication_id.clone(),
        Arc::new(AuthSession {
            info: info.clone(),
            request_id: request.into(),
            binding: Mutex::new(binding),
            adopted: Arc::new(AtomicBool::new(false)),
            plan,
            logins: logins.clone(),
            created: Instant::now(),
            used: Mutex::new(SystemTime::now()),
            typed: AtomicBool::new(false),
            size,
            started: Mutex::new(false),
            runtime: Mutex::new(None),
            purpose: Purpose::Connection,
        }),
    );
    manager.sign_in_open(connection, &logins, ATTACH_WITHIN);
    Ok(info)
}
/// Prepare the terminal sign-in a setup job waits for (design OW-9), under the same rules as a
/// connection's: one controller per control key, at most 32 sign-ins, a minute to attach. Its
/// `plan` is the job's own master at `key`'s control path ([`foreground_plan`] applies), and it
/// is bound to the job's `route`, the SHA-256 of the login and route the job reaches.
///
/// A sign-in this key already adopted is let go first: the job asked for this one because its
/// check could not use that master, so it is not answering, and nothing rides it. So is one
/// still open for a setup job that is not this one or no longer waits for it (G2): it holds the
/// key for a job that ended, or for an earlier ask of this one, and nobody will finish it.
#[allow(clippy::too_many_arguments)]
pub(super) async fn prepare_setup(
    manager: &super::CrewManager,
    key: &str,
    job_id: &str,
    route: Vec<u8>,
    target: &str,
    plan: AuthenticationPlan,
    logins: Vec<String>,
    request: &str,
    controller: &str,
    cols: u16,
    rows: u16,
) -> Result<AuthenticationSession> {
    uuid::Uuid::parse_str(request)?;
    uuid::Uuid::parse_str(controller)?;
    let size = dimensions(cols, rows)?;
    let _turn = manager.take_over(key);
    let _lifecycle = manager.connection_guard(key).await?;
    let plan = foreground_plan(plan);
    // Which jobs other setup sign-ins on this key are for, asked outside the sessions lock.
    let others: Vec<(String, String)> = SESSIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("Authentication state unavailable"))?
        .iter()
        .filter_map(|(id, session)| match &session.purpose {
            Purpose::Setup { job_id: other, .. } if session.info.connection_id == key => {
                Some((id.clone(), other.clone()))
            }
            _ => None,
        })
        .collect();
    let abandoned: Vec<String> = others
        .into_iter()
        .filter(|(_, other)| other != job_id || !super::setup::waiting_for_sign_in(other))
        .map(|(id, _)| id)
        .collect();
    end_sessions(|id, session| {
        session.info.connection_id == key
            && (session.adopted.load(Ordering::Acquire) || abandoned.iter().any(|over| over == id))
    });
    let mut sessions = SESSIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("Authentication state unavailable"))?;
    sessions.retain(|_, session| {
        session.created.elapsed() < ATTACH_WITHIN || *session.started.lock().unwrap()
    });
    for session in sessions.values() {
        if session.request_id == request && session.info.controller_id == controller {
            ensure!(
                session.info.connection_id == key
                    && matches!(&session.purpose, Purpose::Setup { job_id: job, route: bound, .. } if job == job_id && *bound == route),
                "Authentication request changed; use a fresh request ID"
            );
            manager.sign_in_open(key, &session.logins, ATTACH_WITHIN);
            return Ok(session.info.clone());
        }
        ensure!(
            session.info.connection_id != key,
            "This server already has a sign-in open; close it before opening another"
        );
    }
    ensure!(
        sessions.len() < 32,
        "Close an existing SSH authentication session first"
    );
    let info = AuthenticationSession {
        authentication_id: uuid::Uuid::new_v4().to_string(),
        connection_id: key.into(),
        controller_id: controller.into(),
        instance_id: INSTANCE.clone(),
    };
    sessions.insert(
        info.authentication_id.clone(),
        Arc::new(AuthSession {
            info: info.clone(),
            request_id: request.into(),
            binding: Mutex::new(route.clone()),
            adopted: Arc::new(AtomicBool::new(false)),
            plan,
            logins: logins.clone(),
            created: Instant::now(),
            used: Mutex::new(SystemTime::now()),
            typed: AtomicBool::new(false),
            size,
            started: Mutex::new(false),
            runtime: Mutex::new(None),
            purpose: Purpose::Setup {
                job_id: job_id.into(),
                route,
                target: target.into(),
            },
        }),
    );
    manager.sign_in_open(key, &logins, ATTACH_WITHIN);
    Ok(info)
}
/// End the setup masters adopted at `key` whose job signed in to another route than
/// `keep_route` (every one, with `None`), so nothing rides a master another login made (C12).
/// Answers whether one ended.
pub(super) fn retire_setup_masters(key: &str, keep_route: Option<&[u8]>) -> bool {
    let retired: Vec<Arc<AuthSession>> = {
        let mut sessions = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
        let ids: Vec<String> = sessions
            .iter()
            .filter(|(_, session)| {
                session.info.connection_id == key
                    && session.adopted.load(Ordering::Acquire)
                    && matches!(&session.purpose, Purpose::Setup { route, .. } if keep_route != Some(route.as_slice()))
            })
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| sessions.remove(id)).collect()
    };
    let any = !retired.is_empty();
    for session in retired {
        *session.started.lock().unwrap() = true;
        // The master is the sign-in's own process (`ControlPersist=no`): it ends with it.
        session.runtime.lock().unwrap().take();
    }
    any
}

/// A setup job ended (G2): the sign-ins it opened that nobody finished hold its server's key
/// for nothing, so they end. A master it adopted stays, for the start, Create and the connect
/// that follow; the next job or connect for another route ends it ([`retire_setup_masters`]).
pub(super) fn end_setup_sign_ins(manager: &super::CrewManager, job_id: &str) {
    let ended = end_sessions(|_, session| {
        !session.adopted.load(Ordering::Acquire)
            && matches!(&session.purpose, Purpose::Setup { job_id: job, .. } if job == job_id)
    });
    for session in ended {
        let_go_of_logins(manager, &session.info.connection_id);
    }
}

/// Nothing waits any longer for a sign-in at `key`, unless one is there.
fn let_go_of_logins(manager: &super::CrewManager, key: &str) {
    let sessions = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    if !sessions.values().any(|s| s.info.connection_id == key) {
        manager.sign_in_over(key, false);
    }
}

/// A setup master adopted at `connection`'s key serves only the route its job signed in to.
/// Before a connect rides it, one whose route is not the saved connection's ends (C12): a
/// connection saved from a host setup's preparation with another login than the setup used
/// would otherwise run as the account the setup signed in to. Asked without waiting: when the
/// saved connection can't be read at once, the master ends too, which costs a second sign-in
/// at worst.
fn retire_misbound_setup_masters(connection: &str) {
    let bound = SESSIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .any(|session| {
            session.info.connection_id == connection
                && session.adopted.load(Ordering::Acquire)
                && matches!(session.purpose, Purpose::Setup { .. })
        });
    if !bound {
        return;
    }
    let saved = manager().ok().and_then(|manager| {
        manager.registry.try_lock().ok().map(|registry| {
            registry
                .connections
                .iter()
                .find(|c| c.id == connection)
                .map(super::setup::route_digest)
        })
    });
    match saved {
        // Nothing saved under this key yet: the master is the setup job's own.
        Some(None) => {}
        Some(Some(route)) => {
            retire_setup_masters(connection, Some(&route));
        }
        None => {
            retire_setup_masters(connection, None);
        }
    }
}

/// Called while holding the connection lifecycle guard; only handoff may connect
/// a pending native authentication session and change its verified node/epoch.
pub(super) fn ensure_connect_available(connection: &str) -> Result<()> {
    retire_misbound_setup_masters(connection);
    let mut sessions = SESSIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("Authentication state unavailable"))?;
    sessions.retain(|_, session| {
        session.created.elapsed() < ATTACH_WITHIN || *session.started.lock().unwrap()
    });
    ensure!(!sessions.values().any(|session| session.info.connection_id == connection && session.is_pending()),
        "Native SSH authentication is still pending. Wait for its verified daemon completion, or close authentication before connecting again");
    Ok(())
}

fn session(id: &str, controller: &str) -> Result<Arc<AuthSession>> {
    let session = SESSIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("Authentication state unavailable"))?
        .get(id)
        .cloned()
        .context("Authentication session unavailable")?;
    ensure!(
        session.info.controller_id == controller,
        "Authentication controller mismatch"
    );
    Ok(session)
}
pub async fn validate(id: &str, controller: &str) -> Result<String> {
    let session = session(id, controller)?;
    match &session.purpose {
        Purpose::Connection => {
            let current = binding(&session.info.connection_id).await?;
            ensure!(
                *session.binding.lock().unwrap() == current,
                "Saved connection changed; close authentication and start again"
            );
        }
        // A setup sign-in is bound to its job's route, while the job is known.
        Purpose::Setup { job_id, route, .. } => ensure!(
            super::setup::sign_in_route(job_id).as_ref() == Some(route),
            "Setup changed or ended; close the sign-in and start again"
        ),
    }
    Ok(session.info.connection_id.clone())
}
pub async fn attach(id: &str, controller: &str) -> Result<mpsc::Receiver<TerminalEvent>> {
    let current = session(id, controller)?;
    let connection = current.info.connection_id.clone();
    let manager = session_manager(&current)?;
    drop(current);
    let _lifecycle = manager.connection_guard(&connection).await?;
    validate(id, controller).await?;
    let session = session(id, controller)?;
    let fresh = foreground_plan(match &session.purpose {
        Purpose::Connection => {
            manager
                .authentication_plan(&session.info.connection_id)
                .await?
        }
        Purpose::Setup { job_id, .. } => super::setup::sign_in_plan(job_id).await?,
    });
    ensure!(
        fresh.args == session.plan.args,
        "SSH authentication plan changed; start again"
    );
    validate(id, controller).await?;
    let mut started = session
        .started
        .lock()
        .map_err(|_| anyhow::anyhow!("Authentication state unavailable"))?;
    ensure!(
        !*started && session.created.elapsed() < ATTACH_WITHIN,
        "Authentication session already attached or expired"
    );
    let (runtime, output) = spawn(&session.plan, session.size, session.adopted.clone())?;
    *session.runtime.lock().unwrap() = Some(runtime);
    *started = true;
    *session.used.lock().unwrap() = SystemTime::now();
    manager.sign_in_open(&connection, &session.logins, LEFT_OPEN_AFTER);
    Ok(output)
}
fn command(plan: &AuthenticationPlan) -> CommandBuilder {
    let mut command = CommandBuilder::new("ssh");
    command.args(&plan.args);
    command.env_clear();
    let profile = std::env::var_os("BIOROUTER_DEV_PROFILE_ROOT");
    for (key, value) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if biorouter_mcp::developer::shell::is_daemon_private_env_key(&name) {
            continue;
        }
        // A development profile's sign-in sees only what it needs, plus the askpass helper a
        // test daemon was started with, so an automated test can sign in to an account that
        // takes a password (OW-9). Unset, they pass nothing.
        if profile.is_some()
            && !matches!(
                name.as_ref(),
                "PATH"
                    | "LANG"
                    | "LC_ALL"
                    | "SystemRoot"
                    | "WINDIR"
                    | "ComSpec"
                    | "PATHEXT"
                    | "SSH_ASKPASS"
                    | "SSH_ASKPASS_REQUIRE"
                    | "DISPLAY"
            )
        {
            continue;
        }
        command.env(key, value);
    }
    if let Some(profile) = profile {
        let home = std::path::PathBuf::from(profile).join("home");
        command.env("HOME", &home);
        command.env("USERPROFILE", &home);
        command.cwd(home);
    }
    command.env("TERM", "xterm-256color");
    command
}
/// Turn the terminal's own echo off (`ECHO` and `ECHONL`) before `ssh` starts in it (T3-BE-17).
/// OpenSSH turns echo off only while it reads a password, and restores what it found after, so
/// with echo on, text typed while no prompt was reading (during PAM's delay after a wrong
/// password) was drawn in clear in the Sign in window, and stayed in its scrollback and its
/// accessibility text. With echo off from the start, what OpenSSH restores is off too. The one
/// prompt that shows its answer is drawn by [`PromptEcho`] instead. Set through the terminal's
/// own device, opened without making it this process's controlling terminal.
#[cfg(unix)]
fn echo_off(master: &dyn MasterPty) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = master
        .tty_name()
        .context("The sign-in terminal has no device name")?;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    };
    ensure!(
        fd >= 0,
        "Couldn't open the sign-in terminal: {}",
        std::io::Error::last_os_error()
    );
    let result = (|| {
        let mut term = std::mem::MaybeUninit::<libc::termios>::uninit();
        ensure!(
            unsafe { libc::tcgetattr(fd, term.as_mut_ptr()) } == 0,
            "Couldn't read the sign-in terminal's settings: {}",
            std::io::Error::last_os_error()
        );
        let mut term = unsafe { term.assume_init() };
        term.c_lflag &= !(libc::ECHO | libc::ECHONL);
        ensure!(
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &term) } == 0,
            "Couldn't turn the sign-in terminal's echo off: {}",
            std::io::Error::last_os_error()
        );
        Ok(())
    })();
    unsafe { libc::close(fd) };
    result
}

/// The ends of the prompts OpenSSH asks with echo on, so their answer is meant to be seen: the
/// host-key question (`Are you sure you want to continue connecting (yes/no/[fingerprint])?`)
/// and its older and update-host-keys forms. A keyboard-interactive prompt marked echo-on cannot
/// be told from one that is not, so it is not among them.
const PROMPTS_THAT_SHOW_THEIR_ANSWER: [&str; 3] =
    ["(yes/no/[fingerprint])?", "(yes/no)?", "(yes/no):"];

/// Draws what is typed at a prompt that shows its answer, since the terminal's own echo is off
/// ([`echo_off`], T3-BE-17). It follows the last line `ssh` wrote; while that line is one of
/// [`PROMPTS_THAT_SHOW_THEIR_ANSWER`], printable input is written back to the window, and an
/// erase takes back one typed character. Enter ends it: `ssh` writes the newline itself. Only
/// the window's stream is written; what reaches `ssh` is unchanged.
#[derive(Default)]
struct PromptEcho {
    /// What `ssh` wrote since its last newline, at most [`PromptEcho::LINE`] bytes.
    line: Vec<u8>,
    /// How many characters were drawn at the current prompt, which an erase may take back.
    typed: usize,
    /// Enter was typed at the prompt, and `ssh` has not ended its line yet.
    answered: bool,
}

impl PromptEcho {
    const LINE: usize = 512;

    fn note_output(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            match byte {
                b'\n' => {
                    self.line.clear();
                    self.typed = 0;
                    self.answered = false;
                }
                b'\r' => {}
                _ => {
                    if self.line.len() >= Self::LINE {
                        self.line.remove(0);
                    }
                    self.line.push(byte);
                }
            }
        }
    }

    fn answer_is_shown(&self) -> bool {
        let line = String::from_utf8_lossy(&self.line);
        let line = line.trim_end();
        !self.answered
            && PROMPTS_THAT_SHOW_THEIR_ANSWER
                .iter()
                .any(|prompt| line.ends_with(prompt))
    }

    /// What to draw for `input`, typed now; `None` when nothing is to be shown.
    fn mirror(&mut self, input: &[u8]) -> Option<Vec<u8>> {
        if !self.answer_is_shown() {
            return None;
        }
        let mut drawn = Vec::new();
        for &byte in input {
            match byte {
                0x20..=0x7e => {
                    drawn.push(byte);
                    self.typed += 1;
                }
                0x7f | 0x08 if self.typed > 0 => {
                    drawn.extend_from_slice(b"\x08 \x08");
                    self.typed -= 1;
                }
                b'\r' | b'\n' => {
                    self.answered = true;
                    break;
                }
                _ => {}
            }
        }
        (!drawn.is_empty()).then_some(drawn)
    }
}

fn spawn(
    plan: &AuthenticationPlan,
    size: PtySize,
    adopted: Arc<AtomicBool>,
) -> Result<(Runtime, mpsc::Receiver<TerminalEvent>)> {
    spawn_in_terminal(command(plan), size, adopted)
}

/// Start `command` in a new terminal of `size` with its own echo off ([`echo_off`]): what it
/// writes, and what [`PromptEcho`] draws, reach the window as [`TerminalEvent::Data`], until
/// `adopted`; what is typed goes to it unchanged.
fn spawn_in_terminal(
    command: CommandBuilder,
    size: PtySize,
    adopted: Arc<AtomicBool>,
) -> Result<(Runtime, mpsc::Receiver<TerminalEvent>)> {
    let pair = native_pty_system().openpty(size)?;
    #[cfg(unix)]
    echo_off(&*pair.master)?;
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let child = pair.slave.spawn_command(command)?;
    let pid = child
        .process_id()
        .context("SSH child process identity unavailable")?;
    let child = Arc::new(Mutex::new(OwnedChild {
        child,
        terminal_status: None,
    }));
    let reader_child = child.clone();
    let writer_child = child.clone();
    drop(pair.slave);
    let (input, receive_input) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
    let (output, receive_output) = mpsc::channel(16);
    let prompt = Arc::new(Mutex::new(PromptEcho::default()));
    let writer_prompt = prompt.clone();
    // Weak, so the window's stream still ends when the reader does.
    let drawn = output.downgrade();
    let writer_adopted = adopted.clone();
    std::thread::spawn(move || {
        while let Ok(mut bytes) = receive_input.recv() {
            let mirror = if writer_adopted.load(Ordering::Acquire) {
                None
            } else {
                writer_prompt.lock().unwrap().mirror(&bytes)
            };
            if let (Some(mirror), Some(output)) = (mirror, drawn.upgrade()) {
                let _ = output.blocking_send(TerminalEvent::Data(mirror));
            }
            let result = writer.write_all(&bytes).and_then(|_| writer.flush());
            bytes.fill(0);
            if result.is_err() {
                writer_child.lock().unwrap().kill();
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if adopted.load(Ordering::Acquire) {
                        buffer.fill(0);
                        continue;
                    }
                    prompt.lock().unwrap().note_output(&buffer[..count]);
                    if output
                        .blocking_send(TerminalEvent::Data(buffer[..count].to_vec()))
                        .is_err()
                        && !adopted.load(Ordering::Acquire)
                    {
                        break;
                    }
                    buffer.fill(0);
                }
            }
        }
        buffer.fill(0);
        reader_child.lock().unwrap().kill();
        let status = loop {
            if let Some(status) = reader_child.lock().unwrap().poll_reap() {
                break status;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let _ = output.blocking_send(TerminalEvent::Exit(status));
    });
    Ok((
        Runtime {
            child,
            master: pair.master,
            input,
            pid,
        },
        receive_output,
    ))
}
pub fn input(id: &str, controller: &str, data: &str) -> Result<()> {
    ensure!(
        data.len() <= 4096,
        "Authentication input exceeds frame limit"
    );
    let session = session(id, controller)?;
    if !data.is_empty() {
        session.typed.store(true, Ordering::Release);
    }
    let runtime = session.runtime.lock().unwrap();
    runtime
        .as_ref()
        .context("Authentication terminal is not running")?
        .input
        .try_send(data.as_bytes().to_vec())
        .map_err(|_| anyhow::anyhow!("Authentication input queue is full or closed"))?;
    drop(runtime);
    *session.used.lock().unwrap() = SystemTime::now();
    if !session.adopted.load(Ordering::Acquire) {
        let (key, manager) = (&session.info.connection_id, session_manager(&session)?);
        manager.sign_in_open(key, &session.logins, LEFT_OPEN_AFTER);
        // It may have ended meanwhile.
        let_go_of_logins(&manager, key);
    }
    Ok(())
}
pub fn resize(id: &str, controller: &str, cols: u16, rows: u16) -> Result<()> {
    let size = dimensions(cols, rows)?;
    let session = session(id, controller)?;
    let runtime = session.runtime.lock().unwrap();
    runtime
        .as_ref()
        .context("Authentication terminal is not running")?
        .master
        .resize(size)
}
fn cancel(id: &str, controller: &str) -> Result<String> {
    let session = session(id, controller)?;
    SESSIONS.lock().unwrap().remove(id);
    *session.started.lock().unwrap() = true;
    session.runtime.lock().unwrap().take();
    Ok(session.info.connection_id.clone())
}
pub fn cancel_connection(connection: &str) {
    end_sessions(|_, session| session.info.connection_id == connection);
}
/// [`cancel_connection`], but for a sign-in that was finished: others may go over it.
pub(super) fn cancel_unfinished(connection: &str) {
    end_sessions(|_, session| {
        session.info.connection_id == connection && !session.adopted.load(Ordering::Acquire)
    });
}
/// End every sign-in, by ID, that `over` picks out, and answer them.
fn end_sessions(over: impl Fn(&str, &AuthSession) -> bool) -> Vec<Arc<AuthSession>> {
    let removed: Vec<_> = {
        let mut sessions = SESSIONS.lock().unwrap();
        let ids: Vec<_> = sessions
            .iter()
            .filter(|(id, session)| over(id, session))
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| sessions.remove(id)).collect()
    };
    for session in &removed {
        *session.started.lock().unwrap() = true;
        session.runtime.lock().unwrap().take();
    }
    removed
}
pub fn shutdown() {
    let sessions: Vec<_> = SESSIONS.lock().unwrap().drain().map(|(_, s)| s).collect();
    for session in sessions {
        *session.started.lock().unwrap() = true;
        session.runtime.lock().unwrap().take();
    }
}

/// Complete native authentication only after the exact owned master and broker are verified.
///
/// A failure after the session is found is a [`HandoffFailed`]: the connection is disconnected
/// and its `last_error` carries [`HANDOFF_FAILED_MESSAGE`], while the diagnostic text and cause
/// go to the log.
///
/// One failure keeps the signed-in master (design OW-9): the server has no Crew program for
/// this account ([`HandoffFailed::bridge_missing`]). The session is adopted, so its window
/// shows nothing more and a Connect may ride it, and the connection's `last_error_code` is
/// `crew_bridge_missing`; setting Crew up then needs no second password. Nothing was sent to a
/// broker, and the next Connect verifies one from scratch.
///
/// A setup job's sign-in is adopted once its master is up, and connects nothing.
pub async fn handoff(id: &str, controller: &str) -> Result<bool> {
    let current = session(id, controller)?;
    if let Purpose::Setup { job_id, target, .. } = &current.purpose {
        let (job_id, target) = (job_id.clone(), target.clone());
        drop(current);
        return handoff_setup(id, controller, &job_id, &target).await;
    }
    let connection = current.info.connection_id.clone();
    drop(current);
    let manager = manager()?;
    let (handed_off, connected_now) = {
        let _lifecycle = manager.connection_guard(&connection).await?;
        // A replaced or cancelled session must not clean up a later connection.
        let adopted_before = session(id, controller)?.adopted.load(Ordering::Acquire);
        let handed_off = handoff_connection(&manager, &connection, id, controller).await;
        if !matches!(handed_off, Ok(false)) {
            // Kept, also when the server has no Crew yet; else it was closed.
            let kept = session(id, controller)
                .is_ok_and(|session| session.adopted.load(Ordering::Acquire));
            manager.sign_in_over(&connection, kept);
        }
        // A session adopted earlier answers `true` again without connecting anything.
        let connected_now = !adopted_before && matches!(handed_off, Ok(true));
        (handed_off, connected_now)
    };
    // A sign-in is a person's connect: the account's devices are read once, outside the
    // lifecycle guard, as Connect reads them (AO-10).
    if connected_now {
        manager.observe_devices_at_connect(&connection).await;
    }
    handed_off
}
/// [`handoff`] of a connection's sign-in, under the connection's lifecycle guard: connect over
/// the adopted master, or clean up after a failure.
async fn handoff_connection(
    manager: &CrewManager,
    connection: &str,
    id: &str,
    controller: &str,
) -> Result<bool> {
    match handoff_locked(id, controller).await {
        Ok(adopted) => Ok(adopted),
        Err(cause) => {
            let keep_master = missing_bridge(&cause);
            if keep_master {
                if let Ok(session) = session(id, controller) {
                    session.adopted.store(true, Ordering::Release);
                    note_adopted(connection);
                }
            } else {
                let _ = manager.disconnect_locked(connection).await;
            }
            if CrewRefusal::find(&cause).is_some_and(|c| c.code() == refusal::NOT_CONNECTED) {
                // The person disconnected it, so nothing failed.
                return Err(cause);
            }
            let mut registry = manager.registry.lock().await;
            if let Some(entry) = registry.connections.iter_mut().find(|c| c.id == connection) {
                entry.last_error = Some(HANDOFF_FAILED_MESSAGE.into());
            }
            drop(registry);
            if keep_master {
                manager.note_error_code(connection, &cause, HANDOFF_FAILED_MESSAGE);
            }
            let failure = HandoffFailed::wrap(cause);
            if let Some(typed) = failure.downcast_ref::<HandoffFailed>() {
                tracing::warn!(connection = %connection, "{}", typed.log_message());
            }
            Err(failure)
        }
    }
}
/// [`handoff`] for a setup job's sign-in: adopt the exact owned master at the job's control
/// path, then tell the job.
async fn handoff_setup(id: &str, controller: &str, job_id: &str, target: &str) -> Result<bool> {
    let current = session(id, controller)?;
    let key = current.info.connection_id.clone();
    let manager = session_manager(&current)?;
    drop(current);
    let _lifecycle = manager.connection_guard(&key).await?;
    validate(id, controller).await?;
    let session = session(id, controller)?;
    if session.adopted.load(Ordering::Acquire) {
        return Ok(true);
    }
    let pid = session
        .runtime
        .lock()
        .unwrap()
        .as_ref()
        .context("Authentication terminal unavailable")?
        .pid;
    let control = session
        .plan
        .args
        .windows(2)
        .find(|args| args[0] == "-S")
        .context("Owned SSH control path missing")?[1]
        .clone();
    if !master_ready(&control, target, pid).await? {
        return Ok(false);
    }
    validate(id, controller).await?;
    {
        let sessions = SESSIONS.lock().unwrap();
        ensure!(
            sessions
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, &session)),
            "Authentication was cancelled during handoff"
        );
        ensure!(
            session.runtime.lock().unwrap().is_some(),
            "Authentication process ended during handoff"
        );
    }
    session.adopted.store(true, Ordering::Release);
    note_key_worked(&manager, &session);
    manager.sign_in_over(&key, true);
    super::setup::signed_in(job_id);
    Ok(true)
}
async fn handoff_locked(id: &str, controller: &str) -> Result<bool> {
    validate(id, controller).await?;
    let session = session(id, controller)?;
    if session.adopted.load(Ordering::Acquire) {
        return Ok(true);
    }
    let pid = session
        .runtime
        .lock()
        .unwrap()
        .as_ref()
        .context("Authentication terminal unavailable")?
        .pid;
    let control = session
        .plan
        .args
        .windows(2)
        .find(|args| args[0] == "-S")
        .context("Owned SSH control path missing")?[1]
        .clone();
    let target = manager()?
        .connection(&session.info.connection_id)
        .await?
        .ssh_target;
    if !master_ready(&control, &target, pid).await? {
        return Ok(false);
    }
    validate(id, controller).await?;
    // A person who signs in wants to be connected, unless they disconnected it since.
    let manager = manager()?;
    note_key_worked(&manager, &session);
    let connection = &session.info.connection_id;
    manager.signed_in_anew(connection);
    let asked = *session.used.lock().unwrap();
    let turn = manager.take_over_to_connect(connection, asked).await;
    manager.require_wanted(connection).await?;
    let connected = turn.connect(None).await?;
    let expected =
        Sha256::digest(serde_json::to_vec(&super::connection_binding(&connected)?)?).to_vec();
    ensure!(
        binding(&session.info.connection_id).await? == expected,
        "Connection changed during authentication handoff"
    );
    let sessions = SESSIONS.lock().unwrap();
    ensure!(
        sessions
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, &session)),
        "Authentication was cancelled during handoff"
    );
    ensure!(
        session.runtime.lock().unwrap().is_some(),
        "Authentication process ended during handoff"
    );
    *session.binding.lock().unwrap() = expected;
    session.adopted.store(true, Ordering::Release);
    drop(sessions);
    note_adopted(&session.info.connection_id);
    Ok(true)
}
/// The servers took this sign-in. Where the person had nothing to type, their key was enough.
fn note_key_worked(manager: &CrewManager, session: &AuthSession) {
    if !session.typed.load(Ordering::Acquire) {
        manager.key_worked(&session.logins);
    }
}
async fn master_ready(control: &str, target: &str, pid: u32) -> Result<bool> {
    use tokio::io::AsyncReadExt;
    let mut command = tokio::process::Command::new("ssh");
    command
        .args(["-F", "none", "-S", control, "-O", "check", target])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    crate::subprocess::prepare_agent_child_command(&mut command);
    let mut child = command.spawn()?;
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        let mut bytes = Vec::new();
        child
            .stderr
            .take()
            .context("SSH control response unavailable")?
            .take(4097)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(bytes.len() <= 4096, "SSH control response exceeded limit");
        let status = child.wait().await?;
        let text = std::str::from_utf8(&bytes).unwrap_or("").trim();
        Ok::<_, anyhow::Error>(status.success() && text == format!("Master running (pid={pid})"))
    })
    .await;
    match result {
        Ok(result) => result,
        Err(_) => Ok(false),
    }
}
/// Complete teardown under the same connection generation used for adoption.
pub async fn detach(id: &str, controller: &str) -> Result<()> {
    let current = session(id, controller)?;
    let connection = current.info.connection_id.clone();
    let manager = session_manager(&current)?;
    drop(current);
    let _lifecycle = manager.connection_guard(&connection).await?;
    let current = session(id, controller)?;
    if !current.adopted.load(Ordering::Acquire) {
        cancel(id, controller)?;
        manager.sign_in_over(&connection, false);
    }
    Ok(())
}
/// Stop a sign-in and disconnect its connection. A setup job's sign-in has no connection to
/// disconnect: stopping it ends its master, which is its terminal's own process.
pub async fn cancel_and_disconnect(id: &str, controller: &str) -> Result<()> {
    let current = session(id, controller)?;
    let connection = current.info.connection_id.clone();
    let manager = session_manager(&current)?;
    let setup = matches!(current.purpose, Purpose::Setup { .. });
    drop(current);
    let _turn = manager.take_over(&connection);
    let _lifecycle = manager.connection_guard(&connection).await?;
    session(id, controller)?;
    cancel(id, controller)?;
    manager.sign_in_over(&connection, false);
    if setup {
        return Ok(());
    }
    manager.disconnect_locked(&connection).await
}

// ---------------------------------------------------------------------------------------------
// Adoption: a sign-in a chat waits for (the owner's D1 ruling on AO-12)
// ---------------------------------------------------------------------------------------------

/// How many saved connections' sign-ins this process has adopted, raised by each one
/// ([`note_adopted`]). A chat's sign-in card waits on it ([`wait_adopted`]) rather than on the
/// session itself, which a cancel or a newer sign-in can remove.
static ADOPTIONS: LazyLock<tokio::sync::watch::Sender<u64>> =
    LazyLock::new(|| tokio::sync::watch::channel(0).0);
/// The count of [`ADOPTIONS`] at each connection's latest adoption.
static ADOPTED_AT: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
/// How many connections [`ADOPTED_AT`] remembers at once: more than this computer saves.
const ADOPTIONS_KEPT: usize = 256;

/// A saved connection's sign-in was adopted: its master is up and kept, so a connect may ride
/// it. Says nothing else: no session ID, controller or terminal output leaves here.
fn note_adopted(connection: &str) {
    let mut adopted = ADOPTED_AT.lock().unwrap_or_else(PoisonError::into_inner);
    if adopted.len() >= ADOPTIONS_KEPT && !adopted.contains_key(connection) {
        // The oldest adoption goes: a wait that began after it no longer needs it.
        let oldest = adopted
            .iter()
            .min_by_key(|(_, at)| **at)
            .map(|(id, _)| id.clone());
        if let Some(oldest) = oldest {
            adopted.remove(&oldest);
        }
    }
    let count = *ADOPTIONS.borrow() + 1;
    adopted.insert(connection.to_owned(), count);
    // Raised while the map is held, so a waiter woken by it always finds its entry.
    ADOPTIONS.send_replace(count);
}

/// The count of [`ADOPTIONS`] at `connection`'s latest adoption, if it has had one.
fn adopted_at(connection: &str) -> Option<u64> {
    ADOPTED_AT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(connection)
        .copied()
}

/// How [`wait_adopted`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdoptionWait {
    /// A sign-in to the connection was adopted after the wait began.
    Adopted,
    /// The deadline passed first.
    Deadline,
    /// The caller's token was cancelled first.
    Cancelled,
}

/// Wait for a person's sign-in to the saved connection `connection_id` to be adopted, as
/// [`handoff`] adopts one (a verified broker behind it, or a server with no Crew yet whose
/// master is kept), until `deadline` or until `cancel`. Only an adoption after this call counts:
/// the point it counts from is taken when it is called, not when the future is first polled, so
/// a caller takes it before showing the person a Sign in card and misses no adoption.
pub fn wait_adopted(
    connection_id: &str,
    deadline: tokio::time::Instant,
    cancel: tokio_util::sync::CancellationToken,
) -> impl std::future::Future<Output = AdoptionWait> + Send + 'static {
    let connection = connection_id.to_owned();
    let mut changes = ADOPTIONS.subscribe();
    let since = *changes.borrow_and_update();
    async move {
        loop {
            if adopted_at(&connection).is_some_and(|at| at > since) {
                return AdoptionWait::Adopted;
            }
            tokio::select! {
                changed = changes.changed() => {
                    // The sender is a static and never drops; were it gone, nothing could be
                    // adopted any more.
                    if changed.is_err() {
                        return AdoptionWait::Deadline;
                    }
                }
                () = tokio::time::sleep_until(deadline) => return AdoptionWait::Deadline,
                () = cancel.cancelled() => return AdoptionWait::Cancelled,
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Workspace admission (S3a)
// ---------------------------------------------------------------------------------------------

/// The `hello` capability of a broker that answers `enrollment.pending` and `auth.join`.
pub const JOIN_BY_NAME_CAPABILITY: &str = "join_by_name_v1";
/// The `hello` capability of a broker that answers `account.status` and `auth.account`, so a
/// computer signed in as an account joins, opens and adds itself again with no device code
/// (account ownership AO-4, AO-9).
pub const ACCOUNT_IDENTITY_CAPABILITY: &str = "account_identity_v1";
/// The staged device key a rejoin signs with until the workspace accepts it (AO-9).
fn staged_device_credential(id: &str) -> String {
    format!("device-next:{id}")
}
/// How the transport reports a broker's refusal: this prefix, then the error envelope as JSON.
const BROKER_REFUSAL_PREFIX: &str = "Crew broker refused request: ";
/// The longest join ID accepted from a broker (it is 128 random bits; this is generous).
const MAX_JOIN_ID_BYTES: usize = 128;
/// The longest connection name the save path accepts.
const MAX_CONNECTION_NAME_BYTES: usize = 120;
/// How long `ssh -G` may take to describe the host's SSH settings.
const SSH_RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);
/// The most output `ssh -G` may print before it is refused.
const SSH_RESOLVE_LIMIT: u64 = 1_048_576;
/// At most this many jump hosts are described in an invitation.
const MAX_JUMP_HOPS: usize = 16;

/// Invitation saves run one at a time, so a double-submitted paste finds the connection the
/// first one saved instead of minting a second device key (and so a second device code).
static INVITATION_SAVES: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(Default::default);

/// What the person chose on the Join screen, beside the pasted invitation. Everything is
/// optional: an absent value takes the invitation's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InvitationOverrides {
    /// The joiner's account name on the server. Default: the invitation's invited username.
    #[serde(default)]
    pub username: Option<String>,
    /// How this computer treats the workspace. Default: the workspace's own mode, else Private.
    #[serde(default)]
    pub mode: Option<ClusterMode>,
    /// Default: the invitation's institution.
    #[serde(default)]
    pub institution_id: Option<String>,
    #[serde(default)]
    pub advanced: InvitationAdvanced,
    /// The saved connection this save replaces: one the preview offered as
    /// `replaceable_connection_id` (same workspace, another login, never connected). It is
    /// removed, with its key, and the invitation saved in its place (W2-DMN-3).
    #[serde(default)]
    pub replace: Option<String>,
}

/// The Join screen's Advanced settings. None of them can change the pinned workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InvitationAdvanced {
    /// A server login from the person's own SSH settings (`hpc`, `bob@hpc.ucsf.edu`), used
    /// instead of `{username}@{server}`. With one, the invitation's port and jump host are not
    /// applied: the person's SSH settings for that login decide them.
    #[serde(default)]
    pub ssh_target: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub identity_file: Option<String>,
    /// A jump route. An empty string means none, even when the invitation suggests one.
    #[serde(default)]
    pub proxy_jump: Option<String>,
    /// This computer's name for the connection. Default: the workspace's name.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub remote_root: Option<String>,
    #[serde(default)]
    pub remote_execution: bool,
    /// What the connection's agents may do on the server (design OW-6). Default: `folder`.
    #[serde(default)]
    pub remote_access: RemoteAccess,
    /// A prepared hosting identity (`POST /crew/devices/prepare`), when a host saves their own
    /// workspace from what `biorouter-crew start` printed.
    #[serde(default)]
    pub preparation_id: Option<String>,
}

/// Where a previewed invitation came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InvitationSourceKind {
    /// A `brcrew1:` line, alone or inside the host's message.
    Invitation,
    /// The JSON `biorouter-crew status` prints.
    LegacyStatus,
}

/// Something saving still needs, which the invitation did not say and the person has not given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InvitationMissing {
    /// The joiner's username on the server.
    Username,
    /// The server's address (a legacy status JSON, or `start` output, names none).
    Server,
    /// An institution, which a Private connection requires.
    Institution,
}

/// A parsed invitation and what saving it would do. Labels are not authority: nothing here is
/// trusted until `hello` verifies against the pinned workspace key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct InvitationPreview {
    pub source: InvitationSourceKind,
    /// The pinned workspace: shown under Advanced only.
    pub workspace_id: String,
    pub socket_path: String,
    pub owner_uid: u32,
    /// SHA-256 of the workspace key, lowercase hex.
    pub workspace_key_fingerprint: String,
    /// The short form a person compares by eye (`3F2A 9C1E 77B0 D4E1`).
    pub fingerprint: String,
    pub workspace_name: Option<String>,
    /// How to name the workspace: its name, else "{host}'s workspace", else "a workspace".
    pub workspace_label: String,
    pub host_username: Option<String>,
    pub host_display_name: Option<String>,
    /// The workspace's own privacy mode, as the invitation states it.
    pub workspace_mode: Option<ClusterMode>,
    pub workspace_institution_id: Option<String>,
    /// The server named by the invitation.
    pub server: Option<String>,
    pub invitee_username: Option<String>,
    /// What saving would use: the username, the SSH login and route, and the privacy.
    pub username: Option<String>,
    pub ssh_target: Option<String>,
    pub port: Option<u16>,
    pub proxy_jump: Option<String>,
    pub mode: ClusterMode,
    pub institution_id: Option<String>,
    /// The chosen mode differs from the workspace's own.
    pub mode_differs: bool,
    /// The connection name saving would use.
    pub name: String,
    /// A connection on this computer that already pins this workspace, and is the one to use:
    /// it signs in as the login saving would use, or it has connected before.
    pub existing_connection_id: Option<String>,
    /// A connection on this computer that pins this workspace under another login and has
    /// never connected (someone else's invitation, say). Saving with `replace` set to it
    /// replaces it; it is never offered as the one to open (W2-DMN-3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaceable_connection_id: Option<String>,
    /// The invitation names one account, and this computer's SSH settings sign in to the
    /// server as another (W2-DMN-3). Only when the person typed no username and chose no
    /// server login of their own, and only a `User` their settings set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_mismatch: Option<LoginMismatch>,
    /// What saving still needs; empty when it can save.
    pub missing: Vec<InvitationMissing>,
    /// Another saved connection reaches the same server under a different institution, in
    /// people's words. Saving is still allowed; connecting would be refused, because one
    /// computer can't mix institutions on one server (T-52).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub institution_conflict: Option<String>,
    /// What to call the server on screen (D-ALIAS): the person's own SSH alias for the address
    /// saving would use, when one maps to it, else that address's host. Display only; `server`
    /// and `ssh_target` stay the invitation's resolved address. See [`super::server_label`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_label: Option<String>,
}

/// The invitation's account and the one this computer's SSH settings sign in as.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct LoginMismatch {
    /// The `User` the person's SSH settings give for this server.
    pub config_user: String,
    /// The account the invitation names.
    pub invitee: String,
}

/// The result of [`CrewManager::connection_from_invitation`].
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum InvitationOutcome {
    /// `preview: true`: nothing was saved.
    Preview(Box<InvitationPreview>),
    /// The saved connection (or the one already on this computer for the same workspace and
    /// settings).
    Saved(Box<Connection>),
}

/// Why an invitation was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InvitationRefusal {
    /// The pasted text is not a usable invitation; the invitation codec's own code.
    Unreadable(&'static str),
    /// A value the person typed or chose can't be used.
    InvalidChoice,
    /// Saving needs something neither the invitation nor the person gave.
    Missing(InvitationMissing),
    /// This computer already pins a different identity for the same workspace ID. Never
    /// re-pinned from a paste.
    IdentityConflict,
    /// This computer already has the workspace, with different settings.
    AlreadySaved,
}

/// A refused invitation. [`fmt::Display`] is a plain sentence that never echoes the pasted text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvitationRefused {
    reason: InvitationRefusal,
    message: String,
    connection_id: Option<String>,
}

impl InvitationRefused {
    fn new(reason: InvitationRefusal, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            connection_id: None,
        }
    }
    fn choice(message: impl Into<String>) -> Self {
        Self::new(InvitationRefusal::InvalidChoice, message)
    }
    /// `crew_invitation_invalid` for anything wrong with the paste or the choices,
    /// `crew_invitation_conflict` for a different pinned identity, `crew_connection_exists` for
    /// the same workspace saved with other settings.
    pub fn api_code(&self) -> &'static str {
        match self.reason {
            InvitationRefusal::Unreadable(_)
            | InvitationRefusal::InvalidChoice
            | InvitationRefusal::Missing(_) => "crew_invitation_invalid",
            InvitationRefusal::IdentityConflict => "crew_invitation_conflict",
            InvitationRefusal::AlreadySaved => "crew_connection_exists",
        }
    }
    pub fn reason(&self) -> InvitationRefusal {
        self.reason
    }
    /// The saved connection a conflict or duplicate concerns.
    pub fn connection_id(&self) -> Option<&str> {
        self.connection_id.as_deref()
    }
}

impl fmt::Display for InvitationRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for InvitationRefused {}

/// The invitation a host sends: the whole message, and its `brcrew1:` line alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct InvitationText {
    pub message: String,
    pub line: String,
}

/// Where this computer stands in joining a workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JoinState {
    /// Invited; the host has not approved this computer's code yet.
    Invited,
    /// The host approved a code; [`CrewManager::join`] can claim.
    Approved,
    /// The host approved a code, and this computer's claim was refused under it.
    CodeMismatch,
    /// This account has no invitation and is not a member.
    NotInvited,
    Expired,
    /// This computer's key is a member's device.
    Joined,
    /// The workspace does not support joining by invitation (`join_by_name_v1` absent).
    Unsupported,
    /// The account may join with this computer's key, with no code (AO-9): it is invited, or
    /// it is the host or a member and the workspace does not know this computer's device.
    /// Never joins by itself; [`CrewManager::join`] joins on it.
    Ready,
    /// The workspace removed this account (AO-9).
    Removed,
}

/// A person named in a join status. Labels only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct JoinPerson {
    pub username: String,
    /// The username when they set no display name of their own.
    pub display_name: String,
}

/// The join status the Join screen shows.
///
/// `code` is computed on this computer from its saved device key and the pinned workspace key.
/// It is never read from the workspace's answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct JoinStatus {
    pub status: JoinState,
    /// This computer's device code (`7QK2-M9XA-3JTP-WZ4D`), while invited, approved or refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inviter: Option<JoinPerson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    /// When the invitation expires (seconds since the Unix epoch).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// The invitation adds this computer to an existing member.
    pub add_device: bool,
}

impl JoinStatus {
    fn bare(status: JoinState, workspace_name: Option<String>) -> Self {
        Self {
            status,
            code: None,
            inviter: None,
            workspace_name,
            expires_at: None,
            add_device: false,
        }
    }
}

/// What a workspace knows about the account a bridge signs in as (`account.status`, AO-3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountRole {
    /// The account the workspace's server runs as, even before its first device.
    Host,
    Member,
    /// A pending join names the account, live or expired.
    Invited,
    Removed,
    /// None of these.
    None,
}

impl AccountRole {
    /// The host or a member: the workspace still counts the account in.
    pub fn is_member(self) -> bool {
        matches!(self, Self::Host | Self::Member)
    }
    fn read(word: &str) -> Option<Self> {
        Some(match word {
            "host" => Self::Host,
            "member" => Self::Member,
            "invited" => Self::Invited,
            "removed" => Self::Removed,
            "none" => Self::None,
            _ => return None,
        })
    }
}

/// The workspace's answer to `account.status` (AO-3), read about the account the bridge signs
/// in as and nothing else. Unsigned: it chooses which card to show and which words to use, and
/// the workspace still decides every join itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct AccountStatus {
    pub role: AccountRole,
    /// The workspace's name as the answer gives it; a signed `hello`'s name is preferred
    /// wherever both are known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    /// The account's username as the workspace stored it; absent for [`AccountRole::None`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The host principal's stored username; absent before the host has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_username: Option<String>,
    /// Who invited the account, with [`AccountRole::Invited`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invited_by: Option<JoinPerson>,
    /// When the invitation expires (seconds since the Unix epoch), with [`AccountRole::Invited`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// The invitation expired.
    pub expired: bool,
    /// How many devices the account has, for the host or a member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub devices: Option<u64>,
    /// How many live connections the server holds from other accounts; told only to the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub others_connected: Option<u64>,
}

/// The longest workspace name accepted from an unsigned answer.
const MAX_ANSWER_NAME_BYTES: usize = 256;

impl AccountStatus {
    /// `account.status`'s answer, refused when its role is not one of the five. Every other
    /// field that is missing, of another type or not plain text is left out.
    pub(super) fn read(answer: &Value) -> Result<Self> {
        let role = answer["role"]
            .as_str()
            .and_then(AccountRole::read)
            .context(
                "The workspace's account status names no role this version of Biorouter knows",
            )?;
        let username = |value: &Value| {
            value
                .as_str()
                .filter(|name| {
                    biorouter_crew::valid_username(name) && !name.chars().any(char::is_control)
                })
                .map(str::to_owned)
        };
        Ok(Self {
            role,
            workspace_name: answer["workspace_name"]
                .as_str()
                .filter(|name| {
                    name.len() <= MAX_ANSWER_NAME_BYTES
                        && biorouter_crew::workspace_name_valid(name)
                })
                .map(str::to_owned),
            username: username(&answer["username"]),
            host_username: username(&answer["host_username"]),
            invited_by: join_person(&answer["invited_by"]),
            expires_at: answer["expires_at"].as_u64(),
            expired: answer["expired"].as_bool() == Some(true),
            devices: answer["devices"].as_u64(),
            others_connected: answer["others_connected"].as_u64(),
        })
    }
}

/// How the workspace admitted this computer's key (`auth.account`'s `admitted`, AO-2). Shown,
/// never relied on: a retried request answers `device` whatever the first one did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountAdmission {
    /// A device of an account the workspace already counted in.
    Device,
    /// The host's first device.
    Host,
    /// The account's pending invitation, now taken.
    Invitation,
}

/// The device the workspace removed to keep the account within its device cap (AO-2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct EvictedDevice {
    /// The grouped 16-hex fingerprint (`3F2A 9C1E 77B0 D4E1`).
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<u64>,
}

/// What [`CrewManager::account_join`] and [`CrewManager::rejoin`] answer: the join status
/// (always [`JoinState::Joined`]) and what the workspace said about the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct AccountJoined {
    pub status: JoinStatus,
    /// [`AccountRole::Host`] or [`AccountRole::Member`].
    pub role: AccountRole,
    /// The account as the workspace knows it, when its answer named it readably.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub principal: Option<JoinPerson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admitted: Option<AccountAdmission>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evicted_device: Option<EvictedDevice>,
}

impl AccountJoined {
    /// `auth.account`'s answer, for a key whose device ID is `device_id`. Refused when the
    /// answer names another device or no role a member holds.
    fn read(answer: &Value, device_id: &str, workspace_name: Option<String>) -> Result<Self> {
        ensure!(
            answer["device_id"]
                .as_str()
                .is_none_or(|device| device == device_id),
            "The workspace's answer names a different computer. Check your join status."
        );
        let role = answer["role"]
            .as_str()
            .and_then(AccountRole::read)
            .filter(|role| role.is_member())
            .unwrap_or(AccountRole::Member);
        let admitted = answer["admitted"]
            .as_str()
            .and_then(|word| serde_json::from_value(json!(word)).ok());
        let evicted_device = answer["evicted_device"]["fingerprint"]
            .as_str()
            .filter(|fingerprint| grouped_fingerprint_shape(fingerprint))
            .map(|fingerprint| EvictedDevice {
                fingerprint: fingerprint.to_owned(),
                added_at: answer["evicted_device"]["added_at"].as_u64(),
            });
        let workspace_name = workspace_name.or_else(|| {
            answer["workspace"]["name"]
                .as_str()
                .filter(|name| {
                    name.len() <= MAX_ANSWER_NAME_BYTES
                        && biorouter_crew::workspace_name_valid(name)
                })
                .map(str::to_owned)
        });
        Ok(Self {
            status: JoinStatus::bare(JoinState::Joined, workspace_name),
            role,
            principal: join_person(&answer["principal"]),
            admitted,
            evicted_device,
        })
    }
}

/// Whether `text` has the shape of a grouped device fingerprint: four groups of four uppercase
/// hex digits, as the workspace's snapshot shows them.
pub(super) fn grouped_fingerprint_shape(text: &str) -> bool {
    text.len() == 19
        && text.split(' ').count() == 4
        && text.split(' ').all(|group| {
            group.len() == 4
                && group
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        })
}

/// Why [`CrewManager::join`] did not join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JoinRefusal {
    Unsupported,
    /// The host has not approved this computer's code yet.
    NotApproved,
    CodeMismatch,
    NotInvited,
    Expired,
    /// The host replaced the invitation.
    Replaced,
    /// The server account changed since the host invited it.
    AccountChanged,
    /// This computer's key is already a device of the workspace.
    DeviceConflict,
    /// Another active member has this username.
    IdentityConflict,
    /// The workspace removed this account (AO-9).
    Removed,
    /// Any other refusal from the workspace.
    Refused,
}

impl JoinRefusal {
    fn from_broker_code(code: &str) -> Self {
        match code {
            "code_mismatch" => Self::CodeMismatch,
            // `not_member` is the account join's word for an account nobody invited (AO-2).
            "not_invited" | "not_member" => Self::NotInvited,
            "removed" => Self::Removed,
            "join_expired" => Self::Expired,
            "join_changed" => Self::Replaced,
            "account_changed" => Self::AccountChanged,
            "device_conflict" => Self::DeviceConflict,
            "identity_conflict" => Self::IdentityConflict,
            "unsupported" => Self::Unsupported,
            _ => Self::Refused,
        }
    }
    fn from_state(state: JoinState) -> Option<Self> {
        match state {
            JoinState::Invited => Some(Self::NotApproved),
            JoinState::CodeMismatch => Some(Self::CodeMismatch),
            JoinState::NotInvited => Some(Self::NotInvited),
            JoinState::Expired => Some(Self::Expired),
            JoinState::Unsupported => Some(Self::Unsupported),
            JoinState::Removed => Some(Self::Removed),
            JoinState::Approved | JoinState::Joined | JoinState::Ready => None,
        }
    }
    pub fn api_code(self) -> &'static str {
        match self {
            Self::Unsupported => "crew_join_unsupported",
            Self::NotApproved => "crew_join_not_approved",
            Self::CodeMismatch => "crew_join_code_mismatch",
            Self::NotInvited => "crew_join_not_invited",
            Self::Expired => "crew_join_expired",
            Self::Replaced => "crew_join_replaced",
            Self::AccountChanged => "crew_join_account_changed",
            Self::DeviceConflict => "crew_join_device_conflict",
            Self::IdentityConflict => "crew_join_identity_conflict",
            Self::Removed => "crew_join_removed",
            Self::Refused => "crew_join_refused",
        }
    }
    /// The sentence a person reads. [`Self::Removed`] names the workspace when the refusal
    /// knows it ([`JoinRefused`]'s `Display`); this is its sentence when it does not.
    fn message(self) -> &'static str {
        match self {
            Self::Unsupported => "This workspace's server doesn't support joining by invitation yet. Ask your host for an invitation token instead.",
            Self::NotApproved => "Your host hasn't let this computer in yet. Send them the code shown on your screen.",
            Self::CodeMismatch => "The code your host entered doesn't match this computer. Send them the code shown on your screen again.",
            Self::NotInvited => "You're not invited to this workspace yet. Ask your host to invite you.",
            Self::Expired => "This invitation expired. Ask your host to invite you again.",
            Self::Replaced => "Your host sent a new invitation. Check your join status and try again.",
            Self::AccountChanged => "Your account on the server changed since your host invited it. Ask your host to invite you again.",
            Self::DeviceConflict => "This computer's key is already in this workspace.",
            Self::IdentityConflict => "Another member of this workspace already has your username. Ask your host to remove the old account first.",
            Self::Removed => "You were removed from this workspace. Ask a member to invite you again.",
            Self::Refused => "The workspace didn't let this computer join.",
        }
    }
}

/// A join the workspace (or this computer, before asking it) refused. [`fmt::Display`] is a
/// plain sentence chosen here; the workspace's own words, which are unauthenticated, are kept
/// apart in [`Self::broker_message`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinRefused {
    refusal: JoinRefusal,
    broker_message: Option<String>,
    /// The workspace as a person calls it, for the sentences that name it (AO-9's removal).
    workspace: Option<String>,
    /// What the host reads in place of [`JoinRefusal::IdentityConflict`]'s sentence, which
    /// tells it to ask the host: built only by [`host_identity_conflict`], from names it checked.
    host_sentence: Option<String>,
}

impl JoinRefused {
    /// A refusal decided here, before asking the workspace, naming `workspace` where the
    /// sentence does.
    fn error_in(refusal: JoinRefusal, workspace: &str) -> anyhow::Error {
        anyhow::Error::new(Self {
            refusal,
            broker_message: None,
            workspace: Some(workspace.to_owned()),
            host_sentence: None,
        })
    }
    pub fn refusal(&self) -> JoinRefusal {
        self.refusal
    }
    pub fn api_code(&self) -> &'static str {
        self.refusal.api_code()
    }
    /// The workspace's refusal text, for logs only.
    pub fn broker_message(&self) -> Option<&str> {
        self.broker_message.as_deref()
    }
}

impl fmt::Display for JoinRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(sentence) = &self.host_sentence {
            return f.write_str(sentence);
        }
        match (self.refusal, &self.workspace) {
            (JoinRefusal::Removed, Some(workspace)) => write!(
                f,
                "You were removed from {workspace}. Ask a member to invite you again."
            ),
            _ => f.write_str(self.refusal.message()),
        }
    }
}

impl std::error::Error for JoinRefused {}

/// What the host reads when the workspace refuses its own account with `identity_conflict`:
/// the workspace will not follow the account's new name onto one another member uses (D3).
/// Only the host can remove that member, so "ask your host" would send it to itself. The
/// workspace's own sentence ([`host_rename_sentence`]) is shown when it parses, else one
/// written here for `workspace`.
fn host_identity_conflict(message: &str, workspace: &str) -> String {
    host_rename_sentence(message).unwrap_or_else(|| {
        format!(
            "Another member of {workspace} already uses the name your account on the server has now, so Crew can't let you in as its host. Rename the account back on the server, then try again."
        )
    })
}

/// The broker's refusal of a followed host rename, as the broker words it (D3):
///
/// "Crew can't follow this account's new name, @{new}, because @{other} already uses it in
/// {workspace}. Rename the account back to @{old} on the server and remove @{other} from
/// {workspace} before renaming it again."
///
/// `None` unless `message` is exactly that sentence (after its `identity_conflict:` code), with
/// account names of printable ASCII and a valid workspace name (or "this workspace") in it.
/// The sentence is rebuilt from those names alone, because the workspace's words are
/// unauthenticated: no other text of its answer reaches a person.
fn host_rename_sentence(message: &str) -> Option<String> {
    let text = message.trim();
    let text = text
        .strip_prefix("identity_conflict:")
        .map_or(text, str::trim_start);
    let rest = text.strip_prefix("Crew can't follow this account's new name, @")?;
    let (new, rest) = rest.split_once(", because @")?;
    let (other, rest) = rest.split_once(" already uses it in ")?;
    let (workspace, rest) = rest.split_once(". Rename the account back to @")?;
    let (old, rest) = rest.split_once(" on the server and remove @")?;
    let (other_again, rest) = rest.split_once(" from ")?;
    let workspace_again = rest.strip_suffix(" before renaming it again.")?;
    let account = |name: &str| {
        biorouter_crew::valid_username(name) && name.bytes().all(|b| b.is_ascii_graphic())
    };
    (account(new)
        && account(other)
        && account(old)
        && other == other_again
        && workspace == workspace_again
        && (workspace == "this workspace" || biorouter_crew::workspace_name_valid(workspace)))
    .then(|| {
        format!(
            "Crew can't follow this account's new name, @{new}, because @{other} already uses it in {workspace}. Rename the account back to @{old} on the server and remove @{other} from {workspace} before renaming it again."
        )
    })
}

/// The workspace's refusal as the transport reports it: the envelope's `code` and `message`.
/// `None` for anything else (an SSH failure, a local check).
fn broker_refusal(error: &anyhow::Error) -> Option<(String, String)> {
    let text = error.to_string();
    let envelope: Value = serde_json::from_str(text.strip_prefix(BROKER_REFUSAL_PREFIX)?).ok()?;
    Some((
        envelope.get("code")?.as_str()?.to_owned(),
        envelope.get("message")?.as_str()?.to_owned(),
    ))
}

fn cluster_mode(mode: &biorouter_crew::Mode) -> ClusterMode {
    match mode {
        biorouter_crew::Mode::Private => ClusterMode::Private,
        biorouter_crew::Mode::Public => ClusterMode::Public,
    }
}

fn crew_mode(mode: ClusterMode) -> biorouter_crew::Mode {
    match mode {
        ClusterMode::Private => biorouter_crew::Mode::Private,
        ClusterMode::Public => biorouter_crew::Mode::Public,
    }
}

/// `value` cut to at most `limit` bytes on a character boundary.
fn truncate_bytes(value: &str, limit: usize) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if out.len() + c.len_utf8() > limit {
            break;
        }
        out.push(c);
    }
    out
}

/// A typed person's username: one leading `@` stripped, then the account-name rules.
fn typed_username(typed: &str, server: Option<&str>) -> Result<String, InvitationRefused> {
    let name = typed.strip_prefix('@').unwrap_or(typed);
    if biorouter_crew::valid_username(name) {
        Ok(name.to_owned())
    } else {
        Err(InvitationRefused::choice(format!(
            "Type your username on {}, with no spaces, slashes or colons.",
            server.unwrap_or("the server")
        )))
    }
}

fn same_workspace_id(saved: &str, invited: &str) -> bool {
    match (uuid::Uuid::parse_str(saved), uuid::Uuid::parse_str(invited)) {
        (Ok(saved), Ok(invited)) => saved == invited,
        _ => false,
    }
}

/// The saved connection that already pins this invitation's workspace, if any. A saved
/// connection with the same workspace ID but another key, socket or host is a conflict: a paste
/// never re-pins a workspace.
fn saved_match(
    connections: &[Connection],
    invitation: &WorkspaceInvitation,
) -> Result<Option<Connection>, InvitationRefused> {
    let mut found = None;
    for saved in connections
        .iter()
        .filter(|saved| same_workspace_id(&saved.workspace_id, &invitation.workspace_id))
    {
        if !saved
            .workspace_public_key
            .eq_ignore_ascii_case(&invitation.workspace_public_key)
            || saved.socket_path != invitation.socket_path
            || saved.owner_uid != invitation.owner_uid
        {
            let mut refused = InvitationRefused::new(
                InvitationRefusal::IdentityConflict,
                format!(
                    "This invitation doesn't match \u{201c}{}\u{201d}, which this computer already has for the same workspace. Ask your host to send it again, and compare the fingerprint.",
                    super::plain_label(&saved.name)
                ),
            );
            refused.connection_id = Some(saved.id.clone());
            return Err(refused);
        }
        if found.is_none() {
            found = Some(saved.clone());
        }
    }
    Ok(found)
}

/// Whether an existing connection already has what saving `input` would give it. The name, the
/// remote folder and agent execution are this computer's own choices and are not compared.
fn same_settings(existing: &Connection, input: &SaveConnection) -> bool {
    existing.ssh_target == input.ssh_target
        && existing.port == input.port
        && existing.identity_file == input.identity_file
        && existing.proxy_jump == input.proxy_jump
        && existing.mode == input.mode
        && existing.institution_id == input.institution_id
}

/// A parsed invitation, resolved against the person's choices and this computer's connections.
struct InvitationPlan {
    preview: InvitationPreview,
    save: SaveConnection,
    existing: Option<Connection>,
    /// See [`InvitationPreview::replaceable_connection_id`].
    replaceable: Option<Connection>,
}

/// The SSH login and route saving would use.
struct PlannedRoute {
    username: Option<String>,
    ssh_target: Option<String>,
    port: Option<u16>,
    proxy_jump: Option<String>,
}

impl PlannedRoute {
    /// The same login under the person's own name for it (G5): its port is the entry's, and
    /// so is its route when it sets one; otherwise the invitation's jump host hint stays. A
    /// connection already saved for the workspace under the planned login keeps it, so pasting
    /// again finds that connection rather than a conflict.
    fn under_own_alias(mut self, alias: Option<&OwnAlias>, saved: Option<&Connection>) -> Self {
        let Some(alias) = alias else {
            return self;
        };
        if saved.is_some_and(|saved| self.ssh_target.as_deref() == Some(saved.ssh_target.as_str()))
        {
            return self;
        }
        self.ssh_target = Some(alias.name.clone());
        self.port = None;
        if alias.sets_route {
            self.proxy_jump = None;
        }
        self
    }
}

/// G5: the person's own `Host` entry for the login an invitation would save, when they chose
/// no server login, port or jump host and the server is not this machine. A choice of theirs,
/// or loopback on the server itself, is kept exactly as planned.
async fn own_alias(
    invitation: &WorkspaceInvitation,
    overrides: &InvitationOverrides,
    here: bool,
) -> Option<OwnAlias> {
    let advanced = &overrides.advanced;
    let typed_login = advanced
        .ssh_target
        .as_deref()
        .is_some_and(|alias| !alias.trim().is_empty());
    if here || typed_login || advanced.port.is_some() || advanced.proxy_jump.is_some() {
        return None;
    }
    let route = planned_route(invitation, overrides, here).ok()?;
    own_alias_for_login(route.ssh_target.as_deref()?, route.port).await
}

/// The SSH login and route saving would use. `here`: the invitation's server is this machine
/// ([`super::local_host`]), so the route is `localhost`, with no jump host unless the person
/// typed one (W2-DMN-2). A login the person chose is theirs either way.
fn planned_route(
    invitation: &WorkspaceInvitation,
    overrides: &InvitationOverrides,
    here: bool,
) -> Result<PlannedRoute, InvitationRefused> {
    let server = invitation.ssh_host.as_deref();
    let advanced = &overrides.advanced;
    let username = match overrides.username.as_deref().map(str::trim) {
        Some(typed) if !typed.is_empty() => Some(typed_username(typed, server)?),
        _ => invitation.invitee_username.clone(),
    };
    let alias = advanced
        .ssh_target
        .as_deref()
        .map(str::trim)
        .filter(|alias| !alias.is_empty());
    if alias.is_some_and(|alias| !safe_atom(alias)) {
        return Err(InvitationRefused::choice(
            "Type a server login from your SSH settings, like hpc or bob@hpc.ucsf.edu.",
        ));
    }
    // On the server itself, the member signs in to their own account over loopback: the
    // invitation's address and jump host are for reaching the server from elsewhere.
    let server = if here && alias.is_none() && server.is_some() {
        Some("localhost")
    } else {
        server
    };
    let ssh_target = match (alias, &username, server) {
        (Some(alias), _, _) => Some(alias.to_owned()),
        (None, Some(user), Some(host)) => {
            let target = format!("{user}@{host}");
            if !safe_atom(&target) {
                return Err(InvitationRefused::choice(format!(
                    "@{user} can't be used as an SSH login. Set a server login under Advanced instead."
                )));
            }
            Some(target)
        }
        _ => None,
    };
    if advanced.port == Some(0) {
        return Err(InvitationRefused::choice(
            "Choose a port between 1 and 65535.",
        ));
    }
    let jump = match advanced.proxy_jump.as_deref().map(str::trim) {
        Some("") => None,
        Some(route) => {
            if !route.split(',').all(safe_atom) {
                return Err(InvitationRefused::choice(
                    "Type jump hosts as host names separated by commas, like gateway.ucsf.edu.",
                ));
            }
            Some(route.to_owned())
        }
        // The invitation's hints describe its own server; a login from the person's SSH
        // settings brings its own port and route, and this machine needs no jump host.
        None if alias.is_none() && !here => invitation.proxy_jump.clone(),
        None => None,
    };
    let port = match (advanced.port, alias) {
        (Some(port), _) => Some(port),
        (None, None) => invitation.ssh_port,
        (None, Some(_)) => None,
    };
    Ok(PlannedRoute {
        username,
        ssh_target,
        port,
        proxy_jump: jump,
    })
}

/// The connection name saving would use: the person's, else the workspace's, qualified by the
/// server when another saved connection already has that name.
fn planned_name(
    invitation: &WorkspaceInvitation,
    advanced: &InvitationAdvanced,
    route: &PlannedRoute,
    connections: &[Connection],
    existing: Option<&Connection>,
) -> Result<String, InvitationRefused> {
    if let Some(name) = advanced.name.as_deref().map(str::trim) {
        if !name.is_empty() {
            if name.len() > MAX_CONNECTION_NAME_BYTES {
                return Err(InvitationRefused::choice(
                    "Connection names can be at most 120 characters.",
                ));
            }
            return Ok(name.to_owned());
        }
    }
    let base = invitation
        .workspace_name
        .clone()
        .unwrap_or_else(|| crew_invitation::workspace_label(invitation));
    let taken = connections
        .iter()
        .any(|saved| existing.is_none_or(|existing| existing.id != saved.id) && saved.name == base);
    let server = invitation
        .ssh_host
        .as_deref()
        .or(route.ssh_target.as_deref())
        .filter(|_| taken);
    Ok(truncate_bytes(
        &match server {
            Some(server) => format!("{base} \u{2014} {server}"),
            None => base,
        },
        MAX_CONNECTION_NAME_BYTES,
    ))
}

/// The ordinary save path's input: the four pinned fields exactly as the invitation states them,
/// everything else from the plan.
fn save_input(
    invitation: &WorkspaceInvitation,
    advanced: &InvitationAdvanced,
    route: &PlannedRoute,
    name: String,
    mode: ClusterMode,
    institution_id: Option<String>,
) -> SaveConnection {
    SaveConnection {
        preparation_id: advanced.preparation_id.clone(),
        name,
        ssh_target: route.ssh_target.clone().unwrap_or_default(),
        port: route.port,
        identity_file: advanced.identity_file.clone(),
        proxy_jump: route.proxy_jump.clone(),
        socket_path: invitation.socket_path.clone(),
        owner_uid: invitation.owner_uid,
        workspace_id: invitation.workspace_id.clone(),
        workspace_public_key: invitation.workspace_public_key.clone(),
        remote_root: advanced.remote_root.clone(),
        remote_execution: advanced.remote_execution,
        remote_access: advanced.remote_access,
        cluster_connection_id: None,
        mode,
        institution_id,
    }
}

/// The saved connection pinning this workspace as the one to reuse, or as one to replace: a
/// connection under another login than `route`'s that never connected (a paste of someone
/// else's invitation) is not the one to open, and is offered for replacement (W2-DMN-3).
fn reusable_or_replaceable(
    matched: Option<Connection>,
    route: &PlannedRoute,
) -> (Option<Connection>, Option<Connection>) {
    match matched {
        Some(saved)
            if saved.node_id.is_none()
                && route
                    .ssh_target
                    .as_deref()
                    .is_some_and(|planned| planned != saved.ssh_target) =>
        {
            (None, Some(saved))
        }
        other => (other, None),
    }
}

/// `own_alias`: the person's own `Host` entry for the planned login ([`own_alias`]), which
/// [`PlannedRoute::under_own_alias`] saves in its place.
fn plan_invitation(
    parsed: &ParsedInvitation,
    overrides: &InvitationOverrides,
    connections: &[Connection],
    here: bool,
    own_alias: Option<&OwnAlias>,
) -> Result<InvitationPlan, InvitationRefused> {
    let invitation = &parsed.invitation;
    let advanced = &overrides.advanced;
    let route = planned_route(invitation, overrides, here)?;
    if let Some(identity) = &advanced.identity_file {
        if !std::path::Path::new(identity).is_absolute() || identity.contains('\n') {
            return Err(InvitationRefused::choice(
                "Choose the identity file by its full path.",
            ));
        }
    }
    let workspace_mode = invitation.mode.as_ref().map(cluster_mode);
    let mode = overrides.mode.or(workspace_mode).unwrap_or_default();
    let institution_id = match overrides.institution_id.as_deref().map(str::trim) {
        Some(typed) if !typed.is_empty() => Some(institution::normalize(typed).map_err(|_| {
            InvitationRefused::choice(
                "Type an institution as lowercase letters, numbers, - or _, like ucsf.",
            )
        })?),
        _ => invitation.institution_id.clone(),
    };
    let mut missing = Vec::new();
    if route.ssh_target.is_none() {
        if route.username.is_none() {
            missing.push(InvitationMissing::Username);
        }
        if invitation.ssh_host.is_none() {
            missing.push(InvitationMissing::Server);
        }
    }
    if mode == ClusterMode::Private && institution_id.is_none() {
        missing.push(InvitationMissing::Institution);
    }
    let matched = saved_match(connections, invitation)?;
    let route = route.under_own_alias(own_alias, matched.as_ref());
    let (existing, replaceable) = reusable_or_replaceable(matched, &route);
    let name = planned_name(
        invitation,
        advanced,
        &route,
        connections,
        existing.as_ref().or(replaceable.as_ref()),
    )?;
    let fingerprint = crew_invitation::workspace_key_fingerprint(&invitation.workspace_public_key)
        .ok_or_else(|| {
            InvitationRefused::new(
                InvitationRefusal::Unreadable("invitation_invalid_field"),
                "This invitation has an invalid workspace key. Ask your host to copy it again.",
            )
        })?;
    let save = save_input(
        invitation,
        advanced,
        &route,
        name.clone(),
        mode,
        institution_id.clone(),
    );
    let preview = InvitationPreview {
        source: match parsed.source {
            crew_invitation::InvitationSource::Invitation => InvitationSourceKind::Invitation,
            crew_invitation::InvitationSource::LegacyStatus => InvitationSourceKind::LegacyStatus,
        },
        workspace_id: invitation.workspace_id.clone(),
        socket_path: invitation.socket_path.clone(),
        owner_uid: invitation.owner_uid,
        fingerprint: crew_invitation::grouped_fingerprint(&fingerprint),
        workspace_key_fingerprint: fingerprint,
        workspace_name: invitation.workspace_name.clone(),
        workspace_label: crew_invitation::workspace_label(invitation),
        host_username: invitation.host_username.clone(),
        host_display_name: invitation.host_display_name.clone(),
        workspace_mode,
        workspace_institution_id: invitation.institution_id.clone(),
        server: invitation.ssh_host.clone(),
        invitee_username: invitation.invitee_username.clone(),
        username: route.username,
        ssh_target: route.ssh_target,
        port: route.port,
        proxy_jump: route.proxy_jump,
        mode,
        institution_id,
        mode_differs: workspace_mode.is_some_and(|workspace| workspace != mode),
        name,
        existing_connection_id: existing.as_ref().map(|saved| saved.id.clone()),
        replaceable_connection_id: replaceable.as_ref().map(|saved| saved.id.clone()),
        login_mismatch: None,
        missing,
        institution_conflict: None,
        server_label: None,
    };
    Ok(InvitationPlan {
        preview,
        save,
        existing,
        replaceable,
    })
}

fn missing_refusal(missing: InvitationMissing, preview: &InvitationPreview) -> InvitationRefused {
    let server = preview.server.as_deref().unwrap_or("the server");
    InvitationRefused::new(
        InvitationRefusal::Missing(missing),
        match missing {
            InvitationMissing::Username => format!("Type your username on {server}."),
            InvitationMissing::Server => {
                "This invitation doesn't name its server. Add a server login under Advanced."
                    .to_owned()
            }
            InvitationMissing::Institution => {
                "Choose the institution for this private workspace, like ucsf.".to_owned()
            }
        },
    )
}

/// What `enrollment.pending` said about an invited account. Unauthenticated: it chooses which
/// card to show, never the code.
struct PendingInvitation {
    join_id: String,
    workspace_name: Option<String>,
    inviter: Option<JoinPerson>,
    add_device: bool,
    approved: bool,
    expires_at: Option<u64>,
    expired: bool,
    /// Some claim for this account was refused `code_mismatch` under the host's current
    /// approval. Not necessarily this computer's: the broker keeps one per join, and a join
    /// belongs to an account, not to a device. See [`RefusedClaim`].
    last_refusal: bool,
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

impl PendingInvitation {
    /// `Ok(None)` for `{"invited": false}`. Anything malformed is refused rather than guessed.
    fn read(answer: &Value) -> Result<Option<Self>> {
        let invalid = || {
            anyhow::anyhow!(
                "The workspace sent a join status Biorouter can't read. Try again, or ask your host to update Crew on the server."
            )
        };
        let flag = |field: &str| match answer.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(value)) => Ok(Some(*value)),
            Some(_) => Err(invalid()),
        };
        if !flag("invited")?.ok_or_else(invalid)? {
            return Ok(None);
        }
        let join_id = answer["join_id"]
            .as_str()
            .filter(|id| {
                (1..=MAX_JOIN_ID_BYTES).contains(&id.len())
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
            .ok_or_else(invalid)?
            .to_owned();
        let expires_at = match answer.get("expires_at") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().ok_or_else(invalid)?),
        };
        let expired = match flag("expired")? {
            Some(expired) => expired,
            None => expires_at.is_some_and(|at| at <= now_seconds()),
        };
        Ok(Some(Self {
            join_id,
            workspace_name: answer["workspace_name"]
                .as_str()
                .filter(|name| biorouter_crew::workspace_name_valid(name))
                .map(str::to_owned),
            inviter: join_person(&answer["inviter"]),
            add_device: flag("add_device")?.unwrap_or(false),
            approved: flag("approved")?.unwrap_or(false),
            expires_at,
            expired,
            last_refusal: answer["last_refusal"].as_str() == Some("code_mismatch"),
        }))
    }
    /// The state, given whether this computer's own claim was refused under the current
    /// approval ([`CrewManager::refused_here`]). The join-wide `last_refusal` alone never makes
    /// a `code_mismatch`: it may be another device's.
    fn state(&self, refused_here: bool) -> JoinState {
        if self.expired {
            JoinState::Expired
        } else if refused_here {
            JoinState::CodeMismatch
        } else if self.approved {
            JoinState::Approved
        } else {
            JoinState::Invited
        }
    }
}

/// This computer's own `auth.join` that the workspace refused `code_mismatch`, per connection.
///
/// The broker's `last_refusal` cannot say whose claim it refused. It is kept per join, and a
/// join belongs to an account (a UID), not to a device: the broker sets it whenever *any* claim
/// for the account is refused, and reports it for as long as the host's approval is unchanged.
/// Another computer of the same account, or a same-account process in the bridge path, can set
/// it under an approval of *this* computer's code; and approving that code again changes
/// nothing on the broker. Only this record tells this computer's refusal from another's, so only
/// it withholds a claim.
///
/// Memory only, like the broker's own record: a restart forgets it, which costs at most one more
/// claim (and one more warning for the host).
#[derive(Clone, Debug, PartialEq, Eq)]
struct RefusedClaim {
    device_id: String,
    join_id: String,
    /// When it was recorded, on [`CLAIM_CLOCK`].
    at: u64,
}

/// What a join status answer means for a [`RefusedClaim`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RefusalVerdict {
    /// This computer's claim was refused under the join's current approval.
    refused_here: bool,
    /// The record still stands; `false` forgets it.
    keep: bool,
}

impl RefusedClaim {
    /// Read the record against an answer (`None`: not invited) to a question asked at
    /// `asked_at` on [`CLAIM_CLOCK`], from the computer whose device is `device_id`.
    ///
    /// It stands for the same device and the same join while the answer still reports a
    /// refusal, which the broker does only while the approval is unchanged. An answer to a
    /// question asked *before* the refusal was recorded may predate the refusal, so it can
    /// neither clear the record nor contradict it; the next question settles it.
    fn judge(
        &self,
        device_id: &str,
        pending: Option<&PendingInvitation>,
        asked_at: u64,
    ) -> RefusalVerdict {
        let recorded_after_asking = self.at > asked_at;
        let same_join = self.device_id == device_id
            && pending.is_some_and(|pending| pending.join_id == self.join_id);
        let still_refused =
            pending.is_some_and(|pending| pending.last_refusal) || recorded_after_asking;
        let refused_here = same_join && still_refused;
        RefusalVerdict {
            refused_here,
            keep: refused_here || recorded_after_asking,
        }
    }
}

/// [`RefusedClaim`]s, by manager root and connection ID.
static REFUSED_CLAIMS: LazyLock<Mutex<HashMap<(PathBuf, String), RefusedClaim>>> =
    LazyLock::new(Default::default);
/// Orders a join status question against a recorded refusal.
static CLAIM_CLOCK: AtomicU64 = AtomicU64::new(0);

fn claim_clock_tick() -> u64 {
    CLAIM_CLOCK.fetch_add(1, Ordering::SeqCst) + 1
}

/// A person from an unauthenticated answer, made safe to show: a valid username, and a display
/// name that passes the display-name rules, else the username.
fn join_person(value: &Value) -> Option<JoinPerson> {
    let username = value["username"].as_str()?;
    if !biorouter_crew::valid_username(username) || username.chars().any(char::is_control) {
        return None;
    }
    let display_name = value["display_name"]
        .as_str()
        .map(|name| {
            biorouter_crew::sanitize_display_name(name, username, std::iter::empty::<&str>())
        })
        .unwrap_or_else(|| username.to_owned());
    Some(JoinPerson {
        username: username.to_owned(),
        display_name,
    })
}

/// A join status as read, with the join ID a claim sends back.
struct ObservedJoin {
    status: JoinStatus,
    join_id: Option<String>,
}

/// The address a joiner reaches the host's server by, as the host's own `ssh -G` resolves it.
#[derive(Debug, PartialEq, Eq)]
struct ServerAddress {
    host: String,
    port: Option<u16>,
    proxy_jump: Option<String>,
}

/// `ssh -G <args>`: the effective settings, first value per key.
pub(super) async fn resolve_ssh(args: &[String]) -> Result<HashMap<String, String>> {
    use tokio::io::AsyncReadExt;
    let mut command = tokio::process::Command::new("ssh");
    command
        .arg("-G")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::subprocess::prepare_agent_child_command(&mut command);
    let mut child = command
        .spawn()
        .context("Couldn't run ssh to read this server's address")?;
    let mut stdout = child
        .stdout
        .take()
        .context("SSH configuration output unavailable")?;
    let read = async {
        let mut bytes = Vec::new();
        (&mut stdout)
            .take(SSH_RESOLVE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(
            bytes.len() as u64 <= SSH_RESOLVE_LIMIT,
            "SSH configuration output exceeds one MiB"
        );
        ensure!(
            child.wait().await?.success(),
            "ssh couldn't read your settings for this server"
        );
        Ok::<_, anyhow::Error>(bytes)
    };
    let bytes = tokio::time::timeout(SSH_RESOLVE_TIMEOUT, read)
        .await
        .context("ssh took too long to read your settings for this server")??;
    let text = String::from_utf8(bytes).context("SSH configuration output is not UTF-8")?;
    let mut settings = HashMap::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(' ') {
            settings
                .entry(key.to_ascii_lowercase())
                .or_insert_with(|| value.trim().to_owned());
        }
    }
    Ok(settings)
}

/// A host name an invitation may carry: DNS characters only, so never a path, option or
/// bracketed address.
fn plain_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && !host.starts_with(['-', '.'])
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Whether a verified `hello` v2 no longer describes the workspace a fresh snapshot shows:
/// another policy epoch, privacy mode, institution or name. The snapshot is unsigned, so it
/// only decides whether to ask again; it never supplies the value.
fn hello_is_stale(hello: &super::BrokerHello, workspace: &Value) -> bool {
    let name = workspace["name"]
        .as_str()
        .filter(|name| biorouter_crew::workspace_name_valid(name));
    let mode = serde_json::from_value::<biorouter_crew::Mode>(workspace["mode"].clone())
        .ok()
        .as_ref()
        .map(cluster_mode);
    hello.policy_epoch != workspace["policy_epoch"].as_u64()
        || hello.mode != mode
        || hello.institution_id.as_deref() != workspace["institution_id"].as_str()
        || hello.workspace_name.as_deref() != name
}

/// Whether this computer's SSH settings sign in to the invitation's server as another account
/// than the one it names (W2-DMN-3): asked only when the login saving would use is the
/// invitation's own (`{invitee}@{server}`), and answered only for a `User` the person's settings
/// set for the server, under its address or under their own alias for it
/// ([`super::server_label`]). OpenSSH's default user (the local account) is not a setting.
async fn login_mismatch(
    invitation: &WorkspaceInvitation,
    overrides: &InvitationOverrides,
    preview: &InvitationPreview,
) -> Option<LoginMismatch> {
    let typed = overrides
        .username
        .as_deref()
        .is_some_and(|typed| !typed.trim().is_empty());
    let alias = overrides
        .advanced
        .ssh_target
        .as_deref()
        .is_some_and(|alias| !alias.trim().is_empty());
    if typed || alias {
        return None;
    }
    let invitee = invitation.invitee_username.as_deref()?;
    let host = invitation.ssh_host.as_deref()?;
    let name = preview
        .server_label
        .as_deref()
        .filter(|label| safe_atom(label) && !label.eq_ignore_ascii_case(host));
    let (name, port) = match name {
        Some(alias) => (alias, None),
        None => (host, preview.port),
    };
    let config_user = configured_user(name, port).await?;
    (config_user != invitee).then(|| LoginMismatch {
        config_user,
        invitee: invitee.to_owned(),
    })
}

/// The `User` the person's SSH settings set for `name`: what `ssh -G` resolves under their
/// settings, when it differs from what it resolves under none (`-F none`, OpenSSH's own default,
/// the local account). `None` when nothing sets one, or it can't be read.
async fn configured_user(name: &str, port: Option<u16>) -> Option<String> {
    if !safe_atom(name) {
        return None;
    }
    let tail = |mut args: Vec<String>| {
        if let Some(port) = port {
            args.extend(["-p".to_owned(), port.to_string()]);
        }
        args.push(name.to_owned());
        args
    };
    let mut configured = Vec::new();
    if let Some(profile) = std::env::var_os("BIOROUTER_DEV_PROFILE_ROOT") {
        configured.extend([
            "-F".to_owned(),
            PathBuf::from(profile)
                .join("home/.ssh/config")
                .to_string_lossy()
                .into_owned(),
        ]);
    }
    let user = |settings: HashMap<String, String>| {
        settings
            .get("user")
            .filter(|user| biorouter_crew::valid_username(user))
            .cloned()
    };
    let resolved = tokio::time::timeout(SSH_RESOLVE_TIMEOUT, async {
        let set = user(resolve_ssh(&tail(configured)).await.ok()?)?;
        // An ssh that can't read settings from none can't say what the default is, and a
        // warning then might be about the local account: nothing is said.
        let default = user(
            resolve_ssh(&tail(vec!["-F".to_owned(), "none".to_owned()]))
                .await
                .ok()?,
        )?;
        (default != set).then_some(set)
    })
    .await;
    resolved.ok().flatten()
}

/// Where an SSH login really goes: the lowercase hostname and port `ssh -G` resolves under
/// the same configuration the bridge reads, else the login's own host part and port. `None`
/// for a login that can't safely be passed to `ssh`.
pub(super) async fn ssh_endpoint(target: &str, port: Option<u16>) -> Option<(String, u16)> {
    if !safe_atom(target) {
        return None;
    }
    let mut args = Vec::new();
    if let Some(profile) = std::env::var_os("BIOROUTER_DEV_PROFILE_ROOT") {
        args.extend([
            "-F".to_owned(),
            PathBuf::from(profile)
                .join("home/.ssh/config")
                .to_string_lossy()
                .into_owned(),
        ]);
    }
    if let Some(port) = port {
        args.extend(["-p".to_owned(), port.to_string()]);
    }
    args.push(target.to_owned());
    if let Some((host, port)) = resolve_ssh(&args)
        .await
        .ok()
        .and_then(|settings| resolved_endpoint(&settings).ok())
    {
        return Some((host.to_ascii_lowercase(), port));
    }
    let host = target.rsplit_once('@').map_or(target, |(_, host)| host);
    Some((host.to_ascii_lowercase(), port.unwrap_or(22)))
}

/// `hostname` and `port` from `ssh -G` settings.
pub(super) fn resolved_endpoint(settings: &HashMap<String, String>) -> Result<(String, u16)> {
    let host = settings
        .get("hostname")
        .filter(|host| safe_atom(host) && !host.contains(['@', '/']) && host.len() <= 253)
        .context("Couldn't read this server's address from your SSH settings")?;
    let port: u16 = settings
        .get("port")
        .and_then(|port| port.parse().ok())
        .filter(|port| *port > 0)
        .context("Couldn't read this server's SSH port from your SSH settings")?;
    Ok((host.clone(), port))
}

/// One hop of a ProxyJump route: `[ssh://][user@]host[:port]`, the user dropped (the joiner's
/// account on a jump host is their own), the host and port kept.
fn jump_hop(hop: &str) -> Option<(String, Option<u16>)> {
    let authority = hop.strip_prefix("ssh://").unwrap_or(hop);
    let address = authority
        .rsplit_once('@')
        .map_or(authority, |(_, address)| address);
    let (host, port) = match address.split_once(':') {
        Some((host, port)) => (host, Some(port.parse::<u16>().ok().filter(|p| *p > 0)?)),
        None => (address, None),
    };
    plain_host(host).then(|| (host.to_owned(), port))
}

// ---------------------------------------------------------------------------------------------

impl CrewManager {
    /// Parse a pasted invitation (the host's whole message, the bare `brcrew1:` line, or the
    /// legacy `biorouter-crew status` JSON) and preview it, or save a connection pinned exactly
    /// as it says: the workspace ID, workspace key, socket and host UID are never taken from
    /// anywhere else. Saving goes through the ordinary save path, so a Private save needs an
    /// institution, which the invitation of a Private workspace supplies. The login saved is
    /// `{username}@{server}`, or the person's own `Host` entry for that same login when they
    /// chose no login, port or jump host (G5, `own_alias`).
    ///
    /// A preview saves nothing and touches no credential. A save of a workspace this computer
    /// already has returns that connection when the settings agree (so a repeated paste never
    /// mints a second device key, which would change the device code), and is refused when
    /// they differ or when the saved connection pins another identity.
    pub async fn connection_from_invitation(
        &self,
        text: &str,
        preview: bool,
        overrides: InvitationOverrides,
    ) -> Result<InvitationOutcome> {
        let parsed = crew_invitation::parse(text).map_err(|error| {
            InvitationRefused::new(
                InvitationRefusal::Unreadable(error.code()),
                error.to_string(),
            )
        })?;
        let here = match parsed.invitation.ssh_host.as_deref() {
            Some(host) => super::local_host::names_this_machine(host),
            None => false,
        };
        let alias = own_alias(&parsed.invitation, &overrides, here).await;
        let alias = alias.as_ref();
        if preview {
            let plan = plan_invitation(&parsed, &overrides, &self.list().await, here, alias)?;
            let mut preview = plan.preview;
            preview.institution_conflict = self.institution_conflict(&preview).await;
            if let Some(target) = preview.ssh_target.as_deref() {
                preview.server_label = Some(super::server_label(target, preview.port).await);
            }
            preview.login_mismatch = login_mismatch(&parsed.invitation, &overrides, &preview).await;
            return Ok(InvitationOutcome::Preview(Box::new(preview)));
        }
        let _serial = INVITATION_SAVES.lock().await;
        let plan = plan_invitation(&parsed, &overrides, &self.list().await, here, alias)?;
        if let Some(missing) = plan.preview.missing.first() {
            return Err(missing_refusal(*missing, &plan.preview).into());
        }
        if let Some(replaceable) = plan.replaceable {
            // Replaced only when the person chose it, naming this very connection: a saved
            // connection that never connected holds no membership, only a key never used.
            if overrides.replace.as_deref() != Some(replaceable.id.as_str()) {
                let mut refused = InvitationRefused::new(
                    InvitationRefusal::AlreadySaved,
                    format!(
                        "This computer already has \u{201c}{}\u{201d} for this workspace, signing in as another account, and it has never connected. Replace it with this invitation, or change it in its connection settings.",
                        super::plain_label(&replaceable.name)
                    ),
                );
                refused.connection_id = Some(replaceable.id.clone());
                return Err(refused.into());
            }
            self.remove(&replaceable.id).await?;
            return Ok(InvitationOutcome::Saved(Box::new(
                self.save(plan.save).await?,
            )));
        }
        if let Some(existing) = plan.existing {
            if same_settings(&existing, &plan.save) {
                return Ok(InvitationOutcome::Saved(Box::new(existing)));
            }
            let mut refused = InvitationRefused::new(
                InvitationRefusal::AlreadySaved,
                format!(
                    "This computer already has \u{201c}{}\u{201d} for this workspace. Change it in its connection settings instead.",
                    super::plain_label(&existing.name)
                ),
            );
            refused.connection_id = Some(existing.id.clone());
            return Err(refused.into());
        }
        Ok(InvitationOutcome::Saved(Box::new(
            self.save(plan.save).await?,
        )))
    }

    /// T-52: whether a saved connection other than the one this invitation would reuse
    /// reaches the same server (as `ssh -G` resolves each login, else by its host part) with a
    /// different institution than the one saving would record. Best effort and advisory: the
    /// connect-time refusal is what enforces the rule, and it stays.
    async fn institution_conflict(&self, preview: &InvitationPreview) -> Option<String> {
        let institution = preview.institution_id.as_deref()?;
        let target = preview.ssh_target.as_deref()?;
        let others: Vec<Connection> = self
            .list()
            .await
            .into_iter()
            .filter(|saved| Some(saved.id.as_str()) != preview.existing_connection_id.as_deref())
            .filter(|saved| Some(saved.id.as_str()) != preview.replaceable_connection_id.as_deref())
            .filter(|saved| {
                saved
                    .institution_id
                    .as_deref()
                    .is_some_and(|other| !other.eq_ignore_ascii_case(institution))
            })
            .collect();
        if others.is_empty() {
            return None;
        }
        let here = ssh_endpoint(target, preview.port).await?;
        for other in others {
            if ssh_endpoint(&other.ssh_target, other.port).await.as_ref() == Some(&here) {
                return Some(format!(
                    "You already use this server for {} ({}). {} uses {}; one computer can't mix institutions on the same server.",
                    super::plain_label(&other.name),
                    super::plain_label(other.institution_id.as_deref().unwrap_or_default()),
                    super::plain_label(&preview.workspace_label),
                    super::plain_label(institution),
                ));
            }
        }
        None
    }

    /// T-10: the cached `hello` is the answer at connect time. When the workspace has changed
    /// since (a host set the institution, or renamed it), an invitation is built from a fresh,
    /// verified `hello`, never from the unsigned snapshot and never from the stale answer; if
    /// that can't be had, nothing is built.
    async fn current_signed_hello(
        &self,
        connection_id: &str,
        c: &Connection,
        cached: super::BrokerHello,
        workspace: &Value,
    ) -> Result<super::BrokerHello> {
        if cached.signature_version < 2 || !hello_is_stale(&cached, workspace) {
            return Ok(cached);
        }
        let reconnect = format!(
            "Reconnect to {}, then invite again.",
            cached
                .workspace_name
                .as_deref()
                .map(super::plain_label)
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| super::plain_label(&c.name))
        );
        match self.refresh_broker_hello(connection_id).await {
            Ok(fresh) if fresh.signature_version >= 2 => Ok(fresh),
            Ok(_) => anyhow::bail!(reconnect),
            Err(error) => Err(error.context(reconnect)),
        }
    }

    /// The invitation a host sends, for `invitee` when given (`@bob` or `bob`).
    ///
    /// Built from this computer's verified connection (its four pinned fields, never its local
    /// name or work folder), the workspace's name, privacy and institution (from the signed
    /// `hello` v2 when the broker sent one, else from a fresh snapshot), the host's username
    /// from that snapshot, and `ssh -G` for the connection's SSH login: the server's real
    /// hostname, port and jump hosts, never a local alias.
    pub async fn invitation_for(
        &self,
        connection_id: &str,
        invitee: Option<&str>,
    ) -> Result<InvitationText> {
        let invitee = match invitee.map(str::trim).filter(|typed| !typed.is_empty()) {
            Some(typed) => {
                let name = typed.strip_prefix('@').unwrap_or(typed);
                ensure!(
                    biorouter_crew::valid_username(name),
                    "Type the person's username on the server, like @bob."
                );
                Some(name.to_owned())
            }
            None => None,
        };
        let c = self.connection(connection_id).await?;
        let cached = self
            .broker_hello(connection_id)
            .filter(|_| c.node_id.is_some())
            .context("Connect to this workspace before inviting people.")?;
        let snapshot = self
            .human_request(connection_id, "workspace.snapshot", json!({}), None)
            .await?;
        let workspace = &snapshot["workspace"];
        ensure!(
            workspace["id"]
                .as_str()
                .is_some_and(|id| same_workspace_id(id, &c.workspace_id)),
            "The workspace's answer doesn't match this connection. Reconnect and try again."
        );
        let hello = self
            .current_signed_hello(connection_id, &c, cached, workspace)
            .await?;
        let (workspace_name, mode, institution_id) = if hello.signature_version >= 2 {
            (
                hello.workspace_name.clone(),
                hello.mode.map(crew_mode),
                hello.institution_id.clone(),
            )
        } else {
            (
                workspace["name"]
                    .as_str()
                    .filter(|name| biorouter_crew::workspace_name_valid(name))
                    .map(str::to_owned),
                serde_json::from_value::<biorouter_crew::Mode>(workspace["mode"].clone()).ok(),
                workspace["institution_id"].as_str().map(str::to_owned),
            )
        };
        let mode = mode.context("The workspace didn't say whether it is private or public.")?;
        let host = snapshot["principals"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|principal| {
                principal["uid"].as_u64() == Some(u64::from(c.owner_uid))
                    && principal["active"].as_bool() != Some(false)
            })
            .context("The workspace's host hasn't joined it yet. Create the workspace first.")?;
        let host_username = host["username"]
            .as_str()
            .filter(|name| biorouter_crew::valid_username(name))
            .context("The workspace's host has a username Biorouter can't put in an invitation.")?
            .to_owned();
        let host_display_name = host["display_name"]
            .as_str()
            .and_then(|name| biorouter_crew::validate_display_name(name).ok())
            .filter(|name| {
                biorouter_crew::name_key(name) != biorouter_crew::name_key(&host_username)
            });
        let server = self.server_address(&c).await?;
        let invitation = WorkspaceInvitation {
            workspace_id: uuid::Uuid::parse_str(&c.workspace_id)?
                .hyphenated()
                .to_string(),
            workspace_public_key: c.workspace_public_key.to_ascii_lowercase(),
            socket_path: c.socket_path.clone(),
            owner_uid: c.owner_uid,
            workspace_name,
            host_username: Some(host_username),
            host_display_name,
            mode: Some(mode),
            institution_id,
            ssh_host: Some(server.host),
            ssh_port: server.port,
            proxy_jump: server.proxy_jump,
            invitee_username: invitee,
        };
        let unusable = |error: crew_invitation::InvitationError| {
            anyhow::anyhow!(
                "Biorouter couldn't build an invitation from this connection's saved details ({}).",
                error.code()
            )
        };
        Ok(InvitationText {
            line: crew_invitation::encode(&invitation).map_err(unusable)?,
            message: crew_invitation::message(&invitation).map_err(unusable)?,
        })
    }

    /// The server's hostname, port (when not 22) and jump hosts, as `ssh -G` resolves this
    /// connection's login. Each jump host is resolved too, so no hop is a local alias; a route
    /// that can't be described that way is left out, and the joiner sets it under Advanced.
    async fn server_address(&self, c: &Connection) -> Result<ServerAddress> {
        ensure!(
            safe_atom(&c.ssh_target),
            "SSH target must be a host alias or user@host"
        );
        let base = transport::ssh_args(c, &self.control_path(&c.id)?);
        let config: Vec<String> = base
            .windows(2)
            .find(|pair| pair[0] == "-F")
            .map(|pair| pair.to_vec())
            .unwrap_or_default();
        let mut args = base;
        args.push(c.ssh_target.clone());
        let settings = resolve_ssh(&args).await?;
        let (host, port) = resolved_endpoint(&settings)?;
        ensure!(
            plain_host(&host),
            "This server's address from your SSH settings can't be put in an invitation."
        );
        let mut hops = Vec::new();
        let route = settings
            .get("proxyjump")
            .map(String::as_str)
            .filter(|route| !route.is_empty() && *route != "none");
        if let Some(route) = route {
            for hop in route.split(',').take(MAX_JUMP_HOPS + 1) {
                let Some((alias, hop_port)) = jump_hop(hop) else {
                    hops.clear();
                    break;
                };
                let mut hop_args = config.clone();
                if let Some(hop_port) = hop_port {
                    hop_args.extend(["-p".into(), hop_port.to_string()]);
                }
                hop_args.push(alias);
                let (hop_host, hop_port) = resolved_endpoint(&resolve_ssh(&hop_args).await?)?;
                if !plain_host(&hop_host) {
                    hops.clear();
                    break;
                }
                hops.push(if hop_port == 22 {
                    hop_host
                } else {
                    format!("{hop_host}:{hop_port}")
                });
            }
            if hops.len() > MAX_JUMP_HOPS {
                hops.clear();
            }
        }
        Ok(ServerAddress {
            host,
            port: (port != 22).then_some(port),
            proxy_jump: (!hops.is_empty()).then(|| hops.join(",")),
        })
    }

    /// Where this computer stands in joining the connection's workspace.
    ///
    /// Sends the **unsigned**, pre-authentication `enrollment.pending` over the bridge, as
    /// `hello` is sent, only when the broker announced [`JOIN_BY_NAME_CAPABILITY`]
    /// (`unsupported` otherwise, with nothing sent). When the account is not invited, one
    /// signed read tells a member (`joined`) from a stranger (`not_invited`). The device code
    /// is computed here from the saved device key and the pinned workspace key; the answer's
    /// fields only choose which card to show.
    pub async fn join_status(&self, id: &str) -> Result<JoinStatus> {
        Ok(self.observe_join(id).await?.status)
    }

    /// Join the workspace: when (and only when) the workspace says the host approved this
    /// computer, send `auth.challenge` and `auth.join {public_key, join_id}` signed with the
    /// saved device key, through the one door that may send it. Idempotent: an account that
    /// is already a member answers `joined` without sending anything.
    ///
    /// Any other state is a [`JoinRefused`] and sends nothing, because a claim under an
    /// unapproved code, or under an approval this computer's own claim was already refused
    /// under, would only show the host a warning about a device with a different code. A
    /// refusal the workspace reports for the join but this computer never received (another
    /// device's) does not stop the claim; see [`RefusedClaim`].
    ///
    /// On a workspace whose server advertises [`ACCOUNT_IDENTITY_CAPABILITY`], `ready` joins
    /// with this computer's key and no code, through the account join (AO-9).
    pub async fn join(&self, id: &str) -> Result<JoinStatus> {
        let observed = self.observe_join(id).await?;
        let workspace_name = observed.status.workspace_name.clone();
        if observed.status.status == JoinState::Joined {
            return Ok(observed.status);
        }
        if observed.status.status == JoinState::Ready {
            let c = self.connection(id).await?;
            let joined = self.claim_by_account(id, &c, workspace_name).await?;
            return Ok(JoinStatus {
                inviter: observed.status.inviter,
                ..joined.status
            });
        }
        if let Some(refusal) = JoinRefusal::from_state(observed.status.status) {
            let workspace = match workspace_name {
                Some(name) => name,
                None => self.workspace_label(id).await,
            };
            return Err(JoinRefused::error_in(refusal, &workspace));
        }
        let join_id = observed
            .join_id
            .context("The workspace approved a join without naming it")?;
        let c = self.connection(id).await?;
        let params = json!({"public_key": c.public_key, "join_id": join_id});
        let answer = match self.signed_join_request(id, params, None).await {
            Ok(answer) => answer,
            Err(error) => {
                let Some((code, message)) = broker_refusal(&error) else {
                    return Err(error);
                };
                let refusal = JoinRefusal::from_broker_code(&code);
                if refusal == JoinRefusal::CodeMismatch {
                    self.remember_refused_claim(&c, &join_id);
                }
                // A second claim racing the first finds the join already used.
                if refusal == JoinRefusal::NotInvited && self.is_member(id).await? {
                    return Ok(JoinStatus::bare(JoinState::Joined, workspace_name));
                }
                return Err(anyhow::Error::new(JoinRefused {
                    refusal,
                    broker_message: Some(message),
                    workspace: workspace_name,
                    host_sentence: None,
                }));
            }
        };
        ensure!(
            answer["device_id"]
                .as_str()
                .is_none_or(|device| device == c.device_id),
            "The workspace's answer names a different computer. Check your join status."
        );
        Ok(JoinStatus {
            add_device: observed.status.add_device,
            inviter: observed.status.inviter,
            ..JoinStatus::bare(JoinState::Joined, workspace_name)
        })
    }

    async fn observe_join(&self, id: &str) -> Result<ObservedJoin> {
        let c = self.connection(id).await?;
        // Disconnected is an error, not a status: nothing can be asked.
        self.live_bridge(id).await?;
        let hello = self.broker_hello(id);
        let signed_name = hello
            .as_ref()
            .filter(|hello| hello.signature_version >= 2)
            .and_then(|hello| hello.workspace_name.clone());
        // AO-9: a server that can say what it knows about this account is asked that, and no
        // device code is shown against it.
        if self.offers_account_identity(id) {
            match self.account_status_of(id).await {
                Ok(status) => return self.observe_account(id, status, signed_name).await,
                // An unsigned capability can be spoofed; a broker without the method refuses
                // it, and the older join is read instead.
                Err(error) => match broker_refusal(&error) {
                    Some((code, _)) if matches!(code.as_str(), "unauthorized" | "unsupported") => {}
                    _ => return Err(error),
                },
            }
        }
        let unsupported = || ObservedJoin {
            status: JoinStatus::bare(JoinState::Unsupported, signed_name.clone()),
            join_id: None,
        };
        if !hello.as_ref().is_some_and(|hello| {
            hello
                .capabilities
                .iter()
                .any(|capability| capability == JOIN_BY_NAME_CAPABILITY)
        }) {
            return Ok(unsupported());
        }
        let asked_at = claim_clock_tick();
        let answer = match self
            .pre_authentication_request(id, "enrollment.pending", json!({}))
            .await
        {
            Ok(answer) => answer,
            // An unsigned capability can be spoofed; a broker without the method refuses it.
            Err(error) => match broker_refusal(&error) {
                Some((code, _)) if matches!(code.as_str(), "unauthorized" | "unsupported") => {
                    return Ok(unsupported());
                }
                _ => return Err(error),
            },
        };
        let pending = PendingInvitation::read(&answer)?;
        let refused_here = self.refused_here(&c, pending.as_ref(), asked_at);
        let Some(pending) = pending else {
            let state = if self.is_member(id).await? {
                JoinState::Joined
            } else if self.signs_in_as_host(id, &c) {
                // The host opening its own workspace from a new computer, on a server whose
                // Crew predates accounts (AO-9's compatibility rows): no invitation can come,
                // so waiting for one would never end. The account is told apart by the UID the
                // membership read's own challenge was answered with, for words only.
                let workspace = self.workspace_label(id).await;
                return Err(super::CrewRefusal::account_unsupported_for_host(
                    &workspace,
                    &c.ssh_target,
                )
                .into());
            } else {
                JoinState::NotInvited
            };
            return Ok(ObservedJoin {
                status: JoinStatus::bare(state, signed_name),
                join_id: None,
            });
        };
        let state = pending.state(refused_here);
        let code = match state {
            JoinState::Invited | JoinState::Approved | JoinState::CodeMismatch => {
                Some(self.device_code_of(&c).await?)
            }
            _ => None,
        };
        Ok(ObservedJoin {
            status: JoinStatus {
                status: state,
                code,
                inviter: pending.inviter,
                workspace_name: signed_name.or(pending.workspace_name),
                expires_at: pending.expires_at,
                add_device: pending.add_device,
            },
            join_id: Some(pending.join_id),
        })
    }

    /// Remember that the workspace refused this computer's claim under `join_id` with
    /// `code_mismatch` ([`RefusedClaim`]).
    fn remember_refused_claim(&self, c: &Connection, join_id: &str) {
        REFUSED_CLAIMS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                (self.root.clone(), c.id.clone()),
                RefusedClaim {
                    device_id: c.device_id.clone(),
                    join_id: join_id.to_owned(),
                    at: claim_clock_tick(),
                },
            );
    }

    /// Whether this computer's own claim was refused under the join's current approval, read
    /// against `pending`, the answer to a question asked at `asked_at`. Forgets a record the
    /// answer outdates: the host approved another code, replaced or cancelled the invitation,
    /// or the account joined.
    fn refused_here(
        &self,
        c: &Connection,
        pending: Option<&PendingInvitation>,
        asked_at: u64,
    ) -> bool {
        let mut claims = REFUSED_CLAIMS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = (self.root.clone(), c.id.clone());
        let Some(verdict) = claims
            .get(&key)
            .map(|claim| claim.judge(&c.device_id, pending, asked_at))
        else {
            return false;
        };
        if !verdict.keep {
            claims.remove(&key);
        }
        verdict.refused_here
    }

    /// This computer's device code for the connection's workspace (`7QK2-M9XA-3JTP-WZ4D`),
    /// computed here and never asked of the workspace. Needs no connection.
    pub async fn device_code(&self, id: &str) -> Result<String> {
        let c = self.connection(id).await?;
        self.device_code_of(&c).await
    }

    /// `device_code(workspace_id, W, K)` over the pinned workspace key `W` and the public key
    /// `K` of the saved signing key, which must be the key the connection saved, formatted for
    /// display. A key the store no longer holds is `crew_device_key_missing` (AO-9).
    async fn device_code_of(&self, c: &Connection) -> Result<String> {
        let public = self.device_signer(c).await?.verifying_key().to_bytes();
        let workspace_key: [u8; 32] = unhex(&c.workspace_public_key)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid workspace key"))?;
        Ok(biorouter_crew::format_device_code(
            &biorouter_crew::device_code(&c.workspace_id, &workspace_key, &public),
        ))
    }

    /// Whether this computer's key is a member's device: one signed read, refused as
    /// `unauthorized` for a device the workspace does not know (or whose account left).
    async fn is_member(&self, id: &str) -> Result<bool> {
        match self
            .signed_request(id, "profile.suggest", json!({}), None)
            .await
        {
            Ok(_) => Ok(true),
            // The unknown device of an account the workspace still counts in (AO-9).
            Err(error)
                if super::CrewRefusal::find(&error).is_some_and(|refusal| {
                    refusal.code() == super::refusal::DEVICE_NOT_RECOGNIZED
                }) =>
            {
                Ok(false)
            }
            Err(error) => match broker_refusal(&error) {
                Some((code, _)) if code == "unauthorized" => Ok(false),
                // Refused after authenticating: a member, on a broker without the method.
                Some((code, _)) if code == "unsupported" => Ok(true),
                _ => Err(error),
            },
        }
    }

    /// An unsigned request before authentication, like `hello`: the join status
    /// (`enrollment.pending`), the account's standing (`account.status`, AO-3), or a bare
    /// `auth.challenge` whose answer names the account's UID (for words only, AO-9).
    async fn pre_authentication_request(
        &self,
        id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        ensure!(
            matches!(
                method,
                "enrollment.pending" | "account.status" | "auth.challenge"
            ),
            "Only the join status is read before authentication"
        );
        let LiveBridge { bridge, mut held } = self.live_bridge(id).await?;
        let result = held.request(method, params, None, None, None).await;
        let usable = held.is_usable();
        drop(held);
        if !usable {
            self.retire_broken_bridge(id, &bridge, method, &result)
                .await;
        }
        result
    }
}

// ---------------------------------------------------------------------------------------------
// Joining, opening and adding a computer again by account (account ownership AO-9)
// ---------------------------------------------------------------------------------------------

impl CrewManager {
    /// Whether the connection's verified `hello` advertises [`ACCOUNT_IDENTITY_CAPABILITY`],
    /// signed or not: enough to offer the account path, which the workspace still decides on
    /// its own (AO-4). `false` when this process holds no verified `hello` for it.
    pub(super) fn offers_account_identity(&self, id: &str) -> bool {
        self.capabilities(id).is_some_and(|capabilities| {
            capabilities
                .iter()
                .any(|capability| capability == ACCOUNT_IDENTITY_CAPABILITY)
        })
    }

    /// Whether the connection's verified `hello` advertises [`ACCOUNT_IDENTITY_CAPABILITY`]
    /// under its v2 signature: what the command line and the desktop decide the removal guard
    /// on (AO-9). With it, removing the host's last computer no longer ends the host controls,
    /// since any computer that signs in as the account can open the workspace again.
    /// `Some(false)` for a `hello` that does not advertise it, or whose capabilities are
    /// unsigned (v1); `None` when this process holds no verified `hello` for the connection
    /// (it is not connected). Either way the older guard stays.
    pub fn account_identity(&self, id: &str) -> Option<bool> {
        self.broker_hello(id).map(|hello| {
            hello.signature_version >= 2
                && hello
                    .capabilities
                    .iter()
                    .any(|capability| capability == ACCOUNT_IDENTITY_CAPABILITY)
        })
    }

    /// The workspace's name as its signed (v2) `hello` gave it.
    fn signed_workspace_name(&self, id: &str) -> Option<String> {
        self.broker_hello(id)
            .filter(|hello| hello.signature_version >= 2)
            .and_then(|hello| hello.workspace_name)
    }

    /// The join status from `account.status` (AO-9), in place of `enrollment.pending`:
    ///
    /// | role | this computer's device | state |
    /// |---|---|---|
    /// | invited | | `ready`, or `expired` |
    /// | host or member | unknown (the signed `profile.suggest` is refused) | `ready` |
    /// | host or member | a member's device | `joined` |
    /// | removed | | `removed` |
    /// | none | | `not_invited` |
    ///
    /// No device code is shown. A key this computer no longer holds is
    /// `crew_device_key_missing` rather than `ready`, since only adding the computer again can
    /// help it.
    async fn observe_account(
        &self,
        id: &str,
        status: AccountStatus,
        signed_name: Option<String>,
    ) -> Result<ObservedJoin> {
        let state = match status.role {
            AccountRole::Invited if status.expired => JoinState::Expired,
            AccountRole::Invited => JoinState::Ready,
            AccountRole::Host | AccountRole::Member => {
                if self.is_member(id).await? {
                    JoinState::Joined
                } else {
                    JoinState::Ready
                }
            }
            AccountRole::Removed => JoinState::Removed,
            AccountRole::None => JoinState::NotInvited,
        };
        let invited = status.role == AccountRole::Invited;
        Ok(ObservedJoin {
            status: JoinStatus {
                status: state,
                code: None,
                inviter: status.invited_by.filter(|_| invited),
                workspace_name: signed_name.or(status.workspace_name),
                expires_at: status.expires_at.filter(|_| invited),
                add_device: false,
            },
            join_id: None,
        })
    }

    /// `account.status`, unsigned and before authentication, read with no capability check.
    /// [`Self::account_status`] is the checked one.
    pub(super) async fn account_status_of(&self, id: &str) -> Result<AccountStatus> {
        let answer = self
            .pre_authentication_request(id, "account.status", json!({}))
            .await?;
        AccountStatus::read(&answer)
    }

    /// What the connection's workspace knows about the account this computer signs in to the
    /// server as (`account.status`, AO-3): its role, and the names, invitation and counts that
    /// role carries. Unsigned, and answered about that account alone; the workspace's name is
    /// the signed `hello`'s where there is one. Needs the connection connected. A server
    /// without [`ACCOUNT_IDENTITY_CAPABILITY`] is `crew_account_unsupported`, worded by role.
    pub async fn account_status(&self, id: &str) -> Result<AccountStatus> {
        self.connection(id).await?;
        self.live_bridge(id).await?;
        if !self.offers_account_identity(id) {
            return Err(self.account_unsupported(id).await.into());
        }
        let mut status = self.account_status_of(id).await?;
        if let Some(name) = self.signed_workspace_name(id) {
            status.workspace_name = Some(name);
        }
        Ok(status)
    }

    /// Join the connection's workspace as the account this computer signs in to the server as
    /// (AO-2, AO-9): send `auth.account {public_key}` signed with the connection's saved key,
    /// through the one door that may send it. The workspace decides: it admits its host, a
    /// member's new computer and an invited account, and answers a key it already holds for
    /// the account as a retry, so this is idempotent. Needs the connection connected.
    ///
    /// A refusal is a [`JoinRefused`]: `crew_join_removed` for a removed account,
    /// `crew_join_not_invited` for one nobody invited, `crew_join_device_conflict` for a key
    /// another member holds. A server without [`ACCOUNT_IDENTITY_CAPABILITY`] is
    /// `crew_account_unsupported`, worded by role, with nothing sent, and a key this computer
    /// no longer holds is `crew_device_key_missing`.
    pub async fn account_join(&self, id: &str) -> Result<AccountJoined> {
        let c = self.connection(id).await?;
        // Disconnected is an error, not a status: nothing can be asked.
        self.live_bridge(id).await?;
        if !self.offers_account_identity(id) {
            return Err(self.account_unsupported(id).await.into());
        }
        let workspace_name = self.signed_workspace_name(id);
        self.claim_by_account(id, &c, workspace_name).await
    }

    /// `auth.account` with `c`'s saved key, and its answer read.
    async fn claim_by_account(
        &self,
        id: &str,
        c: &Connection,
        workspace_name: Option<String>,
    ) -> Result<AccountJoined> {
        let params = json!({"public_key": c.public_key});
        match self.signed_account_request(id, params).await {
            Ok(answer) => AccountJoined::read(&answer, &c.device_id, workspace_name),
            Err(error) => Err(self.account_refusal(id, error, workspace_name).await),
        }
    }

    /// An `auth.account` refusal as a person reads it: the workspace's code as a
    /// [`JoinRefused`], or `crew_account_unsupported` from a server that does not know the
    /// method. Anything that is not the workspace's answer stays as it is. An
    /// `identity_conflict` refused to the host's own account (the UID the request's challenge
    /// was answered with is the pinned host UID, used for words only) keeps its code and is
    /// said for the host ([`host_identity_conflict`]).
    async fn account_refusal(
        &self,
        id: &str,
        error: anyhow::Error,
        workspace_name: Option<String>,
    ) -> anyhow::Error {
        let Some((code, message)) = broker_refusal(&error) else {
            return error;
        };
        if code == "unsupported" {
            return self.account_unsupported(id).await.into();
        }
        let workspace = match workspace_name {
            Some(name) => name,
            None => self.workspace_label(id).await,
        };
        let refusal = JoinRefusal::from_broker_code(&code);
        let host = refusal == JoinRefusal::IdentityConflict
            && match self.connection(id).await {
                Ok(c) => self.signs_in_as_host(id, &c),
                Err(_) => false,
            };
        anyhow::Error::new(JoinRefused {
            refusal,
            host_sentence: host.then(|| host_identity_conflict(&message, &workspace)),
            broker_message: Some(message),
            workspace: Some(workspace),
        })
    }

    /// Add this computer again (AO-9): give the saved connection `id` a new device key in
    /// place, keeping its connection ID so that chats granted through it can be granted again.
    /// For a computer whose key is gone (`crew_device_key_missing`) or that the workspace no
    /// longer recognizes (`crew_device_not_recognized`). Needs the connection connected; the
    /// HTTP route requires the person's proof.
    ///
    /// Under the connection's lifecycle guard, the new key is written as the staged credential
    /// `device-next:{id}` and recorded as the connection's pending rekey, then `auth.account`
    /// is sent signed by it, with `replaces_device_id` naming the saved device. Only when the
    /// workspace accepts it does the key become `device:{id}`, the connection take its public
    /// key and device ID, the policy epoch move (so live grants end and can be granted again)
    /// and the ended-membership mark clear; the staged key is deleted last. A refusal deletes
    /// the staged key and keeps the old one. A request whose answer was lost keeps both, and
    /// the next rejoin sends the same staged key, which the workspace answers as a retry.
    ///
    /// ⚠ **Device identity; needs human review.**
    pub async fn rejoin(&self, id: &str) -> Result<AccountJoined> {
        // Before the lifecycle guard: a bridge found gone is replaced under that guard, and this
        // would then wait on itself. Finding the words of an older server's refusal
        // sends requests of its own, so it is done here too.
        self.connection(id).await?;
        self.live_bridge(id).await?;
        if !self.offers_account_identity(id) {
            return Err(self.account_unsupported(id).await.into());
        }
        let workspace_name = self.signed_workspace_name(id);
        let lifecycle = self.connection_guard(id).await?;
        let c = self.connection(id).await?;
        let (signer, pending) = self.staged_device(&c).await?;
        // The bridge as it is now: nothing dials while this guard is held.
        let LiveBridge {
            bridge: transport,
            held: mut locked,
        } = self.published_bridge(id, &mut self.patience()).await?;
        let staged = Connection {
            public_key: pending.public_key.clone(),
            device_id: pending.device_id.clone(),
            ..c.clone()
        };
        let params = json!({
            "public_key": pending.public_key,
            "replaces_device_id": pending.replaces_device_id,
            "idempotency_key": uuid::Uuid::new_v4().to_string(),
        });
        let result = self
            .signed_exchange(&mut locked, &staged, "auth.account", params, None, &signer)
            .await;
        let usable = locked.is_usable();
        drop(locked);
        if !usable {
            let message = super::bridge_loss_message("auth.account", &result);
            self.retire_locked(id, &transport, message).await;
            self.tell_keeper_dropped(id);
        }
        let answer = match result {
            Ok(answer) => answer,
            Err(error) => {
                if broker_refusal(&error).is_none() {
                    // Whether the workspace took the key is not known: keep it for a retry.
                    return Err(error);
                }
                // The workspace answered: the staged key goes, and the saved one stays.
                self.drop_staged_device(id, &pending).await;
                drop(lifecycle);
                return Err(self.account_refusal(id, error, workspace_name).await);
            }
        };
        let joined = match AccountJoined::read(&answer, &pending.device_id, workspace_name) {
            Ok(joined) => joined,
            Err(error) => {
                self.drop_staged_device(id, &pending).await;
                return Err(error);
            }
        };
        self.commit_staged_device(id, &signer, &pending).await?;
        drop(lifecycle);
        Ok(joined)
    }

    /// The staged key of a rejoin of `c` and its record: the one an earlier rejoin left when
    /// its answer was lost, else a new one, written to the credential store and recorded in
    /// the registry before anything is sent.
    async fn staged_device(&self, c: &Connection) -> Result<(SigningKey, super::PendingRekey)> {
        let id = c.id.as_str();
        let credential = staged_device_credential(id);
        let recorded = self.registry.lock().await.pending_rekeys.get(id).cloned();
        if let Some(pending) = recorded {
            let earlier = self
                .read_credential(&credential)
                .ok()
                .and_then(|secret| unhex(&secret).ok())
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .map(|secret| SigningKey::from_bytes(&secret))
                .filter(|signer| hex(&signer.verifying_key().to_bytes()) == pending.public_key);
            if let Some(signer) = earlier {
                return Ok((signer, pending));
            }
        }
        let signer = SigningKey::from_bytes(&rand::random::<[u8; 32]>());
        let public = signer.verifying_key().to_bytes();
        let pending = super::PendingRekey {
            public_key: hex(&public),
            device_id: hex(&Sha256::digest(public)),
            replaces_device_id: c.device_id.clone(),
        };
        self.write_credential(&credential, &hex(&signer.to_bytes()))?;
        let record = pending.clone();
        let saved = self
            .update_registry(|r| {
                ensure!(
                    r.connections.iter().any(|saved| saved.id == id),
                    "Unknown Crew connection"
                );
                r.pending_rekeys.insert(id.to_owned(), record);
                Ok(())
            })
            .await;
        if let Err(error) = saved {
            if let Err(deleting) = self.delete_credential(&credential) {
                tracing::warn!(connection = id, error = %deleting, "Couldn't delete a staged Crew device key that was never recorded");
            }
            return Err(error);
        }
        Ok((signer, pending))
    }

    /// Forget a rejoin's staged key the workspace refused: its record, then the key. A record
    /// that cannot be saved keeps the key it names.
    async fn drop_staged_device(&self, id: &str, pending: &super::PendingRekey) {
        let dropped = self
            .update_registry(|r| {
                if r.pending_rekeys.get(id) == Some(pending) {
                    r.pending_rekeys.remove(id);
                }
                Ok(())
            })
            .await;
        if let Err(error) = dropped {
            tracing::warn!(connection = id, %error, "Couldn't forget a refused staged Crew device key");
            return;
        }
        if let Err(error) = self.delete_credential(&staged_device_credential(id)) {
            tracing::warn!(connection = id, %error, "Couldn't delete a refused staged Crew device key");
        }
    }

    /// The workspace accepted a rejoin's staged key: make it the connection's device key and
    /// identity, move the policy epoch of the connection's workspace (so live grants end and
    /// can be granted again), clear the ended-membership mark, then delete the staged key.
    async fn commit_staged_device(
        &self,
        id: &str,
        signer: &SigningKey,
        pending: &super::PendingRekey,
    ) -> Result<()> {
        self.write_credential(&format!("device:{id}"), &hex(&signer.to_bytes()))?;
        self.update_registry(|r| {
            let cluster = r
                .connections
                .iter()
                .find(|saved| saved.id == id)
                .map(|saved| saved.cluster_connection_id.clone())
                .context("Unknown Crew connection")?;
            let epoch = r
                .connections
                .iter()
                .filter(|saved| saved.cluster_connection_id == cluster)
                .map(|saved| saved.policy_epoch)
                .max()
                .unwrap_or(0)
                + 1;
            for saved in r
                .connections
                .iter_mut()
                .filter(|saved| saved.cluster_connection_id == cluster)
            {
                saved.policy_epoch = epoch;
                if saved.id == id {
                    saved.public_key = pending.public_key.clone();
                    saved.device_id = pending.device_id.clone();
                }
            }
            r.pending_rekeys.remove(id);
            Ok(())
        })
        .await?;
        self.clear_error_code(id);
        self.note_member(id);
        if let Err(error) = self.delete_credential(&staged_device_credential(id)) {
            tracing::warn!(connection = id, %error, "Couldn't delete a staged Crew device key after using it");
        }
        Ok(())
    }

    /// Whether the account `c`'s bridge signs in as is the workspace's host: the UID the server
    /// last answered an `auth.challenge` for this connection with ([`Self::answered_account_uid`])
    /// equals the host UID `hello` pinned. Unsigned, so for words only (AO-9), and asks nothing:
    /// the caller reads it right after a signed request on the connection.
    fn signs_in_as_host(&self, id: &str, c: &Connection) -> bool {
        self.answered_account_uid(id) == Some(u64::from(c.owner_uid))
    }

    /// `crew_account_unsupported` for the connection `id` (AO-9), worded by role. To the host
    /// (the account the bridge signs in as has the workspace's host UID, as the server's own
    /// `auth.challenge` answer says, used for words only), how to update Crew there; to anyone
    /// else, whom to ask, named from a signed snapshot when this computer can still read one.
    async fn account_unsupported(&self, id: &str) -> super::CrewRefusal {
        let workspace = self.workspace_label(id).await;
        let Ok(c) = self.connection(id).await else {
            return super::CrewRefusal::account_unsupported_for_member(&workspace, None);
        };
        let uid = self
            .pre_authentication_request(id, "auth.challenge", json!({"device_id": c.device_id}))
            .await
            .ok()
            .and_then(|answer| answer["uid"].as_u64());
        if uid == Some(u64::from(c.owner_uid)) {
            return super::CrewRefusal::account_unsupported_for_host(&workspace, &c.ssh_target);
        }
        let host = self.host_username(id, &c).await;
        super::CrewRefusal::account_unsupported_for_member(&workspace, host.as_deref())
    }

    /// The workspace host's username, from a signed snapshot: the active principal with the
    /// host UID `hello` pinned. `None` when this computer cannot read one.
    async fn host_username(&self, id: &str, c: &Connection) -> Option<String> {
        let snapshot = self
            .signed_request(id, "workspace.snapshot", json!({}), None)
            .await
            .ok()?;
        snapshot["principals"]
            .as_array()?
            .iter()
            .find(|principal| {
                principal["uid"].as_u64() == Some(u64::from(c.owner_uid))
                    && principal["active"].as_bool() != Some(false)
            })
            .and_then(|principal| principal["username"].as_str())
            .filter(|name| biorouter_crew::valid_username(name))
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use portable_pty::{Child as PtyChild, ChildKiller, ExitStatus};
    use std::{
        io,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc, Barrier,
        },
        thread,
    };

    #[derive(Debug, Default)]
    struct FakeChildState {
        reaped: AtomicBool,
        try_wait_error: AtomicBool,
        kill_calls: AtomicUsize,
        try_wait_calls: AtomicUsize,
        active_calls: AtomicUsize,
        overlapped_calls: AtomicBool,
    }

    #[derive(Debug, Clone)]
    struct FakeChild {
        state: Arc<FakeChildState>,
        reap_on_kill: bool,
    }

    struct CallGuard<'a> {
        active_calls: &'a AtomicUsize,
    }

    impl Drop for CallGuard<'_> {
        fn drop(&mut self) {
            self.active_calls.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl FakeChild {
        fn new(reap_on_kill: bool) -> (Self, Arc<FakeChildState>) {
            let state = Arc::new(FakeChildState::default());
            (
                Self {
                    state: state.clone(),
                    reap_on_kill,
                },
                state,
            )
        }

        fn enter_call(&self) -> CallGuard<'_> {
            if self.state.active_calls.fetch_add(1, Ordering::SeqCst) > 0 {
                self.state.overlapped_calls.store(true, Ordering::SeqCst);
            }
            CallGuard {
                active_calls: &self.state.active_calls,
            }
        }
    }

    impl ChildKiller for FakeChild {
        fn kill(&mut self) -> io::Result<()> {
            let _guard = self.enter_call();
            self.state.kill_calls.fetch_add(1, Ordering::SeqCst);
            if self.reap_on_kill {
                self.state.reaped.store(true, Ordering::SeqCst);
            }
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(self.clone())
        }
    }

    impl PtyChild for FakeChild {
        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            let _guard = self.enter_call();
            self.state.try_wait_calls.fetch_add(1, Ordering::SeqCst);
            if self.state.try_wait_error.load(Ordering::SeqCst) {
                return Err(io::Error::other("synthetic try_wait failure"));
            }
            Ok(self
                .state
                .reaped
                .load(Ordering::SeqCst)
                .then(|| ExitStatus::with_exit_code(17)))
        }

        fn wait(&mut self) -> io::Result<ExitStatus> {
            self.state.reaped.store(true, Ordering::SeqCst);
            Ok(ExitStatus::with_exit_code(17))
        }

        fn process_id(&self) -> Option<u32> {
            Some(17)
        }

        #[cfg(windows)]
        fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
            None
        }
    }

    fn owned_child(fake: FakeChild) -> OwnedChild {
        OwnedChild {
            child: Box::new(fake),
            terminal_status: None,
        }
    }

    #[test]
    fn terminal_dimensions_are_bounded() {
        assert!(dimensions(80, 24).is_ok());
        assert!(dimensions(19, 24).is_err());
        assert!(dimensions(80, 4).is_err());
        assert!(dimensions(501, 24).is_err());
        assert!(dimensions(80, 201).is_err());
    }

    #[test]
    fn terminal_failure_guidance_is_allowlisted_and_never_echoes_unknown_codes() {
        assert_eq!(
            terminal_failure_message(ATTACH_FAILURE_CODE),
            Some(ATTACH_FAILURE_MESSAGE)
        );
        assert_eq!(
            terminal_failure_message(HANDOFF_FAILURE_CODE),
            Some(HANDOFF_FAILURE_MESSAGE)
        );
        assert_eq!(
            terminal_failure_message(HANDOFF_FAILED_CODE),
            Some(HANDOFF_FAILED_MESSAGE)
        );
        let malicious = "authentication_handoff_failed: secret=synthetic\ntrace";
        assert_eq!(terminal_failure_message(malicious), None);
    }

    #[test]
    fn kill_does_not_signal_again_when_kill_reaps_internally() {
        let (fake, state) = FakeChild::new(true);
        let mut owned = owned_child(fake);

        owned.kill();
        owned.kill();

        assert_eq!(state.kill_calls.load(Ordering::SeqCst), 1);
        assert_eq!(owned.terminal_status, Some(Some(17)));
    }

    #[test]
    fn kill_after_terminal_status_never_resignals() {
        let (fake, state) = FakeChild::new(false);
        state.reaped.store(true, Ordering::SeqCst);
        let mut owned = owned_child(fake);

        owned.kill();
        owned.kill();

        assert_eq!(state.kill_calls.load(Ordering::SeqCst), 0);
        assert_eq!(state.try_wait_calls.load(Ordering::SeqCst), 1);
        assert_eq!(owned.terminal_status, Some(Some(17)));
    }

    #[test]
    fn try_wait_error_permanently_disarms_future_kill() {
        let (fake, state) = FakeChild::new(true);
        state.try_wait_error.store(true, Ordering::SeqCst);
        let mut owned = owned_child(fake);

        owned.kill();
        state.try_wait_error.store(false, Ordering::SeqCst);
        owned.kill();

        assert_eq!(state.kill_calls.load(Ordering::SeqCst), 0);
        assert_eq!(state.try_wait_calls.load(Ordering::SeqCst), 1);
        assert_eq!(owned.terminal_status, Some(None));
    }

    #[test]
    fn concurrent_kill_and_reap_calls_are_serialized_by_runtime_mutex() {
        let (fake, state) = FakeChild::new(true);
        let owned = Arc::new(Mutex::new(owned_child(fake)));
        let barrier = Arc::new(Barrier::new(8));
        let mut threads = Vec::new();

        for _ in 0..8 {
            let owned = owned.clone();
            let barrier = barrier.clone();
            threads.push(thread::spawn(move || {
                barrier.wait();
                for _ in 0..8 {
                    owned.lock().unwrap().kill();
                }
            }));
        }
        for thread in threads {
            thread.join().unwrap();
        }

        assert_eq!(state.kill_calls.load(Ordering::SeqCst), 1);
        assert!(!state.overlapped_calls.load(Ordering::SeqCst));
        assert_eq!(state.active_calls.load(Ordering::SeqCst), 0);
        assert_eq!(owned.lock().unwrap().terminal_status, Some(Some(17)));
    }
}

#[cfg(test)]
mod admission_tests {
    //! Workspace admission (S3a). Tests that write credentials, spawn a fake `ssh` or move the
    //! environment run in a process of their own, as the core's other Crew tests do.
    use super::*;
    use crate::crew::{BrokerHello, Registry, WorkspaceIdentityError};
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    const WORKSPACE_ID: &str = "3f2a9c1e-77b0-4d4e-8a11-0000000000a1";
    const SOCKET: &str = "/tmp/crew-1000-0123456789abcdef0123456789abcdef/broker.sock";

    fn workspace_key() -> [u8; 32] {
        SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes()
    }

    fn lab_invitation() -> WorkspaceInvitation {
        WorkspaceInvitation {
            workspace_id: WORKSPACE_ID.into(),
            workspace_public_key: hex(&workspace_key()),
            socket_path: SOCKET.into(),
            owner_uid: 1000,
            workspace_name: Some("lab".into()),
            host_username: Some("alice".into()),
            host_display_name: Some("Alice Chen".into()),
            mode: Some(biorouter_crew::Mode::Private),
            institution_id: Some("ucsf".into()),
            ssh_host: Some("hpc.example.org".into()),
            ssh_port: None,
            proxy_jump: None,
            invitee_username: Some("bob".into()),
        }
    }

    fn fixture_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "biorouter-crew-admission-{label}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn preview_of(outcome: InvitationOutcome) -> InvitationPreview {
        match outcome {
            InvitationOutcome::Preview(preview) => *preview,
            InvitationOutcome::Saved(_) => panic!("a preview saved a connection"),
        }
    }

    fn saved_of(outcome: InvitationOutcome) -> Connection {
        match outcome {
            InvitationOutcome::Saved(connection) => *connection,
            InvitationOutcome::Preview(_) => panic!("a save only previewed"),
        }
    }

    fn refused(error: &anyhow::Error) -> InvitationRefused {
        error
            .downcast_ref::<InvitationRefused>()
            .cloned()
            .unwrap_or_else(|| panic!("an invitation refusal is typed: {error:#}"))
    }

    /// A saved connection to `workspace_id`, pinned to `key`.
    fn saved_connection(id: &str, name: &str, workspace_id: &str, key: &str) -> Connection {
        let device = SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes();
        Connection {
            id: id.into(),
            node_id: Some("ab".repeat(32)),
            name: name.into(),
            ssh_target: "bob@hpc.example.org".into(),
            port: None,
            identity_file: None,
            proxy_jump: None,
            socket_path: SOCKET.into(),
            owner_uid: 1000,
            workspace_id: workspace_id.into(),
            workspace_public_key: key.into(),
            remote_root: None,
            remote_execution: false,
            remote_access: Default::default(),
            cluster_connection_id: uuid::Uuid::new_v4().to_string(),
            mode: ClusterMode::Private,
            institution_id: Some("ucsf".into()),
            policy_epoch: 1,
            status: "connected".into(),
            last_error: None,
            device_id: hex(&Sha256::digest(device)),
            public_key: hex(&device),
        }
    }

    #[tokio::test]
    async fn invitation_parser_accepts_the_message_the_bare_line_and_legacy_status() {
        let root = fixture_root("forms");
        let manager = CrewManager::new(root.clone()).unwrap();
        let message = crew_invitation::message(&lab_invitation()).unwrap();
        let line = crew_invitation::encode(&lab_invitation()).unwrap();
        let fingerprint =
            crew_invitation::workspace_key_fingerprint(&hex(&workspace_key())).unwrap();
        for text in [
            message.clone(),
            line.clone(),
            format!("Hi Bob!\n\n{message}\n\nSee you Monday."),
        ] {
            let preview = preview_of(
                manager
                    .connection_from_invitation(&text, true, InvitationOverrides::default())
                    .await
                    .unwrap(),
            );
            assert_eq!(preview.source, InvitationSourceKind::Invitation);
            assert_eq!(preview.workspace_id, WORKSPACE_ID);
            assert_eq!(preview.workspace_name.as_deref(), Some("lab"));
            assert_eq!(preview.host_display_name.as_deref(), Some("Alice Chen"));
            assert_eq!(preview.username.as_deref(), Some("bob"));
            assert_eq!(preview.ssh_target.as_deref(), Some("bob@hpc.example.org"));
            assert_eq!(preview.workspace_mode, Some(ClusterMode::Private));
            assert_eq!(preview.mode, ClusterMode::Private);
            assert_eq!(preview.institution_id.as_deref(), Some("ucsf"));
            assert!(!preview.mode_differs);
            assert!(preview.missing.is_empty());
            assert_eq!(preview.name, "lab");
            assert_eq!(
                preview.fingerprint,
                crew_invitation::grouped_fingerprint(&fingerprint)
            );
        }
        let status = json!({"protocol": 1, "workspace_id": WORKSPACE_ID, "host_uid": 1000,
            "workspace_public_key": hex(&workspace_key()), "socket": SOCKET,
            "workspace_key_fingerprint": fingerprint})
        .to_string();
        let legacy = preview_of(
            manager
                .connection_from_invitation(
                    &format!("$ biorouter-crew status\n{status}\n$"),
                    true,
                    InvitationOverrides::default(),
                )
                .await
                .unwrap(),
        );
        assert_eq!(legacy.source, InvitationSourceKind::LegacyStatus);
        assert_eq!(legacy.workspace_mode, None);
        assert_eq!(
            legacy.missing,
            vec![
                InvitationMissing::Username,
                InvitationMissing::Server,
                InvitationMissing::Institution
            ]
        );
        // A host saving their own workspace names their login and institution.
        let host = InvitationOverrides {
            institution_id: Some("ucsf".into()),
            advanced: InvitationAdvanced {
                ssh_target: Some("alice@hpc.example.org".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let host = preview_of(
            manager
                .connection_from_invitation(&status, true, host)
                .await
                .unwrap(),
        );
        assert!(host.missing.is_empty(), "{:?}", host.missing);
        assert_eq!(host.ssh_target.as_deref(), Some("alice@hpc.example.org"));
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn invitation_parser_refuses_garbage_oversize_and_unknown_versions() {
        let root = fixture_root("refusals");
        let manager = CrewManager::new(root.clone()).unwrap();
        let cases = [
            (
                "Hi Bob, here is the thing we talked about".to_owned(),
                "invitation_not_found",
            ),
            ("brcrew1:!!!!".to_owned(), "invitation_malformed"),
            (
                "brcrew1:".to_owned() + &"A".repeat(crew_invitation::MAX_PASTED_BYTES),
                "invitation_too_long",
            ),
            (
                "brcrew1:eyJ2IjoyfQ".to_owned(),
                "invitation_unsupported_version",
            ),
        ];
        for (text, code) in cases {
            for preview in [true, false] {
                let error = manager
                    .connection_from_invitation(&text, preview, InvitationOverrides::default())
                    .await
                    .unwrap_err();
                let refusal = refused(&error);
                assert_eq!(refusal.reason(), InvitationRefusal::Unreadable(code));
                assert_eq!(refusal.api_code(), "crew_invitation_invalid");
                assert!(!error.to_string().contains("talked about"), "{error}");
            }
        }
        assert!(manager.list().await.is_empty());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_preview_saves_nothing_and_touches_no_credential() {
        let root = fixture_root("preview");
        let manager = CrewManager::new(root.clone()).unwrap();
        let message = crew_invitation::message(&lab_invitation()).unwrap();
        let preview = preview_of(
            manager
                .connection_from_invitation(&message, true, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert!(preview.existing_connection_id.is_none());
        assert!(manager.list().await.is_empty());
        assert!(manager.registry.lock().await.pending_device.is_none());
        assert_eq!(
            fs::read_dir(&root).unwrap().count(),
            0,
            "a preview writes nothing: no registry, no credential"
        );
        let _ = fs::remove_dir_all(root);
    }

    async fn preview_with(
        manager: &CrewManager,
        text: &str,
        overrides: InvitationOverrides,
    ) -> Result<InvitationPreview> {
        Ok(preview_of(
            manager
                .connection_from_invitation(text, true, overrides)
                .await?,
        ))
    }

    #[tokio::test]
    async fn a_preview_applies_the_persons_choices_and_only_the_invitations_hints() {
        let root = fixture_root("choices");
        let manager = CrewManager::new(root.clone()).unwrap();
        let text = crew_invitation::message(&WorkspaceInvitation {
            ssh_port: Some(2222),
            proxy_jump: Some("gateway.example.org".into()),
            ..lab_invitation()
        })
        .unwrap();
        let hinted = preview_with(&manager, &text, InvitationOverrides::default())
            .await
            .unwrap();
        assert_eq!(
            (hinted.port, hinted.proxy_jump.as_deref()),
            (Some(2222), Some("gateway.example.org"))
        );
        // A login from the person's own SSH settings brings its own port and route.
        let alias = InvitationOverrides {
            advanced: InvitationAdvanced {
                ssh_target: Some("hpc".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let alias = preview_with(&manager, &text, alias).await.unwrap();
        assert_eq!(alias.ssh_target.as_deref(), Some("hpc"));
        assert_eq!((alias.port, alias.proxy_jump), (None, None));
        let no_jump = InvitationOverrides {
            advanced: InvitationAdvanced {
                proxy_jump: Some(String::new()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            preview_with(&manager, &text, no_jump)
                .await
                .unwrap()
                .proxy_jump,
            None
        );
        let public = InvitationOverrides {
            username: Some("@robert".into()),
            mode: Some(ClusterMode::Public),
            ..Default::default()
        };
        let public = preview_with(&manager, &text, public).await.unwrap();
        assert!(public.mode_differs && public.missing.is_empty());
        assert_eq!(public.ssh_target.as_deref(), Some("robert@hpc.example.org"));
        assert_eq!(public.institution_id.as_deref(), Some("ucsf"));
        for bad in [
            InvitationOverrides {
                username: Some("b ob".into()),
                ..Default::default()
            },
            InvitationOverrides {
                institution_id: Some("UCSF Health!".into()),
                ..Default::default()
            },
            InvitationOverrides {
                advanced: InvitationAdvanced {
                    ssh_target: Some("-oProxyCommand=evil".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        ] {
            let error = preview_with(&manager, &text, bad).await.unwrap_err();
            assert_eq!(refused(&error).reason(), InvitationRefusal::InvalidChoice);
        }
        assert!(manager.list().await.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_preview_names_the_saved_connection_and_never_re_pins_a_workspace() {
        let root = fixture_root("saved");
        let manager = CrewManager::new(root.clone()).unwrap();
        let text = crew_invitation::message(&lab_invitation()).unwrap();
        let key = hex(&workspace_key());
        let other_workspace = "3f2a9c1e-77b0-4d4e-8a11-0000000000b2";
        manager.registry.lock().await.connections = vec![
            saved_connection("same", "lab", WORKSPACE_ID, &key),
            saved_connection("elsewhere", "lab", other_workspace, &"12".repeat(32)),
        ];
        let preview = preview_with(&manager, &text, InvitationOverrides::default())
            .await
            .unwrap();
        assert_eq!(preview.existing_connection_id.as_deref(), Some("same"));
        manager.registry.lock().await.connections.remove(0);
        let preview = preview_with(&manager, &text, InvitationOverrides::default())
            .await
            .unwrap();
        assert_eq!(preview.existing_connection_id, None);
        assert_eq!(preview.name, "lab \u{2014} hpc.example.org");
        // The same workspace ID pinned to another key is refused, preview or save.
        manager
            .registry
            .lock()
            .await
            .connections
            .push(saved_connection(
                "tampered",
                "lab",
                WORKSPACE_ID,
                &hex(&SigningKey::from_bytes(&[3; 32]).verifying_key().to_bytes()),
            ));
        for preview in [true, false] {
            let error = manager
                .connection_from_invitation(&text, preview, InvitationOverrides::default())
                .await
                .unwrap_err();
            let refusal = refused(&error);
            assert_eq!(refusal.reason(), InvitationRefusal::IdentityConflict);
            assert_eq!(refusal.api_code(), "crew_invitation_conflict");
            assert_eq!(refusal.connection_id(), Some("tampered"));
        }
        assert_eq!(manager.list().await.len(), 2);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_pending_answer_maps_to_each_join_state() {
        let far = now_seconds() + 3600;
        let invited = json!({"invited": true, "join_id": "join-1", "workspace_name": "lab",
            "inviter": {"username": "alice", "display_name": "Alice Chen"},
            "add_device": false, "approved": false, "expires_at": far, "expired": false});
        let with = |patch: Value| {
            let mut answer = invited.clone();
            for (key, value) in patch.as_object().unwrap() {
                answer[key] = value.clone();
            }
            answer
        };
        let state_if = |answer: &Value, refused_here: bool| {
            PendingInvitation::read(answer)
                .unwrap()
                .map(|pending| pending.state(refused_here))
        };
        let state = |answer: &Value| state_if(answer, false);
        assert_eq!(state(&invited), Some(JoinState::Invited));
        assert_eq!(
            state(&with(json!({"approved": true}))),
            Some(JoinState::Approved)
        );
        // The join-wide refusal alone is not this computer's: it may be another device's.
        let refused = with(json!({"approved": true, "last_refusal": "code_mismatch"}));
        assert!(
            PendingInvitation::read(&refused)
                .unwrap()
                .unwrap()
                .last_refusal
        );
        assert_eq!(state(&refused), Some(JoinState::Approved));
        assert_eq!(state_if(&refused, true), Some(JoinState::CodeMismatch));
        assert_eq!(
            state_if(&with(json!({"expired": true, "approved": true})), true),
            Some(JoinState::Expired)
        );
        assert_eq!(
            state(&with(json!({"expired": null, "expires_at": 1}))),
            Some(JoinState::Expired)
        );
        assert_eq!(state(&json!({"invited": false})), None);
        let pending = PendingInvitation::read(&invited).unwrap().unwrap();
        assert_eq!(pending.join_id, "join-1");
        assert_eq!(
            pending.inviter,
            Some(JoinPerson {
                username: "alice".into(),
                display_name: "Alice Chen".into()
            })
        );
        // A display name with nothing visible left is shown as the username; a username that
        // is not an account name drops the inviter rather than showing it.
        let blank =
            with(json!({"inviter": {"username": "alice", "display_name": "\u{200b}\u{202e}"}}));
        let pending = PendingInvitation::read(&blank).unwrap().unwrap();
        assert_eq!(pending.inviter.unwrap().display_name, "alice");
        let control = with(json!({"inviter": {"username": "al\u{7}ice"}}));
        assert!(PendingInvitation::read(&control)
            .unwrap()
            .unwrap()
            .inviter
            .is_none());
        for malformed in [
            json!({}),
            json!({"invited": "yes"}),
            json!({"invited": true}),
            with(json!({"join_id": "join 1"})),
            with(json!({"join_id": "x".repeat(129)})),
            with(json!({"approved": "true"})),
            with(json!({"expires_at": "soon"})),
        ] {
            assert!(PendingInvitation::read(&malformed).is_err(), "{malformed}");
        }
    }

    #[test]
    fn only_this_computers_own_refusal_withholds_a_claim() {
        let pending = |join_id: &str, last_refusal: bool| {
            let mut answer = json!({"invited": true, "join_id": join_id, "approved": true});
            if last_refusal {
                answer["last_refusal"] = json!("code_mismatch");
            }
            PendingInvitation::read(&answer).unwrap()
        };
        let claim = RefusedClaim {
            device_id: "d-desk".into(),
            join_id: "join-1".into(),
            at: 10,
        };
        let verdict = |device: &str, answer: Option<PendingInvitation>, asked_at: u64| {
            let verdict = claim.judge(device, answer.as_ref(), asked_at);
            (verdict.refused_here, verdict.keep)
        };
        // Asked after the refusal was recorded: it stands while the workspace still reports a
        // refusal for this join, and an answer without one (a new approval) forgets it.
        assert_eq!(verdict("d-desk", pending("join-1", true), 11), (true, true));
        assert_eq!(
            verdict("d-desk", pending("join-1", false), 11),
            (false, false)
        );
        // A new invitation, or none, outdates it; so does another device's key.
        assert_eq!(
            verdict("d-desk", pending("join-2", true), 11),
            (false, false)
        );
        assert_eq!(verdict("d-desk", None, 11), (false, false));
        assert_eq!(
            verdict("d-lap", pending("join-1", true), 11),
            (false, false)
        );
        // An answer to a question asked before the refusal was recorded may predate it: it can
        // neither clear the record nor contradict it.
        assert_eq!(verdict("d-desk", pending("join-1", false), 9), (true, true));
        assert_eq!(verdict("d-desk", None, 9), (false, true));
        assert_eq!(
            verdict("d-desk", pending("join-2", false), 9),
            (false, true)
        );
        assert!(claim_clock_tick() < claim_clock_tick());
    }

    #[test]
    fn a_broker_refusal_is_read_only_from_the_transport_envelope() {
        let refusal = anyhow::anyhow!(
            "{BROKER_REFUSAL_PREFIX}{}",
            json!({"code": "code_mismatch", "message": "code_mismatch: no"})
        );
        assert_eq!(
            broker_refusal(&refusal),
            Some(("code_mismatch".into(), "code_mismatch: no".into()))
        );
        assert_eq!(broker_refusal(&anyhow::anyhow!("code_mismatch: no")), None);
        assert_eq!(
            broker_refusal(&anyhow::anyhow!("{BROKER_REFUSAL_PREFIX}not json")),
            None
        );
        assert_eq!(
            JoinRefusal::from_broker_code("code_mismatch").api_code(),
            "crew_join_code_mismatch"
        );
        assert_eq!(
            JoinRefusal::from_broker_code("something_new"),
            JoinRefusal::Refused
        );
    }

    #[test]
    fn jump_hops_keep_the_host_and_port_and_drop_the_user() {
        assert_eq!(
            jump_hop("alice@gw.example.org:2222"),
            Some(("gw.example.org".into(), Some(2222)))
        );
        assert_eq!(jump_hop("ssh://gw"), Some(("gw".into(), None)));
        for refused in [
            "-oProxyCommand=evil",
            "[::1]:22",
            "gw:0",
            "gw:port",
            "",
            "a/b",
        ] {
            assert_eq!(jump_hop(refused), None, "{refused}");
        }
    }

    #[test]
    fn the_device_code_is_the_one_the_broker_checks() {
        let device = SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes();
        let code = biorouter_crew::format_device_code(&biorouter_crew::device_code(
            WORKSPACE_ID,
            &workspace_key(),
            &device,
        ));
        assert_eq!(code.len(), 19);
        assert!(biorouter_crew::device_code_matches(
            &code,
            WORKSPACE_ID,
            &workspace_key(),
            &device
        ));
        let other = SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes();
        assert!(!biorouter_crew::device_code_matches(
            &code,
            WORKSPACE_ID,
            &workspace_key(),
            &other
        ));
    }

    #[tokio::test]
    async fn a_failed_handoff_is_typed_for_people_and_keeps_its_diagnostic_for_logs() {
        let manager = manager().unwrap();
        let connection_id = format!("handoff-failure-{}", uuid::Uuid::new_v4());
        manager.registry.lock().await.connections.push(Connection {
            id: connection_id.clone(),
            ..saved_connection("", "lab", WORKSPACE_ID, &hex(&workspace_key()))
        });
        let auth_id = uuid::Uuid::new_v4().to_string();
        let controller = uuid::Uuid::new_v4().to_string();
        let session = AuthSession {
            info: AuthenticationSession {
                authentication_id: auth_id.clone(),
                connection_id: connection_id.clone(),
                controller_id: controller.clone(),
                instance_id: INSTANCE.clone(),
            },
            request_id: uuid::Uuid::new_v4().to_string(),
            binding: Mutex::new(binding(&connection_id).await.unwrap()),
            adopted: Arc::new(AtomicBool::new(false)),
            plan: AuthenticationPlan {
                program: "ssh".into(),
                args: Vec::new(),
                connection_id: connection_id.clone(),
                authentication_id: auth_id.clone(),
            },
            logins: Vec::new(),
            created: Instant::now(),
            used: Mutex::new(SystemTime::now()),
            typed: AtomicBool::new(false),
            size: dimensions(80, 24).unwrap(),
            started: Mutex::new(true),
            runtime: Mutex::new(None),
            purpose: Purpose::Connection,
        };
        SESSIONS
            .lock()
            .unwrap()
            .insert(auth_id.clone(), Arc::new(session));

        let error = handoff(&auth_id, &controller).await.unwrap_err();
        let typed = error
            .downcast_ref::<HandoffFailed>()
            .expect("a failed handoff is typed");
        assert_eq!(typed.api_code(), "crew_handoff_failed");
        assert_eq!(error.to_string(), HANDOFF_FAILED_MESSAGE);
        assert!(typed.log_message().starts_with(HANDOFF_FAILURE_MESSAGE));
        assert!(typed
            .log_message()
            .contains("Authentication terminal unavailable"));
        assert!(!typed.workspace_identity_mismatch());
        // Only a missing Crew program keeps the master (OW-9); this cause disconnected.
        assert!(!typed.bridge_missing());
        assert!(SESSIONS.lock().unwrap().get(&auth_id).is_none());
        let saved = manager.connection(&connection_id).await.unwrap();
        assert_eq!(saved.status, "disconnected");
        assert_eq!(saved.last_error.as_deref(), Some(HANDOFF_FAILED_MESSAGE));

        let identity = HandoffFailed::wrap(WorkspaceIdentityError::wrap(anyhow::anyhow!(
            "Workspace identity mismatch"
        )));
        let identity = identity.downcast_ref::<HandoffFailed>().unwrap();
        assert!(identity.workspace_identity_mismatch());
        assert_eq!(identity.api_code(), HANDOFF_FAILED_CODE);
        assert!(!identity.bridge_missing());

        // A missing Crew program, however deep in the chain, is said as one, under the code
        // older clients map.
        let missing = HandoffFailed::wrap(
            anyhow::Error::new(super::super::SshFailure {
                kind: super::super::SshFailureKind::BridgeMissing,
                code: "ssh_eof".into(),
                status: "exit_127".into(),
                description: "SSH closed before the broker answered".into(),
                detail: None,
                host: None,
                outcome_unknown: false,
            })
            .context("while connecting"),
        );
        let missing = missing.downcast_ref::<HandoffFailed>().unwrap();
        assert!(missing.bridge_missing());
        assert_eq!(missing.api_code(), HANDOFF_FAILED_CODE);

        SESSIONS.lock().unwrap().remove(&auth_id);
        manager
            .registry
            .lock()
            .await
            .connections
            .retain(|c| c.id != connection_id);
    }

    /// A development profile's sign-in passes the daemon's askpass helper (and the display it
    /// asks on) when one is set, so an automated test can sign in to an account that takes a
    /// password (OW-9), and still nothing else the daemon holds; unset, nothing changes.
    #[cfg(unix)]
    #[test]
    fn a_development_sign_in_passes_an_askpass_helper_only_when_set() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile").to_string_lossy().into_owned();
        let plan = AuthenticationPlan {
            program: "ssh".into(),
            args: vec!["-M".into(), "lab".into()],
            connection_id: "c".into(),
            authentication_id: "a".into(),
        };
        let seam = ["SSH_ASKPASS", "SSH_ASKPASS_REQUIRE", "DISPLAY"];
        {
            let _env = crate::test_sandbox::relocate_path_root_and(
                profile.as_str(),
                [
                    ("BIOROUTER_DEV_PROFILE_ROOT", Some(profile.as_str())),
                    ("SSH_ASKPASS", Some("/opt/test/askpass")),
                    ("SSH_ASKPASS_REQUIRE", Some("force")),
                    ("DISPLAY", Some(":0")),
                    ("SSH_AUTH_SOCK", Some("/tmp/agent.sock")),
                ],
            );
            let built = command(&plan);
            assert_eq!(
                seam.map(|name| built
                    .get_env(name)
                    .map(|v| v.to_string_lossy().into_owned())),
                [
                    Some("/opt/test/askpass".to_owned()),
                    Some("force".to_owned()),
                    Some(":0".to_owned())
                ]
            );
            assert!(built.get_env("SSH_AUTH_SOCK").is_none());
            assert_eq!(
                built.get_env("HOME"),
                Some(Path::new(&profile).join("home").as_os_str())
            );
        }
        let _env = crate::test_sandbox::relocate_path_root_and(
            profile.as_str(),
            [
                ("BIOROUTER_DEV_PROFILE_ROOT", Some(profile.as_str())),
                ("SSH_ASKPASS", None),
                ("SSH_ASKPASS_REQUIRE", None),
                ("DISPLAY", None),
            ],
        );
        let built = command(&plan);
        for name in seam {
            assert!(built.get_env(name).is_none(), "{name}");
        }
    }

    /// Point the profile, credentials and `ssh` of this process at `root`: file credentials
    /// under a development profile, never the OS keychain. Only inside a process of its own.
    #[cfg(unix)]
    fn isolated_env(root: &Path) -> env_lock::EnvGuard<'static> {
        let profile_root = root.join("profile");
        fs::create_dir_all(&profile_root).unwrap();
        let original_path = std::env::var("PATH").unwrap_or_default();
        let path = format!("{}:{original_path}", root.join("bin").display());
        let profile = profile_root.to_string_lossy().into_owned();
        crate::test_sandbox::relocate_path_root_and(
            profile.as_str(),
            [
                ("BIOROUTER_DEV_PROFILE_ROOT", Some(profile.as_str())),
                ("BIOROUTER_DISABLE_KEYRING", Some("true")),
                ("PATH", Some(path.as_str())),
            ],
        )
    }

    /// A fake `ssh`. `-G` prints `hosts`' lines for its last argument first, then settings the
    /// SSH preflight accepts. As a bridge, it logs every request line and answers
    /// `auth.challenge`, then each of `answers` (a method and its whole envelope, `{"result":
    /// …}` or `{"error": …}`), then anything else with `{"accepted_method":"fixture"}`.
    #[cfg(unix)]
    fn write_fake_ssh(root: &Path, hosts: &[(&str, &[&str])], answers: &[(&str, Value)]) {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let quoted = |text: &str| {
            assert!(
                !text.contains('\'') && !text.contains('%'),
                "fixture text must survive sh quoting and printf: {text}"
            );
            format!("'{text}'")
        };
        let mut cases = String::new();
        for (host, lines) in hosts {
            let lines: Vec<String> = lines.iter().map(|line| quoted(line)).collect();
            cases.push_str(&format!(
                "    {}) printf '%s\\n' {} ;;\n",
                quoted(host),
                lines.join(" ")
            ));
        }
        let challenge = json!({"workspace_id": WORKSPACE_ID, "nonce": "nonce", "uid": 10001});
        let mut branches = format!(
            "  if printf '%s\\n' \"$line\" | grep -q '\"method\":\"auth.challenge\"'; then\n    printf '{{\"id\":\"%s\",\"result\":%s}}\\n' \"$id\" {}\n",
            quoted(&challenge.to_string())
        );
        for (method, envelope) in answers {
            // An apostrophe, which only a JSON string can hold, as its escape: the same JSON,
            // and one sh word.
            let envelope = envelope.to_string().replace('\'', "\\u0027");
            let rest = envelope
                .strip_prefix('{')
                .expect("an envelope is an object");
            branches.push_str(&format!(
                "  elif printf '%s\\n' \"$line\" | grep -q '\"method\":\"{method}\"'; then\n    printf '{{\"id\":\"%s\",%s\\n' \"$id\" {}\n",
                quoted(rest)
            ));
        }
        let script = format!(
            r#"#!/bin/sh
log='{log}'
if [ "$1" = "-G" ]; then
  for last; do :; done
  case "$last" in
{cases}  esac
  printf '%s\n' 'hostname 127.0.0.1' 'port 22' 'stricthostkeychecking yes' \
    'forwardagent no' 'forwardx11 no' 'permitlocalcommand no' \
    'clearallforwardings yes' 'nohostauthenticationforlocalhost no' \
    'tunnel no' 'forkafterauthentication no' \
    'gssapidelegatecredentials no' 'proxycommand none' \
    'controlmaster no' 'controlpersist no' 'controlpath none'
  exit 0
fi
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
{branches}  else
    printf '{{"id":"%s","result":{{"accepted_method":"fixture"}}}}\n' "$id"
  fi
done
"#,
            log = root.join("requests.log").display()
        );
        crate::test_sandbox::write_executable(bin.join("ssh"), script, 0o700);
    }

    #[cfg(unix)]
    fn logged(root: &Path, method: &str) -> Vec<String> {
        let needle = format!("\"method\":\"{method}\"");
        fs::read_to_string(root.join("requests.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains(&needle))
            .map(str::to_owned)
            .collect()
    }

    /// A fresh bridge for `connection`, replacing (and closing) any earlier one.
    #[cfg(unix)]
    async fn attach_transport(manager: &CrewManager, connection: &Connection) {
        let control = manager.control_path(&connection.id).unwrap();
        let fresh = transport::Transport::connect(connection, &control)
            .await
            .unwrap();
        let old = manager.transports.lock().await.insert(
            connection.id.clone(),
            Arc::new(tokio::sync::Mutex::new(fresh)),
        );
        if let Some(old) = old {
            old.lock().await.close().await;
        }
    }

    /// What the broker's `hello` announced, as a verified connect would remember it.
    fn remember_hello(
        manager: &CrewManager,
        id: &str,
        signature_version: u8,
        capabilities: &[&str],
    ) {
        let signed = signature_version >= 2;
        manager.brokers.lock().unwrap().insert(
            id.into(),
            BrokerHello {
                signature_version,
                capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
                workspace_name: signed.then(|| "lab".into()),
                mode: signed.then_some(ClusterMode::Private),
                institution_id: signed.then(|| "ucsf".into()),
                policy_epoch: signed.then_some(1),
                storage: None,
                version: None,
            },
        );
    }

    /// A connected manager holding `connection`, whose device key is `device`.
    #[cfg(unix)]
    async fn connected_manager(
        root: &Path,
        connection: &Connection,
        device: &SigningKey,
        capabilities: &[&str],
    ) -> Arc<CrewManager> {
        let registry = Registry {
            connections: vec![connection.clone()],
            ..Default::default()
        };
        fs::write(
            root.join("connections.json"),
            serde_json::to_vec(&registry).unwrap(),
        )
        .unwrap();
        let manager = Arc::new(CrewManager::new(root.to_owned()).unwrap());
        manager
            .write_credential(
                &format!("device:{}", connection.id),
                &hex(&device.to_bytes()),
            )
            .unwrap();
        remember_hello(&manager, &connection.id, 2, capabilities);
        attach_transport(&manager, connection).await;
        manager
    }

    /// Bob's connection to `lab`, with the device key it saved.
    fn joiner(id: &str) -> (Connection, SigningKey) {
        let device = SigningKey::from_bytes(&[7; 32]);
        (
            saved_connection(id, "lab", WORKSPACE_ID, &hex(&workspace_key())),
            device,
        )
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_private_invitation_saves_pinned_with_its_institution() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("save");
        let _env = isolated_env(&root);
        let profile = root.join("crew");
        let manager = CrewManager::new(profile.clone()).unwrap();
        let message = crew_invitation::message(&lab_invitation()).unwrap();
        preview_with(&manager, &message, InvitationOverrides::default())
            .await
            .unwrap();
        assert!(!profile.exists(), "a preview writes nothing");

        let saved = saved_of(
            manager
                .connection_from_invitation(&message, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(
            (saved.mode, saved.institution_id.as_deref()),
            (ClusterMode::Private, Some("ucsf"))
        );
        assert_eq!(
            (
                saved.workspace_id.as_str(),
                saved.workspace_public_key.as_str(),
                saved.socket_path.as_str(),
                saved.owner_uid
            ),
            (WORKSPACE_ID, hex(&workspace_key()).as_str(), SOCKET, 1000)
        );
        assert_eq!(saved.ssh_target, "bob@hpc.example.org");
        assert_eq!((saved.name.as_str(), saved.port), ("lab", None));
        let secret: [u8; 32] = unhex(
            &manager
                .read_credential(&format!("device:{}", saved.id))
                .unwrap(),
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert_eq!(
            hex(&SigningKey::from_bytes(&secret).verifying_key().to_bytes()),
            saved.public_key
        );

        // Pasting the same invitation again keeps the one device key (and so the one code).
        let again = saved_of(
            manager
                .connection_from_invitation(&message, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(
            (again.id.as_str(), again.public_key.as_str()),
            (saved.id.as_str(), saved.public_key.as_str())
        );
        let robert = InvitationOverrides {
            username: Some("robert".into()),
            ..Default::default()
        };
        let error = manager
            .connection_from_invitation(&message, false, robert)
            .await
            .unwrap_err();
        assert_eq!(refused(&error).api_code(), "crew_connection_exists");
        assert_eq!(refused(&error).connection_id(), Some(saved.id.as_str()));
        let restarted = CrewManager::new(profile).unwrap();
        assert_eq!(restarted.list().await.len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    /// A fake `ssh -G` whose settings sign in to `hpc.example.org` as `user`, where OpenSSH's
    /// own default (`-F none`) is `localme`, the local account.
    #[cfg(unix)]
    fn write_user_ssh(root: &Path, user: &str) {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let script = format!(
            r#"#!/bin/sh
[ "$1" = "-G" ] || exit 1
none=0
prev=
for arg; do [ "$prev" = "-F" ] && [ "$arg" = "none" ] && none=1; prev=$arg; done
for last; do :; done
host=${{last##*@}}
if [ "$none" = 0 ] && [ "$host" = "hpc.example.org" ]; then
  printf 'user %s
hostname %s
port 22
' '{user}' "$host"
else
  printf 'user localme
hostname %s
port 22
' "$host"
fi
"#
        );
        crate::test_sandbox::write_executable(bin.join("ssh"), script, 0o700);
    }

    /// W2-DMN-2: on the workspace's own server, the join plans the member's own account over
    /// loopback, with no jump host: the invitation's address and jump host are for reaching the
    /// server from elsewhere. A jump host or a login the person typed is still theirs.
    #[test]
    fn on_the_server_itself_the_route_is_localhost_with_no_jump_host() {
        let invitation = WorkspaceInvitation {
            ssh_host: Some("172.31.33.135".into()),
            proxy_jump: Some("34.213.212.212".into()),
            ..lab_invitation()
        };
        let route = planned_route(&invitation, &InvitationOverrides::default(), true).unwrap();
        assert_eq!(route.ssh_target.as_deref(), Some("bob@localhost"));
        assert_eq!(route.proxy_jump, None);
        let elsewhere = planned_route(&invitation, &InvitationOverrides::default(), false).unwrap();
        assert_eq!(elsewhere.ssh_target.as_deref(), Some("bob@172.31.33.135"));
        assert_eq!(elsewhere.proxy_jump.as_deref(), Some("34.213.212.212"));
        let typed_jump = InvitationOverrides {
            advanced: InvitationAdvanced {
                proxy_jump: Some("gateway.example.org".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            planned_route(&invitation, &typed_jump, true)
                .unwrap()
                .proxy_jump
                .as_deref(),
            Some("gateway.example.org")
        );
        let alias = InvitationOverrides {
            advanced: InvitationAdvanced {
                ssh_target: Some("hpc".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            planned_route(&invitation, &alias, true)
                .unwrap()
                .ssh_target
                .as_deref(),
            Some("hpc")
        );
    }

    /// G5: with no login, port or jump host of their own, an invitation is saved under the
    /// person's own `Host` entry for the very login it plans (the same user, host name and
    /// port), so the identity file and route they keep there apply. A choice of theirs, the
    /// server's own loopback login, and a connection already saved under the planned login
    /// are kept as they are.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_invitation_is_saved_under_the_persons_own_alias_for_its_login() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("own-alias");
        let _env = isolated_env(&root);
        async fn planned(
            manager: &CrewManager,
            message: &str,
            overrides: InvitationOverrides,
        ) -> Option<String> {
            preview_with(manager, message, overrides)
                .await
                .unwrap()
                .ssh_target
        }
        let bob: &[&str] = &["user bob", "hostname hpc.example.org", "port 22"];
        let robert: &[&str] = &["user robert", "hostname hpc.example.org", "port 22"];
        let other_port: &[&str] = &["user bob", "hostname hpc.example.org", "port 2222"];
        let local: &[&str] = &["user bob", "hostname localhost", "port 22"];
        let delegated: &[&str] = &[
            "user bob",
            "hostname hpc.example.org",
            "port 22",
            "gssapidelegatecredentials yes",
        ];
        write_fake_ssh(
            &root,
            &[
                ("bob@hpc.example.org", bob),
                ("robert@hpc.example.org", robert),
                ("bob@localhost", local),
                ("lab-robert", robert),
                ("lab-port", other_port),
                ("lab-delegated", delegated),
                ("lab-hpc", bob),
                ("lab-local", local),
            ],
            &[],
        );
        let config = root.join("profile/home/.ssh/config");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        let earlier = CrewManager::new(root.join("earlier")).unwrap();
        let message = crew_invitation::message(&lab_invitation()).unwrap();
        // Saved before the person had an entry for the server, under the planned login.
        let before = saved_of(
            earlier
                .connection_from_invitation(&message, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(before.ssh_target, "bob@hpc.example.org");
        fs::write(
            &config,
            "Host lab-robert\n  User robert\nHost lab-port\n  Port 2222\nHost lab-delegated\n  GSSAPIDelegateCredentials yes\nHost lab-hpc\n  User bob\n  IdentityFile /keys/lab\nHost lab-local\n",
        )
        .unwrap();

        // Another account and another port are other logins, and an entry Crew's connection
        // preflight refuses (delegated credentials) could not connect; the entry for this one
        // that Crew can use is.
        let manager = CrewManager::new(root.join("crew")).unwrap();
        let preview = preview_with(&manager, &message, InvitationOverrides::default())
            .await
            .unwrap();
        assert_eq!(
            (preview.ssh_target.as_deref(), preview.port),
            (Some("lab-hpc"), None)
        );
        assert_eq!(preview.server_label.as_deref(), Some("lab-hpc"));
        assert_eq!(preview.login_mismatch, None);
        let saved = saved_of(
            manager
                .connection_from_invitation(&message, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!((saved.ssh_target.as_str(), saved.port), ("lab-hpc", None));
        let again = saved_of(
            manager
                .connection_from_invitation(&message, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(again.id, saved.id);
        // A connection saved under the planned login keeps it: pasting again finds it.
        let kept = saved_of(
            earlier
                .connection_from_invitation(&message, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(
            (kept.id.as_str(), kept.ssh_target.as_str()),
            (before.id.as_str(), "bob@hpc.example.org")
        );

        // A username the person typed is matched like the invitation's.
        let typed_user = InvitationOverrides {
            username: Some("robert".into()),
            ..Default::default()
        };
        assert_eq!(
            planned(&manager, &message, typed_user).await.as_deref(),
            Some("lab-robert")
        );
        // A login, port or jump host the person chose is theirs, exactly as typed.
        let advanced = |advanced: InvitationAdvanced| InvitationOverrides {
            advanced,
            ..Default::default()
        };
        for choice in [
            InvitationAdvanced {
                ssh_target: Some("bob@hpc.example.org".into()),
                ..Default::default()
            },
            InvitationAdvanced {
                port: Some(22),
                ..Default::default()
            },
            InvitationAdvanced {
                proxy_jump: Some("gateway.example.org".into()),
                ..Default::default()
            },
        ] {
            assert_eq!(
                planned(&manager, &message, advanced(choice))
                    .await
                    .as_deref(),
                Some("bob@hpc.example.org")
            );
        }
        // On the server itself the login is loopback, whatever entry names it.
        let on_the_server = crew_invitation::message(&WorkspaceInvitation {
            ssh_host: Some("localhost".into()),
            ..lab_invitation()
        })
        .unwrap();
        assert_eq!(
            planned(&manager, &on_the_server, InvitationOverrides::default())
                .await
                .as_deref(),
            Some("bob@localhost")
        );
        let _ = fs::remove_dir_all(root);
    }

    /// W2-DMN-3: an invitation that names another account than the one this computer's SSH
    /// settings sign in to the server as says so, with both. A username the person typed, or a
    /// login of their own, is theirs; and OpenSSH's default user is not a setting.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_preview_says_when_the_invitation_names_another_account() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("login-mismatch");
        let _env = isolated_env(&root);
        write_user_ssh(&root, "crew_gina");
        let manager = CrewManager::new(root.join("crew")).unwrap();
        let message = crew_invitation::message(&lab_invitation()).unwrap();
        let preview = preview_with(&manager, &message, InvitationOverrides::default())
            .await
            .unwrap();
        assert_eq!(
            preview.login_mismatch,
            Some(LoginMismatch {
                config_user: "crew_gina".into(),
                invitee: "bob".into(),
            })
        );
        let typed = InvitationOverrides {
            username: Some("bob".into()),
            ..Default::default()
        };
        assert_eq!(
            preview_with(&manager, &message, typed)
                .await
                .unwrap()
                .login_mismatch,
            None
        );
        // Settings that name the invited account, or none at all: nothing to say.
        write_user_ssh(&root, "bob");
        assert_eq!(
            preview_with(&manager, &message, InvitationOverrides::default())
                .await
                .unwrap()
                .login_mismatch,
            None
        );
        write_user_ssh(&root, "localme");
        assert_eq!(
            preview_with(&manager, &message, InvitationOverrides::default())
                .await
                .unwrap()
                .login_mismatch,
            None
        );
        let _ = fs::remove_dir_all(root);
    }

    /// W2-DMN-3: a saved connection to the workspace under another login that never connected
    /// (someone else's invitation, pasted first) is not offered as the one to open. The preview
    /// offers it for replacement; a save replaces it only when asked to, by its ID; and one
    /// that has connected, or signs in as the planned login, is still the one to open.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_never_connected_connection_under_another_login_can_be_replaced() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("replace");
        let _env = isolated_env(&root);
        write_user_ssh(&root, "localme");
        let profile = root.join("crew");
        let manager = CrewManager::new(profile.clone()).unwrap();
        let theirs = crew_invitation::message(&WorkspaceInvitation {
            invitee_username: Some("crew_bob".into()),
            ..lab_invitation()
        })
        .unwrap();
        let mine = crew_invitation::message(&lab_invitation()).unwrap();
        let wrong = saved_of(
            manager
                .connection_from_invitation(&theirs, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(wrong.ssh_target, "crew_bob@hpc.example.org");
        assert!(wrong.node_id.is_none(), "it never connected");

        let preview = preview_with(&manager, &mine, InvitationOverrides::default())
            .await
            .unwrap();
        assert_eq!(preview.existing_connection_id, None);
        assert_eq!(
            preview.replaceable_connection_id.as_deref(),
            Some(wrong.id.as_str())
        );
        assert_eq!(preview.name, "lab", "its own name, not a second one");

        // Not asked to replace: refused, naming the way on, and nothing changes.
        let error = manager
            .connection_from_invitation(&mine, false, InvitationOverrides::default())
            .await
            .unwrap_err();
        assert_eq!(refused(&error).api_code(), "crew_connection_exists");
        assert!(error.to_string().contains("Replace it"), "{error}");
        let other_id = InvitationOverrides {
            replace: Some("some-other-id".into()),
            ..Default::default()
        };
        assert!(manager
            .connection_from_invitation(&mine, false, other_id)
            .await
            .is_err());
        assert_eq!(manager.list().await.len(), 1);

        // Asked to: the never-connected connection and its key go, and mine is saved.
        let replace = InvitationOverrides {
            replace: Some(wrong.id.clone()),
            ..Default::default()
        };
        let saved = saved_of(
            manager
                .connection_from_invitation(&mine, false, replace)
                .await
                .unwrap(),
        );
        assert_eq!(saved.ssh_target, "bob@hpc.example.org");
        let listed = manager.list().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, saved.id);
        assert!(manager
            .read_credential(&format!("device:{}", wrong.id))
            .is_err());

        // A connection that has connected is the one to open, whatever its login.
        manager.registry.lock().await.connections[0].node_id = Some("ab".repeat(32));
        let preview = preview_with(&manager, &theirs, InvitationOverrides::default())
            .await
            .unwrap();
        assert_eq!(
            preview.existing_connection_id.as_deref(),
            Some(saved.id.as_str())
        );
        assert_eq!(preview.replaceable_connection_id, None);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_private_choice_without_an_institution_saves_nothing() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("save-public");
        let _env = isolated_env(&root);
        let manager = CrewManager::new(root.join("crew")).unwrap();
        let public = crew_invitation::message(&WorkspaceInvitation {
            mode: Some(biorouter_crew::Mode::Public),
            institution_id: None,
            ..lab_invitation()
        })
        .unwrap();
        let private = InvitationOverrides {
            mode: Some(ClusterMode::Private),
            ..Default::default()
        };
        let error = manager
            .connection_from_invitation(&public, false, private)
            .await
            .unwrap_err();
        assert_eq!(
            refused(&error).reason(),
            InvitationRefusal::Missing(InvitationMissing::Institution)
        );
        assert!(manager.list().await.is_empty());
        assert!(!root.join("crew").exists(), "a refused save writes nothing");
        let joined_public = saved_of(
            manager
                .connection_from_invitation(&public, false, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(
            (joined_public.mode, joined_public.institution_id),
            (ClusterMode::Public, None)
        );
        let _ = fs::remove_dir_all(root);
    }

    /// Bob's computer, connected to a broker that announced `capabilities`, in this process's
    /// own environment. The fake `ssh` is rewritten per case.
    #[cfg(unix)]
    async fn joiner_fixture(
        label: &str,
        id: &str,
        capabilities: &[&str],
    ) -> (
        PathBuf,
        env_lock::EnvGuard<'static>,
        Connection,
        Arc<CrewManager>,
    ) {
        let root = fixture_root(label);
        let (connection, device) = joiner(id);
        write_fake_ssh(&root, &[], &[]);
        let env = isolated_env(&root);
        let manager = connected_manager(&root, &connection, &device, capabilities).await;
        (root, env, connection, manager)
    }

    /// Each `enrollment.pending` answer (with the membership probe's), and the state it means.
    fn status_cases() -> Vec<(Value, Value, JoinState)> {
        let invited = json!({"invited": true, "join_id": "join-1", "workspace_name": "lab",
            "inviter": {"username": "alice", "display_name": "Alice Chen"},
            "approved": false, "expires_at": now_seconds() + 3600, "expired": false,
            "code": "ZZZZ-ZZZZ-ZZZZ-ZZZZ"});
        let answer = |patch: Value| {
            let mut answer = invited.clone();
            for (key, value) in patch.as_object().unwrap() {
                answer[key] = value.clone();
            }
            json!({"result": answer})
        };
        let stranger =
            json!({"error": {"code": "unauthorized", "message": "unauthorized: unknown device"}});
        let not_invited = json!({"result": {"invited": false}});
        vec![
            (answer(json!({})), stranger.clone(), JoinState::Invited),
            (
                answer(json!({"approved": true})),
                stranger.clone(),
                JoinState::Approved,
            ),
            // Another device's refusal: this computer never claimed, so its code may be the
            // approved one.
            (
                answer(json!({"approved": true, "last_refusal": "code_mismatch"})),
                stranger.clone(),
                JoinState::Approved,
            ),
            (
                answer(json!({"expired": true})),
                stranger.clone(),
                JoinState::Expired,
            ),
            (not_invited.clone(), stranger.clone(), JoinState::NotInvited),
            (
                not_invited,
                json!({"result": {"full_name": null}}),
                JoinState::Joined,
            ),
            (
                json!({"error": {"code": "unauthorized", "message": "unauthorized: signed device required"}}),
                stranger,
                JoinState::Unsupported,
            ),
        ]
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn join_status_maps_each_answer_and_computes_the_code_here() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "join-status",
            "4b4b4b4b-4b4b-44b4-84b4-4b4b4b4b4b4b",
            &[JOIN_BY_NAME_CAPABILITY],
        )
        .await;
        let public = SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes();
        let local = biorouter_crew::format_device_code(&biorouter_crew::device_code(
            WORKSPACE_ID,
            &workspace_key(),
            &public,
        ));
        assert_eq!(manager.device_code(&connection.id).await.unwrap(), local);
        let cases = status_cases();
        let count = cases.len();
        for (pending, probe, expected) in cases {
            write_fake_ssh(
                &root,
                &[],
                &[("enrollment.pending", pending), ("profile.suggest", probe)],
            );
            attach_transport(&manager, &connection).await;
            let status = manager.join_status(&connection.id).await.unwrap();
            assert_eq!(status.status, expected);
            let shows_code = matches!(
                expected,
                JoinState::Invited | JoinState::Approved | JoinState::CodeMismatch
            );
            // The code is this computer's, never the answer's, and it is the one the broker
            // checks at `auth.join`.
            assert_eq!(status.code.as_deref(), shows_code.then_some(local.as_str()));
            if let Some(code) = &status.code {
                assert!(biorouter_crew::device_code_matches(
                    code,
                    WORKSPACE_ID,
                    &workspace_key(),
                    &public
                ));
                assert!(!serde_json::to_string(&status).unwrap().contains("ZZZZ"));
                assert_eq!(status.inviter.as_ref().unwrap().display_name, "Alice Chen");
            }
            assert_eq!(status.workspace_name.as_deref(), Some("lab"));
        }
        let pending = logged(&root, "enrollment.pending");
        assert_eq!(pending.len(), count);
        assert!(
            pending
                .iter()
                .all(|line| !line.contains("\"auth\"") && !line.contains("signature")),
            "the join status is read unsigned"
        );
        assert!(
            logged(&root, "auth.join").is_empty(),
            "a status read never claims"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn join_status_asks_nothing_without_the_capability_or_a_connection() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "join-status-unsupported",
            "4c4c4c4c-4c4c-44c4-84c4-4c4c4c4c4c4c",
            &["human_chat", "human_names_v1"],
        )
        .await;
        let status = manager.join_status(&connection.id).await.unwrap();
        assert_eq!((status.status, status.code), (JoinState::Unsupported, None));
        assert!(
            !root.join("requests.log").exists(),
            "nothing is sent to a broker without the capability"
        );
        let error = manager.join(&connection.id).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<JoinRefused>().unwrap().api_code(),
            "crew_join_unsupported"
        );
        assert!(!root.join("requests.log").exists());
        manager.disconnect(&connection.id).await.unwrap();
        let error = manager.join_status(&connection.id).await.unwrap_err();
        assert!(error.to_string().contains("disconnected"), "{error}");
        let _ = fs::remove_dir_all(root);
    }

    /// One join: the status answer, the membership probe's, `auth.join`'s, the expected refusal
    /// (`None`: joined) and how many claims reach the workspace.
    type ClaimCase = (Value, Value, Value, Option<JoinRefusal>, usize);

    fn claim_cases(device_id: &str) -> Vec<ClaimCase> {
        let pending = |approved: bool, refused: bool| {
            let mut answer = json!({"invited": true, "join_id": "join-1", "approved": approved,
                "expires_at": now_seconds() + 3600});
            if refused {
                answer["last_refusal"] = json!("code_mismatch");
            }
            json!({"result": answer})
        };
        let stranger =
            json!({"error": {"code": "unauthorized", "message": "unauthorized: unknown device"}});
        let joined = json!({"result": {"principal": {"username": "bob", "display_name": "bob"},
            "device_id": device_id, "workspace": {"id": WORKSPACE_ID}}});
        let mismatch = json!({"error": {"code": "code_mismatch", "message": "code_mismatch: not this device"}});
        let not_invited = json!({"result": {"invited": false}});
        // In order: the manager remembers its own refused claim from one case to the next.
        vec![
            (
                pending(false, false),
                stranger.clone(),
                joined.clone(),
                Some(JoinRefusal::NotApproved),
                0,
            ),
            // Another device's refusal under the approval: this computer never claimed, so it
            // claims exactly once.
            (
                pending(true, true),
                stranger.clone(),
                joined.clone(),
                None,
                1,
            ),
            (
                not_invited.clone(),
                stranger.clone(),
                joined.clone(),
                Some(JoinRefusal::NotInvited),
                0,
            ),
            (not_invited, json!({"result": {}}), joined.clone(), None, 0),
            // This computer's own claim refused: remembered.
            (
                pending(true, false),
                stranger.clone(),
                mismatch,
                Some(JoinRefusal::CodeMismatch),
                1,
            ),
            // The workspace still reports it: no second claim under the same approval.
            (
                pending(true, true),
                stranger.clone(),
                joined.clone(),
                Some(JoinRefusal::CodeMismatch),
                0,
            ),
            // It no longer does (the host approved another code): claim once more.
            (pending(true, false), stranger, joined, None, 1),
        ]
    }

    /// Every `auth.join` sent carries this computer's key and the join's ID, signed.
    #[cfg(unix)]
    fn assert_claims(root: &Path, connection: &Connection, claims: usize, case: usize) {
        let sent = logged(root, "auth.join");
        assert_eq!(sent.len(), claims, "case {case}: claims sent");
        for line in sent {
            let frame: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(frame["params"]["join_id"], "join-1");
            assert_eq!(frame["params"]["public_key"], json!(connection.public_key));
            assert_eq!(frame["auth"]["device_id"], json!(connection.device_id));
            assert!(frame["auth"]["signature"]
                .as_str()
                .is_some_and(|s| s.len() == 128));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn join_claims_only_when_the_host_approved() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "join",
            "5c5c5c5c-5c5c-45c5-85c5-5c5c5c5c5c5c",
            &[JOIN_BY_NAME_CAPABILITY],
        )
        .await;
        let cases = claim_cases(&connection.device_id);
        for (case, (status, probe, claim, refusal, claims)) in cases.into_iter().enumerate() {
            let _ = fs::remove_file(root.join("requests.log"));
            write_fake_ssh(
                &root,
                &[],
                &[
                    ("enrollment.pending", status),
                    ("profile.suggest", probe),
                    ("auth.join", claim),
                ],
            );
            attach_transport(&manager, &connection).await;
            let result = manager.join(&connection.id).await;
            match refusal {
                None => assert_eq!(result.unwrap().status, JoinState::Joined, "case {case}"),
                Some(refusal) => {
                    let error = result.unwrap_err();
                    let typed = error
                        .downcast_ref::<JoinRefused>()
                        .unwrap_or_else(|| panic!("case {case}: {error:#}"));
                    assert_eq!(typed.refusal(), refusal, "case {case}");
                    assert_eq!(error.to_string(), refusal.message());
                }
            }
            assert_claims(&root, &connection, claims, case);
        }
        // An answer naming another device is not taken as joined.
        let approved = json!({"result": {"invited": true, "join_id": "join-1", "approved": true}});
        write_fake_ssh(
            &root,
            &[],
            &[
                ("enrollment.pending", approved),
                (
                    "auth.join",
                    json!({"result": {"device_id": "cd".repeat(32)}}),
                ),
            ],
        );
        attach_transport(&manager, &connection).await;
        let error = manager.join(&connection.id).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The workspace's answer names a different computer. Check your join status."
        );
        let _ = fs::remove_dir_all(root);
    }

    /// Answer the next `enrollment.pending` with `pending` and `auth.join` with `claim`.
    #[cfg(unix)]
    async fn answer_join(
        root: &Path,
        manager: &CrewManager,
        connection: &Connection,
        pending: &Value,
        claim: &Value,
    ) {
        write_fake_ssh(
            root,
            &[],
            &[
                ("enrollment.pending", pending.clone()),
                ("auth.join", claim.clone()),
            ],
        );
        attach_transport(manager, connection).await;
    }

    /// Bob pastes the invitation on his desktop and his laptop, and Alice approves the
    /// desktop's code. The laptop claims first and is refused, which puts a join-wide
    /// `last_refusal` on the account. The desktop must still show `approved` and claim; only a
    /// refusal of its own claim makes it `code_mismatch`, and only until the approval changes.
    #[cfg(unix)]
    #[tokio::test]
    async fn another_devices_refusal_never_strands_the_approved_computer() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "join-refusal",
            "5d5d5d5d-5d5d-45d5-85d5-5d5d5d5d5d5d",
            &[JOIN_BY_NAME_CAPABILITY],
        )
        .await;
        let id = connection.id.as_str();
        let refused = json!({"result": {"invited": true, "join_id": "join-1", "approved": true,
            "last_refusal": "code_mismatch", "expires_at": now_seconds() + 3600}});
        let mut approved = refused.clone();
        approved["result"]
            .as_object_mut()
            .unwrap()
            .remove("last_refusal");
        let mismatch = json!({"error": {"code": "code_mismatch", "message": "code_mismatch: not this device"}});
        let joined = json!({"result": {"device_id": connection.device_id}});
        let refusal = |error: anyhow::Error| error.downcast_ref::<JoinRefused>().unwrap().refusal();

        // The laptop's refusal: the desktop shows its code as approved and claims once.
        answer_join(&root, &manager, &connection, &refused, &joined).await;
        let status = manager.join_status(id).await.unwrap();
        assert_eq!(status.status, JoinState::Approved);
        assert_eq!(status.code, Some(manager.device_code(id).await.unwrap()));
        assert_eq!(manager.join(id).await.unwrap().status, JoinState::Joined);
        assert_claims(&root, &connection, 1, 0);

        // Its own claim refused: `code_mismatch` while the workspace still reports a refusal,
        // and no second claim under that approval.
        answer_join(&root, &manager, &connection, &approved, &mismatch).await;
        let error = manager.join(id).await.unwrap_err();
        assert_eq!(refusal(error), JoinRefusal::CodeMismatch);
        assert_claims(&root, &connection, 2, 1);
        answer_join(&root, &manager, &connection, &refused, &joined).await;
        let status = manager.join_status(id).await.unwrap();
        assert_eq!(status.status, JoinState::CodeMismatch);
        assert!(status.code.is_some());
        let error = manager.join(id).await.unwrap_err();
        assert_eq!(refusal(error), JoinRefusal::CodeMismatch);
        assert_claims(&root, &connection, 2, 2);

        // The host approved another code: forgotten, and a later refusal (another device's,
        // under the new approval) no longer holds this computer back.
        answer_join(&root, &manager, &connection, &approved, &joined).await;
        assert_eq!(
            manager.join_status(id).await.unwrap().status,
            JoinState::Approved
        );
        answer_join(&root, &manager, &connection, &refused, &joined).await;
        assert_eq!(
            manager.join_status(id).await.unwrap().status,
            JoinState::Approved
        );
        assert_eq!(manager.join(id).await.unwrap().status, JoinState::Joined);
        assert_claims(&root, &connection, 3, 3);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_invitation_never_carries_an_alias_or_a_local_name() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("invitation-for");
        let host_key = SigningKey::from_bytes(&[5; 32]);
        let host_public = host_key.verifying_key().to_bytes();
        let connection = Connection {
            name: "Alice private nickname".into(),
            ssh_target: "alice@hpc-alias".into(),
            remote_root: Some("/home/alice/private-folder".into()),
            device_id: hex(&Sha256::digest(host_public)),
            public_key: hex(&host_public),
            ..saved_connection(
                "6d6d6d6d-6d6d-46d6-86d6-6d6d6d6d6d6d",
                "",
                WORKSPACE_ID,
                &hex(&workspace_key()),
            )
        };
        let snapshot = json!({"result": {
        "workspace": {"id": WORKSPACE_ID, "host_uid": 1000, "name": "lab", "mode": "private",
            "institution_id": "ucsf", "policy_epoch": 1, "host_principal_id": "p-alice"},
        "principals": [
            {"id": "p-carol", "uid": 1002, "username": "carol", "display_name": "carol", "active": true},
            {"id": "p-alice", "uid": 1000, "username": "alice", "display_name": "Alice Chen", "active": true}
        ]}});
        write_fake_ssh(
            &root,
            &[
                (
                    "alice@hpc-alias",
                    &[
                        "hostname hpc.example.org",
                        "port 2222",
                        "proxyjump gw-alias",
                    ],
                ),
                ("gw-alias", &["hostname gateway.example.org", "port 22"]),
            ],
            &[("workspace.snapshot", snapshot)],
        );
        let _env = isolated_env(&root);
        let manager =
            connected_manager(&root, &connection, &host_key, &[JOIN_BY_NAME_CAPABILITY]).await;
        let expected = WorkspaceInvitation {
            ssh_port: Some(2222),
            proxy_jump: Some("gateway.example.org".into()),
            ..lab_invitation()
        };
        for (signature_version, invitee) in [(2, Some("@bob")), (1, None)] {
            remember_hello(
                &manager,
                &connection.id,
                signature_version,
                &[JOIN_BY_NAME_CAPABILITY],
            );
            let text = manager
                .invitation_for(&connection.id, invitee)
                .await
                .unwrap();
            assert!(text.message.contains(&text.line));
            assert!(text.message.starts_with("Join lab on Crew."));
            let parsed = crew_invitation::parse(&text.message).unwrap();
            assert_eq!(
                parsed.invitation,
                WorkspaceInvitation {
                    invitee_username: invitee.map(|_| "bob".into()),
                    ..expected.clone()
                }
            );
            let decoded = serde_json::to_string(&parsed.invitation).unwrap();
            for local in [
                "hpc-alias",
                "gw-alias",
                "private nickname",
                "private-folder",
            ] {
                assert!(
                    !decoded.contains(local) && !text.message.contains(local),
                    "{local}"
                );
            }
        }
        let error = manager
            .invitation_for(&connection.id, Some("b ob"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("username"), "{error}");
        manager.disconnect(&connection.id).await.unwrap();
        assert!(manager.invitation_for(&connection.id, None).await.is_err());
        let _ = fs::remove_dir_all(root);
    }

    /// A `hello` as a broker signs it over `nonce` (v1 and v2), for `connection`'s pinned
    /// workspace key (`workspace_key()`'s secret) and node.
    fn signed_hello(
        connection: &Connection,
        nonce: &str,
        institution_id: Option<&str>,
        policy_epoch: u64,
    ) -> Value {
        use ed25519_dalek::Signer;
        let key = SigningKey::from_bytes(&[9; 32]);
        let node = connection.node_id.clone().unwrap();
        let capabilities = [JOIN_BY_NAME_CAPABILITY, "direct_add_v1"];
        let v1 = hex(&key
            .sign(&biorouter_crew::hello_v1_payload(
                &connection.workspace_id,
                connection.owner_uid,
                nonce,
                &connection.workspace_public_key,
                &node,
            ))
            .to_bytes());
        let v2 = hex(&key
            .sign(
                &biorouter_crew::HelloV2 {
                    workspace_id: &connection.workspace_id,
                    host_uid: connection.owner_uid,
                    challenge_nonce: nonce,
                    workspace_public_key: &connection.workspace_public_key,
                    node_id: &node,
                    mode: &biorouter_crew::Mode::Private,
                    institution_id,
                    policy_epoch,
                    name: Some("lab"),
                    capabilities: &capabilities,
                }
                .signing_payload(),
            )
            .to_bytes());
        json!({
            "protocol": 1,
            "workspace_id": connection.workspace_id,
            "host_uid": connection.owner_uid,
            "workspace_public_key": connection.workspace_public_key,
            "challenge_nonce": nonce,
            "node_id": node,
            "mode": "private",
            "institution_id": institution_id,
            "policy_epoch": policy_epoch,
            "name": "lab",
            "capabilities": capabilities,
            "signature": v1,
            "signature_v2": v2,
        })
    }

    /// The host's own connection to the `lab` workspace, which a snapshot says is now Private
    /// `ucsf` at policy epoch 2, and a manager whose cached `hello` is the one from connect
    /// time, before the host set the institution.
    #[cfg(unix)]
    async fn stale_hello_fixture(
        label: &str,
        hello: Option<Value>,
    ) -> (
        PathBuf,
        Connection,
        Arc<CrewManager>,
        env_lock::EnvGuard<'static>,
    ) {
        let root = fixture_root(label);
        let host_key = SigningKey::from_bytes(&[5; 32]);
        let host_public = host_key.verifying_key().to_bytes();
        let connection = Connection {
            name: "Alice lab".into(),
            ssh_target: "alice@hpc.example.org".into(),
            device_id: hex(&Sha256::digest(host_public)),
            public_key: hex(&host_public),
            ..saved_connection(
                "6e6e6e6e-6e6e-46e6-86e6-6e6e6e6e6e6e",
                "",
                WORKSPACE_ID,
                &hex(&workspace_key()),
            )
        };
        let snapshot = json!({"result": {
        "workspace": {"id": WORKSPACE_ID, "host_uid": 1000, "name": "lab", "mode": "private",
            "institution_id": "ucsf", "policy_epoch": 2, "host_principal_id": "p-alice"},
        "principals": [
            {"id": "p-alice", "uid": 1000, "username": "alice", "display_name": "Alice Chen", "active": true}
        ]}});
        let mut answers = vec![("workspace.snapshot", snapshot)];
        if let Some(hello) = hello {
            answers.push(("hello", json!({ "result": hello })));
        }
        write_fake_ssh(
            &root,
            &[(
                "alice@hpc.example.org",
                &["hostname hpc.example.org", "port 22"],
            )],
            &answers,
        );
        let env = isolated_env(&root);
        let manager =
            connected_manager(&root, &connection, &host_key, &[JOIN_BY_NAME_CAPABILITY]).await;
        manager.brokers.lock().unwrap().insert(
            connection.id.clone(),
            BrokerHello {
                signature_version: 2,
                capabilities: vec![JOIN_BY_NAME_CAPABILITY.into()],
                workspace_name: Some("lab".into()),
                mode: Some(ClusterMode::Private),
                institution_id: None,
                policy_epoch: Some(1),
                storage: None,
                version: None,
            },
        );
        (root, connection, manager, env)
    }

    /// T-10: an invitation minted after the host set the institution carries it. The stale
    /// connect-time `hello` (institution null) disagrees with the snapshot (`ucsf`), so the
    /// daemon asks the broker again over a fresh nonce; the invitation is built from that
    /// signed answer, the cache is replaced, and the pinned node is left alone.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_stale_cached_hello_is_refreshed_before_an_invitation_is_built() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let nonce = "t10-refresh-nonce";
        *crate::crew::TEST_HELLO_NONCE.lock().unwrap() = Some(nonce.into());
        let connection_for_hello = saved_connection(
            "6e6e6e6e-6e6e-46e6-86e6-6e6e6e6e6e6e",
            "",
            WORKSPACE_ID,
            &hex(&workspace_key()),
        );
        let hello = signed_hello(&connection_for_hello, nonce, Some("ucsf"), 2);
        let (root, connection, manager, _env) =
            stale_hello_fixture("invitation-stale-hello", Some(hello)).await;

        let text = manager
            .invitation_for(&connection.id, Some("@bob"))
            .await
            .unwrap();
        let parsed = crew_invitation::parse(&text.message).unwrap();
        assert_eq!(parsed.invitation.institution_id.as_deref(), Some("ucsf"));
        assert_eq!(parsed.invitation, lab_invitation());
        assert_eq!(logged(&root, "hello").len(), 1, "asked the broker once");
        let cached = manager.broker_hello(&connection.id).unwrap();
        assert_eq!(cached.institution_id.as_deref(), Some("ucsf"));
        assert_eq!(cached.policy_epoch, Some(2));
        assert!(cached
            .capabilities
            .iter()
            .any(|capability| capability == "direct_add_v1"));
        assert_eq!(
            manager.connection(&connection.id).await.unwrap().node_id,
            connection.node_id
        );

        // The cache now agrees with the workspace, so the next invitation asks nothing more.
        manager.invitation_for(&connection.id, None).await.unwrap();
        assert_eq!(logged(&root, "hello").len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    /// T-10: when the fresh `hello` can't be had or doesn't verify, no invitation is built,
    /// neither from the stale answer nor from the unsigned snapshot.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_invitation_is_refused_when_a_stale_hello_cannot_be_refreshed() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let nonce = "t10-refused-nonce";
        *crate::crew::TEST_HELLO_NONCE.lock().unwrap() = Some(nonce.into());
        // The broker's answer is signed over another nonce: a replay, which never verifies.
        let connection_for_hello = saved_connection(
            "6e6e6e6e-6e6e-46e6-86e6-6e6e6e6e6e6e",
            "",
            WORKSPACE_ID,
            &hex(&workspace_key()),
        );
        let replayed = signed_hello(&connection_for_hello, "an-earlier-nonce", Some("ucsf"), 2);
        let (root, connection, manager, _env) =
            stale_hello_fixture("invitation-stale-refused", Some(replayed)).await;

        let error = manager
            .invitation_for(&connection.id, Some("@bob"))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Reconnect to lab, then invite again.");
        assert_eq!(logged(&root, "hello").len(), 1);
        let cached = manager.broker_hello(&connection.id).unwrap();
        assert_eq!(
            cached.institution_id, None,
            "a refused answer is never cached"
        );
        assert_eq!(cached.policy_epoch, Some(1));
        let _ = fs::remove_dir_all(root);
    }

    /// D-ALIAS: the preview names the server by the joiner's own SSH alias for the address the
    /// invitation carries, while the login it would save keeps that address: this alias signs
    /// in as the local account, not as the invited one, so it is another login (G5).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_preview_names_the_server_by_the_joiners_own_alias() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("preview-server-label");
        write_fake_ssh(
            &root,
            &[
                (
                    "bob@hpc.example.org",
                    &["user bob", "hostname hpc.example.org", "port 22"],
                ),
                (
                    "hpc-alias",
                    &["user localme", "hostname hpc.example.org", "port 22"],
                ),
                ("elsewhere", &["hostname other.example.org", "port 22"]),
            ],
            &[],
        );
        let _env = isolated_env(&root);
        let ssh = root.join("profile/home/.ssh");
        fs::create_dir_all(&ssh).unwrap();
        fs::write(
            ssh.join("config"),
            "Host elsewhere\n  HostName other.example.org\nHost hpc-alias\n  HostName hpc.example.org\n",
        )
        .unwrap();
        let manager = CrewManager::new(root.clone()).unwrap();
        let text = crew_invitation::message(&lab_invitation()).unwrap();
        let preview = preview_of(
            manager
                .connection_from_invitation(&text, true, InvitationOverrides::default())
                .await
                .unwrap(),
        );
        assert_eq!(preview.ssh_target.as_deref(), Some("bob@hpc.example.org"));
        assert_eq!(preview.server.as_deref(), Some("hpc.example.org"));
        assert_eq!(preview.server_label.as_deref(), Some("hpc-alias"));
        let json = serde_json::to_value(&preview).unwrap();
        assert_eq!(json["server_label"], "hpc-alias");
        let _ = fs::remove_dir_all(root);
    }

    /// T-52: a preview warns, in people's words, when this computer already uses the same
    /// server (as SSH resolves it, aliases included) under another institution. Saving is not
    /// refused here; connecting still is.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_preview_warns_when_this_server_already_holds_another_institution() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let root = fixture_root("institution-conflict");
        write_fake_ssh(
            &root,
            &[
                (
                    "bob@hpc.example.org",
                    &["hostname hpc.example.org", "port 22"],
                ),
                ("bob@hpc-alias", &["hostname hpc.example.org", "port 22"]),
                ("bob@elsewhere", &["hostname other.example.org", "port 22"]),
            ],
            &[],
        );
        let _env = isolated_env(&root);
        let foreign = Connection {
            name: "Foreign lab".into(),
            ssh_target: "bob@hpc-alias".into(),
            institution_id: Some("foreign-synthetic".into()),
            ..saved_connection(
                "7a7a7a7a-7a7a-47a7-87a7-7a7a7a7a7a7a",
                "",
                "5b5b5b5b-5b5b-45b5-85b5-5b5b5b5b5b5b",
                &"66".repeat(32),
            )
        };
        let elsewhere = Connection {
            id: "7b7b7b7b-7b7b-47b7-87b7-7b7b7b7b7b7b".into(),
            name: "Other server".into(),
            ssh_target: "bob@elsewhere".into(),
            workspace_id: "5c5c5c5c-5c5c-45c5-85c5-5c5c5c5c5c5c".into(),
            institution_id: Some("stanford".into()),
            ..foreign.clone()
        };
        let preview_with = |connections: Vec<Connection>, overrides: InvitationOverrides| {
            let root = root.clone();
            async move {
                let registry = Registry {
                    connections,
                    ..Default::default()
                };
                fs::write(
                    root.join("connections.json"),
                    serde_json::to_vec(&registry).unwrap(),
                )
                .unwrap();
                let manager = CrewManager::new(root.clone()).unwrap();
                let text = crew_invitation::message(&lab_invitation()).unwrap();
                preview_of(
                    manager
                        .connection_from_invitation(&text, true, overrides)
                        .await
                        .unwrap(),
                )
            }
        };

        let preview = preview_with(
            vec![foreign.clone(), elsewhere.clone()],
            InvitationOverrides::default(),
        )
        .await;
        assert_eq!(
            preview.institution_conflict.as_deref(),
            Some("You already use this server for Foreign lab (foreign-synthetic). lab uses ucsf; one computer can't mix institutions on the same server.")
        );
        let json = serde_json::to_value(&preview).unwrap();
        assert_eq!(
            json["institution_conflict"],
            json!(preview.institution_conflict)
        );

        // Another server, or the same institution, is no conflict; the field is then absent.
        let preview = preview_with(vec![elsewhere], InvitationOverrides::default()).await;
        assert_eq!(preview.institution_conflict, None);
        assert!(serde_json::to_value(&preview)
            .unwrap()
            .get("institution_conflict")
            .is_none());
        let same = InvitationOverrides {
            institution_id: Some("foreign-synthetic".into()),
            ..Default::default()
        };
        let preview = preview_with(vec![foreign], same).await;
        assert_eq!(preview.institution_conflict, None);
        let _ = fs::remove_dir_all(root);
    }

    // -----------------------------------------------------------------------------------------
    // Account ownership (AO-9)
    // -----------------------------------------------------------------------------------------

    /// The workspace's `{code, message}` refusal as the fake bridge answers it.
    fn broker_error(code: &str, message: &str) -> Value {
        json!({"error": {"code": code, "message": message}})
    }

    fn unknown_device() -> Value {
        broker_error("unauthorized", "unauthorized: unknown device")
    }

    fn refusal_code(error: &anyhow::Error) -> Option<&'static str> {
        crate::crew::CrewRefusal::find(error).map(crate::crew::CrewRefusal::code)
    }

    /// AO-9's join state table: against a server that advertises `account_identity_v1`, the
    /// join status is read from the unsigned `account.status`, never from
    /// `enrollment.pending`, and no device code is shown.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_account_status_maps_to_each_join_state() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "account-status",
            "6a6a6a6a-6a6a-46a6-86a6-6a6a6a6a6a6a",
            &[JOIN_BY_NAME_CAPABILITY, ACCOUNT_IDENTITY_CAPABILITY],
        )
        .await;
        let id = connection.id.as_str();
        let invited = json!({"role": "invited", "workspace_name": "lab", "username": "bob",
            "invited_by": {"username": "alice", "display_name": "Alice Chen"},
            "expires_at": now_seconds() + 3600, "expired": false});
        let mut expired = invited.clone();
        expired["expired"] = json!(true);
        let member = json!({"role": "member", "workspace_name": "lab", "username": "bob",
            "host_username": "alice", "devices": 1});
        let host = json!({"role": "host", "workspace_name": "lab", "username": "bob",
            "host_username": "bob", "devices": 0, "others_connected": 2});
        let known = json!({"result": {}});
        let cases = [
            (invited, unknown_device(), JoinState::Ready),
            (expired, unknown_device(), JoinState::Expired),
            (member.clone(), unknown_device(), JoinState::Ready),
            (host.clone(), unknown_device(), JoinState::Ready),
            (member, known, JoinState::Joined),
            (
                json!({"role": "removed", "workspace_name": "lab", "username": "bob"}),
                unknown_device(),
                JoinState::Removed,
            ),
            (
                json!({"role": "none", "workspace_name": "lab"}),
                unknown_device(),
                JoinState::NotInvited,
            ),
        ];
        for (case, (account, probe, expected)) in cases.into_iter().enumerate() {
            write_fake_ssh(
                &root,
                &[],
                &[
                    ("account.status", json!({"result": account})),
                    ("profile.suggest", probe),
                ],
            );
            attach_transport(&manager, &connection).await;
            let status = manager.join_status(id).await.unwrap();
            assert_eq!(status.status, expected, "case {case}");
            assert_eq!(
                status.code, None,
                "case {case}: no code against this server"
            );
            assert_eq!(status.workspace_name.as_deref(), Some("lab"));
            // An invitation, live or expired, says who sent it.
            if case < 2 {
                assert_eq!(status.inviter.as_ref().unwrap().display_name, "Alice Chen");
                assert!(status.expires_at.is_some());
            } else {
                assert_eq!(status.inviter, None, "case {case}");
            }
            assert_eq!(
                serde_json::to_value(status.status).unwrap(),
                json!(match expected {
                    JoinState::Ready => "ready",
                    JoinState::Removed => "removed",
                    JoinState::Expired => "expired",
                    JoinState::Joined => "joined",
                    _ => "not_invited",
                })
            );
        }
        assert!(
            logged(&root, "enrollment.pending").is_empty(),
            "the account status replaces enrollment.pending"
        );
        assert!(
            logged(&root, "auth.account").is_empty(),
            "a status read never joins"
        );
        assert!(logged(&root, "account.status")
            .iter()
            .all(|line| !line.contains("\"auth\"") && !line.contains("signature")));
        // An unknown device of an account the workspace counts in never ends its membership.
        assert!(manager.transports.lock().await.contains_key(id));

        // The parsed answer, for the host: the counts the host alone is told.
        write_fake_ssh(&root, &[], &[("account.status", json!({"result": host}))]);
        attach_transport(&manager, &connection).await;
        let status = manager.account_status(id).await.unwrap();
        assert_eq!(status.role, AccountRole::Host);
        assert_eq!(
            (
                status.devices,
                status.others_connected,
                status.host_username.as_deref()
            ),
            (Some(0), Some(2), Some("bob"))
        );
        let _ = fs::remove_dir_all(root);
    }

    /// `ready` joins with this computer's key and no code, through `auth.account`; a removed
    /// account is told so, naming the workspace.
    #[cfg(unix)]
    #[tokio::test]
    async fn join_on_ready_sends_auth_account_and_a_removal_names_the_workspace() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "account-join",
            "6b6b6b6b-6b6b-46b6-86b6-6b6b6b6b6b6b",
            &[ACCOUNT_IDENTITY_CAPABILITY],
        )
        .await;
        let id = connection.id.as_str();
        let invited = json!({"result": {"role": "invited", "workspace_name": "lab",
            "invited_by": {"username": "alice", "display_name": "Alice Chen"},
            "expires_at": now_seconds() + 3600}});
        let joined = json!({"result": {
            "principal": {"id": "p-2", "username": "bob", "display_name": "Bob Lee"},
            "device_id": connection.device_id, "workspace": {"id": WORKSPACE_ID, "name": "lab"},
            "role": "member", "admitted": "invitation"}});
        write_fake_ssh(
            &root,
            &[],
            &[("account.status", invited), ("auth.account", joined)],
        );
        attach_transport(&manager, &connection).await;
        let status = manager.join(id).await.unwrap();
        assert_eq!(status.status, JoinState::Joined);
        assert_eq!(status.code, None);
        assert_eq!(status.inviter.unwrap().username, "alice");
        let sent = logged(&root, "auth.account");
        assert_eq!(sent.len(), 1);
        let frame: Value = serde_json::from_str(&sent[0]).unwrap();
        assert_eq!(frame["params"]["public_key"], json!(connection.public_key));
        assert!(frame["params"].get("replaces_device_id").is_none());
        assert_eq!(frame["auth"]["device_id"], json!(connection.device_id));
        assert!(frame["auth"]["signature"]
            .as_str()
            .is_some_and(|s| s.len() == 128));
        assert!(logged(&root, "auth.join").is_empty());

        // The account join itself reports what the workspace said.
        attach_transport(&manager, &connection).await;
        let account = manager.account_join(id).await.unwrap();
        assert_eq!(account.status.status, JoinState::Joined);
        assert_eq!(account.role, AccountRole::Member);
        assert_eq!(account.admitted, Some(AccountAdmission::Invitation));
        assert_eq!(account.principal.unwrap().display_name, "Bob Lee");
        // An answer naming another device is not taken as joined.
        write_fake_ssh(
            &root,
            &[],
            &[(
                "auth.account",
                json!({"result": {"device_id": "cd".repeat(32), "role": "member"}}),
            )],
        );
        attach_transport(&manager, &connection).await;
        let error = manager.account_join(id).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The workspace's answer names a different computer. Check your join status."
        );

        // Removed: the status says so before anything is sent, and the workspace's own refusal
        // reads the same.
        let removed_sentence = "You were removed from lab. Ask a member to invite you again.";
        write_fake_ssh(
            &root,
            &[],
            &[
                (
                    "account.status",
                    json!({"result": {"role": "removed", "workspace_name": "lab"}}),
                ),
                (
                    "auth.account",
                    broker_error("removed", "removed: You were removed from lab."),
                ),
            ],
        );
        attach_transport(&manager, &connection).await;
        let sent_before = logged(&root, "auth.account").len();
        let error = manager.join(id).await.unwrap_err();
        let typed = error.downcast_ref::<JoinRefused>().unwrap();
        assert_eq!(typed.api_code(), "crew_join_removed");
        assert_eq!(error.to_string(), removed_sentence);
        assert_eq!(logged(&root, "auth.account").len(), sent_before);
        attach_transport(&manager, &connection).await;
        let error = manager.account_join(id).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<JoinRefused>().unwrap().api_code(),
            "crew_join_removed"
        );
        assert_eq!(error.to_string(), removed_sentence);

        // An account nobody invited is `not_member`, read as not invited.
        write_fake_ssh(
            &root,
            &[],
            &[(
                "auth.account",
                broker_error("not_member", "not_member: not a member"),
            )],
        );
        attach_transport(&manager, &connection).await;
        let error = manager.account_join(id).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<JoinRefused>().unwrap().api_code(),
            "crew_join_not_invited"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// D3, said to the host: the workspace will not follow the host's renamed account onto a
    /// name another member uses, and only the host can remove that member. The host reads the
    /// workspace's own sentence, rebuilt from the names in it, never "ask your host"; an answer
    /// that is not that sentence is replaced with this computer's sentence for the host. A
    /// member still reads the member's sentence. The code stays `crew_join_identity_conflict`.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_host_refused_its_new_account_name_reads_a_sentence_for_the_host() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let sentence = "Crew can't follow this account's new name, @bob, because @Bob already uses it in lab. Rename the account back to @alice on the server and remove @Bob from lab before renaming it again.";
        let answer =
            |text: &str| broker_error("identity_conflict", &format!("identity_conflict: {text}"));
        let (root, _env, member, manager) = joiner_fixture(
            "account-host-rename",
            "7b7b7b7b-7b7b-47b7-87b7-7b7b7b7b7b7b",
            &[ACCOUNT_IDENTITY_CAPABILITY],
        )
        .await;
        write_fake_ssh(&root, &[], &[("auth.account", answer(sentence))]);
        attach_transport(&manager, &member).await;
        let error = manager.account_join(&member.id).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<JoinRefused>().unwrap().api_code(),
            "crew_join_identity_conflict"
        );
        assert_eq!(
            error.to_string(),
            "Another member of this workspace already has your username. Ask your host to remove the old account first."
        );

        // The fake bridge's account has UID 10001; with that as the host UID, this computer
        // signs in as the host.
        let (mut hosted, device) = joiner("7c7c7c7c-7c7c-47c7-87c7-7c7c7c7c7c7c");
        hosted.owner_uid = 10001;
        let host_root = root.join("host-profile");
        fs::create_dir_all(&host_root).unwrap();
        let host =
            connected_manager(&host_root, &hosted, &device, &[ACCOUNT_IDENTITY_CAPABILITY]).await;
        let id = hosted.id.as_str();
        let error = host.account_join(id).await.unwrap_err();
        let typed = error.downcast_ref::<JoinRefused>().unwrap();
        assert_eq!(typed.api_code(), "crew_join_identity_conflict");
        assert_eq!(error.to_string(), sentence);
        // Adding this computer again is refused in the same words.
        attach_transport(&host, &hosted).await;
        let error = host.rejoin(id).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<JoinRefused>().unwrap().api_code(),
            "crew_join_identity_conflict"
        );
        assert_eq!(error.to_string(), sentence);

        // Any other answer reaches the host as this computer's sentence, never in the
        // workspace's own words.
        let for_the_host = "Another member of lab already uses the name your account on the server has now, so Crew can't let you in as its host. Rename the account back on the server, then try again.";
        for other in [
            "another active member is @bob; remove the old @bob first".to_owned(),
            format!("{sentence} Your code is 7QK2-M9XA-3JTP-WZ4D."),
            sentence.replace("@Bob already", "@B\u{202e}ob already"),
            sentence.replace(" from lab ", " from your code 7QK2 "),
        ] {
            write_fake_ssh(&root, &[], &[("auth.account", answer(&other))]);
            attach_transport(&host, &hosted).await;
            let error = host.account_join(id).await.unwrap_err();
            assert_eq!(
                error.downcast_ref::<JoinRefused>().unwrap().api_code(),
                "crew_join_identity_conflict"
            );
            assert_eq!(error.to_string(), for_the_host, "{other}");
        }
        let _ = fs::remove_dir_all(root);
    }

    /// AO-9's compatibility rows: against a server without `account_identity_v1`, the account
    /// join, the account status and a rejoin send nothing account-based and answer
    /// `crew_account_unsupported`, worded for the host or for anyone else.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_older_server_answers_account_unsupported_by_role() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "account-unsupported",
            "6c6c6c6c-6c6c-46c6-86c6-6c6c6c6c6c6c",
            &[JOIN_BY_NAME_CAPABILITY],
        )
        .await;
        // The fake bridge's account has UID 10001; this workspace's host is 1000, Alice.
        let principals = json!({"result": {"principals": [
            {"id": "p-1", "uid": 1000, "username": "alice", "active": true},
            {"id": "p-2", "uid": 10001, "username": "bob", "active": true}]}});
        write_fake_ssh(&root, &[], &[("workspace.snapshot", principals)]);
        attach_transport(&manager, &connection).await;
        let id = connection.id.as_str();
        let member_sentence = "lab's server runs an older Crew. Ask @alice to update it.";
        for error in [
            manager.account_join(id).await.unwrap_err(),
            manager.account_status(id).await.unwrap_err(),
            manager.rejoin(id).await.unwrap_err(),
        ] {
            assert_eq!(refusal_code(&error), Some("crew_account_unsupported"));
            assert_eq!(error.to_string(), member_sentence);
        }
        assert!(logged(&root, "auth.account").is_empty());
        assert!(logged(&root, "account.status").is_empty());

        // The host is told how to update Crew there.
        let (mut hosted, device) = joiner("6d6d6d6d-6d6d-46d6-86d6-6d6d6d6d6d6d");
        hosted.owner_uid = 10001;
        let host_root = root.join("host-profile");
        fs::create_dir_all(&host_root).unwrap();
        let host =
            connected_manager(&host_root, &hosted, &device, &[JOIN_BY_NAME_CAPABILITY]).await;
        let error = host.account_join(&hosted.id).await.unwrap_err();
        assert_eq!(refusal_code(&error), Some("crew_account_unsupported"));
        assert_eq!(
            error.to_string(),
            "lab's server runs an older Crew. Update it with biorouter crew setup --server bob@hpc.example.org."
        );
        assert!(logged(&root, "auth.account").is_empty());
        let _ = fs::remove_dir_all(root);
    }

    /// AO-9's compatibility rows, for the host: opening its own workspace from a new computer,
    /// on a server whose running Crew predates accounts, is told to update Crew there, from the
    /// join status and from a join alike, instead of waiting for an invitation that cannot
    /// come. The words come from the UID the membership read's own challenge was answered
    /// with: nothing more is asked. Anyone else nobody invited still waits for an invitation,
    /// and a host whose device is a member has joined.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_host_on_an_older_server_is_told_to_update_it_and_never_waits() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        // The fake bridge's account has UID 10001; this workspace's host is 1000.
        let (root, _env, stranger, manager) = joiner_fixture(
            "account-host-older-server",
            "7c7c7c7c-7c7c-47c7-87c7-7c7c7c7c7c7c",
            &[JOIN_BY_NAME_CAPABILITY],
        )
        .await;
        let nobody_invited = || {
            write_fake_ssh(
                &root,
                &[],
                &[
                    ("enrollment.pending", json!({"result": {"invited": false}})),
                    ("profile.suggest", unknown_device()),
                ],
            );
        };
        nobody_invited();
        attach_transport(&manager, &stranger).await;
        let status = manager.join_status(&stranger.id).await.unwrap();
        assert_eq!(status.status, JoinState::NotInvited);

        // The host: this workspace's host UID is the account's.
        let (mut hosted, device) = joiner("7d7d7d7d-7d7d-47d7-87d7-7d7d7d7d7d7d");
        hosted.owner_uid = 10001;
        let host_root = root.join("host-profile");
        fs::create_dir_all(&host_root).unwrap();
        let host =
            connected_manager(&host_root, &hosted, &device, &[JOIN_BY_NAME_CAPABILITY]).await;
        let sentence = "lab's server runs an older Crew. Update it with biorouter crew setup --server bob@hpc.example.org.";
        for error in [
            host.join_status(&hosted.id).await.unwrap_err(),
            host.join(&hosted.id).await.unwrap_err(),
        ] {
            assert_eq!(refusal_code(&error), Some("crew_account_unsupported"));
            assert_eq!(error.to_string(), sentence);
            let refusal = crate::crew::CrewRefusal::find(&error).unwrap();
            assert!(refusal.fields().contains(&("is_host", json!(true))));
        }
        assert!(logged(&root, "auth.join").is_empty());
        assert!(logged(&root, "auth.account").is_empty());
        assert_eq!(
            logged(&root, "auth.challenge").len(),
            logged(&root, "profile.suggest").len(),
            "no challenge beyond the membership read's own"
        );

        // A host whose device the workspace knows has joined, as before.
        write_fake_ssh(
            &root,
            &[],
            &[
                ("enrollment.pending", json!({"result": {"invited": false}})),
                ("profile.suggest", json!({"result": {}})),
            ],
        );
        attach_transport(&host, &hosted).await;
        let status = host.join_status(&hosted.id).await.unwrap();
        assert_eq!(status.status, JoinState::Joined);
        let _ = fs::remove_dir_all(root);
    }

    /// A rejoin the workspace accepted whose saved identity was never updated (the registry
    /// could not be saved after the device key was, or the process ended between the two
    /// writes) reads as a computer the workspace does not recognize, with the code that offers
    /// Add this computer again, before anything is sent. That rejoin sends the same staged key,
    /// which the workspace answers as a retry, and finishes the commit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_rejoin_left_half_saved_offers_add_this_computer_again_which_finishes_it() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "account-rejoin-half-saved",
            "7f7f7f7f-7f7f-47f7-87f7-7f7f7f7f7f7f",
            &[ACCOUNT_IDENTITY_CAPABILITY],
        )
        .await;
        let id = connection.id.clone();
        // What `commit_staged_device` leaves when its registry save fails: the staged key is
        // the device key, the staged credential and its record are still there, and the
        // connection still names the device the key replaced.
        let staged = SigningKey::from_bytes(&[9; 32]);
        let public = staged.verifying_key().to_bytes();
        let pending = crate::crew::PendingRekey {
            public_key: hex(&public),
            device_id: hex(&Sha256::digest(public)),
            replaces_device_id: connection.device_id.clone(),
        };
        manager
            .write_credential(&format!("device:{id}"), &hex(&staged.to_bytes()))
            .unwrap();
        manager
            .write_credential(&staged_device_credential(&id), &hex(&staged.to_bytes()))
            .unwrap();
        let record = pending.clone();
        manager
            .update_registry(|r| {
                r.pending_rekeys.insert(id.clone(), record);
                Ok(())
            })
            .await
            .unwrap();
        let sentence = "lab no longer recognizes this computer. Choose Add this computer again while you are still a member.";
        for error in [
            manager.device_code(&id).await.unwrap_err(),
            manager
                .human_request(&id, "profile.suggest", json!({}), None)
                .await
                .unwrap_err(),
        ] {
            assert_eq!(refusal_code(&error), Some("crew_device_not_recognized"));
            assert_eq!(error.to_string(), sentence);
        }
        assert!(logged(&root, "profile.suggest").is_empty());

        write_fake_ssh(
            &root,
            &[],
            &[(
                "auth.account",
                json!({"result": {"role": "member", "admitted": "device",
                    "principal": {"username": "bob", "display_name": "bob"}}}),
            )],
        );
        attach_transport(&manager, &connection).await;
        manager.rejoin(&id).await.unwrap();
        let sent = logged(&root, "auth.account");
        assert_eq!(sent.len(), 1);
        let frame: Value = serde_json::from_str(&sent[0]).unwrap();
        assert_eq!(frame["params"]["public_key"], json!(pending.public_key));
        assert_eq!(
            frame["params"]["replaces_device_id"],
            json!(connection.device_id)
        );
        assert_eq!(frame["auth"]["device_id"], json!(pending.device_id));
        let after = manager.connection(&id).await.unwrap();
        assert_eq!(
            (after.public_key.as_str(), after.device_id.as_str()),
            (pending.public_key.as_str(), pending.device_id.as_str())
        );
        assert!(manager.registry.lock().await.pending_rekeys.is_empty());
        assert!(manager
            .read_credential(&staged_device_credential(&id))
            .is_err());
        assert!(manager.device_code(&id).await.is_ok());

        // A key that matches neither the connection nor a staged rejoin stays refused as it was.
        let stray = SigningKey::from_bytes(&[11; 32]);
        manager
            .write_credential(&format!("device:{id}"), &hex(&stray.to_bytes()))
            .unwrap();
        let error = manager.device_code(&id).await.unwrap_err();
        assert_eq!(refusal_code(&error), None);
        assert!(
            error.to_string().contains(crate::crew::DEVICE_KEY_MISMATCH),
            "{error}"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// Add this computer again: a new device key in place, under the same connection ID, sent
    /// as a staged key that replaces the saved device, saved only once the workspace accepts
    /// it, and moving the policy epoch. A refusal keeps the key the connection had.
    #[cfg(unix)]
    #[tokio::test]
    async fn rejoin_replaces_the_device_key_in_place_and_a_refusal_keeps_it() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "account-rejoin",
            "6e6e6e6e-6e6e-46e6-86e6-6e6e6e6e6e6e",
            &[ACCOUNT_IDENTITY_CAPABILITY],
        )
        .await;
        let id = connection.id.clone();
        let before = manager.connection(&id).await.unwrap();
        write_fake_ssh(
            &root,
            &[],
            &[(
                "auth.account",
                json!({"result": {"role": "member", "admitted": "device",
                    "principal": {"username": "bob", "display_name": "bob"}}}),
            )],
        );
        attach_transport(&manager, &connection).await;
        let joined = manager.rejoin(&id).await.unwrap();
        assert_eq!(joined.status.status, JoinState::Joined);
        assert_eq!(joined.role, AccountRole::Member);

        let after = manager.connection(&id).await.unwrap();
        assert_eq!(after.id, before.id, "the connection keeps its ID");
        assert_ne!(after.public_key, before.public_key);
        assert_ne!(after.device_id, before.device_id);
        assert_eq!(
            after.policy_epoch,
            before.policy_epoch + 1,
            "live grants end"
        );
        let sent = logged(&root, "auth.account");
        assert_eq!(sent.len(), 1);
        let frame: Value = serde_json::from_str(&sent[0]).unwrap();
        assert_eq!(frame["params"]["public_key"], json!(after.public_key));
        assert_eq!(
            frame["params"]["replaces_device_id"],
            json!(before.device_id)
        );
        assert_eq!(frame["auth"]["device_id"], json!(after.device_id));
        // The saved key is the new one, the staged key is gone, and the file agrees.
        let saved = manager.read_credential(&format!("device:{id}")).unwrap();
        let saved_key: [u8; 32] = unhex(&saved).unwrap().try_into().unwrap();
        assert_eq!(
            hex(&SigningKey::from_bytes(&saved_key)
                .verifying_key()
                .to_bytes()),
            after.public_key
        );
        assert!(manager
            .read_credential(&staged_device_credential(&id))
            .is_err());
        assert!(manager.registry.lock().await.pending_rekeys.is_empty());
        let on_disk: Registry =
            serde_json::from_slice(&fs::read(root.join("connections.json")).unwrap()).unwrap();
        assert_eq!(on_disk.connections[0].device_id, after.device_id);
        assert!(on_disk.pending_rekeys.is_empty());

        // Refused: the staged key goes and the saved one stays.
        write_fake_ssh(
            &root,
            &[],
            &[("auth.account", broker_error("removed", "removed: gone"))],
        );
        attach_transport(&manager, &after).await;
        let error = manager.rejoin(&id).await.unwrap_err();
        assert_eq!(
            error.downcast_ref::<JoinRefused>().unwrap().api_code(),
            "crew_join_removed"
        );
        let kept = manager.connection(&id).await.unwrap();
        assert_eq!(
            (&kept.public_key, &kept.device_id, kept.policy_epoch),
            (&after.public_key, &after.device_id, after.policy_epoch)
        );
        assert_eq!(
            *manager.read_credential(&format!("device:{id}")).unwrap(),
            *saved
        );
        assert!(manager
            .read_credential(&staged_device_credential(&id))
            .is_err());
        assert!(manager.registry.lock().await.pending_rekeys.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    /// `crew_device_key_missing`: a key the credential store no longer holds is said so, with
    /// nothing sent, and adding the computer again repairs it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_device_key_that_is_gone_is_typed_and_a_rejoin_repairs_it() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "account-key-missing",
            "6f6f6f6f-6f6f-46f6-86f6-6f6f6f6f6f6f",
            &[ACCOUNT_IDENTITY_CAPABILITY],
        )
        .await;
        let id = connection.id.as_str();
        manager.delete_credential(&format!("device:{id}")).unwrap();
        let sentence = "This computer no longer has its key for lab. Choose Add this computer again to make a new one.";
        for error in [
            manager.device_code(id).await.unwrap_err(),
            manager
                .human_request(id, "profile.suggest", json!({}), None)
                .await
                .unwrap_err(),
            manager.account_join(id).await.unwrap_err(),
        ] {
            assert_eq!(refusal_code(&error), Some("crew_device_key_missing"));
            assert_eq!(error.to_string(), sentence);
        }
        assert!(logged(&root, "profile.suggest").is_empty());
        assert!(logged(&root, "auth.account").is_empty());

        write_fake_ssh(
            &root,
            &[],
            &[("auth.account", json!({"result": {"role": "member"}}))],
        );
        attach_transport(&manager, &connection).await;
        manager.rejoin(id).await.unwrap();
        assert!(manager.device_code(id).await.is_ok());
        let _ = fs::remove_dir_all(root);
    }

    /// `crew_device_not_recognized`: an unknown device of an account the workspace still
    /// counts in keeps its connection; only a removed account (or a stranger) ends it.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unknown_device_of_a_member_is_not_recognized_and_its_membership_stands() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let (root, _env, connection, manager) = joiner_fixture(
            "account-not-recognized",
            "7a7a7a7a-7a7a-47a7-87a7-7a7a7a7a7a7a",
            &[ACCOUNT_IDENTITY_CAPABILITY],
        )
        .await;
        let id = connection.id.as_str();
        manager.note_member(id);
        write_fake_ssh(
            &root,
            &[],
            &[
                (
                    "account.status",
                    json!({"result": {"role": "member", "workspace_name": "lab"}}),
                ),
                ("profile.suggest", unknown_device()),
            ],
        );
        attach_transport(&manager, &connection).await;
        let error = manager
            .human_request(id, "profile.suggest", json!({}), None)
            .await
            .unwrap_err();
        assert_eq!(refusal_code(&error), Some("crew_device_not_recognized"));
        assert_eq!(
            error.to_string(),
            "lab no longer recognizes this computer. Choose Add this computer again while you are still a member."
        );
        assert!(manager.transports.lock().await.contains_key(id));
        let saved = manager.connection(id).await.unwrap();
        assert_eq!(manager.last_error_code(&saved), None);

        write_fake_ssh(
            &root,
            &[],
            &[
                (
                    "account.status",
                    json!({"result": {"role": "removed", "workspace_name": "lab"}}),
                ),
                ("profile.suggest", unknown_device()),
            ],
        );
        attach_transport(&manager, &connection).await;
        let error = manager
            .human_request(id, "profile.suggest", json!({}), None)
            .await
            .unwrap_err();
        assert_eq!(refusal_code(&error), None);
        assert!(!manager.transports.lock().await.contains_key(id));
        let ended = manager.connection(id).await.unwrap();
        assert_eq!(
            manager.last_error_code(&ended),
            Some("crew_membership_ended")
        );
        let _ = fs::remove_dir_all(root);
    }

    /// The removal guard's data (AO-9): only a signed `hello` that advertises
    /// `account_identity_v1` counts, and no `hello` at all is `None`.
    #[test]
    fn account_identity_counts_only_a_signed_capability() {
        let root = fixture_root("account-identity");
        let manager = CrewManager::new(root.clone()).unwrap();
        let id = "7b7b7b7b-7b7b-47b7-87b7-7b7b7b7b7b7b";
        assert_eq!(manager.account_identity(id), None);
        remember_hello(&manager, id, 1, &[ACCOUNT_IDENTITY_CAPABILITY]);
        assert_eq!(manager.account_identity(id), Some(false));
        assert!(manager.offers_account_identity(id), "offered all the same");
        remember_hello(&manager, id, 2, &[JOIN_BY_NAME_CAPABILITY]);
        assert_eq!(manager.account_identity(id), Some(false));
        remember_hello(&manager, id, 2, &[ACCOUNT_IDENTITY_CAPABILITY]);
        assert_eq!(manager.account_identity(id), Some(true));
        let _ = fs::remove_dir_all(root);
    }
}

/// T3-BE-17: the Sign in window's terminal draws nothing it was not meant to. Text typed while
/// no prompt is reading (during PAM's delay after a wrong password) never reaches the window;
/// an answer typed at the host-key question does, and what reaches the program is unchanged.
#[cfg(all(test, unix))]
mod echo_tests {
    use super::*;

    fn size() -> PtySize {
        PtySize {
            rows: 24,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    /// Everything the window is sent until the program exits.
    async fn drawn_until_exit(mut output: mpsc::Receiver<TerminalEvent>) -> String {
        let mut drawn = Vec::new();
        while let Some(event) = tokio::time::timeout(Duration::from_secs(10), output.recv())
            .await
            .expect("the program ends")
        {
            match event {
                TerminalEvent::Data(bytes) => drawn.extend(bytes),
                TerminalEvent::Exit(_) => break,
            }
        }
        String::from_utf8_lossy(&drawn).into_owned()
    }

    /// Wait until `ready` exists, the program's sign that it is waiting where the test wants.
    async fn wait_for(ready: &std::path::Path) {
        for _ in 0..500 {
            if ready.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the program never got there");
    }

    #[tokio::test]
    async fn typed_ahead_text_is_never_drawn_and_a_yes_no_answer_is() {
        let root = tempfile::TempDir::new().unwrap();
        let ready = root.path().join("ready");
        let asked = root.path().join("asked");
        let got = root.path().join("got");
        // A stand-in for ssh after a wrong password: nothing reads while PAM delays, then the
        // host-key question is asked with the terminal as OpenSSH leaves it for a prompt that
        // shows its answer.
        let script = format!(
            "printf 'Password: '; touch '{ready}'; sleep 1; read -r early; \
             printf '\\nAre you sure you want to continue connecting (yes/no/[fingerprint])? '; \
             touch '{asked}'; read -r answer; printf '%s|%s' \"$early\" \"$answer\" > '{got}'; \
             printf 'done\\n'",
            ready = ready.display(),
            asked = asked.display(),
            got = got.display(),
        );
        let mut command = CommandBuilder::new("sh");
        command.args(["-c", &script]);
        let (runtime, output) =
            spawn_in_terminal(command, size(), Arc::new(AtomicBool::new(false))).unwrap();
        wait_for(&ready).await;
        // Typed while nothing reads.
        runtime
            .input
            .send(b"hunter2-typed-ahead\r".to_vec())
            .unwrap();
        wait_for(&asked).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        runtime.input.send(b"yex\x7fs\r".to_vec()).unwrap();
        let drawn = drawn_until_exit(output).await;
        assert!(
            !drawn.contains("hunter2"),
            "typed-ahead text was drawn: {drawn:?}"
        );
        assert!(
            drawn.contains("(yes/no/[fingerprint])? yex\x08 \x08s"),
            "the answer was not drawn: {drawn:?}"
        );
        // The program read exactly what was typed.
        assert_eq!(
            std::fs::read_to_string(&got).unwrap(),
            "hunter2-typed-ahead|yes"
        );
        drop(runtime);
    }

    #[test]
    fn only_a_prompt_that_shows_its_answer_draws_what_is_typed() {
        let mut prompt = PromptEcho::default();
        prompt.note_output(b"crew_bob@lab's password: ");
        assert_eq!(prompt.mirror(b"secret"), None);
        prompt.note_output(b"\r\nAre you sure you want to continue connecting (yes/no)? ");
        assert_eq!(prompt.mirror(b"ye"), Some(b"ye".to_vec()));
        assert_eq!(
            prompt.mirror(b"\x7f\x7f\x7f"),
            Some(b"\x08 \x08\x08 \x08".to_vec())
        );
        assert_eq!(prompt.mirror(b"yes\rmore"), Some(b"yes".to_vec()));
        assert_eq!(prompt.mirror(b"more"), None, "answered");
        prompt.note_output(b"\n");
        assert_eq!(prompt.mirror(b"x"), None);
    }
}

/// [`wait_adopted`]: what a chat's sign-in card waits on before it connects again.
#[cfg(test)]
mod adoption_tests {
    use super::{note_adopted, wait_adopted, AdoptionWait};
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    fn connection() -> String {
        format!("adoption-test-{}", uuid::Uuid::new_v4())
    }

    fn in_ms(ms: u64) -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_millis(ms)
    }

    /// An adoption of the connection after the wait began ends it; one of another connection,
    /// or one from before the wait began, does not.
    #[tokio::test]
    async fn an_adoption_after_the_wait_began_ends_it() {
        let (waited, other) = (connection(), connection());
        note_adopted(&waited);
        let wait = tokio::spawn(wait_adopted(
            &waited,
            in_ms(10_000),
            CancellationToken::new(),
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;
        note_adopted(&other);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !wait.is_finished(),
            "an earlier or another adoption ended it"
        );
        note_adopted(&waited);
        assert_eq!(wait.await.unwrap(), AdoptionWait::Adopted);
    }

    /// The point the wait counts from is taken when it is called, so an adoption between the
    /// call and the first poll still counts.
    #[tokio::test]
    async fn an_adoption_before_the_first_poll_counts() {
        let waited = connection();
        let wait = wait_adopted(&waited, in_ms(10_000), CancellationToken::new());
        note_adopted(&waited);
        assert_eq!(wait.await, AdoptionWait::Adopted);
    }

    #[tokio::test]
    async fn the_deadline_ends_a_wait_nothing_adopted() {
        let waited = connection();
        note_adopted(&waited);
        let started = std::time::Instant::now();
        assert_eq!(
            wait_adopted(&waited, in_ms(80), CancellationToken::new()).await,
            AdoptionWait::Deadline
        );
        assert!(started.elapsed() >= Duration::from_millis(70));
    }

    #[tokio::test]
    async fn cancelling_ends_the_wait() {
        let cancel = CancellationToken::new();
        let wait = tokio::spawn(wait_adopted(&connection(), in_ms(10_000), cancel.clone()));
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
        assert_eq!(wait.await.unwrap(), AdoptionWait::Cancelled);
    }
}
