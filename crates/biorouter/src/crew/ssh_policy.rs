//! Native configuration is trusted same-user/site-admin input. This preflight
//! checks effective policy; it is not a sandbox against config changes or Match exec.
//!
//! It also reads a route for a dial that Crew makes with nobody at the computer
//! ([`unattended`]), where nothing on the way may ask a person for anything.
use super::transport::SignedIn;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncReadExt;

type Settings = HashMap<String, String>;

/// How long reading a route's settings may take.
const PREFLIGHT_LIMIT: Duration = Duration::from_secs(30);

/// What every host on an unattended route must be told. `BatchMode` stops OpenSSH's own
/// questions, and `VERBOSE` makes it say which hosts took the sign-in and that one refused it,
/// also where the person's own settings say `QUIET`.
const UNATTENDED: [(&str, &str); 3] = [
    ("BatchMode", "yes"),
    ("ConnectTimeout", "30"),
    ("LogLevel", "VERBOSE"),
];
/// SSH agents that ask the person before they sign, whatever OpenSSH was told.
const ASKING_AGENTS: [&str; 4] = ["1password", "secretive", "bitwarden", "gpg-agent"];
/// The agent OpenSSH for Windows uses where nothing names one. 1Password, Bitwarden and
/// gpg-agent can answer at this address too, so it does not say who does ([`pipe_asks`]).
const WINDOWS_AGENT: &str = r"\\.\pipe\openssh-ssh-agent";

/// The policy refusing a route the person's SSH settings describe: its own sentence, which
/// names the host and what it needs ("Crew SSH host … requires StrictHostKeyChecking yes; …").
/// It reads exactly as the error it replaced, so every caller that shows the text shows the
/// same words; a chat is told it with [`SshPolicyRefused::CODE`]. An SSH settings file that
/// can't be read (`ssh -G` failing) or a check that timed out is not one.
#[derive(Debug)]
pub struct SshPolicyRefused(String);

impl SshPolicyRefused {
    /// The code a chat's Crew tool gives the model with the sentence.
    pub const CODE: &'static str = "crew_ssh_settings_refused";

    pub fn sentence(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SshPolicyRefused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for SshPolicyRefused {}

/// `error`, a refusal of the policy's own, as an [`SshPolicyRefused`] with its words.
fn policy_refused(error: anyhow::Error) -> anyhow::Error {
    anyhow::Error::new(SshPolicyRefused(error.to_string()))
}

pub async fn preflight(args: &[String], target: &str) -> Result<()> {
    checked_route(args, target).await.map(drop)
}

/// [`preflight`], and the hosts it found on the way.
pub(super) async fn checked_route(args: &[String], target: &str) -> Result<Vec<Hop>> {
    tokio::time::timeout(PREFLIGHT_LIMIT, inspect_route(args, target, None))
        .await
        .context("Crew SSH configuration preflight timed out")?
}

/// One host on a route, as the person's SSH settings resolve it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hop {
    /// The resolved name, which is the one OpenSSH uses in what it prints.
    pub(super) hostname: String,
    pub(super) port: u16,
    user: String,
    /// Every key file OpenSSH would try, whether or not it exists.
    keys: Vec<String>,
    /// The agent the settings name; `None` leaves it to `SSH_AUTH_SOCK`.
    agent: Option<String>,
    batch_mode: bool,
}

impl Hop {
    fn read(settings: &Settings) -> Self {
        let text = |key: &str| settings.get(key).cloned().unwrap_or_default();
        Self {
            hostname: text("hostname"),
            port: text("port").parse().unwrap_or(22),
            user: text("user"),
            keys: text("identityfile").lines().map(str::to_owned).collect(),
            agent: settings.get("identityagent").cloned(),
            batch_mode: text("batchmode") == "yes",
        }
    }

    /// Stands for this server where its refusals are counted: a digest, so that file names none.
    pub(super) fn server(&self) -> String {
        digest(&[&self.hostname.to_ascii_lowercase(), &self.port.to_string()])
    }

