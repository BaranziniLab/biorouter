use super::{
    ssh_policy::{Hop, Unattended},
    Connection,
};
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fmt,
    net::IpAddr,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::watch,
    task::JoinHandle,
};

pub const MAX_FRAME: usize = 1_048_576;
/// Bytes of SSH stderr kept for classification: the first half and the last half of it. The
/// rest is still read, and discarded, so a chatty ssh can never fill the pipe and block. Both
/// ends count: a server's banner comes first, and what ended the connection comes last.
const STDERR_CAPTURE_LIMIT: usize = 16 * 1024;
/// Upper bound, in bytes, on [`SshFailure::detail`].
pub const SSH_FAILURE_DETAIL_LIMIT: usize = 2 * 1024;
/// A closed pipe almost always means ssh is exiting. Waiting this long for it
/// lets the report carry ssh's own status (255, 127) instead of racing it.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// After ssh is gone, how long its stderr gets to reach end-of-file. A jump
/// host's helper can hold the pipe open, so this is bounded.
const STDERR_GRACE: Duration = Duration::from_millis(500);
/// At most this many fingerprints are summarised at the top of the detail.
const MAX_FINGERPRINTS: usize = 4;

struct WireFailure {
    code: String,
    description: &'static str,
    /// The peer closed a pipe, so ssh is most likely exiting on its own.
    peer_closed: bool,
}
impl WireFailure {
    fn new(code: &str, description: &'static str) -> Self {
        Self {
            code: code.into(),
            description,
            peer_closed: false,
        }
    }
    fn closed(code: &str, description: &'static str) -> Self {
        Self {
            peer_closed: true,
            ..Self::new(code, description)
        }
    }
    fn io(stage: &'static str, error: std::io::Error) -> Self {
        use std::io::ErrorKind;
        let kind = match error.kind() {
            ErrorKind::BrokenPipe => "broken_pipe",
            ErrorKind::ConnectionReset => "connection_reset",
            ErrorKind::ConnectionAborted => "connection_aborted",
            ErrorKind::NotConnected => "not_connected",
            ErrorKind::UnexpectedEof => "unexpected_eof",
            ErrorKind::TimedOut => "timed_out",
            ErrorKind::WouldBlock => "would_block",
            ErrorKind::Interrupted => "interrupted",
            ErrorKind::PermissionDenied => "permission_denied",
            ErrorKind::InvalidData => "invalid_data",
            _ => "other",
        };
        Self {
            code: format!("ssh_{stage}_io_{kind}"),
            description: "SSH pipe I/O failed",
            peer_closed: true,
        }
    }
}

/// Why the SSH transport failed, as far as OpenSSH's own words and the child's
/// exit status tell us. Classification never guesses: anything that matches no
/// rule is [`SshFailureKind::Other`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SshFailureKind {
    /// The server wants a password, MFA or a key the agent does not hold.
    AuthRequired,
    /// The server refused this computer's key and offered no method a person could answer
    /// (`Permission denied (publickey)`): a password prompt would never appear (W2-DMN-5).
    KeyRefused,
    /// Strict host-key checking refused a host absent from known_hosts.
    HostKeyUnknown,
    /// The server offered a key that differs from the pinned one (or a revoked one).
    HostKeyChanged,
    /// DNS, routing or TCP failed before SSH could start.
    Unreachable,
    /// SSH worked but `~/.local/bin/biorouter-crew` could not be run.
    BridgeMissing,
    /// SSH worked and the bridge ran, but no workspace server answers on its socket: it was
    /// stopped, killed or the server rebooted (W2-DMN-5).
    BrokerNotRunning,
    /// SSH worked and the bridge ran, and found that the host deleted the workspace: its
    /// server erased it and stopped, leaving the tombstone the bridge read (OW-5, L7). Final:
    /// there is nothing left to dial.
    WorkspaceDeleted,
    /// Anything else, including a failure while ssh was still running.
    Other,
}

impl SshFailureKind {
    /// The typed code the daemon's HTTP surface answers with for this kind.
    pub fn api_code(self) -> &'static str {
        match self {
            Self::AuthRequired => "crew_ssh_auth_required",
            Self::KeyRefused => "crew_ssh_key_refused",
            Self::HostKeyUnknown => "crew_ssh_host_key_unknown",
            Self::HostKeyChanged => "crew_ssh_host_key_changed",
            Self::Unreachable => "crew_ssh_unreachable",
            Self::BridgeMissing => "crew_bridge_missing",
            Self::BrokerNotRunning => "crew_broker_not_running",
            // The code every client already answers with Remove from this computer.
            Self::WorkspaceDeleted => super::refusal::WORKSPACE_DELETED,
            Self::Other => "crew_ssh_failed",
        }
    }
}

/// A fatal SSH transport failure. `Display` is the stable, stderr-free message
/// (it is persisted as `last_error` and matched by older renderers by its
/// `Crew SSH failure [` prefix); `detail` carries OpenSSH's own bounded,
/// control-stripped words for "Copy details" only and is deliberately absent
/// from both `Display` and `Debug`.
#[derive(Clone)]
pub struct SshFailure {
    pub kind: SshFailureKind,
    /// The wire-level failure code, e.g. `ssh_eof`.
    pub code: String,
    /// The child's state before our own cleanup, e.g. `exit_255` or `running`.
    pub status: String,
    pub description: String,
    /// At most [`SSH_FAILURE_DETAIL_LIMIT`] bytes of sanitized stderr, with any
    /// host-key fingerprints summarised first. `None` when ssh said nothing.
    pub detail: Option<String>,
    /// The host OpenSSH named in the line that decided the kind, when it named one: the hop
    /// whose host key is unknown or changed (a jump host's included), or the one that refused
    /// the key. `None` when no line names a host (W2-DMN-5).
    pub host: Option<String>,
    /// A request that could have changed something at the workspace was written to the bridge
    /// and its answer was lost, so whether the workspace applied it is not known. Only then does
    /// `Display` add the advice to inspect history before retrying (T3-BE-1): a failed dial, a
    /// heartbeat or a read lost nothing, and every idle member's saved error used to claim an
    /// operation may have been submitted after the workspace server merely stopped.
    pub outcome_unknown: bool,
}

