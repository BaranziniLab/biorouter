//! Finding the vendor CLIs, and deciding whether they are usable.
//!
//! Three separate questions, deliberately kept apart because they have very
//! different costs and very different answers:
//!
//! | question | cost | who asks |
//! |---|---|---|
//! | where is the binary? | a few `stat` calls | [`resolve_binary`], called from `from_env` |
//! | which version is it? | one process spawn | [`probe`], called from routes/CLI |
//! | is the user signed in, and to what? | one process spawn or one file read | [`probe`] |
//!
//! ⚠ The split is load-bearing. `GET /config/providers` constructs **every**
//! configured provider under a 3-second timeout in order to sample its tier and
//! affiliation, so a `from_env` that spawned `claude auth status` would slow —
//! or time out — the whole settings page. `from_env` therefore only resolves a
//! path; nothing in this module's spawning half may be reached from it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::search_path::SearchPaths;

/// How long a probe may take before we call the CLI unhealthy. Generous, because
/// a cold `claude` start was measured at ~3.5s on a warm dev machine and the
/// first run after an update can be slower.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Which vendor CLI. Kept as an enum rather than a string so the match arms that
/// differ (and there are several — the auth probe especially) cannot silently
/// fall through for a new variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodingAgentKind {
    ClaudeCode,
    Codex,
}

impl CodingAgentKind {
    /// The provider id, which is also the `blocks_fallback_pricing` key.
    ///
    /// ⚠ These exact strings matter beyond naming. `pricing.rs`'s
    /// `blocks_fallback_pricing` still lists `claude_code` and `codex` —
    /// deliberately kept when the old modules were deleted, because stored usage
    /// rows carry the provider name and `canonical_model_pricing` would otherwise
    /// invent a per-token catalogue price for a run that billed a subscription.
    /// Registering under any other id silently re-opens that bug.
    pub const fn provider_id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
        }
    }

    /// The user-facing name.
    ///
    /// ⚠ **A known deviation from Anthropic's branding guidelines, made
    /// deliberately.** Those guidelines (Agent SDK overview, "Branding
    /// guidelines") permit "Claude Agent", "Claude", or "<product> Powered by
    /// Claude", and list "Claude Code" and "Claude Code Agent" as *not permitted*
    /// for a third-party product label. This shipped as "Claude Agent" first for
    /// exactly that reason and was changed to "Claude Code" on the maintainer's
    /// instruction, because it is what users of this tool actually call it and the
    /// indirection cost them more than the guideline saves.
    ///
    /// Recorded here rather than argued again: whoever revisits this should know
    /// it was a decision and not an oversight, and that reverting it is a
    /// one-line change plus the tests that name the string.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    /// Default executable name, and the default of the provider's one config key.
    pub const fn default_command(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
        }
    }

    /// The kind whose provider id is `name`, or `None` for every other provider.
    ///
    /// The inverse of [`Self::provider_id`], so code that sees every provider the
    /// daemon serves — `check_provider_configured` — can ask "is this one of the
    /// coding agents?" without keeping a second list of their ids.
    pub fn from_provider_id(name: &str) -> Option<Self> {
        Self::all()
            .into_iter()
            .find(|kind| kind.provider_id() == name)
    }

    /// The config key naming the executable.
    ///
    /// Each provider declares exactly one **required** key with a **default**.
    /// That shape is not cosmetic: `check_provider_configured` treats an empty
    /// `config_keys` list as requiring a `{name}_configured` marker that nothing
    /// in the tree ever writes, so a genuinely zero-key provider would report
    /// `is_configured: false` forever and never appear in the model picker.
    /// `llamacpp` solves it the same way with `LLAMACPP_PORT`.
    ///
    /// ⚠ **A saved key is necessary, not sufficient.** The key only NAMES a
    /// command, so `check_provider_configured` also requires that command to
    /// resolve ([`resolve_configured`]). Before it did, `CODEX_COMMAND` pointed at
    /// a path that did not exist left the row reading "Not installed" and
    /// "Configured" side by side, and Codex selectable in the model picker —
    /// where the bind then failed in `from_env`.
    pub const fn command_config_key(self) -> &'static str {
        match self {
            Self::ClaudeCode => "CLAUDE_CODE_COMMAND",
            Self::Codex => "CODEX_COMMAND",
        }
    }

    /// The command that installs this CLI on this system, read from
    /// `system.rs`'s on-request spec (`biorouter::system::on_request_install`),
    /// the one list the desktop's install card, `biorouter doctor --fix` and the
    /// chat's install card read. It runs only after a person's click in a card
    /// that shows it; anywhere else it is shown, never run.
    ///
    /// ⚠ The Claude Code command is platform-dependent, because the vendor's
    /// script is a `curl | bash` pipeline and Windows has neither. A user who saw
    /// it there was handed a command that cannot run, for a CLI that installs
    /// perfectly well from npm, which is how `claude` came to be "not installed"
    /// on Windows machines whose owners had followed the instructions.
    pub fn install_hint(self) -> &'static str {
        crate::system::on_request_install_command(self.spec_name())
            .unwrap_or("see the vendor's install page")
    }

    /// The name `system.rs` knows this CLI by: `claude` or `codex`.
    pub const fn spec_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
        }
    }

    /// The command the **user** runs to sign in.
    ///
    /// BioRouter never performs this itself. Anthropic's terms are explicit that
    /// third-party developers may not "offer Claude.ai login or route requests
    /// through Free, Pro, or Max plan credentials on behalf of their users", and
    /// OpenAI's position on third-party ChatGPT-plan use could not be confirmed
    /// from a first-party source. Hosting the vendor's own command in a terminal
    /// the user drives keeps the credential entirely between the user and the
    /// vendor — BioRouter never sees, stores, brokers or proxies it.
    pub const fn login_command(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude auth login",
            Self::Codex => "codex login",
        }
    }

    /// One line saying the CLI cannot be found.
    ///
    /// The first sentence of [`super::unavailable_error`]'s not-installed
    /// message, and — on its own — the reason `GET /config/providers` serves for
    /// a row the user set up whose CLI is missing, which the model picker prints
    /// on the disabled row. One definition, so the picker and the error a turn
    /// would have raised cannot come to say different things.
    pub fn not_installed_summary(self) -> String {
        format!(
            "{} is not installed, or is not on a path Biorouter searches",
            self.display_name()
        )
    }

    pub const fn all() -> [Self; 2] {
        [Self::ClaudeCode, Self::Codex]
    }

    /// The arguments of the vendor's own updater, run by
    /// [`super::update::update_cli`] only after a person approved it.
    ///
    /// Both CLIs ship one (`codex update`, `claude update`) and both decide for
    /// themselves how they were installed (npm, Homebrew, the native installer).
    /// Biorouter never runs a package manager on their behalf.
    pub const fn update_args(self) -> &'static [&'static str] {
        &["update"]
    }

    /// The command a person types to update the CLI themselves, quoted in the
    /// hints and in the update action's failure sentence.
    pub const fn update_command(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude update",
            Self::Codex => "codex update",
        }
    }
}