    /// Stands for this sign-in there: the server, the account and the key files. A person who
    /// changes one of them has a sign-in nothing was refused for yet.
    pub(super) fn login(&self) -> String {
        let mut parts = vec![self.server(), self.user.clone()];
        parts.extend(self.keys.iter().cloned());
        digest(&parts.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Whether the agent OpenSSH would use here is one that asks the person.
    fn agent_asks(&self, here: &AgentsHere) -> bool {
        let named = match self.agent.as_deref() {
            None | Some("SSH_AUTH_SOCK") => here.auth_sock.clone(),
            Some(agent) => match agent.strip_prefix('$') {
                Some(variable) => std::env::var(variable).ok(),
                None => Some(agent.to_owned()),
            },
        };
        let Some(agent) = named else { return false };
        let pipe = agent.replace('/', "\\");
        if pipe.starts_with(r"\\.\pipe\") {
            return (here.pipe_asks)(&pipe);
        }
        // A person may point a plain name at one of them.
        let leads_to = std::fs::canonicalize(&agent).unwrap_or_default();
        [agent.as_str(), &leads_to.to_string_lossy()]
            .iter()
            .any(|path| {
                let path = path.to_ascii_lowercase();
                ASKING_AGENTS.iter().any(|name| path.contains(name))
            })
    }

    /// Whether a key OpenSSH would use here answers only to a touch.
    fn key_wants_a_touch(&self) -> bool {
        self.keys.iter().any(|key| {
            let key = self.expand(key);
            let public = if key.ends_with(".pub") {
                key.clone()
            } else {
                format!("{key}.pub")
            };
            Path::new(&key).exists()
                && std::fs::read_to_string(public).is_ok_and(|text| text.starts_with("sk-"))
        })
    }

    /// A key file as `ssh -G` prints it, which leaves `~` and the common tokens as written.
    fn expand(&self, key: &str) -> String {
        let home = crate::config::paths::Paths::home_dir().unwrap_or_default();
        let home = home.to_string_lossy();
        let key = match key.strip_prefix("~/") {
            Some(rest) => format!("{home}/{rest}"),
            None => key.to_owned(),
        };
        key.replace("%d", &home)
            .replace("%h", &self.hostname)
            .replace("%r", &self.user)
    }
}

/// What this computer, and not the person's settings, says about SSH agents.
struct AgentsHere {
    /// The agent used where the settings name none.
    auth_sock: Option<String>,
    /// Whether the agent behind a named pipe could ask the person something.
    pipe_asks: fn(&str) -> bool,
}

impl AgentsHere {
    fn read() -> Self {
        let auth_sock = std::env::var("SSH_AUTH_SOCK").ok();
        Self {
            auth_sock: auth_sock.or_else(|| cfg!(windows).then(|| WINDOWS_AGENT.into())),
            pipe_asks,
        }
    }
}

/// Whether an agent could ask the person something, from the session of the program behind its
/// named pipe. Windows's own is a service, in session 0, where nothing can show a window; any
/// other runs in the person's session. An agent this cannot tell about may ask, and a pipe that is
/// not there has none.
#[cfg(any(windows, test))]
fn session_asks(session: std::io::Result<u32>) -> bool {
    match session {
        Ok(session) => session != 0,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

#[cfg(windows)]
fn pipe_asks(pipe: &str) -> bool {
    session_asks(pipe_session(pipe))
}

/// The session of the program that serves a named pipe.
#[cfg(windows)]
fn pipe_session(pipe: &str) -> std::io::Result<u32> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Storage::FileSystem::SECURITY_IDENTIFICATION, System::Pipes::GetNamedPipeServerSessionId,
    };
    // To read is all an ordinary account may ask of Windows's agent, beside writing data. The
    // other end may learn who opened it, and not act as them.
    let pipe = std::fs::OpenOptions::new()
        .read(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(pipe)?;
    let mut session = 0;
    // SAFETY: the handle is open until `pipe` is dropped, and `session` is a valid place for it.
    if unsafe { GetNamedPipeServerSessionId(pipe.as_raw_handle(), &mut session) } == 0 {
        return Err(std::io::Error::other("the pipe names no session"));
    }
    Ok(session)
}

/// Only Windows has agents behind named pipes.
#[cfg(not(windows))]
fn pipe_asks(_pipe: &str) -> bool {
    false
}

fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    super::hex(&hash.finalize()[..16])
}

/// A route as a dial with nobody at the computer may take it.
#[derive(Clone, Debug)]
pub(super) struct Unattended {
    /// `ssh`'s options, before the destination.
    pub(super) args: Vec<String>,
    /// The folder `ssh` has to run in, when `args` name a settings file there by its name alone.
    pub(super) run_in: Option<PathBuf>,
    /// The hosts in the order they are reached; the destination is the last.
    pub(super) hops: Vec<Hop>,
    /// Signing in here could ask the person for something Crew cannot switch off (a key that
    /// wants a touch), so only a sign-in the person already made may carry this dial.
    pub(super) needs_sign_in: bool,
}

impl Unattended {
    /// Go over the live sign-in behind `control`, or nowhere: had it just ended, `ssh` would
    /// sign in afresh by itself, where a server may ask or refuse. Comes after the check of
    /// this route, which wants no proxy command.
    pub(super) fn go_over(&mut self, control: &Path) {
        self.set_control(control.to_string_lossy().into_owned());
        // OpenSSH ignores a proxy command after `-J`, and refuses to run with one before it. A
        // jump host in the person's own settings gives way.
        if let Some(jump) = self.args.iter().position(|arg| arg == "-J") {
            self.args.drain(jump..jump + 2);
        }
        let nowhere = ["-o".into(), "ProxyCommand=false".into()];
        self.args.splice(0..0, nowhere);
    }

    /// Sign in for this dial alone, whatever sign-in is there.
    pub(super) fn go_alone(&mut self) {
        self.set_control("none".into());
    }

    fn set_control(&mut self, control: String) {
        if let Some(at) = self.args.iter().position(|arg| arg == "-S") {
            self.args[at + 1] = control;
        }
    }

    /// How many hosts, from the first, `signed_in` shows were passed. A host reached over a
    /// sign-in made earlier has no line, and a later one that has shows it was passed too.
    pub(super) fn passed(&self, signed_in: &[SignedIn]) -> usize {
        signed_in.iter().fold(0, |passed, line| {
            self.hops[passed..]
                .iter()
                .position(|hop| hop.hostname.eq_ignore_ascii_case(&line.host))
                .map_or(passed, |further| passed + further + 1)
        })
    }
}

/// Read the route of `args` to `target` for a dial that nobody is there to answer.
///
/// `-o` options do not reach a jump host: OpenSSH starts a second `ssh` for it and hands over
/// only `-F`. So a route with one is given a file in `dir` that says the same to every host and
/// then includes the person's own settings; the first value wins, and each host is read back.
pub(super) async fn unattended(args: &[String], target: &str, dir: &Path) -> Result<Unattended> {
    let here = AgentsHere::read();
    tokio::time::timeout(PREFLIGHT_LIMIT, read_unattended(args, target, dir, &here))
        .await
        .context("Crew SSH configuration preflight timed out")?
}

async fn read_unattended(
    args: &[String],
    target: &str,
    dir: &Path,
    here: &AgentsHere,
) -> Result<Unattended> {
    let read = |options: &[String], run_in: Option<PathBuf>| {
        let mut args = options.to_vec();
        args.push(target.to_owned());
        async move { inspect_route(&args, target, run_in.as_deref()).await }
    };
    let mut told: Vec<(&str, &str)> = UNATTENDED.to_vec();
    let mut options = with_options(args, &told);
    let mut hops = read(&options, None).await?;
    if hops.iter().any(|hop| hop.agent_asks(here)) {
        told.push(("IdentityAgent", "none"));
        options = with_options(args, &told);
    }
    let needs_sign_in = hops.iter().any(Hop::key_wants_a_touch);
    let mut run_in = None;
    if hops.len() > 1 {
        run_in = config_for_every_hop(dir, &mut options, &told)?;
        hops = read(&options, run_in.clone()).await?;
    }
    if !needs_sign_in {
        if let Some(hop) = hops.iter().find(|hop| !hop.batch_mode) {
            return Err(policy_refused(anyhow::anyhow!(
                "Crew SSH host {} could ask a question in the background (BatchMode is not yes there)",
                hop.hostname
            )));
        }
    }
    Ok(Unattended {
        args: options,
        run_in,
        hops,
        needs_sign_in,
    })
}

/// `args` with `told` as options of the first `ssh`. Where the option is given twice, the first
/// counts, so they come first.
fn with_options(args: &[String], told: &[(&str, &str)]) -> Vec<String> {
    let mut options: Vec<String> = told
        .iter()
        .flat_map(|(name, value)| ["-o".into(), format!("{name}={value}")])
        .collect();
    options.extend_from_slice(args);
    options
}

/// Give `options` a settings file in `dir` that tells every host on the route `told`.
///
/// OpenSSH puts the file's path unquoted into the command line of a jump host's `ssh`. One that
/// would not come through (see [`shell_atom`]), such as `C:/Users/First Last/…`, is given by its
/// name alone. The answer is then the folder the first `ssh` has to run in; the others inherit it.
fn config_for_every_hop(
    dir: &Path,
    options: &mut Vec<String>,
    told: &[(&str, &str)],
) -> Result<Option<PathBuf>> {
    let at = options.iter().position(|option| option == "-F");
    let person = at.and_then(|at| options.get(at + 1)).cloned();
    let name = if told.len() > UNATTENDED.len() {
        "unattended-ssh-no-agent.conf"
    } else {
        "unattended-ssh.conf"
    };
    let file = dir.join(name);
    let path = native_path(&file);
    let (path, run_in) = if shell_atom(&path) {
        (path, None)
    } else {
        (name.to_owned(), Some(dir.to_owned()))
    };
    let mut text =
        String::from("# Written by Biorouter for the times it connects with nobody here to ask.\n");
    for (name, value) in told {
        text.push_str(&format!("{name} {value}\n"));
    }
    for include in match &person {
        // The development profile's file is all its `ssh` reads.
        Some(file) => vec![file.replace('\\', "/")],
        None => vec!["~/.ssh/config".into(), system_config()],
    } {
        ensure!(
            !include.contains(['"', '\n']),
            "Crew SSH configuration path contains unsupported characters"
        );
        text.push_str(&format!("Include \"{include}\"\n"));
    }
    if std::fs::read_to_string(&file).ok().as_deref() != Some(&text) {
        super::stay_connected::replace_file(&file, text.as_bytes())?;
    }
    match at {
        Some(at) => options[at + 1] = path,
        None => options.splice(0..0, ["-F".into(), path]).for_each(drop),
    }
    Ok(run_in)
}

/// `path` as OpenSSH takes it on every system.
fn native_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        path.trim_start_matches(r"\\?\").replace('\\', "/")
    } else {
        path.into_owned()
    }
}

/// The settings file for all accounts, which OpenSSH does not read by itself once it is given
/// `-F`. A file that does not exist is no error.
fn system_config() -> String {
    if cfg!(windows) {
        let data = std::env::var_os("ProgramData")
            .map_or_else(|| PathBuf::from("C:/ProgramData"), PathBuf::from);
        native_path(&data.join("ssh/ssh_config"))
    } else {
        "/etc/ssh/ssh_config".into()
    }
}

/// The hosts on the route, in the order they are reached, each checked on the way. `ssh` runs
/// in the folder `run_in`, if there is one, as the dial will.
async fn inspect_route(args: &[String], target: &str, run_in: Option<&Path>) -> Result<Vec<Hop>> {
    let config = args
        .windows(2)
        .find(|pair| pair[0] == "-F")
        .map(|pair| pair[1].clone());
    let mut invocation = args.to_vec();
    let mut host = target.to_string();
    let mut seen = HashSet::new();
    // Whether the destination is this machine: a jump host is then never needed (W2-DMN-2).
    let mut destination_here = false;
    // The settings are read from the destination outward.
    let mut hops = VecDeque::new();
    for depth in 0..16 {
        // Crew constructs separate option arguments, never bundled flags. Older
        // clients have only -f and do not report ForkAfterAuthentication in -G.
        if invocation.iter().any(|arg| arg == "-f") {
            return Err(policy_refused(anyhow::anyhow!(
                "Crew SSH cannot fork after authentication"
            )));
        }
        let settings = resolve(&invocation, run_in)
            .await
            .with_context(|| format!("Cannot inspect Crew SSH host {host}"))?;
        if depth == 0 {
            destination_here = settings.get("hostname").is_some_and(|name| {
                name.eq_ignore_ascii_case("localhost")
                    || name
                        .trim_start_matches('[')
                        .trim_end_matches(']')
                        .parse()
                        .is_ok_and(super::local_host::is_this_machine_address)
            });
        }
        if let Err(error) = validate(&settings, &host, depth > 0) {
            if depth > 0 && destination_here {
                return Err(policy_refused(anyhow::anyhow!(
                    "{error} This computer is the workspace's server, so it needs no jump host: join with --ssh-target localhost, or remove the jump host in Connection settings."
                )));
            }
            return Err(policy_refused(error));
        }
        hops.push_front(Hop::read(&settings));
        let Some(jump) = settings
            .get("proxyjump")
            .filter(|value| value.as_str() != "none")
        else {
            return Ok(hops.into());
        };
        if !seen.insert((host.clone(), jump.clone())) {
            return Err(policy_refused(anyhow::anyhow!(
                "Crew SSH jump route contains a cycle at {host}"
            )));
        }
        if config.as_deref().is_some_and(|path| !shell_atom(path)) {
            return Err(policy_refused(anyhow::anyhow!(
                "Crew SSH jump configuration path contains shell-sensitive characters; use a profile path containing only letters, digits, /, :, _, - and ."
            )));
        }
        let (next, next_host) = jump_invocation(jump, &settings, config.as_deref())?;
        invocation = next;
        host = next_host;
    }
    Err(policy_refused(anyhow::anyhow!(
        "Crew SSH jump route exceeds sixteen hosts"
    )))
}

async fn resolve(args: &[String], run_in: Option<&Path>) -> Result<Settings> {
    let mut command = tokio::process::Command::new("ssh");
    command
        .arg("-G")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    crate::subprocess::prepare_agent_child_command(&mut command);
    if let Some(dir) = run_in {
        command.current_dir(dir);
    }
    let mut child = command.spawn()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .context("SSH configuration output unavailable")?
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() <= 1_048_576,
        "SSH configuration output exceeds one MiB"
    );
    ensure!(
        child.wait().await?.success(),
        "ssh -G refused the native configuration; inspect it with your SSH administrator"
    );
    let text = String::from_utf8(bytes).context("SSH configuration output is not UTF-8")?;
    let mut settings = Settings::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(' ') {
            // Only scalar fields are interpreted; arrays and paths are never reconstructed.
            // The key files are the one field given once for each value, kept one to a line.
            settings
                .entry(key.to_string())
                .and_modify(|first| {
                    if key == "identityfile" {
                        first.push('\n');
                        first.push_str(value.trim());
                    }
                })
                .or_insert_with(|| value.trim().to_string());
        }
    }
    Ok(settings)
}

