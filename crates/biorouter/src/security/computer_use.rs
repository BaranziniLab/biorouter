//! Host-owned, in-memory consent for one chat's current Biorouter Copilot task.
use anyhow::{bail, ensure, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio_util::sync::CancellationToken;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::agents::extension_manager::GuardRefusal;
use crate::agents::types::SharedProvider;

/// The ONE refusal from [`ComputerUseConsent::status`] that re-asking can never
/// change: this chat's MODE does not run Biorouter Copilot tools.
///
/// ⚠ It is a TYPE and not a sentence because the caller that has to tell it
/// apart is an HTTP route in another crate, and what it does with the answer is
/// permanent: the interface renders a 409 as "this chat cannot use Biorouter
/// Copilot", hides the panel, and tears down its poll for the life of the chat --
/// taking the **Stop** button, the safety control of a desktop-control feature,
/// with it.
///
/// `status` also fails for reasons that are merely NOT YET true: the chat has
/// no model bound, or another chat holds the runtime. While all of them
/// collapsed into one 409, a chat that was a moment from working was written
/// off forever. Matching on the message text instead would put that distinction
/// in a string literal two crates apart.
#[derive(Debug, thiserror::Error)]
#[error("Chat mode does not run Biorouter Copilot tools")]
pub struct ModeForbidsComputerUse;

pub const APPROVAL_REQUIRED: &str = "COMPUTER_USE_APPROVAL_REQUIRED";

/// Said where a call would raise Copilot's card in a chat that no Biorouter window holds: one
/// driven by `biorouter session send` or `workspace_send_prompt`, a subagent whose tab is not
/// open, an app's chat. Only a window that holds the chat shows the card.
pub const CHAT_NOT_ON_SCREEN: &str = "Biorouter Copilot asks the person in this chat before it \
looks at or controls the desktop, and this chat is not open in a Biorouter window, so nobody can \
answer. Nothing was done. Ask the person to open this chat and send the request there.";

/// The same, where no Biorouter window is attached to this backend at all.
pub const NO_WINDOW: &str = "Biorouter Copilot asks the person in this chat before it looks at \
or controls the desktop, and no Biorouter window is open to ask in. Nothing was done. Tell the \
person Copilot needs this chat open in Biorouter.";

/// Said where a subagent's call would raise Copilot's card on a host with no Biorouter window at
/// all: the CLI's own process, which asks at its prompt only for the chat the person is in and
/// never shows a subagent's card.
pub const SUBAGENT_NOBODY_CAN_ANSWER: &str = "Biorouter Copilot asks the person before it looks \
at or controls the desktop, and this subagent runs where nobody can be asked: no Biorouter window \
is open, and the terminal asks only for the chat the person is in. Nothing was done. Report back \
to the chat that started this subagent and leave the desktop step to it.";

/// Refuse at once, before a card is raised, when no window holds the chat, by the routing rule
/// the Biorouter Browser asks (`WorkspaceServices::browser_route_refusal`, BB-10). Without it
/// such a chat waited the whole 900 s approval wait for a card nobody could see. A host that
/// cannot tell (the CLI's own process, which asks at its own prompt) keeps the wait.
pub(crate) fn refuse_unless_a_window_holds(session_id: &str) -> Result<()> {
    use crate::workspace_services::BrowserChannelError;
    match crate::workspace_services::get()
        .and_then(|services| services.browser_route_refusal(session_id))
    {
        None => Ok(()),
        Some(BrowserChannelError::NoDesktop) => Err(GuardRefusal::approval(NO_WINDOW)),
        Some(_) => Err(GuardRefusal::approval(CHAT_NOT_ON_SCREEN)),
    }
}

/// SD-8 for Biorouter Copilot: whether anybody can ever answer Copilot's card in this process.
///
/// The card is answered with the person's own key (the desktop app, `biorouter crew`) or, in a
/// `biorouter serve` page, the passphrase `serve --computer-use-approval` set at the terminal. A
/// daemon holding neither refuses every answer (`NoKeyInstalled`), so offering Copilot there
/// raised a card whose Allow could never work (preview 2, SV-2). `biorouterd agent` publishes it
/// once at start; every other process (the CLI, which asks at its own prompt) keeps `true`.
static CONSENT_AVAILABLE: AtomicBool = AtomicBool::new(true);

/// Published once by the daemon at start, beside its key digests.
pub fn set_consent_available(available: bool) {
    CONSENT_AVAILABLE.store(available, Ordering::Relaxed);
}

/// Whether Copilot's card can be answered in this process. Sampled once per roster and per call.
pub fn consent_available() -> bool {
    CONSENT_AVAILABLE.load(Ordering::Relaxed)
}

/// Said where Copilot is called on a server where nobody can answer its card.
pub const NO_APPROVER: &str = "Biorouter Copilot asks the person before it looks at or controls \
the desktop, and this Biorouter server holds no Copilot approval key, so nobody can allow it here \
(a `biorouter serve` page needs `serve --computer-use-approval`). Nothing was done. Answer \
without Copilot, and tell the person if the task needs the desktop.";

/// Refuse before a card is raised where nobody could ever answer it.
pub(crate) fn refuse_without_an_approver(available: bool) -> Result<()> {
    ensure!(available, GuardRefusal::approval(NO_APPROVER));
    Ok(())
}

/// The model's list without Copilot's tools where nobody can answer its card. The permission
/// editor still lists them, and dispatch refuses a direct call with [`NO_APPROVER`].
pub fn withhold_where_nobody_can_approve(available: bool, tools: &mut Vec<rmcp::model::Tool>) {
    if !available {
        tools.retain(|tool| !is_computer_use_tool(&tool.name));
    }
}

/// Biorouter Copilot's thirteen tools (AD-08), defined once in `biorouter-mcp`.
pub const TOOLS: &[&str] = &biorouter_mcp::computer_use::contract::TOOL_NAMES;

/// How much a call needs, and how much the person allowed (AD-10): look, or look and control.
pub use biorouter_mcp::computer_use::contract::Grant as ComputerUseGrant;

/// Said when a call needs control and the person allowed looking only. No second card.
pub use biorouter_mcp::computer_use::LOOK_ONLY_REFUSAL;

/// The person's answer on the card, as the status and the consent route carry it (AD-10).
///
/// A typed twin of [`ComputerUseGrant`], which lives in `biorouter-mcp` and carries no schema, so
/// the generated client names the two answers instead of an open string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComputerUseGrantLevel {
    /// Only let it look.
    Observe,
    /// Look and control.
    Act,
}