/// What the vendor CLI's credential store says right now.
///
/// `SignedInWithApiKey` is a distinct state rather than an error: the CLI works,
/// but the run bills a metered API account instead of the subscription, which is
/// the entire thing this feature exists to avoid. The user is told, rather than
/// silently getting a bill.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum AuthState {
    /// The binary could not be found on PATH.
    NotInstalled,
    /// Found, but no credential — the user has not run the login command.
    SignedOut,
    /// Signed in on a subscription. This is the state the feature requires.
    SignedInSubscription {
        /// `"max"`, `"pro"`, … as the vendor reports it. Advisory only.
        plan: Option<String>,
        account: Option<String>,
    },
    /// Signed in, but with an API key, so usage is metered per token.
    SignedInWithApiKey,
    /// The probe ran but its output could not be understood. Carries the reason
    /// rather than collapsing to "signed out", because telling a user to log in
    /// when they already are is worse than admitting we do not know.
    Indeterminate { detail: String },
}

impl AuthState {
    /// True only for the subscription state. The gate the providers use.
    pub fn is_subscription(&self) -> bool {
        matches!(self, Self::SignedInSubscription { .. })
    }
}

/// One CLI's full situation, as the settings card renders it.
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentAvailability {
    pub kind: CodingAgentKind,
    pub provider_id: String,
    pub display_name: String,
    /// Absolute path we resolved, when we found one.
    pub path: Option<String>,
    /// Raw first line of `--version`.
    pub version: Option<String>,
    pub auth: AuthState,
    /// The command to run when `auth` says the user must act.
    pub login_command: String,
    pub install_hint: String,
}

impl AgentAvailability {
    /// Ready to serve a subscription-billed turn.
    pub fn is_ready(&self) -> bool {
        self.path.is_some() && self.auth.is_subscription()
    }
}

/// Resolve the executable for `kind`, honouring the provider's config key.
///
/// Cheap enough for `from_env`: a handful of `stat` calls, no spawning.
///
/// The augmented search path is why this exists rather than a bare
/// `Command::new("claude")`. `biorouterd` is launched by the Electron main
/// process with a `PATH` of essentially `<dir of biorouterd>:<inherited>`, and a
/// GUI app's inherited `PATH` on macOS excludes `/opt/homebrew/bin`,
/// `~/.local/bin` and every npm prefix — so the naive spawn reports "not
/// installed" on a machine where the user's terminal finds the binary instantly.
/// [`SearchPaths`] is the house answer to exactly that.
pub fn resolve_binary(kind: CodingAgentKind, configured: Option<&str>) -> Option<PathBuf> {
    let name = configured
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| kind.default_command());

    // An absolute or relative path the user pinned wins outright — this is the
    // escape hatch for toolchain managers `SearchPaths` does not know about
    // (nvm, volta, bun, asdf all install outside every directory it searches).
    let as_path = Path::new(name);
    let resolved = if as_path.components().count() > 1 {
        as_path.exists().then(|| as_path.to_path_buf())?
    } else {
        SearchPaths::builder().with_npm().resolve(name).ok()?
    };

    Some(through_cmd_shim(&resolved))
}

/// On Windows, resolve an npm `.cmd` shim to the native executable it wraps.
///
/// ⚠ **This is what makes the Claude Code provider work on Windows at all.**
///
/// An npm-installed CLI is not an `.exe` on `PATH` — it is a `.cmd` batch shim,
/// and `which` finds that shim first because `PATHEXT` lists `.CMD`. Windows
/// cannot execute a batch file directly, so Rust's `std::process::Command`
/// routes it through `cmd.exe` (the CVE-2024-24576 fix). That hop is the
/// problem, because `cmd.exe` imposes two limits the direct call does not:
///
/// * **no argument may contain a newline** — Rust refuses outright with
///   `InvalidInput: "batch file arguments are invalid"`;
/// * the whole command line is capped at ~8191 characters.
///
/// `claude_code`'s `--system-prompt` carries BioRouter's entire system prompt,
/// which is both multi-line and far past 8191 characters, so **every turn
/// failed**. Measured on Windows against the real shim:
///
/// ```text
/// claude.cmd + multi-line arg -> Err(InvalidInput, "batch file arguments are invalid")
/// claude.cmd + 9000-char arg  -> exit 1, no output
/// claude.exe + either         -> ok
/// ```
///
/// Nothing caught it: every test that spawns the provider is `#[cfg(unix)]`, and
/// the health surfaces (`/coding_agents/status`, `check_provider_configured`)
/// only ever run `--version` and `auth status` — short, newline-free arguments
/// that succeed through the shim. So the app reported Claude Code as installed,
/// signed in and "Configured", offered it in the model picker, and then failed
/// every turn.
///
/// The npm shim names its target on one line, relative to the shim's own
/// directory (`%dp0%`):
///
/// ```bat
/// "%dp0%\node_modules\@anthropic-ai\claude-code\bin\claude.exe"   %*
/// ```
///
/// ⚠ Only a **native executable** is taken. Codex's shim names a `.js` and runs
/// it through `node`, and rewriting that into a direct `node script.js` spawn
/// would drop the `PATHEXT` juggling the shim does around it. Codex's argv is
/// short and newline-free, so it works through the shim as-is; leaving it there
/// is deliberate, not an oversight.
///
/// A no-op off Windows, and a no-op for any path that is not a shim we
/// recognise — a CLI installed as a real `.exe` already resolves to itself.
fn through_cmd_shim(resolved: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        native_behind_cmd_shim(resolved).unwrap_or_else(|| resolved.to_path_buf())
    }
    #[cfg(not(windows))]
    {
        resolved.to_path_buf()
    }
}