fn validate(settings: &Settings, host: &str, jump: bool) -> Result<()> {
    // W2-DMN-2: a jump hop is named as one, so the person knows the host is not the server
    // they typed but a hop on the route to it (often the invitation's).
    let named = if jump {
        format!("{host} (the jump host on this connection's route)")
    } else {
        host.to_owned()
    };
    let host = named.as_str();
    for (field, permitted, setting) in [
        (
            "stricthostkeychecking",
            &["yes", "true"][..],
            "StrictHostKeyChecking yes",
        ),
        ("forwardagent", &["no", "false"][..], "ForwardAgent no"),
        ("forwardx11", &["no", "false"][..], "ForwardX11 no"),
        (
            "permitlocalcommand",
            &["no", "false"][..],
            "PermitLocalCommand no",
        ),
        (
            "clearallforwardings",
            &["yes", "true"][..],
            "ClearAllForwardings yes",
        ),
        (
            "nohostauthenticationforlocalhost",
            &["no", "false"][..],
            "NoHostAuthenticationForLocalhost no",
        ),
        ("tunnel", &["no", "false"][..], "Tunnel no"),
    ] {
        ensure!(
            settings
                .get(field)
                .is_some_and(|value| permitted.contains(&value.as_str())),
            "Crew SSH host {host} requires {setting}; put this in its matching Host stanza before broader defaults"
        );
    }
    ensure!(
        settings
            .get("forkafterauthentication")
            .is_none_or(|value| matches!(value.as_str(), "no" | "false")),
        "Crew SSH host {host} requires ForkAfterAuthentication no; background authentication is not admitted"
    );
    ensure!(
        settings.get("proxycommand").is_none_or(|v| v == "none"),
        "Crew SSH host {host} uses a custom ProxyCommand; use native ProxyJump so every SSH hop can be checked"
    );
    ensure!(
        settings
            .get("gssapidelegatecredentials")
            .is_none_or(|value| matches!(value.as_str(), "no" | "false")),
        "Crew SSH host {host} requires GSSAPIDelegateCredentials no; delegated credentials are not admitted"
    );
    if jump {
        for (field, permitted, setting) in [
            ("controlmaster", &["no", "false"][..], "ControlMaster no"),
            (
                "controlpersist",
                &["no", "false", "0"][..],
                "ControlPersist no",
            ),
        ] {
            ensure!(
                settings
                    .get(field)
                    .is_some_and(|value| permitted.contains(&value.as_str())),
                "Crew SSH jump host {host} requires {setting}; inherited multiplexed masters are not admitted"
            );
        }
        ensure!(
            settings.get("controlpath").is_none_or(|v| v == "none"),
            "Crew SSH jump host {host} requires ControlPath none; an unrelated master could bypass host authentication"
        );
    }
    Ok(())
}

