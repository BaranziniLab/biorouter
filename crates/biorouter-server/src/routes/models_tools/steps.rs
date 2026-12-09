//! `models__change install` and `sign_in`: the step cards (Models design, "Step cards for
//! installs and sign-in", PR 5).
//!
//! The model names a target from a closed list and nothing else. The card carries only what
//! the daemon reads from its own install spec (`biorouter::system`): the tool's name, whether
//! its command needs `sudo`, a download page, and its own command for a terminal. On the
//! desktop the card asks the app for the command it will run and shows that, so what the
//! card shows is what runs, and it runs only after the person's click. Signing in stays the
//! person's own act in their own terminal.
//!
//! The parked call learns the result the way a Crew step does: it probes for the tool every
//! few seconds, on the daemon's computer, which is the computer that will run the provider,
//! and withdraws the card once the probe finds it. Nothing a card sends back can mean "done"
//! (`UserActionRequest::ModelStep` accepts no success), so a forged answer installs nothing
//! and proves nothing.

use std::future::Future;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use biorouter::conversation::message::{ModelInstallTarget, ModelSignInAgent, ModelStepRequest};
use biorouter::model_setup::tool_host::{self, ModelsToolCall};
use biorouter::model_setup::CheckTarget;
use biorouter::pending_user_action::{user_proof_available, UserActionOutcome, UserActionRequest};
use biorouter::providers::coding_agent::accounts::{self, CodingAgentAccountState};
use biorouter::providers::coding_agent::catalog as coding_agent_catalog;
use biorouter::providers::coding_agent::discovery::{self, AuthState, CodingAgentKind};
use biorouter::system::DependencyStatus;
use serde_json::{json, Value};

use super::ChatModelsHost;
use crate::routes::crew_tools::within_call;

/// How long a step card waits for the person: long enough for an installer to run or a
/// browser sign-in to finish.
pub(crate) const STEP_TTL: Duration = Duration::from_secs(15 * 60);
/// How often a waiting call probes for the tool.
const PROBE_EVERY: Duration = Duration::from_secs(3);

/// Said when the person dismissed an install card.
pub const INSTALL_DISMISSED: &str = "The person closed the card. Nothing was installed.";
/// Said when the person dismissed a sign-in card.
pub const SIGN_IN_DISMISSED: &str = "The person closed the card. Nothing was signed in.";
/// Said when the chat was stopped while a step card was open.
pub const STEP_STOPPED: &str = "The chat was stopped, so the card closed.";
/// Said for a target outside the closed list.
pub const NOT_A_TARGET: &str =
    "install takes one of these targets: claude_code, codex, ollama or node.";
/// Said for an agent outside the closed list.
pub const NOT_AN_AGENT: &str = "sign_in takes one of these agents: claude_code or codex.";
/// Said for an `account` that is not a stored Claude Code or Codex account.
pub const NOT_AN_ACCOUNT: &str =
    "sign_in takes a Claude Code or Codex account id (claude_code@lab); use agent for the main account.";

/// How a step card ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StepEnd {
    /// The probe found the step done, and the card was withdrawn.
    Done,
    /// The person dismissed it.
    Dismissed,
    /// The chat was stopped.
    Stopped,
    /// Nobody finished it before its time ran out.
    TimedOut,
    /// It could not be put to a person.
    NotShown,
}

/// Park `step` in the call's chat and wait for it to end, probing with `done` every few
/// seconds: until the probe answers true (the card is withdrawn), the person dismisses it,
/// the chat stops, or [`STEP_TTL`] passes (never past a bridged call's deadline).
pub(crate) async fn wait_for_step<F, Fut>(
    call: &ModelsToolCall,
    step: ModelStepRequest,
    probe_every: Duration,
    done: F,
) -> StepEnd
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    if biorouter::user_surface::no_human_surface() || !user_proof_available() {
        return StepEnd::NotShown;
    }
    park_and_probe(call, step, within_call(STEP_TTL), probe_every, done).await
}