impl SshFailure {
    pub fn api_code(&self) -> &'static str {
        self.kind.api_code()
    }

    /// Nothing failed: `ssh` still ran when the time for an answer was over. From here a login
    /// that waits for a person's approval looks no different.
    pub(super) fn stalled(&self) -> bool {
        self.code == STALLED && self.status == ChildState::Running.label()
    }
}

/// [`SshFailure::code`] for a request that got no answer in time.
const STALLED: &str = "ssh_timeout";

impl fmt::Display for SshFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.code == SIGN_IN_REFUSED {
            return f.write_str(&self.description);
        }
        write!(
            f,
            "Crew SSH failure [{}; child_before_cleanup={}]: {}",
            self.code, self.status, self.description
        )?;
        if self.outcome_unknown {
            f.write_str(
                "; reconnect. Submitted operation outcome may be unknown; inspect history before retrying",
            )?;
        }
        Ok(())
    }
}

impl fmt::Debug for SshFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `{:#?}` on an anyhow::Error prints this, so the detail stays out of logs.
        f.debug_struct("SshFailure")
            .field("kind", &self.kind)
            .field("code", &self.code)
            .field("status", &self.status)
            .field("description", &self.description)
            .field("detail_bytes", &self.detail.as_ref().map_or(0, String::len))
            // Read from stderr like `detail`, so only whether there is one reaches a log.
            .field("names_host", &self.host.is_some())
            .field("outcome_unknown", &self.outcome_unknown)
            .finish()
    }
}

impl std::error::Error for SshFailure {}

/// The child's state at the moment of failure, before any cleanup signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildState {
    Exited(Option<i32>),
    Running,
    Unknown,
}

impl ChildState {
    fn label(self) -> String {
        match self {
            Self::Exited(Some(code)) => format!("exit_{code}"),
            Self::Exited(None) => "exited_without_code".into(),
            Self::Running => "running".into(),
            Self::Unknown => "unknown".into(),
        }
    }
}

/// The two ends of what a child wrote, [`STDERR_CAPTURE_LIMIT`] bytes at most.
#[derive(Default)]
struct BothEnds {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    /// Bytes between the two were dropped.
    cut: bool,
}

impl BothEnds {
    const HALF: usize = STDERR_CAPTURE_LIMIT / 2;

    fn push(&mut self, bytes: &[u8]) {
        let (head, rest) = bytes.split_at(bytes.len().min(Self::HALF - self.head.len()));
        self.head.extend_from_slice(head);
        self.tail.extend(rest);
        let excess = self.tail.len().saturating_sub(Self::HALF);
        self.cut |= excess > 0;
        self.tail.drain(..excess);
    }

    fn joined(&self) -> Vec<u8> {
        let mut all = self.head.clone();
        all.extend(&self.tail);
        // A line that was cut never runs into the one it was cut from.
        if self.cut {
            all[Self::HALF] = b'\n';
        }
        all
    }
}

/// Continuously drains a child's stderr, keeping only its two ends ([`BothEnds`]).
struct StderrCapture {
    kept: Arc<Mutex<BothEnds>>,
    finished: watch::Receiver<bool>,
    task: JoinHandle<()>,
}

impl StderrCapture {
    fn spawn<R: AsyncRead + Unpin + Send + 'static>(reader: R) -> Self {
        let kept = Arc::new(Mutex::new(BothEnds::default()));
        let (done, finished) = watch::channel(false);
        let sink = kept.clone();
        let task = tokio::spawn(async move {
            drain_stderr(reader, &sink).await;
            let _ = done.send(true);
        });
        Self {
            kept,
            finished,
            task,
        }
    }

    /// Wait, at most `grace`, for the writer side to close.
    async fn settle(&mut self, grace: Duration) {
        let _ = tokio::time::timeout(grace, self.finished.wait_for(|done| *done)).await;
    }

    fn snapshot(&self) -> Vec<u8> {
        self.kept
            .lock()
            .map(|kept| kept.joined())
            .unwrap_or_default()
    }
}

impl Drop for StderrCapture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn drain_stderr<R: AsyncRead + Unpin>(mut reader: R, sink: &Mutex<BothEnds>) {
    let mut chunk = [0u8; 4096];
    loop {
        let read = match reader.read(&mut chunk).await {
            Ok(0) => return,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            // Returning drops the reader, closing our end: ssh's later writes
            // fail with EPIPE instead of blocking on a full pipe.
            Err(_) => return,
        };
        if let Ok(mut kept) = sink.lock() {
            kept.push(&chunk[..read]);
        }
    }
}

pub struct Transport {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: StderrCapture,
    unusable: bool,
    /// Whether any complete answer has come back over this bridge. Until one has, the SSH
    /// session may never have been established, so nothing can have reached the broker.
    answered: bool,
    /// The server and login this bridge signs in to, for a refusal a person can read.
    sign_in: Option<SignInTarget>,
    /// When a request last started or finished on this bridge, by the wall clock. The
    /// broker drops a bridge that sends nothing for 300 s, and that clock keeps running while
    /// this computer sleeps, which a monotonic `Instant` would not see (D-KEEPALIVE).
    last_activity: std::time::SystemTime,
}