impl From<ComputerUseGrantLevel> for ComputerUseGrant {
    fn from(level: ComputerUseGrantLevel) -> Self {
        match level {
            ComputerUseGrantLevel::Observe => ComputerUseGrant::Observe,
            ComputerUseGrantLevel::Act => ComputerUseGrant::Act,
        }
    }
}

impl From<ComputerUseGrant> for ComputerUseGrantLevel {
    fn from(grant: ComputerUseGrant) -> Self {
        match grant {
            ComputerUseGrant::Observe => ComputerUseGrantLevel::Observe,
            ComputerUseGrant::Act => ComputerUseGrantLevel::Act,
        }
    }
}

/// The grant a Copilot call needs, decided before the dispatch gate waits for consent. One
/// definition, shared with the wrapper that checks it again (AD-10).
pub fn grant_for_call(tool: &str, arguments: Option<&rmcp::model::JsonObject>) -> ComputerUseGrant {
    biorouter_mcp::computer_use::contract::grant_for(
        tool,
        arguments,
        biorouter_mcp::computer_use::contract::Platform::current(),
    )
}

/// Refuse typed text that looks like a credential (AD-12): the same patterns
/// `guardrails::secret_output` withholds from every tool result, as the browser does (BB-13).
pub fn refuse_secret_text(tool: &str, arguments: Option<&rmcp::model::JsonObject>) -> Result<()> {
    let bare = tool.strip_prefix("computercontroller__").unwrap_or(tool);
    let key = match bare {
        "type_text" => "text",
        "set_value" => "value",
        _ => return Ok(()),
    };
    let text = arguments
        .and_then(|args| args.get(key))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if let Some((_, kinds)) = crate::guardrails::secret_output::redact_text(text) {
        return Err(GuardRefusal::guard(format!(
            "This text looks like a secret ({}), so Biorouter Copilot will not type it into an \
             app. Ask the person to enter it themselves.",
            kinds.join(", ")
        )));
    }
    Ok(())
}

pub fn is_computer_use_tool(name: &str) -> bool {
    name.strip_prefix("computercontroller__")
        .is_some_and(|tool| TOOLS.contains(&tool))
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ComputerUseStatus {
    pub runtime: serde_json::Value,
    pub enabled: bool,
    pub session_id: String,
    pub provider: String,
    pub model: String,
    pub destination: String,
    pub target: String,
    pub disclosure: String,
    pub state: String,
    pub challenge_id: String,
    pub public_model: bool,
    pub handoff_required: bool,
    pub requested: bool,
    /// The most recent actual Biorouter Copilot request, independent of routine task cleanup.
    #[serde(default)]
    pub activity_id: Option<String>,
    /// What the person allowed while `state` is `active`: `observe` (look only) or `act` (look
    /// and control). Absent in every other state (AD-10).
    #[serde(default)]
    pub grant: Option<ComputerUseGrantLevel>,
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    session: String,
    provider: String,
    model: String,
    destination: String,
    binding: String,
    public_model: bool,
    target: String,
}

struct Grant {
    generation: String,
    cancel: CancellationToken,
    level: ComputerUseGrant,
}

#[derive(Default)]
struct State {
    task: Option<String>,
    task_binding: Option<Scope>,
    scope: Option<Scope>,
    challenge: String,
    desktop_epoch: u64,
    grant: Option<Grant>,
    requested: bool,
    activity_id: Option<String>,
    stopped: bool,
}

/// The desktop lock, held by this process until its last holder lets go: the grant, the clean-up
/// that follows a revocation, and every permit whose call has not settled.
///
/// The last holder unlocks, because closing the file is not enough. A child another thread is
/// starting holds a copy of every open file until its own `exec`, and the lock lasts until the
/// last copy closes, so the next approval could be told that another process had Copilot.
struct DesktopLock(File);

impl DesktopLock {
    /// Take the lock on `file` now, or fail while anybody holds it.
    fn try_take(file: File) -> std::io::Result<Self> {
        file.try_lock_exclusive()?;
        Ok(Self(file))
    }
}

impl Drop for DesktopLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

#[derive(Default)]
struct Desktop {
    owner: Option<(String, CancellationToken)>,
    lock: Option<Arc<DesktopLock>>,
    epoch: u64,
}

fn desktop() -> &'static Mutex<Desktop> {
    static DESKTOP: OnceLock<Mutex<Desktop>> = OnceLock::new();
    DESKTOP.get_or_init(Mutex::default)
}

fn action_lock() -> Arc<tokio::sync::Mutex<()>> {
    static ACTIONS: OnceLock<Arc<tokio::sync::Mutex<()>>> = OnceLock::new();
    ACTIONS
        .get_or_init(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn backend_target() -> &'static str {
    static TARGET: OnceLock<String> = OnceLock::new();
    TARGET.get_or_init(|| {
        format!(
            "{} ({})",
            native_hostname().unwrap_or_else(|| "BioRouter backend host".into()),
            std::env::consts::OS
        )
    })
}

#[cfg(windows)]
fn native_hostname() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW,
    };

    let mut buffer = [0u16; 256];
    let mut length = buffer.len() as u32;
    // sys-info's Windows hostname lookup launches HOSTNAME.EXE (#461). Read
    // the same DNS host identity from Windows, independent of process env.
    // SAFETY: the buffer holds `length` UTF-16 code units and length is writable.
    if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut length) } == 0
    {
        return None;
    }
    String::from_utf16(&buffer[..length as usize])
        .ok()
        .filter(|name| !name.is_empty())
}

#[cfg(unix)]
fn native_hostname() -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is valid for its length; gethostname writes at most that many bytes.
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return None;
    }
    std::ffi::CStr::from_bytes_until_nul(&buffer)
        .ok()?
        .to_str()
        .ok()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

#[cfg(not(any(unix, windows)))]
fn native_hostname() -> Option<String> {
    None
}

pub struct ComputerUseConsent {
    identity: String,
    state: Mutex<State>,
    changed: tokio::sync::Notify,
    execution_allowed: AtomicBool,
}

impl Default for ComputerUseConsent {
    fn default() -> Self {
        Self {
            identity: Uuid::new_v4().to_string(),
            state: Mutex::default(),
            changed: tokio::sync::Notify::new(),
            execution_allowed: AtomicBool::new(true),
        }
    }
}