/// [`wait_for_step`] once a person can be asked: park the card for at most `ttl` and probe.
async fn park_and_probe<F, Fut>(
    call: &ModelsToolCall,
    step: ModelStepRequest,
    ttl: Duration,
    probe_every: Duration,
    mut done: F,
) -> StepEnd
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    if ttl.is_zero() || call.cancel.is_cancelled() {
        return StepEnd::NotShown;
    }
    let withdraw = call.cancel.child_token();
    let parked = call.approvals.park(
        Some(&call.session_id),
        None,
        UserActionRequest::ModelStep(step),
    );
    let ended = parked.wait(ttl, Some(&withdraw));
    tokio::pin!(ended);
    loop {
        tokio::select! {
            outcome = &mut ended => {
                return match outcome {
                    UserActionOutcome::TimedOut => StepEnd::TimedOut,
                    UserActionOutcome::Failed { .. } => StepEnd::NotShown,
                    UserActionOutcome::Cancelled if call.cancel.is_cancelled() => StepEnd::Stopped,
                    UserActionOutcome::Cancelled if withdraw.is_cancelled() => StepEnd::Done,
                    // A model step accepts no other outcome; were one delivered, it would
                    // still mean nothing was done.
                    _ => StepEnd::Dismissed,
                };
            }
            () = tokio::time::sleep(probe_every) => {
                if done().await {
                    withdraw.cancel();
                }
            }
        }
    }
}

/// `system::status_of(name)`, off the async runtime: a probe spawns the tool.
pub(crate) async fn tool_status(name: &'static str) -> Option<DependencyStatus> {
    tokio::task::spawn_blocking(move || biorouter::system::status_of(name))
        .await
        .ok()
        .flatten()
}

/// [`tool_status`] with the longer budget of a second look
/// ([`biorouter::system::SLOW_PROBE_TIMEOUT`]).
async fn tool_status_slowly(name: &'static str) -> Option<DependencyStatus> {
    tokio::task::spawn_blocking(move || {
        biorouter::system::status_of_within(name, biorouter::system::SLOW_PROBE_TIMEOUT)
    })
    .await
    .ok()
    .flatten()
}

/// Whether an install target is on this computer, once a version check that did not answer
/// has had its second chance.
#[derive(Debug)]
enum Presence {
    /// Installed. `version` is `None` when only the file was found.
    Installed { version: Option<String> },
    /// The version check answered, and the tool is not here: the install card may be raised.
    Missing(DependencyStatus),
    /// Still no answer: say so, and raise no card.
    Unknown(DependencyStatus),
}