/// Who the bridge signs in as, and where, from the saved SSH login (`user@host` or an alias).
#[derive(Clone)]
struct SignInTarget {
    server: String,
    user: Option<String>,
}

impl SignInTarget {
    fn from_login(login: &str) -> Self {
        match login.rsplit_once('@') {
            Some((user, server)) if !user.is_empty() && !server.is_empty() => Self {
                server: server.to_owned(),
                user: Some(user.to_owned()),
            },
            _ => Self {
                server: login.to_owned(),
                user: None,
            },
        }
    }
    /// Whether the login signs in to this machine over loopback (a member on the workspace's
    /// own server, W2-DMN-2).
    fn is_loopback(&self) -> bool {
        let server = self.server.trim_start_matches('[').trim_end_matches(']');
        server.eq_ignore_ascii_case("localhost")
            || server
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }
    /// A loopback sign-in this machine's SSH server refused: the member's own key is not in
    /// their own `authorized_keys`.
    fn loopback_key_refused(&self) -> String {
        format!(
            "Couldn't sign in as {} on this machine: add your public SSH key to your own ~/.ssh/authorized_keys, then connect again.",
            self.user.as_deref().unwrap_or("yourself")
        )
    }
    /// A loopback sign-in refused because `localhost`'s host key is not in `known_hosts`.
    fn loopback_host_key_unknown(&self) -> String {
        format!(
            "{}'s host key isn't in your ~/.ssh/known_hosts yet. Add this server's own key (from /etc/ssh/ssh_host_ed25519_key.pub) to it, then connect again.",
            self.server
        )
    }
    /// A sign-in the server answered with a password or verification-code prompt, which an
    /// unattended bridge cannot answer. Nothing was submitted.
    fn needs_person(&self) -> String {
        match &self.user {
            Some(user) => format!(
                "Couldn't sign in to {} as {user}: the server asks for a password or a verification code. Sign in to continue.",
                self.server
            ),
            None => format!(
                "Couldn't sign in to {}: the server asks for a password or a verification code. Sign in to continue.",
                self.server
            ),
        }
    }
    /// T-53: the sentence for a sign-in the server refused before any request reached the
    /// broker. Nothing was submitted, so it says nothing about an unknown outcome.
    fn refused(&self) -> String {
        match &self.user {
            Some(user) => format!(
                "Couldn't sign in to {} as {user}: the server refused this computer's SSH key.",
                self.server
            ),
            None => format!(
                "Couldn't sign in to {}: the server refused this computer's SSH key.",
                self.server
            ),
        }
    }
}

/// [`SshFailure::code`] for a sign-in the server refused before this bridge ever answered.
/// Its `Display` is the description alone: no request was submitted, so there is no unknown
/// outcome to warn about.
const SIGN_IN_REFUSED: &str = "ssh_sign_in_refused";

/// A host that accepted this `ssh`, from the line `ssh` prints about it at `LogLevel VERBOSE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SignedIn {
    /// The resolved name, as in [`Hop::hostname`](super::ssh_policy::Hop).
    pub(super) host: String,
    /// Where it was reached. `None` for a host behind a jump host.
    pub(super) address: Option<IpAddr>,
}

impl SignedIn {
    /// `Authenticated to H ([192.0.2.7]:22) using "publickey".`, or `… (via proxy) using …`.
    fn from_line(line: &str) -> Option<Self> {
        let mut words = line.strip_prefix("Authenticated to ")?.split_whitespace();
        let host = words.next()?.to_owned();
        let address = words
            .next()
            .and_then(|at| at.strip_prefix("([")?.split_once(']')?.0.parse().ok());
        Some(Self { host, address })
    }
}

/// Whether `line` reports a sign-in that worked. It can name `keyboard-interactive` and
/// `password`, so no rule that looks for a refusal may read it.
fn reports_a_sign_in(line: &str) -> bool {
    line.starts_with("Authenticated ")
}

pub fn ssh_args(c: &Connection, control: &Path) -> Vec<String> {
    login_args(
        c.port,
        c.identity_file.as_deref(),
        c.proxy_jump.as_deref(),
        Some(control),
    )
}