/// The native executable an npm `.cmd`/`.bat` shim launches, if it launches one.
#[cfg(windows)]
fn native_behind_cmd_shim(shim: &Path) -> Option<PathBuf> {
    let is_batch = shim
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if !is_batch {
        return None;
    }

    let dir = shim.parent()?;
    let text = std::fs::read_to_string(shim).ok()?;

    for line in text.lines() {
        for segment in quoted_segments(line) {
            // `%dp0%` carries batch's trailing separator, so the recorded form
            // is `%dp0%\rest`.
            let Some(rest) = strip_dp0(segment) else {
                continue;
            };
            let candidate = dir.join(rest.trim_start_matches(['\\', '/']));
            let is_exe = candidate
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            if is_exe && candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// `%dp0%`-relative remainder of a shim token, case-insensitively.
#[cfg(windows)]
fn strip_dp0(segment: &str) -> Option<&str> {
    const MARKER: &str = "%dp0%";
    let head = segment.get(..MARKER.len())?;
    head.eq_ignore_ascii_case(MARKER)
        .then(|| &segment[MARKER.len()..])
}

/// The double-quoted runs of a line, which is how a shim names its target.
#[cfg(windows)]
fn quoted_segments(line: &str) -> impl Iterator<Item = &str> {
    line.split('"').skip(1).step_by(2)
}

/// Read the configured command for `kind` out of global config, if set.
pub fn configured_command(kind: CodingAgentKind) -> Option<String> {
    crate::config::Config::global()
        .get_param::<String>(kind.command_config_key())
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// [`resolve_binary`] under the command the user configured — "is it installed?"
/// asked the way every consumer must ask it.
///
/// ⚠ **One question, one function.** [`probe`] (behind `/coding_agents/status`,
/// whose "Not installed" pill the provider row shows) and
/// `check_provider_configured` (behind the "Configured" check on the SAME row,
/// and behind which providers the model picker offers) both call this. Two
/// spellings of it are how the row came to say both things at once. Cheap
/// enough for the provider list: `stat` calls, never a spawn.
pub fn resolve_configured(kind: CodingAgentKind) -> Option<PathBuf> {
    resolve_binary(kind, configured_command(kind).as_deref())
}

// ---------------------------------------------------------------------------
// The spawning half. Never call these from `from_env` — see the module header.
// ---------------------------------------------------------------------------

/// Full status for one CLI: path, version, and credential state.
///
/// Both spawns run under the **same scrubbed environment as a real turn**
/// ([`super::env::configure_subscription_child`]). That is deliberate and it is
/// the difference between reporting what is stored and reporting what will
/// happen: `claude auth status` answers "claude.ai" even when a stray
/// `ANTHROPIC_API_KEY` is exported, so probing with the ambient environment
/// would describe a credential our own runs will never use.
pub async fn probe(kind: CodingAgentKind) -> AgentAvailability {
    probe_resolved(kind, resolve_configured(kind), None).await
}

/// Check the saved account of a named CLI profile without spawning a version probe.
pub async fn probe_native_profile_auth(kind: CodingAgentKind, home: &Path) -> AuthState {
    match resolve_configured(kind) {
        Some(exe) => probe_auth(kind, &exe, Some(home)).await,
        None => AuthState::NotInstalled,
    }
}

pub(crate) async fn probe_auth(
    kind: CodingAgentKind,
    exe: &Path,
    home: Option<&Path>,
) -> AuthState {
    match kind {
        CodingAgentKind::ClaudeCode => probe_claude_auth(exe, home).await,
        CodingAgentKind::Codex => probe_codex_auth(exe, home).await,
    }
}

pub(crate) async fn probe_resolved(
    kind: CodingAgentKind,
    path: Option<PathBuf>,
    home: Option<&Path>,
) -> AgentAvailability {
    let (version, auth) = match &path {
        None => (None, AuthState::NotInstalled),
        Some(exe) => {
            let version = probe_version(exe, home.map(|home| (kind, home))).await;
            let auth = probe_auth(kind, exe, home).await;
            (version, auth)
        }
    };
    availability(kind, path.as_deref(), version, auth, home)
}

/// The availability record for what a probe found, with the sign-in command a
/// person runs for this CLI or, for an account, for that account (`home` is its
/// folder, and the command names the account's own id).
pub(crate) fn availability(
    kind: CodingAgentKind,
    path: Option<&Path>,
    version: Option<String>,
    auth: AuthState,
    home: Option<&Path>,
) -> AgentAvailability {
    AgentAvailability {
        kind,
        provider_id: kind.provider_id().to_string(),
        display_name: kind.display_name().to_string(),
        path: path.map(|p| p.to_string_lossy().into_owned()),
        version,
        auth,
        login_command: match home {
            Some(home) => format!(
                "biorouter models profile login {}",
                account_for_folder(home)
                    .unwrap_or_else(|| format!("{}@<alias>", kind.provider_id()))
            ),
            None => kind.login_command().to_string(),
        },
        install_hint: kind.install_hint().to_string(),
    }
}

/// Probe every CLI at once. The two spawns are independent, so they overlap.
pub async fn probe_all() -> Vec<AgentAvailability> {
    let futures = CodingAgentKind::all().map(probe);
    futures::future::join_all(futures).await
}

/// Run `<exe> <args...>` with the subscription-safe environment and a timeout.
///
/// Returns `None` on spawn failure or timeout — both mean "cannot tell", never
/// "signed out".
async fn run_probe(
    exe: &Path,
    args: &[&str],
    profile: Option<(CodingAgentKind, &Path)>,
) -> Option<std::process::Output> {
    run_probe_within(exe, args, profile, PROBE_TIMEOUT).await
}

/// [`run_probe`] with its own time limit.
async fn run_probe_within(
    exe: &Path,
    args: &[&str],
    profile: Option<(CodingAgentKind, &Path)>,
    limit: Duration,
) -> Option<std::process::Output> {
    let mut cmd = tokio::process::Command::new(exe);
    if let Some((kind, home)) = profile {
        super::env::select_native_profile(&mut cmd, kind, home);
    }
    cmd.args(args)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // Give the child the augmented PATH too: `codex` is an npm shim that execs a
    // sibling native binary, so a truncated PATH can break it even when the shim
    // itself resolved.
    let mut search = SearchPaths::builder().with_npm();
    if profile.is_some() {
        search = search.with_node_runtimes();
        if let Some(dir) = exe.parent() {
            search = search.with_leading_dir(dir);
        }
    }
    if let Ok(path) = search.path() {
        cmd.env("PATH", path);
    }
    // LAST, after every env write. See the ordering warning on the function.
    super::env::configure_subscription_child(&mut cmd);

    match tokio::time::timeout(limit, cmd.output()).await {
        Ok(Ok(out)) => Some(out),
        Ok(Err(e)) => {
            tracing::debug!("coding-agent probe {:?} failed to spawn: {e}", exe);
            None
        }
        Err(_) => {
            tracing::warn!("coding-agent probe {:?} timed out after {limit:?}", exe);
            None
        }
    }
}

async fn probe_version(exe: &Path, profile: Option<(CodingAgentKind, &Path)>) -> Option<String> {
    let out = run_probe(exe, &["--version"], profile).await?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
}

/// The CLI's own `--version` line, under `bound`, for the model catalog.
///
/// The catalog compares it as opaque text with the line its entry was recorded
/// under, so an update made anywhere (npm, Homebrew, the vendor's updater, a
/// symlink swap) shows on the next read even when the file Biorouter resolved
/// is a shim whose own identity did not move. Never parsed.
///
/// The child gets the same `PATH` a turn's child gets (npm, the Node version
/// managers and the CLI's own folder first), because `codex` is a
/// `#!/usr/bin/env node` shim that never starts without `node` on it.
///
/// `None` means "cannot tell" (spawn failure, timeout, empty output), never
/// "changed".
pub async fn version_line(
    kind: CodingAgentKind,
    exe: &Path,
    profile_home: Option<&Path>,
    bound: Duration,
) -> Option<String> {
    let mut cmd = tokio::process::Command::new(exe);
    if let Some(home) = profile_home {
        super::env::select_native_profile(&mut cmd, kind, home);
    }
    cmd.arg("--version")
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut search = SearchPaths::builder().with_npm().with_node_runtimes();
    if let Some(dir) = exe.parent() {
        search = search.with_leading_dir(dir);
    }
    if let Ok(path) = search.path() {
        cmd.env("PATH", path);
    }
    // LAST, after every env write, as in `run_probe`.
    super::env::configure_subscription_child(&mut cmd);
    let out = match tokio::time::timeout(bound, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(error)) => {
            tracing::debug!(
                "coding-agent version request {:?} failed to spawn: {error}",
                exe
            );
            return None;
        }
        Err(_) => {
            tracing::debug!(
                "coding-agent version request {:?} timed out after {bound:?}",
                exe
            );
            return None;
        }
    };
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
}

/// `claude auth status` emits JSON on stdout by default (there is a `--text`
/// flag for humans), so this is a parse and not a scrape.
async fn probe_claude_auth(exe: &Path, home: Option<&Path>) -> AuthState {
    let profile = home.map(|home| (CodingAgentKind::ClaudeCode, home));
    let Some(out) = run_probe(exe, &["auth", "status"], profile).await else {
        return AuthState::Indeterminate {
            detail: "could not run `claude auth status`".into(),
        };
    };
    parse_claude_auth(&out.stdout, out.status.code())
}

fn parse_claude_auth(stdout: &[u8], exit_code: Option<i32>) -> AuthState {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(stdout) else {
        return AuthState::Indeterminate {
            detail: "Claude Code returned an unreadable sign-in status. Check that the command path points to a current Claude Code installation, then check again.".into(),
        };
    };
    match value.get("loggedIn").and_then(serde_json::Value::as_bool) {
        Some(false) if matches!(exit_code, Some(0 | 1)) => AuthState::SignedOut,
        Some(true) if exit_code == Some(0) => {
            match value.get("authMethod").and_then(serde_json::Value::as_str) {
                Some("claude.ai") => AuthState::SignedInSubscription {
                    plan: value.get("subscriptionType").and_then(serde_json::Value::as_str).map(str::to_string),
                    account: value.get("email").and_then(serde_json::Value::as_str).map(str::to_string),
                },
                Some("api_key" | "apiKey" | "console" | "bedrock" | "vertex" | "foundry") => AuthState::SignedInWithApiKey,
                _ => AuthState::Indeterminate {
                    detail: "Claude Code did not identify its sign-in method. Check its authentication status in a terminal, then check again.".into(),
                },
            }
        }
        _ => AuthState::Indeterminate {
            detail: "Claude Code could not confirm its sign-in status. Check its authentication status in a terminal, then check again.".into(),
        },
    }
}

/// Ask the CLI first: authentication can live in a keyring, and an old auth file
/// is not evidence that the current CLI can use it. Never forward probe output:
/// API-key status and wrapper failures can contain credentials.
async fn probe_codex_auth(exe: &Path, profile: Option<&Path>) -> AuthState {
    if let Some(home) = profile {
        let Ok(isolated) = super::super::codex::isolated_codex_home(home) else {
            return AuthState::Indeterminate {
                detail: "Could not isolate the selected Codex profile's saved sign-in.".into(),
            };
        };
        return probe_codex_auth_in_home(exe, isolated.path(), true).await;
    }
    probe_codex_auth_in_home(exe, &codex_home(), false).await
}

async fn probe_codex_auth_in_home(exe: &Path, home: &Path, named: bool) -> AuthState {
    let profile = named.then_some((CodingAgentKind::Codex, home));
    let Some(out) = run_probe(exe, &["login", "status"], profile).await else {
        return AuthState::Indeterminate {
            detail: "Codex did not finish checking its sign-in status. Check the command path and try again.".into(),
        };
    };
    let auth = parse_codex_auth(&out.stdout, &out.stderr, out.status.code());
    if !auth.is_subscription() {
        return auth;
    }

    // A turn uses an isolated CODEX_HOME with only the linked auth file. A
    // keyring-only login cannot be advertised as ready for that execution path.
    #[derive(Deserialize)]
    struct StoredAuthMode {
        auth_mode: Option<String>,
    }
    let mode = tokio::fs::read(home.join("auth.json"))
        .await
        .ok()
        .and_then(|raw| serde_json::from_slice::<StoredAuthMode>(&raw).ok())
        .and_then(|stored| stored.auth_mode);
    if mode.as_deref() == Some("chatgpt") {
        auth
    } else {
        AuthState::Indeterminate {
            detail: "Codex is signed in, but Biorouter cannot use its saved sign-in in an isolated session. Check Codex credential storage in the official authentication instructions; Biorouter currently requires file-based ChatGPT sign-in.".into(),
        }
    }
}

fn parse_codex_auth(stdout: &[u8], stderr: &[u8], exit_code: Option<i32>) -> AuthState {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    let lines: Vec<_> = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .collect();
    if exit_code == Some(1) && lines.contains(&"Not logged in") {
        return AuthState::SignedOut;
    }
    if exit_code == Some(0) {
        if lines.contains(&"Logged in using ChatGPT") {
            return AuthState::SignedInSubscription {
                plan: None,
                account: None,
            };
        }
        if lines
            .iter()
            .any(|line| line.starts_with("Logged in using an API key"))
        {
            return AuthState::SignedInWithApiKey;
        }
    }
    AuthState::Indeterminate {
        detail: "Codex could not confirm its sign-in status. Run codex login status in a terminal to check the CLI, then check again.".into(),
    }
}

/// `$CODEX_HOME`, else `~/.codex`. Turn execution links this home's `auth.json`
/// into an ephemeral config home so Codex keeps subscription authentication
/// without loading the user's `config.toml`.
pub fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".codex")))
        .unwrap_or_else(|| PathBuf::from(".codex"))
}