impl ComputerUseConsent {
    pub fn set_mode(&self, mode: crate::config::BioRouterMode) {
        self.execution_allowed.store(
            mode != crate::config::BioRouterMode::Chat,
            Ordering::Release,
        );
        if mode == crate::config::BioRouterMode::Chat {
            self.revoke();
        }
    }
    pub fn task_guard(self: &Arc<Self>) -> ComputerUseTaskGuard {
        self.revoke();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let task = Uuid::new_v4().to_string();
        state.task = Some(task.clone());
        state.task_binding = None;
        state.stopped = false;
        state.challenge = Uuid::new_v4().to_string();
        ComputerUseTaskGuard {
            consent: self.clone(),
            task,
        }
    }
    pub async fn bind_task(&self, session: &str, provider: &SharedProvider) -> Result<()> {
        let scope = Self::scope(session, provider).await?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            state.task.is_some(),
            "Biorouter Copilot requires an active request"
        );
        ensure!(
            state.task_binding.is_none(),
            "Biorouter Copilot request model is already bound"
        );
        state.task_binding = Some(scope);
        Ok(())
    }

    async fn scope(session: &str, provider: &SharedProvider) -> Result<Scope> {
        let provider = provider.lock().await;
        let provider = provider
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Bind a model before starting Biorouter Copilot"))?;
        let binding = serde_json::to_value(provider.restore_binding())?;
        let mut endpoints = Vec::new();
        collect_endpoints(&binding, &mut endpoints);
        endpoints.sort();
        endpoints.dedup();
        let destination = if let Some(destination) = provider.computer_use_destination() {
            destination
        } else if endpoints.is_empty() {
            format!("{} (provider-configured destination)", provider.get_name())
        } else {
            endpoints.join(", ")
        };
        Ok(Scope {
            session: session.to_owned(),
            provider: provider.get_name().to_owned(),
            model: provider.get_active_model_name(),
            destination,
            // An instance change invalidates consent even when a registry-backed
            // provider cannot describe its endpoint in the restoration recipe.
            binding: format!(
                "{:p}:{}:{:?}",
                Arc::as_ptr(provider),
                binding,
                provider.computer_use_destination_identity()
            ),
            public_model: !provider.tier().is_private(),
            target: backend_target().to_owned(),
        })
    }

    pub async fn status(
        &self,
        session: &str,
        provider: &SharedProvider,
    ) -> Result<ComputerUseStatus> {
        if !self.execution_allowed.load(Ordering::Acquire) {
            return Err(GuardRefusal::mark(ModeForbidsComputerUse.into()));
        }
        let scope = Self::scope(session, provider).await?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut desktop = desktop().lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            state
                .scope
                .as_ref()
                .is_none_or(|prior| prior.session == scope.session),
            "Biorouter Copilot runtime belongs to a different chat"
        );
        if state.scope.as_ref() != Some(&scope) {
            Self::release(&self.identity, &mut state, &mut desktop);
            state.scope = Some(scope.clone());
            state.challenge = Uuid::new_v4().to_string();
            state.desktop_epoch = desktop.epoch;
            state.stopped |= state
                .task_binding
                .as_ref()
                .is_some_and(|binding| binding != &scope);
            state.requested = false;
        }
        if state.desktop_epoch != desktop.epoch {
            state.challenge = Uuid::new_v4().to_string();
            state.desktop_epoch = desktop.epoch;
        }
        if state
            .grant
            .as_ref()
            .is_some_and(|grant| grant.cancel.is_cancelled())
        {
            Self::release(&self.identity, &mut state, &mut desktop);
            state.stopped = true;
            state.requested = false;
        }
        Ok(self.describe(&scope, &state, &desktop))
    }

    fn describe(&self, scope: &Scope, state: &State, desktop: &Desktop) -> ComputerUseStatus {
        let live = state.grant.as_ref().filter(|g| !g.cancel.is_cancelled());
        let active = live.is_some();
        // Other backend processes and human activity may leave private content
        // visible even when this process has never owned the desktop.
        let switching = desktop
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| owner != &self.identity);
        let handoff = (scope.public_model && !active) || switching;
        let mut disclosure = format!(
            "Let Biorouter Copilot use {}/{} on {}? It can see the apps you have open, read their text and take screenshots, and these go to {}, including anything sensitive that is visible. With Allow it can also click, type, drag and change things in those apps; some actions move the pointer and bring a window forward. It cannot see or control Biorouter itself, password fields or system security prompts. This lasts until the reply finishes or you stop it.",
            scope.provider, scope.model, scope.target, scope.destination
        );
        if !scope.public_model {
            disclosure.push_str(" Private classification does not mean on-device processing.");
        }
        if handoff {
            disclosure.push_str(" Content left visible by another task or person may be shared. Close or hide anything you do not want shared before allowing.");
        }
        if switching {
            disclosure.push_str(" Allowing switches control from the other active Biorouter Copilot task and stops its queued actions.");
        }
        ComputerUseStatus {
            runtime: biorouter_mcp::computer_use::diagnostics(),
            enabled: true,
            session_id: scope.session.clone(),
            provider: scope.provider.clone(),
            model: scope.model.clone(),
            destination: scope.destination.clone(),
            target: scope.target.clone(),
            disclosure,
            state: if active {
                "active"
            } else if state.activity_id.is_none() {
                "idle"
            } else if state.stopped || !state.requested {
                "stopped"
            } else {
                "approval_required"
            }
            .into(),
            challenge_id: state.challenge.clone(),
            public_model: scope.public_model,
            handoff_required: handoff,
            requested: state.requested,
            activity_id: state.activity_id.clone(),
            grant: live.map(|grant| grant.level.into()),
        }
    }

    /// Call only from a human-authenticated host surface, never a model tool. Allows looking and
    /// control for the request.
    pub async fn approve(
        &self,
        session: &str,
        challenge: &str,
        provider: &SharedProvider,
    ) -> Result<ComputerUseStatus> {
        self.approve_with(session, challenge, ComputerUseGrant::Act, provider)
            .await
    }

    /// [`Self::approve`] with the person's choice of how much to allow (AD-10).
    pub async fn approve_with(
        &self,
        session: &str,
        challenge: &str,
        level: ComputerUseGrant,
        provider: &SharedProvider,
    ) -> Result<ComputerUseStatus> {
        let scope = Self::scope(session, provider).await?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut desktop = desktop().lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            state.task.is_some() && state.requested && !state.stopped,
            "Biorouter Copilot approval requires a live request waiting to use the computer. Ask in this chat first; setup does not grant control."
        );
        ensure!(
            state.scope.as_ref() == Some(&scope)
                && state.challenge == challenge
                && !challenge.is_empty()
                && state.desktop_epoch == desktop.epoch,
            "Biorouter Copilot scope changed. Review the current acknowledgement and allow again."
        );
        ensure!(state.task_binding.as_ref() == Some(&scope), "The model changed during this request. Start a new request before approving Biorouter Copilot.");
        if desktop.lock.is_none() {
            let path = desktop_lock_path()?;
            std::fs::create_dir_all(path.parent().unwrap())?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            let lock = DesktopLock::try_take(file).map_err(|_| anyhow::anyhow!("Biorouter Copilot is busy in another BioRouter process. Stop its task before switching control."))?;
            desktop.lock = Some(Arc::new(lock));
        }
        if let Some((_, cancel)) = desktop.owner.take() {
            cancel.cancel();
        }
        if let Some(grant) = state.grant.take() {
            grant.cancel.cancel();
        }
        let cancel = CancellationToken::new();
        desktop.owner = Some((self.identity.clone(), cancel.clone()));
        desktop.epoch += 1;
        state.desktop_epoch = desktop.epoch;
        state.grant = Some(Grant {
            generation: Uuid::new_v4().to_string(),
            cancel,
            level,
        });
        state.challenge = Uuid::new_v4().to_string();
        state.stopped = false;
        state.requested = true;
        self.changed.notify_waiters();
        Ok(self.describe(&scope, &state, &desktop))
    }

    pub fn revoke(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut desktop = desktop().lock().unwrap_or_else(|e| e.into_inner());
        self.revoke_locked(&mut state, &mut desktop);
    }

    fn revoke_locked(&self, state: &mut State, desktop: &mut Desktop) {
        Self::release(&self.identity, state, desktop);
        state.stopped = true;
        state.requested = false;
        state.challenge = Uuid::new_v4().to_string();
        self.changed.notify_waiters();
    }

    fn release(identity: &str, state: &mut State, desktop: &mut Desktop) {
        let grant = state.grant.take();
        if let Some(grant) = &grant {
            grant.cancel.cancel();
        }
        let mut lease = None;
        if desktop
            .owner
            .as_ref()
            .is_some_and(|(owner, _)| owner == identity)
        {
            desktop.owner = None;
            lease = desktop.lock.take();
            desktop.epoch += 1;
        }
        if let (Some(grant), Some(scope), Ok(runtime)) =
            (grant, &state.scope, tokio::runtime::Handle::try_current())
        {
            let session = scope.session.clone();
            runtime.spawn(async move {
                let _lease = lease;
                biorouter_mcp::computer_use::stop_session(&session, &grant.generation).await;
            });
        }
    }

    /// A permit for a call that needs control.
    pub async fn permit(
        &self,
        session: &str,
        provider: &SharedProvider,
        cancel: &CancellationToken,
    ) -> Result<ComputerUsePermit> {
        self.permit_for(session, provider, ComputerUseGrant::Act, cancel)
            .await
    }

    /// A permit for a call that needs `needed`. Under a look only grant an act call fails at
    /// once with [`LOOK_ONLY_REFUSAL`] and raises no second card (AD-10).
    pub async fn permit_for(
        &self,
        session: &str,
        provider: &SharedProvider,
        needed: ComputerUseGrant,
        cancel: &CancellationToken,
    ) -> Result<ComputerUsePermit> {
        ensure!(!crate::user_surface::no_human_surface(), GuardRefusal::approval(format!("{APPROVAL_REQUIRED}: Biorouter Copilot must run within its approved chat request; an identity-free API call cannot consume a chat's grant")));
        if !self.execution_allowed.load(Ordering::Acquire) {
            return Err(GuardRefusal::mark(ModeForbidsComputerUse.into()));
        }
        let status = self.status(session, provider).await?;
        let (expected_scope, expected_task) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            ensure!(
                state.task.is_some(),
                GuardRefusal::guard("Biorouter Copilot requires an active chat request")
            );
            ensure!(
                !state.stopped,
                GuardRefusal::approval("Biorouter Copilot is stopped. Use the chat's Allow control button to start a new task.")
            );
            ensure!(state.task_binding == state.scope, GuardRefusal::guard("The model changed during this request. Start a new request before using Biorouter Copilot."));
            state.requested = true;
            state.activity_id = state.task.clone();
            (state.scope.clone(), state.task.clone())
        };
        let wait = async {
            loop {
                let notified = self.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    ensure!(
                        !state.stopped,
                        GuardRefusal::approval("Biorouter Copilot was stopped or declined")
                    );
                    ensure!(
                        state.scope == expected_scope,
                        GuardRefusal::approval(
                            "Biorouter Copilot destination changed while awaiting approval"
                        )
                    );
                    ensure!(
                        state.task == expected_task,
                        GuardRefusal::approval(
                            "Biorouter Copilot request changed while awaiting approval"
                        )
                    );
                    if let Some(grant) = state.grant.as_ref().filter(|g| !g.cancel.is_cancelled()) {
                        ensure!(
                            grant.level.covers(needed),
                            GuardRefusal::approval(LOOK_ONLY_REFUSAL)
                        );
                        let desktop = desktop().lock().unwrap_or_else(|e| e.into_inner());
                        ensure!(
                            desktop
                                .owner
                                .as_ref()
                                .is_some_and(|(owner, _)| owner == &self.identity),
                            GuardRefusal::guard(
                                "Biorouter Copilot control belongs to another task"
                            )
                        );
                        return Ok(ComputerUsePermit {
                            generation: grant.generation.clone(),
                            cancel: grant.cancel.clone(),
                            grant: grant.level,
                            lease: desktop.lock.clone(),
                        });
                    }
                }
                tokio::select! {
                    _ = cancel.cancelled() => {
                        self.revoke();
                        return Err(GuardRefusal::approval("Biorouter Copilot cancelled while awaiting consent"));
                    },
                    _ = &mut notified => {}
                }
            }
        };
        match tokio::time::timeout(std::time::Duration::from_secs(900), wait).await {
            Ok(result) => result,
            Err(_) => {
                self.revoke();
                Err(GuardRefusal::approval(format!(
                    "{APPROVAL_REQUIRED}: Timed out waiting for approval. {}",
                    status.disclosure
                )))
            }
        }
    }
}