/// The options every Crew `ssh` carries, for a login given by its parts: the hardening,
/// the development profile's SSH files, and the route. With no `control` socket, no
/// multiplexed master is used at all (`ControlPath=none`), not even one the person's own
/// configuration names.
pub(super) fn login_args(
    port: Option<u16>,
    identity_file: Option<&str>,
    proxy_jump: Option<&str>,
    control: Option<&Path>,
) -> Vec<String> {
    let mut args = vec!["-T".into()];
    match control {
        Some(control) => args.extend(["-S".into(), control.to_string_lossy().into_owned()]),
        None => args.extend([
            "-o".into(),
            "ControlPath=none".into(),
            "-o".into(),
            "ControlMaster=no".into(),
        ]),
    }
    if let Some(profile) = std::env::var_os("BIOROUTER_DEV_PROFILE_ROOT") {
        let ssh = std::path::PathBuf::from(profile).join("home/.ssh");
        args.extend([
            "-F".into(),
            ssh.join("config").to_string_lossy().into_owned(),
            "-o".into(),
            format!("UserKnownHostsFile={}", ssh.join("known_hosts").display()),
            "-o".into(),
            "IdentityAgent=none".into(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
        ]);
    }
    for option in [
        "StrictHostKeyChecking=yes",
        "ForwardAgent=no",
        "ForwardX11=no",
        "PermitLocalCommand=no",
        "ClearAllForwardings=yes",
        "ConnectTimeout=30",
        "ServerAliveInterval=30",
        "ServerAliveCountMax=3",
    ] {
        args.extend(["-o".into(), option.into()]);
    }
    if let Some(port) = port {
        args.extend(["-p".into(), port.to_string()]);
    }
    if let Some(identity) = identity_file {
        args.extend(["-i".into(), identity.to_owned()]);
    }
    if let Some(jump) = proxy_jump {
        args.extend(["-J".into(), jump.to_owned()]);
    }
    args
}

/// How a finished `ssh` failed, from its exit status and OpenSSH's own words, by the same
/// rules as a bridge's failure.
pub(super) fn classify_exit(code: Option<i32>, stderr: &str) -> SshFailureKind {
    classify(ChildState::Exited(code), stderr)
}

/// How long one request to the workspace waits for its answer before the bridge is given up as
/// unusable. Every request Crew sends passes here, so it bounds every Crew call a coding agent's
/// tool bridge waits on (coding-agent parity, CP-6: `every_crew_wait_fits_inside_a_bridged_call`).
pub(super) const REQUEST_DEADLINE: Duration = Duration::from_secs(45);

/// The options of a bridge's `ssh`, before the destination.
fn bridge_args(c: &Connection, control: &Path) -> Result<Vec<String>> {
    ensure!(
        super::safe_atom(&c.ssh_target)
            && super::safe_atom(&c.socket_path)
            && c.socket_path.starts_with('/'),
        "Saved SSH connection contains invalid command arguments"
    );
    uuid::Uuid::parse_str(&c.workspace_id)?;
    let mut args = ssh_args(c, control);
    for option in ["BatchMode=yes", "ControlMaster=no", "ControlPersist=no"] {
        args.extend(["-o".into(), option.into()]);
    }
    Ok(args)
}

/// The destination and what runs there.
fn bridge_destination(c: &Connection) -> [String; 2] {
    // Every remote argument has a restricted grammar; no content or credential enters this shell command.
    [c.ssh_target.clone(), format!("~/.local/bin/biorouter-crew bridge --stdio --socket {} --owner-uid {} --workspace-id {}", c.socket_path, c.owner_uid, c.workspace_id)]
}

fn bridge_command(args: &[String]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("ssh");
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::subprocess::prepare_agent_child_command(&mut command);
    command
}

/// The `ssh` of a dial that nobody is there to answer.
fn unattended_command(c: &Connection, route: &Unattended) -> tokio::process::Command {
    let mut args = route.args.clone();
    args.extend(bridge_destination(c));
    let mut command = bridge_command(&args);
    // `BatchMode` covers OpenSSH's own questions. An approval window that an agent or a key
    // helper opens is started from here, and by each jump host's `ssh`, which inherits this.
    command
        .env("SSH_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never");
    if let Some(dir) = &route.run_in {
        command.current_dir(dir);
    }
    command
}

impl Transport {
    #[cfg(test)]
    pub async fn connect(c: &Connection, control: &Path) -> Result<Self> {
        Self::route(c, control).await?;
        Self::connect_over(c, control)
    }
    /// Read the route a person's dial would take now, and check it.
    pub(super) async fn route(c: &Connection, control: &Path) -> Result<Vec<Hop>> {
        let mut args = bridge_args(c, control)?;
        args.extend(bridge_destination(c));
        super::ssh_policy::checked_route(&args, &c.ssh_target).await
    }
    /// [`connect`](Self::connect) over a [`route`](Self::route) just checked, and over the
    /// sign-in behind `control` when there is one.
    pub(super) fn connect_over(c: &Connection, control: &Path) -> Result<Self> {
        let mut args = bridge_args(c, control)?;
        args.extend(bridge_destination(c));
        Self::spawn(c, bridge_command(&args))
    }
    /// Read the route a dial with nobody at the computer would take now, and check it. `dir` is
    /// Crew's settings folder.
    pub(super) async fn unattended_route(
        c: &Connection,
        control: &Path,
        dir: &Path,
    ) -> Result<Unattended> {
        super::ssh_policy::unattended(&bridge_args(c, control)?, &c.ssh_target, dir).await
    }
    /// [`connect`](Self::connect) over a `route` just read, where no host may ask for anything.
    pub(super) fn connect_unattended(c: &Connection, route: &Unattended) -> Result<Self> {
        Self::spawn(c, unattended_command(c, route))
    }
    /// The hosts that accepted this `ssh` so far, in the order it reached them. Empty over a
    /// sign-in made earlier, where `ssh` prints no such line.
    pub(super) fn signed_in(&self) -> Vec<SignedIn> {
        String::from_utf8_lossy(&self.stderr.snapshot())
            .lines()
            .filter_map(SignedIn::from_line)
            .collect()
    }
    fn spawn(c: &Connection, mut command: tokio::process::Command) -> Result<Self> {
        let mut transport = Self::from_child(command.spawn()?)?;
        transport.sign_in = Some(SignInTarget::from_login(&c.ssh_target));
        Ok(transport)
    }
    /// Adopt a spawned child whose three standard streams are all piped. Must
    /// run inside a Tokio runtime: stderr is drained by a task from here on.
    fn from_child(mut child: Child) -> Result<Self> {
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("SSH input unavailable"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| anyhow::anyhow!("SSH output unavailable"))?,
        );
        let stderr = StderrCapture::spawn(
            child
                .stderr
                .take()
                .ok_or_else(|| anyhow::anyhow!("SSH diagnostics unavailable"))?,
        );
        Ok(Self {
            child,
            stdin,
            stdout,
            stderr,
            unusable: false,
            answered: false,
            sign_in: None,
            last_activity: std::time::SystemTime::now(),
        })
    }
    pub async fn request(
        &mut self,
        method: &str,
        params: Value,
        auth: Option<Value>,
        credential: Option<&str>,
        id: Option<String>,
    ) -> Result<Value> {
        ensure!(!self.unusable, "Crew SSH transport is unusable; reconnect before issuing another request. Inspect any previously submitted operation before retrying");
        let id = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut frame = json!({"version":1,"id":id,"method":method,"params":params});
        if let Some(auth) = auth {
            frame["auth"] = auth;
        }
        if let Some(credential) = credential {
            frame["credential"] = json!(credential);
        }
        let mut bytes = serde_json::to_vec(&frame)?;
        ensure!(bytes.len() < MAX_FRAME, "Crew request exceeds frame limit");
        bytes.push(b'\n');
        // Cancellation after a write must never allow the next caller to consume
        // this request's late reply. Only a complete valid envelope rearms it.
        self.unusable = true;
        self.last_activity = std::time::SystemTime::now();
        let result = tokio::time::timeout(REQUEST_DEADLINE, self.exchange(&bytes, &id)).await;
        self.last_activity = std::time::SystemTime::now();
        // From here a failure may have lost the answer to a request already written: only one
        // that could have changed something leaves its outcome unknown (T3-BE-1).
        let carried_a_change = !super::is_read_only(method);
        match result {
            Ok(Ok(v)) => {
                self.unusable = false;
                self.answered = true;
                if let Some(error) = v.get("error").filter(|v| !v.is_null()) {
                    bail!("Crew broker refused request: {}", error);
                }
                v.get("result")
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("Crew response has no result"))
            }
            Ok(Err(failure)) => Err(self.fatal_failure(failure, carried_a_change).await),
            Err(_) => Err(self
                .fatal_failure(
                    WireFailure::new(STALLED, "Crew request timed out"),
                    carried_a_change,
                )
                .await),
        }
    }
    async fn exchange(
        &mut self,
        bytes: &[u8],
        id: &str,
    ) -> std::result::Result<Value, WireFailure> {
        self.stdin
            .write_all(bytes)
            .await
            .map_err(|error| WireFailure::io("write", error))?;
        self.stdin
            .flush()
            .await
            .map_err(|error| WireFailure::io("write", error))?;
        let mut bytes = Vec::new();
        let length = (&mut self.stdout)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut bytes)
            .await
            .map_err(|error| WireFailure::io("read", error))?;
        if length == 0 {
            return Err(WireFailure::closed("ssh_eof", "SSH connection closed"));
        }
        if length > MAX_FRAME {
            return Err(WireFailure::new(
                "ssh_frame_too_large",
                "Crew response exceeds frame limit or is incomplete",
            ));
        }
        if bytes.last() != Some(&b'\n') {
            return Err(WireFailure::new(
                "ssh_frame_incomplete",
                "Crew response exceeds frame limit or is incomplete",
            ));
        }
        let response: Value = serde_json::from_slice(&bytes).map_err(|_| {
            WireFailure::new(
                "ssh_invalid_json",
                "Crew SSH frame validation failed: invalid JSON",
            )
        })?;
        if response.get("id").and_then(Value::as_str) != Some(id) {
            return Err(WireFailure::new(
                "ssh_response_id_mismatch",
                "Crew SSH frame validation failed: response ID mismatch",
            ));
        }
        if let Some(error) = response.get("error").filter(|value| !value.is_null()) {
            if !error.get("code").is_some_and(Value::is_string)
                || !error.get("message").is_some_and(Value::is_string)
            {
                return Err(WireFailure::new(
                    "ssh_invalid_envelope",
                    "Crew SSH frame validation failed: invalid broker error envelope",
                ));
            }
        } else if response.get("result").is_none() {
            return Err(WireFailure::new(
                "ssh_invalid_envelope",
                "Crew SSH frame validation failed: response has no result",
            ));
        }
        Ok(response)
    }
    async fn fatal_failure(
        &mut self,
        failure: WireFailure,
        carried_a_change: bool,
    ) -> anyhow::Error {
        // Capture exit status before our own cleanup: a cleanup signal must not
        // be misreported as the cause. A closed pipe means ssh is on its way
        // out, so give its own status a bounded moment to land first.
        if failure.peer_closed {
            let _ = tokio::time::timeout(EXIT_GRACE, self.child.wait()).await;
        }
        let state = match self.child.try_wait() {
            Ok(Some(status)) => ChildState::Exited(status.code()),
            Ok(None) => ChildState::Running,
            Err(_) => ChildState::Unknown,
        };
        let _ = self.child.kill().await;
        // Stderr feeds the typed kind and the "Copy details" text only. It never
        // reaches the message, which is persisted and shown verbatim.
        self.stderr.settle(STDERR_GRACE).await;
        let stderr = self.stderr.snapshot();
        let mut classified = classify_failure(failure.code, failure.description, state, &stderr);
        classified.outcome_unknown = carried_a_change;
        if matches!(
            classified.kind,
            SshFailureKind::AuthRequired | SshFailureKind::KeyRefused
        ) && !self.answered
        {
            // SSH refuses a key before it runs the remote command, so this bridge never
            // carried a request: say who could not sign in where, not "outcome may be unknown".
            // A refused key is said as one; only a server that offered a password or a code
            // is said to need one (W2-DMN-5).
            if let Some(target) = &self.sign_in {
                classified.code = SIGN_IN_REFUSED.into();
                classified.description = if target.is_loopback() {
                    target.loopback_key_refused()
                } else if classified.kind == SshFailureKind::KeyRefused {
                    target.refused()
                } else {
                    target.needs_person()
                };
            }
        }
        // W2-DMN-2: signing in to this machine over loopback needs two things a member on the
        // server may not have yet; the failure names the one that is missing.
        if classified.kind == SshFailureKind::HostKeyUnknown && !self.answered {
            if let Some(target) = self.sign_in.as_ref().filter(|target| target.is_loopback()) {
                classified.code = SIGN_IN_REFUSED.into();
                classified.description = target.loopback_host_key_unknown();
            }
        }
        anyhow::Error::new(classified)
    }
    /// Give up on a bridge that did not answer within a limit of the caller's, and say why as
    /// a request that ran out of time does. Nothing it carried could change anything.
    pub(super) async fn give_up(&mut self) -> anyhow::Error {
        self.unusable = true;
        self.fatal_failure(WireFailure::new(STALLED, "Crew request timed out"), false)
            .await
    }
    pub fn is_usable(&self) -> bool {
        !self.unusable
    }
    /// How long, by the wall clock, since a request last started or finished here.
    pub fn idle_for(&self) -> Duration {
        std::time::SystemTime::now()
            .duration_since(self.last_activity)
            .unwrap_or(Duration::ZERO)
    }
    /// Whether this bridge can no longer carry a request: it was left unusable, or its `ssh`
    /// has exited. Asked **before** a request is written, so a dead bridge is noticed while
    /// nothing has been submitted over it.
    pub fn has_ended(&mut self) -> bool {
        self.unusable || !matches!(self.child.try_wait(), Ok(None))
    }
    pub async fn close(&mut self) {
        self.unusable = true;
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

fn classify_failure(
    code: String,
    description: &str,
    state: ChildState,
    stderr: &[u8],
) -> SshFailure {
    let text = sanitize_stderr(&String::from_utf8_lossy(stderr))
        .lines()
        .filter(|line| !reports_a_sign_in(line))
        .collect::<Vec<_>>()
        .join("\n");
    let kind = classify(state, &text);
    SshFailure {
        kind,
        code,
        status: state.label(),
        description: description.into(),
        detail: failure_detail(kind, &text),
        host: named_host(kind, &text),
        outcome_unknown: false,
    }
}

/// The host the deciding line of `stderr` names for `kind`: `No ED25519 host key is known for
/// H and…`, `Host key for H has changed…`, `user@H: Permission denied (…)`. A jump host's line
/// names the jump host, which is the point: its failure is not the destination's.
pub(super) fn named_host(kind: SshFailureKind, stderr: &str) -> Option<String> {
    // The first word after `needle`, found case-insensitively. ASCII lowercasing keeps every
    // byte where it was, so an index into the lowered line is one into the line.
    let after = |line: &str, needle: &str| -> Option<String> {
        let at = line.to_ascii_lowercase().find(needle)? + needle.len();
        Some(line.get(at..)?.split_whitespace().next()?.to_owned())
    };
    let found = stderr.lines().rev().find_map(|line| match kind {
        SshFailureKind::HostKeyUnknown => after(line, " host key is known for "),
        SshFailureKind::HostKeyChanged if line.to_ascii_lowercase().contains(" has changed") => {
            after(line, "host key for ")
        }
        SshFailureKind::KeyRefused | SshFailureKind::AuthRequired => {
            let at = line.to_ascii_lowercase().find(": permission denied (")?;
            let login = line.get(..at)?.split_whitespace().last()?;
            Some(
                login
                    .rsplit_once('@')
                    .map_or(login, |(_, host)| host)
                    .to_owned(),
            )
        }
        _ => None,
    })?;
    // Only a host name: letters, digits and `.-_:[]` (a bracketed address and port).
    let host = found.trim_end_matches(['.', ',', ';']);
    (!host.is_empty()
        && host.len() <= 255
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:[]".contains(&b)))
    .then(|| host.to_owned())
}

/// Whether OpenSSH's last `Permission denied (…)` names only methods no person can answer:
/// the server refused this computer's key and offered no password or code prompt.
pub(super) fn key_refused(stderr: &str) -> bool {
    let Some(methods) = stderr.lines().rev().find_map(|line| {
        let line = line.to_lowercase();
        let (_, offered) = line.split_once("permission denied (")?;
        let (methods, _) = offered.split_once(')')?;
        Some(methods.to_owned())
    }) else {
        return false;
    };
    let methods: Vec<&str> = methods.split(',').map(str::trim).collect();
    methods.contains(&"publickey")
        && !methods
            .iter()
            .any(|method| matches!(*method, "password" | "keyboard-interactive"))
}

/// The status OpenSSH exits with for every failure of its own, a jump host's
/// included. Any other status is the remote command's.
const SSH_OWN_FAILURE_STATUS: i32 = 255;

/// Map ssh's exit status and its (sanitized) stderr onto a kind. Only a child
/// that has exited is classified: while ssh still runs, the session was
/// established, so its stderr (a banner, the bridge's own logs) cannot explain
/// the failure.
fn classify(state: ChildState, stderr: &str) -> SshFailureKind {
    let ChildState::Exited(code) = state else {
        return SshFailureKind::Other;
    };
    // The remote shell's "command not found" (127) and "cannot execute" (126).
    // ssh itself exits 255, so these statuses can only come from the remote side.
    if matches!(code, Some(126 | 127)) {
        return SshFailureKind::BridgeMissing;
    }
    let lines: Vec<String> = stderr
        .lines()
        .map(str::to_lowercase)
        // A stale ControlPath reports "Control socket connect(...): Connection
        // refused" before ssh falls back to a direct connection; it says nothing
        // about whether the server is reachable.
        .filter(|line| !line.contains("control socket"))
        .collect();

    // Once ssh has connected, its stderr also carries the remote bridge's, and
    // its status is the bridge's. The bridge reports its own startup errors as
    // `Error: <io error>` and exits 1: a stopped broker's stale socket reads
    // "Connection refused (os error 111)", a runtime-directory EACCES reads
    // "Permission denied (os error 13)". Read by the SSH rules those would say
    // the host is unreachable or ask the person to sign in again while SSH is
    // working. So only ssh's own 255 is read as an SSH-level failure. A signal
    // death is not ssh reporting a failure either, so it gets the same treatment.
    if code == Some(SSH_OWN_FAILURE_STATUS) {
        if let Some(kind) = ssh_level_kind(&lines) {
            // A refusal whose last `Permission denied (…)` offered no prompt is a refused
            // key, not a request for a password (W2-DMN-5).
            if kind == SshFailureKind::AuthRequired && key_refused(stderr) {
                return SshFailureKind::KeyRefused;
            }
            return kind;
        }
    }
    // SSH connected and the bridge ran, and its workspace's host deleted the workspace: the
    // broker erased it and stopped, leaving the tombstone the bridge read (OW-5, L7). The
    // bridge says so as `Error: workspace_deleted: …` and exits 1. Read first: it is the
    // bridge's own word, so the bridge is not missing.
    if code != Some(SSH_OWN_FAILURE_STATUS) && workspace_deleted(&lines) {
        return SshFailureKind::WorkspaceDeleted;
    }
    if any_line(&lines, |line| {
        line.contains("biorouter-crew")
            && [
                "no such file or directory",
                "command not found",
                ": not found",
                "unknown command",
            ]
            .iter()
            .any(|needle| line.contains(needle))
    }) {
        return SshFailureKind::BridgeMissing;
    }
    // SSH connected and the bridge ran, but found no workspace server: its socket is gone (a
    // graceful stop or a reboot), refuses (killed, stale socket), or the server closed the
    // bridge's connection. The bridge reports each as `Error: <cause>` and exits 1, so the
    // host's own app said only "Can't connect" (W2-DMN-5, R-7).
    if code != Some(SSH_OWN_FAILURE_STATUS) && broker_not_running(&lines) {
        return SshFailureKind::BrokerNotRunning;
    }
    SshFailureKind::Other
}

/// Whether the bridge said its workspace server is not there: the socket is missing (`os error
/// 2`), refuses connections (Linux 111, macOS 61), or the server went away under it.
fn broker_not_running(lines: &[String]) -> bool {
    any_line(lines, |line| {
        let line = line.trim_start();
        line.starts_with("error: ")
            && (line.contains("no such file or directory (os error 2)")
                || line.contains("connection refused (os error 111)")
                || line.contains("connection refused (os error 61)")
                || line.contains("broker_unavailable:")
                || line.contains("broker disconnected"))
    })
}

/// Whether the bridge said its workspace's host deleted the workspace: its startup error is the
/// broker's `workspace_deleted` refusal (`biorouter-crew`'s `WORKSPACE_DELETED`).
fn workspace_deleted(lines: &[String]) -> bool {
    any_line(lines, |line| {
        line.trim_start().starts_with("error: workspace_deleted:")
    })
}

/// The kinds only OpenSSH itself can report, in the order they must be tested.
/// The caller has already established that ssh exited with its own status.
fn ssh_level_kind(lines: &[String]) -> Option<SshFailureKind> {
    // The changed banner also ends in "Host key verification failed", so it is
    // tested first; a revoked key or a spoofed-IP warning is the same danger.
    if any_line_contains(
        lines,
        &[
            "remote host identification has changed",
            "revoked host key",
            "possible dns spoofing detected",
            "differs from the key for the ip address",
        ],
    ) || any_line(lines, |line| {
        line.contains("host key for ") && line.contains(" has changed")
    }) {
        return Some(SshFailureKind::HostKeyChanged);
    }
    if any_line_contains(
        lines,
        &["host key verification failed", "host key is known for"],
    ) {
        return Some(SshFailureKind::HostKeyUnknown);
    }
    if any_line_contains(
        lines,
        &[
            "permission denied (",
            "authentication failed",
            "too many authentication failures",
            "no more authentication methods",
            "keyboard-interactive",
        ],
    ) {
        return Some(SshFailureKind::AuthRequired);
    }
    if any_line_contains(
        lines,
        &[
            "could not resolve hostname",
            "name or service not known",
            "nodename nor servname provided",
            "temporary failure in name resolution",
            "connection refused",
            "connection timed out",
            "operation timed out",
            "no route to host",
            "network is unreachable",
            "host is down",
            "open failed: connect failed",
        ],
    ) {
        return Some(SshFailureKind::Unreachable);
    }
    None
}

fn any_line(lines: &[String], test: impl Fn(&str) -> bool) -> bool {
    lines.iter().any(|line| test(line))
}

fn any_line_contains(lines: &[String], needles: &[&str]) -> bool {
    any_line(lines, |line| {
        needles.iter().any(|needle| line.contains(needle))
    })
}

/// Strip terminal escape sequences, control and bidirectional-override
/// characters, keeping one line per diagnostic. A lone carriage return (used
/// to overwrite a line on a terminal) becomes a line break so nothing hides.
fn sanitize_stderr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => skip_escape_sequence(&mut chars),
            '\n' => out.push('\n'),
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\t' => out.push(' '),
            c if c.is_control() || crate::utils::is_invisible_formatting(c) => {}
            c => out.push(c),
        }
    }
    out.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn skip_escape_sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        // CSI: parameters and intermediates, then one final byte in @..=~.
        Some('[') => {
            for c in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    break;
                }
            }
        }
        // OSC, DCS, SOS, PM, APC: a string ended by BEL or ESC \.
        Some(']' | 'P' | 'X' | '^' | '_') => {
            while let Some(c) = chars.next() {
                if c == '\u{7}' {
                    break;
                }
                if c == '\u{1b}' {
                    if chars.peek() == Some(&'\\') {
                        chars.next();
                    }
                    break;
                }
            }
        }
        // Any other two-character escape: the second character went with it.
        _ => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FingerprintRole {
    Offered,
    Known,
    Unlabeled,
}