// ---------------------------------------------------------------------------
// One account at a time (provider accounts design, change 4). Below PR 5's
// functions; the spawning rules of the module header hold here too.
// ---------------------------------------------------------------------------

/// How long one account's probe may take.
pub const ACCOUNT_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Said when Claude Code read a folder other than the one Biorouter gave it.
pub const OTHER_FOLDER: &str = "Claude Code used a different folder than Biorouter gave it.";

/// What one probe of one account's folder found. Never logged: the address in
/// `auth` is the person's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountReading {
    pub auth: AuthState,
    /// The folder Claude Code says it read (`configDirectory`), when it says.
    pub config_directory: Option<PathBuf>,
    /// The ChatGPT workspace a Codex sign-in is in, which tells a personal and a
    /// team workspace of one login apart.
    pub workspace: Option<String>,
}

impl AccountReading {
    fn of(auth: AuthState) -> Self {
        Self {
            auth,
            config_directory: None,
            workspace: None,
        }
    }
}

/// The stored account (`provider@slug`) whose folder is `home`, if any.
pub fn account_for_folder(home: &Path) -> Option<String> {
    let wanted = std::path::absolute(home).ok()?;
    crate::providers::provider_profiles::list_profiles()
        .ok()?
        .into_iter()
        .find(|profile| profile.native_home().as_deref() == Some(wanted.as_path()))
        .map(|profile| profile.selector())
}