impl Drop for ComputerUseConsent {
    fn drop(&mut self) {
        self.revoke();
    }
}

pub struct ComputerUseTaskGuard {
    consent: Arc<ComputerUseConsent>,
    task: String,
}

impl Drop for ComputerUseTaskGuard {
    fn drop(&mut self) {
        let mut state = self.consent.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.task.as_deref() == Some(&self.task) {
            let mut desktop = desktop().lock().unwrap_or_else(|e| e.into_inner());
            state.task = None;
            self.consent.revoke_locked(&mut state, &mut desktop);
        }
    }
}

pub struct ComputerUsePermit {
    pub generation: String,
    pub cancel: CancellationToken,
    /// What the person allowed: the wrapper refuses an act call under a look only grant too.
    pub grant: ComputerUseGrant,
    // Keep the OS lock until a cancelled operation has actually settled.
    lease: Option<Arc<DesktopLock>>,
}

impl ComputerUsePermit {
    pub async fn lock(&self) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let _lease = &self.lease;
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => bail!("Biorouter Copilot stopped; no further actions are authorized"),
            guard = action_lock().lock_owned() => Ok(guard),
        }
    }
}

fn desktop_lock_path() -> Result<std::path::PathBuf> {
    #[cfg(test)]
    {
        static TEST_ROOT: OnceLock<tempfile::TempDir> = OnceLock::new();
        Ok(TEST_ROOT
            .get_or_init(|| tempfile::tempdir().unwrap())
            .path()
            .join("computer-use.desktop.lock"))
    }
    #[cfg(not(test))]
    Ok(dirs::data_local_dir()
        .ok_or_else(|| {
            anyhow::anyhow!("Cannot resolve this OS user's desktop ownership directory")
        })?
        .join("BioRouter")
        .join("computer-use.desktop.lock"))
}

