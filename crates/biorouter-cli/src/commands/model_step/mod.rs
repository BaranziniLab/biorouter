//! A model setup step card in a terminal chat on the shared daemon (`biorouter session
//! --shared-daemon`, `session send`, `session attach`): installing Claude Code, Codex, Ollama or
//! Node, or signing in to a coding agent, opened by `models__change install` or `sign_in`
//! (Models design, "Step cards for installs and sign-in").
//!
//! The install command comes from this CLI's own `biorouter::system` spec, never from the card,
//! and runs only when the person answers y, with this terminal's input and output, so the
//! vendor's installer can ask what it asks. A command that needs `sudo`, or a tool that installs
//! from a download page, is printed for the person to take. Signing in is the person's own act
//! in another terminal: the card prints the vendor's command and the chat waits.
//!
//! The card is never answered as done. The daemon probes for the tool every few seconds and
//! takes the card down when it finds it; a person who declines dismisses it
//! (`POST /action-required/model-step/dismiss`), so the chat carries on without waiting.

use crate::daemon_client::CrewClient;
use anyhow::Result;
use biorouter::conversation::message::{ModelSignInAgent, ModelStepRequest};
use biorouter::providers::coding_agent::discovery::CodingAgentKind;
use biorouter::providers::provider_profiles::{account_label_for, parse_profile_selector};
use biorouter::system::DependencyStatus;
use serde_json::json;
use std::io::{IsTerminal, Write};
use zeroize::Zeroizing;

/// The chat a model step card arrived in.
pub(crate) struct StepSurface<'a> {
    /// The shared daemon, with the person's proof.
    pub(crate) client: &'a CrewClient,
    /// The chat the card is in.
    pub(crate) session_id: &'a str,
    /// The card's ID, which a dismissal posts back.
    pub(crate) card_id: &'a str,
}

/// What a model step needs of this terminal and the shared daemon. A trait so a test can stand
/// in for every part of it, an installer included.
pub(crate) trait StepHost {
    /// This computer's install spec for `name` (`biorouter::system::status_of`).
    async fn status(&self, name: &'static str) -> Option<DependencyStatus>;
    /// Whether a person can answer here, and an installer can ask them what it asks.
    fn terminal(&self) -> bool;
    /// One line the person types after `question`, `Ok(None)` for Esc or Ctrl-C.
    async fn ask(&self, question: &str) -> Result<Option<Zeroizing<String>>>;
    /// Run `command` with this terminal's input and output; `Ok(true)` when it exited 0.
    async fn run(&self, command: &str) -> Result<bool>;
    /// Whether this terminal is an agent's own shell (`BIOROUTER_TERMINAL`), where a sign-in
    /// is refused.
    fn agent_shell(&self) -> bool;
    /// Run the sign-in with this terminal's input and output: the vendor's own command for the
    /// main account, or this CLI's `models profile login <account>` for a stored account.
    /// `Ok(true)` when it exited 0.
    async fn sign_in(&self, kind: CodingAgentKind, account: Option<&str>) -> Result<bool>;
    /// Dismiss the card.
    async fn dismiss(&self) -> Result<()>;
    /// One line for the person, on the chat's notice channel.
    fn say(&self, line: &str) -> Result<()>;
}

impl StepHost for StepSurface<'_> {
    async fn status(&self, name: &'static str) -> Option<DependencyStatus> {
        // A probe spawns the tool, so it runs off the chat's stream.
        tokio::task::spawn_blocking(move || biorouter::system::status_of(name))
            .await
            .ok()
            .flatten()
    }

    fn terminal(&self) -> bool {
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
    }

    async fn ask(&self, question: &str) -> Result<Option<Zeroizing<String>>> {
        crate::commands::shared_conversation::terminal_input(question, false, 512, None, None, None)
            .await
    }