/// Every `SHA256:` host-key fingerprint in the text, labelled by the words
/// OpenSSH put around it (the line itself and the one before).
fn host_key_fingerprints(text: &str) -> Vec<(FingerprintRole, String)> {
    const MARKER: &str = "SHA256:";
    let lines: Vec<&str> = text.lines().collect();
    let mut found: Vec<(FingerprintRole, String)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let previous = index.checked_sub(1).map_or("", |previous| lines[previous]);
        let context = format!("{previous} {line}").to_lowercase();
        let role = if [
            "sent by the remote host",
            "key fingerprint is",
            "server host key",
            "offered",
        ]
        .iter()
        .any(|needle| context.contains(needle))
        {
            FingerprintRole::Offered
        } else if ["known_hosts", "known host", "previously", "expected"]
            .iter()
            .any(|needle| context.contains(needle))
        {
            FingerprintRole::Known
        } else {
            FingerprintRole::Unlabeled
        };
        for (at, _) in line.match_indices(MARKER) {
            let digest: String = line
                .get(at + MARKER.len()..)
                .unwrap_or_default()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
                .collect();
            // A SHA-256 digest is 43 base64 characters; shorter is not a fingerprint.
            if digest.len() >= 32 {
                let value = format!("{MARKER}{digest}");
                if !found.iter().any(|(_, seen)| *seen == value) {
                    found.push((role, value));
                }
            }
        }
    }
    found
}