fn shell_atom(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/:_.-".contains(&b))
}

fn jump_invocation(
    route: &str,
    destination: &Settings,
    config: Option<&str>,
) -> Result<(Vec<String>, String)> {
    let (remaining, last) = route
        .rsplit_once(',')
        .map_or((None, route), |(rest, last)| (Some(rest), last));
    ensure!(
        route
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/@:_.-,[]".contains(&b)),
        "Crew SSH ProxyJump contains unsupported shell-sensitive syntax; use literal SSH host aliases"
    );
    let (user, host, port) = jump_authority(last)?;
    let mut args = Vec::new();
    if let Some(user) = user {
        args.extend(["-l".into(), user]);
    }
    if let Some(port) = port {
        args.extend(["-p".into(), port.to_string()]);
    }
    if let Some(rest) = remaining {
        args.extend(["-J".into(), rest.into()]);
    }
    if let Some(path) = config {
        args.extend(["-F".into(), path.into()]);
    }
    let hostname = destination
        .get("hostname")
        .context("SSH resolved hostname missing")?;
    ensure!(
        shell_atom(hostname) && !hostname.starts_with('-'),
        "Crew SSH resolved hostname contains unsupported shell-sensitive characters"
    );
    let port: u16 = destination
        .get("port")
        .context("SSH resolved port missing")?
        .parse()?;
    ensure!(port > 0, "SSH resolved port must be positive");
    args.extend(["-W".into(), format!("[{hostname}]:{port}"), host.clone()]);
    Ok((args, host))
}