    async fn run(&self, command: &str) -> Result<bool> {
        let mut child = shell(command);
        child
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit());
        Ok(child.status().await?.success())
    }

    fn agent_shell(&self) -> bool {
        crate::commands::needs_terminal::in_agent_shell()
    }

    async fn sign_in(&self, kind: CodingAgentKind, account: Option<&str>) -> Result<bool> {
        let mut child = match account {
            Some(account) => {
                // Only a stored account of this agent: the id comes from the card, so it is
                // checked here and passed as one argument, never through a shell.
                let provider = parse_profile_selector(account)
                    .ok()
                    .flatten()
                    .map(|(provider, _)| provider);
                if provider != Some(kind.provider_id()) {
                    anyhow::bail!("{account} is not a {} account.", kind.display_name());
                }
                let mut child = tokio::process::Command::new(std::env::current_exe()?);
                child.args(["models", "profile", "login", account]);
                child
            }
            None => shell(kind.login_command()),
        };
        child
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit());
        Ok(child.status().await?.success())
    }

    async fn dismiss(&self) -> Result<()> {
        self.client
            .request(
                "POST",
                "/action-required/model-step/dismiss",
                Some(json!({"id": self.card_id, "session_id": self.session_id})),
            )
            .await
            .map(|_| ())
    }

    fn say(&self, line: &str) -> Result<()> {
        let mut stderr = std::io::stderr().lock();
        writeln!(
            stderr,
            "{}",
            crate::commands::shared_conversation::safe_text(line)
        )?;
        stderr.flush()?;
        Ok(())
    }
}

/// `command` in this system's shell.
fn shell(command: &str) -> tokio::process::Command {
    #[cfg(windows)]
    {
        let mut child = tokio::process::Command::new("cmd");
        child.arg("/C").arg(command);
        child
    }
    #[cfg(not(windows))]
    {
        let mut child = tokio::process::Command::new("sh");
        child.arg("-c").arg(command);
        child
    }
}

/// The step's heading, as the desktop card and the observer's line write it.
pub(crate) fn heading(step: &ModelStepRequest) -> String {
    match step {
        ModelStepRequest::Install { display_name, .. } => format!("Install {display_name}"),
        ModelStepRequest::SignIn { agent, account } => format!(
            "Sign in to {}",
            account_display(agent.display_name(), account.as_deref())
        ),
    }
}

/// Said once an installer exited 0.
pub(crate) const INSTALLED: &str =
    "The installer finished. The chat carries on once Biorouter finds it.";
/// Said once the person declined, or an installer failed.
pub(crate) const NOT_INSTALLED: &str = "Nothing was installed, so the chat carries on without it.";
/// Said while the chat waits for the person to take a step elsewhere.
pub(crate) const WAITING: &str = "The chat waits until Biorouter finds it, for up to 15 minutes.";

/// Said once a sign-in the person ran here exited 0.
pub(crate) const SIGNED_IN: &str =
    "The sign-in finished. The chat carries on once Biorouter sees it.";
/// Said once the person declined, or a sign-in failed.
pub(crate) const NOT_SIGNED_IN: &str = "Nothing was signed in, so the chat carries on without it.";

/// "Claude Code (Lab)" for a stored account, "Claude Code" for the main one.
fn account_display(agent: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => {
            let label = account_label_for(account).unwrap_or_else(|| account.to_string());
            format!("{agent} ({label})")
        }
        None => agent.to_string(),
    }
}

fn coding_agent(agent: ModelSignInAgent) -> CodingAgentKind {
    match agent {
        ModelSignInAgent::ClaudeCode => CodingAgentKind::ClaudeCode,
        ModelSignInAgent::Codex => CodingAgentKind::Codex,
    }
}