/// Settle `first`, the usual version check. When it did not answer in time (a cold npm shim
/// on a busy machine, M5-3 of checkpoint 2's preview 2), look again with `retry`'s longer
/// budget, and then count a coding agent's resolved binary (`resolved`, the same
/// `discovery::resolve_configured` the provider rows read as installed) as installed. Only
/// when neither answers is it unknown. A timeout never becomes `Missing`, so it never raises
/// an install card.
async fn settle_presence<R, Fut>(
    first: DependencyStatus,
    retry: R,
    resolved: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Presence
where
    R: FnOnce() -> Fut,
    Fut: Future<Output = Option<DependencyStatus>>,
{
    if first.installed {
        return Presence::Installed {
            version: first.version,
        };
    }
    if !first.timed_out {
        return Presence::Missing(first);
    }
    let again = retry().await.unwrap_or(first);
    if again.installed {
        return Presence::Installed {
            version: again.version,
        };
    }
    if !again.timed_out {
        return Presence::Missing(again);
    }
    if resolved().is_some_and(|path| path.is_file()) {
        return Presence::Installed { version: None };
    }
    Presence::Unknown(again)
}

/// The coding agent an install target or sign-in agent names.
fn coding_agent(target: ModelInstallTarget) -> Option<CodingAgentKind> {
    match target {
        ModelInstallTarget::ClaudeCode => Some(CodingAgentKind::ClaudeCode),
        ModelInstallTarget::Codex => Some(CodingAgentKind::Codex),
        ModelInstallTarget::Ollama | ModelInstallTarget::Node => None,
    }
}

/// What changes once a target is installed: a coding agent's model list is read again
/// (PR A's catalog), and the stored checks of what it serves no longer hold.
pub(crate) fn after_install(target: ModelInstallTarget) {
    if let Some(kind) = coding_agent(target) {
        coding_agent_catalog::invalidate_kind(kind);
        biorouter::model_setup::changed(
            &CheckTarget::chat(kind.provider_id(), None),
            "a coding agent CLI was installed",
        );
    } else if target == ModelInstallTarget::Ollama {
        biorouter::model_setup::changed(&CheckTarget::chat("ollama", None), "Ollama was installed");
    }
}

/// The step card for `status`, from the daemon's own spec.
pub(crate) fn install_step(
    target: ModelInstallTarget,
    status: &DependencyStatus,
) -> ModelStepRequest {
    ModelStepRequest::Install {
        target,
        display_name: status.display_name.clone(),
        requires_sudo: status.requires_sudo,
        download_url: status.download_url.clone(),
        command_for_server: status.install_command.clone(),
    }
}

/// Where to install `status` when no card can be shown: the daemon's own command, or its
/// download page.
fn install_elsewhere(status: &DependencyStatus) -> String {
    match (&status.install_command, &status.download_url) {
        (Some(command), _) => format!(
            "No card could be shown here, so nothing was installed. To install {}, run `{command}` in a terminal on this computer.",
            status.display_name
        ),
        (None, Some(url)) => format!(
            "No card could be shown here, so nothing was installed. Download {} from {url}.",
            status.display_name
        ),
        (None, None) => format!(
            "No card could be shown here, so nothing was installed. {} has no install command for this system.",
            status.display_name
        ),
    }
}

fn agent_kind(agent: ModelSignInAgent) -> CodingAgentKind {
    match agent {
        ModelSignInAgent::ClaudeCode => CodingAgentKind::ClaudeCode,
        ModelSignInAgent::Codex => CodingAgentKind::Codex,
    }
}

/// Signed in, on a subscription or with an API key: the sign-in step's card closes either way,
/// so a person who has only an API key is not left waiting. Only a subscription is a signed-in
/// coding agent for Biorouter ([`sign_in_answer`]).
fn signed_in(auth: &AuthState) -> bool {
    matches!(
        auth,
        AuthState::SignedInSubscription { .. } | AuthState::SignedInWithApiKey
    )
}

/// What a coding agent signed in with an API key is told: Biorouter's provider for it runs only
/// on the person's subscription and refuses an API-key sign-in
/// (`coding_agent::unavailable_error`).
fn api_key_note(display_name: &str, login_command: &str) -> String {
    format!(
        "{display_name} is signed in with an API key, which Biorouter's {display_name} provider \
         cannot use: it runs only on your subscription. To use it, run `{login_command}` in a \
         terminal and sign in with your subscription."
    )
}

/// The answer to `sign_in {agent}` for the CLI's sign-in `auth`: `signed_in` only on a
/// subscription, and an API-key sign-in says so with [`api_key_note`].
fn sign_in_answer(kind: CodingAgentKind, auth: &AuthState, login_command: &str) -> Value {
    let mut answer = json!({
        "agent": kind.provider_id(),
        "signed_in": auth.is_subscription(),
        "subscription": auth.is_subscription(),
    });
    if matches!(auth, AuthState::SignedInWithApiKey) {
        answer["signed_in_with_api_key"] = json!(true);
        answer["note"] = json!(api_key_note(kind.display_name(), login_command));
    }
    answer
}

/// The answer to `sign_in {account}` for one stored account: its state, plan and hint, never the
/// address or the folder. An account signed in with an API key is told, as the main account is,
/// that Biorouter's provider cannot use it.
fn account_answer(row: accounts::CodingAgentAccount) -> Value {
    let mut answer = json!({
        "account": row.account,
        "state": row.state,
        "plan": row.plan,
        "account_hint": row.hint,
        "same_account_as": row.same_account_as,
    });
    if row.state == CodingAgentAccountState::SignedInApiKey {
        answer["note"] = json!(api_key_note(&row.display_name, &row.login_command));
    }
    answer
}

impl ChatModelsHost {
    /// `install {target}`: the install step card, then a probe until the tool is found.
    pub(super) async fn install(&self, call: &ModelsToolCall) -> Result<Value> {
        let raw = tool_host::param_str(&call.params, "target")?;
        let target =
            ModelInstallTarget::from_id(raw.trim()).ok_or_else(|| anyhow!(NOT_A_TARGET))?;
        let name = target.spec_name();
        let first = tool_status(name)
            .await
            .ok_or_else(|| anyhow!("Biorouter has no install entry for {}.", target.id()))?;
        let kind = coding_agent(target);
        let status = match settle_presence(
            first,
            || tool_status_slowly(name),
            || kind.and_then(discovery::resolve_configured),
        )
        .await
        {
            Presence::Installed { version } => {
                return Ok(json!({
                    "target": target.id(),
                    "installed": true,
                    "already_installed": true,
                    "version": version,
                }));
            }
            Presence::Missing(status) => status,
            // A version check that did not answer did not show the tool is missing, and a
            // card offering to install what may already be here would be the wrong ask.
            Presence::Unknown(status) => bail!(
                "Biorouter could not tell whether {} is installed: its version check did not answer in time. Nothing was installed. Ask again in a moment.",
                status.display_name
            ),
        };
        if let Some(progress) = &call.progress {
            progress.say(
                format!("Waiting for {} to be installed", status.display_name),
                &[],
            );
        }
        let step = install_step(target, &status);
        let end = wait_for_step(call, step, PROBE_EVERY, || async move {
            tool_status(name)
                .await
                .is_some_and(|status| status.installed)
        })
        .await;
        match end {
            StepEnd::Done => {
                after_install(target);
                let version = tool_status(name).await.and_then(|status| status.version);
                Ok(json!({
                    "target": target.id(),
                    "installed": true,
                    "version": version,
                }))
            }
            StepEnd::Dismissed => bail!(INSTALL_DISMISSED),
            StepEnd::Stopped => bail!("{STEP_STOPPED} Nothing was installed."),
            StepEnd::TimedOut => bail!(
                "{} was not found before the card's time ran out, so it closed. If its installer is still running, ask again once it ends.",
                status.display_name
            ),
            StepEnd::NotShown => bail!(install_elsewhere(&status)),
        }
    }

    /// `sign_in {agent}`: the sign-in step card, then a probe until the CLI says it is signed
    /// in. The person signs in with the vendor's own command in their own terminal.
    pub(super) async fn sign_in(&self, call: &ModelsToolCall) -> Result<Value> {
        if let Some(account) = call.params.get("account").and_then(Value::as_str) {
            return self.sign_in_account(call, account.trim()).await;
        }
        let raw = tool_host::param_str(&call.params, "agent")?;
        let agent: ModelSignInAgent =
            serde_json::from_value(json!(raw.trim())).map_err(|_| anyhow!(NOT_AN_AGENT))?;
        let kind = agent_kind(agent);
        let now = discovery::probe(kind).await;
        if now.path.is_none() {
            bail!(
                "{} is not installed. Use models__change install with target {} first.",
                kind.display_name(),
                kind.provider_id()
            );
        }
        if signed_in(&now.auth) {
            let mut answer = sign_in_answer(kind, &now.auth, &now.login_command);
            answer["already_signed_in"] = json!(now.auth.is_subscription());
            return Ok(answer);
        }
        if let Some(progress) = &call.progress {
            progress.say(
                format!("Waiting for you to sign in to {}", kind.display_name()),
                &[],
            );
        }
        let since = std::time::Instant::now();
        let end = wait_for_step(
            call,
            ModelStepRequest::SignIn {
                agent,
                account: None,
            },
            PROBE_EVERY,
            || async move { signed_in(&discovery::probe(kind).await.auth) },
        )
        .await;
        match end {
            StepEnd::Done => {
                coding_agent_catalog::observed_signed_in(kind, None, since);
                coding_agent_catalog::invalidate_kind(kind);
                biorouter::model_setup::changed(
                    &CheckTarget::chat(kind.provider_id(), None),
                    "a coding agent signed in",
                );
                let auth = discovery::probe(kind).await.auth;
                Ok(sign_in_answer(kind, &auth, &now.login_command))
            }
            StepEnd::Dismissed => bail!(SIGN_IN_DISMISSED),
            StepEnd::Stopped => bail!("{STEP_STOPPED} Nothing was signed in."),
            StepEnd::TimedOut => bail!(
                "{} did not report a sign-in before the card's time ran out, so it closed.",
                kind.display_name()
            ),
            StepEnd::NotShown => bail!(
                "No card could be shown here. To sign in to {}, run `{}` in a terminal on this computer.",
                kind.display_name(),
                now.login_command
            ),
        }
    }

    /// `sign_in {account}`: the same step card for one stored Claude Code or Codex account,
    /// waiting on a probe of that account's folder only. Returns the state, plan and hint,
    /// never the address or the folder.
    pub(super) async fn sign_in_account(
        &self,
        call: &ModelsToolCall,
        account: &str,
    ) -> Result<Value> {
        let (provider, _) =
            biorouter::providers::provider_profiles::parse_profile_selector(account)
                .ok()
                .flatten()
                .ok_or_else(|| anyhow!(NOT_AN_ACCOUNT))?;
        let kind =
            CodingAgentKind::from_provider_id(provider).ok_or_else(|| anyhow!(NOT_AN_ACCOUNT))?;
        let agent = match kind {
            CodingAgentKind::ClaudeCode => ModelSignInAgent::ClaudeCode,
            CodingAgentKind::Codex => ModelSignInAgent::Codex,
        };
        let now = accounts::probe_status(account)
            .await
            .map_err(|error| anyhow!(error.to_string()))?;
        match now.state {
            CodingAgentAccountState::NotInstalled => bail!(
                "{} is not installed. Use models__change install with target {} first.",
                kind.display_name(),
                kind.provider_id()
            ),
            CodingAgentAccountState::SignedIn | CodingAgentAccountState::SignedInApiKey => {
                let subscription = now.state == CodingAgentAccountState::SignedIn;
                let mut answer = account_answer(now);
                answer["already_signed_in"] = json!(subscription);
                return Ok(answer);
            }
            _ => {}
        }
        if let Some(progress) = &call.progress {
            progress.say(
                format!("Waiting for you to sign in to {}", now.display_name),
                &[],
            );
        }
        let since = std::time::Instant::now();
        let id = account.to_string();
        let end = wait_for_step(
            call,
            ModelStepRequest::SignIn {
                agent,
                account: Some(account.to_string()),
            },
            PROBE_EVERY,
            move || {
                let id = id.clone();
                async move {
                    accounts::probe_status(&id).await.is_ok_and(|row| {
                        matches!(
                            row.state,
                            CodingAgentAccountState::SignedIn
                                | CodingAgentAccountState::SignedInApiKey
                        )
                    })
                }
            },
        )
        .await;
        match end {
            StepEnd::Done => {
                let home = biorouter::providers::provider_profiles::get_profile(account)
                    .ok()
                    .and_then(|profile| profile.native_home());
                coding_agent_catalog::observed_signed_in(kind, home.as_deref(), since);
                coding_agent_catalog::invalidate_for(kind, home.as_deref());
                biorouter::model_setup::changed(
                    &CheckTarget::chat(account, None),
                    "a coding agent account signed in",
                );
                accounts::invalidate(account);
                let row = accounts::probe_status(account)
                    .await
                    .map_err(|error| anyhow!(error.to_string()))?;
                Ok(account_answer(row))
            }
            StepEnd::Dismissed => bail!(SIGN_IN_DISMISSED),
            StepEnd::Stopped => bail!("{STEP_STOPPED} Nothing was signed in."),
            StepEnd::TimedOut => bail!(
                "{} did not report a sign-in before the card's time ran out, so it closed.",
                now.display_name
            ),
            StepEnd::NotShown => bail!(
                "No card could be shown here. To sign in to {}, run `{}` in a terminal on this computer.",
                now.display_name,
                now.login_command
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::model_setup::tool_host::ModelsTool;
    use biorouter::pending_user_action::{PendingUserActions, ResolveOutcome};
    use biorouter::privacy::CallCapability;
    use biorouter::session::SessionManager;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn call(approvals: Arc<PendingUserActions>, dir: &std::path::Path) -> ModelsToolCall {
        ModelsToolCall {
            tool: ModelsTool::Change,
            action: "install".into(),
            params: json!({"target": "codex"}),
            session_id: "a-chat".into(),
            tool_call_id: None,
            capability: CallCapability::public_enforced(),
            cancel: CancellationToken::new(),
            approvals,
            sessions: Arc::new(SessionManager::new(dir.to_path_buf())),
            progress: None,
        }
    }

    /// Long enough that no test here ends by its card's time running out.
    const TEST_TTL: Duration = Duration::from_secs(60);

    fn codex_step() -> ModelStepRequest {
        ModelStepRequest::Install {
            target: ModelInstallTarget::Codex,
            display_name: "Codex".into(),
            requires_sudo: false,
            download_url: None,
            command_for_server: Some("npm install -g @openai/codex@latest".into()),
        }
    }

    /// The probe, not the card, says the step is done: the card is withdrawn the moment the
    /// tool is found, and only then.
    #[tokio::test]
    async fn a_step_ends_done_when_the_probe_finds_the_tool() {
        let dir = tempfile::tempdir().unwrap();
        let approvals = Arc::new(PendingUserActions::default());
        let call = call(Arc::clone(&approvals), dir.path());
        let probes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&probes);
        let end = park_and_probe(
            &call,
            codex_step(),
            TEST_TTL,
            Duration::from_millis(20),
            move || {
                let counted = Arc::clone(&counted);
                async move { counted.fetch_add(1, Ordering::SeqCst) >= 2 }
            },
        )
        .await;
        assert_eq!(end, StepEnd::Done);
        assert!(probes.load(Ordering::SeqCst) >= 3);
    }

    /// Dismissing the card ends the wait as Dismissed, and a forged success is refused.
    #[tokio::test]
    async fn a_dismissed_step_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let approvals = Arc::new(PendingUserActions::default());
        let call = call(Arc::clone(&approvals), dir.path());
        let waiting = park_and_probe(
            &call,
            codex_step(),
            TEST_TTL,
            Duration::from_secs(3600),
            || async { false },
        );
        let dismiss = async {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let cards = approvals.pending_cards_for_session("a-chat");
                if let Some(id) = cards
                    .iter()
                    .find_map(biorouter::pending_user_action::ephemeral_card_id)
                {
                    assert_eq!(
                        approvals.dismiss_model_step("a-chat", id),
                        ResolveOutcome::Delivered
                    );
                    return;
                }
            }
        };
        let (end, ()) = tokio::join!(waiting, dismiss);
        assert_eq!(end, StepEnd::Dismissed);
    }

    /// Stop ends the card as Stopped, never as done.
    #[tokio::test]
    async fn a_stopped_chat_ends_the_step_as_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let approvals = Arc::new(PendingUserActions::default());
        let call = call(Arc::clone(&approvals), dir.path());
        let stop = call.cancel.clone();
        let waiting = park_and_probe(
            &call,
            codex_step(),
            TEST_TTL,
            Duration::from_secs(3600),
            || async { false },
        );
        let stopping = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            stop.cancel();
        };
        let (end, ()) = tokio::join!(waiting, stopping);
        assert_eq!(end, StepEnd::Stopped);
    }

    /// Nobody finished the step before its time ran out: the card closes and nothing is done,
    /// and a call with no time left (a bridged call at its deadline) shows no card at all.
    #[tokio::test]
    async fn a_step_nobody_finishes_times_out_and_one_with_no_time_is_not_shown() {
        let dir = tempfile::tempdir().unwrap();
        let approvals = Arc::new(PendingUserActions::default());
        let call = call(Arc::clone(&approvals), dir.path());
        let end = park_and_probe(
            &call,
            codex_step(),
            Duration::from_millis(80),
            Duration::from_millis(10),
            || async { false },
        )
        .await;
        assert_eq!(end, StepEnd::TimedOut);
        let end = park_and_probe(&call, codex_step(), Duration::ZERO, PROBE_EVERY, || async {
            true
        })
        .await;
        assert_eq!(end, StepEnd::NotShown);
        assert!(approvals.pending_cards_for_session("a-chat").is_empty());
    }

    fn codex_status(installed: bool, timed_out: bool, version: Option<&str>) -> DependencyStatus {
        DependencyStatus {
            name: "codex".into(),
            display_name: "Codex".into(),
            installed,
            timed_out,
            version: version.map(str::to_string),
            required: false,
            purpose: String::new(),
            doc_url: String::new(),
            install_command: Some("npm install -g @openai/codex@latest".into()),
            requires_sudo: false,
            download_url: None,
        }
    }

    /// M5-3 of checkpoint 2's preview 2: on a busy machine the first version check of an
    /// installed CLI did not answer in time, and the chat said it could not tell. The second,
    /// longer look answers installed, with no card.
    #[tokio::test]
    async fn a_timed_out_check_is_retried_with_a_longer_budget() {
        let retries = AtomicUsize::new(0);
        let counted = &retries;
        let presence = settle_presence(
            codex_status(false, true, None),
            move || async move {
                counted.fetch_add(1, Ordering::SeqCst);
                Some(codex_status(true, false, Some("codex-cli 0.174.0")))
            },
            || panic!("a second look that answered needs no file lookup"),
        )
        .await;
        assert!(
            matches!(&presence, Presence::Installed { version: Some(v) } if v == "codex-cli 0.174.0"),
            "{presence:?}"
        );
        assert_eq!(retries.load(Ordering::SeqCst), 1);
    }

    /// When even the longer look does not answer, a resolved binary on disk is installed: the
    /// same file the provider rows read as installed.
    #[tokio::test]
    async fn a_resolved_binary_counts_as_installed_when_no_check_answers() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("codex");
        std::fs::write(&shim, "#!/bin/sh\nsleep 60\n").unwrap();
        let presence = settle_presence(
            codex_status(false, true, None),
            || async { Some(codex_status(false, true, None)) },
            || Some(shim.clone()),
        )
        .await;
        assert!(
            matches!(presence, Presence::Installed { version: None }),
            "{presence:?}"
        );
    }

    /// No answer and no file: unknown, never missing, so no install card is raised.
    #[tokio::test]
    async fn no_answer_and_no_file_is_unknown_and_never_missing() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("codex");
        for resolved in [None, Some(gone)] {
            let presence = settle_presence(
                codex_status(false, true, None),
                || async { Some(codex_status(false, true, None)) },
                move || resolved,
            )
            .await;
            assert!(
                matches!(presence, Presence::Unknown(_)),
                "a timeout must not raise an install card: {presence:?}"
            );
        }
    }

    /// An answer is taken as it is: installed needs no second look, and a check that answered
    /// "not here" (first or second time) may raise the card.
    #[tokio::test]
    async fn an_answered_check_is_taken_as_it_is() {
        let presence = settle_presence(
            codex_status(true, false, Some("codex-cli 0.174.0")),
            || async { panic!("an answered check needs no second look") },
            || panic!("an answered check needs no file lookup"),
        )
        .await;
        assert!(matches!(presence, Presence::Installed { .. }));
        let presence = settle_presence(
            codex_status(false, false, None),
            || async { panic!("an answered check needs no second look") },
            || panic!("an answered check needs no file lookup"),
        )
        .await;
        assert!(matches!(presence, Presence::Missing(_)));
        let presence = settle_presence(
            codex_status(false, true, None),
            || async { Some(codex_status(false, false, None)) },
            || panic!("a second look that answered needs no file lookup"),
        )
        .await;
        assert!(matches!(presence, Presence::Missing(_)));
    }

    #[test]
    fn the_install_card_carries_the_daemons_own_spec() {
        let status = DependencyStatus {
            name: "ollama".into(),
            display_name: "Ollama".into(),
            installed: false,
            timed_out: false,
            version: None,
            required: false,
            purpose: String::new(),
            doc_url: String::new(),
            install_command: None,
            requires_sudo: false,
            download_url: Some("https://ollama.com/download".into()),
        };
        let step = install_step(ModelInstallTarget::Ollama, &status);
        assert_eq!(
            step,
            ModelStepRequest::Install {
                target: ModelInstallTarget::Ollama,
                display_name: "Ollama".into(),
                requires_sudo: false,
                download_url: Some("https://ollama.com/download".into()),
                command_for_server: None,
            }
        );
        assert!(install_elsewhere(&status).contains("https://ollama.com/download"));
    }
}