fn jump_authority(value: &str) -> Result<(Option<String>, String, Option<u16>)> {
    let authority = value.strip_prefix("ssh://").unwrap_or(value);
    let (user, address) = match authority.split_once('@') {
        Some((user, address)) => {
            ensure!(
                !user.is_empty()
                    && user
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
                "Crew SSH jump username contains unsupported syntax"
            );
            (Some(user.to_string()), address)
        }
        None => (None, authority),
    };
    let (host, port) = if let Some(bracketed) = address.strip_prefix('[') {
        let (host, suffix) = bracketed
            .split_once(']')
            .context("Unclosed SSH jump host bracket")?;
        let port = if suffix.is_empty() {
            None
        } else {
            Some(
                suffix
                    .strip_prefix(':')
                    .context("Invalid SSH jump host suffix")?,
            )
        };
        (host, port)
    } else {
        address
            .split_once(':')
            .map_or((address, None), |(host, port)| (host, Some(port)))
    };
    // OpenSSH's diagnostic dump brackets numeric IPv4 as well as IPv6.
    // Preserve aliases verbatim rather than applying URL host normalization.
    ensure!(
        !host.is_empty()
            && !host.starts_with('-')
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":_.-".contains(&b)),
        "Crew SSH jump host contains unsupported syntax"
    );
    let port = port
        .map(|port| -> Result<u16> {
            ensure!(
                !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()),
                "Invalid SSH jump port"
            );
            let port: u16 = port.parse()?;
            ensure!(port > 0, "SSH jump port must be positive");
            Ok(port)
        })
        .transpose()?;
    Ok((user, host.to_string(), port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    #[cfg(windows)]
    fn shell_config_path(path: &std::path::Path) -> String {
        let raw = path.display().to_string();
        let verbatim_drive = raw.strip_prefix("\\\\?\\").is_some_and(|path| {
            path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && path.as_bytes().get(1) == Some(&b':')
                && path.as_bytes().get(2) == Some(&b'\\')
        });
        if raw.starts_with("\\\\") && !verbatim_drive {
            return raw;
        }
        let mut path = raw.replace('\\', "/");
        if let Some(stripped) = path.strip_prefix("//?/").filter(|path| {
            path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && path.as_bytes().get(1) == Some(&b':')
                && path.as_bytes().get(2) == Some(&b'/')
        }) {
            path = stripped.to_string();
        }
        path
    }

    #[cfg(not(windows))]
    fn shell_config_path(path: &std::path::Path) -> String {
        path.display().to_string()
    }

    fn fixture_tempdir() -> tempfile::TempDir {
        let base = std::env::var_os("RUNNER_TEMP")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        tempfile::tempdir_in(base).unwrap()
    }

    fn config_argument(path: &Path) -> String {
        let path = shell_config_path(path);
        assert!(
            shell_atom(&path),
            "fixture SSH config path is not admitted: {path:?}"
        );
        path
    }

    fn policy_config(root: &std::path::Path, weak_gate: bool, cycle: bool) -> PathBuf {
        let config = root.join("ssh_config");
        let gate_jump = if cycle { "gate-b" } else { "none" };
        let gate_b_jump = if cycle { "gate-a" } else { "none" };
        let gate_a_forward = if weak_gate { "yes" } else { "no" };
        fs::write(
            &config,
            format!(
                "Host target\n  HostName 127.0.0.1\n  Port 2224\n  ProxyJump gate-a,gate-b\nHost gate-a\n  HostName 127.0.0.1\n  Port 2222\n  ForwardAgent {1}\n  ProxyJump {2}\nHost gate-b\n  HostName 127.0.0.1\n  Port 2223\n  ProxyJump {3}\nHost *\n  User test\n  BatchMode yes\n  IdentitiesOnly yes\n  IdentityAgent none\n  StrictHostKeyChecking yes\n  UserKnownHostsFile {0}/known_hosts\n  ForwardAgent no\n  ForwardX11 no\n  PermitLocalCommand no\n  ClearAllForwardings yes\n  NoHostAuthenticationForLocalhost no\n  Tunnel no\n  ForkAfterAuthentication no\n  GSSAPIDelegateCredentials no\n  ControlMaster no\n  ControlPersist no\n  ControlPath none\n",
                shell_config_path(root), gate_a_forward, gate_jump, gate_b_jump
            ),
        )
        .unwrap();
        config
    }

    #[test]
    fn jump_invocation_preserves_remaining_jump_and_uses_resolved_destination() {
        let mut destination = Settings::new();
        destination.insert("hostname".into(), "127.0.0.1".into());
        destination.insert("port".into(), "2223".into());
        let (args, host) = jump_invocation(
            "gate-a,gate-b",
            &destination,
            Some("/tmp/profile-ssh_config"),
        )
        .unwrap();
        assert_eq!(
            args,
            vec![
                "-J",
                "gate-a",
                "-F",
                "/tmp/profile-ssh_config",
                "-W",
                "[127.0.0.1]:2223",
                "gate-b"
            ]
        );
        assert_eq!(host, "gate-b");
    }

    #[test]
    fn jump_invocation_rejects_shell_sensitive_route_and_destination() {
        let mut destination = Settings::new();
        destination.insert("hostname".into(), "127.0.0.1".into());
        destination.insert("port".into(), "2223".into());
        let err = jump_invocation("gate-a;touch /tmp/pwned", &destination, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unsupported shell-sensitive"), "{err}");
        destination.insert("hostname".into(), "$(touch /tmp/pwned)".into());
        let err = jump_invocation("gate-b", &destination, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unsupported shell-sensitive"), "{err}");
    }

    #[test]
    fn jump_authority_preserves_open_ssh_dump_hosts_and_ports() {
        assert_eq!(
            jump_authority("alice@[127.0.0.1]:2201").unwrap(),
            (Some("alice".into()), "127.0.0.1".into(), Some(2201))
        );
        assert_eq!(
            jump_authority("ssh://bob@[2001:0db8:0:0:0:0:0:1]:2202").unwrap(),
            (
                Some("bob".into()),
                "2001:0db8:0:0:0:0:0:1".into(),
                Some(2202)
            )
        );
        assert_eq!(
            jump_authority("CasePreserved-Alias").unwrap(),
            (None, "CasePreserved-Alias".into(), None)
        );
        let mut destination = Settings::new();
        destination.insert("hostname".into(), "target.example".into());
        destination.insert("port".into(), "22".into());
        let (args, _) =
            jump_invocation("alice@[2001:0db8:0:0:0:0:0:1]:2202", &destination, None).unwrap();
        assert_eq!(
            args,
            vec![
                "-l",
                "alice",
                "-p",
                "2202",
                "-W",
                "[target.example]:22",
                "2001:0db8:0:0:0:0:0:1"
            ]
        );
    }

    fn safe_validation_settings() -> Settings {
        [
            ("stricthostkeychecking", "yes"),
            ("forwardagent", "no"),
            ("forwardx11", "no"),
            ("permitlocalcommand", "no"),
            ("clearallforwardings", "yes"),
            ("nohostauthenticationforlocalhost", "no"),
            ("tunnel", "no"),
            ("proxycommand", "none"),
            ("gssapidelegatecredentials", "no"),
            ("controlmaster", "no"),
            ("controlpersist", "no"),
            ("controlpath", "none"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect()
    }

    #[test]
    fn validation_accepts_legacy_dump_without_optional_fork_field() {
        let settings = safe_validation_settings();
        validate(&settings, "legacy-gate", true).unwrap();
    }

    #[test]
    fn validation_rejects_reported_fork_after_authentication_yes() {
        let mut settings = safe_validation_settings();
        settings.insert("forkafterauthentication".into(), "yes".into());
        let error = validate(&settings, "unsafe-gate", true).unwrap_err();
        assert!(error.to_string().contains("ForkAfterAuthentication no"));
    }

    #[test]
    fn shell_atom_rejects_raw_backslashes_and_spaces() {
        assert!(!shell_atom(r"C:\Users\runner\profile"));
        assert!(!shell_atom("/tmp/profile with space"));
    }

    #[cfg(windows)]
    #[test]
    fn shell_config_path_normalizes_verbatim_drive_fixture() {
        let normalized = shell_config_path(std::path::Path::new(
            r"\\?\C:\Users\runner\profile-ssh_config",
        ));
        assert_eq!(normalized, "C:/Users/runner/profile-ssh_config");
        assert!(shell_atom(&normalized));
        let unc = shell_config_path(std::path::Path::new(r"\\server\share\profile-ssh_config"));
        assert_eq!(unc, r"\\server\share\profile-ssh_config");
        assert!(!shell_atom(&unc));
        let verbatim_unc = shell_config_path(std::path::Path::new(
            r"\\?\UNC\server\share\profile-ssh_config",
        ));
        assert_eq!(verbatim_unc, r"\\?\UNC\server\share\profile-ssh_config");
        assert!(!shell_atom(&verbatim_unc));
    }

    #[tokio::test]
    async fn native_preflight_accepts_safe_two_hop_config() {
        let root = fixture_tempdir();
        fs::write(root.path().join("known_hosts"), "").unwrap();
        let config = policy_config(root.path(), false, false);
        preflight(
            &["-F".into(), config_argument(&config), "target".into()],
            "target",
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn native_preflight_accepts_direct_route_without_optional_fork_field() {
        let root = fixture_tempdir();
        fs::write(root.path().join("known_hosts"), "").unwrap();
        let config = policy_config(root.path(), false, false);
        let mut text = fs::read_to_string(&config).unwrap();
        text = text.replace("  ProxyJump gate-a,gate-b\n", "");
        text = text.replace("  ForkAfterAuthentication no\n", "");
        fs::write(&config, text).unwrap();
        preflight(
            &["-F".into(), config_argument(&config), "target".into()],
            "target",
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn native_preflight_rejects_weak_implicit_jump_before_connecting() {
        let root = fixture_tempdir();
        fs::write(root.path().join("known_hosts"), "").unwrap();
        let config = policy_config(root.path(), true, false);
        let err = preflight(
            &["-F".into(), config_argument(&config), "target".into()],
            "target",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("ForwardAgent no"), "{err}");
        // W2-DMN-2: the refusal names the hop as a jump host, and, since the destination is
        // this machine, says no jump host is needed.
        assert!(
            err.contains("Crew SSH host gate-a (the jump host on this connection's route) requires ForwardAgent no"),
            "{err}"
        );
        assert!(err.contains("--ssh-target localhost"), "{err}");

        // A destination elsewhere keeps its jump host: no such advice.
        let text = fs::read_to_string(&config).unwrap().replacen(
            "Host target\n  HostName 127.0.0.1",
            "Host target\n  HostName 192.0.2.10",
            1,
        );
        fs::write(&config, text).unwrap();
        let err = preflight(
            &["-F".into(), config_argument(&config), "target".into()],
            "target",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("the jump host on this connection's route"),
            "{err}"
        );
        assert!(!err.contains("--ssh-target localhost"), "{err}");
    }

    /// `policy_config` from a person who lets `ssh` ask and says little, with `extra` for `host`.
    fn asking_config(root: &Path, host: &str, extra: &str) -> PathBuf {
        let config = policy_config(root, false, false);
        let text = fs::read_to_string(&config)
            .unwrap()
            .replace("  BatchMode yes\n", "  BatchMode no\n  LogLevel QUIET\n")
            .replace("  IdentityAgent none\n", "")
            .replace(
                &format!("Host {host}\n"),
                &format!("Host {host}\n  {extra}\n"),
            );
        fs::write(&config, text).unwrap();
        fs::write(root.join("known_hosts"), "").unwrap();
        config
    }

    fn argument_after(args: &[String], option: &str) -> Option<String> {
        let at = args.iter().position(|arg| arg == option)?;
        args.get(at + 1).cloned()
    }

    /// A computer whose settings name no agent, but for `auth_sock`.
    fn agents(auth_sock: Option<&str>) -> AgentsHere {
        AgentsHere {
            auth_sock: auth_sock.map(str::to_owned),
            pipe_asks: |_| false,
        }
    }

    #[tokio::test]
    async fn every_jump_host_gets_the_unattended_options() {
        let root = fixture_tempdir();
        let config = asking_config(root.path(), "gate-a", "ConnectTimeout 600");
        let person = config_argument(&config);
        let route = read_unattended(
            &["-F".into(), person.clone()],
            "target",
            root.path(),
            &agents(Some("/tmp/agent.sock")),
        )
        .await
        .unwrap();
        // In the order they are reached.
        let ports: Vec<u16> = route.hops.iter().map(|hop| hop.port).collect();
        assert_eq!(ports, [2222, 2223, 2224]);
        assert!(!route.needs_sign_in);
        // What each host's own `ssh` reads, given only the `-F` that reaches it.
        let file = argument_after(&route.args, "-F").unwrap();
        assert_ne!(file, person);
        assert_eq!(route.run_in, None);
        for host in ["gate-a", "gate-b", "target"] {
            let settings = resolve(&["-F".into(), file.clone(), host.into()], None)
                .await
                .unwrap();
            for (name, value) in [
                ("batchmode", "yes"),
                ("connecttimeout", "30"),
                ("loglevel", "VERBOSE"),
                // The person's own settings still hold.
                ("user", "test"),
                // How `ssh -G` prints `yes` for this one.
                ("stricthostkeychecking", "true"),
            ] {
                assert_eq!(settings.get(name).unwrap(), value, "{host} {name}");
            }
            assert!(!settings.contains_key("identityagent"), "{host}");
        }
    }

    /// `ssh` puts the path of its settings file into a command line for the jump host's `ssh`,
    /// where a space ends it. Many Windows accounts are `C:\Users\First Last`.
    #[tokio::test]
    async fn a_space_in_the_settings_folder_does_not_keep_a_jump_host_from_them() {
        let root = fixture_tempdir();
        let config = asking_config(root.path(), "gate-a", "ConnectTimeout 600");
        let spaced = root.path().join("First Last");
        fs::create_dir(&spaced).unwrap();
        let args = ["-F".into(), config_argument(&config)];
        let route = read_unattended(&args, "target", &spaced, &agents(None))
            .await
            .unwrap();
        assert!(!route.needs_sign_in, "no sign-in would make a difference");
        assert_eq!(route.hops.len(), 3);
        let file = argument_after(&route.args, "-F").unwrap();
        assert!(shell_atom(&file), "{file}");
        for host in ["gate-a", "gate-b", "target"] {
            let args = ["-F".into(), file.clone(), host.into()];
            let settings = resolve(&args, route.run_in.as_deref()).await.unwrap();
            assert_eq!(settings.get("batchmode").unwrap(), "yes", "{host}");
            assert_eq!(settings.get("user").unwrap(), "test", "{host}");
        }
    }

    #[tokio::test]
    async fn a_known_prompting_agent_is_not_asked() {
        let known =
            "IdentityAgent \"~/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock\"";
        let gpg = "/home/crew/.gnupg/S.gpg-agent.ssh";
        // Named for a jump host only, and by this process's own environment.
        for (extra, auth_sock) in [
            (known, None),
            ("Compression no", Some(gpg)),
            ("IdentityAgent SSH_AUTH_SOCK", Some(gpg)),
        ] {
            let root = fixture_tempdir();
            let config = asking_config(root.path(), "gate-a", extra);
            let args = ["-F".into(), config_argument(&config)];
            let route = read_unattended(&args, "target", root.path(), &agents(auth_sock))
                .await
                .unwrap();
            let file = argument_after(&route.args, "-F").unwrap();
            for host in ["gate-a", "gate-b", "target"] {
                let settings = resolve(&["-F".into(), file.clone(), host.into()], None)
                    .await
                    .unwrap();
                assert_eq!(settings.get("identityagent").unwrap(), "none", "{host}");
            }
            assert!(route.args.contains(&"IdentityAgent=none".to_owned()));
        }
        // Any other agent may hold the key that works, and is left alone.
        let root = fixture_tempdir();
        let config = asking_config(root.path(), "gate-a", "Compression no");
        let args = ["-F".into(), config_argument(&config)];
        let sock = agents(Some("/tmp/agent.sock"));
        let route = read_unattended(&args, "target", root.path(), &sock)
            .await
            .unwrap();
        assert!(!route.args.contains(&"IdentityAgent=none".to_owned()));
    }

    /// Windows gives every agent the same address, so what answers there decides, and not only
    /// where the person named an agent.
    #[tokio::test]
    async fn what_answers_as_the_windows_agent_is_asked_only_if_it_asks_nobody() {
        let named = format!("IdentityAgent {}", WINDOWS_AGENT.replace('\\', "/"));
        for (extra, auth_sock) in [
            ("Compression no", Some(WINDOWS_AGENT)),
            (named.as_str(), None),
        ] {
            for asks in [true, false] {
                let root = fixture_tempdir();
                let config = asking_config(root.path(), "gate-a", extra);
                let args = ["-F".into(), config_argument(&config)];
                let here = AgentsHere {
                    pipe_asks: if asks {
                        |pipe| pipe == WINDOWS_AGENT
                    } else {
                        |_| false
                    },
                    ..agents(auth_sock)
                };
                let route = read_unattended(&args, "target", root.path(), &here)
                    .await
                    .unwrap();
                assert_eq!(
                    route.args.contains(&"IdentityAgent=none".to_owned()),
                    asks,
                    "{extra}"
                );
            }
        }
    }

    /// Only a program in session 0 is known to ask nobody.
    #[test]
    fn an_agent_outside_the_service_session_may_ask() {
        use std::io::{Error, ErrorKind};
        assert!(!session_asks(Ok(0)));
        assert!(session_asks(Ok(1)));
        // Busy, or not to be opened by this account.
        assert!(session_asks(Err(Error::other("busy"))));
        assert!(session_asks(Err(ErrorKind::PermissionDenied.into())));
        assert!(!session_asks(Err(ErrorKind::NotFound.into())));
    }

    /// The other half of the rule above, against a real pipe that this process serves.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_named_pipe_tells_the_session_of_the_program_that_serves_it() {
        use std::os::windows::io::AsRawHandle;
        use tokio::net::windows::named_pipe::ServerOptions;
        use windows_sys::Win32::System::Pipes::GetNamedPipeClientSessionId;

        let name = format!(r"\\.\pipe\biorouter-crew-agent-{}", std::process::id());
        let missing = pipe_session(&name).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
        assert!(!pipe_asks(&name));

        // What Windows says of this process as a client is what it has to say of it as a server.
        let first = ServerOptions::new().create(&name).unwrap();
        let client = std::fs::OpenOptions::new().read(true).open(&name).unwrap();
        let mut ours = u32::MAX;
        // SAFETY: `first` is open here, and `ours` is a valid place for the answer.
        let told = unsafe { GetNamedPipeClientSessionId(first.as_raw_handle(), &mut ours) };
        assert_ne!(told, 0);
        // The one place is taken, so nothing can be told, and that may ask.
        assert!(pipe_asks(&name));
        let _second = ServerOptions::new().create(&name).unwrap();
        assert_eq!(pipe_session(&name).unwrap(), ours);
        drop(client);
        let _third = ServerOptions::new().create(&name).unwrap();
        assert_eq!(pipe_asks(&name), ours != 0);
    }

    #[tokio::test]
    async fn a_touch_key_is_never_dialled_unattended() {
        let root = fixture_tempdir();
        let key = root.path().join("id_touch");
        let extra = format!("IdentityFile {}", shell_config_path(&key));
        let config = asking_config(root.path(), "gate-b", &extra);
        let args = ["-F".into(), config_argument(&config)];
        let here = agents(None);
        let read = || read_unattended(&args, "target", root.path(), &here);
        fs::write(&key, "private").unwrap();
        fs::write(root.path().join("id_touch.pub"), "ssh-ed25519 AAAA test").unwrap();
        assert!(!read().await.unwrap().needs_sign_in);
        fs::write(
            root.path().join("id_touch.pub"),
            "sk-ssh-ed25519@openssh.com AAAA test",
        )
        .unwrap();
        assert!(read().await.unwrap().needs_sign_in);
        // Named in the settings and not there: OpenSSH passes over it.
        fs::remove_file(&key).unwrap();
        assert!(!read().await.unwrap().needs_sign_in);
    }

    #[test]
    fn a_later_host_shows_the_earlier_ones_were_passed() {
        let hop = |hostname: &str| Hop {
            hostname: hostname.into(),
            port: 22,
            user: "test".into(),
            keys: Vec::new(),
            agent: None,
            batch_mode: true,
        };
        let route = Unattended {
            args: Vec::new(),
            run_in: None,
            hops: vec![hop("gate"), hop("gate"), hop("hpc")],
            needs_sign_in: false,
        };
        let line = |host: &str| SignedIn {
            host: host.into(),
            address: None,
        };
        assert_eq!(route.passed(&[]), 0);
        assert_eq!(route.passed(&[line("GATE")]), 1);
        assert_eq!(route.passed(&[line("gate"), line("gate")]), 2);
        assert_eq!(route.passed(&[line("elsewhere")]), 0);
        // The gates were passed over a sign-in the person keeps open.
        assert_eq!(route.passed(&[line("hpc")]), 3);
    }

    #[tokio::test]
    async fn a_login_is_its_server_account_and_keys() {
        let read = |extra: &'static str| async move {
            let root = fixture_tempdir();
            let config = asking_config(root.path(), "target", extra);
            let args = ["-F".into(), config_argument(&config)];
            let route = read_unattended(&args, "target", root.path(), &agents(None))
                .await
                .unwrap();
            let last = route.hops.last().unwrap();
            (last.server(), last.login())
        };
        let (server, login) = read("Compression no").await;
        assert_eq!(
            read("Compression yes").await,
            (server.clone(), login.clone())
        );
        for changed in ["User other", "IdentityFile /tmp/other"] {
            let other = read(changed).await;
            assert_eq!(other.0, server, "{changed}");
            assert_ne!(other.1, login, "{changed}");
        }
        assert!(!format!("{server}{login}").contains("127.0.0.1"));
    }

    #[tokio::test]
    async fn native_preflight_rejects_jump_cycle() {
        let root = fixture_tempdir();
        fs::write(root.path().join("known_hosts"), "").unwrap();
        let config = policy_config(root.path(), false, true);
        let err = preflight(
            &["-F".into(), config_argument(&config), "target".into()],
            "target",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("cycle") || err.contains("exceeds sixteen"),
            "{err}"
        );
    }
}