/// Take a model step card in an interactive terminal chat. The caller has already checked that
/// a person is at this terminal.
pub(crate) async fn take(host: &impl StepHost, step: &ModelStepRequest) -> Result<()> {
    match step {
        ModelStepRequest::SignIn { agent, account } => {
            sign_in(host, coding_agent(*agent), account.as_deref()).await
        }
        ModelStepRequest::Install { target, .. } => {
            let Some(status) = host.status(target.spec_name()).await else {
                let _ = host.dismiss().await;
                return host.say(NOT_INSTALLED);
            };
            if status.installed {
                return host.say(&format!(
                    "{} is already installed here. The chat carries on once Biorouter finds it.",
                    status.display_name
                ));
            }
            // A version check that did not answer did not show the tool is missing: offering to
            // install what may already be here would be the wrong ask.
            if status.timed_out {
                return host.say(&format!(
                    "Biorouter could not tell whether {} is installed here: its version check did not answer in time. {WAITING}",
                    status.display_name
                ));
            }
            match (&status.install_command, &status.download_url) {
                (Some(command), _) if status.requires_sudo || !host.terminal() => {
                    host.say(&format!(
                        "To install {}, run {command} in a terminal on this computer. {WAITING}",
                        status.display_name
                    ))
                }
                (Some(command), _) => install(host, &status, command).await,
                (None, Some(url)) => host.say(&format!(
                    "Download {} from {url} and install it. {WAITING}",
                    status.display_name
                )),
                (None, None) => {
                    let _ = host.dismiss().await;
                    host.say(&format!(
                        "{} has no install command for this system. {NOT_INSTALLED}",
                        status.display_name
                    ))
                }
            }
        }
    }
}

/// Ask, then run the sign-in on y; anything else dismisses the card. Where no person can answer
/// (no terminal, or an agent's shell), print the command for another terminal.
async fn sign_in(host: &impl StepHost, kind: CodingAgentKind, account: Option<&str>) -> Result<()> {
    let display = account_display(kind.display_name(), account);
    let command = match account {
        Some(account) => format!("biorouter models profile login {account}"),
        None => kind.login_command().to_string(),
    };
    if !host.terminal() || host.agent_shell() {
        return host.say(&format!(
            "Sign in to {display} in another terminal on this computer: run {command}. {WAITING}"
        ));
    }
    host.say(&format!(
        "Signing in to {display} runs this here, and opens the vendor's sign-in page in your browser:"
    ))?;
    host.say(&format!("  {command}"))?;
    let typed = host
        .ask(&format!("Sign in to {display} now? [y/N] "))
        .await
        .unwrap_or(None);
    let yes = typed
        .as_ref()
        .map(|typed| typed.trim())
        .is_some_and(|typed| typed.eq_ignore_ascii_case("y") || typed.eq_ignore_ascii_case("yes"));
    if !yes {
        let _ = host.dismiss().await;
        return host.say(NOT_SIGNED_IN);
    }
    match host.sign_in(kind, account).await {
        Ok(true) => host.say(SIGNED_IN),
        Ok(false) => {
            let _ = host.dismiss().await;
            host.say(&format!("The sign-in did not finish. {NOT_SIGNED_IN}"))
        }
        Err(error) => {
            let _ = host.dismiss().await;
            host.say(&format!(
                "The sign-in could not start: {error}. {NOT_SIGNED_IN}"
            ))
        }
    }
}