pub(crate) fn collect_endpoints(value: &serde_json::Value, endpoints: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                if matches!(key.as_str(), "endpoint" | "base_url" | "host" | "api_base") {
                    if let Some(raw) = value.as_str() {
                        if let Ok(url) = url::Url::parse(raw) {
                            if let Some(host) = url.host_str() {
                                endpoints.push(format!(
                                    "{}://{}{}",
                                    url.scheme(),
                                    host,
                                    url.port().map(|p| format!(":{p}")).unwrap_or_default()
                                ));
                            }
                        }
                    }
                } else {
                    collect_endpoints(value, endpoints);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                collect_endpoints(value, endpoints);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::agents::tool_errors::InnerRefusal;
    use crate::privacy::ProviderTier;
    use crate::providers::base::{Provider, ProviderMetadata, ProviderUsage};

    struct Model(ProviderTier);

    #[async_trait::async_trait]
    impl Provider for Model {
        fn metadata() -> ProviderMetadata {
            ProviderMetadata::empty()
        }
        fn get_name(&self) -> &str {
            "consent-test-model"
        }
        fn get_model_config(&self) -> crate::model::ModelConfig {
            crate::model::ModelConfig::new_or_fail("test")
        }
        fn tier(&self) -> ProviderTier {
            self.0
        }
        async fn complete_with_model(
            &self,
            _: &crate::model::ModelConfig,
            _: &str,
            _: &[crate::conversation::message::Message],
            _: &[rmcp::model::Tool],
        ) -> Result<
            (crate::conversation::message::Message, ProviderUsage),
            crate::providers::errors::ProviderError,
        > {
            unreachable!()
        }
    }

    fn model(tier: ProviderTier) -> SharedProvider {
        Arc::new(tokio::sync::Mutex::new(Some(
            Arc::new(Model(tier)) as Arc<dyn Provider>
        )))
    }

    async fn grant(
        consent: &ComputerUseConsent,
        session: &str,
        provider: &SharedProvider,
    ) -> ComputerUseStatus {
        let needs_binding = consent.state.lock().unwrap().task_binding.is_none();
        if needs_binding {
            consent.bind_task(session, provider).await.unwrap();
        }
        let cancel = CancellationToken::new();
        let mut pending = Box::pin(consent.permit(session, provider, &cancel));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), &mut pending)
                .await
                .is_err()
        );
        let status = consent.status(session, provider).await.unwrap();
        let approved = consent
            .approve(session, &status.challenge_id, provider)
            .await
            .unwrap();
        drop(pending);
        approved
    }

    pub(crate) fn test_serial() -> &'static tokio::sync::Mutex<()> {
        static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        &SERIAL
    }

    #[tokio::test]
    async fn ordinary_requests_never_report_copilot_activity() {
        let consent = Arc::new(ComputerUseConsent::default());
        let provider = model(ProviderTier::Public);
        for _ in 0..3 {
            let task = consent.task_guard();
            consent.bind_task("unused", &provider).await.unwrap();
            let before = consent.status("unused", &provider).await.unwrap();
            assert_eq!(before.state, "idle");
            assert_eq!(before.activity_id, None);
            drop(task);
            let after = consent.status("unused", &provider).await.unwrap();
            assert_eq!(after.state, "idle");
            assert_eq!(after.activity_id, None);
            assert!(consent.state.lock().unwrap().stopped);
        }
    }

    #[tokio::test]
    async fn activity_belongs_to_the_request_and_never_to_another_chat() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let provider = model(ProviderTier::Public);
        let task = consent.task_guard();
        let approved = grant(&consent, "used", &provider).await;
        let activity = approved.activity_id.unwrap();
        drop(task);
        let stopped = consent.status("used", &provider).await.unwrap();
        assert_eq!(stopped.state, "stopped");
        assert_eq!(stopped.activity_id.as_deref(), Some(activity.as_str()));

        let unused = ComputerUseConsent::default();
        assert_eq!(
            unused
                .status("unused", &provider)
                .await
                .unwrap()
                .activity_id,
            None
        );
        assert!(consent.status("unused", &provider).await.is_err());

        let ordinary = consent.task_guard();
        consent.bind_task("used", &provider).await.unwrap();
        drop(ordinary);
        assert_eq!(
            consent
                .status("used", &provider)
                .await
                .unwrap()
                .activity_id
                .as_deref(),
            Some(activity.as_str())
        );
        let _next_task = consent.task_guard();
        let next = grant(&consent, "used", &provider).await;
        assert_ne!(next.activity_id.as_deref(), Some(activity.as_str()));
    }

    #[tokio::test]
    async fn initial_call_waits_then_one_grant_covers_multiple_actions_and_revoke_blocks() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let _task = consent.task_guard();
        let provider = model(ProviderTier::Private);
        consent.bind_task("one", &provider).await.unwrap();
        let cancel = CancellationToken::new();
        let waiting = consent.permit("one", &provider, &cancel);
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), &mut waiting)
                .await
                .is_err()
        );
        let status = consent.status("one", &provider).await.unwrap();
        assert!(status.requested);
        assert!(status
            .disclosure
            .contains("Private classification does not mean on-device"));
        let approved = consent
            .approve("one", &status.challenge_id, &provider)
            .await
            .unwrap();
        assert_eq!(approved.state, "active");
        let first = waiting.await.unwrap();
        let second = consent.permit("one", &provider, &cancel).await.unwrap();
        assert_eq!(first.generation, second.generation);
        for mode in [
            crate::config::BioRouterMode::Auto,
            crate::config::BioRouterMode::Approve,
            crate::config::BioRouterMode::SmartApprove,
        ] {
            consent.set_mode(mode);
            assert_eq!(
                consent
                    .permit("one", &provider, &cancel)
                    .await
                    .unwrap()
                    .generation,
                first.generation
            );
        }
        consent.revoke();
        assert!(first.cancel.is_cancelled());
        assert!(second.lock().await.is_err());
        assert!(consent.permit("one", &provider, &cancel).await.is_err());
    }

    #[tokio::test]
    async fn another_chat_requires_its_own_acknowledgement_and_handoff_cancels_old_grant() {
        let _serial = test_serial().lock().await;
        let private = Arc::new(ComputerUseConsent::default());
        let _private_task = private.task_guard();
        let public = Arc::new(ComputerUseConsent::default());
        let _public_task = public.task_guard();
        let private_model = model(ProviderTier::Private);
        let public_model = model(ProviderTier::Public);
        let cancel = CancellationToken::new();
        grant(&private, "private", &private_model).await;
        let old = private
            .permit("private", &private_model, &cancel)
            .await
            .unwrap();
        public.bind_task("public", &public_model).await.unwrap();
        let pending = public.permit("public", &public_model, &cancel);
        tokio::pin!(pending);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), &mut pending)
                .await
                .is_err()
        );
        let next = public.status("public", &public_model).await.unwrap();
        assert_ne!(next.state, "active");
        assert!(next.handoff_required);
        assert!(next.disclosure.contains("switches control"));
        assert!(public
            .approve("public", "model-invented-approval", &public_model)
            .await
            .is_err());
        public
            .approve("public", &next.challenge_id, &public_model)
            .await
            .unwrap();
        assert!(old.cancel.is_cancelled());
        let current = public
            .permit("public", &public_model, &cancel)
            .await
            .unwrap();
        assert_ne!(old.generation, current.generation);
        assert!(private.status("public", &private_model).await.is_err());
        public.revoke();
        private.revoke();
    }

    #[tokio::test]
    async fn model_rebinding_invalidates_scope_and_stale_acknowledgements() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let _task = consent.task_guard();
        let provider = model(ProviderTier::Private);
        consent.bind_task("chat", &provider).await.unwrap();
        let before = consent.status("chat", &provider).await.unwrap();
        *provider.lock().await = Some(Arc::new(Model(ProviderTier::Public)));
        assert!(consent
            .approve("chat", &before.challenge_id, &provider)
            .await
            .is_err());
        let now = consent.status("chat", &provider).await.unwrap();
        assert!(now.public_model);
        assert_ne!(before.challenge_id, now.challenge_id);
        assert!(now.disclosure.contains("these go to"));
    }

    #[tokio::test]
    async fn same_tier_provider_swap_cannot_authorize_an_old_request() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let _task = consent.task_guard();
        let provider = model(ProviderTier::Public);
        consent.bind_task("chat", &provider).await.unwrap();
        *provider.lock().await = Some(Arc::new(Model(ProviderTier::Public)));
        assert!(consent
            .permit("chat", &provider, &CancellationToken::new())
            .await
            .is_err());
        let status = consent.status("chat", &provider).await.unwrap();
        assert!(!status.requested);
        assert!(consent
            .approve("chat", &status.challenge_id, &provider)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn idle_chat_setup_cannot_hold_a_standing_grant() {
        let _serial = test_serial().lock().await;
        let consent = ComputerUseConsent::default();
        let provider = model(ProviderTier::Public);
        let status = consent.status("chat", &provider).await.unwrap();
        assert!(consent
            .approve("chat", &status.challenge_id, &provider)
            .await
            .is_err());
        assert!(consent
            .permit("chat", &provider, &CancellationToken::new())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn task_completion_revokes_and_os_lease_outlives_active_cancelled_permit() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let provider = model(ProviderTier::Public);
        let task = consent.task_guard();
        grant(&consent, "chat", &provider).await;
        let permit = consent
            .permit("chat", &provider, &CancellationToken::new())
            .await
            .unwrap();
        drop(task);
        assert!(permit.cancel.is_cancelled());
        assert!(
            another_process().is_err(),
            "revocation cannot release ownership while a native call is settling"
        );
        drop(permit);
        tokio::task::yield_now().await;
        let _contender = another_process().unwrap();
        assert_eq!(
            consent.status("chat", &provider).await.unwrap().state,
            "stopped"
        );
    }

    /// Another Biorouter process taking the desktop now, or failing while anybody holds it. What
    /// it takes it gives back by unlocking, so a child another test is starting cannot keep the
    /// desktop from the next test.
    fn another_process() -> std::io::Result<DesktopLock> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(desktop_lock_path().unwrap())
            .unwrap();
        DesktopLock::try_take(file)
    }

    /// What a child another thread is starting holds until its own `exec`: a copy of the open
    /// lock file. Held by the test, so nothing here depends on when a real child starts.
    fn starting_child(permit: &ComputerUsePermit) -> File {
        permit.lease.as_ref().unwrap().0.try_clone().unwrap()
    }

    #[tokio::test]
    async fn the_desktop_is_free_once_the_last_permit_settles_whatever_a_starting_child_holds() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let provider = model(ProviderTier::Public);
        let task = consent.task_guard();
        grant(&consent, "chat", &provider).await;
        let permit = consent
            .permit("chat", &provider, &CancellationToken::new())
            .await
            .unwrap();
        let child = starting_child(&permit);
        drop(task);
        tokio::task::yield_now().await;
        assert!(another_process().is_err(), "the call has not ended");
        drop(permit);
        let _next = another_process().expect("the child's copy must not keep the desktop");
        // The child's copy closes later and takes nothing from the new holder.
        drop(child);
        assert!(another_process().is_err());
    }

    #[tokio::test]
    async fn the_desktop_stays_held_while_any_cancelled_permit_is_settling() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let provider = model(ProviderTier::Public);
        let _task = consent.task_guard();
        grant(&consent, "chat", &provider).await;
        let cancel = CancellationToken::new();
        let first = consent.permit("chat", &provider, &cancel).await.unwrap();
        let last = consent.permit("chat", &provider, &cancel).await.unwrap();
        let child = starting_child(&first);
        consent.revoke();
        tokio::task::yield_now().await;
        assert!(first.cancel.is_cancelled() && last.cancel.is_cancelled());
        drop(child);
        assert!(another_process().is_err(), "a copy closing");
        drop(first);
        assert!(another_process().is_err(), "one of two settling");
        drop(last);
        let _next = another_process().expect("both calls have ended");
    }

    #[tokio::test]
    async fn the_next_approval_waits_for_a_cancelled_call_but_never_for_a_starting_child() {
        let _serial = test_serial().lock().await;
        let old = Arc::new(ComputerUseConsent::default());
        let old_task = old.task_guard();
        let new = Arc::new(ComputerUseConsent::default());
        let _new_task = new.task_guard();
        let provider = model(ProviderTier::Public);
        let cancel = CancellationToken::new();
        grant(&old, "old", &provider).await;
        let permit = old.permit("old", &provider, &cancel).await.unwrap();
        let _child = starting_child(&permit);
        drop(old_task);
        tokio::task::yield_now().await;

        new.bind_task("new", &provider).await.unwrap();
        let mut waiting = Box::pin(new.permit("new", &provider, &cancel));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), &mut waiting)
                .await
                .is_err()
        );
        let asked = new.status("new", &provider).await.unwrap();
        let refused = new.approve("new", &asked.challenge_id, &provider).await;
        assert!(
            refused.unwrap_err().to_string().contains("is busy"),
            "a call that has not ended still has the desktop"
        );
        drop(permit);
        new.approve("new", &asked.challenge_id, &provider)
            .await
            .expect("the desktop is free as soon as that call ends");
        assert!(!waiting.await.unwrap().cancel.is_cancelled());
    }

    #[tokio::test]
    async fn anonymous_api_cannot_wait_for_or_borrow_a_chat_grant_and_chat_mode_cannot_run() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let _task = consent.task_guard();
        let provider = model(ProviderTier::Public);
        let cancel = CancellationToken::new();
        let refused =
            crate::user_surface::without_human_surface(consent.permit("chat", &provider, &cancel))
                .await;
        assert_eq!(
            GuardRefusal::refused(&refused.err().unwrap()),
            Some(InnerRefusal::Approval)
        );
        assert!(!consent.status("chat", &provider).await.unwrap().requested);
        grant(&consent, "chat", &provider).await;
        assert!(crate::user_surface::without_human_surface(
            consent.permit("chat", &provider, &cancel)
        )
        .await
        .is_err());
        consent.set_mode(crate::config::BioRouterMode::Chat);
        let permit = consent.permit("chat", &provider, &cancel).await;
        // What dispatch reads first, before it asks for the permit.
        let status = consent.status("chat", &provider).await;
        for refused in [permit.err().unwrap(), status.err().unwrap()] {
            assert_eq!(GuardRefusal::refused(&refused), Some(InnerRefusal::Guard));
            assert!(refused.downcast_ref::<ModeForbidsComputerUse>().is_some());
        }
    }

    #[tokio::test]
    async fn a_look_only_grant_admits_observation_and_refuses_control_without_a_second_card() {
        let _serial = test_serial().lock().await;
        let provider = model(ProviderTier::Private);
        let consent = Arc::new(ComputerUseConsent::default());
        let _task = consent.task_guard();
        consent.bind_task("chat", &provider).await.unwrap();
        let cancel = CancellationToken::new();
        // The first call of a request is an observation; it raises the card.
        let waiting = consent.permit_for("chat", &provider, ComputerUseGrant::Observe, &cancel);
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut waiting)
                .await
                .is_err()
        );
        let status = consent.status("chat", &provider).await.unwrap();
        assert_eq!(status.state, "approval_required");
        assert_eq!(
            status.grant, None,
            "nothing is allowed while the card waits"
        );
        let approved = consent
            .approve_with(
                "chat",
                &status.challenge_id,
                ComputerUseGrant::Observe,
                &provider,
            )
            .await
            .unwrap();
        // The card and the CLI read what was allowed from the status, not from the button pressed.
        assert_eq!(approved.grant, Some(ComputerUseGrantLevel::Observe));
        let permit = waiting.await.unwrap();
        assert_eq!(permit.grant, ComputerUseGrant::Observe);
        // An act call is refused at once, and the grant stays for looking.
        let refused = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            consent.permit_for("chat", &provider, ComputerUseGrant::Act, &cancel),
        )
        .await
        .expect("no second card: the refusal is immediate")
        .err()
        .unwrap();
        assert_eq!(refused.to_string(), LOOK_ONLY_REFUSAL);
        assert_eq!(
            consent.status("chat", &provider).await.unwrap().state,
            "active"
        );
        assert!(consent
            .permit_for("chat", &provider, ComputerUseGrant::Observe, &cancel)
            .await
            .is_ok());
        assert!(consent.permit("chat", &provider, &cancel).await.is_err());
    }

    #[tokio::test]
    async fn allow_admits_both_and_an_act_call_waiting_on_a_look_only_answer_is_refused() {
        let _serial = test_serial().lock().await;
        let provider = model(ProviderTier::Private);
        let consent = Arc::new(ComputerUseConsent::default());
        let _task = consent.task_guard();
        consent.bind_task("chat", &provider).await.unwrap();
        let cancel = CancellationToken::new();
        let waiting = consent.permit_for("chat", &provider, ComputerUseGrant::Act, &cancel);
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut waiting)
                .await
                .is_err()
        );
        let status = consent.status("chat", &provider).await.unwrap();
        consent
            .approve_with(
                "chat",
                &status.challenge_id,
                ComputerUseGrant::Observe,
                &provider,
            )
            .await
            .unwrap();
        let refused = waiting.await.err().unwrap();
        assert_eq!(refused.to_string(), LOOK_ONLY_REFUSAL);
        assert_eq!(
            GuardRefusal::refused(&refused),
            Some(InnerRefusal::Approval)
        );
        drop(_task);
        let _task = consent.task_guard();
        consent.bind_task("chat", &provider).await.unwrap();
        let approved = grant(&consent, "chat", &provider).await;
        assert_eq!(approved.grant, Some(ComputerUseGrantLevel::Act));
        let permit = consent.permit("chat", &provider, &cancel).await.unwrap();
        assert_eq!(permit.grant, ComputerUseGrant::Act);
        assert!(consent
            .permit_for("chat", &provider, ComputerUseGrant::Observe, &cancel)
            .await
            .is_ok());
        consent.revoke();
        let stopped = consent.status("chat", &provider).await.unwrap();
        assert_eq!(stopped.state, "stopped");
        assert_eq!(stopped.grant, None, "Stop leaves nothing allowed");
    }

    #[test]
    fn the_grant_level_names_the_two_answers_on_the_wire() {
        for (level, wire) in [
            (ComputerUseGrantLevel::Observe, "observe"),
            (ComputerUseGrantLevel::Act, "act"),
        ] {
            assert_eq!(serde_json::to_value(level).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<ComputerUseGrantLevel>(wire.into()).unwrap(),
                level
            );
            let grant: ComputerUseGrant = level.into();
            assert_eq!(grant.as_str(), wire);
            assert_eq!(ComputerUseGrantLevel::from(grant), level);
        }
        assert!(serde_json::from_value::<ComputerUseGrantLevel>("control".into()).is_err());
    }

    #[test]
    fn grants_are_classified_by_the_shared_table_and_secrets_are_never_typed() {
        let args = |value: serde_json::Value| value.as_object().cloned().unwrap();
        assert_eq!(
            grant_for_call("computercontroller__get_app_state", None),
            ComputerUseGrant::Observe
        );
        assert_eq!(
            grant_for_call("computercontroller__click", None),
            ComputerUseGrant::Act
        );
        assert_eq!(
            grant_for_call("computercontroller__drag", None),
            ComputerUseGrant::Act
        );
        assert_eq!(
            grant_for_call(
                "computercontroller__perform_secondary_action",
                Some(&args(serde_json::json!({"ref":"@s1:e1","action":"expand"})))
            ),
            ComputerUseGrant::Observe
        );
        assert_eq!(TOOLS.len(), 13);
        for tool in ["find_elements", "wait_for", "open_app"] {
            assert!(is_computer_use_tool(&format!("computercontroller__{tool}")));
        }
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n-----END OPENSSH PRIVATE KEY-----";
        for tool in [
            "computercontroller__type_text",
            "computercontroller__set_value",
        ] {
            let field = if tool.ends_with("type_text") {
                "text"
            } else {
                "value"
            };
            let refused = refuse_secret_text(tool, Some(&args(serde_json::json!({ field: key }))))
                .unwrap_err()
                .to_string();
            assert!(refused.contains("looks like a secret"), "{refused}");
            assert!(refuse_secret_text(
                tool,
                Some(&args(serde_json::json!({ field: "a quarterly report" })))
            )
            .is_ok());
        }
        assert!(refuse_secret_text("computercontroller__click", None).is_ok());
    }

    #[tokio::test]
    async fn declining_a_pending_request_wakes_it_without_running() {
        let _serial = test_serial().lock().await;
        let consent = Arc::new(ComputerUseConsent::default());
        let _task = consent.task_guard();
        let provider = model(ProviderTier::Private);
        consent.bind_task("chat", &provider).await.unwrap();
        let cancel = CancellationToken::new();
        let waiting = consent.permit("chat", &provider, &cancel);
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), &mut waiting)
                .await
                .is_err()
        );
        consent.revoke();
        let declined = tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
            .await
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(
            GuardRefusal::refused(&declined),
            Some(InnerRefusal::Approval)
        );
    }
    #[test]
    fn where_nobody_can_answer_the_card_copilot_is_not_offered_and_no_card_is_raised() {
        let names = |available: bool| {
            let mut tools: Vec<rmcp::model::Tool> = [
                "computercontroller__click",
                "computercontroller__list_apps",
                "developer__shell",
            ]
            .into_iter()
            .map(|name| rmcp::model::Tool::new(name, "test tool", serde_json::Map::new()))
            .collect();
            withhold_where_nobody_can_approve(available, &mut tools);
            tools
                .into_iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), ["developer__shell"]);
        assert_eq!(names(true).len(), 3);
        let refusal = refuse_without_an_approver(false).unwrap_err().to_string();
        assert_eq!(refusal, NO_APPROVER);
        assert!(refusal.contains("--computer-use-approval"));
        assert!(refuse_without_an_approver(true).is_ok());
        // A process that never publishes (the CLI, which asks at its own prompt) keeps Copilot.
        assert!(consent_available());
    }

    #[test]
    fn only_reviewed_builtin_identity_uses_computer_consent() {
        for name in TOOLS {
            assert!(is_computer_use_tool(&format!("computercontroller__{name}")));
        }
        for name in [
            "agentdrafter__list_apps",
            "list_apps",
            "developer__screen_capture",
            "computercontroller__computer_control",
            "computercontroller__automation_script",
        ] {
            assert!(!is_computer_use_tool(name));
        }
    }

    #[test]
    fn computer_use_clients_are_never_generically_pooled() {
        let config = crate::agents::ExtensionConfig::Builtin {
            name: "computercontroller".into(),
            description: String::new(),
            display_name: None,
            timeout: None,
            bundled: Some(true),
            available_tools: vec![],
        };
        assert!(config
            .pool_key(std::path::Path::new("/same-working-directory"))
            .is_none());
    }

    #[test]
    fn endpoint_disclosure_does_not_expose_credentials_or_query() {
        let mut endpoints = Vec::new();
        collect_endpoints(
            &serde_json::json!({"endpoint":"https://user:secret@example.com:8443/api?token=secret"}),
            &mut endpoints,
        );
        assert_eq!(endpoints, ["https://example.com:8443"]);
    }

    #[tokio::test]
    async fn revoked_permit_cannot_acquire_desktop() {
        let permit = ComputerUsePermit {
            generation: "test".into(),
            cancel: CancellationToken::new(),
            grant: ComputerUseGrant::Act,
            lease: None,
        };
        permit.cancel.cancel();
        assert!(permit.lock().await.is_err());
    }
}