/// Whether two spellings of a folder are the same folder: equal once made
/// absolute, or once both are resolved where they exist.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    if absolute(a) == absolute(b) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Whether an account's folder holds nothing a vendor CLI wrote: it is absent,
/// or holds only what Biorouter puts there (the empty `anthropic` folder and the
/// sign-out marker). Such a folder reads signed out, and has nothing to sign
/// out, without a spawn. A sign-in writes its own files (`.claude.json`,
/// `auth.json`) into the folder.
pub fn folder_never_signed_in(home: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(home) else {
        return !home.exists();
    };
    entries.flatten().all(|entry| {
        let name = entry.file_name();
        name == "anthropic" || name == super::super::codex::SIGNED_OUT_MARKER
    })
}

/// Read one account's folder: is it signed in, with a plan or an API key, and
/// as whom. A folder nobody signed in to reads signed out without a spawn
/// ([`folder_never_signed_in`]).
///
/// Claude Code: `claude auth status` with the account's environment. A
/// `configDirectory` that is not the account's folder reads
/// [`AuthState::Indeterminate`] ([`OTHER_FOLDER`]).
///
/// Codex: `codex login status` under a throwaway home for the state, then, for a
/// plan sign-in, `account/read` over `codex app-server` for the address, plan
/// and workspace. When `account/read` cannot answer, the state stands with no
/// address.
pub async fn probe_account(kind: CodingAgentKind, home: &Path) -> AccountReading {
    let Some(exe) = resolve_configured(kind) else {
        return AccountReading::of(AuthState::NotInstalled);
    };
    if folder_never_signed_in(home) {
        return AccountReading::of(AuthState::SignedOut);
    }
    match kind {
        CodingAgentKind::ClaudeCode => probe_claude_account(&exe, home).await,
        CodingAgentKind::Codex => probe_codex_account(&exe, home).await,
    }
}

/// `claude auth status` for one account, with its own folder checked.
pub async fn probe_claude_account(exe: &Path, home: &Path) -> AccountReading {
    let profile = Some((CodingAgentKind::ClaudeCode, home));
    let Some(out) =
        run_probe_within(exe, &["auth", "status"], profile, ACCOUNT_PROBE_TIMEOUT).await
    else {
        return AccountReading::of(AuthState::Indeterminate {
            detail: "could not run `claude auth status`".into(),
        });
    };
    let mut reading = parse_claude_account(&out.stdout, out.status.code());
    if let Some(dir) = &reading.config_directory {
        if !same_folder(dir, home) {
            reading.auth = AuthState::Indeterminate {
                detail: OTHER_FOLDER.into(),
            };
        }
    }
    reading
}

/// [`parse_claude_auth`], plus the folder the CLI says it read.
pub fn parse_claude_account(stdout: &[u8], exit_code: Option<i32>) -> AccountReading {
    let config_directory = serde_json::from_slice::<serde_json::Value>(stdout)
        .ok()
        .and_then(|value| {
            value
                .get("configDirectory")
                .and_then(serde_json::Value::as_str)
                .filter(|dir| !dir.trim().is_empty())
                .map(PathBuf::from)
        });
    AccountReading {
        auth: parse_claude_auth(stdout, exit_code),
        config_directory,
        workspace: None,
    }
}

async fn probe_codex_account(exe: &Path, home: &Path) -> AccountReading {
    let auth = probe_codex_auth(exe, Some(home)).await;
    if !auth.is_subscription() {
        return AccountReading::of(auth);
    }
    let read = codex_account_read(exe, home)
        .await
        .and_then(|read| parse_account_read(&read));
    match read {
        Some(reading) if reading.auth.is_subscription() => reading,
        // `account/read` could not answer, or disagreed with `login status`:
        // the address and plan the account's own `id_token` names, read in
        // memory, else the state the login reported with no address.
        _ => codex_reading_from_auth_file(home).unwrap_or_else(|| AccountReading::of(auth)),
    }
}

/// The address and plan a Codex account's `auth.json` names in its `id_token`
/// claims, read in memory and never logged. `None` for a file that is absent,
/// is not a ChatGPT sign-in with tokens, or carries no readable `id_token`.
pub fn codex_reading_from_auth_file(home: &Path) -> Option<AccountReading> {
    let bytes = std::fs::read(home.join("auth.json")).ok()?;
    let (account, plan) = super::super::codex::sign_in_claims(&bytes)?;
    Some(AccountReading::of(AuthState::SignedInSubscription {
        plan,
        account,
    }))
}

/// `account/read {"refreshToken": false}` over `codex app-server`, under a
/// throwaway home that links only the account's `auth.json`. `None` when the
/// CLI could not answer within [`ACCOUNT_PROBE_TIMEOUT`].
async fn codex_account_read(exe: &Path, home: &Path) -> Option<serde_json::Value> {
    let isolated = super::super::codex::isolated_codex_home(home).ok()?;
    let mut cmd = tokio::process::Command::new(exe);
    super::env::select_native_profile(&mut cmd, CodingAgentKind::Codex, isolated.path());
    cmd.arg("app-server");
    let mut search = SearchPaths::builder().with_npm().with_node_runtimes();
    if let Some(dir) = exe.parent() {
        search = search.with_leading_dir(dir);
    }
    if let Ok(path) = search.path() {
        cmd.env("PATH", path);
    }
    // LAST, after every env write, as in `run_probe`.
    super::env::configure_subscription_child(&mut cmd);
    let server = super::appserver::AppServer::spawn_with_home(cmd, Some(isolated))
        .await
        .ok()?;
    let read = tokio::time::timeout(ACCOUNT_PROBE_TIMEOUT, async {
        server
            .request(
                "initialize",
                serde_json::json!({
                    "clientInfo": { "name": "biorouter", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "experimentalApi": true }
                }),
            )
            .await
            .ok()?;
        server.read_account().await.ok()
    })
    .await
    .ok()
    .flatten();
    server.shutdown().await;
    read
}