/// Ask, then run `command` on y; anything else dismisses the card.
async fn install(host: &impl StepHost, status: &DependencyStatus, command: &str) -> Result<()> {
    host.say(&format!(
        "Installing {} runs this on this computer, and downloads from its vendor:",
        status.display_name
    ))?;
    host.say(&format!("  {command}"))?;
    let typed = host
        .ask(&format!("Install {} now? [y/N] ", status.display_name))
        .await
        .unwrap_or(None);
    let yes = typed
        .as_ref()
        .map(|typed| typed.trim())
        .is_some_and(|typed| typed.eq_ignore_ascii_case("y") || typed.eq_ignore_ascii_case("yes"));
    if !yes {
        let _ = host.dismiss().await;
        return host.say(NOT_INSTALLED);
    }
    match host.run(command).await {
        Ok(true) => host.say(INSTALLED),
        Ok(false) => {
            let _ = host.dismiss().await;
            host.say(&format!("The installer did not finish. {NOT_INSTALLED}"))
        }
        Err(error) => {
            let _ = host.dismiss().await;
            host.say(&format!(
                "The installer could not start: {error}. {NOT_INSTALLED}"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::conversation::message::ModelInstallTarget;
    use std::sync::Mutex;

    /// This terminal and the shared daemon, as a model step sees them.
    struct Host {
        status: Option<DependencyStatus>,
        terminal: bool,
        typed: Option<&'static str>,
        exits_ok: bool,
        agent_shell: bool,
        ran: Mutex<Vec<String>>,
        dismissed: Mutex<usize>,
        said: Mutex<Vec<String>>,
    }

    impl Host {
        fn new(status: Option<DependencyStatus>, typed: Option<&'static str>) -> Self {
            Self {
                status,
                terminal: true,
                typed,
                exits_ok: true,
                agent_shell: false,
                ran: Mutex::default(),
                dismissed: Mutex::default(),
                said: Mutex::default(),
            }
        }

        fn ran(&self) -> Vec<String> {
            self.ran.lock().unwrap().clone()
        }

        fn dismissed(&self) -> usize {
            *self.dismissed.lock().unwrap()
        }

        fn said(&self) -> String {
            self.said.lock().unwrap().join("\n")
        }
    }

    impl StepHost for Host {
        async fn status(&self, _name: &'static str) -> Option<DependencyStatus> {
            self.status.clone()
        }

        fn terminal(&self) -> bool {
            self.terminal
        }

        async fn ask(&self, _question: &str) -> Result<Option<Zeroizing<String>>> {
            Ok(self.typed.map(|typed| Zeroizing::new(typed.to_string())))
        }

        async fn run(&self, command: &str) -> Result<bool> {
            self.ran.lock().unwrap().push(command.to_string());
            Ok(self.exits_ok)
        }

        fn agent_shell(&self) -> bool {
            self.agent_shell
        }

        async fn sign_in(&self, kind: CodingAgentKind, account: Option<&str>) -> Result<bool> {
            self.ran.lock().unwrap().push(format!(
                "sign in {} {}",
                kind.provider_id(),
                account.unwrap_or("main")
            ));
            Ok(self.exits_ok)
        }

        async fn dismiss(&self) -> Result<()> {
            *self.dismissed.lock().unwrap() += 1;
            Ok(())
        }

        fn say(&self, line: &str) -> Result<()> {
            self.said.lock().unwrap().push(line.to_string());
            Ok(())
        }
    }

    fn codex(installed: bool, sudo: bool, command: Option<&str>) -> DependencyStatus {
        DependencyStatus {
            name: "codex".into(),
            display_name: "Codex".into(),
            installed,
            timed_out: false,
            version: None,
            required: false,
            purpose: String::new(),
            doc_url: String::new(),
            install_command: command.map(str::to_string),
            requires_sudo: sudo,
            download_url: None,
        }
    }

    fn install_codex() -> ModelStepRequest {
        ModelStepRequest::Install {
            target: ModelInstallTarget::Codex,
            display_name: "Codex".into(),
            requires_sudo: false,
            download_url: None,
            // A card's command is never what runs: this one must not reach the shell.
            command_for_server: Some("echo from-the-card".into()),
        }
    }

    const SPEC: &str = "npm install -g @openai/codex@latest";

    /// y runs this CLI's own spec command, never the card's, and leaves the card for the
    /// daemon's probe to take down.
    #[tokio::test]
    async fn y_runs_the_clis_own_command() {
        let host = Host::new(Some(codex(false, false, Some(SPEC))), Some("y"));
        take(&host, &install_codex()).await.unwrap();
        assert_eq!(host.ran(), vec![SPEC.to_string()]);
        assert_eq!(host.dismissed(), 0);
        assert!(host.said().contains(INSTALLED));
        assert!(!host.said().contains("from-the-card"));
    }

    /// Anything but y runs nothing and dismisses the card, so the chat carries on.
    #[tokio::test]
    async fn anything_but_y_installs_nothing() {
        for typed in [Some("n"), Some(""), Some("install it"), None] {
            let host = Host::new(Some(codex(false, false, Some(SPEC))), typed);
            take(&host, &install_codex()).await.unwrap();
            assert!(host.ran().is_empty(), "{typed:?}");
            assert_eq!(host.dismissed(), 1, "{typed:?}");
            assert!(host.said().contains(NOT_INSTALLED));
        }
    }

    /// A failed installer dismisses the card rather than leaving the chat to wait.
    #[tokio::test]
    async fn a_failed_installer_dismisses_the_card() {
        let mut host = Host::new(Some(codex(false, false, Some(SPEC))), Some("y"));
        host.exits_ok = false;
        take(&host, &install_codex()).await.unwrap();
        assert_eq!(host.dismissed(), 1);
        assert!(host.said().contains("did not finish"));
    }

    /// sudo is never run from here, and neither is anything without a terminal: the command is
    /// printed and the chat waits for the person.
    #[tokio::test]
    async fn sudo_or_no_terminal_prints_the_command() {
        let host = Host::new(Some(codex(false, true, Some(SPEC))), Some("y"));
        take(&host, &install_codex()).await.unwrap();
        assert!(host.ran().is_empty());
        assert_eq!(host.dismissed(), 0);
        assert!(host.said().contains(SPEC));

        let mut host = Host::new(Some(codex(false, false, Some(SPEC))), Some("y"));
        host.terminal = false;
        take(&host, &install_codex()).await.unwrap();
        assert!(host.ran().is_empty());
        assert!(host.said().contains(SPEC));
    }

    #[tokio::test]
    async fn a_download_page_is_printed_and_an_installed_tool_asks_nothing() {
        let mut ollama = codex(false, false, None);
        ollama.display_name = "Ollama".into();
        ollama.download_url = Some("https://ollama.com/download".into());
        let host = Host::new(Some(ollama), Some("y"));
        take(&host, &install_codex()).await.unwrap();
        assert!(host.ran().is_empty());
        assert!(host.said().contains("https://ollama.com/download"));

        let host = Host::new(Some(codex(true, false, Some(SPEC))), Some("y"));
        take(&host, &install_codex()).await.unwrap();
        assert!(host.ran().is_empty());
        assert!(host.said().contains("already installed"));
    }

    /// A version check that timed out offers no install: the tool may already be here.
    #[tokio::test]
    async fn a_timed_out_probe_offers_no_install() {
        let mut status = codex(false, false, Some(SPEC));
        status.timed_out = true;
        let host = Host::new(Some(status), Some("y"));
        take(&host, &install_codex()).await.unwrap();
        assert!(host.ran().is_empty());
        assert_eq!(host.dismissed(), 0);
        assert!(host.said().contains("could not tell"));
    }

    /// Where no person can answer here, a sign-in prints the vendor's own command and runs
    /// nothing: not at a terminal, and not in an agent's shell.
    #[tokio::test]
    async fn a_sign_in_prints_the_vendors_command() {
        let mut host = Host::new(None, Some("y"));
        host.terminal = false;
        let step = ModelStepRequest::SignIn {
            agent: ModelSignInAgent::Codex,
            account: None,
        };
        take(&host, &step).await.unwrap();
        let mut shell = Host::new(None, Some("y"));
        shell.agent_shell = true;
        take(&shell, &step).await.unwrap();
        for host in [&host, &shell] {
            assert!(host.ran().is_empty());
            assert_eq!(host.dismissed(), 0);
            assert!(host.said().contains("codex login"));
        }
        assert_eq!(
            heading(&ModelStepRequest::SignIn {
                agent: ModelSignInAgent::ClaudeCode,
                account: None
            }),
            "Sign in to Claude Code"
        );
    }

    /// At a person's terminal, y runs the sign-in (an account's through this CLI's own login
    /// verb); anything else dismisses the card and runs nothing.
    #[tokio::test]
    async fn a_sign_in_asks_then_runs_on_yes() {
        let step = ModelStepRequest::SignIn {
            agent: ModelSignInAgent::ClaudeCode,
            account: Some("claude_code@step-test".into()),
        };
        let host = Host::new(None, Some("y"));
        take(&host, &step).await.unwrap();
        assert_eq!(
            host.ran(),
            vec!["sign in claude_code claude_code@step-test"]
        );
        assert!(host
            .said()
            .contains("biorouter models profile login claude_code@step-test"));
        assert!(host.said().contains(SIGNED_IN));
        let declined = Host::new(None, Some("n"));
        take(&declined, &step).await.unwrap();
        assert!(declined.ran().is_empty());
        assert_eq!(declined.dismissed(), 1);
        assert!(declined.said().contains(NOT_SIGNED_IN));
    }
}