/// The "Copy details" text: fingerprints first (so truncation can never cut
/// them), then OpenSSH's own words, head and tail kept, within the limit.
fn failure_detail(kind: SshFailureKind, text: &str) -> Option<String> {
    let mut summary = Vec::new();
    if matches!(
        kind,
        SshFailureKind::HostKeyUnknown | SshFailureKind::HostKeyChanged
    ) {
        for (role, value) in host_key_fingerprints(text)
            .into_iter()
            .take(MAX_FINGERPRINTS)
        {
            summary.push(match (role, kind) {
                (FingerprintRole::Offered, SshFailureKind::HostKeyChanged) => {
                    format!("New host key fingerprint (offered by the server): {value}")
                }
                (FingerprintRole::Offered, _) => {
                    format!("Offered host key fingerprint: {value}")
                }
                (FingerprintRole::Known, _) => {
                    format!("Previously known host key fingerprint: {value}")
                }
                (FingerprintRole::Unlabeled, _) => format!("Host key fingerprint: {value}"),
            });
        }
    }
    let summary = summary.join("\n");
    let detail = match (summary.is_empty(), text.is_empty()) {
        (true, true) => return None,
        (false, true) => summary,
        (true, false) => fit(text, SSH_FAILURE_DETAIL_LIMIT),
        (false, false) => {
            let budget = SSH_FAILURE_DETAIL_LIMIT.saturating_sub(summary.len() + 2);
            format!("{summary}\n\n{}", fit(text, budget))
        }
    };
    Some(fit(detail.trim_end(), SSH_FAILURE_DETAIL_LIMIT))
}

/// Shorten `text` to at most `max` bytes, keeping its opening (a banner, the
/// first complaint) and, mostly, its end, where OpenSSH states the final cause.
fn fit(text: &str, max: usize) -> String {
    const GAP: &str = "\n…\n";
    if text.len() <= max {
        return text.to_string();
    }
    if max <= GAP.len() {
        return String::new();
    }
    let room = max - GAP.len();
    let head_len = room / 4;
    let mut head_end = head_len;
    while !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len() - (room - head_len);
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    // Both indices sit on character boundaries, so `get` never comes back empty.
    let mut head = text.get(..head_end).unwrap_or_default();
    let mut tail = text.get(tail_start..).unwrap_or_default();
    // Prefer whole lines when that still leaves something on each side.
    if let Some(whole) = head
        .rfind('\n')
        .filter(|cut| *cut > 0)
        .and_then(|cut| head.get(..cut))
    {
        head = whole;
    }
    if let Some(whole) = tail
        .find('\n')
        .filter(|cut| cut + 1 < tail.len())
        .and_then(|cut| tail.get(cut + 1..))
    {
        tail = whole;
    }
    format!("{head}{GAP}{tail}")
}

#[cfg(all(test, unix))]
#[path = "transport_tests.rs"]
mod tests;