/// The answer of Codex's `account/read`: `account` is `null`, a ChatGPT sign-in
/// (`{type: "chatgpt", email, planType, workspaceName}`), an API key, or a cloud
/// provider's key. `None` for an answer of another shape.
pub fn parse_account_read(value: &serde_json::Value) -> Option<AccountReading> {
    let account = value.get("account")?;
    if account.is_null() {
        return Some(AccountReading::of(AuthState::SignedOut));
    }
    let text = |key: &str| {
        account
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    match account.get("type").and_then(serde_json::Value::as_str)? {
        "chatgpt" => Some(AccountReading {
            auth: AuthState::SignedInSubscription {
                plan: text("planType"),
                account: text("email"),
            },
            config_directory: None,
            workspace: text("workspaceName"),
        }),
        "apiKey" | "amazonBedrock" | "gcp" => {
            Some(AccountReading::of(AuthState::SignedInWithApiKey))
        }
        _ => None,
    }
}

/// The folder proof Codex allows before a sign-out (Codex names no folder in its
/// status): `codex login status` with `CODEX_HOME` at an empty throwaway folder
/// must read "Not logged in". A CLI that ignored `CODEX_HOME` would read the
/// person's own sign-in there.
pub async fn codex_honours_its_home(exe: &Path) -> bool {
    let Ok(empty) = tempfile::Builder::new()
        .prefix("biorouter-codex-canary-")
        .tempdir()
    else {
        return false;
    };
    let profile = Some((CodingAgentKind::Codex, empty.path()));
    let Some(out) =
        run_probe_within(exe, &["login", "status"], profile, ACCOUNT_PROBE_TIMEOUT).await
    else {
        return false;
    };
    parse_codex_auth(&out.stdout, &out.stderr, out.status.code()) == AuthState::SignedOut
}

/// Run the vendor's own sign-out under one account's folder: `claude auth
/// logout`, or `codex -c cli_auth_credentials_store="file" logout` with
/// `CODEX_HOME` at the folder itself. `true` when it exited 0. Its output is
/// never read: it may name the account.
pub async fn run_account_logout(kind: CodingAgentKind, exe: &Path, home: &Path) -> bool {
    let args: &[&str] = match kind {
        CodingAgentKind::ClaudeCode => &["auth", "logout"],
        CodingAgentKind::Codex => &["logout"],
    };
    run_probe_within(exe, args, Some((kind, home)), Duration::from_secs(30))
        .await
        .is_some_and(|out| out.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_status_requires_explicit_authentication_evidence() {
        assert_eq!(
            parse_claude_auth(br#"{"loggedIn":false}"#, Some(1)),
            AuthState::SignedOut
        );
        assert!(
            parse_claude_auth(br#"{"loggedIn":true,"authMethod":"claude.ai"}"#, Some(0))
                .is_subscription()
        );
        assert_eq!(
            parse_claude_auth(br#"{"loggedIn":true,"authMethod":"api_key"}"#, Some(0)),
            AuthState::SignedInWithApiKey
        );
        for (output, exit) in [
            ("{}", Some(0)),
            ("private-token-do-not-display", Some(1)),
            (r#"{"loggedIn":true,"authMethod":"claude.ai"}"#, Some(1)),
            (r#"{"loggedIn":true,"authMethod":"unknown"}"#, Some(0)),
            (r#"{"loggedIn":false}"#, None),
        ] {
            let auth = parse_claude_auth(output.as_bytes(), exit);
            assert!(matches!(auth, AuthState::Indeterminate { .. }), "{auth:?}");
            assert!(!serde_json::to_string(&auth)
                .unwrap()
                .contains("private-token"));
        }
    }

    #[test]
    fn codex_status_requires_a_successful_recognized_login() {
        assert!(parse_codex_auth(b"", b"Logged in using ChatGPT\n", Some(0)).is_subscription());
        assert_eq!(
            parse_codex_auth(b"Not logged in\n", b"", Some(1)),
            AuthState::SignedOut
        );
        assert_eq!(
            parse_codex_auth(b"", b"Logged in using an API key - private-token", Some(0)),
            AuthState::SignedInWithApiKey
        );
        for (output, exit) in [
            ("Logged in using ChatGPT", Some(1)),
            ("Not logged in", Some(0)),
            ("private-token-do-not-display", Some(1)),
            ("Logged in using ChatGPT", None),
            ("", Some(0)),
        ] {
            let auth = parse_codex_auth(b"", output.as_bytes(), exit);
            assert!(matches!(auth, AuthState::Indeterminate { .. }), "{auth:?}");
            assert!(!serde_json::to_string(&auth)
                .unwrap()
                .contains("private-token"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_probe_does_not_trust_stale_or_inaccessible_saved_auth() {
        let home = tempfile::tempdir().unwrap();
        let exe = home.path().join("fake-codex");
        // A child writes the executable so concurrently forked test processes cannot
        // inherit a writable descriptor and cause a transient ETXTBSY at exec.
        let write_cli = |body: &str| {
            crate::test_sandbox::write_executable(&exe, format!("#!/bin/sh\n{body}\n"), 0o700);
        };
        std::fs::write(home.path().join("auth.json"), r#"{"auth_mode":"chatgpt"}"#).unwrap();
        write_cli("echo 'Not logged in' >&2; exit 1");
        assert_eq!(
            probe_codex_auth_in_home(&exe, home.path(), false).await,
            AuthState::SignedOut
        );
        write_cli("echo 'Logged in using ChatGPT' >&2");
        assert!(probe_codex_auth_in_home(&exe, home.path(), false)
            .await
            .is_subscription());
        std::fs::remove_file(home.path().join("auth.json")).unwrap();
        assert!(matches!(
            probe_codex_auth_in_home(&exe, home.path(), false).await,
            AuthState::Indeterminate { .. }
        ));
        std::fs::remove_file(&exe).unwrap();
        assert!(matches!(
            probe_codex_auth_in_home(&exe, home.path(), false).await,
            AuthState::Indeterminate { .. }
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn named_codex_probe_uses_file_auth_without_the_profile_config() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let home = tempfile::tempdir().unwrap();
        let exe = home.path().join("fake-codex");
        std::fs::write(home.path().join("config.toml"), "model = 'personal'").unwrap();
        std::fs::write(home.path().join("auth.json"), r#"{"auth_mode":"chatgpt"}"#).unwrap();
        // A child writes the executable so concurrently forked test processes cannot
        // inherit a writable descriptor and cause a transient ETXTBSY at exec.
        let mut writer = Command::new("/bin/sh")
            .args(["-c", r#"cat > "$1" && chmod 700 "$1""#, "sh"])
            .arg(&exe)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(
                br#"#!/bin/sh
test "$1" = "-c" && test "$2" = 'cli_auth_credentials_store="file"' || exit 2
if test "$3" = "--version"; then
    touch "$0.version"
    echo "codex test"
    exit 0
fi
test "$3" = "login" && test "$4" = "status" || exit 2
test ! -f "$CODEX_HOME/config.toml" || exit 2
if test -f "$CODEX_HOME/auth.json"; then
    echo 'Logged in using ChatGPT'
else
    echo 'Not logged in' >&2
    exit 1
fi
"#,
            )
            .unwrap();
        assert!(writer.wait().unwrap().success());

        let availability =
            probe_resolved(CodingAgentKind::Codex, Some(exe.clone()), Some(home.path())).await;
        assert!(availability.is_ready());
        assert_eq!(availability.version.as_deref(), Some("codex test"));

        let version_marker = exe.with_extension("version");
        std::fs::remove_file(&version_marker).unwrap();
        std::fs::remove_file(home.path().join("auth.json")).unwrap();
        let auth = probe_auth(CodingAgentKind::Codex, &exe, Some(home.path())).await;
        assert_eq!(auth, AuthState::SignedOut);
        assert!(!version_marker.exists());
    }

    /// The ids are the pricing keys. Spelled out as a literal assertion because
    /// a rename here re-opens the fabricated-pricing bug that
    /// `blocks_fallback_pricing` exists to prevent, and nothing else would catch
    /// it — the pricing table would simply stop matching.
    #[test]
    fn provider_ids_match_the_pricing_block_list() {
        assert_eq!(CodingAgentKind::ClaudeCode.provider_id(), "claude_code");
        assert_eq!(CodingAgentKind::Codex.provider_id(), "codex");
    }

    /// The label is "Claude Code", a knowing deviation from Anthropic's branding
    /// guidelines — see [`CodingAgentKind::display_name`] for why. Pinned so the
    /// string cannot drift back and forth silently: it has already changed once,
    /// and either value is a decision rather than a default.
    ///
    /// The provider **id** is asserted separately above and must stay
    /// `claude_code` whatever the label says, because pricing keys on it.
    #[test]
    fn the_claude_label_is_the_one_that_was_chosen() {
        assert_eq!(CodingAgentKind::ClaudeCode.display_name(), "Claude Code");
        assert_eq!(CodingAgentKind::Codex.display_name(), "Codex");
        // The label and the id are independent; a rename of one must not silently
        // become a rename of the other.
        assert_eq!(CodingAgentKind::ClaudeCode.provider_id(), "claude_code");
    }

    /// A pinned path is taken verbatim rather than looked up, which is the only
    /// escape hatch for nvm/volta/bun installs.
    #[test]
    fn an_explicit_path_bypasses_the_search_path() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("claude");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();

        let found = resolve_binary(CodingAgentKind::ClaudeCode, Some(exe.to_str().unwrap()));
        assert_eq!(found.as_deref(), Some(exe.as_path()));

        let missing = resolve_binary(
            CodingAgentKind::ClaudeCode,
            Some(dir.path().join("absent").to_str().unwrap()),
        );
        assert!(
            missing.is_none(),
            "a pinned path that does not exist is not a fallback"
        );
    }

    /// An empty or whitespace config value falls back to the default name rather
    /// than resolving the empty string.
    #[test]
    fn blank_configuration_falls_back_to_the_default_command() {
        for blank in ["", "   "] {
            // Cannot assert the resolution result (depends on the host), but it
            // must not panic and must not treat "" as a relative path.
            let _ = resolve_binary(CodingAgentKind::Codex, Some(blank));
        }
        assert_eq!(CodingAgentKind::Codex.default_command(), "codex");
    }

    #[test]
    fn auth_state_only_reports_subscription_for_the_subscription_variant() {
        assert!(AuthState::SignedInSubscription {
            plan: Some("max".into()),
            account: None
        }
        .is_subscription());
        for other in [
            AuthState::NotInstalled,
            AuthState::SignedOut,
            AuthState::SignedInWithApiKey,
            AuthState::Indeterminate { detail: "x".into() },
        ] {
            assert!(
                !other.is_subscription(),
                "{other:?} must not count as subscription-backed"
            );
        }
    }

    /// `from_provider_id` is the exact inverse of `provider_id`, and answers
    /// nothing for any other provider — `check_provider_configured` runs it over
    /// every provider the daemon serves, and a false match there would hold an
    /// API provider to a CLI it has no reason to have.
    #[test]
    fn from_provider_id_inverts_provider_id_and_nothing_else() {
        for kind in CodingAgentKind::all() {
            assert_eq!(
                CodingAgentKind::from_provider_id(kind.provider_id()),
                Some(kind)
            );
        }
        for other in ["anthropic", "openai", "claude", "Codex", ""] {
            assert_eq!(CodingAgentKind::from_provider_id(other), None, "{other:?}");
        }
    }

    /// The picker's reason and the turn's error open with the same words.
    #[test]
    fn the_not_installed_summary_is_the_errors_first_sentence() {
        for kind in CodingAgentKind::all() {
            let error = super::super::unavailable_error(
                kind,
                &AgentAvailability {
                    kind,
                    provider_id: kind.provider_id().to_string(),
                    display_name: kind.display_name().to_string(),
                    path: None,
                    version: None,
                    auth: AuthState::NotInstalled,
                    login_command: kind.login_command().to_string(),
                    install_hint: kind.install_hint().to_string(),
                },
            )
            .to_string();
            assert!(
                error.contains(&format!("{}.", kind.not_installed_summary())),
                "{kind:?}: {error}"
            );
        }
    }

    #[test]
    fn account_read_answers_parse_into_states() {
        let chatgpt = serde_json::json!({"account": {"type": "chatgpt", "email": "ada@example.com", "planType": "pro", "workspaceName": "Lab"}});
        let reading = parse_account_read(&chatgpt).unwrap();
        assert_eq!(
            reading.auth,
            AuthState::SignedInSubscription {
                plan: Some("pro".into()),
                account: Some("ada@example.com".into())
            }
        );
        assert_eq!(reading.workspace.as_deref(), Some("Lab"));
        let signed_out = serde_json::json!({"account": null});
        assert_eq!(
            parse_account_read(&signed_out).unwrap().auth,
            AuthState::SignedOut
        );
        for kind in ["apiKey", "amazonBedrock", "gcp"] {
            let key = serde_json::json!({"account": {"type": kind}});
            assert_eq!(
                parse_account_read(&key).unwrap().auth,
                AuthState::SignedInWithApiKey
            );
        }
        assert!(parse_account_read(&serde_json::json!({})).is_none());
        assert!(parse_account_read(&serde_json::json!({"account": {"type": "other"}})).is_none());
    }

    /// When `account/read` cannot answer, the address and plan come from the
    /// account's own `id_token`; a key sign-in, a file with no tokens or no file
    /// gives nothing.
    #[test]
    fn the_id_token_fallback_reads_the_address_and_plan() {
        use base64::Engine;
        let claims = serde_json::json!({
            "email": "ada@example.com",
            "https://api.openai.com/auth": {"chatgpt_plan_type": "plus", "chatgpt_account_id": "acct-1"}
        });
        let jwt = format!(
            "e30.{}.sig",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let home = tempfile::tempdir().unwrap();
        assert!(codex_reading_from_auth_file(home.path()).is_none());
        let signed_in = serde_json::json!({
            "auth_mode": "chatgpt",
            "tokens": {"id_token": jwt, "access_token": "a", "refresh_token": "r"}
        });
        std::fs::write(home.path().join("auth.json"), signed_in.to_string()).unwrap();
        assert_eq!(
            codex_reading_from_auth_file(home.path()).unwrap().auth,
            AuthState::SignedInSubscription {
                plan: Some("plus".into()),
                account: Some("ada@example.com".into())
            }
        );
        let key = serde_json::json!({"auth_mode": "apikey", "OPENAI_API_KEY": "k"});
        std::fs::write(home.path().join("auth.json"), key.to_string()).unwrap();
        assert!(codex_reading_from_auth_file(home.path()).is_none());
        std::fs::write(home.path().join("auth.json"), "not json").unwrap();
        assert!(codex_reading_from_auth_file(home.path()).is_none());
    }

    #[test]
    fn claude_status_names_the_folder_it_read() {
        let out = br#"{"loggedIn":true,"authMethod":"claude.ai","email":"ada@example.com","subscriptionType":"max","configDirectory":"/tmp/account"}"#;
        let reading = parse_claude_account(out, Some(0));
        assert_eq!(
            reading.config_directory.as_deref(),
            Some(Path::new("/tmp/account"))
        );
        assert!(reading.auth.is_subscription());
        let out = br#"{"loggedIn":true,"authMethod":"claude.ai","email":"ada@example.com","subscriptionType":"max"}"#;
        assert_eq!(parse_claude_account(out, Some(0)).config_directory, None);
    }

    #[test]
    fn two_spellings_of_one_folder_are_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("a");
        std::fs::create_dir(&inner).unwrap();
        assert!(same_folder(&inner, &dir.path().join("a/../a")));
        assert!(!same_folder(&inner, dir.path()));
    }

    #[test]
    fn a_folder_that_is_no_account_keeps_the_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let availability = availability(
            CodingAgentKind::ClaudeCode,
            None,
            None,
            AuthState::SignedOut,
            Some(dir.path()),
        );
        assert_eq!(
            availability.login_command,
            "biorouter models profile login claude_code@<alias>"
        );
        let main = availability_for_main();
        assert_eq!(
            main.login_command,
            CodingAgentKind::ClaudeCode.login_command()
        );
    }

    fn availability_for_main() -> AgentAvailability {
        availability(
            CodingAgentKind::ClaudeCode,
            None,
            None,
            AuthState::SignedOut,
            None,
        )
    }
}

/// Resolving an npm `.cmd` shim to the native executable behind it (Windows).
///
/// See [`through_cmd_shim`] for why this exists: a shim target routes through
/// `cmd.exe`, which rejects any argument containing a newline and truncates at
/// ~8191 characters, and `claude_code`'s `--system-prompt` is both multi-line
/// and much longer than that.
#[cfg(all(test, windows))]
mod windows_shim_tests {
    use super::*;
    use std::io::Write;

    /// Write an npm-style shim whose target is `target`, in npm's real layout.
    fn shim_naming(dir: &Path, name: &str, target: &str) -> PathBuf {
        let path = dir.join(name);
        let mut f = std::fs::File::create(&path).expect("create shim");
        // The real npm cmd-shim preamble, abridged to the load-bearing line.
        write!(
            f,
            "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n\
             :start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\{target}\"   %*\r\n"
        )
        .expect("write shim");
        path
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
        std::fs::File::create(path).expect("touch");
    }

    #[test]
    fn a_shim_resolves_to_the_native_executable_it_wraps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir
            .path()
            .join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
        touch(&exe);
        let shim = shim_naming(
            dir.path(),
            "claude.cmd",
            r"node_modules\@anthropic-ai\claude-code\bin\claude.exe",
        );

        assert_eq!(
            through_cmd_shim(&shim),
            exe,
            "the shim must resolve to the .exe, or every turn dies with \
             'batch file arguments are invalid'"
        );
    }

    /// ⚠ Codex's shim runs a `.js` through `node`. There is no native binary to
    /// find, and rewriting it into a direct `node script.js` spawn would drop
    /// the `PATHEXT` juggling the shim does. Its argv is short and newline-free,
    /// so it works through the shim — leaving it alone is the correct outcome.
    #[test]
    fn a_node_script_shim_is_left_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        touch(&dir.path().join("node_modules/@openai/codex/bin/codex.js"));
        let shim = shim_naming(
            dir.path(),
            "codex.cmd",
            r"node_modules\@openai\codex\bin\codex.js",
        );

        assert_eq!(
            through_cmd_shim(&shim),
            shim,
            "a shim with no native target must be returned unchanged"
        );
    }

    /// A shim naming an executable that is not actually there must not be
    /// trusted — better the shim, which at least reports a real error.
    #[test]
    fn a_shim_naming_a_missing_executable_is_left_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let shim = shim_naming(dir.path(), "ghost.cmd", r"bin\ghost.exe");
        assert_eq!(through_cmd_shim(&shim), shim);
    }

    /// A CLI installed as a real `.exe` already resolves to itself.
    #[test]
    fn a_real_executable_is_returned_unchanged() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("claude.exe");
        touch(&exe);
        assert_eq!(through_cmd_shim(&exe), exe);
    }

    /// The marker is written `%dp0%` by npm but batch is case-insensitive.
    #[test]
    fn the_dp0_marker_is_matched_case_insensitively() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exe = dir.path().join("bin/tool.exe");
        touch(&exe);
        let path = dir.path().join("tool.cmd");
        std::fs::write(&path, "@ECHO off\r\n\"%DP0%\\bin\\tool.exe\" %*\r\n").expect("write");
        assert_eq!(through_cmd_shim(&path), exe);
    }

    /// ⚠ The end-to-end proof, against whatever is really installed on this
    /// machine. A synthetic shim only shows the parser works on a shim we wrote
    /// ourselves; this shows the resolution survives the real npm layout AND
    /// that the resolved target accepts the argument shape that kills the shim.
    ///
    /// Skips when Claude Code is not installed, so it is silent on CI and
    /// meaningful on a developer's Windows box.
    #[test]
    fn the_real_installed_claude_resolves_to_something_that_accepts_a_multiline_argument() {
        let Some(resolved) = resolve_binary(CodingAgentKind::ClaudeCode, None) else {
            eprintln!("claude is not installed here; skipping");
            return;
        };

        // A `--system-prompt` is always multi-line. This is the exact shape that
        // fails through a shim.
        let multiline = "You are a helpful assistant.\nSecond line of the prompt.";
        let outcome = std::process::Command::new(&resolved)
            .arg("--version")
            .arg(multiline)
            .output();

        match outcome {
            Ok(_) => {}
            Err(error) => panic!(
                "resolved `{}` cannot carry a multi-line argument ({error}). A `.cmd` \
                 shim routes through cmd.exe, which refuses them — resolution to the \
                 native executable is what this test exists to prove.",
                resolved.display()
            ),
        }
    }
}
