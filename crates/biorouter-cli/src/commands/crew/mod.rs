//! `biorouter crew`: the terminal's view of Crew, through the profile's shared daemon.
//!
//! People, teams, channels and saved connections are named, not numbered ("Selectors and the
//! resolver" in `docs/crew/design/naming-design.md`). Every name is resolved by the
//! daemon's `POST /crew/resolve` against the person's own workspace snapshot, so the CLI and the
//! desktop share one resolver and a candidate can never be something the person could not see.
//! UUID-shaped text is always an ID and never goes to the resolver, so scripts that pass IDs work
//! against any daemon, including one that predates names. A resolution is a lookup, not a
//! permission: the broker authorizes every mutation, and a person-targeted one also carries the
//! `@username` the person typed (`expected_username`), which the broker checks.

mod args;
mod files;
mod output;

use crate::commands::needs_terminal::{self, NeedsTerminal};
use crate::daemon_client::{CrewClient, DaemonRefusal, NotSent, Restated};
use anyhow::{anyhow, bail, ensure, Context, Result};
pub use args::CrewOptions;
use args::*;
use biorouter::crew::observation::{Initial, ObserveEvent, ObserveRequest};
use output::{component, emit, emit_with, read_input, safe_text, Directory, HumanOptions};
use serde_json::{json, Value};
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

/// What a daemon that predates the resolver answers, in place of its bare 404. IDs never reach
/// the resolver, so they keep working against it.
const RESTART_FOR_NAMES: &str = "Restart the shared Biorouter daemon to use names; IDs still work.";
/// The same, for the invitation and device-code routes.
const RESTART_FOR_JOINING: &str =
    "Restart the shared Biorouter daemon to invite or join with an invitation.";
/// A revoke that stopped the grant on this computer but that the workspace has not confirmed. It
/// is not a success, so the command exits non-zero (RV-D1). The daemon asks the workspace
/// again by itself whenever the connection is back (F3), so no second command is needed. The
/// daemon's own sentence (`REVOCATION_UNCONFIRMED_MESSAGE` in `routes/crew_profile.rs`), then
/// where this terminal sees that it has.
const STOPPED_ON_THIS_COMPUTER: &str = "Stopped on this computer. The workspace hasn't confirmed yet; Biorouter confirms it by itself when the connection is back. biorouter crew grants list shows when it has.";
/// The same, for setting Crew up on a server (`/crew/setup`, design OW-9).
const RESTART_FOR_SETUP: &str = "Restart the shared Biorouter daemon to set up Crew on a server.";
/// The same, for deleting a workspace (`…/workspace/delete`, OW-5).
const RESTART_FOR_WORKSPACE_DELETE: &str =
    "Restart the shared Biorouter daemon to delete a workspace.";
/// The same, for drafting the workspace context from the server (`…/context/draft`, OW-8).
const RESTART_FOR_CONTEXT_DRAFT: &str =
    "Restart the shared Biorouter daemon to draft the workspace context from the server.";
/// The same, for full agent access, which an older daemon cannot save (OW-6).
const RESTART_FOR_FULL_ACCESS: &str =
    "Restart the shared Biorouter daemon to let agents work as you on the server.";
/// How often `crew join` asks where joining stands, as the desktop's join screen does, and a
/// watch whose connection dropped asks whether it is back.
const JOIN_POLL: Duration = Duration::from_secs(5);
/// How often a setup job is asked where it stands, as the desktop's Host dialog asks.
const SETUP_POLL: Duration = Duration::from_millis(500);
/// How many times setup opens a sign-in terminal before it stops asking.
const SETUP_SIGN_IN_ATTEMPTS: usize = 3;
/// How long a setup job is given to take over a sign-in before another one is offered.
const SETUP_SIGN_IN_SETTLE: Duration = Duration::from_secs(5);
/// The config key that holds the model Crew tasks start on, `{provider, model}` (OW-11). A
/// preference, not a capability: every start names its model and is admitted on its own.
const CREW_TASK_MODEL: &str = "CREW_TASK_MODEL";
/// The largest workspace context document the broker keeps (OW-8).
const MAX_CONTEXT_BYTES: usize = 64 * 1024;
/// The CLI's code for a command only the workspace host can run, refused before anything is
/// sent.
const HOST_REQUIRED: &str = "crew_host_required";
/// The CLI's code for a task with no model named and none set for Crew tasks or new chats.
const TASK_MODEL_REQUIRED: &str = "crew_task_model_required";
/// The CLI's code for hosting a Private workspace without its institution.
const INSTITUTION_REQUIRED: &str = "crew_institution_required";
/// The CLI's code for agent access that needs a work folder and was given none.
const FOLDER_REQUIRED: &str = "crew_folder_required";
/// How long a listing waits for a workspace to answer before it says what it could not check.
const LISTING_WAIT: Duration = Duration::from_secs(10);

pub async fn handle(mut options: CrewOptions) -> Result<()> {
    let format = options.output_format;
    let request_id = options
        .request_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    options.request_id = Some(request_id.clone());
    // A streamed command's failure is its last line, so it is one JSON value like the rest.
    let format = if streams(&options.command) {
        output::stream_format(format)
    } else {
        format
    };
    let sent = Arc::new(AtomicBool::new(false));
    execute(options, Arc::clone(&sent))
        .await
        .map_err(|error| failure(&error, format, &request_id, sent.load(Ordering::SeqCst)))
}

/// The commands that print as they go, one JSON value per line in both JSON formats (the
/// contract `docs/crew/command-line.md` states): their last value and their failure are one
/// line too.
fn streams(command: &CrewCommand) -> bool {
    matches!(
        command,
        CrewCommand::Watch(_)
            | CrewCommand::Join(_)
            | CrewCommand::Setup(_)
            | CrewCommand::Doctor(_)
            | CrewCommand::Host(_)
            | CrewCommand::Open(_)
            | CrewCommand::Tasks(TaskCommand::Watch { .. })
            | CrewCommand::Files(FileCommand::Watch { .. })
    )
}

/// The error a failed command exits with.
///
/// Each line is made terminal-safe on its own, so a list of candidates stays a list. The request
/// ID is a machine ID, so it appears only where it is useful: after a mutation that carried it
/// was sent and its outcome is unknown, as the one retry that is safe. JSON output always
/// carries it, and the daemon's refusal code when there is one.
///
/// A command that needed a person at a terminal and had none keeps that type
/// ([`NeedsTerminal`]), so it exits with the usage status 2 like every other such refusal.
fn failure(
    error: &anyhow::Error,
    format: OutputFormat,
    request_id: &str,
    sent: bool,
) -> anyhow::Error {
    let message = safe_lines(&error_text(error));
    if let Some(line) = failure_json(error, &message, request_id, format) {
        // A closed standard output (`| head`) must not turn a failure into a panic, so the
        // write's own error is ignored, as it always was here.
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{line}");
        let _ = stdout.flush();
    }
    if error
        .chain()
        .any(|cause| cause.is::<NeedsTerminal>() || cause.is::<Usage>())
    {
        needs_a_terminal(message)
    } else if sent && outcome_uncertain(error) {
        anyhow!("{message}\n{}", output::retry_hint(request_id))
    } else {
        anyhow!("{message}")
    }
}

/// What a failure prints to standard output in a JSON format: [`failure_body`], indented for
/// `json` and on one line for `stream-json` (the format a streamed command's failure uses).
fn failure_json(
    error: &anyhow::Error,
    message: &str,
    request_id: &str,
    format: OutputFormat,
) -> Option<String> {
    if matches!(format, OutputFormat::Text) {
        return None;
    }
    output::formatted(
        &failure_body(error, message, request_id),
        format,
        &HumanOptions::default(),
    )
    .ok()
}

/// A failure in JSON: the message, the request ID, and the codes a script can match on. A
/// watch the daemon ended is also the observer's error frame (`type`, its `code` and `clear`),
/// so a script reading lines gets one value for it, not a frame and then a second error.
fn failure_body(error: &anyhow::Error, message: &str, request_id: &str) -> Value {
    let mut body = json!({"error": message, "request_id": request_id});
    if let Some(code) = error_code(error) {
        body["code"] = json!(code);
    } else if error.chain().any(|cause| cause.is::<NeedsTerminal>()) {
        body["code"] = json!(NEEDS_TERMINAL_CODE);
    }
    if let Some((broker_code, _)) = error.chain().find_map(broker_refusal) {
        body["broker_code"] = json!(broker_code);
    }
    // OpenSSH's words beside a refused connect, or any other refusal's diagnostic `detail`
    // (the unreadable-registry refusal keeps its parse error there, AGT2-N6): for a script or
    // support, never in text.
    let detail = connect_detail(error).or_else(|| {
        error
            .chain()
            .find_map(|cause| refusal_code_and_detail(cause).and_then(|(_, detail)| detail))
            .map(str::to_owned)
    });
    if let Some(detail) = detail {
        body["detail"] = json!(detail);
    }
    // AGT2-N5: the daemon's other machine-readable fields (`actual_mode`, `expected_mode`,
    // `institution_refusal`, `reason`, `connection_id`, `host`, `candidates`, …), so a script
    // reads which mode or institution failed without parsing the sentence. What the CLI wrote
    // above is never replaced.
    if let Some(fields) = error.chain().find_map(refusal_fields) {
        for (key, value) in fields {
            if body.get(key).is_none() {
                body[key.as_str()] = value.clone();
            }
        }
    }
    if let Some(stopped) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<WatchStopped>())
    {
        body["type"] = json!("error");
        body["code"] = json!(stopped.code);
        body["clear"] = json!(stopped.clear);
    }
    body
}

/// A failure already said in words for a person, naming what the command knew about it
/// ([`Api::worded`]). The failure it words is its source, so JSON output keeps the daemon's and
/// the broker's codes; text output prints only the words.
#[derive(Debug)]
struct Worded {
    sentence: String,
    source: anyhow::Error,
}

impl std::fmt::Display for Worded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.sentence)
    }
}

impl std::error::Error for Worded {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// A `host` that stopped after the workspace was started and saved: what is done, why it
/// stopped, and the commands that finish it. Running `host` again would start from the
/// beginning, so no request ID is offered as the retry ([`outcome_uncertain`]): the commands it
/// names are. JSON output keeps the codes of the failure it words, its source.
#[derive(Debug)]
struct Unfinished {
    sentence: String,
    source: anyhow::Error,
}

impl std::fmt::Display for Unfinished {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.sentence)
    }
}

impl std::error::Error for Unfinished {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// A watch the daemon's observer ended: the sentence for a person, and the observer's code
/// and `clear` for JSON output.
#[derive(Debug)]
struct WatchStopped {
    message: String,
    code: String,
    clear: bool,
}

impl std::fmt::Display for WatchStopped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for WatchStopped {}

/// The JSON code of a command that needed a person at a terminal and had none.
const NEEDS_TERMINAL_CODE: &str = "crew_needs_terminal";

/// A command line refused before anything was sent, with its own code for JSON: several saved
/// connections and no `--connection`, or a message too long to post. It exits with the usage
/// status 2, as the manual promises for a wrong command line (SF2-N6, MSG2-N7).
#[derive(Debug)]
struct Usage {
    sentence: String,
    code: &'static str,
}

impl std::fmt::Display for Usage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.sentence)
    }
}

impl std::error::Error for Usage {}

fn usage(sentence: impl Into<String>, code: &'static str) -> anyhow::Error {
    Usage {
        sentence: sentence.into(),
        code,
    }
    .into()
}

/// The daemon's code for a request that needs a saved connection chosen.
const CONNECTION_REQUIRED: &str = "crew_connection_required";

/// The refusal of a command that needs a person at a terminal and was run without one. It
/// exits with the usage status 2: nothing was attempted.
fn needs_a_terminal(sentence: impl Into<String>) -> anyhow::Error {
    let sentence = sentence.into();
    match needs_terminal::require(false, &sentence) {
        Err(refusal) => refusal.into(),
        Ok(()) => anyhow!(sentence),
    }
}

/// `{error:#}`, except that a broker refusal the daemon forwarded is said in words for a person
/// ([`output::broker_refusal_text`]) instead of as `Daemon returned 400: code: …`.
///
/// A failed connect with one of the daemon's typed codes (`crew_ssh_auth_required`, …) is said
/// the same way, with what to run, then the code the manual's table is keyed on and OpenSSH's
/// own words (CLI-7), instead of the transport's internal text. Any other daemon refusal with a
/// code is the daemon's own sentence ([`daemon_sentence`]); only one without a code keeps the
/// `Daemon returned NNN:` it is displayed with.
fn error_text(error: &anyhow::Error) -> String {
    let mut parts = Vec::new();
    for cause in error.chain() {
        // Already worded with everything the command knew: what it words is not said again.
        if let Some(worded) = cause.downcast_ref::<Worded>() {
            parts.push(worded.sentence.clone());
            break;
        }
        if let Some(unfinished) = cause.downcast_ref::<Unfinished>() {
            parts.push(unfinished.sentence.clone());
            break;
        }
        parts.push(if let Some((code, message)) = broker_refusal(cause) {
            output::broker_refusal_text(code, message)
        } else if let Some((code, sentence, detail)) = connect_failure(cause) {
            connect_failure_lines(code, sentence, detail)
        } else if let Some(sentence) = daemon_sentence(cause) {
            sentence
        } else {
            cause.to_string()
        });
    }
    parts.join(": ")
}

/// A refused connect the daemon typed: its code, the sentence for it, and OpenSSH's words.
fn connect_failure<'a>(
    cause: &'a (dyn std::error::Error + 'static),
) -> Option<(&'a str, &'static str, Option<&'a str>)> {
    let (code, detail) = refusal_code_and_detail(cause)?;
    Some((code, output::connect_failure_text(code)?, detail))
}

/// A daemon refusal's code and `detail`.
fn refusal_code_and_detail<'a>(
    cause: &'a (dyn std::error::Error + 'static),
) -> Option<(&'a str, Option<&'a str>)> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return Some((refused.kind.as_deref()?, refused.detail()));
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return Some((refused.code.as_deref()?, refused.detail.as_deref()));
    }
    None
}

fn connect_failure_lines(code: &str, sentence: &str, detail: Option<&str>) -> String {
    let mut lines = vec![sentence.to_owned(), format!("  Code: {code}")];
    if let Some(detail) = detail {
        for (index, line) in detail.lines().enumerate() {
            lines.push(if index == 0 {
                format!("  Details: {line}")
            } else {
                format!("    {line}")
            });
        }
    }
    lines.join("\n")
}

/// OpenSSH's own words beside a failed connect, for JSON output.
fn connect_detail(error: &anyhow::Error) -> Option<String> {
    error
        .chain()
        .find_map(|cause| connect_failure(cause).and_then(|(_, _, detail)| detail))
        .map(str::to_owned)
}

/// A broker refusal the daemon forwarded: the broker's code and its own `code: sentence`.
fn broker_refusal<'a>(cause: &'a (dyn std::error::Error + 'static)) -> Option<(&'a str, &'a str)> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return refused
            .broker_code
            .as_deref()
            .map(|code| (code, refused.message()));
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return refused
            .broker_code
            .as_deref()
            .map(|code| (code, refused.message.as_str()));
    }
    None
}

/// Each line made terminal-safe on its own. The CLI's own isolates around a name survive
/// ([`output::safe_text_keeping_isolates`]): the names in these sentences were made safe when
/// they were written, so a second escape would print the isolates as `\u{2068}` text.
fn safe_lines(text: &str) -> String {
    text.split('\n')
        .map(|line| output::safe_text_keeping_isolates(line.strip_suffix('\r').unwrap_or(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn execute(options: CrewOptions, sent: Arc<AtomicBool>) -> Result<()> {
    // D5 refuses changes before the command reads stdin or contacts the daemon.
    // Daemon access also checks whether the caller can use the saved approval key.
    agent_shell::refuse(&options.command, needs_terminal::in_agent_shell())?;
    // Before any prompt: nothing here can work without the shared daemon's Unix socket.
    crate::daemon_client::require_supported_platform(cfg!(unix))?;
    let CrewOptions {
        connection,
        expected_mode,
        expected_policy_epoch,
        expected_workspace_policy_epoch,
        no_start,
        approval_key_stdin,
        passphrase_stdin,
        output_format,
        show_ids,
        request_id,
        command,
    } = options;
    if let CrewCommand::Daemon(command) = command {
        let action = match command {
            DaemonCommand::Start => "start",
            DaemonCommand::Status => "status",
            DaemonCommand::Stop => "stop",
        };
        return emit_with(
            &crate::daemon_client::daemon_control(action, approval_key_stdin).await?,
            output_format,
            &HumanOptions::new(show_ids),
        );
    }
    if let CrewCommand::Credentials(command) = command {
        let action = match command {
            CredentialCommand::Status => "status",
            CredentialCommand::Init => "init",
            CredentialCommand::Unlock => "unlock",
            CredentialCommand::Lock => "lock",
        };
        return emit_with(
            &crate::daemon_client::credentials_control(
                action,
                no_start,
                approval_key_stdin,
                passphrase_stdin,
            )
            .await?,
            output_format,
            &HumanOptions::new(show_ids),
        );
    }
    let request_id = request_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    component(&request_id).context("Invalid Crew request ID")?;
    let client = Client {
        daemon: Daemon::Shared(CrewClient::connect_with_input(no_start, approval_key_stdin).await?),
        request_id: request_id.clone(),
        sent,
    };
    let selected = match connection {
        Some(text) => Some(select_connection(&client, &text).await?),
        None => None,
    };
    let api = Api {
        client,
        selected,
        expected_mode,
        expected_policy_epoch,
        expected_workspace_policy_epoch,
        request_id,
        format: output_format,
        show_ids,
        interactive: std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        poll: JOIN_POLL,
        setup_poll: SETUP_POLL,
        connection_id: tokio::sync::OnceCell::new(),
        channel_labels: std::sync::Mutex::default(),
        printed: Printed::Terminal,
    };
    let reply = match run(&api, command).await {
        Ok(reply) => reply,
        Err(error) => return Err(api.worded_failure(error).await),
    };
    reply.print(api.format)
}

/// In an agent's shell, refuse changes before sending anything. Direct the agent to
/// `crew__change` for actions a chat can perform, so Crew can check the person's request
/// and ask for any required approval. Daemon-backed reads also need the saved key.
///
/// An agent's shell is known by `BIOROUTER_TERMINAL` ([`needs_terminal::in_agent_shell`]),
/// which `developer__shell` and the retry runner set on every command they run. Without it,
/// nothing here changes anything.
///
/// ⚠ **Accident prevention, not a boundary.** An agent can unset the variable (local agent
/// forgery is out of scope by owner ruling). What it stops is a model's ordinary `biorouter
/// crew send …` acting as the person with no card, the way the broker's
/// `agent_session_refused` stops an agent's job on the server from adding or removing the
/// person's computers.
///
/// Which commands change Crew is the chat's own line: a command is a change exactly when the
/// chat makes it with `crew__change` (`biorouter::crew::tool_host::CHANGE_ACTIONS`), or when
/// it is one of the person-only controls no chat offers. The tests hold [`as_you`] to that
/// list, and [`as_you`] has no catch-all arm, so a new command does not build until it says
/// which it is.
mod agent_shell {
    use super::args::{
        ChannelCommand, ConnectionCommand, ContextCommand, CredentialCommand, CrewCommand,
        DaemonCommand, DefaultsCommand, EnrollmentCommand, FileCommand, GrantCommand,
        InvitationCommand, MembersArgs, MembersCommand, OwnershipCommand, PrivacyCommand,
        ProfileCommand, TaskCommand, TeamCommand, WorkspaceCommand,
    };
    use super::usage;
    use AsYou::{Changes, PersonOnly, Reads};

    /// The JSON code of the refusal.
    const REFUSED: &str = "crew_agent_shell_refused";
    /// The refusal of a change a chat makes with `crew__change`. The action's name follows.
    const USE_CREW_CHANGE: &str = "An agent's shell can't change Crew as you. Use crew__change in the chat. Crew asks for approval when needed.";
    /// The refusal of a person-only control, which no chat offers.
    const ONLY_YOU: &str = "An agent's shell can't change Crew as you. Only you can do this, in the Crew view or with biorouter crew in your own terminal.";

    /// What a command does as the person.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum AsYou {
        /// Reads, or changes nothing in Crew. Access to the saved key is checked
        /// separately when the command needs the shared daemon.
        Reads,
        /// A change a chat makes with `crew__change`, under this action.
        Changes(&'static str),
        /// A person-only control that no chat offers: daemon stop, `workspace bootstrap`,
        /// `enroll prepare` and `accept`, `connections prepare` and `save`, `grants grant`.
        PersonOnly,
    }

    /// `Ok` unless this runs in an agent's shell and `command` changes Crew as the person. The
    /// refusal is a [`super::Usage`]: it exits with status 2, as a command line refused before
    /// anything was sent does, and carries [`REFUSED`] in JSON.
    pub(super) fn refuse(command: &CrewCommand, agent_shell: bool) -> anyhow::Result<()> {
        if !agent_shell {
            return Ok(());
        }
        match as_you(command) {
            Reads => Ok(()),
            Changes(action) => Err(usage(
                format!("{USE_CREW_CHANGE} The action is {action}."),
                REFUSED,
            )),
            PersonOnly => Err(usage(ONLY_YOU, REFUSED)),
        }
    }

    /// What `command` does as the person, named by the chat's action for it.
    fn as_you(command: &CrewCommand) -> AsYou {
        match command {
            CrewCommand::Daemon(DaemonCommand::Status | DaemonCommand::Start) => Reads,
            CrewCommand::Daemon(DaemonCommand::Stop) => PersonOnly,
            CrewCommand::Credentials(command) => credentials(command),
            CrewCommand::Status
            | CrewCommand::Doctor(_)
            | CrewCommand::History(_)
            | CrewCommand::Search { .. }
            | CrewCommand::Watch(_)
            | CrewCommand::Context { .. } => Reads,
            CrewCommand::Setup(args) if args.check => Reads,
            CrewCommand::Setup(_) => Changes("setup"),
            CrewCommand::Host(_) => Changes("host"),
            CrewCommand::Open(_) => Changes("open"),
            CrewCommand::Connections(command) => connections(command),
            CrewCommand::Auth(_) => Changes("auth"),
            CrewCommand::Connect => Changes("connect"),
            CrewCommand::Disconnect => Changes("disconnect"),
            CrewCommand::Join(_) => Changes("join"),
            CrewCommand::Rejoin => Changes("rejoin"),
            CrewCommand::Workspace(command) => workspace(command),
            CrewCommand::Enroll(command) => enrollment(command),
            CrewCommand::Members(MembersArgs { command: None }) => Reads,
            CrewCommand::Members(MembersArgs {
                command: Some(MembersCommand::Add { .. }),
            }) => Changes("members_add"),
            CrewCommand::Teams(command) => teams(command),
            CrewCommand::Channels(command) => channels(command),
            CrewCommand::Invites(command) => invitations(command),
            CrewCommand::Profile(command) => profile(command),
            CrewCommand::Ownership(OwnershipCommand::Offer { .. }) => Changes("ownership_offer"),
            CrewCommand::Ownership(OwnershipCommand::Accept { .. }) => Changes("ownership_accept"),
            CrewCommand::RemoveMember { .. } => Changes("remove_member"),
            CrewCommand::Send(_) => Changes("send"),
            CrewCommand::Files(command) => files(command),
            CrewCommand::Tasks(command) => tasks(command),
            CrewCommand::Ask { .. } => Changes("tasks_ask"),
            CrewCommand::Defaults(command) => defaults(command),
            CrewCommand::Grants(command) => grants(command),
            CrewCommand::Privacy(command) => privacy(command),
        }
    }

    fn credentials(command: &CredentialCommand) -> AsYou {
        match command {
            CredentialCommand::Status => Reads,
            CredentialCommand::Init => Changes("credentials_init"),
            CredentialCommand::Unlock => Changes("credentials_unlock"),
            CredentialCommand::Lock => Changes("credentials_lock"),
        }
    }

    fn connections(command: &ConnectionCommand) -> AsYou {
        match command {
            ConnectionCommand::List
            | ConnectionCommand::Show
            | ConnectionCommand::Invitation { .. } => Reads,
            ConnectionCommand::JoinInvitation(args) if args.preview => Reads,
            // Saving from an invitation is the first half of the chat's `join`.
            ConnectionCommand::JoinInvitation(_) => Changes("join"),
            ConnectionCommand::Prepare | ConnectionCommand::Save { .. } => PersonOnly,
            ConnectionCommand::Update { .. } => Changes("connections_update"),
            ConnectionCommand::Remove { .. } => Changes("connections_remove"),
            ConnectionCommand::SetAccess { .. } => Changes("connections_set_access"),
        }
    }

    fn workspace(command: &WorkspaceCommand) -> AsYou {
        match command {
            WorkspaceCommand::Show | WorkspaceCommand::Context(ContextCommand::Show) => Reads,
            WorkspaceCommand::Bootstrap => PersonOnly,
            WorkspaceCommand::Rename { .. } => Changes("workspace_rename"),
            WorkspaceCommand::Delete { .. } => Changes("workspace_delete"),
            WorkspaceCommand::Governance { .. } => Changes("workspace_governance"),
            WorkspaceCommand::Context(ContextCommand::Set { .. } | ContextCommand::Edit) => {
                Changes("context_set")
            }
            // Drafting signs in to the server as the person, saved or not, so the chat cards
            // it too.
            WorkspaceCommand::Context(ContextCommand::Draft { .. }) => Changes("context_draft"),
        }
    }

    fn enrollment(command: &EnrollmentCommand) -> AsYou {
        match command {
            EnrollmentCommand::Pending => Reads,
            EnrollmentCommand::Prepare | EnrollmentCommand::Accept(_) => PersonOnly,
            EnrollmentCommand::Invite(_) => Changes("enroll_invite"),
            EnrollmentCommand::Approve { .. } => Changes("enroll_approve"),
            EnrollmentCommand::Cancel { .. } => Changes("enroll_cancel"),
            EnrollmentCommand::Revoke { .. } => Changes("enroll_revoke"),
        }
    }

    fn teams(command: &TeamCommand) -> AsYou {
        match command {
            TeamCommand::List => Reads,
            TeamCommand::Create { .. } => Changes("teams_create"),
            TeamCommand::Rename { .. } => Changes("teams_rename"),
            TeamCommand::Join { .. } => Changes("teams_join"),
            TeamCommand::Delete { .. } => Changes("teams_delete"),
        }
    }

    fn channels(command: &ChannelCommand) -> AsYou {
        match command {
            ChannelCommand::List { .. } => Reads,
            ChannelCommand::Create { .. } => Changes("channels_create"),
            ChannelCommand::Archive { .. } => Changes("channels_archive"),
            ChannelCommand::MarkRead { .. } => Changes("channels_read"),
            ChannelCommand::Rename { .. } => Changes("channels_rename"),
            ChannelCommand::Join { .. } => Changes("channels_join"),
            ChannelCommand::Delete { .. } => Changes("channels_delete"),
        }
    }

    fn invitations(command: &InvitationCommand) -> AsYou {
        match command {
            InvitationCommand::List => Reads,
            InvitationCommand::Create { .. } => Changes("invites_send"),
            InvitationCommand::Accept { .. } => Changes("invites_accept"),
        }
    }

    fn profile(command: &ProfileCommand) -> AsYou {
        match command {
            ProfileCommand::Show | ProfileCommand::Devices { acknowledge: false } => Reads,
            ProfileCommand::Devices { acknowledge: true } => Changes("profile_devices_acknowledge"),
            ProfileCommand::Set { .. } => Changes("profile_set"),
            ProfileCommand::RevokeDevice { .. } => Changes("profile_revoke_device"),
        }
    }

    fn files(command: &FileCommand) -> AsYou {
        match command {
            FileCommand::Status { .. }
            | FileCommand::Watch { .. }
            | FileCommand::Pending
            | FileCommand::ShowReference { .. }
            | FileCommand::Show { .. }
            | FileCommand::List { .. } => Reads,
            FileCommand::Upload { .. } => Changes("files_share"),
            FileCommand::Resume { .. } => Changes("files_resume"),
            FileCommand::Pause { .. } => Changes("files_pause"),
            FileCommand::Forget { .. } => Changes("files_forget"),
            FileCommand::Download { .. } => Changes("files_download"),
            FileCommand::Reference { .. } => Changes("files_reference"),
        }
    }

    fn tasks(command: &TaskCommand) -> AsYou {
        match command {
            TaskCommand::List | TaskCommand::Show { .. } | TaskCommand::Watch { .. } => Reads,
            TaskCommand::Start { .. } => Changes("tasks_ask"),
            TaskCommand::Cancel { .. } => Changes("tasks_cancel"),
        }
    }

    fn defaults(command: &DefaultsCommand) -> AsYou {
        match command {
            DefaultsCommand::Show => Reads,
            DefaultsCommand::Set { .. } => Changes("defaults_set"),
            DefaultsCommand::Clear => Changes("defaults_clear"),
        }
    }

    fn grants(command: &GrantCommand) -> AsYou {
        match command {
            GrantCommand::List => Reads,
            // Giving a chat Crew access stays the person's (RV-D5).
            GrantCommand::Grant { .. } => PersonOnly,
            GrantCommand::Revoke { .. } => Changes("grants_revoke"),
        }
    }

    fn privacy(command: &PrivacyCommand) -> AsYou {
        match command {
            PrivacyCommand::Show => Reads,
            PrivacyCommand::SetPersonal { .. } => Changes("privacy_set_personal"),
            PrivacyCommand::SetWorkspace { .. } => Changes("privacy_set_workspace"),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::{error_code, CrewOptions, Usage};
        use super::*;
        use crate::commands::needs_terminal::{NeedsTerminal, AGENT_SHELL_MARKER};
        use biorouter::crew::tool_host::{CHANGE_ACTIONS, READ_ACTIONS};
        use clap::Parser;

        #[derive(Parser)]
        struct Line {
            #[command(flatten)]
            crew: CrewOptions,
        }

        /// `biorouter crew <words>`, as clap reads it.
        fn options(words: &[&str]) -> CrewOptions {
            let mut argv = vec!["crew"];
            argv.extend_from_slice(words);
            match Line::try_parse_from(argv) {
                Ok(line) => line.crew,
                Err(error) => panic!("{words:?} should parse: {error}"),
            }
        }

        /// What a command should be, by the chat's name for it ("" where no chat action
        /// matches a read).
        #[derive(Debug, Clone, Copy)]
        enum Chat {
            Read(&'static str),
            Change(&'static str),
            Person(&'static str),
        }
        use Chat::{Change, Person, Read};

        const SESSION: &str = "20261107_1";

        /// Every command, at least once, with the chat's name for it.
        const EVERY_COMMAND: &[(&[&str], Chat)] = &[
            (&["daemon", "status"], Read("")),
            (&["daemon", "start"], Read("")),
            (&["daemon", "stop"], Person("daemon_stop")),
            (&["credentials", "status"], Read("credentials_status")),
            (&["credentials", "init"], Change("credentials_init")),
            (&["credentials", "unlock"], Change("credentials_unlock")),
            (&["credentials", "lock"], Change("credentials_lock")),
            (&["status"], Read("status")),
            (&["setup", "--check"], Read("setup_check")),
            (&["doctor"], Read("setup_check")),
            (&["setup"], Change("setup")),
            (
                &["host", "--name", "lab", "--server", "bob@hpc"],
                Change("host"),
            ),
            (&["open", "lab", "--server", "bob@hpc"], Change("open")),
            (&["connections", "list"], Read("")),
            (&["connections", "show"], Read("connections_show")),
            (
                &["connections", "invitation"],
                Read("connections_invitation"),
            ),
            (
                &["connections", "join-invitation", "-", "--preview"],
                Read("connections_preview"),
            ),
            (&["connections", "join-invitation", "-"], Change("join")),
            (&["connections", "prepare"], Person("connections_prepare")),
            (&["connections", "save", "-"], Person("connections_save")),
            (
                &["connections", "update", "-"],
                Change("connections_update"),
            ),
            (&["connections", "remove"], Change("connections_remove")),
            (
                &["connections", "set-access", "off"],
                Change("connections_set_access"),
            ),
            (&["auth"], Change("auth")),
            (&["auth", "--setup-job", "job-1"], Change("auth")),
            (&["connect"], Change("connect")),
            (&["disconnect"], Change("disconnect")),
            (&["join"], Change("join")),
            (&["join", "--no-wait"], Change("join")),
            (&["rejoin"], Change("rejoin")),
            (&["workspace", "show"], Read("workspace_show")),
            (&["workspace", "bootstrap"], Person("workspace_bootstrap")),
            (
                &["workspace", "rename", "lab-2"],
                Change("workspace_rename"),
            ),
            (&["workspace", "delete"], Change("workspace_delete")),
            (
                &["workspace", "governance", "open"],
                Change("workspace_governance"),
            ),
            (&["workspace", "context", "show"], Read("context_show")),
            (&["workspace", "context", "set", "-"], Change("context_set")),
            (&["workspace", "context", "edit"], Change("context_set")),
            (&["workspace", "context", "draft"], Change("context_draft")),
            (
                &["workspace", "context", "draft", "--save"],
                Change("context_draft"),
            ),
            (&["enroll", "prepare"], Person("enroll_prepare")),
            (&["enroll", "invite", "@bob"], Change("enroll_invite")),
            (&["enroll", "pending"], Read("enroll_pending")),
            (
                &["enroll", "approve", "@bob", "7QK2-M9XA-3JTP-WZ4D"],
                Change("enroll_approve"),
            ),
            (&["enroll", "cancel", "@bob"], Change("enroll_cancel")),
            (&["enroll", "accept"], Person("enroll_accept")),
            (&["enroll", "revoke", "@bob"], Change("enroll_revoke")),
            (&["members"], Read("members")),
            (
                &["members", "add", "@bob", "--team", "analysis-lab"],
                Change("members_add"),
            ),
            (&["teams", "list"], Read("teams_list")),
            (&["teams", "create", "Analysis Lab"], Change("teams_create")),
            (
                &["teams", "rename", "analysis-lab", "Lab"],
                Change("teams_rename"),
            ),
            (&["teams", "join", "analysis-lab"], Change("teams_join")),
            (&["teams", "delete", "analysis-lab"], Change("teams_delete")),
            (&["channels", "list"], Read("channels_list")),
            (
                &["channels", "create", "methods", "--team", "analysis-lab"],
                Change("channels_create"),
            ),
            (
                &["channels", "archive", "#methods"],
                Change("channels_archive"),
            ),
            (
                &["channels", "mark-read", "#methods"],
                Change("channels_read"),
            ),
            (
                &["channels", "rename", "#methods", "assays"],
                Change("channels_rename"),
            ),
            (&["channels", "join", "#methods"], Change("channels_join")),
            (
                &["channels", "delete", "#methods"],
                Change("channels_delete"),
            ),
            (&["invites", "list"], Read("invites_list")),
            (
                &["invites", "create", "@bob", "--team", "analysis-lab"],
                Change("invites_send"),
            ),
            (&["invites", "accept"], Change("invites_accept")),
            (&["profile", "show"], Read("profile_show")),
            (&["profile", "set", "Bob"], Change("profile_set")),
            (&["profile", "devices"], Read("profile_devices")),
            (
                &["profile", "devices", "--acknowledge"],
                Change("profile_devices_acknowledge"),
            ),
            (
                &["profile", "revoke-device", "--this-device"],
                Change("profile_revoke_device"),
            ),
            (
                &["ownership", "offer", "#methods", "@bob"],
                Change("ownership_offer"),
            ),
            (
                &["ownership", "accept", "#methods"],
                Change("ownership_accept"),
            ),
            (
                &["remove-member", "#methods", "@bob"],
                Change("remove_member"),
            ),
            (&["history", "#methods"], Read("history")),
            (&["search", "#methods", "qpcr"], Read("search")),
            (&["watch", "#methods"], Read("")),
            (&["send", "#methods", "--text", "hi"], Change("send")),
            (&["context", SESSION], Read("")),
            (
                &["files", "upload", "#methods", "data.csv"],
                Change("files_share"),
            ),
            (
                &["files", "resume", "t-1", "data.csv"],
                Change("files_resume"),
            ),
            (&["files", "status", "t-1"], Read("files_status")),
            (&["files", "watch", "t-1"], Read("")),
            (&["files", "pending"], Read("files_pending")),
            (&["files", "pause", "t-1"], Change("files_pause")),
            (&["files", "forget", "t-1"], Change("files_forget")),
            (
                &["files", "download", "a-1", "--output", "data.csv"],
                Change("files_download"),
            ),
            (
                &[
                    "files",
                    "reference",
                    "#methods",
                    "/data/run",
                    "--label",
                    "run",
                ],
                Change("files_reference"),
            ),
            (&["files", "show-reference", "r-1"], Read("")),
            (&["files", "show", "a-1"], Read("")),
            (&["files", "list", "#methods"], Read("files_list")),
            (
                &[
                    "tasks",
                    "start",
                    "#methods",
                    "--text",
                    "hi",
                    "--allow-posting",
                ],
                Change("tasks_ask"),
            ),
            (&["tasks", "list"], Read("tasks_list")),
            (&["tasks", "show", "run-1"], Read("")),
            (&["tasks", "watch", "run-1"], Read("tasks_watch")),
            (&["tasks", "cancel", "run-1"], Change("tasks_cancel")),
            (&["ask", "#methods", "summarise", "it"], Change("tasks_ask")),
            (&["defaults", "show"], Read("defaults_show")),
            (
                &["defaults", "set", "--provider", "p", "--model", "m"],
                Change("defaults_set"),
            ),
            (&["defaults", "clear"], Change("defaults_clear")),
            (&["grants", "list"], Read("grants_list")),
            (&["grants", "grant", SESSION, "#methods"], Person("grant")),
            (&["grants", "revoke", SESSION], Change("grants_revoke")),
            (&["privacy", "show"], Read("privacy_show")),
            (
                &["privacy", "set-personal", "private"],
                Change("privacy_set_personal"),
            ),
            (
                &["privacy", "set-workspace", "private"],
                Change("privacy_set_workspace"),
            ),
        ];

        /// The CLI's line between reading and changing is the chat's: each change is a
        /// `crew__change` action, each read with a chat name is a `crew__read` one, and a
        /// person-only control is neither.
        #[test]
        fn the_line_between_reading_and_changing_is_the_chats() {
            for &(words, chat) in EVERY_COMMAND {
                let found = as_you(&options(words).command);
                match chat {
                    Read(name) => {
                        assert_eq!(found, Reads, "{words:?}");
                        assert!(
                            name.is_empty() || READ_ACTIONS.contains(&name),
                            "{words:?}: {name} is not a crew__read action"
                        );
                    }
                    Change(action) => {
                        assert_eq!(found, Changes(action), "{words:?}");
                        assert!(
                            CHANGE_ACTIONS.contains(&action),
                            "{words:?}: {action} is not a crew__change action"
                        );
                    }
                    Person(name) => {
                        assert_eq!(found, PersonOnly, "{words:?}");
                        assert!(
                            !READ_ACTIONS.contains(&name) && !CHANGE_ACTIONS.contains(&name),
                            "{words:?}: a chat offers {name}, so it is not person-only"
                        );
                    }
                }
            }
        }

        /// In an agent's shell, each change is refused with the sentence and its action, a
        /// person-only control with its own sentence, and every read runs. Without the marker
        /// nothing is refused.
        #[test]
        fn an_agent_shell_is_refused_every_change_and_nothing_else() {
            for &(words, chat) in EVERY_COMMAND {
                let command = options(words).command;
                assert!(refuse(&command, false).is_ok(), "{words:?} outside");
                let refused = refuse(&command, true);
                let expected = match chat {
                    Read(_) => {
                        assert!(refused.is_ok(), "{words:?} is a read");
                        continue;
                    }
                    Change(action) => format!("{USE_CREW_CHANGE} The action is {action}."),
                    Person(_) => ONLY_YOU.to_owned(),
                };
                let error = refused.expect_err("a change in an agent's shell");
                assert_eq!(error.to_string(), expected, "{words:?}");
                assert!(error.is::<Usage>(), "{words:?} exits as a usage refusal");
                assert_eq!(error_code(&error).as_deref(), Some(REFUSED), "{words:?}");
            }
        }

        /// The copy rules: plain sentences, no dashes, the tool named as the chat offers it.
        #[test]
        fn the_refusals_read_plainly() {
            for sentence in [USE_CREW_CHANGE, ONLY_YOU] {
                assert!(sentence.starts_with("An agent's shell can't change Crew as you. "));
                assert!(!sentence.contains(['\u{2013}', '\u{2014}']), "{sentence}");
            }
            assert!(USE_CREW_CHANGE.contains("crew__change"));
        }

        /// The whole command, as `main` runs it, with `BIOROUTER_TERMINAL` set and then
        /// removed: the changes the work item names are refused before anything is sent (no
        /// daemon is asked for), with the usage status, and `status` and `history` go on to
        /// ask for the daemon. Without the marker, the changes go on too. `--no-start` keeps
        /// every command from starting one, so each that passes stops at "no daemon".
        #[cfg(unix)]
        #[test]
        fn biorouter_terminal_refuses_changes_and_keeps_reads() {
            if !crate::test_sandbox::in_a_process_of_its_own() {
                return;
            }
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            let run = |words: &[&str]| {
                let mut words = words.to_vec();
                words.push("--no-start");
                runtime
                    .block_on(super::super::handle(options(&words)))
                    .expect_err("no daemon runs in this test")
            };
            let changes: [&[&str]; 3] = [
                &["send", "#methods", "--text", "hi"],
                &["channels", "create", "methods", "--team", "analysis-lab"],
                &["credentials", "unlock"],
            ];
            let reads: [&[&str]; 2] = [&["status"], &["history", "#methods"]];
            let no_daemon = crate::daemon_client::DAEMON_NOT_RUNNING;
            {
                let _marked = env_lock::lock_env([(AGENT_SHELL_MARKER, Some("1"))]);
                for words in changes {
                    let error = run(words);
                    assert!(
                        error.is::<NeedsTerminal>(),
                        "{words:?} exits with the usage status: {error:#}"
                    );
                    assert!(
                        error.to_string().starts_with(USE_CREW_CHANGE),
                        "{words:?}: {error:#}"
                    );
                }
                for words in reads {
                    let error = run(words);
                    assert!(
                        error.to_string().starts_with(no_daemon),
                        "{words:?} reads in an agent's shell: {error:#}"
                    );
                }
            }
            let _unmarked = env_lock::lock_env([(AGENT_SHELL_MARKER, None::<&str>)]);
            for words in changes.into_iter().chain(reads) {
                let error = run(words);
                assert!(
                    error.to_string().starts_with(no_daemon),
                    "{words:?} without the marker: {error:#}"
                );
            }
        }
    }
}

/// The shared daemon, or a scripted stand-in in tests. Every request goes through
/// [`Client::request`], which notes whether one carrying this invocation's request ID was sent.
struct Client {
    daemon: Daemon,
    request_id: String,
    sent: Arc<AtomicBool>,
}

enum Daemon {
    Shared(CrewClient),
    #[cfg(test)]
    Fake(Arc<tests::FakeDaemon>),
}

impl Client {
    async fn request(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        if carries_request_id(body.as_ref(), &self.request_id) {
            self.sent.store(true, Ordering::SeqCst);
        }
        match &self.daemon {
            Daemon::Shared(client) => client.request(method, path, body).await,
            #[cfg(test)]
            Daemon::Fake(fake) => fake.answer(method, path, body),
        }
    }

    /// [`CrewClient::observe`]; a test stand-in answers `path` with the list of its frames.
    async fn observe<F, Fut>(
        &self,
        path: &str,
        request: &ObserveRequest,
        on_frame: F,
    ) -> Result<Option<String>>
    where
        F: FnMut(ObserveEvent) -> Fut,
        Fut: std::future::Future<Output = Result<std::ops::ControlFlow<Option<String>>>>,
    {
        match &self.daemon {
            Daemon::Shared(client) => client.observe(path, request, on_frame).await,
            #[cfg(test)]
            Daemon::Fake(fake) => fake.observe(path, request, on_frame).await,
        }
    }

    /// The real daemon, for the terminal routes a test stand-in cannot serve.
    fn shared(&self) -> Result<&CrewClient> {
        match &self.daemon {
            Daemon::Shared(client) => Ok(client),
            #[cfg(test)]
            Daemon::Fake(_) => bail!("The test daemon serves no streams"),
        }
    }
}

/// Whether `body` carries the request ID a retry reuses: the run, transfer and revoke routes'
/// `request_id`, or a broker mutation's `idempotency_key`.
fn carries_request_id(body: Option<&Value>, request_id: &str) -> bool {
    body.is_some_and(|body| {
        body.get("request_id").and_then(Value::as_str) == Some(request_id)
            || body
                .pointer("/params/idempotency_key")
                .and_then(Value::as_str)
                == Some(request_id)
    })
}

/// A refusal the daemon answered with: its HTTP status and code.
struct Refusal {
    status: u16,
    code: Option<String>,
}

fn refusal(error: &anyhow::Error) -> Option<Refusal> {
    error.chain().find_map(|cause| {
        if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
            return Some(Refusal {
                status: refused.status,
                code: refused.kind.clone(),
            });
        }
        #[cfg(test)]
        if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
            return Some(Refusal {
                status: refused.status,
                code: refused.code.clone(),
            });
        }
        None
    })
}

/// The code a script can match on: the daemon's, the one a restated refusal kept, or
/// [`NotSent::CODE`] for a request the connection never took.
fn error_code(error: &anyhow::Error) -> Option<String> {
    error
        .chain()
        .find_map(|cause| {
            cause
                .downcast_ref::<Restated>()
                .and_then(|restated| restated.code.map(str::to_owned))
        })
        .or_else(|| {
            error
                .chain()
                .find_map(|cause| cause.downcast_ref::<Usage>())
                .map(|usage| usage.code.to_owned())
        })
        .or_else(|| {
            error
                .chain()
                .filter_map(|cause| cause.downcast_ref::<NeedsTerminal>())
                .any(|refusal| refusal.to_string() == crate::daemon_client::AGENT_SHELL_NO_KEY)
                .then(|| crate::daemon_client::AGENT_SHELL_NO_KEY_CODE.to_owned())
        })
        .or_else(|| {
            error
                .chain()
                .any(|cause| cause.is::<NotSent>())
                .then(|| NotSent::CODE.to_owned())
        })
        .or_else(|| refusal(error).and_then(|refused| refused.code))
}

/// The daemon's code for a request whose outcome it could not confirm (W2-DMN-7): the bridge
/// was lost after the request was written, so it may have landed.
const OUTCOME_UNKNOWN: &str = "crew_outcome_unknown";
/// The daemon's code for a request it never wrote to the workspace.
const NOT_SENT: &str = "crew_not_sent";
/// The daemon's code for a request it did not send because it is dialling a broken bridge
/// again (W2-DMN-6): nothing was sent, and the same command works in a moment.
const RECONNECTING: &str = "crew_reconnecting";

/// Whether the change may have landed although the command failed (R-3), so the one safe retry,
/// the same request ID, is offered. A refusal is a definite answer: nothing changed. So is a
/// request that was never sent, by the daemon ([`NOT_SENT`]) or by the connection here
/// ([`NotSent`]). An outcome the daemon could not confirm ([`OUTCOME_UNKNOWN`]), a daemon
/// failure (5xx) and a lost answer are not.
fn outcome_uncertain(error: &anyhow::Error) -> bool {
    if error.chain().any(|cause| {
        cause.is::<Restated>()
            || cause.is::<NotSent>()
            || cause.is::<Usage>()
            || cause.is::<Unfinished>()
    }) {
        return false;
    }
    // The broker says it could not tell whether a change was saved (W2-BRK-3).
    if error
        .chain()
        .find_map(broker_refusal)
        .is_some_and(|(code, message)| output::storage_outcome_unknown(code, message))
    {
        return true;
    }
    match refusal(error) {
        None => true,
        Some(refused) => match refused.code.as_deref() {
            Some(OUTCOME_UNKNOWN) => true,
            Some(NOT_SENT | RECONNECTING) => false,
            _ => refused.status >= 500,
        },
    }
}

/// A daemon refusal said for a person without the `Daemon returned N:` prefix: an outcome the
/// daemon could not confirm (the retry line follows it), a request it never sent, and the
/// model's institution and privacy-mode refusals (W2-DMN-9), said from their details, naming
/// both sides. Any other institution refusal is the daemon's own sentence ([`is_model_refusal`]).
///
/// A request the daemon never sent ([`NOT_SENT`]) is its own sentence too (W2-DMN-7). Each one
/// says why nothing was sent, and whether trying again can help: a server that could not be
/// reached may answer later, but an SSH key the server refused is refused every time, so a
/// fixed "run it again" would give advice that cannot work and drop the cause.
///
/// Every other refusal with a code is the daemon's own sentence too (FILES2-N4, CLIDOCS-F6):
/// `CrewError.error` is written for a person, and a code says the daemon typed it. Where that
/// sentence names something only the desktop has, the terminal's words stand in: the
/// `--overwrite` flag for an existing file, `connect` for a dropped connection, `grants grant`
/// for a chat's ended access. A refusal with no code, or no sentence, is left to its display,
/// `Daemon returned NNN: …`.
fn daemon_sentence(cause: &(dyn std::error::Error + 'static)) -> Option<String> {
    if is_disconnected_refusal(cause) {
        return Some(NOT_CONNECTED_SENTENCE.to_owned());
    }
    let (code, message) = refusal_code_and_message(cause)?;
    let own = || {
        Some(message.trim())
            .filter(|message| !message.is_empty())
            .map(str::to_owned)
    };
    match code {
        NOT_SENT => Some(own().unwrap_or_else(|| "Nothing was sent; run it again.".to_owned())),
        OUTCOME_UNKNOWN => Some(own().unwrap_or_else(|| {
            "Crew couldn't confirm whether this reached the workspace. Check the channel before you retry."
                .to_owned()
        })),
        INSTITUTION_MISMATCH => {
            let details = refusal_institution_details(cause);
            match details.and_then(|details| details["model"].as_str()) {
                Some(model) if is_model_refusal(message, refusal_connection_institution(cause)) => {
                    Some(output::institution_refusal_text(model, details))
                }
                _ => own(),
            }
        }
        MODE_MISMATCH => match refusal_modes(cause) {
            Some((actual, expected)) => Some(output::mode_mismatch_text(actual, expected)),
            None => own(),
        },
        DESTINATION_EXISTS => own().map(|sentence| overwrite_sentence(&sentence)),
        // AO-9: the desktop's button, said as the command that does the same here.
        DEVICE_KEY_MISSING | DEVICE_NOT_RECOGNIZED => {
            own().map(|sentence| output::rejoin_sentence(&sentence))
        }
        GRANT_ENDED => Some(grant_ended_sentence(
            refusal_field(cause, "reason") == Some("settings_changed"),
            None,
        )),
        // OW-9: a setup refusal, or a setup job's failure, with the flag or command that acts
        // on it here, and then what the server or the broker itself printed (L3).
        code if output::is_setup_code(code) => Some(output::with_setup_detail(
            &output::setup_failure_sentence(code, own().as_deref()),
            refusal_code_and_detail(cause).and_then(|(_, detail)| detail),
        )),
        _ => own(),
    }
}

/// The daemon's code for a destination file that exists and was not approved for replacing.
const DESTINATION_EXISTS: &str = "crew_destination_exists";
/// The daemon's code for a saved connection whose device key this computer no longer has
/// (AO-9): `rejoin` makes a new one.
const DEVICE_KEY_MISSING: &str = "crew_device_key_missing";
/// The daemon's code for a member's computer the workspace no longer recognizes (AO-9):
/// `rejoin` adds it again.
const DEVICE_NOT_RECOGNIZED: &str = "crew_device_not_recognized";
/// The daemon's code for a join refused because the person was removed (AO-9).
const JOIN_REMOVED: &str = "crew_join_removed";
/// The daemon's code for something the account path needs on a server whose Crew predates it
/// (AO-9), worded by role.
const ACCOUNT_UNSUPPORTED: &str = "crew_account_unsupported";
/// The setup refusal for a workspace name the account already hosts (AO-9).
const HOST_NAME_IN_USE: &str = "crew_host_name_in_use";
/// The daemon's code for a setup job that was stopped before it finished.
const SETUP_CANCELLED: &str = "crew_setup_cancelled";
/// What a daemon that predates the account path answers in place of its bare 404 (AO-9).
const RESTART_FOR_ACCOUNT: &str =
    "Restart the shared Biorouter daemon to use your server account for Crew.";
/// The same, for withdrawing a chat's permission to read a workspace as the person (AO-12).
const RESTART_FOR_READS: &str =
    "Restart the shared Biorouter daemon to withdraw a chat's permission to read as you.";
/// The daemon's code for a chat whose Crew access ended (T3-BE-7), with `reason`
/// `settings_changed` or `ended`.
const GRANT_ENDED: &str = "crew_grant_ended";
/// The daemon's code for a connection that is not connected.
const NOT_CONNECTED: &str = "crew_not_connected";
/// A disconnected connection, when the command could not name it ([`Api::worded_failure`]
/// names it when it can).
const NOT_CONNECTED_SENTENCE: &str =
    "This connection is disconnected. Run biorouter crew connect, then try again.";
/// The daemon's sentence for a disconnected connection, which a daemon before T3-BE-3 sent
/// untyped (`crew_request_refused`, 400) and a current one sends as [`NOT_CONNECTED`]. It is
/// written for the desktop ("connect in Crew"), so the terminal says its own.
const LEGACY_DISCONNECTED: &str =
    "Crew connection is disconnected; authenticate and connect in Crew";

/// Whether `cause` is the daemon's refusal of a request on a disconnected connection: its
/// code, or an older daemon's untyped sentence for it.
fn is_disconnected_refusal(cause: &(dyn std::error::Error + 'static)) -> bool {
    match refusal_code_and_message(cause) {
        Some((NOT_CONNECTED, _)) => true,
        Some((_, message)) => message.trim().trim_end_matches('.') == LEGACY_DISCONNECTED,
        None => refusal_message(cause)
            .is_some_and(|message| message.trim().trim_end_matches('.') == LEGACY_DISCONNECTED),
    }
}

/// Whether `error` is a refusal because its connection is disconnected.
fn disconnected(error: &anyhow::Error) -> bool {
    error.chain().any(is_disconnected_refusal)
}

/// An existing file's refusal with the flag that replaces it (FILES2-N4): the desktop's
/// "Replace it" is a button this terminal does not have.
fn overwrite_sentence(sentence: &str) -> String {
    const DESKTOP: &str = "Replace it, or choose another name.";
    const TERMINAL: &str = "Add --overwrite to replace it, or save it under another name.";
    match sentence.strip_suffix(DESKTOP) {
        Some(lead) => format!("{lead}{TERMINAL}"),
        None => format!("{sentence} Add --overwrite to replace it."),
    }
}

/// A chat whose Crew access ended (SF2-N4): why, when the daemon said, and the command that
/// grants it again, naming the chat and channel when the command knows them.
fn grant_ended_sentence(settings_changed: bool, grant: Option<(&str, &str)>) -> String {
    let why = if settings_changed {
        "This chat's Crew access ended because Crew settings changed."
    } else {
        "This chat's Crew access ended."
    };
    let (session, channel) = grant.unwrap_or(("SESSION", "CHANNEL"));
    format!("{why} Run biorouter crew grants grant {session} {channel} to grant it again.")
}

/// The daemon's code for an institution refusal on any route (W2-DMN-9 a).
const INSTITUTION_MISMATCH: &str = "crew_institution_mismatch";
/// The daemon's code for a request whose `--expected-mode` is not the connection's (W2-DMN-9 e).
const MODE_MISMATCH: &str = "crew_mode_mismatch";

/// An institution refusal's details: the model, who approved it, the workspace and its
/// institution.
fn refusal_institution_details<'a>(
    cause: &'a (dyn std::error::Error + 'static),
) -> Option<&'a Value> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return refused.institution_refusal.as_ref();
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return refused.institution_refusal.as_ref();
    }
    None
}

/// The connection's institution beside an institution refusal about the connection, not the
/// model.
fn refusal_connection_institution<'a>(
    cause: &'a (dyn std::error::Error + 'static),
) -> Option<&'a str> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return refused.connection_institution.as_deref();
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return refused.connection_institution.as_deref();
    }
    None
}

/// Whether an institution refusal is the model refusal (`check_provider`'s "…the model's
/// resolved affiliation…"), which is said from its details, naming the model and whom it is
/// approved for. Admission's refusal of a connection set to another institution ("This
/// connection is for stanford, but lab belongs to ucsf.") carries the same details, but
/// `connection_institution` beside them marks it: it refuses before any model is judged, so a
/// sentence about the model would contradict itself and advise a local model that is refused
/// too. That one is the daemon's own sentence, as the desktop shows it.
fn is_model_refusal(message: &str, connection_institution: Option<&str>) -> bool {
    message.contains(AFFILIATION_REFUSAL) || connection_institution.is_none()
}

/// A privacy-mode refusal's connection mode and the mode the request required.
fn refusal_modes<'a>(cause: &'a (dyn std::error::Error + 'static)) -> Option<(&'a str, &'a str)> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return refused.modes();
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return refused
            .modes
            .as_ref()
            .map(|(actual, expected)| (actual.as_str(), expected.as_str()));
    }
    None
}

/// A daemon refusal's code and its own text.
fn refusal_code_and_message<'a>(
    cause: &'a (dyn std::error::Error + 'static),
) -> Option<(&'a str, &'a str)> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return Some((refused.kind.as_deref()?, refused.message()));
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return Some((refused.code.as_deref()?, refused.message.as_str()));
    }
    None
}

/// A daemon refusal's own text, with a code or without one.
fn refusal_message<'a>(cause: &'a (dyn std::error::Error + 'static)) -> Option<&'a str> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return Some(refused.message());
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return Some(refused.message.as_str());
    }
    None
}

/// The daemon refusal's other fields ([`crate::daemon_client::REFUSAL_FIELDS`]).
fn refusal_fields<'a>(
    cause: &'a (dyn std::error::Error + 'static),
) -> Option<&'a serde_json::Map<String, Value>> {
    if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
        return Some(refused.fields());
    }
    #[cfg(test)]
    if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
        return Some(&refused.fields);
    }
    None
}

/// One of the daemon refusal's other fields as text, such as `reason`.
fn refusal_field<'a>(cause: &'a (dyn std::error::Error + 'static), key: &str) -> Option<&'a str> {
    refusal_fields(cause)?.get(key)?.as_str()
}

/// A refusal said again for a person, keeping the daemon's code for JSON output.
fn restated(message: impl Into<String>, code: Option<&'static str>) -> anyhow::Error {
    Restated::new(message, code).into()
}

/// A route this CLI needs that the running daemon does not have: a bare 404 (or a 405 where the
/// path matched an older route) with no Crew code. A Crew refusal always carries a code, so a
/// missing connection or grant is never mistaken for an old daemon.
fn older_daemon(error: anyhow::Error, message: &'static str) -> anyhow::Error {
    match refusal(&error) {
        Some(Refusal {
            status: 404 | 405,
            code: None,
        }) => anyhow!(message),
        _ => error,
    }
}

/// UUID-shaped text, the same test the daemon's resolver applies.
fn uuid_shaped(text: &str) -> bool {
    uuid::Uuid::try_parse(text).is_ok()
        || (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `--connection`: an ID as it is, anything else through the daemon's resolver (a saved
/// connection's name, compared without letter case, or its SSH target).
async fn select_connection(client: &Client, text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(
        !text.is_empty(),
        "--connection needs a saved connection's name, SSH target or ID"
    );
    if uuid_shaped(text) {
        return Ok(component(text)?.to_owned());
    }
    let answer = client
        .request(
            "POST",
            "/crew/resolve",
            Some(json!({"connection": text, "selectors": []})),
        )
        .await
        .map_err(|error| older_daemon(error, RESTART_FOR_NAMES))?;
    let connection = &answer["connection"];
    match (connection["status"].as_str(), connection["id"].as_str()) {
        (Some("resolved"), Some(id)) => Ok(component(id)?.to_owned()),
        _ => bail!(
            "No saved Crew connection is named “{text}”. Run biorouter crew connections list to see them."
        ),
    }
}

/// What a selector argument names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Person,
    FormerPerson,
    Team,
    Channel,
}

impl Kind {
    fn wire(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::FormerPerson => "former_person",
            Self::Team => "team",
            Self::Channel => "channel",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Person => "member",
            Self::FormerPerson => "former member",
            Self::Team => "team",
            Self::Channel => "channel",
        }
    }

    /// The ID a selector gives as it is: UUID-shaped text after the kind's optional `@` or `#`.
    fn literal_id(self, text: &str) -> Option<&str> {
        let text = text.trim();
        let bare = match self {
            Self::Person | Self::FormerPerson => text.strip_prefix('@').unwrap_or(text),
            Self::Channel => text.strip_prefix('#').unwrap_or(text),
            Self::Team => text,
        };
        uuid_shaped(bare).then_some(bare)
    }

    /// The selector as a person reads it back: `@bob`, `#methods`, “Analysis Lab”.
    fn shown(self, text: &str) -> String {
        let text = text.trim();
        match self {
            Self::Person | Self::FormerPerson => {
                format!("@{}", text.strip_prefix('@').unwrap_or(text))
            }
            Self::Channel if !text.contains('/') => {
                format!("#{}", text.strip_prefix('#').unwrap_or(text))
            }
            Self::Team | Self::Channel => format!("“{text}”"),
        }
    }
}

/// What a selector named.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    id: String,
    /// The daemon's label: `Bob Lee (@bob)`, `Analysis Lab`, `#methods`. None for an ID given as
    /// it is, which was never looked up.
    label: Option<String>,
    /// A person's username, sent as `expected_username` so the broker refuses a mutation whose
    /// target is not the person who was confirmed.
    username: Option<String>,
}

/// Why a selector did not resolve: the code a script matches on (the resolver's own), and the
/// sentence for a person.
type Unresolved = (&'static str, String);

/// The code of a selector the resolver answered with something this command cannot use.
const LOOKUP_FAILED: &str = "crew_lookup_failed";

/// The status the resolver appends to an archived channel's label (`with_archived` in
/// `routes/crew/names.rs`), which a list shows beside the name.
const ARCHIVED_LABEL_SUFFIX: &str = " · archived";

/// A team's or channel's label as a sentence names it (MSG2-N5): `#archive-me`, not
/// `#archive-me · archived`. A sentence that needs the status says it in words ("… is
/// archived"), and the separator is not ASCII, so kept it would also isolate the whole label.
fn bare_label(label: &str) -> &str {
    let label = label.trim();
    label.strip_suffix(ARCHIVED_LABEL_SUFFIX).unwrap_or(label)
}

/// One resolution from `POST /crew/resolve`, or why it did not resolve.
///
/// A name no channel or team of yours has is said neutrally (M12): "No channel you're in is
/// called #x." is as true of a typo as of a channel renamed or left, where "You're not in a
/// channel called #x" read as a membership problem.
fn target_from(kind: Kind, text: &str, result: &Value) -> std::result::Result<Target, Unresolved> {
    let shown = kind.shown(text);
    match result["status"].as_str() {
        Some("resolved") if result["kind"].as_str() == Some(kind.wire()) => {
            let id = result["id"]
                .as_str()
                .and_then(|id| component(id).ok())
                .ok_or_else(|| {
                    (
                        LOOKUP_FAILED,
                        format!("Biorouter couldn't look up {shown}."),
                    )
                })?;
            let is_person = matches!(kind, Kind::Person | Kind::FormerPerson);
            Ok(Target {
                id: id.to_owned(),
                label: result["label"].as_str().map(|label| match kind {
                    Kind::Channel | Kind::Team => bare_label(label).to_owned(),
                    Kind::Person | Kind::FormerPerson => label.to_owned(),
                }),
                username: result["username"]
                    .as_str()
                    .filter(|_| is_person)
                    .map(str::to_owned),
            })
        }
        Some("unknown_name") => {
            let mut message = match kind {
                Kind::Person => format!("There's no member {shown} in this workspace."),
                Kind::FormerPerson => format!("There's no former member {shown} here."),
                Kind::Team => format!("No team you're in is called {shown}."),
                Kind::Channel => format!("No channel you're in is called {shown}."),
            };
            if let Some(suggestion) = result["did_you_mean"].as_str() {
                message.push_str(&format!(
                    " Did you mean {suggestion}? Usernames must match exactly."
                ));
            }
            Err(("unknown_name", message))
        }
        Some("ambiguous_name") => {
            let mut lines = vec![format!("{shown} matches more than one {}:", kind.noun())];
            lines.extend(
                result["candidates"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|candidate| format!("  {candidate}")),
            );
            lines.push(match kind {
                Kind::Channel if !text.contains('/') => {
                    "Name its team too, like analysis-lab/methods.".to_owned()
                }
                Kind::Channel => {
                    "Use the channel's ID: biorouter crew channels list --show-ids.".to_owned()
                }
                Kind::Team => "Use the team's ID: biorouter crew teams list --show-ids.".to_owned(),
                Kind::Person => "Use their ID: biorouter crew members --show-ids.".to_owned(),
                Kind::FormerPerson => {
                    "Use their ID: biorouter crew workspace show --show-ids.".to_owned()
                }
            });
            Err(("ambiguous_name", lines.join("\n")))
        }
        _ => Err((
            LOOKUP_FAILED,
            format!("Biorouter couldn't look up {shown}."),
        )),
    }
}

/// The output of one command.
#[derive(Debug)]
enum Reply {
    /// A daemon value, rendered for a person by `output` or printed as JSON.
    Show(Value, Box<HumanOptions>),
    /// Sentences for a person; `Value` for JSON.
    Say(Value, Vec<String>),
    /// Printed as it happened (watchers, joining).
    Streamed,
    /// The last value of a streamed command, printed like the lines before it: one JSON value
    /// per line in both JSON formats.
    Last(Value, Box<HumanOptions>),
}

impl Reply {
    fn print(self, format: OutputFormat) -> Result<()> {
        match self {
            Self::Show(value, options) => emit_with(&value, format, &options),
            Self::Last(value, options) => {
                emit_with(&value, output::stream_format(format), &options)
            }
            Self::Say(value, lines) => match format {
                OutputFormat::Text => print_lines(&lines),
                OutputFormat::Json | OutputFormat::StreamJson => emit(&value, format),
            },
            Self::Streamed => Ok(()),
        }
    }
}

fn print_lines(lines: &[String]) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    for line in lines {
        writeln!(stdout, "{line}")?;
    }
    stdout.flush()?;
    Ok(())
}

async fn run(api: &Api, command: CrewCommand) -> Result<Reply> {
    Ok(match command {
        CrewCommand::Daemon(_) | CrewCommand::Credentials(_) => {
            bail!("Daemon and credential commands run before connecting")
        }
        CrewCommand::Status => api.show(api.connections_with_privacy().await?),
        CrewCommand::Setup(args) => setup(api, args, tokio::signal::ctrl_c()).await?,
        CrewCommand::Doctor(target) => {
            let args = SetupArgs {
                target,
                replace_existing: false,
                keep_older: false,
                restart: false,
                restart_workspace: Vec::new(),
                no_restart: false,
                start: Vec::new(),
                check: true,
                agent_access: None,
            };
            setup(api, args, tokio::signal::ctrl_c()).await?
        }
        CrewCommand::Host(args) => host(api, *args, tokio::signal::ctrl_c()).await?,
        CrewCommand::Open(args) => open(api, *args, tokio::signal::ctrl_c()).await?,
        CrewCommand::Connections(command) => connections(api, command).await?,
        CrewCommand::Auth(AuthArgs { setup_job: None }) => {
            let id = api.connection_id().await?;
            api.show(api.client.shared()?.authenticate_ssh(&id).await?)
        }
        CrewCommand::Auth(AuthArgs {
            setup_job: Some(job),
        }) => sign_in_for_setup_job(api, &job).await?,
        CrewCommand::Connect => api.show(api.connect().await?),
        CrewCommand::Disconnect => api.show(api.connection_action("disconnect", json!({})).await?),
        CrewCommand::Join(args) => join(api, args).await?,
        CrewCommand::Rejoin => rejoin(api).await?,
        CrewCommand::Workspace(command) => workspace(api, command).await?,
        CrewCommand::Enroll(command) => enrollment(api, command).await?,
        CrewCommand::Members(args) => members(api, args).await?,
        CrewCommand::Teams(command) => teams(api, command).await?,
        CrewCommand::Channels(command) => channels(api, command).await?,
        CrewCommand::Invites(command) => invitations(api, command).await?,
        CrewCommand::Profile(command) => profile(api, command).await?,
        CrewCommand::Ownership(command) => ownership(api, command).await?,
        CrewCommand::RemoveMember {
            channel,
            member,
            former,
            yes,
        } => remove_member(api, &channel, &member, former, yes).await?,
        CrewCommand::History(args) => {
            let channel = api.your_channel(&args.channel).await?;
            let mut page = api
                .broker(
                    "messages.history",
                    history_params(&channel.id, &args),
                    false,
                )
                .await?;
            AttachmentNames::default().name_page(api, &mut page).await;
            api.show_with(page, api.names().await)
        }
        CrewCommand::Search {
            channel,
            query,
            limit,
            after,
        } => {
            let channel = api.your_channel(&channel).await?;
            let mut params = json!({"channel_id":channel.id,"query":query,"limit":limit});
            if let Some(after) = after {
                params["after"] = json!(after);
            }
            let mut page = api.broker("messages.search", params, false).await?;
            AttachmentNames::default().name_page(api, &mut page).await;
            api.show_with(page, api.names().await)
        }
        CrewCommand::Watch(args) => watch(api, args).await?,
        CrewCommand::Send(args) => send_message(api, args).await?,
        CrewCommand::Context { session } => context(api, &session).await?,
        CrewCommand::Files(command) => file_command(api, command).await?,
        CrewCommand::Tasks(command) => tasks(api, command).await?,
        CrewCommand::Ask { channel, text } => {
            let prompt = text.join(" ");
            ensure!(!prompt.trim().is_empty(), "Say what to ask your agent.");
            start_task(api, &channel, prompt, None, &[]).await?
        }
        CrewCommand::Defaults(command) => defaults(api, command).await?,
        CrewCommand::Grants(command) => grants(api, command).await?,
        CrewCommand::Privacy(command) => privacy(api, command).await?,
    })
}

struct Api {
    client: Client,
    /// The selected connection's ID, resolved from `--connection` before any command runs.
    selected: Option<String>,
    expected_mode: Option<PrivacyMode>,
    expected_policy_epoch: Option<u64>,
    expected_workspace_policy_epoch: Option<u64>,
    request_id: String,
    format: OutputFormat,
    show_ids: bool,
    /// Whether a terminal can answer a question: stdin and stderr are both terminals.
    interactive: bool,
    poll: Duration,
    /// How often a setup job is asked where it stands ([`SETUP_POLL`]).
    setup_poll: Duration,
    connection_id: tokio::sync::OnceCell<String>,
    /// Each channel a selector named, by ID, as the resolver labelled it (`#methods`): what a
    /// refusal about that channel names.
    channel_labels: std::sync::Mutex<std::collections::HashMap<String, String>>,
    /// Where what a streamed command prints goes ([`Self::print`]).
    printed: Printed,
}

/// Where what a streamed command prints goes: the terminal, or in tests lists the test reads,
/// of standard output and of standard error.
enum Printed {
    Terminal,
    #[cfg(test)]
    Kept {
        out: std::sync::Mutex<Vec<String>>,
        err: std::sync::Mutex<Vec<String>>,
    },
}

impl Api {
    /// Print text lines of a streamed command as it goes ([`Printed`]).
    fn print(&self, lines: &[String]) -> Result<()> {
        match &self.printed {
            Printed::Terminal => print_lines(lines),
            #[cfg(test)]
            Printed::Kept { out, .. } => {
                out.lock().expect("printed lines").extend_from_slice(lines);
                Ok(())
            }
        }
    }

    /// Say `line` on standard error, beside what a streamed command prints.
    fn note(&self, line: &str) {
        match &self.printed {
            Printed::Terminal => eprintln!("{line}"),
            #[cfg(test)]
            Printed::Kept { err, .. } => err.lock().expect("printed lines").push(line.to_owned()),
        }
    }

    /// Print one value of a streamed command as it comes, in the format asked for.
    fn print_value(&self, value: &Value, options: &HumanOptions) -> Result<()> {
        let format = output::stream_format(self.format);
        match &self.printed {
            Printed::Terminal => emit_with(value, format, options),
            #[cfg(test)]
            Printed::Kept { out, .. } => {
                let printed = output::formatted(value, format, options)?;
                out.lock().expect("printed lines").push(printed);
                Ok(())
            }
        }
    }

    fn with_expected_mode(&self, body: Value) -> Value {
        add_expected_mode(body, self.expected_mode)
    }

    fn with_run_policy(&self, body: Value) -> Value {
        let mut body = self.with_expected_mode(body);
        if let Some(epoch) = self.expected_policy_epoch {
            body["expected_policy_epoch"] = json!(epoch);
        }
        if let Some(epoch) = self.expected_workspace_policy_epoch {
            body["expected_workspace_policy_epoch"] = json!(epoch);
        }
        body
    }

    fn text(&self) -> bool {
        matches!(self.format, OutputFormat::Text)
    }

    fn human(&self, directory: Directory) -> HumanOptions {
        HumanOptions::new(self.show_ids).with_directory(directory)
    }

    fn show(&self, value: Value) -> Reply {
        self.show_with(value, Directory::default())
    }

    fn show_with(&self, value: Value, directory: Directory) -> Reply {
        Reply::Show(value, Box::new(self.human(directory)))
    }

    fn say(&self, value: Value, lines: Vec<String>) -> Reply {
        Reply::Say(value, lines)
    }

    /// `text`, then the ID when `--show-ids` asked for it.
    fn with_id(&self, text: String, what: &str, id: &str) -> String {
        if self.show_ids {
            format!("{text} [{what} {}]", safe_text(id))
        } else {
            text
        }
    }

    /// A team's or channel's name for a sentence: the daemon's label, else `fallback` for an ID
    /// that was given as it is.
    fn label(&self, target: &Target, fallback: &str, what: &str) -> String {
        let text = target
            .label
            .as_deref()
            .map_or_else(|| fallback.to_owned(), name_text);
        self.with_id(text, what, &target.id)
    }

    /// Print one step of a streamed command: sentences in text, the value as a JSON line.
    fn stream(&self, value: &Value, lines: &[String]) -> Result<()> {
        match self.format {
            OutputFormat::Text => self.print(lines),
            OutputFormat::Json | OutputFormat::StreamJson => {
                emit(value, output::stream_format(self.format))
            }
        }
    }

    async fn connections(&self) -> Result<Value> {
        self.client.request("GET", "/crew/connections", None).await
    }

    /// The saved connections, each with its effective privacy ([`Self::with_effective_privacy`]).
    async fn connections_with_privacy(&self) -> Result<Value> {
        let mut listed = self.connections().await?;
        if let Some(connections) = listed["connections"].as_array_mut() {
            for connection in connections.iter_mut() {
                *connection = self.with_effective_privacy(connection.take()).await;
            }
        }
        Ok(listed)
    }

    /// `connection` with its effective privacy (SF-F1): `effective_mode` (null when it cannot
    /// be read), and the workspace's `workspace_mode` and `workspace_name` when read. Privacy is
    /// Public only when the connection is Public and the workspace allows it, so the workspace
    /// is asked only about a Public connection, and only while it is connected.
    ///
    /// Two more facts are read for a connected connection, as the desktop's status row reads
    /// them. Whether this computer has joined (`joined`, SC2-N5): a connection the host has not
    /// let in yet is connected but not a member, and reads "Not joined yet", never "Connected".
    /// And, when the daemon says the workspace server has stopped saving (`server_storage`,
    /// RES2-N2), whether the person hosts it (`you_host`), since only the host can fix it.
    async fn with_effective_privacy(&self, connection: Value) -> Value {
        let connected = connection["status"].as_str() == Some("connected");
        let Some(id) = connection["id"]
            .as_str()
            .and_then(|id| component(id).ok())
            .map(str::to_owned)
            .filter(|_| connected)
        else {
            return with_privacy_of(connection, None);
        };
        let mut connection = connection;
        let joined = self.joined(&id).await;
        if let Some(joined) = joined {
            connection["joined"] = json!(joined);
        }
        let stopped_saving = connection["server_storage"].is_object();
        let public = connection["mode"].as_str() == Some("public");
        // A person who has not joined cannot read the workspace, and nothing else needs it.
        if joined == Some(false) || !(public || stopped_saving) {
            return with_privacy_of(connection, None);
        }
        // A listing must not wait on a workspace that is slow to answer: after a few seconds
        // its privacy reads as not checked, as it does offline.
        let snapshot = self.quick_snapshot(&id).await;
        if stopped_saving {
            let standing = snapshot.as_ref().map_or(HostStanding::Unknown, |snapshot| {
                host_standing(snapshot, None)
            });
            match standing {
                HostStanding::NotHost => connection["you_host"] = json!(false),
                HostStanding::Unknown => {}
                _ => connection["you_host"] = json!(true),
            }
        }
        if public {
            with_privacy_of(connection, snapshot.as_ref())
        } else {
            with_privacy_of(connection, None)
        }
    }

    /// The person's snapshot of the workspace connection `id` reaches, or `None` when it does
    /// not answer within [`LISTING_WAIT`] or refuses.
    async fn quick_snapshot(&self, id: &str) -> Option<Value> {
        tokio::time::timeout(
            LISTING_WAIT,
            self.client.request(
                "POST",
                &format!("/crew/connections/{id}/request"),
                Some(json!({"method": "workspace.snapshot", "params": {}, "request_id": null})),
            ),
        )
        .await
        .ok()?
        .ok()
    }

    /// The workspace `connection` reaches, named for a sentence, when the person's account hosts
    /// it: as `listing` (a setup check job's list of the server's workspaces, or `Value::Null`)
    /// says when that job checked this connection's own login, else as the person's own snapshot
    /// says, which only a connected connection is asked for. `None` when the account does not
    /// host it, or nothing can say so; the full-access warning then leaves the host's sentence
    /// out, as the desktop's does without a snapshot.
    ///
    /// A listing names the place of the account it checked, and `open` may go on with a saved
    /// connection of another login on the same server (the daemon prefers a connected one), so
    /// its role is that connection's only when the logins agree.
    async fn hosted_workspace(&self, connection: &Value, listing: &Value) -> Option<String> {
        let name = name_text(&connection_name(connection));
        let workspace = connection["workspace_id"].as_str();
        let listed = output::listed_role(listing, workspace).filter(|_| {
            let login = |value: &Value| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|login| !login.is_empty())
                    .map(str::to_owned)
            };
            let checked = login(&listing["server"]["login"]);
            checked.is_some() && checked == login(&connection["ssh_target"])
        });
        if listed.is_some() {
            return (listed.as_deref() == Some("host")).then_some(name);
        }
        let id = connection["id"]
            .as_str()
            .filter(|_| connection["status"].as_str() == Some("connected"))
            .and_then(|id| component(id).ok())?;
        let snapshot = self.quick_snapshot(id).await?;
        match host_standing(&snapshot, None) {
            HostStanding::NotHost | HostStanding::Unknown => None,
            HostStanding::HostElsewhereToo { .. } | HostStanding::OnlyHostComputer { .. } => {
                Some(name)
            }
        }
    }

    /// Whether this computer has joined the connected workspace `id`, from `GET …/join` (the
    /// desktop's "Not joined yet" rule): `false` while the host has not let it in, `true` once
    /// it is a member, and `None` when the daemon could not say in time, or the workspace's
    /// server cannot tell (`unsupported`).
    async fn joined(&self, id: &str) -> Option<bool> {
        let status = tokio::time::timeout(
            LISTING_WAIT,
            self.client
                .request("GET", &format!("/crew/connections/{id}/join"), None),
        )
        .await
        .ok()?
        .ok()?;
        match status["status"].as_str()? {
            "joined" => Some(true),
            "invited" | "approved" | "code_mismatch" | "not_invited" | "expired" | "ready"
            | "removed" => Some(false),
            _ => None,
        }
    }

    async fn connection(&self) -> Result<Value> {
        let response = self.connections().await?;
        let connections = response["connections"]
            .as_array()
            .context("Daemon returned an invalid connection list")?;
        // A command that saved a connection (`host`, `open`) works with it from then on.
        if let Some(id) = self.selected.as_ref().or(self.connection_id.get()) {
            return connections
                .iter()
                .find(|item| item["id"].as_str() == Some(id.as_str()))
                .cloned()
                .context("The selected Crew connection isn't saved on this computer; run biorouter crew connections list");
        }
        match connections.as_slice() {
            [only] => Ok(only.clone()),
            [] => bail!("No Crew connection is saved on this computer. Save the invitation your host sent with biorouter crew connections join-invitation -"),
            // SF2-N6: a wrong command line, exit 2, with the daemon's own code for the case.
            _ => Err(usage(
                "Several Crew connections are saved; choose one with --connection NAME. Run biorouter crew connections list to see them.",
                CONNECTION_REQUIRED,
            )),
        }
    }

    async fn connection_id(&self) -> Result<String> {
        self.connection_id
            .get_or_try_init(|| async {
                let value = self.connection().await?;
                Ok::<_, anyhow::Error>(
                    component(
                        value["id"]
                            .as_str()
                            .context("Daemon returned a connection without its ID")?,
                    )?
                    .to_owned(),
                )
            })
            .await
            .cloned()
    }

    async fn path(&self, suffix: &str) -> Result<String> {
        Ok(format!(
            "/crew/connections/{}{suffix}",
            self.connection_id().await?
        ))
    }

    async fn connection_action(&self, action: &str, body: Value) -> Result<Value> {
        self.client
            .request("POST", &self.path(&format!("/{action}")).await?, Some(body))
            .await
    }

    /// `POST …/connect`. A refused connect to a login on this machine (`crew_iris@localhost`)
    /// is said in the same-host words ([`output::same_host_connect_failure_text`], SETUPHPC2-F-A),
    /// with the code and OpenSSH's words as for any other connect; JSON keeps both.
    async fn connect(&self) -> Result<Value> {
        let error = match self.connection_action("connect", json!({})).await {
            Ok(connected) => return Ok(connected),
            Err(error) => error,
        };
        let Some((code, detail)) = error.chain().find_map(|cause| {
            connect_failure(cause)
                .map(|(code, _, detail)| (code.to_owned(), detail.map(str::to_owned)))
        }) else {
            return Err(error);
        };
        let Ok(connection) = self.connection().await else {
            return Err(error);
        };
        let Some(sentence) = connection["ssh_target"]
            .as_str()
            .and_then(|target| output::same_host_connect_failure_text(&code, target))
        else {
            return Err(error);
        };
        Err(Worded {
            sentence: connect_failure_lines(&code, &sentence, detail.as_deref()),
            source: error,
        }
        .into())
    }

    async fn broker(&self, method: &str, mut params: Value, mutation: bool) -> Result<Value> {
        add_personal_mode(method, &mut params, self.expected_mode);
        if mutation {
            params["idempotency_key"] = json!(self.request_id);
        }
        let body = json!({"method":method,"params":params,"request_id":if mutation {Some(&self.request_id)} else {None}});
        let answer = self.connection_action("request", body).await;
        self.worded(answer, &params).await
    }

    /// A broker read that is only a lookup for a refusal's words: never worded itself.
    async fn lookup(&self, method: &str, params: Value) -> Option<Value> {
        let body = json!({"method":method,"params":params,"request_id":null});
        self.connection_action("request", body).await.ok()
    }

    /// A refusal that can name more than its own text (DW-11, M20, R-2, FILES-F9), said with
    /// what this command knows: the channel it acted on, where a shared file came from, and for
    /// a server that can no longer save, whether the person hosts it. The refusal stays behind
    /// the words, so JSON output keeps its codes. Any other answer is returned as it is.
    async fn worded(&self, answer: Result<Value>, params: &Value) -> Result<Value> {
        let error = match answer {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let Some((code, message)) = error
            .chain()
            .find_map(broker_refusal)
            .map(|(code, message)| (code.to_owned(), message.to_owned()))
        else {
            return Err(error);
        };
        let Some(subject) = output::refusal_subject(&code, &message) else {
            return Err(error);
        };
        let place = self.refusal_place(subject, params).await;
        if place == output::RefusalPlace::default() {
            return Err(error);
        }
        Err(Worded {
            sentence: output::broker_refusal_text_in(&code, &message, &place),
            source: error,
        }
        .into())
    }

    /// What `subject` needs named, as far as this command can read it.
    async fn refusal_place(
        &self,
        subject: output::RefusalSubject,
        params: &Value,
    ) -> output::RefusalPlace {
        let mut place = output::RefusalPlace::default();
        match subject {
            output::RefusalSubject::Channel => {
                if let Some(id) = params["channel_id"].as_str() {
                    place.channel = self.channel_label(id).await;
                }
            }
            output::RefusalSubject::SharedIn(kind) => {
                place.shared_in = self.shared_in(kind, params).await;
            }
            output::RefusalSubject::Storage => {
                // Reading still works on a server that can no longer save.
                if let Some(snapshot) = self.lookup("workspace.snapshot", json!({})).await {
                    let directory = Directory::from_snapshot(&snapshot);
                    place.host = match host_standing(&snapshot, None) {
                        HostStanding::NotHost => Some(false),
                        HostStanding::Unknown => None,
                        _ => Some(true),
                    };
                    place.host_label = output::host_label(&directory);
                }
                if let Ok(connection) = self.connection().await {
                    // The server, not the login: `bob@hpc.ucsf.edu` is on `hpc.ucsf.edu`.
                    place.server = connection["server_label"]
                        .as_str()
                        .or_else(|| {
                            connection["ssh_target"]
                                .as_str()
                                .and_then(|target| target.rsplit('@').next())
                        })
                        .map(str::trim)
                        .filter(|server| !server.is_empty())
                        .map(safe_text);
                }
            }
        }
        place
    }

    /// `#methods` for a channel ID: the resolver's label, else the person's snapshot. `None`
    /// when neither names it.
    async fn channel_label(&self, id: &str) -> Option<String> {
        let known = self
            .channel_labels
            .lock()
            .ok()
            .and_then(|labels| labels.get(id).cloned());
        if let Some(label) = known {
            return Some(name_text(&label));
        }
        let snapshot = self.lookup("workspace.snapshot", json!({})).await?;
        Some(Directory::from_snapshot(&snapshot).channel_label(id))
            .filter(|label| label.starts_with('#'))
    }

    /// The channel the first attachment or reference in `params` from another channel was
    /// shared in (FILES-F9), named from the person's snapshot.
    async fn shared_in(&self, kind: output::SharedKind, params: &Value) -> Option<String> {
        let (key, method, field) = match kind {
            output::SharedKind::Attachment => ("attachments", "blob.status", "blob_id"),
            output::SharedKind::Reference => ("references", "reference.get", "reference_id"),
        };
        let destination = params["channel_id"].as_str();
        for id in params[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let Some(shared) = self.lookup(method, json!({ field: id })).await else {
                continue;
            };
            match shared["channel_id"].as_str() {
                Some(channel) if Some(channel) != destination => {
                    return self.channel_label(channel).await;
                }
                _ => {}
            }
        }
        None
    }

    /// Step `step` of a command that makes several mutations: each gets its own idempotency
    /// key derived from the one request ID, so a retry with `--request-id` replays every step
    /// that already landed instead of colliding with the first. Step 0 is [`Self::broker`].
    async fn broker_step(&self, method: &str, mut params: Value, step: usize) -> Result<Value> {
        if step == 0 {
            return self.broker(method, params, true).await;
        }
        add_personal_mode(method, &mut params, self.expected_mode);
        let key = format!("{}:{step}", self.request_id);
        params["idempotency_key"] = json!(key);
        let body = json!({"method":method,"params":params,"request_id":key});
        let answer = self.connection_action("request", body).await;
        self.worded(answer, &params).await
    }

    async fn snapshot(&self) -> Result<Value> {
        self.broker("workspace.snapshot", json!({}), false).await
    }

    /// Names for text output: the workspace snapshot, when it can be read. JSON output needs
    /// none. When the snapshot cannot be read, a list is still printed, and every ID it cannot
    /// name says so, with the workspace and the ID (R-8, AG-F17).
    async fn names(&self) -> Directory {
        if !self.text() {
            return Directory::default();
        }
        match self.snapshot().await {
            Ok(snapshot) => Directory::from_snapshot(&snapshot),
            Err(error) => {
                let workspace = match self.connection().await {
                    Ok(connection) => connection_name(&connection),
                    Err(_) => "this workspace".to_owned(),
                };
                // W2-CLI-9: an older daemon's untyped refusal is the same fact.
                Directory::names_unavailable(&workspace, disconnected(&error))
            }
        }
    }

    /// A failed command's error, said with what this command knows that the daemon's refusal
    /// does not (CLIDOCS-F6): a disconnected connection is named, with the command that
    /// connects it, in place of the daemon's "authenticate and connect in Crew", which is
    /// written for the desktop. The refusal stays its source, so JSON keeps the daemon's code.
    /// A connection that came back meanwhile, or is on its way, needs no connect.
    async fn worded_failure(&self, error: anyhow::Error) -> anyhow::Error {
        if !disconnected(&error) || error.chain().any(|cause| cause.is::<Worded>()) {
            return error;
        }
        let Ok(connection) = self.connection().await else {
            return error;
        };
        Worded {
            sentence: self.down_sentence(&connection),
            source: error,
        }
        .into()
    }

    /// What a command that needs `connection` up says when it was not, and what to do.
    fn down_sentence(&self, connection: &Value) -> String {
        let name = connection_name(connection);
        let command = |verb: &str| {
            if self.selected.is_some() {
                format!(
                    "biorouter crew --connection {} {verb}",
                    safe_text(&shell_word(&name))
                )
            } else {
                format!("biorouter crew {verb}")
            }
        };
        // L6: once the host deleted the workspace its server stops, so the connection is
        // down for good; connecting again cannot help, and removing it here is what is left.
        let link = &connection["link"]["state"];
        if is_deleted(connection) {
            format!(
                "The host deleted {} on the server. Remove it from this computer with {}.",
                name_text(&name),
                command("connections remove")
            )
        } else if is_over(connection) {
            format!(
                "{} If your host let you in again, run {}.",
                output::membership_ended(&name_text(&name)),
                command("connect")
            )
        } else if link == "connected" || output::comes_back(connection) {
            format!(
                "Reconnecting to {}. Nothing was sent; try again in a moment.",
                name_text(&name)
            )
        } else {
            format!(
                "{} is disconnected. Run {}, then try again.",
                name_text(&name),
                command("connect")
            )
        }
    }

    /// `"Bob Lee" (@bob)`, always both, for a decision about a person; from the snapshot, else
    /// the resolver's label, else `@username`. Never fails: it only labels.
    async fn authority_label(&self, target: &Target) -> String {
        if let Ok(snapshot) = self.snapshot().await {
            let label = output::authority_label(
                &Directory::from_snapshot(&snapshot),
                &target.id,
                self.show_ids,
            );
            if !label.starts_with("Unknown member") {
                return label;
            }
        }
        let text = match (&target.label, &target.username) {
            (Some(label), _) => safe_text(label),
            (None, Some(username)) => format!("@{}", safe_text(username)),
            (None, None) => "this member".to_owned(),
        };
        self.with_id(text, "ID", &target.id)
    }

    async fn session_get(&self, session: &str, action: &str) -> Result<Value> {
        let path = self
            .path(&format!("/sessions/{}/{action}", component(session)?))
            .await?;
        self.client.request("GET", &path, None).await
    }

    /// Resolve selectors in order, in one request. UUID-shaped text is taken as an ID without
    /// asking; anything else goes to the daemon's resolver. Every selector that does not resolve
    /// is reported, and nothing is guessed.
    async fn resolve(&self, selectors: &[(Kind, &str)]) -> Result<Vec<Target>> {
        let mut targets = Vec::with_capacity(selectors.len());
        let mut lookups = Vec::new();
        for (index, (kind, text)) in selectors.iter().enumerate() {
            match kind.literal_id(text) {
                Some(id) => targets.push(Some(Target {
                    id: component(id)?.to_owned(),
                    label: None,
                    username: None,
                })),
                None => {
                    ensure!(
                        !text.trim().is_empty(),
                        "Name the {} this command is for.",
                        kind.noun()
                    );
                    targets.push(None);
                    lookups.push(index);
                }
            }
        }
        if !lookups.is_empty() {
            let body = json!({
                "connection": self.connection_id().await?,
                "selectors": lookups
                    .iter()
                    .map(|&index| json!({"kind": selectors[index].0.wire(), "text": selectors[index].1}))
                    .collect::<Vec<_>>(),
            });
            let answer = self
                .client
                .request("POST", "/crew/resolve", Some(body))
                .await
                .map_err(|error| older_daemon(error, RESTART_FOR_NAMES))?;
            let results = answer["results"]
                .as_array()
                .filter(|results| results.len() == lookups.len())
                .context("The daemon's name lookup answered with the wrong number of results")?;
            let mut problems = Vec::new();
            for (&index, result) in lookups.iter().zip(results) {
                let (kind, text) = selectors[index];
                match target_from(kind, text, result) {
                    Ok(target) => {
                        if let (Kind::Channel, Some(label), Ok(mut labels)) =
                            (kind, target.label.as_deref(), self.channel_labels.lock())
                        {
                            labels.insert(target.id.clone(), label.to_owned());
                        }
                        targets[index] = Some(target);
                    }
                    Err(problem) => problems.push(problem),
                }
            }
            if let Some(&(code, _)) = problems.first() {
                // DW-10: a code, like every refusal the daemon types, so a script can tell an
                // unknown name from an ambiguous one without matching the words. The first
                // problem's code stands for the list.
                let sentences: Vec<String> = problems.into_iter().map(|(_, text)| text).collect();
                return Err(restated(sentences.join("\n"), Some(code)));
            }
        }
        targets
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .context("A name was left unresolved")
    }

    async fn target(&self, kind: Kind, text: &str) -> Result<Target> {
        let mut targets = self.resolve(&[(kind, text)]).await?;
        targets.pop().context("A name was left unresolved")
    }

    /// [`Self::resolve`] for a command only a member of each channel can run (history, search,
    /// watch, send, mark-read, files, tasks, grants). A channel given by ID is checked against
    /// the person's own channels too (AG-F13), so an ID from another workspace, or of a channel
    /// they left, is refused here, as a name would be, rather than reaching the daemon's
    /// "refresh" refusal, which no refresh can help.
    ///
    /// Only a snapshot that lists every channel of theirs can prove an ID absent: one that
    /// leaves some out (`totals.channels`) or cannot be read leaves the ID to the broker, which
    /// authorizes every request either way. Commands a host may run on a channel they are not
    /// in (archive, rename, remove-member, members add) never come here.
    async fn resolve_yours(&self, selectors: &[(Kind, &str)]) -> Result<Vec<Target>> {
        let targets = self.resolve(selectors).await?;
        let by_id: Vec<usize> = selectors
            .iter()
            .enumerate()
            .filter(|(_, (kind, text))| *kind == Kind::Channel && kind.literal_id(text).is_some())
            .map(|(index, _)| index)
            .collect();
        if by_id.is_empty() {
            return Ok(targets);
        }
        let Ok(snapshot) = self.snapshot().await else {
            return Ok(targets);
        };
        let Some(channels) = snapshot["channels"].as_array() else {
            return Ok(targets);
        };
        let listed: std::collections::HashSet<&str> = channels
            .iter()
            .filter_map(|channel| channel["id"].as_str())
            .collect();
        let complete = snapshot["totals"]["channels"]
            .as_u64()
            .is_none_or(|total| usize::try_from(total).is_ok_and(|total| total <= listed.len()));
        if !complete {
            return Ok(targets);
        }
        let problems: Vec<String> = by_id
            .iter()
            .filter(|&&index| !listed.contains(targets[index].id.as_str()))
            .map(|&index| {
                format!(
                    "No channel you're in has the ID {}.",
                    safe_text(&targets[index].id)
                )
            })
            .collect();
        if problems.is_empty() {
            Ok(targets)
        } else {
            Err(restated(problems.join("\n"), Some("unknown_name")))
        }
    }

    /// [`Self::target`] for a channel only its members can use ([`Self::resolve_yours`]).
    async fn your_channel(&self, text: &str) -> Result<Target> {
        let mut targets = self.resolve_yours(&[(Kind::Channel, text)]).await?;
        targets.pop().context("A name was left unresolved")
    }
}

/// `connection` with `effective_mode` from its own mode and `snapshot`'s workspace (SF-F1), and
/// `workspace_mode` and `workspace_name` when the snapshot was read.
fn with_privacy_of(mut connection: Value, snapshot: Option<&Value>) -> Value {
    if !connection.is_object() {
        return connection;
    }
    let workspace_mode = snapshot.and_then(|snapshot| snapshot["workspace"]["mode"].as_str());
    connection["effective_mode"] = json!(output::effective_mode(
        connection["mode"].as_str(),
        workspace_mode
    ));
    if let Some(mode) = workspace_mode {
        connection["workspace_mode"] = json!(mode);
    }
    if let Some(name) = snapshot.and_then(workspace_name_in) {
        connection["workspace_name"] = json!(name);
    }
    connection
}

/// The host's principal ID: projected by newer brokers, else the active principal holding the
/// host's UID.
fn snapshot_host_id(snapshot: &Value) -> Option<String> {
    snapshot["workspace"]["host_principal_id"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            let uid = snapshot["workspace"]["host_uid"].as_u64()?;
            snapshot["principals"]
                .as_array()?
                .iter()
                .find(|person| {
                    person["uid"].as_u64() == Some(uid) && person["active"].as_bool() != Some(false)
                })
                .and_then(|person| person["id"].as_str())
                .map(str::to_owned)
        })
}

/// Each person in `people` with the two facts the text list shows beside them (CLI-15):
/// `is_you` and `is_host`, from the snapshot's actor and host.
fn with_roles(mut people: Value, snapshot: &Value) -> Value {
    let actor = snapshot["actor"]["id"].as_str();
    // An older broker names only the host's UID; one active principal holds it.
    let host = snapshot_host_id(snapshot);
    // Presence (W2-BRK-6), when the broker reports it; an older one reports none, and nothing
    // is invented.
    let online: Option<Vec<&str>> = snapshot["online_principal_ids"]
        .as_array()
        .map(|ids| ids.iter().filter_map(Value::as_str).collect());
    if let Some(people) = people.as_array_mut() {
        for person in people.iter_mut().filter(|person| person.is_object()) {
            let id = person["id"].as_str().map(str::to_owned);
            person["is_you"] = json!(id.is_some() && id.as_deref() == actor);
            person["is_host"] = json!(id.is_some() && id == host);
            if let Some(online) = &online {
                person["is_online"] = json!(id.as_deref().is_some_and(|id| online.contains(&id)));
            }
        }
    }
    people
}

/// Each channel in `channels` with its `unread` count from the snapshot's separate map, which
/// the text list shows (CLI-15). A snapshot without the map (an older broker) adds nothing.
fn with_unread(mut channels: Value, snapshot: &Value) -> Value {
    let Some(unread) = snapshot["unread"].as_object() else {
        return channels;
    };
    if let Some(channels) = channels.as_array_mut() {
        for channel in channels.iter_mut().filter(|channel| channel.is_object()) {
            let count = channel["id"]
                .as_str()
                .and_then(|id| unread.get(id))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            channel["unread"] = json!(count);
        }
    }
    channels
}

fn snapshot_field(snapshot: &Value, field: &str) -> Result<Value> {
    snapshot
        .get(field)
        .cloned()
        .context("Daemon returned an incomplete workspace snapshot")
}

fn add_expected_mode(mut body: Value, expected_mode: Option<PrivacyMode>) -> Value {
    let Some(mode) = expected_mode else {
        return body;
    };
    body["expected_mode"] = Value::from(mode.as_str());
    body
}

fn add_personal_mode(method: &str, params: &mut Value, expected_mode: Option<PrivacyMode>) {
    let ("message.post" | "blob.begin", Some(mode)) = (method, expected_mode) else {
        return;
    };
    params["personal_mode"] = Value::from(mode.as_str());
}

/// A team, file or workspace name: escaped, and isolated (U+2068 … U+2069) when it could hold
/// right-to-left text, so it cannot reorder the words around it. ASCII stays bare, so a copied
/// name holds no invisible characters.
fn name_text(name: &str) -> String {
    let text = safe_text(name.trim());
    if text.is_ascii() {
        text
    } else {
        format!("\u{2068}{text}\u{2069}")
    }
}

/// `#methods`, from a stored channel name.
fn channel_text(name: &str) -> String {
    format!("#{}", name_text(name.trim().trim_start_matches('#')))
}

/// `"Bob Lee" (@bob)`, or `@bob` when the display name is the username: the display rule,
/// applied by `output` so the two never drift.
fn person_text(username: &str, display_name: Option<&str>) -> String {
    let directory = Directory::from_snapshot(&json!({
        "principals": [{"id": "person", "username": username, "display_name": display_name}]
    }));
    output::person_label(&directory, "person", false)
}

/// "Bob" for "Send Bob this code": the first word of a display name, or `@username` when the
/// person set none.
fn first_name(person: &Value) -> String {
    let username = person["username"].as_str().unwrap_or_default();
    let display = person["display_name"]
        .as_str()
        .map(str::trim)
        .filter(|display| !display.is_empty() && display.to_lowercase() != username.to_lowercase());
    match display.and_then(|display| display.split_whitespace().next()) {
        Some(first) => name_text(first),
        None if username.is_empty() => "the host".to_owned(),
        None => format!("@{}", safe_text(username)),
    }
}

/// A username typed after `@` for someone who is not a member yet (an invitation to join): one
/// leading `@` removed. The broker canonicalizes it against the server's accounts.
fn account_name(typed: &str) -> Result<&str> {
    let typed = typed.trim();
    let name = typed.strip_prefix('@').unwrap_or(typed);
    ensure!(
        !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c.is_control()),
        "Type the person's username on the server, like @bob."
    );
    Ok(name)
}

fn same_username(typed: &str, username: &str) -> bool {
    let typed = typed.trim();
    typed.strip_prefix('@').unwrap_or(typed) == username
}

/// A command a shell can run as printed: the word bare when it is plain, else single-quoted.
fn shell_word(text: &str) -> String {
    if !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@/:".contains(&b))
    {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// The route flags a suggested command repeats after `--server LOGIN` (finding 39): the port,
/// key file and jump route of a setup `target`, as it was sent, each escaped for the shell and
/// the terminal, so the command reaches the server the way the person's did. Empty when the
/// person gave none.
fn route_flags(target: &Value) -> String {
    let word = |text: &str| safe_text(&shell_word(text));
    let mut flags = String::new();
    if let Some(port) = target["port"].as_u64() {
        flags.push_str(&format!(" --port {port}"));
    }
    if let Some(identity) = target["identity_file"].as_str() {
        flags.push_str(&format!(" --identity-file {}", word(identity)));
    }
    if let Some(jump) = target["proxy_jump"].as_str() {
        flags.push_str(&format!(" --proxy-jump {}", word(jump)));
    }
    flags
}

/// "in 23 hours", for an invitation's expiry.
fn time_left(seconds: i64) -> String {
    let minutes = (seconds + 59) / 60;
    if minutes < 60 {
        return format!("in {minutes} minute{}", if minutes == 1 { "" } else { "s" });
    }
    let hours = (seconds + 1800) / 3600;
    format!("in {hours} hour{}", if hours == 1 { "" } else { "s" })
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Ask a question on the terminal and return the answer, trimmed.
async fn ask(question: String) -> Result<String> {
    tokio::task::spawn_blocking(move || -> Result<String> {
        let mut stderr = std::io::stderr().lock();
        write!(stderr, "{question} ")?;
        stderr.flush()?;
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        Ok(answer.trim().to_owned())
    })
    .await
    .context("The question could not be asked")?
}

/// How a consequential command is confirmed (CLI-1, CLI-10), matching the desktop's friction:
/// a plain question for archiving a channel or removing someone from it, the name typed again
/// for removing a connection or making anything public.
#[derive(Debug, PartialEq, Eq)]
enum Consent {
    /// `--yes`, or the name given again with `--confirm`.
    Given,
    /// Ask this on the terminal.
    Ask(String),
}

/// A yes-or-no decision: `--yes`, else a question on the terminal, else the terminal refusal
/// (exit status 2, nothing sent).
fn yes_or_ask(
    yes: bool,
    interactive: bool,
    question: String,
    no_terminal: String,
) -> Result<Consent> {
    if yes {
        Ok(Consent::Given)
    } else if interactive {
        Ok(Consent::Ask(question))
    } else {
        Err(needs_a_terminal(no_terminal))
    }
}

async fn ask_yes(question: String, declined: &str) -> Result<()> {
    let answer = ask(format!("{question} [y/N]")).await?;
    ensure!(
        matches!(answer.to_lowercase().as_str(), "y" | "yes"),
        "{declined}"
    );
    Ok(())
}

/// A decision confirmed by typing `phrase` again, as the desktop's typed confirmations are
/// (letter case aside): `--confirm PHRASE`, else a question on the terminal, else the terminal
/// refusal.
fn typed_or_ask(
    phrase: &str,
    confirm: Option<&str>,
    interactive: bool,
    no_terminal: String,
) -> Result<Consent> {
    match confirm {
        Some(typed) => {
            ensure!(
                same_phrase(typed, phrase),
                "Not done: --confirm {} doesn't match {}.",
                safe_text(typed.trim()),
                name_text(phrase)
            );
            Ok(Consent::Given)
        }
        None if interactive => Ok(Consent::Ask(format!(
            "Type {} to confirm:",
            name_text(phrase)
        ))),
        None => Err(needs_a_terminal(no_terminal)),
    }
}

fn same_phrase(typed: &str, phrase: &str) -> bool {
    typed.trim().to_lowercase() == phrase.trim().to_lowercase()
}

/// Ask for `phrase` on the terminal after `lines`, when [`typed_or_ask`] says to.
async fn typed_consent(
    phrase: &str,
    confirm: Option<&str>,
    interactive: bool,
    lines: &[String],
    no_terminal: String,
) -> Result<()> {
    if let Consent::Ask(question) = typed_or_ask(phrase, confirm, interactive, no_terminal)? {
        let mut stderr = std::io::stderr().lock();
        for line in lines {
            writeln!(stderr, "{line}")?;
        }
        drop(stderr);
        let answer = ask(question).await?;
        ensure!(
            same_phrase(&answer, phrase),
            "Not done: that isn't {}.",
            name_text(phrase)
        );
    }
    Ok(())
}

/// A public setting, confirmed by typing the workspace's name.
async fn confirm_public(
    api: &Api,
    workspace: &str,
    confirm: Option<&str>,
    lines: Vec<String>,
    no_terminal: String,
) -> Result<()> {
    typed_consent(workspace, confirm, api.interactive, &lines, no_terminal).await
}

/// The name a typed confirmation asks for: the workspace's own name, else the caller falls
/// back to the saved connection's (`workspacePhraseFor` on the desktop).
fn workspace_name_in(snapshot: &Value) -> Option<String> {
    snapshot["workspace"]["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !uuid_shaped(name))
        .map(str::to_owned)
}

fn connection_name(connection: &Value) -> String {
    connection["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("this connection")
        .to_owned()
}

/// Whether the person hosts the workspace, and whether another of their computers could still
/// act as its host, read from their snapshot.
#[derive(Debug, PartialEq, Eq)]
enum HostStanding {
    NotHost,
    /// The host, and the workspace lists more than one computer enrolled as them. `others` are
    /// the listed computers other than this one. The list is not proof that any of them can still
    /// act as host: a computer stays on it after its connection is removed there, because the
    /// broker drops a device only when its whole member is revoked.
    HostElsewhereToo {
        others: Vec<Value>,
    },
    /// The host, and no other computer of theirs is known: removing this one ends the host
    /// controls for good.
    OnlyHostComputer {
        username: String,
    },
    /// The snapshot could not be read or does not say.
    Unknown,
}

/// The first 16 hex digits of a device ID or a snapshot fingerprint, uppercased: the broker's
/// fingerprint is those digits of the device ID, grouped.
fn fingerprint_digits(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_hexdigit)
        .take(16)
        .map(|digit| digit.to_ascii_uppercase())
        .collect()
}

/// `own_device_id` is this connection's device ID, left out of `others` when it is known.
fn host_standing(snapshot: &Value, own_device_id: Option<&str>) -> HostStanding {
    let actor = &snapshot["actor"];
    let Some(actor_id) = actor["id"].as_str() else {
        return HostStanding::Unknown;
    };
    let workspace = &snapshot["workspace"];
    let hosts = match workspace["host_principal_id"].as_str() {
        Some(host) => host == actor_id,
        None => match (workspace["host_uid"].as_u64(), actor["uid"].as_u64()) {
            (Some(host), Some(uid)) => host == uid,
            _ => return HostStanding::Unknown,
        },
    };
    if !hosts {
        return HostStanding::NotHost;
    }
    let own = own_device_id
        .map(fingerprint_digits)
        .filter(|own| !own.is_empty());
    let others: Vec<Value> = match actor["devices"].as_array() {
        // One listed computer is this one, or the only one there is.
        Some(devices) if devices.len() > 1 => devices
            .iter()
            .filter(|device| {
                own.as_deref().is_none_or(|own| {
                    device["fingerprint"]
                        .as_str()
                        .map(fingerprint_digits)
                        .as_deref()
                        != Some(own)
                })
            })
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    if others.is_empty() {
        HostStanding::OnlyHostComputer {
            username: actor["username"].as_str().unwrap_or_default().to_owned(),
        }
    } else {
        HostStanding::HostElsewhereToo { others }
    }
}

/// The device ID of the computer a saved connection belongs to, when the daemon says.
fn own_device_id(connection: &Value) -> Option<&str> {
    connection["device_id"]
        .as_str()
        .filter(|device| !fingerprint_digits(device).is_empty())
}

/// What `connections remove` says about hosting before it asks, or its refusal (CLI-1).
/// `workspace` is already escaped for display, and `own_device_known` says whether `others`
/// has this computer left out.
fn host_removal_notice(
    standing: &HostStanding,
    workspace: &str,
    own_device_known: bool,
    give_up_host_controls: bool,
    options: &HumanOptions,
) -> Result<Option<String>> {
    Ok(match standing {
        HostStanding::NotHost => None,
        HostStanding::OnlyHostComputer { username } if !give_up_host_controls => {
            let invite = if username.is_empty() {
                "biorouter crew enroll invite @YOUR_USERNAME --add-device".to_owned()
            } else {
                format!(
                    "biorouter crew enroll invite @{} --add-device",
                    safe_text(username)
                )
            };
            return Err(restated(
                format!(
                    "Not removed. You host {workspace}, and no other computer of yours can act as its host. Removing it here ends the host controls for good: nobody could let people in, change its privacy or remove anyone again.\nTo keep them, first add another computer with {invite}.\nTo remove it anyway, add --give-up-host-controls."
                ),
                Some("crew_host_controls_would_end"),
            ));
        }
        HostStanding::OnlyHostComputer { .. } => Some(format!(
            "You host {workspace} and no other computer of yours can act as its host, so its host controls end for good."
        )),
        HostStanding::HostElsewhereToo { others } => {
            let listed = if own_device_known {
                format!(
                    "You host {workspace}. Its host controls continue only if one of your other enrolled computers still has {workspace} saved:"
                )
            } else {
                format!(
                    "You host {workspace}. Its host controls continue only if another of your enrolled computers still has {workspace} saved. These computers are enrolled as you, this one among them:"
                )
            };
            let mut notice = vec![listed];
            notice.extend(
                others
                    .iter()
                    .map(|device| format!("  {}", output::device_text(device, options))),
            );
            notice.push(format!(
                "A computer stays on this list after its connection is removed there. If none of them still has {workspace} saved, removing it here ends the host controls for good."
            ));
            Some(notice.join("\n"))
        }
        HostStanding::Unknown => Some(format!(
            "Biorouter couldn't check whether you host {workspace}. If you do and this is your only computer in it, removing it ends the host controls for good."
        )),
    })
}

/// The host-controls refusal of a connection whose server runs an older Crew (AO-9), with the
/// way to keep the host controls without another computer: updating Crew on the server makes
/// them follow the account. Any other error is returned as it is.
fn update_crew_first(error: anyhow::Error, connection: &Value) -> anyhow::Error {
    const CODE: &str = "crew_host_controls_would_end";
    if error_code(&error).as_deref() != Some(CODE) {
        return error;
    }
    let login = connection["ssh_target"].as_str().unwrap_or_default();
    restated(
        format!(
            "{error}\n{}",
            output::update_crew_for_host_controls(&server_label(connection), login)
        ),
        Some(CODE),
    )
}

/// What `connections remove` knows before it asks: the saved connection, whether its host
/// deleted the workspace, and the workspace snapshot when it can be read. A workspace its host
/// deleted has no host controls left to lose, and its server answers nothing but that it was
/// deleted, so it is not asked who hosts it (L7). A connection that is down is connected once
/// first: a member who was offline when the host deleted the workspace learns it here, from
/// the connect's `crew_workspace_deleted`, instead of being warned about host controls the
/// workspace no longer has. A connect that fails otherwise leaves the snapshot unknown.
///
/// That connect is only a look: whether the person wants the connection stays as it was, and the
/// daemon ends one they do not want by itself, so nothing is left to undo, also after a Ctrl-C.
/// What is over is not looked at: nobody there answers this account any more.
async fn removal_view(api: &Api) -> Result<(Value, bool, Option<Value>)> {
    let mut connection = api.connection().await?;
    if is_over(&connection) {
        let deleted = is_deleted(&connection);
        return Ok((connection, deleted, None));
    }
    let mut snapshot = api.snapshot().await;
    if snapshot.as_ref().is_err_and(disconnected) {
        let looked = api.connection_action("connect?look=true", json!({})).await;
        connection = api.connection().await?;
        if looked.is_ok() && !is_over(&connection) {
            snapshot = api.snapshot().await;
        }
    }
    let deleted = is_deleted(&connection);
    Ok((connection, deleted, snapshot.ok()))
}

/// Whether the host deleted the workspace of `connection`.
fn is_deleted(connection: &Value) -> bool {
    connection["workspace_deleted"].as_bool() == Some(true)
        || connection["link"]["reason"] == "deleted"
}

/// Whether the workspace of `connection` is gone, or no longer has this account.
fn is_over(connection: &Value) -> bool {
    is_deleted(connection) || connection["link"]["state"] == "ended"
}

/// `connections remove` (CLI-1): delete the saved connection and this computer's device key.
/// For a host's only computer that ends the host controls for good, so it is refused unless
/// `--give-up-host-controls` says so; every removal is confirmed by typing the name, and what
/// removing it means for the host controls is said first, on stderr when nothing is asked.
async fn remove_connection(
    api: &Api,
    confirm: Option<&str>,
    give_up_host_controls: bool,
) -> Result<Reply> {
    let (connection, deleted, snapshot) = removal_view(api).await?;
    let name = connection_name(&connection);
    let shown = name_text(&name);
    let own_device = own_device_id(&connection);
    let standing = match &snapshot {
        _ if is_over(&connection) => HostStanding::NotHost,
        Some(snapshot) => host_standing(snapshot, own_device),
        None => HostStanding::Unknown,
    };
    let workspace_name = snapshot.as_ref().and_then(workspace_name_in);
    let workspace = workspace_name
        .as_deref()
        .map_or_else(|| shown.clone(), name_text);
    let mut lines = vec![if deleted {
        format!(
            "Remove {shown} from this computer? The host deleted it on the server, so this removes what is left of it here, including this computer's device key for it."
        )
    } else {
        format!(
            "Remove {shown} from this computer? It disconnects, ends every chat's access through it and deletes this computer's device key for the workspace. Your messages stay on the server."
        )
    }];
    if !deleted {
        // AO-11: a chat granted through this connection cannot be granted through a new one.
        lines.push(output::REMOVAL_KEEPS_CHATS_HERE.to_owned());
    }
    // AO-9: on a server whose Crew knows the account, the account keeps the workspace, the host
    // controls included, so nothing here is refused; on an older one the guard stays.
    let account = connection["account_identity"].as_bool() == Some(true);
    let notice = if deleted {
        None
    } else if account {
        Some(output::account_removal_notice(
            !matches!(standing, HostStanding::NotHost | HostStanding::Unknown),
            &workspace,
            workspace_name.as_deref().unwrap_or(&name),
            &server_label(&connection),
            connection["ssh_target"].as_str().unwrap_or_default(),
        ))
    } else {
        host_removal_notice(
            &standing,
            &workspace,
            own_device.is_some(),
            give_up_host_controls,
            &HumanOptions::new(api.show_ids),
        )
        .map_err(|error| update_crew_first(error, &connection))?
    };
    if let Some(notice) = notice {
        if confirm.is_some() || !api.interactive {
            eprintln!("{notice}");
        }
        lines.push(notice);
    }
    typed_consent(
        &name,
        confirm,
        api.interactive,
        &lines,
        format!(
            "Removing {shown} deletes this computer's device key for the workspace. There is no terminal to ask in, so confirm with --confirm {}.",
            safe_text(&shell_word(&name))
        ),
    )
    .await?;
    let result = api
        .client
        .request("DELETE", &api.path("").await?, None)
        .await?;
    Ok(api.say(result, vec![format!("Removed {shown} from this computer.")]))
}

async fn connections(api: &Api, command: ConnectionCommand) -> Result<Reply> {
    Ok(match command {
        ConnectionCommand::List => api.show(api.connections_with_privacy().await?),
        ConnectionCommand::Show => {
            let connection = api.connection().await?;
            api.show(api.with_effective_privacy(connection).await)
        }
        // SF-F3: the host's first step and a joiner's are this one command, the same as
        // `enroll prepare`, so the key is described for both uses in one set of words.
        ConnectionCommand::Prepare => api.show(prepare(api).await?),
        ConnectionCommand::Save { input } => {
            let body: Value = serde_json::from_str(&read_input(&input)?)
                .context("Connection input must be a JSON descriptor")?;
            api.show(
                api.client
                    .request("POST", "/crew/connections", Some(body))
                    .await?,
            )
        }
        ConnectionCommand::Update { input } => {
            let body: Value = serde_json::from_str(&read_input(&input)?)
                .context("Connection input must be a JSON descriptor")?;
            api.show(
                api.client
                    .request("PATCH", &api.path("").await?, Some(body))
                    .await?,
            )
        }
        ConnectionCommand::Remove {
            confirm,
            give_up_host_controls,
        } => remove_connection(api, confirm.as_deref(), give_up_host_controls).await?,
        ConnectionCommand::JoinInvitation(args) => join_invitation(api, *args).await?,
        ConnectionCommand::Invitation { invitee } => {
            let invitation = fetch_invitation(api, invitee.as_deref()).await?;
            let lines = invitation_lines(&invitation);
            api.say(invitation, lines)
        }
        ConnectionCommand::SetAccess {
            access,
            folder,
            yes,
        } => set_access(api, access, folder.as_deref(), yes).await?,
    })
}

/// The saved connection's own fields, as `PATCH /crew/connections/{id}` takes them back: an
/// edit changes what it means to and keeps the rest. `remote_access` is kept only when the
/// daemon reports it, since an older daemon refuses a field it does not know.
fn saved_fields(connection: &Value) -> serde_json::Map<String, Value> {
    let mut input = serde_json::Map::new();
    for key in [
        "name",
        "ssh_target",
        "port",
        "identity_file",
        "proxy_jump",
        "socket_path",
        "owner_uid",
        "workspace_id",
        "workspace_public_key",
        "remote_root",
        "remote_execution",
        "remote_access",
        "cluster_connection_id",
        "mode",
        "institution_id",
    ] {
        if let Some(value) = connection.get(key) {
            input.insert(key.into(), value.clone());
        }
    }
    input
}

/// The server a saved connection reaches, as a sentence names it: the daemon's label, else the
/// host part of the login (`bob@hpc.ucsf.edu` is on `hpc.ucsf.edu`).
fn server_label(connection: &Value) -> String {
    connection["server_label"]
        .as_str()
        .or_else(|| {
            connection["ssh_target"]
                .as_str()
                .and_then(|target| target.rsplit('@').next())
        })
        .map(str::trim)
        .filter(|server| !server.is_empty())
        .map_or_else(|| "the server".to_owned(), safe_text)
}

/// A work folder on the server as the connection saves it: a full path, or `~/…` once the
/// daemon knows the account's home there (`server_access.home`, from the bridge). The bridge
/// checks the folder itself; this only refuses what cannot be one.
fn work_folder(text: &str, connection: &Value, server: &str) -> Result<String> {
    let text = text.trim();
    let home = connection["server_access"]["home"]
        .as_str()
        .filter(|home| home.starts_with('/'));
    let folder = match (text.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => format!("{}/{rest}", home.trim_end_matches('/')),
        _ => text.to_owned(),
    };
    if folder.starts_with('/') && folder != "/" && !folder.contains(['\n', '\r', '\0']) {
        Ok(folder)
    } else {
        Err(usage(
            format!("Give the work folder's full path on {server}, like /home/you/crew-work/lab."),
            FOLDER_REQUIRED,
        ))
    }
}

/// `connections set-access off|folder|full` (OW-6): what the connection's agents may do on its
/// server. Full runs commands as the person's own account, so it is asked once, with what that
/// means; folder and off are not. Saving moves the connection's policy epoch, which ends every
/// chat's access through it, and that is said when it happened.
async fn set_access(
    api: &Api,
    access: AgentAccess,
    folder: Option<&str>,
    yes: bool,
) -> Result<Reply> {
    let connection = api.connection().await?;
    let name = connection_name(&connection);
    let shown = name_text(&name);
    let server = server_label(&connection);
    // A daemon that reports the level saves it; an older one has only the folder.
    let knows_levels = connection.get("remote_access").is_some();
    let folder = folder
        .map(|folder| work_folder(folder, &connection, &server))
        .transpose()?;
    let existing = connection["remote_root"]
        .as_str()
        .filter(|root| !root.is_empty())
        .map(str::to_owned);
    let folder_or_existing = || {
        folder.clone().or_else(|| existing.clone()).ok_or_else(|| {
            usage(
                format!("Choose the folder agents work in on {server}: add --folder /path/on/the/server."),
                FOLDER_REQUIRED,
            )
        })
    };
    let mut input = saved_fields(&connection);
    // What full access means, said with the result when --yes skipped the question.
    let mut warned = None;
    let line = match access {
        AgentAccess::Off => {
            ensure!(
                folder.is_none(),
                "--folder is for folder or full access; off uses no folder."
            );
            input.insert("remote_root".into(), Value::Null);
            input.insert("remote_execution".into(), json!(false));
            if knows_levels {
                input.insert("remote_access".into(), json!("folder"));
            }
            format!("Agents can't work on {server} through {shown} now.")
        }
        AgentAccess::Folder => {
            let root = folder_or_existing()?;
            // A kernel that cannot confine commands (Landlock ABI below 3) refuses every
            // command in a folder, so the folder is for files there, and that is said.
            let confined = connection["server_access"]["confined_execution_available"].as_bool()
                != Some(false);
            let line = if confined {
                format!(
                    "Agents can work in {} on {server}, confined to that folder.",
                    safe_text(&root)
                )
            } else {
                format!(
                    "Agents can read and write files in {} on {server}. Its kernel can't confine commands to a folder, so running them there needs full access: biorouter crew connections set-access full.",
                    safe_text(&root)
                )
            };
            input.insert("remote_root".into(), json!(root));
            input.insert("remote_execution".into(), json!(confined));
            if knows_levels {
                input.insert("remote_access".into(), json!("folder"));
            }
            line
        }
        AgentAccess::Full => {
            ensure!(knows_levels, RESTART_FOR_FULL_ACCESS);
            if connection["server_access"]["full_access_available"].as_bool() == Some(false) {
                return Err(restated(
                    format!("The Crew in your account on {server} can't give full access yet. Update it with biorouter crew setup, then try again."),
                    None,
                ));
            }
            let root = folder_or_existing()?;
            warned = confirm_full_access(api, &connection, yes).await?;
            let line = format!(
                "Agents can work as you on {server}, starting in {}.",
                safe_text(&root)
            );
            input.insert("remote_root".into(), json!(root));
            input.insert("remote_execution".into(), json!(true));
            input.insert("remote_access".into(), json!("full"));
            line
        }
    };
    let saved = api
        .client
        .request("PATCH", &api.path("").await?, Some(Value::Object(input)))
        .await?;
    let mut lines = vec![line];
    lines.extend(warned);
    if saved["policy_epoch"] != connection["policy_epoch"] && !saved["policy_epoch"].is_null() {
        lines.push(format!(
            "This ended every chat's and task's access through {shown}; grant it again where you need it."
        ));
    }
    Ok(api.say(saved, lines))
}

/// `set-access full`'s one question (OW-6), with what full access means
/// ([`full_access_warning`], the host's authority included on the host's account), or, with
/// `--yes`, that warning to say with the result, which this answers. Nothing is sent before
/// the terminal refusal; the account is looked up only once there is a question or a text
/// result to say it in.
async fn confirm_full_access(api: &Api, connection: &Value, yes: bool) -> Result<Option<String>> {
    let server = server_label(connection);
    let consent = yes_or_ask(
        yes,
        api.interactive,
        String::new(),
        format!("Full access lets agents run anything as you on {server}. There is no terminal to ask in, so add --yes."),
    )?;
    let asks = matches!(consent, Consent::Ask(_));
    let hosted = if asks || api.text() {
        api.hosted_workspace(connection, &Value::Null).await
    } else {
        None
    };
    let warning = full_access_warning(hosted.as_deref());
    if !asks {
        return Ok(Some(warning));
    }
    let shown = name_text(&connection_name(connection));
    ask_yes(
        full_access_question(&server, &shown, &warning),
        "Nothing was changed.",
    )
    .await?;
    Ok(None)
}

/// The question `set-access full` asks on a terminal: what an agent can do through `shown` on
/// `server`, then `warning` ([`full_access_warning`]).
fn full_access_question(server: &str, shown: &str, warning: &str) -> String {
    format!("Let agents work as you on {server}? Through {shown}, an agent can run any command your account can, read and change any file it can reach, use the network, and start jobs that keep running after its task ends. {warning} Public models never get this access.")
}

async fn prepare(api: &Api) -> Result<Value> {
    api.client
        .request("POST", "/crew/devices/prepare", Some(json!({})))
        .await
}

/// The host's invitation message (`GET …/invitation`), naming `invitee` when given.
async fn fetch_invitation(api: &Api, invitee: Option<&str>) -> Result<Value> {
    let mut path = api.path("/invitation").await?;
    if let Some(invitee) = invitee.map(str::trim).filter(|invitee| !invitee.is_empty()) {
        path.push_str("?invitee=");
        path.push_str(&urlencoding::encode(invitee));
    }
    api.client
        .request("GET", &path, None)
        .await
        .map_err(|error| older_daemon(error, RESTART_FOR_JOINING))
}

/// The invitation message, line by line, exactly as the person copies it.
fn invitation_lines(invitation: &Value) -> Vec<String> {
    let text = invitation["message"]
        .as_str()
        .or_else(|| invitation["line"].as_str())
        .unwrap_or_default();
    text.lines().map(safe_text).collect()
}

async fn join_invitation(api: &Api, args: JoinInvitationArgs) -> Result<Reply> {
    let from_stdin = args.input == Path::new("-");
    let pasted = read_input(&args.input)?;
    ensure!(
        !pasted.trim().is_empty(),
        "Paste the whole invitation your host sent, or the brcrew1: line in it."
    );
    let mut request = invitation_request(&pasted, &args)?;
    let answer = from_invitation(api, &request, true).await?;
    let preview = answer
        .get("preview")
        .filter(|preview| preview.is_object())
        .context("The daemon did not describe the invitation")?;
    // SC2-N1: a connection saved from someone else's invitation, never connected, is offered
    // for replacement, and replaced only when the person asks with --replace.
    let replaceable = preview["replaceable_connection_id"].as_str();
    if args.replace && replaceable.is_none() {
        return Err(usage(
            "There's no saved connection for this workspace that this invitation can replace. Run it again without --replace.",
            NOTHING_TO_REPLACE,
        ));
    }
    let saved_names = saved_connection_names(api).await;
    let mut summary = invitation_summary(preview, args.preparation_id.is_some());
    summary.extend(saved_connection_lines(preview, &saved_names, args.replace));
    if args.replace {
        request["replace"] = json!(replaceable);
    }
    if args.preview {
        return Ok(api.say(answer.clone(), summary));
    }
    let missing = missing_choices(preview);
    if !missing.is_empty() {
        if api.text() {
            print_lines(&summary)?;
        }
        bail!("Saving this invitation needs {}.", missing.join(", "));
    }
    let mut asked = false;
    if !args.yes {
        if from_stdin {
            return Err(needs_a_terminal(
                "Add --yes to save this connection: the invitation came from stdin, so there is no terminal to ask in. Run with --preview to check it first.",
            ));
        }
        if !api.interactive {
            return Err(needs_a_terminal(
                "Add --yes to save this connection; there is no terminal to ask in. Run with --preview to check it first.",
            ));
        }
        let mut stderr = std::io::stderr().lock();
        for line in &summary {
            writeln!(stderr, "{line}")?;
        }
        drop(stderr);
        let answer = ask("Save this connection? [y/N]".into()).await?;
        ensure!(
            matches!(answer.to_lowercase().as_str(), "y" | "yes"),
            "Nothing was saved."
        );
        asked = true;
    }
    let saved = match from_invitation(api, &request, false).await {
        Ok(saved) => saved,
        Err(error) => return Err(saved_conflict(error, preview, &saved_names)),
    };
    let connection = saved
        .get("connection")
        .filter(|connection| connection.is_object())
        .context("The daemon did not return the saved connection")?;
    let name = connection["name"].as_str().unwrap_or("the connection");
    let mut lines = if asked || !api.text() {
        Vec::new()
    } else {
        summary
    };
    lines.push(api.with_id(
        format!("Saved {}.", name_text(name)),
        "connection ID",
        connection["id"].as_str().unwrap_or_default(),
    ));
    lines.extend(next_steps(
        name,
        args.preparation_id.is_some(),
        connection["status"].as_str() == Some("connected"),
    ));
    Ok(api.say(saved, lines))
}

/// What to run after saving a connection (CLI-9). A host saving their own workspace
/// (`--preparation-id`) already runs Crew there, so they sign in and then set the workspace
/// up. Anyone else sets Crew up in their own account first (L5): setup signs in, installs Crew
/// there when it is missing, and connects; then they join. The first step is skipped when the
/// connection is already up.
fn next_steps(name: &str, hosting: bool, connected: bool) -> Vec<String> {
    let command = |verb: &str| {
        format!(
            "biorouter crew --connection {} {verb}",
            safe_text(&shell_word(name))
        )
    };
    let (first, then) = if hosting {
        ("auth", "workspace bootstrap")
    } else {
        ("setup", "join")
    };
    if connected {
        vec![format!("Next: {}", command(then))]
    } else if hosting {
        vec![
            format!("Next: {}", command(first)),
            format!("Then: {}", command(then)),
        ]
    } else {
        vec![
            format!(
                "Next: {} (signs in, installs Crew in your account there if it's missing, and connects)",
                command(first)
            ),
            format!("Then: {}", command(then)),
        ]
    }
}

/// `POST /crew/connections/from-invitation`'s body: the pasted text and every choice made.
fn invitation_request(pasted: &str, args: &JoinInvitationArgs) -> Result<Value> {
    let mut body = json!({"invitation": pasted});
    if let Some(username) = &args.username {
        let username = username.trim();
        body["username"] = json!(username.strip_prefix('@').unwrap_or(username));
    }
    if let Some(mode) = args.mode {
        body["mode"] = json!(mode.as_str());
    }
    if let Some(institution) = &args.institution_id {
        body["institution_id"] = json!(institution);
    }
    let mut advanced = serde_json::Map::new();
    let identity_file = args
        .identity_file
        .as_deref()
        .map(|path| {
            absolute_local_path(path, etcetera::home_dir().ok(), || {
                Ok(std::env::current_dir()?)
            })
        })
        .transpose()?;
    for (key, value) in [
        ("ssh_target", &args.ssh_target),
        ("identity_file", &identity_file),
        ("proxy_jump", &args.proxy_jump),
        ("name", &args.name),
        ("remote_root", &args.remote_root),
        ("preparation_id", &args.preparation_id),
    ] {
        if let Some(value) = value {
            advanced.insert(key.into(), json!(value));
        }
    }
    if let Some(port) = args.port {
        advanced.insert("port".into(), json!(port));
    }
    if args.remote_execution {
        advanced.insert("remote_execution".into(), json!(true));
    }
    if !advanced.is_empty() {
        body["advanced"] = Value::Object(advanced);
    }
    Ok(body)
}

/// A local file path as the daemon needs it, absolute (CLI-19): a leading `~/` (or `~\` on
/// Windows) is the home folder, since a shell leaves `--identity-file=~/.ssh/key` as it is,
/// and a relative path is taken from the current folder, as the files commands take theirs.
/// An empty value is left for the daemon to judge.
fn absolute_local_path(
    text: &str,
    home: Option<std::path::PathBuf>,
    current_dir: impl FnOnce() -> Result<std::path::PathBuf>,
) -> Result<String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    // What follows `~` and a separator, or "" for a bare `~`. `~bob/key` is not in it.
    let under_home = match text.strip_prefix('~') {
        Some("") => Some(""),
        Some(rest) => rest.strip_prefix(std::path::is_separator),
        None => None,
    };
    let path = if let Some(rest) = under_home {
        let home = home.context("Biorouter couldn't find your home folder for the ~ in --identity-file; give the full path")?;
        if rest.is_empty() {
            home
        } else {
            home.join(rest)
        }
    } else if Path::new(text).is_absolute() {
        return Ok(text.to_owned());
    } else {
        current_dir()?.join(text)
    };
    path.to_str()
        .map(str::to_owned)
        .context("Crew local paths must be valid Unicode")
}

async fn from_invitation(api: &Api, request: &Value, preview: bool) -> Result<Value> {
    let mut body = request.clone();
    body["preview"] = json!(preview);
    api.client
        .request("POST", "/crew/connections/from-invitation", Some(body))
        .await
        .map_err(|error| older_daemon(error, RESTART_FOR_JOINING))
}

/// "Private · ucsf", "Private" or "Public".
fn privacy_badge(mode: Option<&str>, institution: Option<&str>) -> String {
    match (mode, institution.filter(|id| !id.is_empty())) {
        (Some("private"), Some(institution)) => format!("Private · {}", safe_text(institution)),
        (Some("private"), None) => "Private".into(),
        (Some("public"), _) => "Public".into(),
        _ => "not stated".into(),
    }
}

/// What the invitation says and what saving it would do, as the Join screen shows it. A host
/// saving their own workspace (`--preparation-id`, what `biorouter-crew start` printed) is not
/// invited and does not join: it is their workspace, and they host it (SF-F3).
fn invitation_summary(preview: &Value, hosting: bool) -> Vec<String> {
    let field = |key: &str| preview[key].as_str().filter(|value| !value.is_empty());
    let workspace = field("workspace_label")
        .or_else(|| field("workspace_name"))
        .map_or_else(|| "a workspace".to_owned(), name_text);
    let mut lines = vec![if hosting {
        format!("Your workspace {workspace}")
    } else {
        format!("Invitation to {workspace}")
    }];
    let host = field("host_username").map(|host| person_text(host, field("host_display_name")));
    // SC2-N5: the server by the name the desktop shows (`server_label`: the person's own SSH
    // alias for it, else its host), not the address the invitation resolved.
    let server = field("server_label")
        .or_else(|| field("server"))
        .or_else(|| field("ssh_host"))
        .map(safe_text);
    match (&host, &server) {
        (Some(host), Some(server)) => lines.push(format!("  Hosted by {host} on {server}")),
        (Some(host), None) => lines.push(format!("  Hosted by {host}")),
        (None, Some(server)) => lines.push(format!("  On {server}")),
        (None, None) => {}
    }
    // SETUPHPC2-F-C: a member on the workspace's own server signs in to this machine.
    if field("proxy_jump").is_none() {
        if let Some((_, here)) = field("ssh_target").and_then(output::loopback_login) {
            lines.push(format!(
                "  Crew will connect to this machine ({}).",
                safe_text(here)
            ));
        }
    }
    let workspace_privacy =
        privacy_badge(field("workspace_mode"), field("workspace_institution_id"));
    lines.push(format!("  Workspace privacy: {workspace_privacy}"));
    if let Some(fingerprint) = field("fingerprint") {
        lines.push(format!("  Fingerprint: {}", safe_text(fingerprint)));
    }
    if let Some(username) = field("username") {
        let server = server.as_deref().unwrap_or("the server");
        lines.push(format!(
            "  Your username on {server}: {}",
            safe_text(username)
        ));
    }
    // SC2-N1: the invitation names one account, and this computer's SSH settings sign in to the
    // server as another: someone else's invitation, which the host must replace.
    let mismatch = &preview["login_mismatch"];
    if let (Some(config_user), Some(invitee)) = (
        mismatch["config_user"]
            .as_str()
            .filter(|user| !user.is_empty()),
        mismatch["invitee"].as_str().filter(|user| !user.is_empty()),
    ) {
        lines.push(format!(
            "  This invitation is for @{}, but this computer signs in to {} as {}. Ask your host for your own invitation.",
            safe_text(invitee),
            server.as_deref().unwrap_or("the server"),
            safe_text(config_user)
        ));
    }
    let choice = privacy_badge(field("mode"), field("institution_id"));
    lines.push(if hosting {
        format!("  You'll host it as {choice}.")
    } else {
        format!("  You'll join as {choice}.")
    });
    if let (Some(workspace_institution), Some(chosen)) =
        (field("workspace_institution_id"), field("institution_id"))
    {
        if workspace_institution != chosen {
            lines.push(format!(
                "  {workspace} uses {}; you chose {}.",
                safe_text(workspace_institution),
                safe_text(chosen)
            ));
        }
    }
    if let Some(conflict) = field("institution_conflict") {
        lines.push(format!("  {}", safe_text(conflict)));
    }
    if preview["mode_differs"].as_bool() == Some(true) {
        lines.push(format!(
            "  {workspace} is {workspace_privacy}. Your connection will be {choice}."
        ));
    }
    if let Some(name) = field("name") {
        lines.push(format!(
            "  Connection name on this computer: {}",
            name_text(name)
        ));
    }
    lines
}

/// The code of `join-invitation --replace` when nothing saved can be replaced.
const NOTHING_TO_REPLACE: &str = "crew_nothing_to_replace";

/// Each saved connection's name by ID, for sentences about one this computer already has.
/// Empty when the list cannot be read: those sentences then say "a connection".
async fn saved_connection_names(api: &Api) -> std::collections::HashMap<String, String> {
    let Ok(listed) = api.connections().await else {
        return std::collections::HashMap::new();
    };
    listed["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|connection| {
            Some((
                connection["id"].as_str()?.to_owned(),
                connection_name(connection),
            ))
        })
        .collect()
}

/// A saved connection's name for a sentence: `chen-lab`, isolated when it could hold
/// right-to-left text, or "a connection" when it could not be read.
fn saved_name(names: &std::collections::HashMap<String, String>, id: &str) -> String {
    names
        .get(id)
        .map_or_else(|| "a connection".to_owned(), |name| name_text(name))
}

/// What the invitation summary says about a connection this computer already has for the same
/// workspace (SC2-N1, CLIDOCS-F6): the one saving keeps, or one saved from someone else's
/// invitation that `--replace` replaces.
fn saved_connection_lines(
    preview: &Value,
    names: &std::collections::HashMap<String, String>,
    replace: bool,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(id) = preview["existing_connection_id"].as_str() {
        lines.push(format!(
            "  This computer already has this workspace as {}; saving again keeps that connection if its settings match.",
            saved_name(names, id)
        ));
    }
    if let Some(id) = preview["replaceable_connection_id"].as_str() {
        let name = saved_name(names, id);
        lines.push(if replace {
            format!("  Saving replaces {name}, which signs in as another account and has never connected. Its key is deleted.")
        } else {
            format!("  This computer already has {name} for this workspace, signing in as another account, and it has never connected. Add --replace to save this invitation in its place.")
        });
    }
    lines
}

/// A save refused because this computer already has the workspace (`crew_connection_exists`),
/// said with the command that acts on it (SC2-N1, CLIDOCS-F6): the daemon's "Replace it … or
/// change it in its connection settings" names the desktop's controls. JSON keeps its code.
fn saved_conflict(
    error: anyhow::Error,
    preview: &Value,
    names: &std::collections::HashMap<String, String>,
) -> anyhow::Error {
    let conflict = error.chain().find_map(|cause| {
        let (code, _) = refusal_code_and_message(cause)?;
        (code == "crew_connection_exists")
            .then(|| refusal_field(cause, "connection_id").map(str::to_owned))
    });
    let Some(id) = conflict else {
        return error;
    };
    let replaceable = preview["replaceable_connection_id"].as_str();
    let id = id.or_else(|| replaceable.map(str::to_owned));
    let raw = id
        .as_deref()
        .and_then(|id| names.get(id))
        .map_or("NAME", String::as_str);
    let name = id
        .as_deref()
        .map_or_else(|| "a connection".to_owned(), |id| saved_name(names, id));
    let command = |verb: &str| {
        format!(
            "biorouter crew --connection {} {verb}",
            safe_text(&shell_word(raw))
        )
    };
    let sentence = if id.is_some() && id.as_deref() == replaceable {
        format!(
            "This computer already has {name} for this workspace, signing in as another account, and it has never connected. Run it again with --replace, or remove it with {}.",
            command("connections remove")
        )
    } else {
        // T3-CLI-4: the daemon refuses an existing connection only when a setting it compares
        // differs (`same_settings`: the login, port, key file, jump host, mode and
        // institution); a matching save succeeds. So the saved one is not what was asked for,
        // and nothing was saved: joining with it is only one of the ways on.
        [
            format!("This workspace is already saved as {name} with a different server login, port, key file, jump host or privacy, so nothing was saved."),
            format!("  To compare them: {}", command("connections show")),
            format!(
                "  To give it this invitation's privacy: {}",
                command(&set_personal_words(preview))
            ),
            format!(
                "  To change its server login, port, key file or jump host: {}",
                command("connections update FILE")
            ),
            format!(
                "  If it has not joined yet, remove it and save this invitation again: {}",
                command("connections remove")
            ),
            format!("  To use it as it is: {}", command("join")),
        ]
        .join("\n")
    };
    Worded {
        sentence,
        source: error,
    }
    .into()
}

/// `privacy set-personal private --institution ucsf`: the privacy this invitation would save,
/// as the command that gives it to a connection already saved. The preview's words are used
/// only when they are a mode this command takes; anything else is left as `MODE`.
fn set_personal_words(preview: &Value) -> String {
    match preview["mode"].as_str() {
        Some("private") => match preview["institution_id"]
            .as_str()
            .map(str::trim)
            .filter(|institution| !institution.is_empty())
        {
            Some(institution) => format!(
                "privacy set-personal private --institution {}",
                safe_text(&shell_word(institution))
            ),
            None => "privacy set-personal private".to_owned(),
        },
        Some("public") => "privacy set-personal public".to_owned(),
        _ => "privacy set-personal MODE".to_owned(),
    }
}

/// What saving still needs, with the option that supplies each.
fn missing_choices(preview: &Value) -> Vec<&'static str> {
    preview["missing"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|missing| match missing {
            "username" => "your username on the server (--username)",
            "server" => "the server's address (--ssh-target)",
            "institution" => "an institution for a Private connection (--institution)",
            _ => "a choice this version of the command can't make; use the desktop app",
        })
        .collect()
}

/// `crew join`: show this computer's code and wait until the host lets it in. The code comes
/// from the daemon's `GET …/join`, computed there from this computer's own key and the pinned
/// workspace key; nothing the workspace sends can change it.
async fn join(api: &Api, args: JoinArgs) -> Result<Reply> {
    join_until(api, args, tokio::signal::ctrl_c()).await
}

/// [`join`], stopped by `interrupt` (Ctrl-C). One listener serves the whole wait (CLI-18): a
/// fresh `ctrl_c()` per sleep was not listening while the status was re-read or a claim was
/// made (either can wait on a slow SSH connect), and tokio's handler, installed by the first
/// one, then swallowed that press.
async fn join_until(
    api: &Api,
    args: JoinArgs,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Reply> {
    join_as(api, args, None, interrupt).await
}

/// [`join_until`], saying when this computer joined which `role` the person holds there, when
/// the caller knows it (`open`, from the server's list of workspaces: `host`, `member` or
/// `invited`).
///
/// On a server whose Crew knows the account (AO-9), `ready` joins as the account, as
/// `approved` claims an approved code, and `removed` ends the command with the sentence for it.
/// On one whose Crew predates the account path, a state nobody can move on from for this
/// person ([`older_crew`]) ends the command with `crew_account_unsupported`, in AO-9's words
/// for their role, rather than waiting for an invitation that never comes.
async fn join_as(
    api: &Api,
    args: JoinArgs,
    role: Option<&str>,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Reply> {
    tokio::pin!(interrupt);
    let stopped = || {
        eprintln!("Stopped waiting. Run biorouter crew join again to continue.");
        Ok(Reply::Streamed)
    };
    let path = api.path("/join").await?;
    let mut shown: Option<(String, Option<String>)> = None;
    // Whether the status is being read again right after a claim was refused.
    let mut rechecking = false;
    // Whether this join already set Crew up on the server (L5): it is tried once.
    let mut set_up = false;
    // Whether the server's Crew was already asked about the account (12, 15): once.
    let mut asked_account = false;
    loop {
        let status = tokio::select! {
            biased;
            signal = &mut interrupt => { signal?; return stopped(); }
            status = join_status(api, &path) => status,
        };
        let status = match status {
            Ok(status) => status,
            Err(error) if !set_up && join_needs_setup(&error, api.interactive) => {
                set_up = true;
                set_up_for_join(api, &error, &mut interrupt).await?;
                continue;
            }
            Err(error) => return Err(error),
        };
        let state = status["status"].as_str().unwrap_or_default().to_owned();
        let code = status["code"].as_str().map(str::to_owned);
        let changed = shown.as_ref() != Some(&(state.clone(), code.clone()));
        if !asked_account && asks_about_the_account(&state, role) {
            asked_account = true;
            if let Some(refused) = older_crew(api, role).await {
                return Err(refused);
            }
        }
        match state.as_str() {
            "joined" => return say_joined(api, &status, role).await,
            // AO-9: `ready` is the account path, `approved` an older server's approved code;
            // either is claimed with the same request.
            "approved" | "ready" => {
                // Claim first and speak after (T-13): "approved" only means the host saved a
                // code, and a claim refused because it isn't this computer's must never have
                // been announced as "Joining…". The status the refusal leaves (usually
                // `code_mismatch`) is read once more, straight away, and that is what is said.
                if !rechecking {
                    let claimed = tokio::select! {
                        biased;
                        signal = &mut interrupt => { signal?; return stopped(); }
                        claimed = claim(api, &path) => match claimed {
                            Ok(claimed) => claimed,
                            Err(error) => return Err(host_rename_conflict(api, error).await),
                        },
                    };
                    if let Some(joined) = claimed {
                        return say_joined(api, &joined, role).await;
                    }
                    rechecking = true;
                    continue;
                }
                if changed {
                    api.stream(&status, &join_lines(&status, !args.no_wait))?;
                }
            }
            "invited" | "code_mismatch" | "not_invited" => {
                if changed {
                    api.stream(&status, &join_lines(&status, !args.no_wait))?;
                }
            }
            "expired" => bail!(
                "This invitation expired. Ask {} to invite you again.",
                inviter_text(&status)
            ),
            "removed" => {
                return Err(restated(
                    output::removed_sentence(status["workspace_name"].as_str()),
                    Some(JOIN_REMOVED),
                ))
            }
            "unsupported" => bail!(
                "This workspace's server can't let people join with a code yet. Ask the host for an enrollment token instead."
            ),
            _ => bail!(
                "Biorouter reported a join status this version of the command doesn't know. Update Biorouter and try again."
            ),
        }
        rechecking = false;
        if args.no_wait {
            return Ok(Reply::Streamed);
        }
        shown = Some((state, code));
        tokio::select! {
            biased;
            signal = &mut interrupt => { signal?; return stopped(); }
            () = tokio::time::sleep(api.poll) => {}
        }
    }
}

/// Whether `crew join` sets Crew up before it can go on (L5), as the desktop's Join does: the
/// server has no Crew in the person's account (`crew_bridge_missing`), or, with a terminal to
/// sign in at, wants a password first (`crew_ssh_auth_required`), which setup's sign-in covers
/// on the same SSH session, installing Crew too when it is missing.
fn join_needs_setup(error: &anyhow::Error, interactive: bool) -> bool {
    match error_code(error).as_deref() {
        Some("crew_bridge_missing") => true,
        Some("crew_ssh_auth_required") => interactive,
        _ => false,
    }
}

/// Who invited the person, as a join status names them, for a sentence: "the host" when it
/// does not.
fn inviter_text(status: &Value) -> String {
    status
        .get("inviter")
        .filter(|inviter| inviter.is_object())
        .map_or_else(
            || "the host".to_owned(),
            |inviter| {
                person_text(
                    inviter["username"].as_str().unwrap_or_default(),
                    inviter["display_name"].as_str(),
                )
            },
        )
}

/// Whether a join in `state` asks the server's Crew what it knows about the account
/// ([`older_crew`]) before it says anything (findings 12 and 15). A server without joining by
/// name (`unsupported`) may still be one the account hosts. And when `open` found the account
/// already hosting or belonging to the workspace (`role`), an older Crew that says
/// `not_invited` leaves nobody who could invite it: the host cannot invite themselves, and the
/// contract answers a member's open with `crew_account_unsupported` too. An invited person
/// joins by code as before.
fn asks_about_the_account(state: &str, role: Option<&str>) -> bool {
    match state {
        "unsupported" => true,
        "not_invited" => matches!(role, Some("host" | "member")),
        _ => false,
    }
}

/// `crew_account_unsupported` from `GET …/account`, worded by role by the daemon (AO-9), when
/// the server's Crew predates the account path and the refusal applies to this person: always
/// for a role `open` read from the server's list (`host` or `member`), and otherwise only when
/// the daemon says this account hosts the workspace (`is_host`), since a new person can still
/// join an older Crew with an enrollment token. `None` for anything else, including a daemon
/// without the route: the join then goes on as it did.
async fn older_crew(api: &Api, role: Option<&str>) -> Option<anyhow::Error> {
    let path = api.path("/account").await.ok()?;
    let error = api.client.request("GET", &path, None).await.err()?;
    if error_code(&error).as_deref() != Some(ACCOUNT_UNSUPPORTED) {
        return None;
    }
    let host = error
        .chain()
        .find_map(|cause| refusal_fields(cause)?.get("is_host")?.as_bool())
        == Some(true);
    (host || matches!(role, Some("host" | "member"))).then_some(error)
}

/// The member setup `crew join` runs itself ([`join_needs_setup`]), after saying why. A
/// connection never set up from this computer ([`never_set_up`]) gets the access `crew setup`
/// gives it, since nobody has chosen yet (L8); one set up here before keeps what agents may do
/// there, whatever the person chose (C10).
async fn set_up_for_join(
    api: &Api,
    error: &anyhow::Error,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<()> {
    let connection = api.connection().await?;
    let access = if never_set_up(&connection) {
        MemberAccess::JoinDefault
    } else {
        MemberAccess::Unchanged
    };
    if api.text() {
        let changes = member_agent_access(access, &connection).is_some();
        let server = server_label(&connection);
        print_lines(&[join_setup_line(error, &server, changes)])?;
    }
    member_setup(
        api,
        &SetupChoices::default(),
        access,
        &Value::Null,
        interrupt,
    )
    .await?;
    Ok(())
}

/// Whether `connection` has never been set up from this computer (L8): it has never connected
/// (`node_id`, which the first verified connect pins, is null) and no bridge of this person
/// answered for it in this daemon (`server_access` is null). One that connected once keeps its
/// node, so a later choice of off stands. A daemon that does not report `node_id` is not taken
/// to say never.
fn never_set_up(connection: &Value) -> bool {
    connection.get("node_id").is_some_and(Value::is_null) && connection["server_access"].is_null()
}

/// What `crew join` says before it sets Crew up ([`join_needs_setup`]); `changes` is whether
/// that setup also sets what agents may do there ([`set_up_for_join`]).
fn join_setup_line(error: &anyhow::Error, server: &str, changes: bool) -> String {
    let access = if changes {
        ", as biorouter crew setup does."
    } else {
        ". That doesn't change what agents may do there."
    };
    if error_code(error).as_deref() == Some("crew_bridge_missing") {
        format!("Crew isn't set up in your account on {server} yet, so Biorouter sets it up first{access}")
    } else {
        format!("{server} asks you to sign in. Biorouter signs in with setup, which also installs Crew in your account there if it's missing{access}")
    }
}

/// Say that this computer joined, adding, in text, what to run when agents still can't work on
/// the server through the connection ([`no_server_access_line`], L8). The JSON value is the
/// join status, as before.
async fn say_joined(api: &Api, joined: &Value, role: Option<&str>) -> Result<Reply> {
    let mut lines = joined_lines(joined);
    let mut value = joined.clone();
    // An invited person who joined is a member.
    if let Some(role) = role.map(|role| if role == "host" { "host" } else { "member" }) {
        if let Some(first) = lines.first_mut() {
            *first = output::joined_as_line(joined["workspace_name"].as_str(), role);
        }
        value["role"] = json!(role);
    }
    if api.text() {
        if let Ok(connection) = api.connection().await {
            lines.extend(no_server_access_line(&connection));
        }
    }
    api.stream(&value, &lines)?;
    Ok(Reply::Streamed)
}

/// The line `crew join` ends with when `connection` gives agents nothing on its server (no work
/// folder: off), naming the command that turns it on: full access, or a folder where the
/// connection says full access isn't available there.
fn no_server_access_line(connection: &Value) -> Option<String> {
    let has_folder = connection["remote_root"]
        .as_str()
        .is_some_and(|root| !root.trim().is_empty());
    if has_folder {
        return None;
    }
    let server = server_label(connection);
    let name = safe_text(&shell_word(&connection_name(connection)));
    let level = if connection["server_access"]["full_access_available"].as_bool() == Some(false) {
        "folder --folder /path/on/the/server"
    } else {
        "full"
    };
    Some(format!(
        "Your agent can't work on {server} yet. To let it, run biorouter crew --connection {name} connections set-access {level}."
    ))
}

/// `GET …/join`, connecting first when the connection is not up.
async fn join_status(api: &Api, path: &str) -> Result<Value> {
    match api.client.request("GET", path, None).await {
        Err(error) if disconnected(&error) => {
            // A typed connect failure already says what to run; anything else is pointed at
            // `auth`, which signs in and connects.
            api.connect().await.map_err(|error| {
                if error.chain().any(|cause| connect_failure(cause).is_some()) {
                    error
                } else {
                    error.context("Connect to the workspace first: biorouter crew auth")
                }
            })?;
            api.client
                .request("GET", path, None)
                .await
                .map_err(|error| older_daemon(error, RESTART_FOR_JOINING))
        }
        answer => answer.map_err(|error| older_daemon(error, RESTART_FOR_JOINING)),
    }
}

/// `POST …/join` once the host approved a code. A claim refused because the approval does not
/// match this computer (or is not there yet) is not the end: the status says what to do next.
async fn claim(api: &Api, path: &str) -> Result<Option<Value>> {
    match api.client.request("POST", path, None).await {
        Ok(joined) => Ok(Some(joined)),
        Err(error) => match refusal(&error) {
            Some(Refusal {
                status: 409,
                code: Some(code),
            }) if matches!(
                code.as_str(),
                "crew_join_code_mismatch" | "crew_join_not_approved"
            ) =>
            {
                Ok(None)
            }
            _ => Err(older_daemon(error, RESTART_FOR_JOINING)),
        },
    }
}

/// What the join screen says for each state while waiting.
fn join_lines(status: &Value, waiting: bool) -> Vec<String> {
    let workspace = status["workspace_name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map_or_else(|| "the workspace".to_owned(), name_text);
    let inviter = status.get("inviter").filter(|inviter| inviter.is_object());
    let person = inviter.map(|inviter| {
        person_text(
            inviter["username"].as_str().unwrap_or_default(),
            inviter["display_name"].as_str(),
        )
    });
    let first = inviter.map_or_else(|| "the host".to_owned(), first_name);
    let code = status["code"].as_str().map_or_else(
        || "(run biorouter crew join again to see it)".to_owned(),
        safe_text,
    );
    let mut lines = match status["status"].as_str() {
        Some("invited") => vec![
            format!(
                "{} invited you to {workspace}.",
                person.as_deref().unwrap_or("The host")
            ),
            format!("Send {first} this code: {code}"),
        ],
        Some("code_mismatch") => vec![format!(
            "The code {first} entered doesn't match this computer. Send it again: {code}"
        )],
        Some("not_invited") => vec![format!(
            "You're not in {workspace} yet. Ask {} to invite your account on the server.",
            person.as_deref().unwrap_or("the host")
        )],
        Some("approved" | "ready") if waiting => vec![format!("Joining {workspace}…")],
        Some("approved") => vec![format!(
            "{first} saved a code for you, but this computer hasn't joined {workspace} yet. Run biorouter crew join to finish."
        )],
        Some("ready") => vec![format!(
            "This computer can join {workspace} as your account on the server. Run biorouter crew join to join."
        )],
        _ => Vec::new(),
    };
    if waiting && matches!(status["status"].as_str(), Some("invited" | "code_mismatch")) {
        lines.push(format!(
            "Waiting for {first} to let you in… Ctrl-C stops waiting; run this command again to continue."
        ));
    } else if waiting && status["status"].as_str() == Some("not_invited") {
        lines.push("Waiting for an invitation… Ctrl-C stops waiting.".into());
    }
    lines
}

fn joined_lines(status: &Value) -> Vec<String> {
    let workspace = status["workspace_name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map_or_else(|| "the workspace".to_owned(), name_text);
    let mut lines = vec![format!("You're in {workspace}.")];
    if status["add_device"].as_bool() == Some(true) {
        lines.push("This computer was added to your account.".into());
    }
    lines
}

/// A setup for a server with no saved connection yet (OW-9): `{kind: "pending", …}`, the
/// login and route as the person typed them. The preparation is this computer's pending
/// hosting identity, which the daemon requires of a pending target.
fn pending_target(
    preparation_id: &str,
    server: &str,
    port: Option<u16>,
    identity_file: Option<&str>,
    proxy_jump: Option<&str>,
) -> Result<Value> {
    let mut target = routed_target(server, port, identity_file, proxy_jump)?;
    target["kind"] = json!("pending");
    target["preparation_id"] = json!(preparation_id);
    Ok(target)
}

/// A setup for a server and the account on it with nothing saved for it (AO-8): `{kind:
/// "server", …}`, which makes no device key. Every job on the same login and route shares one
/// sign-in; `preparation_id` (`open`) makes the job use that preparation's instead, so the
/// connection saved from it needs no second one.
fn server_target(
    server: &str,
    port: Option<u16>,
    identity_file: Option<&str>,
    proxy_jump: Option<&str>,
    preparation_id: Option<&str>,
) -> Result<Value> {
    let mut target = routed_target(server, port, identity_file, proxy_jump)?;
    target["kind"] = json!("server");
    if let Some(preparation_id) = preparation_id {
        target["preparation_id"] = json!(preparation_id);
    }
    Ok(target)
}

/// A setup target's login and route, as the person typed them, the key file made absolute.
fn routed_target(
    server: &str,
    port: Option<u16>,
    identity_file: Option<&str>,
    proxy_jump: Option<&str>,
) -> Result<Value> {
    let server = server.trim();
    ensure!(
        !server.is_empty() && !server.contains(char::is_whitespace),
        "Name the server's SSH login, like --server you@hpc.example.edu."
    );
    let mut target = json!({"ssh_target": server});
    if let Some(port) = port {
        target["port"] = json!(port);
    }
    if let Some(identity_file) = identity_file {
        target["identity_file"] = json!(absolute_local_path(
            identity_file,
            etcetera::home_dir().ok(),
            || Ok(std::env::current_dir()?)
        )?);
    }
    if let Some(jump) = proxy_jump {
        target["proxy_jump"] = json!(jump);
    }
    Ok(target)
}

/// This computer's pending hosting identity (`POST /crew/devices/prepare`), which the daemon
/// reuses until a saved connection takes it.
async fn preparation_id(api: &Api) -> Result<String> {
    let prepared = prepare(api).await?;
    Ok(component(
        prepared["preparation_id"]
            .as_str()
            .context("The daemon prepared no device key")?,
    )?
    .to_owned())
}

/// `setup` and `doctor` (OW-9): install or update Crew's server program in the person's own
/// account, or (`--check`) only look. A server named with `--server` is a pending target; a
/// saved connection is set up as a member's, which connects once Crew is in place.
async fn setup(
    api: &Api,
    args: SetupArgs,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Reply> {
    let SetupArgs {
        target,
        replace_existing,
        keep_older,
        restart,
        restart_workspace,
        no_restart,
        start,
        check,
        agent_access,
    } = args;
    tokio::pin!(interrupt);
    let mut choices = SetupChoices {
        replace_existing,
        keep_older,
        // `--restart` still means every workspace; `--restart-workspace` names some.
        restart_workspaces: match (restart, no_restart) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        },
        start_workspaces: Vec::new(),
        restart_workspace_ids: Vec::new(),
    };
    let named = Named {
        start,
        restart: restart_workspace,
    };
    let Some(server) = target.server.clone() else {
        let listed = api.connections().await?;
        ensure!(
            listed["connections"]
                .as_array()
                .is_some_and(|connections| !connections.is_empty()),
            "Name the server to set up: biorouter crew setup --server you@hpc.example.edu"
        );
        let id = api.connection_id().await?;
        let connection_target = json!({"kind": "connection", "connection_id": id});
        if check {
            let connection = api.connection().await?;
            let login = connection["ssh_target"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let request = json!({"target": connection_target, "intent": "check"});
            let asked = output::SetupAsked::of(&request, route_flags(&connection));
            let (status, mut lines) =
                run_setup(api, request, &login, &Value::Null, &mut interrupt).await?;
            // The bridge's last report says what the SSH check cannot: whether the kernel
            // confines commands to a folder.
            let connection = api.connection().await.ok();
            lines.extend(output::setup_summary_lines(
                &status,
                &login,
                connection.as_ref(),
                &asked,
            ));
            api.stream(&status, &lines)?;
            return Ok(Reply::Streamed);
        }
        let mut listing = Value::Null;
        if !named.is_empty() {
            let connection = api.connection().await?;
            let login = connection["ssh_target"].as_str().unwrap_or_default();
            let route = route_flags(&connection);
            listing = named
                .match_ids(
                    api,
                    &connection_target,
                    login,
                    &route,
                    &mut choices,
                    &mut interrupt,
                )
                .await?;
        }
        let access = MemberAccess::Asked(agent_access);
        member_setup(api, &choices, access, &listing, &mut interrupt).await?;
        return Ok(Reply::Streamed);
    };
    ensure!(
        api.selected.is_none(),
        "Name the server with --server or a saved connection with --connection, not both."
    );
    setup_server(api, &server, &target, check, choices, &named, interrupt).await
}

/// `setup --server LOGIN` and `doctor --server LOGIN` (AO-8): a server with nothing saved for
/// it is checked and set up without a device key, and every job on its login shares one
/// sign-in. A name given with `--start` or `--restart-workspace` is matched to its workspace ID
/// first. A daemon from before the server target ([`OlderSetupDaemon`]) gets the pending
/// target it always took, when nothing newer was asked of it.
async fn setup_server(
    api: &Api,
    server: &str,
    target: &ServerArgs,
    check: bool,
    mut choices: SetupChoices,
    named: &Named,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Reply> {
    tokio::pin!(interrupt);
    let route = (
        target.port,
        target.identity_file.as_deref(),
        target.proxy_jump.as_deref(),
    );
    let setup_target = server_target(server, route.0, route.1, route.2, None)?;
    let login = server.trim().to_owned();
    let mut listing = Value::Null;
    if !named.is_empty() {
        let flags = route_flags(&setup_target);
        listing = named
            .match_ids(
                api,
                &setup_target,
                &login,
                &flags,
                &mut choices,
                &mut interrupt,
            )
            .await?;
    }
    let intent = if check { "check" } else { "install" };
    let mut request = json!({"target": setup_target, "intent": intent});
    choices.apply(&mut request);
    // The older daemon's request below asks the same of the workspaces, on the same route.
    let asked = output::SetupAsked::of(&request, route_flags(&setup_target));
    let (status, mut lines) = match run_setup(api, request, &login, &listing, &mut interrupt).await
    {
        Err(error) if is_older_setup_daemon(&error) && !choices.newer() => {
            // Finding 36: the daemon predates the server target; the request it always read.
            let preparation = preparation_id(api).await?;
            let mut request = json!({
                "target": pending_target(&preparation, server, route.0, route.1, route.2)?,
                "intent": intent,
            });
            choices.apply(&mut request);
            run_setup(api, request, &login, &listing, &mut interrupt).await?
        }
        answer => answer?,
    };
    lines.extend(output::setup_summary_lines(&status, &login, None, &asked));
    api.stream(&status, &lines)?;
    Ok(Reply::Streamed)
}

/// What a setup asks of Crew in the account besides installing it (AO-8): whether to replace a
/// program that doesn't say its version, keep an older one, restart the workspaces the account
/// hosts on the new one (all of them, or those named by ID), and which stopped ones to start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SetupChoices {
    replace_existing: bool,
    keep_older: bool,
    restart_workspaces: Option<bool>,
    start_workspaces: Vec<String>,
    restart_workspace_ids: Vec<String>,
}

impl SetupChoices {
    /// The choices made, on `request`; one left as it is sends nothing. A daemon from before
    /// the account path reads `replace_existing` and nothing else here ([`Self::newer`]).
    fn apply(&self, request: &mut Value) {
        if self.replace_existing {
            request["replace_existing"] = json!(true);
        }
        if self.keep_older {
            request["keep_older"] = json!(true);
        }
        if let Some(restart) = self.restart_workspaces {
            request["restart_workspaces"] = json!(restart);
        }
        if !self.start_workspaces.is_empty() {
            request["start_workspaces"] = json!(self.start_workspaces);
        }
        if !self.restart_workspace_ids.is_empty() {
            request["restart_workspace_ids"] = json!(self.restart_workspace_ids);
        }
    }

    /// Whether any choice was made that a daemon from before the account path (AO-8) does not
    /// read: everything but `replace_existing`.
    fn newer(&self) -> bool {
        self.keep_older
            || self.restart_workspaces.is_some()
            || !self.start_workspaces.is_empty()
            || !self.restart_workspace_ids.is_empty()
    }
}

/// The workspaces `setup` was given by name (AO-8): stopped ones to start (`--start`) and
/// running ones to restart (`--restart-workspace`).
struct Named {
    start: Vec<String>,
    restart: Vec<String>,
}

impl Named {
    fn is_empty(&self) -> bool {
        self.start.is_empty() && self.restart.is_empty()
    }

    /// One check job on `target` lists the workspaces on the server, and each name is matched
    /// to the one workspace the account hosts under it that can be started or restarted, into
    /// `choices`. A name it hosts none of, or more than one of, is refused before anything is
    /// changed. `route` is the route flags given, which a suggested command repeats. Answers the
    /// check job's status, whose stages the setup that follows does not say again.
    async fn match_ids(
        &self,
        api: &Api,
        target: &Value,
        login: &str,
        route: &str,
        choices: &mut SetupChoices,
        interrupt: impl std::future::Future<Output = std::io::Result<()>>,
    ) -> Result<Value> {
        let request = json!({"target": target, "intent": "check"});
        let (status, lines) = run_setup(api, request, login, &Value::Null, interrupt).await?;
        // The listing is not the end of the command: the setup that follows says Ready.
        api.stream(&status, &output::before_the_setup(lines))?;
        let server = output::setup_server(&status, login);
        let refused = |sentence| restated(sentence, None);
        choices.start_workspaces = self
            .start
            .iter()
            .map(|name| output::workspace_to_start(&status, name, &server))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(refused)?;
        choices.restart_workspace_ids = self
            .restart
            .iter()
            .map(|name| output::workspace_to_restart(&status, name, &server, route))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(refused)?;
        Ok(status)
    }
}

/// Which agent access a member's setup asks for (`SetupRequest.agent_access`, OW-6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemberAccess {
    /// `crew setup`: `--agent-access` when given; without it full, with one warning, for a
    /// connection with no work folder or previous connection yet (OW-6: the setup flow's
    /// default), and otherwise nothing, so a folder or level the person chose stays as it is.
    Asked(Option<AgentAccess>),
    /// The setup `crew join` needed on a connection never set up from this computer
    /// ([`never_set_up`], L8): the setup flow's default, as `Asked(None)` gives it, since
    /// nobody has chosen yet. `join` takes no level, so its warning names `set-access`.
    JoinDefault,
    /// The setup `crew join` needed on a connection set up from this computer before: it
    /// installs and connects, and never changes what agents may do there (C10). That was
    /// chosen then, or with `connections set-access`.
    Unchanged,
}

/// The `agent_access` a member's setup sends for `connection`, if any ([`MemberAccess`]).
fn member_agent_access(access: MemberAccess, connection: &Value) -> Option<AgentAccess> {
    match access {
        MemberAccess::Asked(Some(level)) => Some(level),
        MemberAccess::Asked(None)
            if !connection["node_id"].is_null() || !connection["server_access"].is_null() =>
        {
            None
        }
        MemberAccess::Asked(None) | MemberAccess::JoinDefault => {
            let has_folder = connection["remote_root"]
                .as_str()
                .is_some_and(|root| !root.trim().is_empty());
            (!has_folder).then_some(AgentAccess::Full)
        }
        MemberAccess::Unchanged => None,
    }
}

/// What every full-access warning says (OW-6, AO-1): to Crew, anything running as the account is
/// the person. Setup's notice, `connections set-access full`'s question and `host`'s plan carry
/// it in these words, as the desktop's warning and the chat's setup card do.
const FULL_ACCESS_IS_YOU: &str = "Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark.";

/// [`FULL_ACCESS_IS_YOU`], and, when the account hosts `hosted` (named for a sentence), what
/// full access on the host's account adds: the workspace's own files and the host's authority,
/// in the desktop's words for a host (`fullWarningHost`). Every full-access warning is built
/// here, so the commands cannot say it differently.
fn full_access_warning(hosted: Option<&str>) -> String {
    match hosted {
        Some(workspace) => format!(
            "{FULL_ACCESS_IS_YOU} You host {workspace} from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of {workspace}."
        ),
        None => FULL_ACCESS_IS_YOU.to_owned(),
    }
}

/// The one warning a member's setup gives when it sets full access (OW-6), with how to choose
/// otherwise where the person did not name the level: `crew setup` takes `--agent-access`, and
/// `crew join` does not, so it names `set-access`. `hosted` is the workspace when the account
/// hosts it ([`full_access_warning`]). `None` when full access is not what the setup sets.
fn full_access_notice(
    access: MemberAccess,
    level: Option<AgentAccess>,
    connection: &Value,
    hosted: Option<&str>,
) -> Option<String> {
    if level != Some(AgentAccess::Full) {
        return None;
    }
    let otherwise = match access {
        MemberAccess::Asked(None) => {
            " To choose otherwise, add --agent-access folder or --agent-access off.".to_owned()
        }
        MemberAccess::JoinDefault => format!(
            " To choose otherwise afterwards, run biorouter crew --connection {} connections set-access folder, or set-access off.",
            safe_text(&shell_word(&connection_name(connection)))
        ),
        // Named with --agent-access full: what it means is said, with nothing to choose.
        MemberAccess::Asked(Some(_)) => String::new(),
        MemberAccess::Unchanged => return None,
    };
    let server = server_label(connection);
    // The folder the connection already has stays its folder; setup makes one only without.
    let start = connection["remote_root"]
        .as_str()
        .map(str::trim)
        .filter(|root| !root.is_empty())
        .map_or_else(
            || "a work folder it makes in your home folder".to_owned(),
            safe_text,
        );
    let warning = full_access_warning(hosted);
    Some(format!(
        "Setup lets your agent work as you on {server}: it can run any command your account can there, starting in {start}. {warning} Public models never get this access.{otherwise}"
    ))
}

/// A member's setup of the selected saved connection (OW-9): install or update Crew in the
/// person's own account, connect, and, when asked, set what agents may do there. Its progress
/// and what it did are printed as it goes; the finished job's status is answered. `listing` is
/// the check job this command already ran on the server (`Value::Null` when none): its stages
/// are not said again, and its list says whether the account hosts the workspace.
async fn member_setup(
    api: &Api,
    choices: &SetupChoices,
    access: MemberAccess,
    listing: &Value,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Value> {
    let connection = api.connection().await?;
    let id = api.connection_id().await?;
    let login = connection["ssh_target"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut request =
        json!({"target": {"kind": "connection", "connection_id": id}, "intent": "member"});
    choices.apply(&mut request);
    let level = member_agent_access(access, &connection);
    if let Some(level) = level {
        request["agent_access"] = json!(level.as_str());
    }
    // OW-6: full access is said once, before anything is done, with how to choose otherwise
    // where the person did not choose it, and the host's authority on the host's account.
    if api.text() && level == Some(AgentAccess::Full) {
        let hosted = api.hosted_workspace(&connection, listing).await;
        if let Some(notice) = full_access_notice(access, level, &connection, hosted.as_deref()) {
            api.print(&[notice])?;
        }
    }
    let asked = output::SetupAsked::of(&request, route_flags(&connection));
    let (status, mut lines) = run_setup(api, request, &login, listing, interrupt).await?;
    // What agents may do is what the connection says now, not what the job could have set.
    let connection = api.connection().await.ok();
    lines.extend(output::setup_summary_lines(
        &status,
        &login,
        connection.as_ref(),
        &asked,
    ));
    // Asked for full access where the server or its Crew can't give it: the job gave the
    // work folder instead (OW-6), and that is said.
    if level == Some(AgentAccess::Full)
        && status["outcome"]["remote_access"].as_str() == Some("folder")
    {
        let server = output::setup_server(&status, &login);
        lines.push(format!(
            "Full access isn't available on {server}, so setup gave agents the work folder instead."
        ));
    }
    api.stream(&status, &lines)?;
    Ok(status)
}

/// Start a setup job (`POST /crew/setup`) and follow it to its end, a line for each stage as it
/// starts, signing in on a terminal when the server asks (`needs_sign_in`). Answers the
/// finished status and the lines its last change adds, which the caller prints with its own.
/// Ctrl-C stops the job. A job that failed is its typed error, said as the daemon's refusals
/// are ([`DaemonRefusal::reported`]). `said` is an earlier job of the same command, whose
/// stages were said already ([`follow_setup`]).
async fn run_setup(
    api: &Api,
    request: Value,
    login: &str,
    said: &Value,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(Value, Vec<String>)> {
    let Followed {
        status,
        lines,
        interrupted,
    } = follow_setup(api, request, login, said, interrupt).await?;
    match (status["state"].as_str(), interrupted) {
        (Some("failed"), _) => {
            if api.text() {
                print_lines(&lines)?;
            }
            Err(setup_failure(&status))
        }
        (Some("cancelled"), _) | (_, true) => {
            if api.text() && !interrupted {
                print_lines(&lines)?;
            }
            let server = output::setup_server(&status, login);
            Err(setup_stopped(&server, interrupted, None))
        }
        _ => Ok((status, lines)),
    }
}

/// What a setup that was stopped says (`interrupted`: by Ctrl-C here; else from another place,
/// such as the desktop or a chat): run the same command again, which finishes it. `code` is the
/// daemon's code for a stopped job, which `host` keeps so it can say what is left.
fn setup_stopped(server: &str, interrupted: bool, code: Option<&'static str>) -> anyhow::Error {
    restated(
        if interrupted {
            format!("Stopped setting up {server}. Run the same command again to finish.")
        } else {
            format!("Setting up {server} was stopped before it finished. Run the same command again to finish.")
        },
        code,
    )
}

/// How a followed setup job ended ([`follow_setup`]): its last status (`finished`, `failed`,
/// `cancelled`, or, after Ctrl-C, the last one read before the job was stopped), the lines its
/// last change adds, and whether Ctrl-C stopped it here.
struct Followed {
    status: Value,
    lines: Vec<String>,
    interrupted: bool,
}

/// [`run_setup`], answering a failed or stopped job's status as well as a finished one's, so a
/// caller can read what the job did before it stopped (`host`: the saved connection and the
/// steps left). Ctrl-C stops the job and answers at once with the last status read
/// ([`settle_setup`] waits for where it ended).
///
/// Each stage is said once in the command: `said` is an earlier job of it (the listing `setup
/// --start` and `open` run first, or `Value::Null`), whose stages this job does not say again.
/// The restart stage names the workspaces the request asks to restart or start.
async fn follow_setup(
    api: &Api,
    request: Value,
    login: &str,
    said: &Value,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Followed> {
    tokio::pin!(interrupt);
    let newer = uses_newer_setup(&request);
    let named = output::named_in_setup(&request);
    let mut status = api
        .client
        .request("POST", "/crew/setup", Some(request))
        .await
        .map_err(|error| older_setup_daemon(error, newer))?;
    let job = status["job_id"]
        .as_str()
        .and_then(|id| component(id).ok())
        .context("The daemon started a setup without naming it")?
        .to_owned();
    let path = format!("/crew/setup/{job}");
    let server = output::setup_server(&status, login);
    let mut shown = Value::Null;
    let mut sign_ins = 0;
    let mut signed_in_at = None;
    loop {
        let previous = output::with_said_stages(&shown, said);
        let lines = output::setup_progress_lines(&previous, &status, login, &named);
        if matches!(
            status["state"].as_str(),
            Some("finished" | "failed" | "cancelled")
        ) {
            return Ok(Followed {
                status,
                lines,
                interrupted: false,
            });
        }
        if status != shown {
            api.stream(&status, &lines)?;
            shown = status.clone();
        }
        // Right after a sign-in the job may not have taken it over yet: it is given a moment
        // before another terminal is opened.
        let settling =
            signed_in_at.is_some_and(|at: std::time::Instant| at.elapsed() < SETUP_SIGN_IN_SETTLE);
        if status["state"].as_str() == Some("needs_sign_in") && !settling {
            sign_in_for_setup(api, &path, &server, &mut sign_ins).await?;
            signed_in_at = Some(std::time::Instant::now());
        } else {
            tokio::select! {
                biased;
                signal = &mut interrupt => {
                    signal?;
                    cancel_setup(api, &path).await;
                    return Ok(Followed { status, lines: Vec::new(), interrupted: true });
                }
                () = tokio::time::sleep(api.setup_poll) => {}
            }
        }
        status = api.client.request("GET", &path, None).await?;
    }
}

/// How many times [`settle_setup`] looks at a stopped job before it answers with what it has:
/// a minute at [`SETUP_POLL`]. A Stop is heeded before the job's next change, so a stage under
/// way still finishes.
const SETUP_SETTLE_LOOKS: usize = 120;

/// The status of the setup job `status` names once it ended after Ctrl-C stopped it (finding
/// 13): what it did before the Stop took effect (the workspace it started, the connection it
/// saved) is only known then. The last status read when it does not end in time, or cannot be
/// read.
async fn settle_setup(api: &Api, mut status: Value) -> Value {
    let Some(job) = status["job_id"]
        .as_str()
        .and_then(|id| component(id).ok())
        .map(str::to_owned)
    else {
        return status;
    };
    let path = format!("/crew/setup/{job}");
    for _ in 0..SETUP_SETTLE_LOOKS {
        if matches!(
            status["state"].as_str(),
            Some("finished" | "failed" | "cancelled")
        ) {
            break;
        }
        tokio::time::sleep(api.setup_poll).await;
        match api.client.request("GET", &path, None).await {
            Ok(now) => status = now,
            Err(_) => break,
        }
    }
    status
}

/// What a daemon from before the account path answers a setup request it cannot read
/// (`crew_request_invalid`, finding 36): its fixed sentence for a body that is not the route's.
const SETUP_REQUEST_SHAPE: &str = "Send the server to set up, what to do there, and nothing else.";

/// Whether a setup `request` uses what a daemon from before the account path (AO-8, AO-9)
/// cannot read: the server target, or a choice it does not know.
fn uses_newer_setup(request: &Value) -> bool {
    request["target"]["kind"] == "server"
        || [
            "finish",
            "mode",
            "institution_id",
            "keep_older",
            "restart_workspaces",
            "start_workspaces",
            "restart_workspace_ids",
        ]
        .iter()
        .any(|key| request.get(key).is_some())
}

/// A daemon from before the account path, refusing a setup request that uses what it does not
/// know (finding 36). It says [`RESTART_FOR_SETUP`]; `setup --server` and `doctor --server`
/// with nothing newer asked try the request that daemon always read instead.
#[derive(Debug)]
struct OlderSetupDaemon;

impl std::fmt::Display for OlderSetupDaemon {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(RESTART_FOR_SETUP)
    }
}

impl std::error::Error for OlderSetupDaemon {}

/// Whether `error` is [`OlderSetupDaemon`].
fn is_older_setup_daemon(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<OlderSetupDaemon>())
}

/// `POST /crew/setup`'s refusal, with a daemon that predates the route or what the request
/// uses (`newer`) said as one: [`RESTART_FOR_SETUP`]. A daemon of this version refuses a
/// request it cannot read with the same sentence, but this CLI never sends it one.
fn older_setup_daemon(error: anyhow::Error, newer: bool) -> anyhow::Error {
    let shape = error.chain().any(|cause| {
        refusal_code_and_message(cause).is_some_and(|(code, message)| {
            code == "crew_request_invalid" && message.trim() == SETUP_REQUEST_SHAPE
        })
    });
    match refusal(&error) {
        Some(Refusal {
            status: 400 | 422, ..
        }) if newer && shape => OlderSetupDaemon.into(),
        _ => older_daemon(error, RESTART_FOR_SETUP),
    }
}

/// A setup job's failure (`error`: `{code, message, detail, host}`), as the daemon's refusals
/// are read, so a script gets its code and a person its sentence. What the server or the
/// broker printed (`detail`, L3) is said under it whatever the code: the setup and connect
/// codes say it themselves ([`daemon_sentence`], [`connect_failure_lines`]), and any other one
/// is worded with it here, so a failed start always shows why.
fn setup_failure(status: &Value) -> anyhow::Error {
    let error = &status["error"];
    if !error.is_object() {
        return anyhow!("Setting up Crew failed, and the daemon didn't say why.");
    }
    let refused: anyhow::Error = DaemonRefusal::reported(409, error).into();
    let says_detail = error["code"].as_str().is_some_and(|code| {
        output::is_setup_code(code) || output::connect_failure_text(code).is_some()
    });
    let detail = refused
        .downcast_ref::<DaemonRefusal>()
        .and_then(DaemonRefusal::detail)
        .filter(|_| !says_detail)
        .map(str::to_owned);
    match detail {
        Some(detail) => Worded {
            sentence: output::with_setup_detail(&error_text(&refused), Some(&detail)),
            source: refused,
        }
        .into(),
        None => refused,
    }
}

/// Stop a setup job, when it can still be stopped. Nothing is said when it cannot: the job
/// ends by itself.
async fn cancel_setup(api: &Api, path: &str) {
    let _ = api.client.request("DELETE", path, None).await;
}

/// A setup waiting for the person to sign in to the server (OW-9): the sign-in terminal, as
/// `crew auth` opens it, riding the same SSH session setup goes on to use. With no terminal the
/// job is stopped and the command exits with the usage status.
async fn sign_in_for_setup(
    api: &Api,
    path: &str,
    server: &str,
    attempts: &mut usize,
) -> Result<()> {
    let no_terminal = format!(
        "{server} asks for a password or a verification code, so setting it up needs a terminal to sign in. Run the same command in a terminal."
    );
    if !api.interactive {
        cancel_setup(api, path).await;
        return Err(needs_a_terminal(no_terminal));
    }
    if *attempts >= SETUP_SIGN_IN_ATTEMPTS {
        cancel_setup(api, path).await;
        bail!("Signing in to {server} didn't finish, so setup stopped. Run the same command again to try again.");
    }
    *attempts += 1;
    let signed_in = match api.client.shared() {
        Ok(client) => {
            client
                .authenticate_ssh_at(&format!("{path}/authentication"), &no_terminal)
                .await
        }
        Err(error) => Err(error),
    };
    if let Err(error) = signed_in {
        // A sign-in that found no Crew in the account keeps its SSH session, and installing
        // Crew there is what this job does next.
        if error_code(&error).as_deref() == Some("crew_bridge_missing") {
            return Ok(());
        }
        cancel_setup(api, path).await;
        return Err(error);
    }
    Ok(())
}

/// `auth --setup-job ID` (AO-12): the sign-in a setup job waits for, started somewhere else (a
/// chat, the desktop, another terminal). The job goes on by itself once it has it.
async fn sign_in_for_setup_job(api: &Api, job: &str) -> Result<Reply> {
    let job = component(job.trim())
        .context("--setup-job needs the setup's ID, as the chat or biorouter crew setup named it")?
        .to_owned();
    let path = format!("/crew/setup/{job}");
    let status = api
        .client
        .request("GET", &path, None)
        .await
        .map_err(|error| older_daemon(error, RESTART_FOR_SETUP))?;
    let server = output::setup_server(&status, "");
    if status["state"].as_str() != Some("needs_sign_in") {
        return Err(restated(
            output::setup_failure_sentence("crew_setup_not_waiting_for_sign_in", None),
            Some("crew_setup_not_waiting_for_sign_in"),
        ));
    }
    let signed_in = api
        .client
        .shared()?
        .authenticate_ssh_at(
            &format!("{path}/authentication"),
            &format!(
                "{server} asks for a password or a verification code, so signing in needs a terminal. Run the same command in a terminal."
            ),
        )
        .await;
    match signed_in {
        Ok(answer) => Ok(api.say(answer, vec![output::setup_signed_in_line(&server)])),
        // A sign-in that found no Crew in the account keeps its SSH session, and installing
        // Crew there is what the job does next.
        Err(error) if error_code(&error).as_deref() == Some("crew_bridge_missing") => Ok(api.say(
            json!({"authenticated": true}),
            vec![output::setup_signed_in_line(&server)],
        )),
        Err(error) => Err(error),
    }
}

/// Where `host` stopped, after the workspace was started and saved: each step's own command
/// finishes it from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum HostStep {
    Connect,
    Bootstrap,
    Privacy,
    Governance,
    Context,
}

/// The steps a host's one setup job left to do (`outcome.steps_left`, AO-9), in its order, as
/// `host`'s own steps. A step this version does not know is left out.
fn host_steps_left(outcome: &Value) -> Vec<HostStep> {
    outcome["steps_left"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|step| match step.as_str()? {
            "connect" => Some(HostStep::Connect),
            "join" => Some(HostStep::Bootstrap),
            "privacy" => Some(HostStep::Privacy),
            "governance" => Some(HostStep::Governance),
            "context" => Some(HostStep::Context),
            _ => None,
        })
        .collect()
}

/// A `host` that stopped at `steps[0]` with `steps` left ([`Unfinished`]): what is done, why it
/// stopped, and the commands that finish it, in order. `account` is whether the workspace's
/// server knows the account (AO-9), which joins it as its host with `join`.
fn host_unfinished(
    error: anyhow::Error,
    steps: &[HostStep],
    connection: &str,
    done: &str,
    hosting: &Hosting,
    account: bool,
) -> anyhow::Error {
    let Some(step) = steps.first() else {
        return error;
    };
    // A server that wants a password signs in with `auth`, which connects too.
    let connect = if error_code(&error).as_deref() == Some("crew_ssh_auth_required") {
        "auth"
    } else {
        "connect"
    };
    let failed = match step {
        HostStep::Connect => "connecting to it",
        HostStep::Bootstrap => "setting it up",
        HostStep::Privacy => "setting its privacy",
        HostStep::Governance => "opening it to every member",
        HostStep::Context => "writing its context",
    };
    // Finding 13: a job stopped here or elsewhere did not fail; it stopped before that step.
    let mut lines = vec![if error_code(&error).as_deref() == Some(SETUP_CANCELLED) {
        format!("{done}, then setup was stopped before {failed}.")
    } else {
        format!("{done}, but {failed} failed: {}", error_text(&error))
    }];
    lines.push("To finish, run these in order:".to_owned());
    lines.extend(host_step_commands(
        steps,
        connection,
        connect,
        account,
        hosting.mode,
        hosting.institution.as_deref(),
    ));
    Unfinished {
        sentence: lines.join("\n"),
        source: error,
    }
    .into()
}

/// The commands that finish a `host` from `step` on, in order, for the saved connection named
/// `connection`, each on its own indented line. `connect` is `connect`, or `auth` for a server
/// that wants a password.
fn host_finish_commands(
    step: HostStep,
    connection: &str,
    connect: &str,
    mode: PrivacyMode,
    institution: Option<&str>,
) -> Vec<String> {
    let steps: Vec<HostStep> = [
        HostStep::Connect,
        HostStep::Bootstrap,
        HostStep::Privacy,
        HostStep::Governance,
        HostStep::Context,
    ]
    .into_iter()
    .filter(|at| *at >= step)
    .collect();
    host_step_commands(&steps, connection, connect, false, mode, institution)
}

/// The command for each of `steps`, in order, for the saved connection named `connection`.
/// Joining as the host is `workspace bootstrap` with the hosting key, or, on a server whose
/// Crew knows the account (`account`, AO-9), `join`, which also works once the account has a
/// device there.
fn host_step_commands(
    steps: &[HostStep],
    connection: &str,
    connect: &str,
    account: bool,
    mode: PrivacyMode,
    institution: Option<&str>,
) -> Vec<String> {
    let run = |verb: &str| {
        format!(
            "  biorouter crew --connection {} {verb}",
            safe_text(&shell_word(connection))
        )
    };
    let privacy = match institution {
        Some(institution) => format!(
            "privacy set-workspace {} --institution {}",
            mode.as_str(),
            safe_text(&shell_word(institution))
        ),
        None => format!("privacy set-workspace {}", mode.as_str()),
    };
    steps
        .iter()
        .map(|step| match step {
            HostStep::Connect => run(connect),
            HostStep::Bootstrap if account => run("join"),
            HostStep::Bootstrap => run("workspace bootstrap"),
            HostStep::Privacy => run(&privacy),
            HostStep::Governance => run("workspace governance open"),
            HostStep::Context => run("workspace context draft --save"),
        })
        .collect()
}

/// The command that saves a started workspace by hand when `host` could not (C26): the
/// invitation on stdin, so `--yes`, with every route choice `host` was given (the invitation
/// carries none of them: the broker cannot know how people reach the server), the privacy it
/// was asked for and the work folder setup made.
fn host_save_command(
    preparation: &str,
    server: &str,
    mode: PrivacyMode,
    advanced: &Value,
    institution: Option<&str>,
) -> String {
    let word = |text: &str| safe_text(&shell_word(text));
    let mut command = format!(
        "biorouter crew connections join-invitation - --yes --preparation-id {} --ssh-target {} --mode {}",
        word(preparation),
        word(server),
        mode.as_str()
    );
    if let Some(port) = advanced["port"].as_u64() {
        command.push_str(&format!(" --port {port}"));
    }
    if let Some(identity) = advanced["identity_file"].as_str() {
        command.push_str(&format!(" --identity-file {}", word(identity)));
    }
    if let Some(jump) = advanced["proxy_jump"].as_str() {
        command.push_str(&format!(" --proxy-jump {}", word(jump)));
    }
    if let Some(institution) = institution {
        command.push_str(&format!(" --institution {}", word(institution)));
    }
    if let Some(folder) = advanced["remote_root"].as_str() {
        command.push_str(&format!(" --remote-root {}", word(folder)));
        if advanced["remote_execution"].as_bool() == Some(true) {
            command.push_str(" --remote-execution");
        }
    }
    command
}

/// A host's storage refusal after `--fix-permissions` already ran (L3): the daemon's own
/// sentence says what is left to do, and the folders, without the flag that was just tried.
/// Any other failure is returned as it is.
fn already_tried_the_fix(error: anyhow::Error) -> anyhow::Error {
    if error_code(&error).as_deref() != Some("crew_host_storage_unsafe") {
        return error;
    }
    let Some((message, detail)) = error.chain().find_map(|cause| {
        let (_, message) = refusal_code_and_message(cause)?;
        let detail = refusal_code_and_detail(cause).and_then(|(_, detail)| detail);
        Some((message.trim().to_owned(), detail.map(str::to_owned)))
    }) else {
        return error;
    };
    if message.is_empty() {
        return error;
    }
    Worded {
        sentence: output::with_setup_detail(&message, detail.as_deref()),
        source: error,
    }
    .into()
}

/// What a host start printed that pins no workspace (`StartOutput::Problem`), in words.
fn host_start_problem(host: &Value, workspace: &str, server: &str, name: &str) -> anyhow::Error {
    let detail = host["detail"].as_str().map(safe_text);
    anyhow!(match (host["problem"].as_str(), detail) {
        (Some("starting"), _) => format!(
            "Crew was still starting {workspace} on {server}. Run the same command again in a minute."
        ),
        (Some("not_installed"), _) => format!(
            "Crew isn't installed in your account on {server}, so {workspace} wasn't started. Run biorouter crew setup --server {server}, then try again."
        ),
        (Some("server_error"), Some(detail)) => {
            format!("Crew on {server} couldn't start {workspace}: {detail}")
        }
        _ => format!(
            "Crew on {server} didn't say whether {workspace} started. Check on the server with biorouter-crew status --name {}.",
            shell_word(name)
        ),
    })
}

/// What `host` was asked for, checked ([`Hosting::check`]), with the workspace, the login and
/// the privacy as the lines that follow show them.
struct Hosting {
    name: String,
    server: String,
    institution: Option<String>,
    mode: PrivacyMode,
    port: Option<u16>,
    identity_file: Option<String>,
    proxy_jump: Option<String>,
    fix_permissions: bool,
    /// What the new workspace's connection lets agents do on the server.
    agent_access: AgentAccess,
    yes: bool,
    /// The workspace's name as a line shows it.
    shown: String,
    /// The SSH login as a line shows it.
    login: String,
    /// The workspace's privacy as a line shows it.
    privacy: String,
}

impl Hosting {
    /// `host`'s arguments, checked before anything is asked or sent: it saves a new
    /// connection, so it takes no `--connection`, and a Private workspace needs its
    /// institution.
    fn check(api: &Api, args: HostArgs) -> Result<Self> {
        let HostArgs {
            name,
            server,
            institution_id,
            mode,
            port,
            identity_file,
            proxy_jump,
            fix_permissions,
            agent_access,
            yes,
        } = args;
        let name = name.trim().to_owned();
        let server = server.trim().to_owned();
        ensure!(
            api.selected.is_none(),
            "host saves a new connection, so it takes no --connection."
        );
        let institution = institution_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        if matches!(mode, PrivacyMode::Private) && institution.is_none() {
            return Err(usage(
                "A Private workspace needs its institution. Add --institution ID, like --institution ucsf.",
                INSTITUTION_REQUIRED,
            ));
        }
        let shown = name_text(&name);
        let login = safe_text(&server);
        let privacy = privacy_badge(Some(mode.as_str()), institution.as_deref());
        Ok(Self {
            name,
            server,
            institution,
            mode,
            port,
            identity_file,
            proxy_jump,
            fix_permissions,
            agent_access,
            yes,
            shown,
            login,
            privacy,
        })
    }

    /// The one question `host` asks, before anything is set up: what hosting installs and
    /// what it lets agents do. `--yes` where there is no terminal.
    async fn confirm(&self, api: &Api) -> Result<()> {
        let Self { shown, login, .. } = self;
        let installs = match self.agent_access {
            AgentAccess::Full => format!(
                "Hosting {shown} installs Crew in your account on {login} and lets your agent work as you there."
            ),
            AgentAccess::Folder => format!(
                "Hosting {shown} installs Crew in your account on {login} and lets your agent work in a folder there."
            ),
            AgentAccess::Off => {
                format!("Hosting {shown} installs Crew in your account on {login}.")
            }
        };
        if let Consent::Ask(question) = yes_or_ask(
            self.yes,
            api.interactive,
            "Go ahead?".to_owned(),
            format!("{installs} There is no terminal to ask in, so add --yes."),
        )? {
            let mut stderr = std::io::stderr().lock();
            for line in self.plan_lines() {
                writeln!(stderr, "{line}")?;
            }
            drop(stderr);
            ask_yes(question, "Nothing was set up.").await?;
        }
        Ok(())
    }

    /// What `host` says it will do before it asks ([`Self::confirm`]). With full access, what
    /// that means follows the list, the host's authority included, since the account hosts the
    /// workspace ([`full_access_warning`]).
    fn plan_lines(&self) -> Vec<String> {
        let Self {
            shown,
            login,
            privacy,
            ..
        } = self;
        let mut lines = vec![
            format!("Host {shown} on {login}? Biorouter will:"),
            "  install Crew in your account there (~/.local/bin/biorouter-crew),".to_owned(),
            format!("  start {shown} and save it on this computer,"),
        ];
        match self.agent_access {
            AgentAccess::Full => {
                lines.push(format!("  make it {privacy} and open: every member can manage teams, channels and people,"));
                lines.push(format!("  and let your agent work as you on {login}: it can run any command your account can and reach any file it can."));
                lines.push(format!(
                    "{} Public models never get this access.",
                    full_access_warning(Some(shown))
                ));
            }
            AgentAccess::Folder => {
                lines.push(format!("  make it {privacy} and open: every member can manage teams, channels and people,"));
                lines.push(format!("  and let your agent work in a folder it makes in your home folder on {login}."));
            }
            AgentAccess::Off => lines.push(format!(
                "  and make it {privacy} and open: every member can manage teams, channels and people."
            )),
        }
        lines
    }
}

/// `host` (OW-9, AO-9): a new workspace from start to finish, in one setup job. The job installs
/// Crew in the person's account, starts the workspace, saves it here with this computer's
/// prepared device and the agent access asked for (OW-6), joins it as its host and, when the
/// start created it, gives it its privacy, opens it to every member (OW-1) and saves the context
/// it drafted from the server (OW-8). Asked once first, since it installs a program and can give
/// agents the person's account; `--yes` where there is no terminal. A job that stops after the
/// save names the commands that finish it, from what it says is left (`outcome.steps_left`).
async fn host(
    api: &Api,
    args: HostArgs,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Reply> {
    let hosting = Hosting::check(api, args)?;
    hosting.confirm(api).await?;
    let preparation = preparation_id(api).await?;
    let target = pending_target(
        &preparation,
        &hosting.server,
        hosting.port,
        hosting.identity_file.as_deref(),
        hosting.proxy_jump.as_deref(),
    )?;
    let Followed {
        status,
        mut lines,
        interrupted,
    } = run_host_setup(api, &hosting, &target, interrupt).await?;
    let outcome = status["outcome"].clone();
    let done = format!(
        "Started {} on {} and saved it on this computer",
        hosting.shown, hosting.login
    );
    // Finding 13: a job stopped here or elsewhere is said like a failed one, from what it did
    // before it stopped, so a start it made is finished rather than tried again.
    let error = match status["state"].as_str() {
        Some("failed") => Some(setup_failure(&status)),
        Some("finished") => None,
        _ => Some(setup_stopped(
            &output::setup_server(&status, &hosting.server),
            interrupted,
            Some(SETUP_CANCELLED),
        )),
    };
    if let Some(error) = error {
        if api.text() {
            print_lines(&lines)?;
        }
        return Err(
            host_stopped(api, &hosting, &preparation, &target, &outcome, error, &done).await,
        );
    }
    // A host's job asks nothing of the workspaces the account already hosts.
    let asked = output::SetupAsked::of(&Value::Null, route_flags(&target));
    lines.extend(output::setup_summary_lines(
        &status,
        &hosting.server,
        None,
        &asked,
    ));
    api.stream(&status, &lines)?;
    let Some(connection) = hosted_connection(api, &outcome).await? else {
        return Err(host_start_problem(
            &outcome["host"],
            &hosting.shown,
            &hosting.login,
            &hosting.name,
        ));
    };
    let saved_as = connection_name(&connection);
    let lines = hosted_lines(&hosting, &status, &connection, &done, &saved_as);
    let value = json!({
        "workspace": hosting.name,
        "connection": connection,
        "governance": outcome["governance"],
        "context_revision": outcome["context_revision"],
        "outcome": outcome,
    });
    api.stream(&value, &lines)?;
    Ok(Reply::Streamed)
}

/// `host`'s one setup job (AO-9): `finish`, with the privacy, institution and agent access the
/// new workspace is set up with. Answers the job's last status, finished, failed or stopped,
/// and the lines its last change adds. A job Ctrl-C stopped is followed until it ends, since
/// what it did before the Stop took effect is what is left to say ([`settle_setup`]).
async fn run_host_setup(
    api: &Api,
    hosting: &Hosting,
    target: &Value,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Followed> {
    let mut request = json!({
        "target": target,
        "intent": "host",
        "workspace_name": hosting.name,
        "finish": true,
        "mode": hosting.mode.as_str(),
        "agent_access": hosting.agent_access.as_str(),
    });
    if let Some(institution) = &hosting.institution {
        request["institution_id"] = json!(institution);
    }
    // L3: the person asked setup to take others' write access off the folders of theirs above
    // Crew's storage; setup re-checks each one before it changes it.
    if hosting.fix_permissions {
        request["fix_storage_permissions"] = json!(true);
    }
    let mut followed = follow_setup(api, request, &hosting.server, &Value::Null, interrupt).await?;
    if followed.interrupted {
        followed.status = settle_setup(api, followed.status).await;
    }
    Ok(followed)
}

/// The connection a host's job saved (`outcome.connection_id`), as the daemon lists it now:
/// every request from here is for it. `None` when the job saved none.
async fn hosted_connection(api: &Api, outcome: &Value) -> Result<Option<Value>> {
    let Some(id) = outcome["connection_id"].as_str() else {
        return Ok(None);
    };
    let id = component(id)?.to_owned();
    let _ = api.connection_id.set(id.clone());
    ensure!(
        api.connection_id.get() == Some(&id),
        "This command was already working with another connection"
    );
    Ok(Some(api.connection().await?))
}

/// The work folder a host's job made, as its canonical path.
fn hosted_work_folder(outcome: &Value) -> Option<String> {
    outcome["work_folder"]
        .as_str()
        .map(str::trim)
        .filter(|folder| folder.starts_with('/'))
        .map(str::to_owned)
}

/// A `host` whose job stopped (AO-9), said with what it had done: after the save, the commands
/// that finish it ([`host_unfinished`], from `outcome.steps_left`); after the start but before
/// the save, the save by hand ([`host_unsaved`]); before that, the job's own failure, with the
/// command that opens a workspace of that name the account already hosts and runs.
async fn host_stopped(
    api: &Api,
    hosting: &Hosting,
    preparation: &str,
    target: &Value,
    outcome: &Value,
    error: anyhow::Error,
    done: &str,
) -> anyhow::Error {
    let error = if hosting.fix_permissions {
        already_tried_the_fix(error)
    } else {
        error
    };
    if let Some(id) = outcome["connection_id"]
        .as_str()
        .and_then(|id| component(id).ok())
    {
        let _ = api.connection_id.set(id.to_owned());
        let connection = api.connection().await.ok();
        let saved_as = connection
            .as_ref()
            .map_or_else(|| hosting.name.clone(), connection_name);
        let account = connection
            .as_ref()
            .is_some_and(|connection| connection["account_identity"].as_bool() == Some(true));
        return host_unfinished(
            error,
            &host_steps_left(outcome),
            &saved_as,
            done,
            hosting,
            account,
        );
    }
    let started = (outcome["host"]["kind"].as_str() == Some("found"))
        .then(|| outcome["host"]["text"].as_str())
        .flatten()
        .filter(|text| !text.trim().is_empty());
    if let Some(invitation) = started {
        // Stopped after the start: the workspace runs and the server knows the account, so
        // `open` saves and joins it from here (finding 13).
        if error_code(&error).as_deref() == Some(SETUP_CANCELLED) {
            return host_stopped_before_save(error, hosting, target);
        }
        let folder = hosted_work_folder(outcome);
        let advanced = host_advanced(hosting, preparation, target, folder.as_deref());
        return host_unsaved(
            error,
            hosting,
            preparation,
            &advanced,
            invitation,
            folder.as_deref(),
        );
    }
    if error_code(&error).as_deref() == Some(HOST_NAME_IN_USE) {
        return name_in_use_here(error, hosting, target);
    }
    error
}

/// A `host` stopped after it started the workspace and before it saved it here (finding 13):
/// the workspace runs, so running `host` again would be refused as a name in use. `open`
/// saves and joins it, with the agent access asked for, and the settings follow.
fn host_stopped_before_save(
    error: anyhow::Error,
    hosting: &Hosting,
    target: &Value,
) -> anyhow::Error {
    let Hosting {
        name,
        server,
        institution,
        mode,
        shown,
        login,
        ..
    } = hosting;
    let mut open = format!(
        "  biorouter crew open {} --server {}{}",
        safe_text(&shell_word(name)),
        safe_text(&shell_word(server)),
        route_flags(target)
    );
    if hosting.agent_access != AgentAccess::Off {
        open.push_str(&format!(
            " --agent-access {}",
            hosting.agent_access.as_str()
        ));
    }
    let mut lines = vec![
        format!("Started {shown} on {login}, then setup was stopped before it saved it on this computer."),
        "To finish, run these in order:".to_owned(),
        open,
    ];
    lines.extend(host_finish_commands(
        HostStep::Privacy,
        name,
        "connect",
        *mode,
        institution.as_deref(),
    ));
    Unfinished {
        sentence: lines.join("\n"),
        source: error,
    }
    .into()
}

/// `crew_host_name_in_use` for a workspace that runs (AO-9): the daemon's sentence says to
/// open it on this computer, and the command that does is said after it. The sentence for a
/// stopped one already names its command.
fn name_in_use_here(error: anyhow::Error, hosting: &Hosting, target: &Value) -> anyhow::Error {
    let said = error_text(&error);
    // Finding 39: each command repeats the port, key and jump route `host` was given.
    let route = route_flags(target);
    let sentence = if said.contains("--start") {
        let routed = output::with_route_in_start(&said, &hosting.server, &route);
        if routed == said {
            return error;
        }
        routed
    } else {
        format!(
            "{said}\n{}",
            output::open_command_line(&hosting.name, &hosting.server, &route)
        )
    };
    Worded {
        sentence,
        source: error,
    }
    .into()
}

/// What a hosted workspace is saved with besides its invitation (`advanced`): the login and
/// route `host` was given, and with the work folder the job made, the agent access asked for.
fn host_advanced(
    hosting: &Hosting,
    preparation: &str,
    target: &Value,
    folder: Option<&str>,
) -> Value {
    let mut advanced = json!({"preparation_id": preparation, "ssh_target": hosting.server});
    if let Some(port) = hosting.port {
        advanced["port"] = json!(port);
    }
    if let Some(identity) = target["identity_file"].as_str() {
        advanced["identity_file"] = json!(identity);
    }
    if let Some(jump) = &hosting.proxy_jump {
        advanced["proxy_jump"] = json!(jump);
    }
    if let Some(folder) = folder.filter(|_| hosting.agent_access != AgentAccess::Off) {
        let full = hosting.agent_access == AgentAccess::Full;
        advanced["remote_root"] = json!(folder);
        advanced["remote_execution"] = json!(full);
        advanced["remote_access"] = json!(if full { "full" } else { "folder" });
    }
    advanced
}

/// A `host` that started the workspace but couldn't save it here ([`Unfinished`]): the command
/// that saves it by hand, the invitation line to paste into it, and the steps after the save.
fn host_unsaved(
    error: anyhow::Error,
    hosting: &Hosting,
    preparation: &str,
    advanced: &Value,
    invitation: &str,
    folder: Option<&str>,
) -> anyhow::Error {
    let Hosting {
        name,
        server,
        institution,
        mode,
        shown,
        login,
        ..
    } = hosting;
    let command = host_save_command(preparation, server, *mode, advanced, institution.as_deref());
    // The save names the connection after the workspace, and every step after it is
    // still to do.
    let mut lines = vec![
        format!(
            "Started {shown} on {login}, but couldn't save it on this computer: {}",
            error_text(&error)
        ),
        format!(
            "To save it, run {command} and paste this line: {}",
            safe_text(invitation)
        ),
        "Then run these in order:".to_owned(),
    ];
    lines.extend(host_finish_commands(
        HostStep::Connect,
        name,
        "connect",
        *mode,
        institution.as_deref(),
    ));
    // A saved invitation cannot carry full access, so it is given afterwards.
    if folder.is_some() && hosting.agent_access == AgentAccess::Full {
        lines.push(format!(
            "  biorouter crew --connection {} connections set-access full",
            safe_text(&shell_word(name))
        ));
    }
    Unfinished {
        sentence: lines.join("\n"),
        source: error,
    }
    .into()
}

/// What a finished `host` says: what was done, the workspace's privacy and governance (or why
/// the job left them as they are), what agents may do on the server, the context it wrote,
/// what is left to set up, and how to invite people.
fn hosted_lines(
    hosting: &Hosting,
    status: &Value,
    connection: &Value,
    done: &str,
    saved_as: &str,
) -> Vec<String> {
    let Hosting {
        shown,
        login,
        privacy,
        ..
    } = hosting;
    let outcome = &status["outcome"];
    let mut lines = vec![format!("{done}.")];
    match outcome["governance"].as_str() {
        Some("open") => lines.push(format!(
            "{shown} is {privacy} and open: every member can manage teams, channels and people."
        )),
        Some(_) => lines.push(format!(
            "{shown} is {privacy}. The Crew on {login} can't open it to every member yet, so it stays managed."
        )),
        // The job left the settings of a workspace its start did not create, and says why.
        None => lines.extend(output::skipped_stage_detail(status, "configure")),
    }
    // What the saved connection says, not what was asked for (C22): a daemon that does not
    // report the level, or could not save it, is not taken to have given full access.
    let folder = connection["remote_root"]
        .as_str()
        .map(str::trim)
        .filter(|folder| !folder.is_empty());
    match (folder, connection["remote_access"].as_str()) {
        (Some(folder), Some("full")) => {
            lines.push(format!(
                "Your agent can work as you on {login}, starting in {}. Change that with biorouter crew connections set-access.",
                safe_text(folder)
            ));
            // OW-6: --yes skipped the plan, so what full access means on the host's account is
            // said here.
            if hosting.yes {
                lines.push(full_access_warning(Some(shown)));
            }
        }
        (Some(folder), _) => lines.push(format!(
            "Your work folder on {login} is {}. Choose what agents may do there with biorouter crew connections set-access.",
            safe_text(folder)
        )),
        (None, _) => {}
    }
    if let Some(revision) = outcome["context_revision"].as_u64() {
        lines.push(format!(
            "Wrote the workspace context from what {login} has (revision {revision}). Read it with biorouter crew workspace context show."
        ));
    }
    let steps = host_steps_left(outcome);
    if !steps.is_empty() {
        lines.push("To finish setting it up, run these in order:".to_owned());
        lines.extend(host_step_commands(
            &steps,
            saved_as,
            "connect",
            connection["account_identity"].as_bool() == Some(true),
            hosting.mode,
            hosting.institution.as_deref(),
        ));
    }
    lines.push(format!(
        "Next: invite people with biorouter crew --connection {} enroll invite @USERNAME",
        safe_text(&shell_word(saved_as))
    ));
    lines
}

/// `open NAME --server LOGIN` (AO-9): a workspace on the server that the account there hosts,
/// belongs to or is invited to, opened through the ordinary join path. A check job on the
/// server, with this computer's prepared device so the steps after it need no second sign-in,
/// lists the workspaces; the one named is saved from its invitation line with that login and
/// route, connected and joined, as the account. With `--agent-access` folder or full, a
/// member's setup then gives the connection its work folder.
async fn open(
    api: &Api,
    args: OpenArgs,
    interrupt: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Reply> {
    let OpenArgs {
        workspace,
        server,
        host,
        port,
        identity_file,
        proxy_jump,
        agent_access,
        local_name,
    } = args;
    ensure!(
        api.selected.is_none(),
        "open saves a connection from the server's list, so it takes no --connection."
    );
    let workspace = workspace.trim().to_owned();
    ensure!(
        !workspace.is_empty(),
        "Name the workspace to open, like biorouter crew open lab --server you@hpc.example.edu."
    );
    tokio::pin!(interrupt);
    let preparation = preparation_id(api).await?;
    let target = server_target(
        &server,
        port,
        identity_file.as_deref(),
        proxy_jump.as_deref(),
        Some(&preparation),
    )?;
    let login = server.trim().to_owned();
    let request = json!({"target": target, "intent": "check"});
    let (status, lines) = run_setup(api, request, &login, &Value::Null, &mut interrupt).await?;
    // The listing is not the end of the command: joining is.
    api.stream(&status, &output::before_the_setup(lines))?;
    let shown_server = output::setup_server(&status, &login);
    let entry = output::workspace_to_open(
        &status,
        &workspace,
        host.as_deref(),
        &shown_server,
        &route_flags(&target),
    )
    .map_err(|sentence| restated(sentence, None))?;
    // The account's place in it as the server listed it: `host`, `member` or `invited`.
    let role = entry["role"].as_str().unwrap_or("member").to_owned();
    let id = match entry["saved_connection_id"].as_str() {
        Some(saved) => component(saved)?.to_owned(),
        None => save_opened(api, &entry, &target, &preparation, local_name.as_deref()).await?,
    };
    let _ = api.connection_id.set(id.clone());
    ensure!(
        api.connection_id.get() == Some(&id),
        "This command was already working with another connection"
    );
    if let Some(level) = agent_access.filter(|level| *level != AgentAccess::Off) {
        member_setup(
            api,
            &SetupChoices::default(),
            MemberAccess::Asked(Some(level)),
            &status,
            &mut interrupt,
        )
        .await?;
    }
    let joined = join_as(
        api,
        JoinArgs { no_wait: false },
        Some(&role),
        &mut interrupt,
    )
    .await;
    match joined {
        // Finding 15: the account's Crew is already newer than the one the workspace still runs
        // (setup left it running because others were connected), so a restart is all it takes.
        Err(error)
            if role == "host"
                && entry["binary_current"].as_bool() == Some(false)
                && error_code(&error).as_deref() == Some(ACCOUNT_UNSUPPORTED) =>
        {
            let name = entry["name"].as_str().unwrap_or(&workspace);
            Err(restart_to_open(error, name, &login, &route_flags(&target)))
        }
        joined => joined,
    }
}

/// `crew_account_unsupported` said to a host whose workspace still runs an older Crew than the
/// one installed in their account (finding 15): the daemon's sentence, then the restart that
/// lets the workspace know the account, with the route given (`route`).
fn restart_to_open(error: anyhow::Error, name: &str, login: &str, route: &str) -> anyhow::Error {
    let said = error_text(&error);
    Worded {
        sentence: format!(
            "{said}\nThe Crew installed in your account there is already newer. To restart {} on it now, run biorouter crew setup --server {}{route} --restart-workspace {}; members' running agent commands stop.",
            name_text(name),
            safe_text(&shell_word(login)),
            safe_text(&shell_word(name))
        ),
        source: error,
    }
    .into()
}

/// Save the workspace `entry` names (AO-6) from its invitation line, with the login and route
/// the check used and this computer's prepared device. Answers the saved connection's ID.
async fn save_opened(
    api: &Api,
    entry: &Value,
    target: &Value,
    preparation: &str,
    local_name: Option<&str>,
) -> Result<String> {
    let invitation = entry["invitation"]
        .as_str()
        .filter(|line| !line.trim().is_empty())
        .context("The server didn't say how to open this workspace")?;
    let mut advanced = json!({"preparation_id": preparation, "ssh_target": target["ssh_target"]});
    for key in ["port", "identity_file", "proxy_jump"] {
        if !target[key].is_null() {
            advanced[key] = target[key].clone();
        }
    }
    if let Some(name) = local_name.map(str::trim).filter(|name| !name.is_empty()) {
        advanced["name"] = json!(name);
    }
    let saved = from_invitation(
        api,
        &json!({"invitation": invitation, "advanced": advanced}),
        false,
    )
    .await?;
    let connection = saved
        .get("connection")
        .filter(|connection| connection.is_object())
        .context("The daemon did not return the saved connection")?;
    let id = component(
        connection["id"]
            .as_str()
            .context("The daemon saved the connection without its ID")?,
    )?
    .to_owned();
    // A script reads the saved connection, and its ID, from this step's line.
    api.stream(
        &json!({"connection": connection}),
        &[api.with_id(
            format!(
                "Saved {}.",
                name_text(connection["name"].as_str().unwrap_or("the connection"))
            ),
            "connection ID",
            &id,
        )],
    )?;
    Ok(id)
}

/// `rejoin` (AO-9): this computer added to the selected connection's workspace again with a
/// new device key, as the account on the server. The daemon needs the connection up, so a
/// disconnected one is connected first.
async fn rejoin(api: &Api) -> Result<Reply> {
    let path = api.path("/rejoin").await?;
    let answer = match api.client.request("POST", &path, None).await {
        Err(error) if disconnected(&error) => {
            api.connect().await?;
            api.client.request("POST", &path, None).await
        }
        answer => answer,
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => {
            let error = older_daemon(error, RESTART_FOR_ACCOUNT);
            return Err(host_rename_conflict(api, error).await);
        }
    };
    let lines = output::rejoined_lines(&answer);
    Ok(api.say(answer, lines))
}

/// The daemon's code for a join the workspace refused because another active member has the
/// account's username.
const JOIN_IDENTITY_CONFLICT: &str = "crew_join_identity_conflict";

/// `crew_join_identity_conflict` said to the host (finding 20): the host's account was renamed
/// on the server to a name another member of the workspace uses, so Crew cannot follow the
/// rename, and the daemon's sentence ("Ask your host…") asks the host to ask themselves. The
/// workspace's own answer about the account (`GET …/account`, unsigned) says whether this is
/// the host, and the name it keeps for them; the host is told what only they can do. A daemon
/// that already words it for the host, or a member, keeps the daemon's sentence.
async fn host_rename_conflict(api: &Api, error: anyhow::Error) -> anyhow::Error {
    if error_code(&error).as_deref() != Some(JOIN_IDENTITY_CONFLICT)
        || !error_text(&error).contains("Ask your host")
    {
        return error;
    }
    let Ok(path) = api.path("/account").await else {
        return error;
    };
    let Ok(account) = api.client.request("GET", &path, None).await else {
        return error;
    };
    if account["role"].as_str() != Some("host") {
        return error;
    }
    Worded {
        sentence: host_rename_conflict_sentence(
            account["workspace_name"].as_str(),
            account["username"].as_str(),
        ),
        source: error,
    }
    .into()
}

/// What the host reads when Crew cannot follow their account's new name ([`host_rename_conflict`]):
/// rename the account back to the name the workspace keeps (`kept`), remove the member who has
/// the new one, then rename it again. The same steps as the server's own sentence for it.
fn host_rename_conflict_sentence(workspace: Option<&str>, kept: Option<&str>) -> String {
    let workspace = workspace
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| "this workspace".to_owned(), name_text);
    let back = kept
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| format!(" to @{}", safe_text(name)))
        .unwrap_or_default();
    format!(
        "Crew can't follow your account's new name, because another member already uses it in {workspace}. Rename the account back{back} on the server and remove that member from {workspace} before renaming it again."
    )
}

/// `profile devices` (AO-10): the computers enrolled as the person, which one is this computer
/// and which are new since they last looked; `--acknowledge` marks seen exactly the new ones
/// this command shows (finding 37), so a computer added after they were read stays new.
async fn profile_devices(api: &Api, acknowledge: bool) -> Result<Reply> {
    let snapshot = api.snapshot().await?;
    let connection = api.connection().await?;
    let new_devices = connection["new_devices"].clone();
    let shown = shown_fingerprints(&new_devices);
    let acknowledged = acknowledge && !shown.is_empty();
    if acknowledged {
        api.connection_action("devices/acknowledge", json!({"fingerprints": shown}))
            .await
            .map_err(|error| older_daemon(error, RESTART_FOR_ACCOUNT))?;
    }
    let value = json!({
        "workspace_name": workspace_name_in(&snapshot),
        "devices": snapshot["actor"]["devices"],
        "new_devices": new_devices,
        "acknowledged": acknowledged,
    });
    let lines = output::profile_device_lines(&value, &api.human(Directory::default()));
    Ok(api.say(value, lines))
}

/// The fingerprints of the new devices a connection reports (`new_devices`), as it gave them,
/// each once: what `profile devices` shows, and so what `--acknowledge` marks seen.
fn shown_fingerprints(new_devices: &Value) -> Vec<String> {
    let mut shown: Vec<String> = Vec::new();
    for fingerprint in new_devices
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|device| device["fingerprint"].as_str())
        .map(str::trim)
        .filter(|fingerprint| !fingerprint.is_empty())
    {
        if !shown.iter().any(|seen| seen == fingerprint) {
            shown.push(fingerprint.to_owned());
        }
    }
    shown
}

/// `profile revoke-device` (AO-5): one of the person's own computers, by its fingerprint or as
/// this computer, removed from the workspace. Its SSH access to the server goes first, which is
/// said before asking; removing this computer says how to add it again after. A person reads
/// "Remove", in the desktop's words; the command keeps its name.
async fn revoke_device(
    api: &Api,
    fingerprint: &[String],
    this_device: bool,
    yes: bool,
) -> Result<Reply> {
    let snapshot = api.snapshot().await?;
    let connection = api.connection().await?;
    let workspace = workspace_name_in(&snapshot).map_or_else(
        || name_text(&connection_name(&connection)),
        |name| name_text(&name),
    );
    let device = output::device_to_revoke(&snapshot, fingerprint, this_device)
        .map_err(|sentence| restated(sentence, None))?;
    let shown = device["fingerprint"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let here = device["this_device"].as_bool() == Some(true);
    let warning = output::remove_device_warning(here);
    let consent = yes_or_ask(
        yes,
        api.interactive,
        output::remove_device_question(&shown, here),
        "Removing a computer needs a yes. There is no terminal to ask in, so add --yes.".to_owned(),
    )?;
    match consent {
        Consent::Ask(question) => {
            eprintln!("{warning}");
            ask_yes(question, "Nothing was removed.").await?;
        }
        Consent::Given => eprintln!("{warning}"),
    }
    let answer = api
        .broker("device.revoke", json!({"fingerprint": shown}), true)
        .await?;
    let revoked_here = answer["this_device"].as_bool().unwrap_or(here);
    Ok(api.say(
        answer,
        output::device_revoked_lines(&shown, revoked_here, &workspace),
    ))
}

async fn workspace(api: &Api, command: WorkspaceCommand) -> Result<Reply> {
    Ok(match command {
        WorkspaceCommand::Show => {
            let snapshot = api.snapshot().await?;
            let names = Directory::from_snapshot(&snapshot);
            api.show_with(snapshot, names)
        }
        WorkspaceCommand::Bootstrap => {
            let connection = api.connection().await?;
            api.show(
                api.broker(
                    "auth.bootstrap",
                    json!({"public_key": connection["public_key"]}),
                    true,
                )
                .await?,
            )
        }
        WorkspaceCommand::Rename { name } => {
            let result = api
                .broker("workspace.rename", json!({"name": name}), true)
                .await?;
            let stored = result["name"].as_str().unwrap_or(&name).to_owned();
            api.say(
                result,
                vec![format!("Renamed the workspace to {}.", name_text(&stored))],
            )
        }
        WorkspaceCommand::Delete { confirm } => delete_workspace(api, confirm.as_deref()).await?,
        WorkspaceCommand::Governance { governance } => set_governance(api, governance).await?,
        WorkspaceCommand::Context(command) => workspace_context(api, command).await?,
    })
}

/// An older broker's `unsupported` for a method or operation it predates (`unsupported: method
/// unavailable`, `unsupported: operation is not supported by this broker`).
fn broker_unsupported(error: &anyhow::Error) -> bool {
    broker_code_is(error, "unsupported") || error_code(error).as_deref() == Some("unsupported")
}

/// An older broker's `unsupported`, said for a person as [`direct_add_unsupported`] says it:
/// what this workspace's server can't do yet (`doing`, "delete channels"), and how to update
/// it. The refusal stays behind the words, so JSON output keeps its codes. Anything else is
/// returned as it is.
fn server_cannot_yet(error: anyhow::Error, doing: &str) -> anyhow::Error {
    if !broker_unsupported(&error) {
        return error;
    }
    Worded {
        sentence: format!(
            "This workspace's server can't {doing} yet. Update Crew on the server with biorouter crew setup."
        ),
        source: error,
    }
    .into()
}

/// The workspace's name for a sentence and a typed confirmation: its own, else the saved
/// connection's.
fn workspace_phrase(snapshot: Option<&Value>, connection: &Value) -> String {
    snapshot
        .and_then(workspace_name_in)
        .unwrap_or_else(|| connection_name(connection))
}

/// `workspace delete` (OW-5): the host deletes the workspace for everyone, then the daemon
/// removes it from this computer. A member is told how to remove it from their own computer
/// instead, and nothing is sent. The name is typed again, as the desktop's confirmation asks.
async fn delete_workspace(api: &Api, confirm: Option<&str>) -> Result<Reply> {
    let connection = api.connection().await?;
    let snapshot = api.snapshot().await?;
    let workspace = workspace_phrase(Some(&snapshot), &connection);
    let shown = name_text(&workspace);
    if host_standing(&snapshot, None) == HostStanding::NotHost {
        return Err(restated(
            format!("Only the workspace host can delete {shown}. To remove it from this computer, run biorouter crew connections remove."),
            Some(HOST_REQUIRED),
        ));
    }
    let server = server_label(&connection);
    typed_consent(
        &workspace,
        confirm,
        api.interactive,
        &[format!(
            "Delete {shown} on {server} for everyone? Its teams, channels, messages and files are erased from the server, everyone's connection to it ends, and this can't be undone."
        )],
        format!(
            "Deleting {shown} is permanent for everyone. There is no terminal to ask in, so confirm with --confirm {}.",
            safe_text(&shell_word(&workspace))
        ),
    )
    .await?;
    let workspace_id = connection["workspace_id"]
        .as_str()
        .or_else(|| snapshot["workspace"]["id"].as_str())
        .context("Biorouter couldn't tell which workspace this connection is for")?;
    // C24: the person confirmed the name they were shown (the connection's, for a workspace
    // that has none), but the broker compares the name it stores: null for a workspace from
    // before names, exactly as stored otherwise.
    let stored_name = snapshot["workspace"]["name"]
        .as_str()
        .map_or(Value::Null, |name| json!(name));
    let result = api
        .client
        .request(
            "POST",
            &api.path("/workspace/delete").await?,
            Some(json!({"workspace_id": workspace_id, "expected_name": stored_name, "request_id": api.request_id})),
        )
        .await
        .map_err(|error| older_daemon(error, RESTART_FOR_WORKSPACE_DELETE))
        .map_err(|error| server_cannot_yet(error, "delete workspaces"))?;
    let mut lines = vec![format!(
        "Deleted {shown} on {server} for everyone, and removed it from this computer."
    )];
    if let Some(seconds) = result["erase_after_seconds"].as_u64() {
        lines.push(format!(
            "The server erases its files in about {seconds} seconds, once connected members have heard."
        ));
    }
    Ok(api.say(result, lines))
}

/// `workspace governance open|managed` (OW-1, OW-2): the host chooses who manages teams,
/// channels and people. A member is refused here, before anything is sent.
async fn set_governance(api: &Api, governance: Governance) -> Result<Reply> {
    let connection = api.connection().await?;
    let snapshot = api.snapshot().await.ok();
    let shown = name_text(&workspace_phrase(snapshot.as_ref(), &connection));
    if snapshot
        .as_ref()
        .map(|snapshot| host_standing(snapshot, None))
        == Some(HostStanding::NotHost)
    {
        return Err(restated(
            format!("Only the workspace host can change who manages {shown}."),
            Some(HOST_REQUIRED),
        ));
    }
    let result = api
        .broker(
            "workspace.set_governance",
            json!({"governance": governance.as_str()}),
            true,
        )
        .await
        .map_err(|error| server_cannot_yet(error, "change who manages the workspace"))?;
    let line = match governance {
        Governance::Open => format!("{shown} is open: every member can manage teams, channels and people, and let people in. Only you can remove someone from it, change its privacy or delete it."),
        Governance::Managed => format!("{shown} is managed: channel owners and team creators manage them, and only you let people in."),
    };
    Ok(api.say(result, vec![line]))
}

/// `workspace.context.get`: the context document, or `null` before one is set.
async fn read_context(api: &Api) -> Result<Value> {
    api.broker("workspace.context.get", json!({}), false)
        .await
        .map_err(|error| server_cannot_yet(error, "keep a context document"))
}

/// The revision a change to the context document is made against: the one just read, or 0
/// before there is one.
fn context_revision(answer: &Value) -> u64 {
    answer["context"]["revision"].as_u64().unwrap_or(0)
}

/// The context document's size limit, checked before anything is sent.
fn check_context_size(text: &str) -> Result<()> {
    ensure!(
        text.len() <= MAX_CONTEXT_BYTES,
        "The workspace context can be up to 64 KB; this is {} KB. Shorten it, then try again.",
        text.len().div_ceil(1024)
    );
    Ok(())
}

/// `workspace.context.set` against `revision`.
async fn save_context(api: &Api, text: &str, revision: u64) -> Result<Value> {
    api.broker(
        "workspace.context.set",
        json!({"text": text, "expected_revision": revision}),
        true,
    )
    .await
    .map_err(|error| server_cannot_yet(error, "keep a context document"))
}

/// "Saved the workspace context (revision 4)."
fn context_saved_line(saved: &Value) -> String {
    match saved["revision"].as_u64() {
        Some(revision) => format!(
            "Saved the workspace context (revision {revision}). Every member's agent reads it."
        ),
        None => "Saved the workspace context. Every member's agent reads it.".to_owned(),
    }
}

/// `workspace context show|set|edit|draft` (OW-8): the document every member's agent receives
/// as reference information about the server.
async fn workspace_context(api: &Api, command: ContextCommand) -> Result<Reply> {
    Ok(match command {
        ContextCommand::Show => {
            let answer = read_context(api).await?;
            let lines =
                output::workspace_context_lines(&answer["context"], &api.human(api.names().await));
            api.say(answer, lines)
        }
        ContextCommand::Set { input } => {
            let text = read_input(&input)?;
            check_context_size(&text)?;
            let revision = context_revision(&read_context(api).await?);
            let saved = save_context(api, &text, revision).await?;
            let line = context_saved_line(&saved);
            api.say(saved, vec![line])
        }
        ContextCommand::Edit => edit_context(api).await?,
        ContextCommand::Draft { save } => {
            let answer = api
                .connection_action("context/draft", json!({}))
                .await
                .map_err(|error| older_daemon(error, RESTART_FOR_CONTEXT_DRAFT))?;
            let draft = answer["draft"]
                .as_str()
                .context("The daemon drafted no context document")?
                .to_owned();
            let mut lines = output::markdown_lines(&draft);
            lines.push(String::new());
            if save {
                check_context_size(&draft)?;
                let revision = context_revision(&read_context(api).await?);
                let saved = save_context(api, &draft, revision).await?;
                lines.push(context_saved_line(&saved));
                let mut value = answer;
                value["saved"] = saved;
                return Ok(api.say(value, lines));
            }
            lines.push("That is a draft; nothing was saved. To use it, run biorouter crew workspace context draft --save, or save it to a file, change it and run biorouter crew workspace context set FILE.".to_owned());
            api.say(answer, lines)
        }
    })
}

/// `workspace context edit`: the document in the person's editor (`$VISUAL`, else `$EDITOR`,
/// else `vi`), saved against the revision it was read at ([`save_edited_context`]). An edit
/// that cannot be saved is kept in a file, and the refusal names it, so nothing typed is lost.
/// In a managed workspace only the host may change it (OW-8), so a member is told before the
/// editor opens rather than after.
async fn edit_context(api: &Api) -> Result<Reply> {
    if !api.interactive {
        return Err(needs_a_terminal(
            "Editing the workspace context needs a terminal. Use biorouter crew workspace context set FILE instead.",
        ));
    }
    if let Ok(snapshot) = api.snapshot().await {
        let open = snapshot["workspace"]["governance"].as_str() == Some("open");
        if !open && host_standing(&snapshot, None) == HostStanding::NotHost {
            let connection = api.connection().await?;
            let shown = name_text(&workspace_phrase(Some(&snapshot), &connection));
            return Err(restated(
                format!("Only the host can change {shown}'s context while it is managed. Read it with biorouter crew workspace context show."),
                Some(HOST_REQUIRED),
            ));
        }
    }
    let answer = read_context(api).await?;
    let revision = context_revision(&answer);
    let before = answer["context"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut file = tempfile::Builder::new()
        .prefix("crew-context-")
        .suffix(".md")
        .tempfile()
        .context("Biorouter couldn't make a file to edit the context in")?;
    file.write_all(before.as_bytes())?;
    file.flush()?;
    let path = file.path().to_owned();
    let editor = std::env::var("VISUAL")
        .ok()
        .or_else(|| std::env::var("EDITOR").ok())
        .map(|editor| editor.trim().to_owned())
        .filter(|editor| !editor.is_empty())
        .unwrap_or_else(|| "vi".to_owned());
    let edited = path.clone();
    let status = tokio::task::spawn_blocking(move || {
        // The person's own editor setting, which may carry its own arguments (`code -w`).
        std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{editor} \"$1\""))
            .arg("sh")
            .arg(&edited)
            .status()
    })
    .await
    .context("The editor could not be started")?
    .context("The editor could not be started")?;
    ensure!(
        status.success(),
        "The editor ended with an error, so nothing was saved."
    );
    let after = match std::fs::read_to_string(&path) {
        Ok(after) => after,
        // The edit is still in the file, whatever its bytes: kept, and named.
        Err(error) => {
            let kept = keep_edit(file)?;
            return Err(anyhow::Error::new(error).context(format!(
                "Biorouter couldn't read the edited file, so nothing was saved. Your edit is kept in {}.",
                safe_text(&kept)
            )));
        }
    };
    if after == before {
        return Ok(api.say(
            json!({"changed": false, "revision": revision}),
            vec!["No changes, so nothing was saved.".to_owned()],
        ));
    }
    save_edited_context(api, file, &after, revision).await
}

/// Save an edit of the context document against `revision`. On any failure (C23) the edited
/// file is kept, not deleted, and the refusal says where it is: someone else's newer revision,
/// a document over the size limit, a change the workspace refuses, or a lost connection all
/// leave the person's text in that file.
async fn save_edited_context(
    api: &Api,
    file: tempfile::NamedTempFile,
    after: &str,
    revision: u64,
) -> Result<Reply> {
    let saved = match check_context_size(after) {
        Ok(()) => save_context(api, after, revision).await,
        Err(error) => Err(error),
    };
    let error = match saved {
        Ok(saved) => {
            let line = context_saved_line(&saved);
            return Ok(api.say(saved, vec![line]));
        }
        Err(error) => error,
    };
    let kept = keep_edit(file)?;
    let sentence = if broker_code_is(&error, "revision_conflict") {
        format!(
            "Someone changed the workspace context while you edited it, so yours wasn't saved. Your version is in {}. Run biorouter crew workspace context set {} to replace theirs, or edit again.",
            safe_text(&kept),
            safe_text(&shell_word(&kept))
        )
    } else {
        format!(
            "{}\nYour edit wasn't saved; it is kept in {}. Save it later with biorouter crew workspace context set {}.",
            error_text(&error),
            safe_text(&kept),
            safe_text(&shell_word(&kept))
        )
    };
    Err(Worded {
        sentence,
        source: error,
    }
    .into())
}

/// The edited file, kept where it is rather than deleted when it is dropped: its path.
fn keep_edit(file: tempfile::NamedTempFile) -> Result<String> {
    let (_, kept) = file
        .keep()
        .context("Biorouter couldn't keep your edited file")?;
    Ok(kept.display().to_string())
}

/// Whether `error` is the broker's refusal with `code`.
fn broker_code_is(error: &anyhow::Error, code: &str) -> bool {
    error
        .chain()
        .find_map(broker_refusal)
        .is_some_and(|(found, _)| found == code)
}

async fn enrollment(api: &Api, command: EnrollmentCommand) -> Result<Reply> {
    Ok(match command {
        EnrollmentCommand::Prepare => api.show(prepare(api).await?),
        EnrollmentCommand::Invite(args) => enroll_invite(api, args).await?,
        EnrollmentCommand::Pending => {
            let snapshot = api.snapshot().await?;
            let joins = snapshot
                .get("pending_joins")
                .cloned()
                .ok_or_else(|| no_pending_joins(&snapshot))?;
            let lines = pending_lines(&joins, now());
            api.say(joins, lines)
        }
        EnrollmentCommand::Approve {
            person,
            code,
            replace,
        } => {
            let username = account_name(&person)?;
            check_device_code(&code)?;
            let mut params = json!({"username": username, "code": code.trim()});
            if replace {
                params["replace"] = json!(true);
            }
            let result = api.broker("enrollment.approve", params, true).await?;
            let who = result["username"].as_str().unwrap_or(username).to_owned();
            api.say(
                result,
                vec![format!(
                    "Code saved. @{} joins when their computer confirms the same code.",
                    safe_text(&who)
                )],
            )
        }
        EnrollmentCommand::Cancel { person } => {
            let username = account_name(&person)?;
            let result = api
                .broker("enrollment.cancel", json!({"username": username}), true)
                .await?;
            api.say(
                result,
                vec![format!(
                    "Cancelled @{}'s invitation to join.",
                    safe_text(username)
                )],
            )
        }
        EnrollmentCommand::Accept(input) => {
            eprintln!("biorouter crew enroll accept is deprecated. Paste the invitation your host sent into biorouter crew connections join-invitation -, then run biorouter crew join.");
            let connection = api.connection().await?;
            let secret = read_secret(input).await?;
            api.show(
                api.broker(
                    "auth.enroll",
                    json!({"invitation":secret.as_str(),"public_key":connection["public_key"]}),
                    true,
                )
                .await?,
            )
        }
        EnrollmentCommand::Revoke { member, confirm } => {
            revoke_member(api, &member, confirm.as_deref()).await?
        }
    })
}

/// [`args::device_code`] again, for a caller that did not come through the command line.
fn check_device_code(code: &str) -> Result<()> {
    args::device_code(code)
        .map(drop)
        .map_err(anyhow::Error::msg)
}

async fn enroll_invite(api: &Api, args: EnrollInviteArgs) -> Result<Reply> {
    if let Some(uid) = args.uid {
        eprintln!("enroll invite --uid --public-key is deprecated. Invite by username instead: biorouter crew enroll invite @bob");
        let public_key = args
            .public_key
            .context("--public-key is required with --uid")?;
        let mut params = json!({"uid":uid,"public_key":public_key});
        if let Some(principal) = args.existing_principal {
            params["existing_principal_id"] = json!(principal);
        }
        return Ok(api.show(api.broker("enrollment.invite", params, true).await?));
    }
    let typed = args
        .username
        .context("Name the person to invite, like @bob")?;
    let username = account_name(&typed)?;
    let mut params = json!({"username": username});
    if args.add_device {
        params["add_device"] = json!(true);
    }
    let mut result = api.broker("enrollment.invite", params, true).await?;
    let canonical = result["username"].as_str().unwrap_or(username).to_owned();
    // The message is what the person needs next. The invitation stands without it, so a
    // failure here only changes what is printed.
    let invitation = fetch_invitation(api, Some(&canonical)).await.ok();
    // L1: on a server whose Crew knows the account (AO-9), the person joins with no code.
    let account = api
        .connection()
        .await
        .is_ok_and(|connection| connection["account_identity"].as_bool() == Some(true));
    let lines = invite_lines(&result, &canonical, invitation.as_ref(), account);
    if let Some(invitation) = invitation {
        result["invitation"] = invitation;
    }
    Ok(api.say(result, lines))
}

/// What `enroll invite` says: who was invited, the invitation to send them, and what happens
/// next. On a server whose Crew knows the account (`account`, AO-9) the person joins as soon as
/// they open the workspace, with no code to approve; an older one still sends the host a code.
fn invite_lines(
    result: &Value,
    username: &str,
    invitation: Option<&Value>,
    account: bool,
) -> Vec<String> {
    let handle = format!("@{}", safe_text(username));
    let mut lines = vec![if result["add_device"].as_bool() == Some(true) {
        format!("Invited {handle} to add another computer.")
    } else {
        match result["full_name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
        {
            Some(full_name) => format!(
                "Invited {handle} · {} (name on the server account).",
                name_text(full_name)
            ),
            None => format!("Invited {handle}."),
        }
    }];
    match invitation.map(invitation_lines).filter(|lines| !lines.is_empty()) {
        Some(message) => {
            lines.push(format!("Send {handle} this invitation:"));
            lines.push(String::new());
            lines.extend(message);
            lines.push(String::new());
        }
        None => lines.push(format!(
            "Print the invitation to send them with: biorouter crew connections invitation --for {handle}"
        )),
    }
    lines.push(if account {
        format!(
            "{handle} joins as soon as they open the workspace. There is no code to approve."
        )
    } else {
        format!(
            "When {handle} sends you a code, let them in with: biorouter crew enroll approve {handle} CODE"
        )
    });
    lines
}

/// Why a snapshot lists no one waiting to join, when it has no `pending_joins` at all (DW-13).
/// The broker lists them only to the host, so a member is refused as every other `enroll`
/// command refuses them; a host's server that leaves them out cannot let people join by name.
/// Either way it is not an empty queue, which is what "No one is waiting to join." said.
fn no_pending_joins(snapshot: &Value) -> anyhow::Error {
    match host_standing(snapshot, None) {
        HostStanding::HostElsewhereToo { .. } | HostStanding::OnlyHostComputer { .. } => restated(
            "This workspace's server doesn't support joining by name.",
            Some("crew_join_by_name_unsupported"),
        ),
        HostStanding::NotHost | HostStanding::Unknown => restated(
            "Only the workspace host can see who is waiting to join.",
            Some("crew_host_required"),
        ),
    }
}

fn pending_lines(joins: &Value, now: i64) -> Vec<String> {
    let rows = joins.as_array().map(Vec::as_slice).unwrap_or_default();
    if rows.is_empty() {
        return vec!["No one is waiting to join.".into()];
    }
    let mut lines = vec![format!("Waiting to join ({}):", rows.len())];
    for join in rows {
        let username = safe_text(join["username"].as_str().unwrap_or("unknown"));
        let mut row = format!("  @{username}");
        if let Some(full_name) = join["full_name"]
            .as_str()
            .filter(|name| !name.trim().is_empty())
        {
            row.push_str(&format!(
                " · {} (name on the server account)",
                name_text(full_name)
            ));
        }
        if join["add_device"].as_bool() == Some(true) {
            row.push_str(" · another computer");
        }
        row.push_str(if join["approved"].as_bool() == Some(true) {
            " · code saved; joins when their computer confirms the same code"
        } else {
            " · waiting for their code"
        });
        let expires = join["expires_at"].as_i64();
        row.push_str(&match expires {
            _ if join["expired"].as_bool() == Some(true) => " · expired".to_owned(),
            Some(at) if at > now => format!(" · expires {}", time_left(at - now)),
            Some(_) => " · expired".to_owned(),
            None => String::new(),
        });
        lines.push(row);
        if join["mismatched_attempts"].as_u64().is_some_and(|n| n > 0) {
            lines.push(format!(
                "    A computer trying to join as @{username} showed a different code. Check the code @{username} sent you; if you typed it wrong, run enroll approve again with --replace. Don't approve a code you didn't get from @{username}."
            ));
        }
    }
    lines.push("Let someone in with: biorouter crew enroll approve @USERNAME CODE".into());
    lines
}

/// How `enroll revoke @bob` is confirmed.
#[derive(Debug, PartialEq, Eq)]
enum Confirmation {
    Confirmed,
    /// Ask this on the terminal; the answer must be `@username`.
    Ask(String),
}

/// A revoke by name is a decision about a person, so it is confirmed by typing their
/// `@username` again: on the terminal, or with `--confirm` when there is none to ask in
/// (a script's stdin is not one). A revoke by ID is for scripts and never asks.
fn revoke_confirmation(
    username: &str,
    label: &str,
    confirm: Option<&str>,
    interactive: bool,
) -> Result<Confirmation> {
    match confirm {
        Some(typed) => {
            ensure!(
                same_username(typed, username),
                "Not revoked: --confirm {} doesn't match @{username}.",
                typed.trim()
            );
            Ok(Confirmation::Confirmed)
        }
        None if interactive => Ok(Confirmation::Ask(format!(
            "Revoke {label}? Their membership, computers and agent grants stop working. Type @{} to confirm:",
            safe_text(username)
        ))),
        None => Err(needs_a_terminal(format!(
            "Revoking @{username} removes their membership, computers and agent grants. There is no terminal to ask in, so confirm with --confirm @{username}."
        ))),
    }
}

async fn revoke_member(api: &Api, member: &str, confirm: Option<&str>) -> Result<Reply> {
    let target = api.target(Kind::Person, member).await?;
    let asks = target.username.is_some() && confirm.is_none() && api.interactive;
    let label = if api.text() || asks {
        api.authority_label(&target).await
    } else {
        String::new()
    };
    let mut params = json!({"principal_id": target.id});
    if let Some(username) = &target.username {
        if let Confirmation::Ask(question) =
            revoke_confirmation(username, &label, confirm, api.interactive)?
        {
            let answer = ask(question).await?;
            ensure!(
                same_username(&answer, username),
                "Not revoked: that isn't @{username}."
            );
        }
        params["expected_username"] = json!(username);
    }
    let result = api.broker("enrollment.revoke", params, true).await?;
    Ok(api.say(
        result,
        vec![format!(
            "Revoked {label}. Their membership, computers and agent grants no longer work."
        )],
    ))
}

async fn read_secret(input: SecretInput) -> Result<Zeroizing<String>> {
    tokio::task::spawn_blocking(move || {
        let mut secret = if input.token_stdin {
            read_secret_line(std::io::stdin().lock())?
        } else if let Some(fd) = input.token_fd {
            ensure!(fd >= 0, "Secret file descriptor must be nonnegative");
            #[cfg(unix)]
            {
                read_secret_line(
                    std::fs::File::open(format!("/dev/fd/{fd}"))
                        .context("Could not read the supplied secret descriptor")?,
                )?
            }
            #[cfg(not(unix))]
            {
                return Err(anyhow!(
                    "Secret descriptors are unavailable on this platform; use --token-stdin"
                ));
            }
        } else {
            ensure!(
                std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
                "Enrollment requires a hidden terminal prompt, --token-stdin, or --token-fd"
            );
            eprintln!("Enrollment token (input hidden):");
            Zeroizing::new(console::Term::stderr().read_secure_line()?)
        };
        while secret.ends_with('\n') || secret.ends_with('\r') {
            secret.pop();
        }
        ensure!(
            !secret.is_empty() && secret.len() <= 8192,
            "Enrollment token must contain 1–8192 bytes"
        );
        Ok(secret)
    })
    .await
    .context("Enrollment token input failed")?
}

fn read_secret_line(mut source: impl Read) -> Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new(Vec::new());
    let mut byte = [0];
    while source.read(&mut byte)? != 0 {
        if byte[0] == b'\n' {
            break;
        }
        bytes.push(byte[0]);
        ensure!(bytes.len() <= 8192, "Enrollment token exceeds 8192 bytes");
    }
    Ok(Zeroizing::new(
        std::str::from_utf8(&bytes)
            .context("Enrollment token must be UTF-8")?
            .to_string(),
    ))
}

async fn teams(api: &Api, command: TeamCommand) -> Result<Reply> {
    Ok(match command {
        TeamCommand::List => {
            let snapshot = api.snapshot().await?;
            let mut teams = snapshot_field(&snapshot, "teams")?;
            let listed = teams.as_array().map_or(0, Vec::len);
            if let Some(list) = teams.as_array_mut() {
                output::teams_in_order(list);
            }
            let note =
                output::partial_list_note("teams", listed, snapshot["totals"]["teams"].as_u64());
            Reply::Show(
                teams,
                Box::new(
                    api.human(Directory::from_snapshot(&snapshot))
                        .with_view(output::View::Teams)
                        .with_notes(note),
                ),
            )
        }
        // The result names the team as the broker stored it, which `output` prints.
        TeamCommand::Create { name } => api.show(
            api.broker("team.create", json!({"name":name}), true)
                .await?,
        ),
        TeamCommand::Rename { team, name } => {
            let team = api.target(Kind::Team, &team).await?;
            let result = api
                .broker(
                    "team.rename",
                    json!({"team_id": team.id, "name": name}),
                    true,
                )
                .await?;
            let stored = result["display_name"]
                .as_str()
                .or_else(|| result["name"].as_str())
                .unwrap_or(&name)
                .to_owned();
            api.say(
                result,
                vec![format!(
                    "Renamed {} to {}.",
                    api.label(&team, "the team", "team ID"),
                    name_text(&stored)
                )],
            )
        }
        TeamCommand::Join { team } => join_team(api, &team).await?,
        TeamCommand::Delete { team, yes } => delete_team(api, &team, yes).await?,
    })
}

/// The snapshot's entry with `id` in its `key` list (`channels`, `teams`, `joinable_teams` …).
fn snapshot_item<'a>(snapshot: &'a Value, key: &str, id: &str) -> Option<&'a Value> {
    snapshot[key]
        .as_array()?
        .iter()
        .find(|item| item["id"].as_str() == Some(id))
}

/// The name a stored team or channel goes by, which `expected_name` sends so the broker refuses
/// a deletion of something renamed since it was chosen (OW-4): the snapshot's, else the
/// resolver's label, else nothing.
fn stored_name(snapshot: Option<&Value>, key: &str, target: &Target) -> Option<String> {
    snapshot
        .and_then(|snapshot| snapshot_item(snapshot, key, &target.id))
        .and_then(|item| item["name"].as_str())
        .or(target.label.as_deref())
        .map(|name| bare_label(name).trim_start_matches('#').to_owned())
        .filter(|name| !name.is_empty())
}

/// `teams delete TEAM` (OW-4): every channel of the team goes with it, `#general` included.
/// Asked first, as archiving is; the broker decides who may.
async fn delete_team(api: &Api, team: &str, yes: bool) -> Result<Reply> {
    let team = api.target(Kind::Team, team).await?;
    let snapshot = api.snapshot().await.ok();
    let expected = stored_name(snapshot.as_ref(), "teams", &team);
    // A team given by ID is named from the snapshot, when it names it.
    let label = match (&team.label, &expected) {
        (None, Some(name)) => api.with_id(name_text(name), "team ID", &team.id),
        _ => api.label(&team, "the team", "team ID"),
    };
    if let Consent::Ask(question) = yes_or_ask(
        yes,
        api.interactive,
        format!("Delete {label} for everyone? All its channels, #general among them, and their messages and files are removed from the workspace, and this can't be undone."),
        format!("Deleting {label} is permanent for everyone. There is no terminal to ask in, so add --yes."),
    )? {
        ask_yes(question, "Nothing was deleted.").await?;
    }
    let mut params = json!({"team_id": team.id});
    if let Some(name) = expected {
        params["expected_name"] = json!(name);
    }
    let result = api
        .broker("team.delete", params, true)
        .await
        .map_err(|error| server_cannot_yet(error, "delete teams"))?;
    let channels = result["channels"]
        .as_u64()
        .or_else(|| result["channels"].as_array().map(|list| list.len() as u64));
    let line = match channels {
        Some(1) => format!("Deleted {label} and its channel."),
        Some(count) => format!("Deleted {label} and its {count} channels."),
        None => format!("Deleted {label}."),
    };
    Ok(api.say(result, vec![line]))
}

/// What a person may join in an open workspace (OW-2): the snapshot's `joinable_teams` or
/// `joinable_channels`, matched as the resolver matches names. The resolver knows only what
/// the person is already in, so a join is looked up here; the broker checks the join itself.
fn joinable<'a>(snapshot: &'a Value, kind: Kind, text: &str) -> Result<&'a Value> {
    let key = match kind {
        Kind::Team => "joinable_teams",
        _ => "joinable_channels",
    };
    let shown = kind.shown(text);
    let Some(candidates) = snapshot[key].as_array() else {
        return Err(restated(
            match kind {
                Kind::Team => "Only an open workspace lets members join teams themselves. Ask the team's creator or the host to add you.",
                _ => "Only an open workspace lets members join channels themselves. Ask the channel's owner or the host to add you.",
            },
            None,
        ));
    };
    // Letter case, a `#` and the spacing between words aside, as an invitation is matched: a
    // team's `analysis-lab` is its "Analysis Lab".
    let fold = loose_key;
    let names = |item: &Value| {
        ["name", "display_name", "handle"]
            .iter()
            .filter_map(|field| item[*field].as_str())
            .map(fold)
            .collect::<Vec<_>>()
    };
    let team_named = |team_id: Option<&str>, wanted: &str| {
        let team = team_id.and_then(|id| {
            snapshot_item(snapshot, "teams", id)
                .or_else(|| snapshot_item(snapshot, "joinable_teams", id))
        });
        team.is_some_and(|team| names(team).contains(&fold(wanted)))
    };
    let matches: Vec<&Value> = match kind.literal_id(text) {
        Some(id) => candidates
            .iter()
            .filter(|item| item["id"].as_str() == Some(id))
            .collect(),
        None => {
            let (team, name) = match (kind, text.split_once('/')) {
                (Kind::Channel, Some((team, name))) => (Some(team), name),
                _ => (None, text),
            };
            candidates
                .iter()
                .filter(|item| names(item).contains(&fold(name)))
                .filter(|item| team.is_none_or(|team| team_named(item["team_id"].as_str(), team)))
                .collect()
        }
    };
    match matches.as_slice() {
        [only] => Ok(*only),
        [] => {
            let yours = match kind {
                Kind::Team => "teams",
                _ => "channels",
            };
            let already = snapshot[yours].as_array().is_some_and(|items| {
                items.iter().any(|item| match kind.literal_id(text) {
                    Some(id) => item["id"].as_str() == Some(id),
                    None => names(item).contains(&fold(text.rsplit('/').next().unwrap_or(text))),
                })
            });
            if already {
                Err(restated(format!("You're already in {shown}."), None))
            } else {
                Err(restated(
                    format!("No {} you can join is called {shown}.", kind.noun()),
                    Some("unknown_name"),
                ))
            }
        }
        several => {
            let mut lines = vec![format!("{shown} matches more than one {}:", kind.noun())];
            for item in several {
                let name = item["name"].as_str().unwrap_or_default();
                let team = item["team_id"]
                    .as_str()
                    .and_then(|id| snapshot_item(snapshot, "teams", id))
                    .and_then(|team| team["name"].as_str());
                lines.push(match team {
                    Some(team) => format!("  {} / {}", name_text(team), channel_text(name)),
                    None => format!("  {}", name_text(name)),
                });
            }
            lines.push("Name its team too, like analysis-lab/methods.".to_owned());
            Err(restated(lines.join("\n"), Some("ambiguous_name")))
        }
    }
}

/// `teams join TEAM` (OW-2): join a team, with its `#general`, in an open workspace.
async fn join_team(api: &Api, team: &str) -> Result<Reply> {
    let snapshot = api.snapshot().await?;
    let found = joinable(&snapshot, Kind::Team, team)?;
    let id = found["id"]
        .as_str()
        .and_then(|id| component(id).ok())
        .context("The workspace listed a team without its ID")?
        .to_owned();
    let label = found["display_name"]
        .as_str()
        .or_else(|| found["name"].as_str())
        .map_or_else(|| "the team".to_owned(), name_text);
    let result = api
        .broker("team.join", json!({"team_id": id}), true)
        .await
        .map_err(|error| server_cannot_yet(error, "let people join teams"))?;
    Ok(api.say(
        result,
        vec![api.with_id(format!("Joined {label} and its #general."), "team ID", &id)],
    ))
}

/// `channels join CHANNEL` (OW-2): join a channel of one of your teams, in an open workspace.
async fn join_channel(api: &Api, channel: &str) -> Result<Reply> {
    let snapshot = api.snapshot().await?;
    let found = joinable(&snapshot, Kind::Channel, channel)?;
    let id = found["id"]
        .as_str()
        .and_then(|id| component(id).ok())
        .context("The workspace listed a channel without its ID")?
        .to_owned();
    let mut label = channel_text(found["name"].as_str().unwrap_or_default());
    if let Some(team) = found["team_id"]
        .as_str()
        .and_then(|team| snapshot_item(&snapshot, "teams", team))
        .and_then(|team| team["name"].as_str())
    {
        label = format!("{label} in {}", name_text(team));
    }
    let result = api
        .broker("channel.join", json!({"channel_id": id}), true)
        .await
        .map_err(|error| server_cannot_yet(error, "let people join channels"))?;
    Ok(api.say(
        result,
        vec![api.with_id(format!("Joined {label}."), "channel ID", &id)],
    ))
}

/// `channels delete CHANNEL` (OW-4): the channel goes for everyone, with its messages and
/// files. A team's `#general` goes only with its team, which is said here with the command that
/// deletes the team; the broker refuses it either way.
async fn delete_channel(api: &Api, channel: &str, yes: bool) -> Result<Reply> {
    let channel = api.target(Kind::Channel, channel).await?;
    let snapshot = api.snapshot().await.ok();
    let expected = stored_name(snapshot.as_ref(), "channels", &channel);
    // A channel given by ID is named from the snapshot, when it names it.
    let label = match (&channel.label, &expected) {
        (None, Some(name)) => api.with_id(channel_text(name), "channel ID", &channel.id),
        _ => api.label(&channel, "the channel", "channel ID"),
    };
    let team_of_general = snapshot.as_ref().and_then(|snapshot| {
        snapshot["teams"]
            .as_array()?
            .iter()
            .find(|team| team["general_channel_id"].as_str() == Some(channel.id.as_str()))
    });
    if let Some(team) = team_of_general {
        let team = team["name"].as_str().unwrap_or("its team");
        return Err(restated(
            format!(
                "{label} belongs to its team. Delete the team instead: biorouter crew teams delete {}",
                safe_text(&shell_word(team))
            ),
            None,
        ));
    }
    if let Consent::Ask(question) = yes_or_ask(
        yes,
        api.interactive,
        format!("Delete {label} for everyone? Its messages and files are removed from the workspace, and this can't be undone."),
        format!("Deleting {label} is permanent for everyone. There is no terminal to ask in, so add --yes."),
    )? {
        ask_yes(question, "Nothing was deleted.").await?;
    }
    let mut params = json!({"channel_id": channel.id});
    if let Some(name) = expected {
        params["expected_name"] = json!(name);
    }
    let result = api
        .broker("channel.delete", params, true)
        .await
        .map_err(|error| server_cannot_yet(error, "delete channels"))?;
    Ok(api.say(result, vec![format!("Deleted {label} for everyone.")]))
}

/// `channels list [--team T]`: the person's channels in a reader's order, with their unread
/// counts, and a note when the snapshot left some out.
async fn list_channels(api: &Api, team: Option<&str>) -> Result<Reply> {
    let snapshot = api.snapshot().await?;
    let mut channels = snapshot_field(&snapshot, "channels")?;
    if let Some(team) = team {
        let team = api.target(Kind::Team, team).await?;
        channels = json!(channels
            .as_array()
            .context("Invalid channel list")?
            .iter()
            .filter(|item| item["team_id"].as_str() == Some(team.id.as_str()))
            .collect::<Vec<_>>());
    }
    let mut channels = with_unread(channels, &snapshot);
    if let Some(list) = channels.as_array_mut() {
        output::channels_in_order(
            list,
            snapshot["teams"].as_array().map_or(&[], Vec::as_slice),
        );
    }
    // A partial snapshot lists some of the person's channels (wave 1's bounded
    // snapshot): say so, rather than let the list read as all of them.
    let listed = snapshot["channels"].as_array().map_or(0, Vec::len);
    let note =
        output::partial_list_note("channels", listed, snapshot["totals"]["channels"].as_u64());
    Ok(Reply::Show(
        channels,
        Box::new(
            api.human(Directory::from_snapshot(&snapshot))
                .with_view(output::View::Channels)
                .with_notes(note),
        ),
    ))
}

async fn channels(api: &Api, command: ChannelCommand) -> Result<Reply> {
    Ok(match command {
        ChannelCommand::List { team } => list_channels(api, team.as_deref()).await?,
        ChannelCommand::Create {
            name,
            team,
            classification,
        } => {
            let team = api.target(Kind::Team, &team).await?;
            let result = api
                .broker(
                    "channel.create",
                    json!({"name":name,"team_id":team.id,"classification":classification.as_str()}),
                    true,
                )
                .await?;
            let stored = result["name"].as_str().unwrap_or(&name).to_owned();
            let mut line = api.with_id(
                format!(
                    "Created {} in {}.",
                    channel_text(&stored),
                    api.label(&team, "the team", "team ID")
                ),
                "channel ID",
                result["id"].as_str().unwrap_or_default(),
            );
            if stored != name.trim().trim_start_matches('#') {
                line.push_str(&format!(
                    " Channel names are lowercase with dashes, so “{}” was saved as {}.",
                    safe_text(name.trim()),
                    channel_text(&stored)
                ));
            }
            api.say(result, vec![line])
        }
        ChannelCommand::Archive { channel, yes } => {
            let channel = api.target(Kind::Channel, &channel).await?;
            let label = api.label(&channel, "the channel", "channel ID");
            // The broker has no way back: archiving closes the channel to posts for everyone.
            if let Consent::Ask(question) = yes_or_ask(
                yes,
                api.interactive,
                format!("Archive {label} for everyone? Nobody can post in it after this, and it can't be undone."),
                format!("Archiving {label} is permanent for everyone. There is no terminal to ask in, so add --yes."),
            )? {
                ask_yes(question, "Nothing was archived.").await?;
            }
            let result = api
                .broker("channel.archive", json!({"channel_id":channel.id}), true)
                .await?;
            let archived = result["name"].as_str().map_or_else(
                || api.label(&channel, "the channel", "channel ID"),
                channel_text,
            );
            api.say(result, vec![format!("Archived {archived}.")])
        }
        ChannelCommand::MarkRead { channel, cursor } => mark_read(api, &channel, cursor).await?,
        ChannelCommand::Join { channel } => join_channel(api, &channel).await?,
        ChannelCommand::Delete { channel, yes } => delete_channel(api, &channel, yes).await?,
        ChannelCommand::Rename { channel, name } => {
            let channel = api.target(Kind::Channel, &channel).await?;
            let result = api
                .broker(
                    "channel.rename",
                    json!({"channel_id":channel.id,"name":name}),
                    true,
                )
                .await?;
            let stored = result["name"].as_str().unwrap_or(&name).to_owned();
            api.say(
                result,
                vec![format!(
                    "Renamed {} to {}.",
                    api.label(&channel, "the channel", "channel ID"),
                    channel_text(&stored)
                )],
            )
        }
    })
}

/// `channels mark-read CHANNEL [CURSOR]`: up to `cursor`, or to the newest message.
async fn mark_read(api: &Api, channel: &str, cursor: Option<String>) -> Result<Reply> {
    let channel = api.your_channel(channel).await?;
    let label = api.label(&channel, "the channel", "channel ID");
    let cursor = match cursor {
        Some(cursor) => cursor,
        None => {
            let newest = api
                .broker(
                    "messages.history",
                    json!({"channel_id":channel.id,"latest":true,"limit":1}),
                    false,
                )
                .await?;
            match newest["cursor"].as_str() {
                Some(cursor) => cursor.to_owned(),
                None => {
                    return Ok(api.say(
                        json!({"channel_id":channel.id,"sequence":null}),
                        vec![format!("{label} has no messages to mark as read.")],
                    ))
                }
            }
        }
    };
    let result = api
        .broker(
            "channel.read",
            json!({"channel_id":channel.id,"sequence":cursor}),
            true,
        )
        .await?;
    Ok(api.say(result, vec![format!("Marked {label} as read.")]))
}

async fn invitations(api: &Api, command: InvitationCommand) -> Result<Reply> {
    Ok(match command {
        InvitationCommand::List => {
            let snapshot = api.snapshot().await?;
            let invitations = snapshot_field(&snapshot, "invitations")?;
            // CLIDOCS-F12: each list says its own empty sentence, never "No items.".
            Reply::Show(
                invitations,
                Box::new(
                    api.human(Directory::from_snapshot(&snapshot))
                        .with_view(output::View::Invitations),
                ),
            )
        }
        InvitationCommand::Create {
            person,
            team,
            channel,
        } => {
            let (kind, target_kind, target_text) = match (team, channel) {
                (Some(team), None) => ("team", Kind::Team, team),
                (None, Some(channel)) => ("channel", Kind::Channel, channel),
                _ => bail!("Choose exactly one --team or --channel"),
            };
            let targets = api
                .resolve(&[(Kind::Person, &person), (target_kind, &target_text)])
                .await?;
            let (who, target) = (&targets[0], &targets[1]);
            let mut params = json!({"kind":kind,"target_id":target.id,"principal_id":who.id});
            if let Some(username) = &who.username {
                params["expected_username"] = json!(username);
            }
            let result = api.broker("invitation.create", params, true).await?;
            let what = if kind == "team" {
                "team ID"
            } else {
                "channel ID"
            };
            let line = if api.text() {
                format!(
                    "Invited {} to {}. They accept with biorouter crew invites accept.",
                    api.authority_label(who).await,
                    api.label(target, &format!("the {kind}"), what)
                )
            } else {
                String::new()
            };
            api.say(result, vec![line])
        }
        InvitationCommand::Accept { invitation } => {
            accept_invitation(api, invitation.as_deref()).await?
        }
    })
}

/// `invites accept [NAME|ID]`. With no argument the only pending invitation is accepted; a name
/// picks the one for that team or channel among the caller's own invitations.
async fn accept_invitation(api: &Api, selector: Option<&str>) -> Result<Reply> {
    let selector = selector.map(str::trim).filter(|text| !text.is_empty());
    let (id, label) = match selector {
        Some(text) if uuid_shaped(text) => (component(text)?.to_owned(), None),
        _ => {
            let snapshot = api.snapshot().await?;
            let pending = pending_invitations(&snapshot, now());
            let chosen = choose_invitation(&pending, selector)?;
            let id = chosen["id"]
                .as_str()
                .context("The daemon listed an invitation without its ID")?;
            (component(id)?.to_owned(), Some(invitation_label(chosen)))
        }
    };
    let result = api
        .broker("invitation.accept", json!({"invitation_id":id}), true)
        .await?;
    let line = match label {
        Some(label) => api.with_id(format!("Joined {label}."), "invitation ID", &id),
        None => "Invitation accepted.".to_owned(),
    };
    Ok(api.say(result, vec![line]))
}

/// The caller's own invitations that have not expired.
fn pending_invitations(snapshot: &Value, now: i64) -> Vec<&Value> {
    let actor = snapshot["actor"]["id"].as_str();
    snapshot["invitations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|invitation| actor.is_some() && invitation["principal_id"].as_str() == actor)
        .filter(|invitation| {
            invitation["expired"].as_bool() != Some(true)
                && invitation["expires_at"]
                    .as_i64()
                    .is_none_or(|expires| expires > now)
        })
        .collect()
}

/// "Analysis Lab", or "#methods in Analysis Lab".
fn invitation_label(invitation: &Value) -> String {
    let target = invitation["target_name"]
        .as_str()
        .filter(|name| !name.is_empty());
    let team = invitation["team_name"]
        .as_str()
        .filter(|name| !name.is_empty());
    match (invitation["kind"].as_str(), target, team) {
        (Some("channel"), Some(channel), Some(team)) => {
            format!("{} in {}", channel_text(channel), name_text(team))
        }
        (Some("channel"), Some(channel), None) => channel_text(channel),
        (Some("channel"), None, _) => "a channel".to_owned(),
        (_, Some(team), _) => name_text(team),
        (_, None, _) => "a team".to_owned(),
    }
}

/// How to accept one invitation: `biorouter crew invites accept analysis-lab` (or
/// `analysis-lab/methods`). A workspace too old to name its invitations names nothing, and its
/// ID is a machine ID, so the person is pointed at `--show-ids` instead.
fn invitation_selector(invitation: &Value) -> String {
    let target = invitation["target_name"].as_str().map(loose_key);
    let team = invitation["team_name"].as_str().map(loose_key);
    match (invitation["kind"].as_str(), target, team) {
        (Some("channel"), Some(channel), Some(team)) => {
            format!("biorouter crew invites accept {team}/{channel}")
        }
        (_, Some(target), _) => format!("biorouter crew invites accept {target}"),
        _ => "its ID is in biorouter crew invites list --show-ids".to_owned(),
    }
}

/// A forgiving comparison key for the names on the caller's own invitations: lower case, a
/// leading `#` dropped, and every run of spaces or punctuation one `-`. It only chooses among
/// invitations already addressed to the caller; the broker authorizes the acceptance.
fn loose_key(text: &str) -> String {
    let lowered = text.trim().trim_start_matches('#').to_lowercase();
    let mut key = String::with_capacity(lowered.len());
    let mut gap = false;
    for c in lowered.chars() {
        if c.is_alphanumeric() {
            if gap && !key.is_empty() {
                key.push('-');
            }
            gap = false;
            key.push(c);
        } else {
            gap = true;
        }
    }
    key
}

fn invitation_matches(invitation: &Value, text: &str) -> bool {
    let target = invitation["target_name"].as_str().map(loose_key);
    let team = invitation["team_name"].as_str().map(loose_key);
    if invitation["id"].as_str() == Some(text) {
        return true;
    }
    match (invitation["kind"].as_str(), text.split_once('/')) {
        (Some("channel"), Some((team_part, channel_part))) => {
            team.as_deref() == Some(loose_key(team_part).as_str())
                && target.as_deref() == Some(loose_key(channel_part).as_str())
        }
        (_, Some(_)) => false,
        (_, None) => target.as_deref() == Some(loose_key(text).as_str()),
    }
}

fn choose_invitation<'a>(pending: &[&'a Value], selector: Option<&str>) -> Result<&'a Value> {
    let (matches, named): (Vec<&Value>, Option<&str>) = match selector {
        None => (pending.to_vec(), None),
        Some(text) => (
            pending
                .iter()
                .copied()
                .filter(|invitation| invitation_matches(invitation, text))
                .collect(),
            Some(text),
        ),
    };
    match (matches.as_slice(), named) {
        ([one], _) => Ok(*one),
        ([], None) => bail!("You have no pending invitations."),
        ([], Some(text)) => bail!("You have no pending invitation to “{text}”. Run biorouter crew invites list to see yours."),
        (many, _) => {
            let mut lines = vec![match named {
                None => format!(
                    "You have {} invitations. Name the one to accept:",
                    many.len()
                ),
                Some(text) => format!("“{text}” matches more than one of your invitations:"),
            }];
            lines.extend(many.iter().map(|invitation| {
                format!(
                    "  {} — {}",
                    invitation_label(invitation),
                    invitation_selector(invitation)
                )
            }));
            bail!("{}", lines.join("\n"))
        }
    }
}

/// `profile show|set`: your own name in the workspace, and the computers you enrolled.
async fn profile(api: &Api, command: ProfileCommand) -> Result<Reply> {
    Ok(match command {
        ProfileCommand::Show => {
            let snapshot = api.snapshot().await?;
            let actor = snapshot_field(&snapshot, "actor")?;
            api.show_with(actor, Directory::from_snapshot(&snapshot))
        }
        ProfileCommand::Set { nickname, avatar } => api.show(
            api.broker(
                "profile.update",
                json!({"nickname":nickname,"avatar":avatar}),
                true,
            )
            .await?,
        ),
        ProfileCommand::Devices { acknowledge } => profile_devices(api, acknowledge).await?,
        ProfileCommand::RevokeDevice {
            fingerprint,
            this_device,
            yes,
        } => revoke_device(api, &fingerprint, this_device, yes).await?,
    })
}

async fn ownership(api: &Api, command: OwnershipCommand) -> Result<Reply> {
    Ok(match command {
        OwnershipCommand::Offer { channel, successor } => {
            let targets = api
                .resolve(&[(Kind::Channel, &channel), (Kind::Person, &successor)])
                .await?;
            let (channel, who) = (&targets[0], &targets[1]);
            let mut params = json!({"channel_id":channel.id,"successor_id":who.id});
            if let Some(username) = &who.username {
                params["expected_username"] = json!(username);
            }
            let result = api.broker("channel.transfer", params, true).await?;
            let line = if api.text() {
                format!(
                    "Offered {} to {}. When they accept, they own it and you leave the channel.",
                    api.label(channel, "the channel", "channel ID"),
                    api.authority_label(who).await
                )
            } else {
                String::new()
            };
            api.say(result, vec![line])
        }
        OwnershipCommand::Accept { channel } => {
            let channel = api.target(Kind::Channel, &channel).await?;
            let result = api
                .broker("transfer.accept", json!({"channel_id":channel.id}), true)
                .await?;
            api.say(
                result,
                vec![format!(
                    "You now own {}.",
                    api.label(&channel, "the channel", "channel ID")
                )],
            )
        }
    })
}

/// A channel selector confined to `team` when both are given by name: `methods` with `--team
/// Lab` is `Lab/methods`, so a same-named channel of another team is never chosen. A qualified
/// selector, or either one given as an ID, is kept as it is (the broker refuses a channel
/// outside the team anyway).
fn channel_in_team(team: Option<&str>, channel: &str) -> String {
    match team.map(str::trim) {
        Some(team)
            if !team.is_empty()
                && !team.contains('/')
                && !channel.contains('/')
                && Kind::Team.literal_id(team).is_none()
                && Kind::Channel.literal_id(channel).is_none() =>
        {
            format!("{team}/{}", channel.trim())
        }
        _ => channel.to_owned(),
    }
}

/// `#general`, `#general and #methods`, `#a, #b and #c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `members` alone lists the people in the workspace, the host and you first; `members add`
/// adds one of them to a team or to channels ([`add_member`]).
async fn members(api: &Api, args: MembersArgs) -> Result<Reply> {
    Ok(match args.command {
        None => {
            let snapshot = api.snapshot().await?;
            let mut people = with_roles(snapshot_field(&snapshot, "principals")?, &snapshot);
            if let Some(list) = people.as_array_mut() {
                let host = snapshot_host_id(&snapshot);
                output::people_in_order(list, host.as_deref(), snapshot["actor"]["id"].as_str());
            }
            api.show_with(people, Directory::from_snapshot(&snapshot))
        }
        Some(MembersCommand::Add {
            person,
            team,
            channels,
        }) => add_member(api, &person, team.as_deref(), &channels).await?,
    })
}

/// `members add @bob --team T [--channel C …]` and `members add @bob --channel C …`: direct add
/// (`team.add_member` and `channel.add_member`, the broker's `direct_add_v1`). The person
/// already joined the workspace, so nothing waits for them to accept; the broker checks that
/// the caller may add people there (owns the team or channel, hosts the workspace, or is in it
/// when the workspace is open), and that `@bob` is still the member who was named.
async fn add_member(
    api: &Api,
    person: &str,
    team: Option<&str>,
    channels: &[String],
) -> Result<Reply> {
    ensure!(
        team.is_some() || !channels.is_empty(),
        "Choose where to add them: --team for a team, or --channel for a channel."
    );
    let mut selectors = vec![(Kind::Person, person.to_owned())];
    if let Some(team) = team {
        selectors.push((Kind::Team, team.to_owned()));
    }
    selectors.extend(
        channels
            .iter()
            .map(|channel| (Kind::Channel, channel_in_team(team, channel))),
    );
    let borrowed: Vec<(Kind, &str)> = selectors
        .iter()
        .map(|(kind, text)| (*kind, text.as_str()))
        .collect();
    let targets = api.resolve(&borrowed).await?;
    let (who, places) = targets
        .split_first()
        .context("A name was left unresolved")?;
    let username = member_username(api, who).await?;
    if team.is_none() {
        // One channel.add_member per channel cannot be taken back, so what the person's own
        // view already shows would be refused stops the command before the first one.
        if let Ok(snapshot) = api.snapshot().await {
            let problems = channel_add_problems(&snapshot, &who.id, &username, places);
            if !problems.is_empty() {
                return Err(restated(
                    format!("{}\nNothing was added.", problems.join("\n")),
                    Some("crew_request_refused"),
                ));
            }
        }
    }
    let (result, added) = match team {
        Some(_) => {
            let (team, channels) = places.split_first().context("A name was left unresolved")?;
            add_to_team(api, who, &username, team, channels).await?
        }
        None => add_to_channels(api, who, &username, places).await?,
    };
    let lines = if api.text() {
        let team = team.and_then(|_| places.first());
        added_lines(api, who, &username, team, &added, places).await
    } else {
        Vec::new()
    };
    Ok(api.say(result, lines))
}

/// The username a direct add confirms. An ID given as it is was never looked up, so it is read
/// from the workspace, never guessed.
async fn member_username(api: &Api, who: &Target) -> Result<String> {
    if let Some(username) = &who.username {
        return Ok(username.clone());
    }
    let snapshot = api.snapshot().await?;
    snapshot["principals"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|principal| principal["id"].as_str() == Some(who.id.as_str()))
        .and_then(|principal| principal["username"].as_str())
        .map(str::to_owned)
        .context("Name the person as @username; that ID isn't a member of this workspace.")
}

/// A broker that predates direct add answers `unsupported`; say so, and point at invitations.
fn direct_add_unsupported(error: anyhow::Error, username: &str) -> anyhow::Error {
    if error_code(&error).as_deref() == Some("unsupported")
        || format!("{error:#}").contains("unsupported: operation is not supported")
    {
        error.context(format!(
            "This workspace's server can't add people directly yet. Invite them instead: biorouter crew invites create @{} --team <team>",
            safe_text(username)
        ))
    } else {
        error
    }
}

/// `team.add_member`: the broker's answer and the channels Bob was newly added to.
async fn add_to_team(
    api: &Api,
    who: &Target,
    username: &str,
    team: &Target,
    channels: &[Target],
) -> Result<(Value, Vec<String>)> {
    let channel_ids: Vec<&str> = channels.iter().map(|c| c.id.as_str()).collect();
    let result = api
        .broker(
            "team.add_member",
            json!({
                "team_id": team.id,
                "principal_id": who.id,
                "expected_username": username,
                "channel_ids": channel_ids,
            }),
            true,
        )
        .await
        .map_err(|error| direct_add_unsupported(error, username))?;
    let added = result["added_channels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    Ok((result, added))
}

/// One `channel.add_member` per channel, each with its own idempotency key.
async fn add_to_channels(
    api: &Api,
    who: &Target,
    username: &str,
    channels: &[Target],
) -> Result<(Value, Vec<String>)> {
    let mut results = Vec::new();
    let mut added = Vec::new();
    for (step, channel) in channels.iter().enumerate() {
        let answer = api
            .broker_step(
                "channel.add_member",
                json!({
                    "channel_id": channel.id,
                    "principal_id": who.id,
                    "expected_username": username,
                }),
                step,
            )
            .await
            .map_err(|error| direct_add_unsupported(error, username));
        let result = match answer {
            Ok(result) => result,
            // Say what already changed. Whether a retry with --request-id is offered is the
            // failure path's to decide: only for an outcome that is uncertain, never for a
            // refusal, which the same command would meet again.
            Err(error) if !added.is_empty() => {
                let done: Vec<String> = channels
                    .iter()
                    .filter(|target| added.contains(&target.id))
                    .map(|target| api.label(target, "a channel", "channel ID"))
                    .collect();
                return Err(error.context(format!(
                    "Added @{} to {}, then stopped at {}",
                    safe_text(username),
                    and_list(&done),
                    api.label(channel, "the next channel", "channel ID")
                )));
            }
            Err(error) => return Err(error),
        };
        if result["already_member"].as_bool() == Some(false) {
            added.push(channel.id.clone());
        }
        results.push(result);
    }
    Ok((Value::Array(results), added))
}

/// What the person's snapshot already shows the broker would refuse for `channel.add_member`
/// (CLI-11): in a managed workspace a channel they neither own nor host, then an archived one,
/// or one whose team the person being added is not in. In an open workspace any member of the
/// channel may add people to it (OW-2, C21), so ownership is not asked there. A channel the
/// snapshot does not list (a host adding to a channel they are not in) is left to the broker,
/// which authorizes every add either way.
fn channel_add_problems(
    snapshot: &Value,
    principal_id: &str,
    username: &str,
    channels: &[Target],
) -> Vec<String> {
    let actor = snapshot["actor"]["id"].as_str();
    let host = matches!(
        host_standing(snapshot, None),
        HostStanding::HostElsewhereToo { .. } | HostStanding::OnlyHostComputer { .. }
    );
    let open = snapshot["workspace"]["governance"].as_str() == Some("open");
    let listed = |key: &str, id: &str| {
        snapshot[key]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["id"].as_str() == Some(id))
            .cloned()
    };
    let mut problems = Vec::new();
    for target in channels {
        let Some(channel) = listed("channels", &target.id) else {
            continue;
        };
        let name = channel["name"]
            .as_str()
            .map_or_else(|| "this channel".to_owned(), channel_text);
        if channel["archived"].as_bool() == Some(true) {
            problems.push(format!("{name} is archived, so no one can be added to it."));
        } else if !host
            && !open
            && channel["owner_id"].as_str().is_some()
            && channel["owner_id"].as_str() != actor
        {
            problems.push(format!(
                "You don't own {name}. Only its owner or the workspace host can add people to it."
            ));
        } else if let Some(members) = channel["team_id"]
            .as_str()
            .and_then(|team| listed("teams", team))
            .and_then(|team| team["members"].as_array().cloned())
        {
            if !members
                .iter()
                .any(|member| member.as_str() == Some(principal_id))
            {
                problems.push(format!(
                    "@{} isn't in the team {name} belongs to yet. Add them to the team first.",
                    safe_text(username)
                ));
            }
        }
    }
    problems
}

/// What a direct add changed (M11), naming the person as every decision about a person does,
/// `"Carol Nguyen" (@crew_carol)`, and the places so they cannot be mistaken:
///
/// - into a team: `Added "Dan Ro" (@dan) to Analysis Lab. They can now see #general.`;
/// - into channels: `Added "Dan Ro" (@dan) to #methods.`, with the team in front of a channel
///   whose name another of the person's teams also has: `Chen Lab / #general`, since every team
///   has a `#general`.
///
/// Or that nothing needed adding.
async fn added_lines(
    api: &Api,
    who: &Target,
    username: &str,
    team: Option<&Target>,
    added: &[String],
    places: &[Target],
) -> Vec<String> {
    let names = api.names().await;
    let person = {
        let label = output::authority_label(&names, &who.id, api.show_ids);
        if label.starts_with("Unknown member") {
            api.with_id(format!("@{}", safe_text(username)), "ID", &who.id)
        } else {
            label
        }
    };
    if added.is_empty() {
        return vec![format!("{person} is already in everything you chose.")];
    }
    let place = |id: &String, across_teams: bool| {
        let known = if across_teams {
            output::channel_across_teams(&names, id)
        } else {
            Some(names.channel_label(id)).filter(|label| label.starts_with('#'))
        };
        known.unwrap_or_else(|| {
            places
                .iter()
                .find(|target| target.id == *id)
                .and_then(|target| target.label.as_deref())
                .map_or_else(|| "a channel".to_owned(), name_text)
        })
    };
    match team {
        // The channels a team add gave are all that team's, so it names them once.
        Some(team) => {
            let seen: Vec<String> = added.iter().map(|id| place(id, false)).collect();
            vec![format!(
                "Added {person} to {}. They can now see {}.",
                api.label(team, "the team", "team ID"),
                and_list(&seen)
            )]
        }
        None => {
            let seen: Vec<String> = added.iter().map(|id| place(id, true)).collect();
            vec![format!("Added {person} to {}.", and_list(&seen))]
        }
    }
}

async fn remove_member(
    api: &Api,
    channel: &str,
    member: &str,
    former: bool,
    yes: bool,
) -> Result<Reply> {
    let kind = if former {
        Kind::FormerPerson
    } else {
        Kind::Person
    };
    let targets = api
        .resolve(&[(Kind::Channel, channel), (kind, member)])
        .await?;
    let (channel, who) = (&targets[0], &targets[1]);
    let place = api.label(channel, "the channel", "channel ID");
    let handle = who.username.as_deref().map_or_else(
        || "this member".to_owned(),
        |username| format!("@{}", safe_text(username)),
    );
    let question = if !yes && api.interactive {
        format!(
            "Remove {} from {place}? They lose access to its messages and files.",
            api.authority_label(who).await
        )
    } else {
        String::new()
    };
    if let Consent::Ask(question) = yes_or_ask(
        yes,
        api.interactive,
        question,
        format!("Removing {handle} from {place} needs a yes. There is no terminal to ask in, so add --yes."),
    )? {
        ask_yes(question, "Nothing was changed.").await?;
    }
    let mut params = json!({"channel_id":channel.id,"principal_id":who.id});
    if let Some(username) = &who.username {
        params["expected_username"] = json!(username);
    }
    let result = api.broker("membership.revoke", params, true).await?;
    let line = if api.text() {
        format!(
            "Removed {} from {}.",
            api.authority_label(who).await,
            api.label(channel, "the channel", "channel ID")
        )
    } else {
        String::new()
    };
    Ok(api.say(result, vec![line]))
}

fn history_params(channel_id: &str, args: &HistoryArgs) -> Value {
    let mut params = json!({"channel_id":channel_id,"limit":args.limit,"latest":args.latest});
    if let Some(before) = &args.before {
        params["before"] = json!(before);
    }
    if let Some(after) = &args.after {
        params["after"] = json!(after);
    }
    params
}

fn text_input(input: TextInput) -> Result<String> {
    match (input.text, input.input) {
        (Some(text), None) => Ok(text),
        (None, Some(path)) => read_input(&path),
        _ => Err(anyhow!("Choose exactly one --text or --input")),
    }
}

/// The code of a message refused here for its size, before anything was sent.
const MESSAGE_TOO_LONG_CODE: &str = "crew_message_too_long";

/// A message the workspace would refuse for its size is refused here first (MSG2-N7), as a
/// usage error: the broker takes at most 64 KB of text, and at most twice that once
/// JSON-escaped (`message.post` in `broker.rs`).
fn check_message_size(body: &str) -> Result<()> {
    const MAX: usize = biorouter::crew::source_line::MAX_POSTED_BYTES;
    let escaped = serde_json::to_string(body)?.len().saturating_sub(2);
    if body.len() > MAX || escaped > 2 * MAX {
        return Err(usage(output::MESSAGE_TOO_LONG, MESSAGE_TOO_LONG_CODE));
    }
    Ok(())
}

async fn send_message(api: &Api, args: SendArgs) -> Result<Reply> {
    let body = if args.text.is_none() && args.input.is_none() {
        ensure!(
            !args.attachments.is_empty() || !args.references.is_empty(),
            "Choose --text, --input, --attachment, or --reference"
        );
        String::new()
    } else {
        text_input(TextInput {
            text: args.text,
            input: args.input,
        })?
    };
    check_message_size(&body)?;
    let channel = api.your_channel(&args.channel).await?;
    let result = api
        .broker(
            "message.post",
            json!({"channel_id":channel.id,"body":body,"attachments":args.attachments,"references":args.references}),
            true,
        )
        .await?;
    let line = api.with_id(
        format!(
            "Posted to {}.",
            api.label(&channel, "the channel", "channel ID")
        ),
        "message ID",
        result["id"].as_str().unwrap_or_default(),
    );
    Ok(api.say(result, vec![line]))
}

async fn watch(api: &Api, args: WatchArgs) -> Result<Reply> {
    let channel = api.your_channel(&args.channel).await?;
    let start = watch_start(api, &channel.id, &args).await?;
    let path = api.path("/observe").await?;
    let watched = api.label(&channel, "the channel", "channel ID");
    tokio::select! {
        ended = follow(api, &path, &channel.id, start, &watched) => match ended? {},
        signal = tokio::signal::ctrl_c() => { signal?; Ok(Reply::Streamed) }
    }
}

/// Print what comes to a channel until an error ends the watch. Each observation goes on where
/// the one before it stopped.
async fn follow(
    api: &Api,
    path: &str,
    channel_id: &str,
    (mut cursor, mut initial): (Option<String>, Initial),
    watched: &str,
) -> Result<std::convert::Infallible> {
    let state = std::sync::Mutex::new(WatchState::default());
    let mut tries = 0;
    loop {
        let request = ObserveRequest {
            channel_id: Some(channel_id.to_owned()),
            after: cursor.clone(),
            initial: match &initial {
                Initial::Latest => Initial::Latest,
                Initial::All => Initial::All,
            },
        };
        let began = std::time::Instant::now();
        let ended = api
            .client
            .observe(path, &request, |event| {
                watch_event(api, &state, watched, event)
            })
            .await;
        let printed = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .printed
            .take();
        if let Some(last) = printed {
            // A channel that was empty has no cursor, and all that is in it by now is new.
            cursor = last;
            initial = Initial::All;
        }
        if ended.is_ok() || began.elapsed() > WATCH_STANDS {
            tries = 0;
        }
        match ended {
            Ok(next) => cursor = next,
            Err(error) => wait_to_watch(api, watched, error, &mut tries).await?,
        }
    }
}

/// After `error` ended an observation: wait until another can go on, or end the watch. A
/// connection that dropped ends the observation, not the watch, for as long as Crew connects it
/// again by itself. Says so on standard error, so what a script reads stays the messages.
async fn wait_to_watch(
    api: &Api,
    watched: &str,
    error: anyhow::Error,
    tries: &mut usize,
) -> Result<()> {
    let stopped = error.downcast_ref::<WatchStopped>();
    // Any other code is a refusal for good.
    let Some(stopped) = stopped.filter(|stopped| stopped.code == OBSERVATION_REFUSED) else {
        return Err(error);
    };
    let mut lost = false;
    loop {
        let connection = api.connection().await?;
        match connection["link"]["state"].as_str() {
            Some("connected") if lost => {
                *tries = 0;
                api.note("Connected again.");
                return Ok(());
            }
            // It came back before this looked, or it is silent and not yet counted as down.
            Some("connected") if *tries < WATCH_TRIES => {
                *tries += 1;
                tokio::time::sleep(api.poll).await;
                return Ok(());
            }
            // An older daemon does not say how it stands.
            Some("connected") | None => return Err(error),
            Some("reconnecting" | "retrying") => {
                if !lost {
                    api.note("Connection lost. Waiting for Crew to reconnect.");
                }
                lost = true;
            }
            Some(_) => {
                return Err(WatchStopped {
                    message: format!(
                        "Stopped watching {watched}: {}",
                        api.down_sentence(&connection)
                    ),
                    code: stopped.code.clone(),
                    clear: stopped.clear,
                }
                .into())
            }
        }
        tokio::time::sleep(api.poll).await;
    }
}

/// Where `crew watch` starts (CLI-6): the channel's newest page, as the desktop's channel
/// view does; with `--new-only`, after the newest message, so only new posts print; with
/// `--from-start`, the oldest message; with `--after`, that cursor. It used to replay the whole
/// channel from its oldest message before following it.
async fn watch_start(
    api: &Api,
    channel_id: &str,
    args: &WatchArgs,
) -> Result<(Option<String>, Initial)> {
    if let Some(after) = &args.after {
        return Ok((Some(after.clone()), Initial::All));
    }
    if args.from_start {
        return Ok((None, Initial::All));
    }
    if !args.new_only {
        return Ok((None, Initial::Latest));
    }
    let newest = api
        .broker(
            "messages.history",
            json!({"channel_id": channel_id, "latest": true, "limit": 1}),
            false,
        )
        .await?;
    // An empty channel has no cursor: everything posted to it from now on is new.
    Ok((newest["cursor"].as_str().map(str::to_owned), Initial::All))
}

/// The daemon's code for an observation that ended without a reason of its own, as it does when
/// the connection drops.
const OBSERVATION_REFUSED: &str = "observation_refused";
/// How many times in a row a watch that was refused on a connection that reads connected asks
/// again. With [`JOIN_POLL`] between them that is longer than a silent connection takes to read
/// as down.
const WATCH_TRIES: usize = 3;
/// An observation that went on for this long was not refused at its start, so the tries before
/// it no longer count.
const WATCH_STANDS: Duration = Duration::from_secs(60);

/// What `crew watch` carries from frame to frame: the names the last state frame gave, and the
/// attachments already looked up. `printed` is where the next observation goes on: the cursor
/// after what this one printed, `Some(None)` for a channel without messages.
#[derive(Default)]
struct WatchState {
    names: Directory,
    attachments: AttachmentNames,
    printed: Option<Option<String>>,
}

async fn watch_event(
    api: &Api,
    state: &std::sync::Mutex<WatchState>,
    watched: &str,
    event: ObserveEvent,
) -> Result<std::ops::ControlFlow<Option<String>>> {
    let locked = || {
        state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    match event {
        // The frame's snapshot names the authors of the messages that follow.
        ObserveEvent::State { snapshot, .. } => {
            if api.text() {
                locked().names = Directory::from_snapshot(&snapshot);
            }
        }
        ObserveEvent::Messages {
            mut messages,
            cursor,
            ..
        } => {
            // The lookups wait on the daemon, so the state is not held across them.
            let mut attachments = std::mem::take(&mut locked().attachments);
            attachments.name_in(api, &mut messages).await;
            let names = {
                let mut state = locked();
                state.attachments = attachments;
                state.names.clone()
            };
            let options = api.human(names);
            for message in messages {
                api.print_value(&message, &options)?;
            }
            locked().printed = Some(cursor);
        }
        ObserveEvent::Reconnect { cursor } => return Ok(std::ops::ControlFlow::Break(cursor)),
        // Printed once, by the failure path: a sentence in text, and in JSON one line that is
        // both the observer's error frame and the command's error.
        ObserveEvent::Error { code, error, clear } => {
            let mut message = watch_stopped(watched, &error);
            // AO-9: a computer that lost its key, or that the workspace no longer recognizes,
            // is added again with `rejoin`, said as the desktop says its button.
            if matches!(code.as_str(), DEVICE_KEY_MISSING | DEVICE_NOT_RECOGNIZED) {
                message = output::rejoin_sentence(&message);
            }
            return Err(WatchStopped {
                message,
                code: safe_text(&code),
                clear,
            }
            .into());
        }
    }
    Ok(std::ops::ControlFlow::Continue(()))
}

/// Each attachment's name, size and type, looked up with `blob.status` (DW-17), so history and
/// watch can say which file is which: a message carries only its attachments' IDs, and
/// `files download ID` needs the right one. Each ID is asked about once per command, and at most
/// [`Self::MOST`] are asked about in all, so a long page never waits long; an attachment past
/// that, or one the person cannot see, is shown by its ID alone.
#[derive(Debug, Default)]
struct AttachmentNames {
    known: std::collections::HashMap<String, Option<Value>>,
}

impl AttachmentNames {
    const MOST: usize = 40;

    /// [`Self::name_in`] for a history or search page's `messages`.
    async fn name_page(&mut self, api: &Api, page: &mut Value) {
        if let Some(messages) = page["messages"].as_array_mut() {
            self.name_in(api, messages).await;
        }
    }

    /// Add `attachment_details` ({ID: {name, size, media_type}}) beside each message's
    /// unchanged `attachments`, for every attachment that could be looked up.
    async fn name_in(&mut self, api: &Api, messages: &mut [Value]) {
        for message in messages.iter_mut() {
            let ids: Vec<String> = message["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let mut details = serde_json::Map::new();
            for id in ids {
                if let Some(found) = self.look_up(api, &id).await {
                    details.insert(id, found);
                }
            }
            if !details.is_empty() {
                message["attachment_details"] = Value::Object(details);
            }
        }
    }

    async fn look_up(&mut self, api: &Api, id: &str) -> Option<Value> {
        if let Some(known) = self.known.get(id) {
            return known.clone();
        }
        if self.known.len() >= Self::MOST || component(id).is_err() {
            return None;
        }
        let found = api
            .lookup("blob.status", json!({"blob_id": id}))
            .await
            .map(|blob| json!({"name": blob["name"], "size": blob["size"], "media_type": blob["media_type"]}))
            .filter(|details| details["name"].is_string());
        self.known.insert(id.to_owned(), found.clone());
        found
    }
}

/// Why `crew watch` stopped, for a person (Q2-76): the channel, then the observer's own plain
/// sentence. The code stays in the JSON error frame; the cursor is an internal, never named.
/// `watched` is the channel's label as [`Api::label`] made it, already safe and isolated.
fn watch_stopped(watched: &str, error: &str) -> String {
    let sentence = error.trim().trim_end_matches(['.', '!', '?']);
    if sentence.is_empty() {
        format!("Stopped watching {watched}.")
    } else {
        format!("Stopped watching {watched}: {}.", safe_text(sentence))
    }
}

async fn file_command(api: &Api, mut command: FileCommand) -> Result<Reply> {
    if let FileCommand::Upload { channel, .. } | FileCommand::Reference { channel, .. } =
        &mut command
    {
        *channel = api.your_channel(channel).await?.id;
    }
    let watching = matches!(command, FileCommand::Watch { .. });
    let listing = matches!(command, FileCommand::List { .. });
    // CLIDOCS-F10: `forget` is said in the terminal's words; the daemon's "Receipt removed
    // after authorized partial cleanup…" is its internal account. JSON keeps the daemon's.
    let forgetting = match &command {
        FileCommand::Forget { file, .. } => Some(file.is_some()),
        _ => None,
    };
    let result = files::handle(api, command).await?;
    if listing {
        let lines = output::channel_files_lines(&result, &api.human(api.names().await));
        return Ok(api.say(result, lines));
    }
    if let Some(partial_deleted) = forgetting {
        let sentence = if partial_deleted {
            "Removed from your list, and deleted the partial download. Files already shared stay in the channel."
        } else {
            "Removed from your list. Files already shared stay in the channel."
        };
        return Ok(api.say(result, vec![sentence.to_owned()]));
    }
    let names = api.names().await;
    Ok(if watching {
        // The summary sentence ("Transfer Saved."), not one more transfer row.
        let options = api.human(names).with_view(output::View::Result);
        Reply::Last(result, Box::new(options))
    } else {
        api.show_with(result, names)
    })
}

async fn tasks(api: &Api, command: TaskCommand) -> Result<Reply> {
    Ok(match command {
        TaskCommand::Start {
            channel,
            prompt,
            provider,
            model,
            context_channels,
            allow_posting,
        } => {
            ensure!(
                allow_posting,
                "Starting a Crew task requires --allow-posting for its destination channel"
            );
            let prompt = text_input(prompt)?;
            start_task(
                api,
                &channel,
                prompt,
                provider.zip(model),
                &context_channels,
            )
            .await?
        }
        TaskCommand::List => {
            let runs = api
                .client
                .request("GET", &api.path("/runs").await?, None)
                .await?;
            api.show_with(runs, api.names().await)
        }
        TaskCommand::Show { run } => {
            let run = task(api, &run).await?;
            api.show_with(run, api.names().await)
        }
        TaskCommand::Watch { run } => watch_task(api, &run).await?,
        // The route takes no body, so no request ID is sent and no `--request-id` retry is
        // offered: running `tasks cancel` again is the retry (CLI-20).
        TaskCommand::Cancel { run } => api.show(
            api.client
                .request(
                    "POST",
                    &api.path(&format!("/runs/{}/cancel", component(&run)?))
                        .await?,
                    None,
                )
                .await?,
        ),
    })
}

/// Where the model a Crew task starts on came from (OW-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelSource {
    /// `--provider` and `--model`.
    Flags,
    /// The model for Crew tasks, `CREW_TASK_MODEL`.
    CrewTasks,
    /// The default model for new chats, `BIOROUTER_PROVIDER` and `BIOROUTER_MODEL`.
    NewChats,
}

impl ModelSource {
    fn wire(self) -> &'static str {
        match self {
            Self::Flags => "flags",
            Self::CrewTasks => "crew_tasks",
            Self::NewChats => "new_chats",
        }
    }
}

/// The model a Crew task starts on, and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TaskModel {
    provider: String,
    model: String,
    source: ModelSource,
}

impl TaskModel {
    fn to_json(&self) -> Value {
        json!({"provider": self.provider, "model": self.model, "source": self.source.wire()})
    }
}

/// `{provider, model}` as `CREW_TASK_MODEL` holds it, when both are words: a half-written value
/// is no value.
fn model_choice(value: &Value) -> Option<(String, String)> {
    let field = |key: &str| {
        value[key]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    field("provider").zip(field("model"))
}

/// One config value from the shared daemon (`POST /config/read`), `null` when it is not set.
/// Going through the daemon means the CLI and the desktop read the same file.
async fn read_config(api: &Api, key: &str) -> Result<Value> {
    api.client
        .request(
            "POST",
            "/config/read",
            Some(json!({"key": key, "is_secret": false})),
        )
        .await
        .with_context(|| format!("Biorouter couldn't read {key} from your configuration"))
}

/// The default model for new chats, when both its provider and its model are set.
async fn new_chat_model(api: &Api) -> Result<Option<(String, String)>> {
    let provider = read_config(api, "BIOROUTER_PROVIDER").await?;
    let model = read_config(api, "BIOROUTER_MODEL").await?;
    Ok(model_choice(&json!({"provider": provider, "model": model})))
}

/// The providers a Crew task can start on (C30): every configured one (`GET /config/providers`'s
/// `is_configured`), Claude Code and Codex included. Whether a workspace admits a model is the
/// daemon's to say at the task's start, by privacy alone (coding-agent parity, CP-1). The renderer's
/// `crewTaskModelUsable` in `ui/desktop/src/components/crew/state/crewTaskModel.ts` is the same
/// rule, so the terminal and the app start a task on one model.
async fn usable_task_providers(api: &Api) -> Result<std::collections::HashSet<String>> {
    let listed = api
        .client
        .request("GET", "/config/providers", None)
        .await
        .context("Biorouter couldn't read your configured providers")?;
    Ok(listed
        .as_array()
        .into_iter()
        .flatten()
        .filter(|provider| provider["is_configured"].as_bool() == Some(true))
        .filter_map(|provider| provider["name"].as_str())
        .map(str::to_owned)
        .collect())
}

/// The model for Crew tasks and the default model for new chats as stored, each `None` unless
/// both of its fields are set, and which providers can run a task.
struct TaskModelChoices {
    crew: Option<(String, String)>,
    chats: Option<(String, String)>,
    usable: std::collections::HashSet<String>,
}

impl TaskModelChoices {
    async fn read(api: &Api) -> Result<Self> {
        Ok(Self {
            crew: model_choice(&read_config(api, CREW_TASK_MODEL).await?),
            chats: new_chat_model(api).await?,
            usable: usable_task_providers(api).await?,
        })
    }

    fn usable(&self, choice: &Option<(String, String)>) -> Option<(String, String)> {
        choice
            .as_ref()
            .filter(|(provider, _)| self.usable.contains(provider))
            .cloned()
    }

    /// The model a task starts on: the model for Crew tasks when its provider can run one,
    /// else the default model for new chats under the same rule.
    fn resolved(&self) -> Option<TaskModel> {
        if let Some((provider, model)) = self.usable(&self.crew) {
            return Some(TaskModel {
                provider,
                model,
                source: ModelSource::CrewTasks,
            });
        }
        self.usable(&self.chats).map(|(provider, model)| TaskModel {
            provider,
            model,
            source: ModelSource::NewChats,
        })
    }
}

/// The model a task starts on without `--provider` and `--model` (OW-11): the model for Crew
/// tasks, else the default model for new chats, each only when its provider can run a Crew task
/// ([`usable_task_providers`]). The CLI resolves it and sends it, as the desktop does; the
/// daemon and the broker admit every start whichever model it names.
async fn task_model(api: &Api) -> Result<TaskModel> {
    let choices = TaskModelChoices::read(api).await?;
    if let Some(choice) = choices.resolved() {
        return Ok(choice);
    }
    let sentence = if choices.crew.is_some() || choices.chats.is_some() {
        "No model that can run a Crew task is set: its provider isn't configured. Add --provider and --model, or choose one with biorouter crew defaults set --provider PROVIDER --model MODEL."
    } else {
        "No model is set for Crew tasks. Add --provider and --model, or choose one with biorouter crew defaults set --provider PROVIDER --model MODEL."
    };
    Err(usage(sentence, TASK_MODEL_REQUIRED))
}

/// `tasks start` and `ask`: start the person's own agent on `prompt`, posting to `channel`, on
/// the model named (`chosen`) or the one [`task_model`] resolves. The model is resolved first,
/// so a task with none fails before anything is looked up or started.
async fn start_task(
    api: &Api,
    channel: &str,
    prompt: String,
    chosen: Option<(String, String)>,
    context_channels: &[String],
) -> Result<Reply> {
    let choice = match chosen {
        Some((provider, model)) => TaskModel {
            provider,
            model,
            source: ModelSource::Flags,
        },
        None => task_model(api).await?,
    };
    let mut selectors = vec![(Kind::Channel, channel)];
    selectors.extend(
        context_channels
            .iter()
            .map(|channel| (Kind::Channel, channel.as_str())),
    );
    let targets = api.resolve_yours(&selectors).await?;
    let (destination, context) = targets
        .split_first()
        .context("The task's channel was left unresolved")?;
    let context: Vec<&str> = context.iter().map(|target| target.id.as_str()).collect();
    let started = api.connection_action("runs", api.with_run_policy(json!({"request_id":api.request_id,"channel_id":destination.id,"prompt":prompt,"provider":choice.provider,"model":choice.model,"context_channels":context,"posting_grant":true}))).await;
    let mut started = started.map_err(|error| institution_refusal(error, &choice.model))?;
    // Which model runs, for a person and a script alike.
    if started.is_object() {
        started["task_model"] = choice.to_json();
    }
    // The task is named by the channel it posts to, as `tasks list` names it.
    let options = api.human(api.names().await);
    // With full access the task runs as the person, which is said after it, as the chat's task
    // card says it.
    let access = if api.text() {
        task_full_access_line(api).await
    } else {
        None
    };
    Ok(match access {
        Some(line) => {
            let block = output::formatted(&started, OutputFormat::Text, &options)?;
            api.say(started, vec![block, line])
        }
        None => Reply::Show(started, Box::new(options)),
    })
}

/// What a task started on the selected connection may do on its server when that is full
/// access, as the chat's task card says it (`access_lines` in `crew_tools/tasks.rs`): it runs
/// as the person's account ([`FULL_ACCESS_IS_YOU`]), and on the host's account it can act as
/// the host ([`full_access_warning`]). `None` for any other access, or a connection that can't
/// be read, which says nothing rather than something untrue.
async fn task_full_access_line(api: &Api) -> Option<String> {
    let connection = api.connection().await.ok()?;
    let has_folder = connection["remote_root"]
        .as_str()
        .is_some_and(|root| !root.trim().is_empty());
    if !has_folder || connection["remote_access"].as_str() != Some("full") {
        return None;
    }
    let hosted = api.hosted_workspace(&connection, &Value::Null).await;
    Some(task_full_access_sentence(
        &server_label(&connection),
        hosted.as_deref(),
    ))
}

/// [`task_full_access_line`]'s words for `server`, with the host's authority when the account
/// hosts `hosted`.
fn task_full_access_sentence(server: &str, hosted: Option<&str>) -> String {
    format!(
        "With a private model it can run any command as you on {server}, and read and change any file your account can. {}",
        full_access_warning(hosted)
    )
}

/// `defaults show|set|clear` (OW-11): the model Crew tasks start on, kept in the shared
/// configuration as `CREW_TASK_MODEL`, which the desktop's Models › In use › Crew tasks row
/// writes too.
async fn defaults(api: &Api, command: DefaultsCommand) -> Result<Reply> {
    match command {
        DefaultsCommand::Show => defaults_show(api).await,
        DefaultsCommand::Set { provider, model } => defaults_set(api, provider, model).await,
        DefaultsCommand::Clear => defaults_clear(api).await,
    }
}

/// `defaults show`: the model for Crew tasks and the default model for new chats as stored,
/// and the one a task really starts on.
async fn defaults_show(api: &Api) -> Result<Reply> {
    let choices = TaskModelChoices::read(api).await?;
    let resolved = choices.resolved();
    let pair = |choice: &Option<(String, String)>| {
        choice.as_ref().map_or(
            Value::Null,
            |(provider, model)| json!({"provider": provider, "model": model}),
        )
    };
    let mut lines = Vec::new();
    // C30: a stored choice the app would skip is said, as Settings shows it
    // unavailable, and the model that really runs follows.
    if let Some((provider, model)) = &choices.crew {
        if choices.usable(&choices.crew).is_none() {
            lines.push(format!(
                "Your model for Crew tasks, {} ({}), can't run a task: that provider isn't configured.",
                safe_text(model),
                safe_text(provider)
            ));
        }
    }
    lines.push(match &resolved {
        Some(TaskModel {
            provider,
            model,
            source: ModelSource::CrewTasks,
        }) => format!(
            "Crew tasks start on {} ({}).",
            safe_text(model),
            safe_text(provider)
        ),
        Some(TaskModel { provider, model, .. }) => format!(
            "Crew tasks use your default model for new chats: {} ({}).",
            safe_text(model),
            safe_text(provider)
        ),
        None if choices.chats.is_some() => "Your default model for new chats can't run a Crew task either. Choose one with biorouter crew defaults set --provider PROVIDER --model MODEL.".to_owned(),
        None if choices.crew.is_some() => "There's no default model for new chats to use instead. Choose one with biorouter crew defaults set --provider PROVIDER --model MODEL.".to_owned(),
        None => "No model is set for Crew tasks, and there's no default model for new chats. Choose one with biorouter crew defaults set --provider PROVIDER --model MODEL.".to_owned(),
    });
    let source = resolved
        .as_ref()
        .map_or(Value::Null, |choice| json!(choice.source.wire()));
    let runs = resolved.as_ref().map_or(Value::Null, TaskModel::to_json);
    Ok(api.say(
        json!({"crew_tasks": pair(&choices.crew), "new_chats": pair(&choices.chats), "source": source, "resolved": runs}),
        lines,
    ))
}

/// `defaults set --provider P --model M`: the model Crew tasks start on from now on.
async fn defaults_set(api: &Api, provider: String, model: String) -> Result<Reply> {
    let Some((provider, model)) = model_choice(&json!({"provider": provider, "model": model}))
    else {
        bail!("Name both the provider and the model, like --provider versa_azure --model gpt-5.5.");
    };
    let value = json!({"provider": provider, "model": model});
    api.client
        .request(
            "POST",
            "/config/upsert",
            Some(json!({"key": CREW_TASK_MODEL, "value": value, "is_secret": false})),
        )
        .await?;
    Ok(api.say(
        value,
        vec![format!(
            "Crew tasks now start on {} ({}), unless a task names another model.",
            safe_text(&model),
            safe_text(&provider)
        )],
    ))
}

/// `defaults clear`: Crew tasks go back to the default model for new chats, which is named,
/// and said when a task can't start on it.
async fn defaults_clear(api: &Api) -> Result<Reply> {
    let stored = read_config(api, CREW_TASK_MODEL).await?;
    let was = model_choice(&stored);
    // `/config/remove` answers a key that is not set with a bare 404.
    if !stored.is_null() {
        api.client
            .request(
                "POST",
                "/config/remove",
                Some(json!({"key": CREW_TASK_MODEL, "is_secret": false})),
            )
            .await?;
    }
    let chats = new_chat_model(api).await?;
    let mut line = match was {
        Some(_) => "Crew tasks now use your default model for new chats".to_owned(),
        None => {
            "No model was set for Crew tasks; they use your default model for new chats".to_owned()
        }
    };
    match &chats {
        Some((provider, model)) => {
            line.push_str(&format!(
                ": {} ({}).",
                safe_text(model),
                safe_text(provider)
            ));
            // C30: said when it is one a task can't start on, as the app skips it.
            if !usable_task_providers(api).await?.contains(provider) {
                line.push_str(" It can't run a Crew task: that provider isn't configured. Choose another with biorouter crew defaults set --provider PROVIDER --model MODEL.");
            }
        }
        None => line.push_str(", and none is set."),
    }
    Ok(api.say(json!({"cleared": was.is_some()}), vec![line]))
}

/// `tasks start`'s institution refusal ("…the model's resolved affiliation…") in the desktop's
/// words (Q2-76), keeping the daemon's code for JSON output. Anything else is left as it is.
fn institution_refusal(error: anyhow::Error, requested_model: &str) -> anyhow::Error {
    let found = error.chain().find_map(|cause| {
        if let Some(refused) = cause.downcast_ref::<DaemonRefusal>() {
            return Some((
                refused.message().to_owned(),
                refused.institution_refusal.clone(),
            ));
        }
        #[cfg(test)]
        if let Some(refused) = cause.downcast_ref::<tests::FakeRefusal>() {
            return Some((refused.message.clone(), refused.institution_refusal.clone()));
        }
        None
    });
    // A daemon that types the refusal (`crew_institution_mismatch`) is said by the failure path
    // from its details, keeping that code; this rewords only an older daemon's sentence.
    let typed =
        refusal(&error).and_then(|refused| refused.code).as_deref() == Some(INSTITUTION_MISMATCH);
    match found {
        Some((message, details)) if !typed && message.contains(AFFILIATION_REFUSAL) => restated(
            output::institution_refusal_text(requested_model, details.as_ref()),
            Some("crew_request_refused"),
        ),
        _ => error,
    }
}

/// The words that mark the daemon's institution refusal (`crew/institution.rs`).
const AFFILIATION_REFUSAL: &str = "the model's resolved affiliation";

async fn task(api: &Api, id: &str) -> Result<Value> {
    component(id)?;
    let result = api
        .client
        .request("GET", &api.path("/runs").await?, None)
        .await?;
    result["runs"]
        .as_array()
        .context("Daemon returned an invalid task list")?
        .iter()
        .find(|run| run["run_id"].as_str() == Some(id))
        .cloned()
        .context("Task was not found on this computer and connection")
}

async fn watch_task(api: &Api, id: &str) -> Result<Reply> {
    let options = api.human(api.names().await);
    let mut previous = Value::Null;
    loop {
        let current = tokio::select! {
            result = task(api, id) => result?,
            signal = tokio::signal::ctrl_c() => { signal?; return Ok(Reply::Streamed); }
        };
        if current != previous {
            emit_with(&current, output::stream_format(api.format), &options)?;
        }
        if matches!(
            current["status"].as_str(),
            Some(
                "completed"
                    | "failed"
                    | "cancelled"
                    | "interrupted"
                    | "outcome_not_durable"
                    | "cancellation_unconfirmed"
            )
        ) {
            return Ok(Reply::Streamed);
        }
        previous = current;
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(2)) => {},
            signal = tokio::signal::ctrl_c() => { signal?; return Ok(Reply::Streamed); }
        }
    }
}

/// `crew context SESSION` (AG-F7): what the help promises, the grant's scope first, then the
/// messages the chat can read, oldest first. The daemon's manifest names the channels the chat
/// reads but not the one it posts in, which the grants list has. JSON is the manifest as it is.
async fn context(api: &Api, session: &str) -> Result<Reply> {
    let manifest = match api.session_get(session, "context").await {
        Ok(manifest) => manifest,
        Err(error) => return Err(access_ended(api, error, session).await),
    };
    if !api.text() {
        return Ok(api.show(manifest));
    }
    let destination = grant_channel(api, session).await;
    let lines = output::context_lines(
        &manifest,
        destination.as_deref(),
        &api.human(api.names().await),
    );
    Ok(api.say(manifest, lines))
}

/// The channel `session`'s grant posts in, from the grants list, when it can be read.
async fn grant_channel(api: &Api, session: &str) -> Option<String> {
    let path = api.path("/grants").await.ok()?;
    let grants = api.client.request("GET", &path, None).await.ok()?;
    grants["grants"]
        .as_array()?
        .iter()
        .find(|grant| grant["session_id"].as_str() == Some(session))
        .and_then(|grant| grant["channel_id"].as_str())
        .map(str::to_owned)
}

/// The daemon's sentence for a grant that ended because Crew's settings changed, which a daemon
/// before T3-BE-7 sent as `crew_profile_refused`, a code it also gives unrelated refusals.
const LEGACY_SETTINGS_CHANGED: &str = "Crew settings changed since access was granted";

/// `context` refused because the chat's Crew access ended (SF2-N4): why, and the
/// `grants grant` that grants it again, with the chat and the channel its grant posted in (by
/// name when the workspace can be read, else by ID). The daemon says "Grant access again from
/// Crew", a desktop control. Any other refusal is left as it is; JSON keeps the daemon's code.
async fn access_ended(api: &Api, error: anyhow::Error, session: &str) -> anyhow::Error {
    let ended = error.chain().find_map(|cause| {
        let (code, message) = refusal_code_and_message(cause)?;
        match code {
            GRANT_ENDED => Some(refusal_field(cause, "reason") == Some("settings_changed")),
            "crew_profile_refused" if message.trim().starts_with(LEGACY_SETTINGS_CHANGED) => {
                Some(true)
            }
            _ => None,
        }
    });
    let Some(settings_changed) = ended else {
        return error;
    };
    let channel = match grant_channel(api, session).await {
        Some(id) => {
            let label = api.names().await.channel_label(&id);
            match label.strip_prefix('#') {
                Some(name) => shell_word(name),
                None => id,
            }
        }
        None => "CHANNEL".to_owned(),
    };
    Worded {
        sentence: grant_ended_sentence(
            settings_changed,
            Some((&shell_word(session), &safe_text(&channel))),
        ),
        source: error,
    }
    .into()
}

async fn grants(api: &Api, command: GrantCommand) -> Result<Reply> {
    Ok(match command {
        GrantCommand::List => {
            let mut grants = api
                .client
                .request("GET", &api.path("/grants").await?, None)
                .await?;
            with_task_statuses(api, &mut grants).await;
            with_read_workspaces(api, &mut grants).await;
            api.show_with(grants, api.names().await)
        }
        GrantCommand::Grant {
            session,
            channel,
            context_channels,
        } => {
            component(&session)?;
            let mut selectors = vec![(Kind::Channel, channel.as_str())];
            selectors.extend(
                context_channels
                    .iter()
                    .map(|channel| (Kind::Channel, channel.as_str())),
            );
            let targets = api.resolve_yours(&selectors).await?;
            let (destination, context) = targets
                .split_first()
                .context("The grant's channel was left unresolved")?;
            let context: Vec<&str> = context.iter().map(|target| target.id.as_str()).collect();
            api.show(
                api.connection_action(
                    &format!("sessions/{session}/grant"),
                    api.with_run_policy(
                        json!({"channel_id":destination.id,"context_channels":context}),
                    ),
                )
                .await?,
            )
        }
        GrantCommand::Revoke {
            session,
            reads: false,
        } => revoke_grant(api, &session).await?,
        GrantCommand::Revoke {
            session,
            reads: true,
        } => revoke_person_read(api, &session).await?,
    })
}

/// Each chat's permission to read a workspace as the person (`person_reads`, AO-12) with the
/// saved connection's name (`connection_name`), which is how a person knows the workspace.
/// Nothing is added when the connections cannot be read.
async fn with_read_workspaces(api: &Api, grants: &mut Value) {
    let Some(reads) = grants["person_reads"]
        .as_array_mut()
        .filter(|reads| !reads.is_empty())
    else {
        return;
    };
    let names = saved_connection_names(api).await;
    for read in reads.iter_mut() {
        let name = read["connection_id"]
            .as_str()
            .and_then(|id| names.get(id))
            .cloned();
        if let (Some(name), None) = (name, read.get("connection_name")) {
            read["connection_name"] = json!(name);
        }
    }
}

/// `grants revoke SESSION --reads` (AO-12): the chat no longer reads the selected connection's
/// workspace as the person. A chat that had no such permission is said to have none.
async fn revoke_person_read(api: &Api, session: &str) -> Result<Reply> {
    let session = component(session)?;
    let connection = api.connection().await?;
    let id = api.connection_id().await?;
    let workspace = name_text(&connection_name(&connection));
    let path = format!("/crew/sessions/{session}/reads/{id}");
    let answer = match api.client.request("DELETE", &path, None).await {
        Ok(answer) => answer,
        Err(error) => match refusal(&error) {
            Some(Refusal {
                status: 404,
                code: Some(code),
            }) if code == "crew_not_found" => {
                return Err(restated(
                    output::no_person_read_sentence(session, &workspace),
                    Some("crew_not_found"),
                ))
            }
            _ => return Err(older_daemon(error, RESTART_FOR_READS)),
        },
    };
    Ok(api.say(
        json!({"revoked": true, "session_id": session, "connection_id": id, "answer": answer}),
        vec![output::person_read_revoked_sentence(session, &workspace)],
    ))
}

/// Each task's grant in `grants` with its task's status from the task list (`task_status`,
/// AGT2-N3), so a task the person stopped reads Stopped and one that finished reads Ended, as
/// the channel's card says it: the grant itself cannot tell them apart, since a finished task's
/// grant is revoked as a stopped one's is. Nothing is added when the task list cannot be read.
async fn with_task_statuses(api: &Api, grants: &mut Value) {
    let is_task = |grant: &Value| grant["kind"].as_str() == Some("task");
    let has_task = ["grants", "replaced_grants"]
        .iter()
        .filter_map(|key| grants[*key].as_array())
        .flatten()
        .any(is_task);
    if !has_task {
        return;
    }
    let Ok(path) = api.path("/runs").await else {
        return;
    };
    let Ok(runs) = api.client.request("GET", &path, None).await else {
        return;
    };
    let statuses: std::collections::HashMap<&str, &str> = runs["runs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|run| Some((run["run_id"].as_str()?, run["status"].as_str()?)))
        .collect();
    for key in ["grants", "replaced_grants"] {
        let Some(list) = grants[key].as_array_mut() else {
            continue;
        };
        for grant in list.iter_mut().filter(|grant| is_task(grant)) {
            let status = grant["run_id"]
                .as_str()
                .and_then(|run| statuses.get(run))
                .map(|status| (*status).to_owned());
            if let (Some(status), None) = (status, grant.get("task_status")) {
                grant["task_status"] = json!(status);
            }
        }
    }
}

/// `grants revoke`. Success is only the workspace's confirmation (`200` with `revoked: true`
/// and the revocation confirmed); a grant stopped here but not confirmed there (`503
/// crew_revocation_unconfirmed`, or a `2xx` saying so) is printed as that and exits non-zero,
/// as `tasks cancel` does.
async fn revoke_grant(api: &Api, session: &str) -> Result<Reply> {
    let path = api
        .path(&format!("/sessions/{}/revoke", component(session)?))
        .await?;
    let answer = api
        .client
        .request("POST", &path, None)
        .await
        .map_err(|error| match refusal(&error) {
            Some(Refusal {
                status: 503,
                code: Some(code),
            }) if code == "crew_revocation_unconfirmed" => restated(
                STOPPED_ON_THIS_COMPUTER,
                Some("crew_revocation_unconfirmed"),
            ),
            _ => error,
        })?;
    let lines = revoked_lines(session, &answer)?;
    Ok(api.say(answer, lines))
}

fn revoked_lines(session: &str, answer: &Value) -> Result<Vec<String>> {
    let revoked = answer["revoked"].as_bool() == Some(true);
    let confirmed = answer["remote_revocation_confirmed"].as_bool() != Some(false);
    if revoked && !confirmed {
        return Err(restated(
            STOPPED_ON_THIS_COMPUTER,
            Some("crew_revocation_unconfirmed"),
        ));
    }
    if !revoked {
        return Err(restated(
            "Not revoked. This chat can still read and post. Check biorouter crew grants list, then try again.",
            None,
        ));
    }
    let mut lines = vec![format!(
        "Access revoked. Chat {} can't use Crew until you grant access again, or start a new chat.",
        safe_text(session)
    )];
    match answer["task_status"].as_str() {
        Some("cancelled") => lines.push("Its task was stopped.".into()),
        Some(status) => lines.push(format!(
            "Its task's status: {}.",
            output::run_status_word(status)
        )),
        None => {}
    }
    Ok(lines)
}

/// `privacy set-personal MODE`: how this computer treats the workspace. Going public is
/// confirmed by typing the workspace's name (CLI-10), and in a workspace that is Private for
/// everyone it changes nothing until the host allows Public, which is said (SF-F1).
async fn set_personal(
    api: &Api,
    mode: PrivacyMode,
    institution_id: Option<String>,
    confirm: Option<&str>,
) -> Result<Reply> {
    let connection = api.connection().await?;
    // SF-F1: in a workspace that is Private for everyone, a public connection changes
    // nothing until the host allows Public, and the person is told so. Going Private
    // waits on nothing it does not need.
    let snapshot = match mode {
        PrivacyMode::Public => api.snapshot().await.ok(),
        PrivacyMode::Private => None,
    };
    let workspace_private = snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot["workspace"]["mode"] == "private");
    let workspace = snapshot
        .as_ref()
        .and_then(workspace_name_in)
        .unwrap_or_else(|| connection_name(&connection));
    let shown = name_text(&workspace);
    if matches!(mode, PrivacyMode::Public) && connection["mode"].as_str() != Some("public") {
        let effect = if workspace_private {
            format!("Make your {shown} connection public? Nothing changes while {shown} is Private for everyone; if the host allows Public, public models will be able to read public-safe work you can see there. Restricted content stays private.")
        } else {
            format!("Make your {shown} connection public? Public models will be able to read public-safe work you can see here. Restricted content stays private.")
        };
        confirm_public(
            api,
            &workspace,
            confirm,
            vec![effect],
            format!("Making your {shown} connection public needs its name typed. There is no terminal to ask in, so confirm with --confirm {}.", safe_text(&shell_word(&workspace))),
        )
        .await?;
    }
    let mut input = saved_fields(&connection);
    input.insert("mode".into(), json!(mode.as_str()));
    if let Some(institution_id) = institution_id {
        input.insert("institution_id".into(), json!(institution_id));
    }
    let saved = api
        .client
        .request("PATCH", &api.path("").await?, Some(Value::Object(input)))
        .await?;
    let saved = with_privacy_of(saved, snapshot.as_ref());
    let note = (matches!(mode, PrivacyMode::Public) && workspace_private)
        .then(|| format!("Nothing changes while {shown} is Private for everyone."));
    Ok(Reply::Show(
        saved,
        Box::new(api.human(Directory::default()).with_notes(note)),
    ))
}

/// `privacy show` (SF2-N3, CLIDOCS-F5): the privacy in force (`effective_mode`, the rule
/// `status` uses), the connection's own setting, the workspace's, and each channel's
/// classification in the channels-list order. While disconnected the connection's own setting
/// is still printed, and the workspace's is said to be unreadable (`workspace` is `null`, and
/// `effective_mode` too unless the connection is Private, which is Private whatever the
/// workspace says).
async fn privacy_show(api: &Api) -> Result<Reply> {
    let connection = api.connection().await?;
    let snapshot = match api.snapshot().await {
        Ok(snapshot) => Some(snapshot),
        Err(error) if disconnected(&error) => None,
        Err(error) => return Err(error),
    };
    let workspace = snapshot
        .as_ref()
        .map_or(Value::Null, |snapshot| snapshot["workspace"].clone());
    let mut channels = snapshot
        .as_ref()
        .map_or(Value::Null, |snapshot| snapshot["channels"].clone());
    if let (Some(list), Some(snapshot)) = (channels.as_array_mut(), snapshot.as_ref()) {
        output::channels_in_order(
            list,
            snapshot["teams"].as_array().map_or(&[], Vec::as_slice),
        );
    }
    let effective = output::effective_mode(connection["mode"].as_str(), workspace["mode"].as_str());
    let value = json!({
        "connection_id": connection["id"],
        "personal_mode": connection["mode"],
        "institution_id": connection["institution_id"],
        "connection_policy_epoch": connection["policy_epoch"],
        "effective_mode": effective,
        "workspace": workspace,
        "channels": channels,
    });
    let directory = snapshot
        .as_ref()
        .map(Directory::from_snapshot)
        .unwrap_or_default();
    Ok(Reply::Show(
        value,
        Box::new(api.human(directory).with_view(output::View::Privacy)),
    ))
}

async fn privacy(api: &Api, command: PrivacyCommand) -> Result<Reply> {
    Ok(match command {
        PrivacyCommand::Show => privacy_show(api).await?,
        PrivacyCommand::SetPersonal {
            mode,
            institution_id,
            confirm,
        } => set_personal(api, mode, institution_id, confirm.as_deref()).await?,
        PrivacyCommand::SetWorkspace {
            mode,
            institution_id,
            confirm,
        } => {
            if matches!(mode, PrivacyMode::Public) {
                let connection = api.connection().await?;
                let snapshot = api.snapshot().await.ok();
                let already = snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot["workspace"]["mode"] == "public");
                if !already {
                    let workspace = snapshot
                        .as_ref()
                        .and_then(workspace_name_in)
                        .unwrap_or_else(|| connection_name(&connection));
                    let shown = name_text(&workspace);
                    confirm_public(
                        api,
                        &workspace,
                        confirm.as_deref(),
                        vec![format!("Allow Public in {shown}? Members will be able to choose Public. Agents with access will need permission again.")],
                        format!("Allowing Public in {shown} needs its name typed. There is no terminal to ask in, so confirm with --confirm {}.", safe_text(&shell_word(&workspace))),
                    )
                    .await?;
                }
            }
            let mut policy = json!({"mode":mode.as_str()});
            if let Some(institution_id) = institution_id {
                policy["institution_id"] = json!(institution_id);
            }
            api.show(api.broker("policy.set", policy, true).await?)
        }
    })
}

#[cfg(test)]
mod expected_mode_tests {
    use super::{add_expected_mode, add_personal_mode};
    use crate::commands::crew::args::PrivacyMode;
    use serde_json::json;

    #[test]
    fn expected_mode_is_added_only_when_requested() {
        assert_eq!(
            add_expected_mode(json!({"request_id":"r"}), None),
            json!({"request_id":"r"})
        );
        assert_eq!(
            add_expected_mode(json!({"request_id":"r"}), Some(PrivacyMode::Private)),
            json!({"request_id":"r","expected_mode":"private"})
        );
        assert_eq!(
            add_expected_mode(json!({"request_id":"r"}), Some(PrivacyMode::Public)),
            json!({"request_id":"r","expected_mode":"public"})
        );
    }

    #[test]
    fn personal_mode_is_guarded_to_message_and_blob_methods() {
        let mut message = json!({"body":"hello"});
        add_personal_mode("message.post", &mut message, Some(PrivacyMode::Private));
        assert_eq!(message["personal_mode"], "private");
        let mut blob = json!({"blob_id":"b"});
        add_personal_mode("blob.begin", &mut blob, Some(PrivacyMode::Public));
        assert_eq!(blob["personal_mode"], "public");
        let mut unrelated = json!({"body":"hello"});
        add_personal_mode(
            "workspace.snapshot",
            &mut unrelated,
            Some(PrivacyMode::Private),
        );
        assert!(unrelated.get("personal_mode").is_none());
    }
}

/// The command layer against a scripted daemon: which requests each command sends, and what it
/// prints or refuses. The daemon's own resolver is tested in `routes/crew/names_tests.rs`.
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Handler = dyn Fn(&str, &str, Option<&Value>) -> Result<Value> + Send + Sync;

    /// A daemon that answers from a closure and records every request.
    pub(super) struct FakeDaemon {
        handler: Box<Handler>,
        requests: Mutex<Vec<Sent>>,
    }

    #[derive(Clone, Debug)]
    struct Sent {
        method: String,
        path: String,
        body: Option<Value>,
    }

    impl FakeDaemon {
        pub(super) fn answer(
            &self,
            method: &str,
            path: &str,
            body: Option<Value>,
        ) -> Result<Value> {
            let answer = (self.handler)(method, path, body.as_ref());
            self.requests.lock().expect("requests").push(Sent {
                method: method.to_owned(),
                path: path.to_owned(),
                body,
            });
            answer
        }

        /// The frames `path` is answered with, handed over one by one as the daemon's stream is.
        pub(super) async fn observe<F, Fut>(
            &self,
            path: &str,
            request: &ObserveRequest,
            mut on_frame: F,
        ) -> Result<Option<String>>
        where
            F: FnMut(ObserveEvent) -> Fut,
            Fut: std::future::Future<Output = Result<std::ops::ControlFlow<Option<String>>>>,
        {
            let frames = self.answer("POST", path, Some(serde_json::to_value(request)?))?;
            for frame in frames.as_array().expect("frames") {
                let frame = serde_json::from_value(frame.clone())?;
                if let std::ops::ControlFlow::Break(cursor) = on_frame(frame).await? {
                    return Ok(cursor);
                }
            }
            bail!("The stand-in's frames ended")
        }

        fn sent(&self) -> Vec<Sent> {
            self.requests.lock().expect("requests").clone()
        }

        /// `(method, params)` of every broker request, in order.
        fn broker_calls(&self) -> Vec<(String, Value)> {
            self.sent()
                .into_iter()
                .filter(|sent| sent.path.ends_with("/request"))
                .filter_map(|sent| sent.body)
                .map(|body| {
                    (
                        body["method"].as_str().unwrap_or_default().to_owned(),
                        body["params"].clone(),
                    )
                })
                .collect()
        }

        fn broker_call(&self, method: &str) -> Option<Value> {
            self.broker_calls()
                .into_iter()
                .find(|(sent, _)| sent == method)
                .map(|(_, params)| params)
        }

        fn resolve_bodies(&self) -> Vec<Value> {
            self.sent()
                .into_iter()
                .filter(|sent| sent.path == "/crew/resolve")
                .filter_map(|sent| sent.body)
                .collect()
        }
    }

    /// A daemon refusal, as `daemon_client` reports one.
    #[derive(Debug)]
    pub(super) struct FakeRefusal {
        pub(super) status: u16,
        pub(super) code: Option<String>,
        pub(super) broker_code: Option<String>,
        pub(super) institution_refusal: Option<Value>,
        pub(super) connection_institution: Option<String>,
        pub(super) message: String,
        pub(super) detail: Option<String>,
        pub(super) modes: Option<(String, String)>,
        /// The refusal's other fields, as `DaemonRefusal::fields` keeps them.
        pub(super) fields: serde_json::Map<String, Value>,
    }

    impl std::fmt::Display for FakeRefusal {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                formatter,
                "Daemon returned {}: {}",
                self.status, self.message
            )
        }
    }

    impl std::error::Error for FakeRefusal {}

    fn refuse(status: u16, code: Option<&str>, message: &str) -> anyhow::Error {
        FakeRefusal {
            status,
            code: code.map(str::to_owned),
            broker_code: None,
            institution_refusal: None,
            connection_institution: None,
            message: message.to_owned(),
            detail: None,
            modes: None,
            fields: Default::default(),
        }
        .into()
    }

    /// A broker refusal as a daemon with `broker_code` forwards it: `crew_request_refused`, the
    /// broker's code, and the broker's own `code: sentence`.
    fn refuse_broker(broker_code: &str, message: &str) -> anyhow::Error {
        FakeRefusal {
            status: 400,
            code: Some("crew_request_refused".into()),
            broker_code: Some(broker_code.into()),
            institution_refusal: None,
            connection_institution: None,
            message: message.to_owned(),
            detail: None,
            modes: None,
            fields: Default::default(),
        }
        .into()
    }

    const CONNECTION: &str = "c0ffee00-0000-4000-8000-000000000001";
    /// What the person calls [`CONNECTION`].
    const CONNECTION_NAME: &str = "UCSF HPC";
    const METHODS: &str = "c4a77e10-0000-4000-8000-000000000002";
    const GENERAL: &str = "c4a77e10-0000-4000-8000-000000000003";
    const TEAM: &str = "7ea30000-0000-4000-8000-000000000004";
    const ALICE: &str = "a11ce000-0000-4000-8000-000000000005";
    const BOB: &str = "b0b00000-0000-4000-8000-000000000006";
    const CAROL: &str = "ca401000-0000-4000-8000-000000000007";
    const SESSION: &str = "20260924_2";

    fn snapshot() -> Value {
        json!({
            "workspace": {"id": "w", "name": "lab", "host_uid": 1000, "mode": "private", "institution_id": "ucsf", "policy_epoch": 3},
            "actor": {"id": ALICE, "username": "alice", "display_name": "Alice Chen", "uid": 1000},
            "principals": [
                {"id": ALICE, "username": "alice", "display_name": "Alice Chen", "uid": 1000},
                {"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001}
            ],
            "former_principals": [
                {"id": CAROL, "username": "carol", "display_name": "Carol Diaz", "active": false}
            ],
            "teams": [{"id": TEAM, "name": "Analysis Lab", "general_channel_id": GENERAL}],
            "channels": [
                {"id": GENERAL, "team_id": TEAM, "name": "general", "classification": "restricted"},
                {"id": METHODS, "team_id": TEAM, "name": "methods", "classification": "restricted"}
            ],
            "invitations": []
        })
    }

    /// What the daemon's resolver answers for the names these tests use.
    fn resolution(kind: &str, text: &str) -> Value {
        let bare = text.trim_start_matches(['@', '#']);
        let resolved = |id: &str, label: &str, username: Option<&str>| json!({"status": "resolved", "kind": kind, "text": text, "id": id, "label": label, "username": username});
        match (kind, bare) {
            ("person", "bob") => resolved(BOB, "Bob Lee (@bob)", Some("bob")),
            ("former_person", "carol") => {
                resolved(CAROL, "Carol Diaz (@carol) · former member", Some("carol"))
            }
            ("person", "Bob") => {
                json!({"status": "unknown_name", "kind": kind, "text": text, "did_you_mean": "@bob"})
            }
            ("channel", "methods" | "analysis-lab/methods" | "Analysis Lab/#methods") => {
                resolved(METHODS, "#methods", None)
            }
            ("channel", "analysis-lab/general") => resolved(GENERAL, "#general", None),
            ("channel", "general") => json!({
                "status": "ambiguous_name", "kind": kind, "text": text,
                "candidates": ["Analysis Lab / #general", "Methods Team / #general"]
            }),
            ("team", "analysis-lab" | "Analysis Lab") => resolved(TEAM, "Analysis Lab", None),
            _ => json!({"status": "unknown_name", "kind": kind, "text": text}),
        }
    }

    fn resolve_answer(body: &Value) -> Value {
        let results: Vec<Value> = body["selectors"]
            .as_array()
            .expect("selectors")
            .iter()
            .map(|selector| {
                resolution(
                    selector["kind"].as_str().expect("kind"),
                    selector["text"].as_str().expect("text"),
                )
            })
            .collect();
        let connection = match body["connection"].as_str() {
            Some(CONNECTION_NAME) => {
                json!({"status": "resolved", "kind": "connection", "text": CONNECTION_NAME, "id": CONNECTION, "label": CONNECTION_NAME})
            }
            _ => Value::Null,
        };
        json!({"connection": connection, "results": results})
    }

    /// The daemon every test starts from: one saved connection, the resolver, the snapshot and a
    /// broker that echoes each mutation's parameters.
    fn standard(method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        match (method, path) {
            ("GET", "/crew/connections") => Ok(json!({"connections": [{
                "id": CONNECTION, "name": CONNECTION_NAME, "ssh_target": "bob@hpc",
                "workspace_id": "w", "status": "connected", "public_key": "k"
            }]})),
            ("POST", "/crew/resolve") => Ok(resolve_answer(body.expect("resolve body"))),
            (_, path) if path.ends_with("/request") => {
                let body = body.expect("broker body");
                match body["method"].as_str() {
                    Some("workspace.snapshot") => Ok(snapshot()),
                    Some("messages.history") => {
                        Ok(json!({"messages": [], "cursor": "m-9", "people": {}}))
                    }
                    Some(_) => Ok(json!({"echo": body["params"]})),
                    None => bail!("no method"),
                }
            }
            _ => bail!("unexpected {method} {path}"),
        }
    }

    fn api_with(
        format: OutputFormat,
        handler: impl Fn(&str, &str, Option<&Value>) -> Result<Value> + Send + Sync + 'static,
    ) -> (Api, Arc<FakeDaemon>) {
        let fake = Arc::new(FakeDaemon {
            handler: Box::new(handler),
            requests: Mutex::default(),
        });
        let api = Api {
            client: Client {
                daemon: Daemon::Fake(Arc::clone(&fake)),
                request_id: "req-1".into(),
                sent: Arc::new(AtomicBool::new(false)),
            },
            selected: None,
            expected_mode: None,
            expected_policy_epoch: None,
            expected_workspace_policy_epoch: None,
            request_id: "req-1".into(),
            format,
            show_ids: false,
            interactive: false,
            poll: Duration::ZERO,
            setup_poll: Duration::ZERO,
            connection_id: tokio::sync::OnceCell::new(),
            channel_labels: std::sync::Mutex::default(),
            printed: Printed::Kept {
                out: Mutex::default(),
                err: Mutex::default(),
            },
        };
        (api, fake)
    }

    /// The text lines a command streamed so far ([`Api::print`]).
    fn printed(api: &Api) -> Vec<String> {
        match &api.printed {
            Printed::Kept { out, .. } => out.lock().expect("printed lines").clone(),
            Printed::Terminal => Vec::new(),
        }
    }

    /// What a command said on standard error so far ([`Api::note`]).
    fn noted(api: &Api) -> Vec<String> {
        match &api.printed {
            Printed::Kept { err, .. } => err.lock().expect("printed lines").clone(),
            Printed::Terminal => Vec::new(),
        }
    }

    fn said(reply: Reply) -> Vec<String> {
        match reply {
            Reply::Say(_, lines) => lines,
            Reply::Show(value, options) | Reply::Last(value, options) => {
                vec![output::render_text(&value, &options)]
            }
            Reply::Streamed => Vec::new(),
        }
    }

    fn history(channel: &str) -> CrewCommand {
        CrewCommand::History(HistoryArgs {
            channel: channel.into(),
            before: None,
            after: None,
            limit: 20,
            latest: true,
        })
    }

    fn message(error: &anyhow::Error) -> String {
        format!("{error:#}")
    }

    #[tokio::test]
    async fn uuid_input_never_goes_to_the_resolver() {
        let (api, fake) = api_with(OutputFormat::Json, standard);
        run(&api, history(&format!("#{METHODS}")))
            .await
            .expect("history by ID");
        run(
            &api,
            CrewCommand::RemoveMember {
                channel: METHODS.into(),
                member: format!("@{BOB}"),
                former: false,
                yes: true,
            },
        )
        .await
        .expect("remove-member by IDs");
        run(
            &api,
            CrewCommand::Enroll(EnrollmentCommand::Revoke {
                member: BOB.into(),
                confirm: None,
            }),
        )
        .await
        .expect("revoke by ID needs no confirmation");

        assert!(
            fake.resolve_bodies().is_empty(),
            "no resolver call for IDs: {:?}",
            fake.sent()
        );
        assert_eq!(
            fake.broker_call("messages.history").expect("history")["channel_id"],
            METHODS
        );
        assert_eq!(
            fake.broker_call("membership.revoke").expect("remove"),
            json!({"channel_id": METHODS, "principal_id": BOB, "idempotency_key": "req-1"})
        );
        let revoke = fake.broker_call("enrollment.revoke").expect("revoke");
        assert_eq!(revoke["principal_id"], BOB);
        assert!(revoke.get("expected_username").is_none());
    }

    #[tokio::test]
    async fn names_are_resolved_by_the_daemon_and_carry_the_username_confirmed() {
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let lines = said(
            run(
                &api,
                CrewCommand::RemoveMember {
                    channel: "#methods".into(),
                    member: "@bob".into(),
                    former: false,
                    yes: true,
                },
            )
            .await
            .expect("remove-member by name"),
        );
        assert_eq!(
            fake.resolve_bodies()[0],
            json!({"connection": CONNECTION, "selectors": [
                {"kind": "channel", "text": "#methods"},
                {"kind": "person", "text": "@bob"}
            ]}),
            "the # is sent as typed; the daemon strips it"
        );
        assert_eq!(
            fake.broker_call("membership.revoke").expect("remove"),
            json!({"channel_id": METHODS, "principal_id": BOB, "expected_username": "bob", "idempotency_key": "req-1"})
        );
        assert_eq!(lines, ["Removed \"Bob Lee\" (@bob) from #methods."]);
        assert!(
            !lines.iter().any(|line| line.contains(BOB)),
            "no ID by default"
        );

        run(
            &api,
            CrewCommand::Ownership(OwnershipCommand::Offer {
                channel: "methods".into(),
                successor: "bob".into(),
            }),
        )
        .await
        .expect("offer");
        assert_eq!(
            fake.broker_call("channel.transfer").expect("offer"),
            json!({"channel_id": METHODS, "successor_id": BOB, "expected_username": "bob", "idempotency_key": "req-1"})
        );

        for (team, channel, kind, target) in [
            (Some("analysis-lab"), None, "team", TEAM),
            (None, Some("analysis-lab/methods"), "channel", METHODS),
        ] {
            let (api, fake) = api_with(OutputFormat::Text, standard);
            let lines = said(
                run(
                    &api,
                    CrewCommand::Invites(InvitationCommand::Create {
                        person: "@bob".into(),
                        team: team.map(str::to_owned),
                        channel: channel.map(str::to_owned),
                    }),
                )
                .await
                .expect("invite by name"),
            );
            assert_eq!(
                fake.broker_call("invitation.create").expect("invite"),
                json!({"kind": kind, "target_id": target, "principal_id": BOB, "expected_username": "bob", "idempotency_key": "req-1"})
            );
            assert!(lines[0].starts_with("Invited \"Bob Lee\" (@bob) to "));
        }

        let (api, fake) = api_with(OutputFormat::Json, standard);
        run(
            &api,
            CrewCommand::RemoveMember {
                channel: "methods".into(),
                member: "@carol".into(),
                former: true,
                yes: true,
            },
        )
        .await
        .expect("a former member by name");
        assert_eq!(
            fake.resolve_bodies()[0]["selectors"][1],
            json!({"kind": "former_person", "text": "@carol"})
        );
        assert_eq!(
            fake.broker_call("membership.revoke").expect("remove")["expected_username"],
            "carol"
        );
    }

    #[tokio::test]
    async fn an_ambiguous_name_prints_its_candidates_and_changes_nothing() {
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(
            &api,
            CrewCommand::Channels(ChannelCommand::Archive {
                channel: "general".into(),
                yes: true,
            }),
        )
        .await
        .expect_err("ambiguous names are refused");
        assert_eq!(
            message(&error),
            "#general matches more than one channel:\n  Analysis Lab / #general\n  Methods Team / #general\nName its team too, like analysis-lab/methods."
        );
        assert!(fake.broker_calls().is_empty(), "nothing was archived");

        // The candidates stay one per line on the way out, with no request ID: nothing was sent.
        let shown = failure(&error, OutputFormat::Text, "req-1", false).to_string();
        assert!(shown.contains("\n  Analysis Lab / #general\n  Methods Team / #general\n"));
        assert!(!shown.contains("req-1"));
        assert!(!api.client.sent.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn every_unresolved_name_is_reported_and_a_case_slip_is_never_resolved() {
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(
            &api,
            CrewCommand::RemoveMember {
                channel: "raw-data".into(),
                member: "@Bob".into(),
                former: false,
                yes: true,
            },
        )
        .await
        .expect_err("unknown names are refused");
        assert_eq!(
            message(&error),
            "No channel you're in is called #raw-data.\nThere's no member @Bob in this workspace. Did you mean @bob? Usernames must match exactly."
        );
        assert!(fake.broker_calls().is_empty());
        // DW-10: the JSON error carries the resolver's code, as a daemon refusal does.
        assert_eq!(error_code(&error).as_deref(), Some("unknown_name"));
        assert_eq!(
            failure_body(&error, &message(&error), "req-1")["code"],
            "unknown_name"
        );
        let (api, _) = api_with(OutputFormat::Json, standard);
        let error = run(&api, history("general"))
            .await
            .expect_err("two teams have a #general");
        assert_eq!(error_code(&error).as_deref(), Some("ambiguous_name"));
        assert!(!failure(&error, OutputFormat::Json, "req-1", false)
            .to_string()
            .contains("req-1"));
    }

    /// AG-F13: a channel ID from another workspace, or of a channel the person left, is refused
    /// before the daemon is asked, as a name would be. A snapshot that leaves channels out
    /// cannot prove an ID absent, so it leaves the ID to the broker, and so do commands a host
    /// may run on a channel they are not in.
    #[tokio::test]
    async fn a_channel_id_you_are_not_in_is_refused_like_a_name() {
        const FOREIGN: &str = "f0e1d2c3-0000-4000-8000-00000000000f";
        let grant = |context: &str| {
            CrewCommand::Grants(GrantCommand::Grant {
                session: SESSION.into(),
                channel: "methods".into(),
                context_channels: vec![context.to_owned()],
            })
        };
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(&api, grant(FOREIGN))
            .await
            .expect_err("not one of yours");
        assert_eq!(
            message(&error),
            format!("No channel you're in has the ID {FOREIGN}.")
        );
        assert_eq!(error_code(&error).as_deref(), Some("unknown_name"));
        assert!(
            !fake.sent().iter().any(|sent| sent.path.ends_with("/grant")),
            "nothing was asked of the daemon"
        );

        // An ID of one of their channels goes through.
        let granting = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/grant") {
                return Ok(json!({"session_id": SESSION, "run_id": "r"}));
            }
            standard(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Text, granting);
        run(&api, grant(GENERAL)).await.expect("one of theirs");
        assert!(fake.sent().iter().any(|sent| sent.path.ends_with("/grant")));

        // A snapshot that leaves channels out cannot prove the ID absent.
        let partial = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                let mut snapshot = snapshot();
                snapshot["totals"] = json!({"channels": 3});
                return Ok(snapshot);
            }
            granting(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Text, partial);
        run(&api, grant(FOREIGN)).await.expect("left to the broker");
        assert!(fake.sent().iter().any(|sent| sent.path.ends_with("/grant")));

        // A host may archive a channel they are not in, by its ID.
        let (api, fake) = api_with(OutputFormat::Text, standard);
        run(
            &api,
            CrewCommand::Channels(ChannelCommand::Archive {
                channel: FOREIGN.into(),
                yes: true,
            }),
        )
        .await
        .expect("left to the broker");
        assert!(fake.broker_call("channel.archive").is_some());
    }

    #[tokio::test]
    async fn a_daemon_without_the_resolver_is_told_to_restart_and_ids_still_work() {
        let old = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/resolve" {
                return Err(refuse(404, None, "Request refused"));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, old);
        let error = run(&api, history("methods"))
            .await
            .expect_err("names need the resolver");
        assert_eq!(message(&error), RESTART_FOR_NAMES);
        run(&api, history(METHODS))
            .await
            .expect("an ID needs no resolver");

        let error = select_connection(&api.client, "UCSF HPC")
            .await
            .expect_err("a connection name needs the resolver");
        assert_eq!(message(&error), RESTART_FOR_NAMES);
        assert_eq!(
            select_connection(&api.client, CONNECTION)
                .await
                .expect("a connection ID needs no resolver"),
            CONNECTION
        );
    }

    #[tokio::test]
    async fn a_connection_name_is_resolved_by_the_daemon() {
        let (api, fake) = api_with(OutputFormat::Json, standard);
        assert_eq!(
            select_connection(&api.client, " UCSF HPC ")
                .await
                .expect("a saved connection's name"),
            CONNECTION
        );
        assert_eq!(
            fake.resolve_bodies(),
            [json!({"connection": "UCSF HPC", "selectors": []})]
        );
        let error = select_connection(&api.client, "Elsewhere")
            .await
            .expect_err("an unknown connection");
        assert!(message(&error).contains("No saved Crew connection is named “Elsewhere”"));
    }

    #[tokio::test]
    async fn a_crew_refusal_is_never_mistaken_for_an_old_daemon() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/invitation") {
                return Err(refuse(
                    404,
                    Some("crew_connection_not_found"),
                    "This computer has no saved Crew connection with that ID.",
                ));
            }
            if path == "/crew/connections/from-invitation" {
                return Err(refuse(405, None, "Request refused"));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let error = run(
            &api,
            CrewCommand::Connections(ConnectionCommand::Invitation { invitee: None }),
        )
        .await
        .expect_err("refused");
        assert_eq!(
            message(&error),
            "Daemon returned 404: This computer has no saved Crew connection with that ID."
        );

        let file = tempfile::NamedTempFile::new().expect("temp file");
        std::fs::write(file.path(), "brcrew1:abc").expect("write invitation");
        let error = run(
            &api,
            CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(join_args(
                file.path(),
            )))),
        )
        .await
        .expect_err("an old daemon");
        assert_eq!(message(&error), RESTART_FOR_JOINING);
    }

    fn revoke_with(answer: fn() -> Result<Value>) -> (Api, Arc<FakeDaemon>) {
        api_with(
            OutputFormat::Text,
            move |method: &str, path: &str, body: Option<&Value>| {
                if path.ends_with(&format!("/sessions/{SESSION}/revoke")) {
                    return answer();
                }
                standard(method, path, body)
            },
        )
    }

    fn revoke_command() -> CrewCommand {
        CrewCommand::Grants(GrantCommand::Revoke {
            session: SESSION.into(),
            reads: false,
        })
    }

    #[tokio::test]
    async fn an_unconfirmed_revoke_says_so_and_exits_non_zero() {
        let (api, fake) = revoke_with(|| {
            Err(refuse(
                503,
                Some("crew_revocation_unconfirmed"),
                "Stopped on this device. The workspace has not confirmed yet; reconnect and retry.",
            ))
        });
        let error = run(&api, revoke_command())
            .await
            .expect_err("a 503 is not success");
        // The daemon's own sentence (`REVOCATION_UNCONFIRMED_MESSAGE`), word for word, then
        // where this terminal sees that it has.
        let profile = include_str!("../../../../biorouter-server/src/routes/crew_profile.rs");
        let daemon = profile
            .split("REVOCATION_UNCONFIRMED_MESSAGE: &str = \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("the daemon's sentence");
        assert_eq!(
            message(&error),
            format!("{daemon} biorouter crew grants list shows when it has.")
        );
        assert_eq!(
            error_code(&error).as_deref(),
            Some("crew_revocation_unconfirmed")
        );
        let revoke = fake
            .sent()
            .into_iter()
            .find(|sent| sent.path.ends_with("/revoke"))
            .expect("revoke sent");
        assert_eq!(
            (revoke.method.as_str(), revoke.body),
            ("POST", None),
            "the route takes no body"
        );
        let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
        assert!(
            !shown.contains("req-1"),
            "the retry is the same command: {shown}"
        );

        // A 2xx is success only when it says the workspace confirmed.
        let (api, _) = revoke_with(|| {
            Ok(
                json!({"revoked": true, "session_id": SESSION, "remote_revocation_confirmed": false}),
            )
        });
        let error = run(&api, revoke_command()).await.expect_err("unconfirmed");
        assert!(message(&error).starts_with("Stopped on this computer."));

        let (api, _) = revoke_with(|| Ok(json!({})));
        let error = run(&api, revoke_command()).await.expect_err("not revoked");
        assert!(message(&error).starts_with("Not revoked. This chat can still read and post."));

        let (api, _) = revoke_with(|| {
            Err(refuse(
                404,
                Some("crew_grant_not_found"),
                "No Crew grant for this session.",
            ))
        });
        let error = run(&api, revoke_command()).await.expect_err("no grant");
        assert_eq!(
            message(&error),
            "Daemon returned 404: No Crew grant for this session."
        );
    }

    #[tokio::test]
    async fn a_confirmed_revoke_succeeds() {
        let (api, _) = revoke_with(|| {
            Ok(
                json!({"revoked": true, "session_id": SESSION, "run_id": "r", "remote_revocation_confirmed": true, "run": {}, "task_status": "cancelled"}),
            )
        });
        assert_eq!(
            said(run(&api, revoke_command()).await.expect("revoked")),
            [
                "Access revoked. Chat 20260924_2 can't use Crew until you grant access again, or start a new chat.",
                "Its task was stopped."
            ]
        );
    }

    #[tokio::test]
    async fn revoking_by_name_needs_the_username_again_without_a_terminal() {
        let revoke = |confirm: Option<&str>| {
            CrewCommand::Enroll(EnrollmentCommand::Revoke {
                member: "@bob".into(),
                confirm: confirm.map(str::to_owned),
            })
        };
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(&api, revoke(None))
            .await
            .expect_err("no terminal, no --confirm");
        assert!(message(&error).contains("confirm with --confirm @bob"));
        let error = run(&api, revoke(Some("@carol")))
            .await
            .expect_err("the wrong person");
        assert_eq!(
            message(&error),
            "Not revoked: --confirm @carol doesn't match @bob."
        );
        assert!(fake.broker_call("enrollment.revoke").is_none());

        let lines = said(
            run(&api, revoke(Some("bob")))
                .await
                .expect("confirmed without the @"),
        );
        assert_eq!(
            fake.broker_call("enrollment.revoke").expect("revoked"),
            json!({"principal_id": BOB, "expected_username": "bob", "idempotency_key": "req-1"})
        );
        assert_eq!(
            lines,
            ["Revoked \"Bob Lee\" (@bob). Their membership, computers and agent grants no longer work."]
        );

        assert_eq!(
            revoke_confirmation("bob", "Bob Lee (@bob)", None, true).expect("asks"),
            Confirmation::Ask(
                "Revoke Bob Lee (@bob)? Their membership, computers and agent grants stop working. Type @bob to confirm:".into()
            )
        );
        assert_eq!(
            revoke_confirmation("bob", "x", Some(" @bob "), false).expect("confirmed"),
            Confirmation::Confirmed
        );
    }

    #[tokio::test]
    async fn mark_read_without_a_cursor_uses_the_newest_message() {
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let lines = said(
            run(
                &api,
                CrewCommand::Channels(ChannelCommand::MarkRead {
                    channel: "#methods".into(),
                    cursor: None,
                }),
            )
            .await
            .expect("mark-read"),
        );
        assert_eq!(
            fake.broker_call("messages.history").expect("newest"),
            json!({"channel_id": METHODS, "latest": true, "limit": 1})
        );
        assert_eq!(
            fake.broker_call("channel.read").expect("read"),
            json!({"channel_id": METHODS, "sequence": "m-9", "idempotency_key": "req-1"})
        );
        assert_eq!(lines, ["Marked #methods as read."]);
    }

    /// MSG2-N5, CLIDOCS-F1: the resolver labels an archived channel `#archive-me · archived`
    /// for lists; a sentence names it bare, never repeating its status, and never isolated
    /// because of the separator: in text and in JSON's `error`.
    #[tokio::test]
    async fn an_archived_channel_is_named_bare_in_sentences() {
        const ARCHIVED: &str = "c4a77e10-0000-4000-8000-00000000000a";
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/resolve" {
                let body = body.expect("resolve body");
                let results: Vec<Value> = body["selectors"]
                    .as_array()
                    .expect("selectors")
                    .iter()
                    .map(|selector| json!({"status": "resolved", "kind": "channel", "text": selector["text"], "id": ARCHIVED, "label": "#archive-me · archived"}))
                    .collect();
                return Ok(json!({"connection": null, "results": results}));
            }
            match body.and_then(|body| body["method"].as_str()) {
                Some("workspace.snapshot") => {
                    let mut snapshot = snapshot();
                    snapshot["channels"].as_array_mut().expect("channels").push(json!({"id": ARCHIVED, "team_id": TEAM, "name": "archive-me", "classification": "restricted", "archived": true}));
                    Ok(snapshot)
                }
                Some("message.post" | "channel.rename") => Err(refuse_broker(
                    "channel_archived",
                    "channel_archived: channel is read-only",
                )),
                _ => standard(method, path, body),
            }
        };
        let send = CrewCommand::Send(SendArgs {
            channel: "archive-me".into(),
            text: Some("hi".into()),
            input: None,
            attachments: Vec::new(),
            references: Vec::new(),
        });
        let rename = CrewCommand::Channels(ChannelCommand::Rename {
            channel: "archive-me".into(),
            name: "renamed".into(),
        });
        for (name, command) in [("send", send), ("rename", rename)] {
            let (api, _) = api_with(OutputFormat::Json, handler);
            let error = run(&api, command).await.expect_err(name);
            let text = safe_lines(&error_text(&error));
            assert_eq!(
                text, "#archive-me is archived, so it's read-only.",
                "{name}"
            );
            assert!(!text.contains('\u{2068}'), "{name}: {text}");
            let body = failure_body(&error, &text, "req-1");
            assert_eq!(body["error"], "#archive-me is archived, so it's read-only.");
        }
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Channels(ChannelCommand::MarkRead {
                    channel: "archive-me".into(),
                    cursor: None,
                }),
            )
            .await
            .expect("mark-read"),
        );
        assert_eq!(lines, ["Marked #archive-me as read."]);
    }

    #[tokio::test]
    async fn create_and_rename_echo_the_name_the_workspace_stored() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match body.and_then(|body| body["method"].as_str()) {
                Some("channel.create") => Ok(
                    json!({"id": "c-new", "team_id": TEAM, "name": "data-analysis", "classification": "restricted"}),
                ),
                Some("team.rename") => {
                    Ok(json!({"id": TEAM, "name": "Analysis Lab 2", "general_channel_id": GENERAL}))
                }
                Some("workspace.rename") => Ok(json!({"id": "w", "name": "lab2"})),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Channels(ChannelCommand::Create {
                    name: "Data Analysis".into(),
                    team: "analysis-lab".into(),
                    classification: Classification::Restricted,
                }),
            )
            .await
            .expect("create"),
        );
        assert_eq!(
            fake.broker_call("channel.create").expect("create")["team_id"],
            TEAM
        );
        assert_eq!(
            lines,
            ["Created #data-analysis in Analysis Lab. Channel names are lowercase with dashes, so “Data Analysis” was saved as #data-analysis."]
        );
        let lines = said(
            run(
                &api,
                CrewCommand::Teams(TeamCommand::Rename {
                    team: "Analysis Lab".into(),
                    name: "Analysis Lab 2".into(),
                }),
            )
            .await
            .expect("rename team"),
        );
        assert_eq!(lines, ["Renamed Analysis Lab to Analysis Lab 2."]);
        let lines = said(
            run(
                &api,
                CrewCommand::Workspace(WorkspaceCommand::Rename {
                    name: "lab2".into(),
                }),
            )
            .await
            .expect("rename workspace"),
        );
        assert_eq!(lines, ["Renamed the workspace to lab2."]);
    }

    fn invitation(id: &str, kind: &str, target: &str, team: Option<&str>, expired: bool) -> Value {
        json!({
            "id": id, "kind": kind, "target_id": "t", "principal_id": ALICE, "inviter_id": BOB,
            "expires_at": 4_000_000_000_i64, "expired": expired,
            "target_name": target, "team_name": team,
            "inviter": {"username": "bob", "display_name": "Bob Lee"}
        })
    }

    fn with_invitations(
        invitations: Value,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                let mut snapshot = snapshot();
                snapshot["invitations"] = invitations.clone();
                return Ok(snapshot);
            }
            standard(method, path, body)
        }
    }

    #[tokio::test]
    async fn accepting_needs_no_argument_when_one_invitation_is_pending() {
        let accept = |invitation: Option<&str>| {
            CrewCommand::Invites(InvitationCommand::Accept {
                invitation: invitation.map(str::to_owned),
            })
        };
        let pending = json!([
            invitation("i-1", "team", "Analysis Lab", None, false),
            invitation("i-old", "team", "Old Lab", None, true),
            // Someone else's invitation, which the host's snapshot also lists.
            {"id": "i-other", "kind": "team", "target_id": "t", "principal_id": BOB, "inviter_id": ALICE, "expires_at": 4_000_000_000_i64}
        ]);
        let (api, fake) = api_with(OutputFormat::Text, with_invitations(pending));
        let lines = said(run(&api, accept(None)).await.expect("the only one"));
        assert_eq!(
            fake.broker_call("invitation.accept").expect("accepted"),
            json!({"invitation_id": "i-1", "idempotency_key": "req-1"})
        );
        assert_eq!(lines, ["Joined Analysis Lab."]);

        let two = json!([
            invitation("i-1", "team", "Analysis Lab", None, false),
            invitation("i-2", "channel", "methods", Some("Analysis Lab"), false)
        ]);
        let (api, fake) = api_with(OutputFormat::Text, with_invitations(two.clone()));
        let error = run(&api, accept(None)).await.expect_err("which one?");
        assert_eq!(
            message(&error),
            "You have 2 invitations. Name the one to accept:\n  Analysis Lab — biorouter crew invites accept analysis-lab\n  #methods in Analysis Lab — biorouter crew invites accept analysis-lab/methods"
        );
        assert!(fake.broker_call("invitation.accept").is_none());

        let (api, fake) = api_with(OutputFormat::Text, with_invitations(two));
        run(&api, accept(Some("analysis-lab/#methods")))
            .await
            .expect("by name");
        assert_eq!(
            fake.broker_call("invitation.accept").expect("accepted")["invitation_id"],
            "i-2"
        );

        let (api, _) = api_with(OutputFormat::Text, with_invitations(json!([])));
        let error = run(&api, accept(None)).await.expect_err("none");
        assert_eq!(message(&error), "You have no pending invitations.");
    }

    fn join_args(path: &Path) -> JoinInvitationArgs {
        JoinInvitationArgs {
            input: path.to_path_buf(),
            preview: false,
            yes: true,
            username: Some("@bob".into()),
            mode: None,
            institution_id: None,
            name: None,
            ssh_target: None,
            port: None,
            identity_file: None,
            proxy_jump: None,
            remote_root: None,
            remote_execution: false,
            preparation_id: None,
            replace: false,
        }
    }

    fn preview(missing: &[&str]) -> Value {
        json!({"preview": {
            "source": "invitation", "workspace_id": "w", "workspace_label": "lab",
            "workspace_name": "lab", "host_username": "alice", "host_display_name": "Alice Chen",
            "workspace_mode": "private", "workspace_institution_id": "ucsf",
            "server": "hpc.ucsf.edu", "fingerprint": "3F2A 9C1E 77B0 D4E1", "username": "bob",
            "mode": "private", "institution_id": "ucsf", "mode_differs": false, "name": "lab",
            "missing": missing
        }})
    }

    #[tokio::test]
    async fn joining_by_invitation_previews_then_saves_with_the_choices_made() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/connections/from-invitation" {
                return Ok(if body.expect("body")["preview"] == true {
                    preview(&[])
                } else {
                    json!({"connection": {"id": CONNECTION, "name": "lab"}})
                });
            }
            standard(method, path, body)
        };
        let file = tempfile::NamedTempFile::new().expect("temp file");
        std::fs::write(
            file.path(),
            "Join lab on Crew.\nIn Biorouter, open Crew …\nbrcrew1:abc\n",
        )
        .expect("write invitation");
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(join_args(
                    file.path(),
                )))),
            )
            .await
            .expect("saved"),
        );
        let bodies: Vec<Value> = fake
            .sent()
            .into_iter()
            .filter(|sent| sent.path == "/crew/connections/from-invitation")
            .filter_map(|sent| sent.body)
            .collect();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0]["preview"], true);
        assert_eq!(bodies[1]["preview"], false);
        assert_eq!(bodies[1]["username"], "bob");
        assert!(bodies[1]["invitation"]
            .as_str()
            .expect("pasted")
            .contains("brcrew1:abc"));
        assert!(bodies[1].get("advanced").is_none());
        assert!(lines.contains(&"  Hosted by \"Alice Chen\" (@alice) on hpc.ucsf.edu".to_owned()));
        assert!(lines.contains(&"  Workspace privacy: Private · ucsf".to_owned()));
        assert!(lines.contains(&"  You'll join as Private · ucsf.".to_owned()));
        assert_eq!(
            &lines[lines.len() - 3..],
            [
                "Saved lab.",
                "Next: biorouter crew --connection lab setup (signs in, installs Crew in your account there if it's missing, and connects)",
                "Then: biorouter crew --connection lab join"
            ]
        );

        // Without --yes and without a terminal to ask in, nothing is saved.
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let mut args = join_args(file.path());
        args.yes = false;
        let error = run(
            &api,
            CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(args))),
        )
        .await
        .expect_err("no confirmation");
        assert!(message(&error).starts_with("Add --yes"));
        assert_eq!(
            fake.sent()
                .iter()
                .filter(|sent| sent.path == "/crew/connections/from-invitation")
                .count(),
            1,
            "only the preview"
        );

        let missing = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/connections/from-invitation" {
                return Ok(preview(&["username", "institution"]));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, missing);
        let error = run(
            &api,
            CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(join_args(
                file.path(),
            )))),
        )
        .await
        .expect_err("missing choices");
        assert_eq!(
            message(&error),
            "Saving this invitation needs your username on the server (--username), an institution for a Private connection (--institution)."
        );
    }

    /// SC2-N1: someone else's invitation is flagged in the preview and on a `--yes` save, a
    /// connection it left behind is replaced only with `--replace`, and a save refused because
    /// the workspace is already saved names the terminal's commands, keeping the daemon's code.
    #[tokio::test]
    async fn join_invitation_warns_about_another_account_and_replaces_only_when_asked() {
        const OLD: &str = "c0ffee00-0000-4000-8000-00000000000b";
        let saves = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let handler = {
            let saves = std::sync::Arc::clone(&saves);
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path == "/crew/connections/from-invitation" {
                    let body = body.expect("body");
                    if body["preview"] == true {
                        let mut answer = preview(&[]);
                        answer["preview"]["server"] = json!("44.246.189.59");
                        answer["preview"]["server_label"] = json!("lab-ubuntu");
                        answer["preview"]["login_mismatch"] =
                            json!({"config_user": "crew_trent", "invitee": "crew_bob"});
                        answer["preview"]["replaceable_connection_id"] = json!(OLD);
                        return Ok(answer);
                    }
                    saves.lock().expect("saves").push(body.clone());
                    if body.get("replace").is_none() {
                        return Err(FakeRefusal {
                            status: 409,
                            code: Some("crew_connection_exists".into()),
                            broker_code: None,
                            institution_refusal: None,
                            connection_institution: None,
                            message: "This computer already has “chen-lab” for this workspace, signing in as another account, and it has never connected. Replace it with this invitation, or change it in its connection settings.".into(),
                            detail: None,
                            modes: None,
                            fields: json!({"connection_id": OLD}).as_object().cloned().expect("object"),
                        }
                        .into());
                    }
                    return Ok(json!({"connection": {"id": CONNECTION, "name": "lab"}}));
                }
                if (method, path) == ("GET", "/crew/connections") {
                    return Ok(
                        json!({"connections": [{"id": OLD, "name": "chen-lab", "ssh_target": "crew_bob@44.246.189.59", "workspace_id": "w", "status": "disconnected"}]}),
                    );
                }
                standard(method, path, body)
            }
        };
        let file = tempfile::NamedTempFile::new().expect("temp file");
        std::fs::write(file.path(), "brcrew1:abc\n").expect("write invitation");
        let join = |replace: bool| {
            let mut args = join_args(file.path());
            args.username = None;
            args.replace = replace;
            CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(args)))
        };

        // Without --replace the save is refused, in the terminal's words.
        let (api, _) = api_with(OutputFormat::Text, handler.clone());
        let error = run(&api, join(false)).await.expect_err("already saved");
        let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
        assert_eq!(
            shown,
            "This computer already has chen-lab for this workspace, signing in as another account, and it has never connected. Run it again with --replace, or remove it with biorouter crew --connection chen-lab connections remove."
        );
        assert!(!shown.contains("connection settings"), "{shown}");
        assert_eq!(
            error_code(&error).as_deref(),
            Some("crew_connection_exists")
        );
        assert!(saves.lock().expect("saves")[0].get("replace").is_none());

        // With --replace, the preview's connection is named, and the save replaces it.
        let (api, _) = api_with(OutputFormat::Text, handler.clone());
        let lines = said(run(&api, join(true)).await.expect("replaced"));
        assert_eq!(saves.lock().expect("saves")[1]["replace"], OLD);
        assert!(
            lines.contains(&"  Hosted by \"Alice Chen\" (@alice) on lab-ubuntu".to_owned()),
            "{lines:#?}"
        );
        assert!(
            lines.contains(&"  This invitation is for @crew_bob, but this computer signs in to lab-ubuntu as crew_trent. Ask your host for your own invitation.".to_owned()),
            "--yes still prints the warning: {lines:#?}"
        );
        assert!(lines.contains(&"  Saving replaces chen-lab, which signs in as another account and has never connected. Its key is deleted.".to_owned()), "{lines:#?}");
        assert!(
            !lines.iter().any(|line| line.contains("44.246.189.59")),
            "{lines:#?}"
        );

        // A preview without --replace says it can be replaced.
        let (api, _) = api_with(OutputFormat::Text, handler.clone());
        let mut args = join_args(file.path());
        args.yes = false;
        args.preview = true;
        args.username = None;
        let lines = said(
            run(
                &api,
                CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(args))),
            )
            .await
            .expect("previewed"),
        );
        assert!(lines.contains(&"  This computer already has chen-lab for this workspace, signing in as another account, and it has never connected. Add --replace to save this invitation in its place.".to_owned()), "{lines:#?}");

        // --replace with nothing to replace is a usage refusal, and nothing is saved.
        let (api, fake) = api_with(
            OutputFormat::Text,
            |method: &str, path: &str, body: Option<&Value>| {
                if path == "/crew/connections/from-invitation" {
                    return Ok(preview(&[]));
                }
                standard(method, path, body)
            },
        );
        let error = run(&api, join(true)).await.expect_err("nothing to replace");
        assert_eq!(error_code(&error).as_deref(), Some(NOTHING_TO_REPLACE));
        assert!(failure(&error, OutputFormat::Text, "req-1", false)
            .downcast_ref::<NeedsTerminal>()
            .is_some());
        assert_eq!(
            fake.sent()
                .iter()
                .filter(|sent| sent.path == "/crew/connections/from-invitation")
                .count(),
            1,
            "only the preview"
        );

        // The workspace already saved under the login saving would use.
        let existing = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/connections/from-invitation" {
                if body.expect("body")["preview"] == true {
                    let mut answer = preview(&[]);
                    answer["preview"]["existing_connection_id"] = json!(CONNECTION);
                    return Ok(answer);
                }
                return Err(FakeRefusal {
                    status: 409,
                    code: Some("crew_connection_exists".into()),
                    broker_code: None,
                    institution_refusal: None,
                    connection_institution: None,
                    message: "This computer already has “UCSF HPC” for this workspace. Change it in its connection settings instead.".into(),
                    detail: None,
                    modes: None,
                    fields: json!({"connection_id": CONNECTION}).as_object().cloned().expect("object"),
                }
                .into());
            }
            standard(method, path, body)
        };
        // T3-CLI-4: the daemon refuses it only because a compared setting differs, so the
        // terminal says nothing was saved and names every way on, `join` only as one of them.
        let (api, _) = api_with(OutputFormat::Text, existing);
        let error = run(&api, join(false)).await.expect_err("already saved");
        let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
        assert_eq!(
            shown,
            "This workspace is already saved as UCSF HPC with a different server login, port, key file, jump host or privacy, so nothing was saved.\n  To compare them: biorouter crew --connection 'UCSF HPC' connections show\n  To give it this invitation's privacy: biorouter crew --connection 'UCSF HPC' privacy set-personal private --institution ucsf\n  To change its server login, port, key file or jump host: biorouter crew --connection 'UCSF HPC' connections update FILE\n  If it has not joined yet, remove it and save this invitation again: biorouter crew --connection 'UCSF HPC' connections remove\n  To use it as it is: biorouter crew --connection 'UCSF HPC' join"
        );
        assert!(!shown.contains("finish joining"), "{shown}");
        assert!(!shown.contains("connection settings"), "{shown}");
        assert_eq!(
            error_code(&error).as_deref(),
            Some("crew_connection_exists")
        );
        // JSON keeps the daemon's code and the connection it named beside the same words.
        let (api, _) = api_with(OutputFormat::Json, existing);
        let error = run(&api, join(false)).await.expect_err("already saved");
        let body = failure_body(&error, &safe_lines(&error_text(&error)), "req-1");
        assert_eq!(body["code"], "crew_connection_exists");
        assert_eq!(body["connection_id"], CONNECTION);
        assert_eq!(body["error"], shown);

        // The privacy line names the privacy the invitation would save: a Public choice, and a
        // hostile institution quoted for the shell with its controls escaped.
        let with_privacy = |mode: &str, institution: Option<&str>| {
            let mut answer = preview(&[]);
            answer["preview"]["mode"] = json!(mode);
            answer["preview"]["institution_id"] = json!(institution);
            set_personal_words(&answer["preview"])
        };
        assert_eq!(with_privacy("public", None), "privacy set-personal public");
        assert_eq!(
            with_privacy("private", Some("  ")),
            "privacy set-personal private"
        );
        assert_eq!(
            with_privacy("private", Some("u c\u{1b}[31m")),
            "privacy set-personal private --institution 'u c\\u{1b}[31m'"
        );
        assert_eq!(with_privacy("secret", None), "privacy set-personal MODE");
        let (api, _) = api_with(OutputFormat::Text, existing);
        let mut args = join_args(file.path());
        args.yes = false;
        args.preview = true;
        let lines = said(
            run(
                &api,
                CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(args))),
            )
            .await
            .expect("previewed"),
        );
        assert!(lines.contains(&"  This computer already has this workspace as UCSF HPC; saving again keeps that connection if its settings match.".to_owned()), "{lines:#?}");
    }

    /// SETUPHPC2-F-C: a route to this machine says so in the preview; one through a jump host
    /// or to another server does not.
    #[test]
    fn a_same_host_route_is_said_in_the_preview() {
        let mut answer = preview(&[]);
        answer["preview"]["ssh_target"] = json!("crew_iris@localhost");
        answer["preview"]["server_label"] = json!("localhost");
        let lines = invitation_summary(&answer["preview"], false);
        assert!(
            lines.contains(&"  Crew will connect to this machine (localhost).".to_owned()),
            "{lines:#?}"
        );
        answer["preview"]["proxy_jump"] = json!("bastion");
        assert!(!invitation_summary(&answer["preview"], false)
            .iter()
            .any(|line| line.contains("this machine")));
        answer["preview"]["proxy_jump"] = Value::Null;
        answer["preview"]["ssh_target"] = json!("crew_iris@hpc.ucsf.edu");
        assert!(!invitation_summary(&answer["preview"], false)
            .iter()
            .any(|line| line.contains("this machine")));
    }

    /// SF2-N3, CLIDOCS-F5, CLIDOCS-F12: `privacy show` says the privacy in force (`effective_mode`
    /// in JSON), lists channels in the channels-list order, and while disconnected prints the
    /// connection's own setting and says the workspace's cannot be checked, rather than failing.
    #[tokio::test]
    async fn privacy_show_says_the_privacy_in_force_online_and_offline() {
        let online = |own: &'static str| {
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if (method, path) == ("GET", "/crew/connections") {
                    return Ok(
                        json!({"connections": [{"id": CONNECTION, "name": "UCSF HPC", "ssh_target": "bob@hpc", "workspace_id": "w", "status": "connected", "mode": own, "institution_id": "ucsf", "policy_epoch": 2}]}),
                    );
                }
                if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                    let mut snapshot = snapshot();
                    // The broker lists them in no order a reader expects.
                    snapshot["channels"] = json!([
                        {"id": METHODS, "team_id": TEAM, "name": "methods", "classification": "restricted"},
                        {"id": "c4a77e10-0000-4000-8000-00000000000c", "team_id": TEAM, "name": "random", "classification": "public_safe"},
                        {"id": GENERAL, "team_id": TEAM, "name": "general", "classification": "restricted"}
                    ]);
                    return Ok(snapshot);
                }
                standard(method, path, body)
            }
        };
        let (api, _) = api_with(OutputFormat::Json, online("public"));
        let Reply::Show(value, options) = run(&api, CrewCommand::Privacy(PrivacyCommand::Show))
            .await
            .expect("shown")
        else {
            panic!("a value");
        };
        assert_eq!(
            value["effective_mode"], "private",
            "the workspace is Private"
        );
        let order: Vec<&str> = value["channels"]
            .as_array()
            .expect("channels")
            .iter()
            .filter_map(|channel| channel["name"].as_str())
            .collect();
        assert_eq!(order, ["general", "methods", "random"]);
        let text = output::render_text(&value, &options);
        assert!(
            text.starts_with("Privacy: Private (lab is Private for everyone)"),
            "{text}"
        );

        for (own, effective, first) in [
            ("private", json!("private"), "Privacy: Private"),
            (
                "public",
                Value::Null,
                "Privacy: can't be checked while disconnected",
            ),
        ] {
            let offline = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if (method, path) == ("GET", "/crew/connections") {
                    return Ok(
                        json!({"connections": [{"id": CONNECTION, "name": "UCSF HPC", "ssh_target": "bob@hpc", "workspace_id": "w", "status": "disconnected", "mode": own, "institution_id": "ucsf", "policy_epoch": 2}]}),
                    );
                }
                if path.ends_with("/request") {
                    return Err(refuse(409, Some(NOT_CONNECTED), LEGACY_DISCONNECTED));
                }
                standard(method, path, body)
            };
            let (api, _) = api_with(OutputFormat::Json, offline);
            let Reply::Show(value, options) = run(&api, CrewCommand::Privacy(PrivacyCommand::Show))
                .await
                .expect("shown offline")
            else {
                panic!("a value");
            };
            assert_eq!(value["effective_mode"], effective, "{own}");
            assert_eq!(value["personal_mode"], own);
            assert!(value["workspace"].is_null(), "{value}");
            let text = output::render_text(&value, &options);
            assert!(text.starts_with(first), "{own}: {text}");
            assert!(
                text.contains("Workspace: can't be checked while disconnected"),
                "{own}: {text}"
            );
            assert!(text.contains("Your connection: "), "{text}");
        }
        // An older daemon's untyped refusal is the same fact.
        let older = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/request") {
                return Err(refuse(
                    400,
                    Some("crew_request_refused"),
                    LEGACY_DISCONNECTED,
                ));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, older);
        run(&api, CrewCommand::Privacy(PrivacyCommand::Show))
            .await
            .expect("shown offline");
    }

    /// SC2-N5: a connected connection the host has not let in reads "Not joined yet", in
    /// the list and in `connections show`; a member's reads Connected. The JSON says `joined`.
    #[tokio::test]
    async fn a_connection_that_has_not_joined_reads_not_joined_yet() {
        for (state, word) in [("invited", "Not joined yet"), ("joined", "Connected")] {
            let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with("/join") && method == "GET" {
                    return Ok(json!({"status": state}));
                }
                standard(method, path, body)
            };
            let (api, fake) = api_with(OutputFormat::Text, handler);
            let listed = said(run(&api, CrewCommand::Status).await.expect("status"));
            assert!(
                listed[0].contains(&format!("bob@hpc · {word} · ")),
                "{listed:#?}"
            );
            if state == "invited" {
                assert!(
                    fake.broker_calls().is_empty(),
                    "a non-member's workspace is not read"
                );
            }
            let (api, _) = api_with(OutputFormat::Json, handler);
            let Reply::Show(value, _) = run(&api, CrewCommand::Status).await.expect("status")
            else {
                panic!("a value");
            };
            assert_eq!(value["connections"][0]["joined"], state == "joined");
            let (api, _) = api_with(OutputFormat::Text, handler);
            let shown = said(
                run(&api, CrewCommand::Connections(ConnectionCommand::Show))
                    .await
                    .expect("shown"),
            );
            assert!(
                shown[0].contains(&format!("  Status: {word}")),
                "{shown:#?}"
            );
        }
    }

    /// RES2-N2: a connection whose workspace server has stopped saving says so in `status` and
    /// `connections show`, and tells its host what to run; nothing is said while it saves.
    #[tokio::test]
    async fn a_server_that_stopped_saving_is_said_before_anyone_writes() {
        let stopped = |host: bool| {
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                match (method, path) {
                    ("GET", "/crew/connections") => {
                        return Ok(json!({"connections": [{
                            "id": CONNECTION, "name": "UCSF HPC", "ssh_target": "bob@hpc",
                            "server_label": "hpc", "workspace_id": "w", "status": "connected",
                            "mode": "private",
                            "server_storage": {"state": "storage_failed", "code": "storage_full", "since": 1_700_000_000}
                        }]}));
                    }
                    (_, path) if path.ends_with("/join") => return Ok(json!({"status": "joined"})),
                    _ => {}
                }
                if !host
                    && body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot")
                {
                    let mut snapshot = snapshot();
                    snapshot["actor"] = json!({"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001});
                    return Ok(snapshot);
                }
                standard(method, path, body)
            }
        };
        let (api, _) = api_with(OutputFormat::Text, stopped(true));
        let shown = said(run(&api, CrewCommand::Status).await.expect("status")).join("\n");
        assert!(
            shown.contains(&format!("\n  {}", output::SERVER_STOPPED_SAVING)),
            "{shown}"
        );
        assert!(shown.contains("  You host this workspace. Free space on hpc, then restart Crew there: biorouter-crew stop, then biorouter-crew start, each with this workspace's --state-dir."), "{shown}");
        let (api, _) = api_with(OutputFormat::Text, stopped(false));
        let shown = said(
            run(&api, CrewCommand::Connections(ConnectionCommand::Show))
                .await
                .expect("shown"),
        )
        .join("\n");
        assert!(shown.contains(output::SERVER_STOPPED_SAVING), "{shown}");
        assert!(!shown.contains("You host"), "a member: {shown}");
        // A server that saves (or an older daemon that does not say) adds nothing.
        let (api, _) = api_with(OutputFormat::Text, standard);
        let shown = said(run(&api, CrewCommand::Status).await.expect("status")).join("\n");
        assert!(!shown.contains("stopped saving"), "{shown}");
    }

    /// SETUPHPC2-F-A: a refused connect to a login on this machine says what a member on the
    /// server itself must fix, with the code and OpenSSH's words, in `connect` and `join`; a
    /// login elsewhere keeps the ordinary sentences.
    #[tokio::test]
    async fn a_same_host_connect_failure_says_what_to_fix_on_this_machine() {
        let refusing = |target: &'static str, code: &'static str| {
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                match (method, path) {
                    ("GET", "/crew/connections") => {
                        return Ok(
                            json!({"connections": [{"id": CONNECTION, "name": "patel-hpc", "ssh_target": target, "workspace_id": "w", "status": "disconnected"}]}),
                        );
                    }
                    (_, path) if path.ends_with("/connect") => {
                        return Err(FakeRefusal {
                            status: 400,
                            code: Some(code.into()),
                            broker_code: None,
                            institution_refusal: None,
                            connection_institution: None,
                            message: "Couldn't sign in as crew_iris on this machine.".into(),
                            detail: Some(
                                "crew_iris@localhost: Permission denied (publickey).".into(),
                            ),
                            modes: None,
                            fields: Default::default(),
                        }
                        .into());
                    }
                    (_, path) if path.ends_with("/join") => {
                        return Err(refuse(409, Some(NOT_CONNECTED), LEGACY_DISCONNECTED));
                    }
                    _ => {}
                }
                standard(method, path, body)
            }
        };
        let shown =
            |error: &anyhow::Error| failure(error, OutputFormat::Text, "req-1", false).to_string();
        let (api, _) = api_with(
            OutputFormat::Text,
            refusing("crew_iris@localhost", "crew_ssh_key_refused"),
        );
        let error = run(&api, CrewCommand::Connect).await.expect_err("refused");
        assert_eq!(
            shown(&error),
            "Couldn't sign in as crew_iris on this machine: add your public SSH key to your own ~/.ssh/authorized_keys, then connect again.\n  Code: crew_ssh_key_refused\n  Details: crew_iris@localhost: Permission denied (publickey)."
        );
        let body = failure_body(&error, &safe_lines(&error_text(&error)), "req-1");
        assert_eq!(body["code"], "crew_ssh_key_refused");
        assert_eq!(
            body["detail"],
            "crew_iris@localhost: Permission denied (publickey)."
        );

        let (api, _) = api_with(
            OutputFormat::Text,
            refusing("crew_iris@127.0.0.1", "crew_ssh_host_key_unknown"),
        );
        let error = run(&api, CrewCommand::Join(JoinArgs { no_wait: true }))
            .await
            .expect_err("refused");
        assert!(shown(&error).starts_with("127.0.0.1's host key isn't in your ~/.ssh/known_hosts yet. Add this server's own key (from /etc/ssh/ssh_host_ed25519_key.pub) to it, then connect again.\n  Code: crew_ssh_host_key_unknown"), "{}", shown(&error));

        // Another server keeps the sentence for a server someone else runs.
        let (api, _) = api_with(
            OutputFormat::Text,
            refusing("crew_iris@hpc.ucsf.edu", "crew_ssh_key_refused"),
        );
        let error = run(&api, CrewCommand::Connect).await.expect_err("refused");
        assert!(
            shown(&error).starts_with("The server refused this computer's SSH key."),
            "{}",
            shown(&error)
        );
        for target in ["localhost", "bob@LOCALHOST", "bob@[::1]", "bob@127.0.0.2"] {
            assert!(output::loopback_login(target).is_some(), "{target}");
        }
        for target in [
            "hpc",
            "bob@hpc.ucsf.edu",
            "bob@10.0.0.1",
            "localhost.example.org",
        ] {
            assert!(output::loopback_login(target).is_none(), "{target}");
        }
    }

    /// SF-F3: a host saving their own workspace reads host words in the preview, not an
    /// invitation to join; anyone else reads the invitation as before.
    #[test]
    fn a_host_saving_their_own_workspace_reads_host_words() {
        let preview = preview(&[]);
        let hosting = invitation_summary(&preview["preview"], true);
        assert_eq!(hosting[0], "Your workspace lab");
        assert!(hosting.contains(&"  You'll host it as Private · ucsf.".to_owned()));
        assert!(!hosting
            .iter()
            .any(|line| line.contains("Invitation to") || line.contains("You'll join")));
        let joining = invitation_summary(&preview["preview"], false);
        assert_eq!(joining[0], "Invitation to lab");
        assert!(joining.contains(&"  You'll join as Private · ucsf.".to_owned()));
    }

    /// SF-F3: `connections prepare` and `enroll prepare` are one command, used by a host before
    /// `biorouter-crew start` and by a joiner before `connections save`. Both print the same
    /// words, and those words tell each reader where the key and the preparation ID go,
    /// without sending either of them down the other's path.
    #[tokio::test]
    async fn both_prepare_commands_describe_the_key_for_a_host_and_a_joiner() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if (method, path) == ("POST", "/crew/devices/prepare") {
                return Ok(json!({
                    "preparation_id": "9e7a0000-0000-4000-8000-000000000009",
                    "public_key": "ab".repeat(32),
                    "device_id": "de71ce00-0000-4000-8000-00000000000a",
                }));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let connections = said(
            run(&api, CrewCommand::Connections(ConnectionCommand::Prepare))
                .await
                .expect("connections prepare"),
        );
        let enroll = said(
            run(&api, CrewCommand::Enroll(EnrollmentCommand::Prepare))
                .await
                .expect("enroll prepare"),
        );
        assert_eq!(connections, enroll, "the two names are one command");
        let text = connections.join("\n");
        for (use_, words) in [
            (
                "host: the key",
                "pass this key to biorouter-crew start --bootstrap-key",
            ),
            (
                "joiner: the key",
                "To join one, send it to the workspace's host.",
            ),
            (
                "host: the ID",
                "connections join-invitation --preparation-id when you host",
            ),
            (
                "joiner: the ID",
                "the descriptor for connections save when you join",
            ),
        ] {
            assert!(text.contains(words), "{use_}: {text}");
        }
        assert!(!text.contains("for hosting"), "{text}");
    }

    /// CLI-9, L5: the next steps after saving a connection: a host signs in, then sets the
    /// workspace up; a joiner sets Crew up in their own account (which signs in and connects),
    /// then joins; a connection already up skips the first step.
    #[test]
    fn the_next_step_after_saving_depends_on_hosting_and_connecting() {
        assert_eq!(
            next_steps("lab", true, false),
            [
                "Next: biorouter crew --connection lab auth",
                "Then: biorouter crew --connection lab workspace bootstrap"
            ]
        );
        assert_eq!(
            next_steps("UCSF HPC", false, false),
            [
                "Next: biorouter crew --connection 'UCSF HPC' setup (signs in, installs Crew in your account there if it's missing, and connects)",
                "Then: biorouter crew --connection 'UCSF HPC' join"
            ]
        );
        assert_eq!(
            next_steps("lab", false, true),
            ["Next: biorouter crew --connection lab join"]
        );
    }

    /// CLI-19: `--identity-file` is sent absolute, whatever the shell left of it.
    ///
    /// Every expected path is built with `Path::join` and compared as a `Path` (component by
    /// component), and the folders are real absolute ones, so the test reads the same on
    /// Windows, where `join` writes `\` and `/etc/key` is not absolute.
    #[test]
    fn an_identity_file_is_made_absolute_before_it_is_sent() {
        let base = std::env::temp_dir();
        let home_dir = base.join("home").join("bob");
        let work = base.join("work");
        let home = Some(home_dir.clone());
        let cwd = || Ok(work.clone());
        let made = |text: &str, home: Option<std::path::PathBuf>| {
            let made = absolute_local_path(text, home, cwd).expect(text);
            assert!(Path::new(&made).is_absolute(), "{text} -> {made}");
            std::path::PathBuf::from(made)
        };

        assert_eq!(
            made("~/.ssh/lab_ed25519", home.clone()),
            home_dir.join(".ssh").join("lab_ed25519")
        );
        assert_eq!(made("~", home.clone()), home_dir);
        // The platform's own separator after `~` is the home folder too: `~\key` on Windows.
        assert_eq!(
            made(&format!("~{}key", std::path::MAIN_SEPARATOR), home.clone()),
            home_dir.join("key")
        );
        assert_eq!(
            made("./keys/lab", home.clone()),
            work.join("keys").join("lab")
        );
        assert_eq!(
            made("keys/lab", home.clone()),
            work.join("keys").join("lab")
        );
        // `~bob/key` is another user's home, which only a shell can read; it stays relative.
        assert_eq!(
            made("~bob/key", home.clone()),
            work.join("~bob").join("key")
        );
        assert!(absolute_local_path("~/key", None, cwd).is_err());

        // An absolute path is sent exactly as it was given.
        let absolute = base.join("keys").join("lab_ed25519");
        let absolute = absolute.to_str().expect("a Unicode temp folder");
        assert_eq!(
            absolute_local_path(absolute, home.clone(), || bail!("not read")).unwrap(),
            absolute
        );
        assert_eq!(absolute_local_path("", home, cwd).unwrap(), "");

        let mut args = join_args(Path::new("-"));
        args.identity_file = Some("keys/lab".into());
        let body = invitation_request("brcrew1:abc", &args).expect("request");
        let sent = body["advanced"]["identity_file"]
            .as_str()
            .expect("identity file");
        assert!(Path::new(sent).is_absolute(), "{sent}");
        assert!(
            Path::new(sent).ends_with(Path::new("keys").join("lab")),
            "{sent}"
        );
    }

    #[tokio::test]
    async fn join_shows_the_code_then_claims_once_the_host_approves() {
        let statuses = Mutex::new(vec![
            json!({"status": "approved", "code": "7QK2-M9XA-3JTP-WZ4D", "workspace_name": "lab", "add_device": false}),
            json!({"status": "invited", "code": "7QK2-M9XA-3JTP-WZ4D", "workspace_name": "lab", "add_device": false,
                   "inviter": {"username": "alice", "display_name": "Alice Chen"}}),
        ]);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path.ends_with("/join")) {
                ("GET", true) => Ok(statuses.lock().expect("statuses").pop().expect("a status")),
                ("POST", true) => Ok(
                    json!({"joined": true, "status": "joined", "workspace_name": "lab", "add_device": false}),
                ),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::StreamJson, handler);
        run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect("joined");
        let joins: Vec<&str> = fake
            .sent()
            .iter()
            .filter(|sent| sent.path.ends_with("/join"))
            .map(|sent| {
                if sent.method == "GET" {
                    "status"
                } else {
                    "claim"
                }
            })
            .collect::<Vec<_>>()
            .into_iter()
            .collect();
        assert_eq!(joins, ["status", "status", "claim"]);

        let status = json!({"status": "invited", "code": "7QK2-M9XA-3JTP-WZ4D", "workspace_name": "lab",
                            "inviter": {"username": "alice", "display_name": "Alice Chen"}});
        assert_eq!(
            join_lines(&status, false),
            [
                "\"Alice Chen\" (@alice) invited you to lab.",
                "Send Alice this code: 7QK2-M9XA-3JTP-WZ4D"
            ]
        );
        let mismatch = json!({"status": "code_mismatch", "code": "7QK2-M9XA-3JTP-WZ4D", "inviter": {"username": "alice", "display_name": "alice"}});
        assert_eq!(
            join_lines(&mismatch, false),
            ["The code @alice entered doesn't match this computer. Send it again: 7QK2-M9XA-3JTP-WZ4D"]
        );

        let expired = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/join") {
                return Ok(
                    json!({"status": "expired", "inviter": {"username": "alice", "display_name": "Alice Chén"}}),
                );
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, expired);
        let error = run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect_err("expired");
        assert!(message(&error).starts_with("This invitation expired. Ask "));

        // CLI-4: the isolates the CLI put around a name that is not ASCII reach the terminal
        // as isolates, and the JSON error carries the same sentence, never the escape text.
        let shown = failure(&error, OutputFormat::Text, "req-1", false).to_string();
        assert_eq!(
            shown,
            "This invitation expired. Ask \"\u{2068}Alice Chén\u{2069}\" (@alice) to invite you again."
        );
        let body = failure_body(&error, &safe_lines(&error_text(&error)), "req-1");
        assert!(!body["error"].as_str().unwrap().contains("\\u{"), "{body}");
    }

    #[tokio::test]
    async fn the_host_invites_by_username_and_gets_the_message_to_send() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.contains("/invitation?") {
                return Ok(
                    json!({"message": "Join lab on Crew.\nIn Biorouter, open Crew, choose Join a workspace, and paste this whole message.\nbrcrew1:abc", "line": "brcrew1:abc"}),
                );
            }
            match body.and_then(|body| body["method"].as_str()) {
                Some("enrollment.invite") => Ok(
                    json!({"username": "bob", "full_name": "Bob Lee", "add_device": false, "expires_at": 4_000_000_000_i64}),
                ),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let invite = |username: Option<&str>, uid: Option<u32>| {
            CrewCommand::Enroll(EnrollmentCommand::Invite(EnrollInviteArgs {
                username: username.map(str::to_owned),
                add_device: false,
                uid,
                public_key: uid.map(|_| "abcd".to_owned()),
                existing_principal: uid.map(|_| BOB.to_owned()),
            }))
        };
        let lines = said(
            run(&api, invite(Some("@bob"), None))
                .await
                .expect("invited"),
        );
        assert_eq!(
            fake.broker_call("enrollment.invite").expect("invite"),
            json!({"username": "bob", "idempotency_key": "req-1"})
        );
        assert!(fake
            .sent()
            .iter()
            .any(|sent| sent.path
                == format!("/crew/connections/{CONNECTION}/invitation?invitee=bob")));
        assert_eq!(
            lines[0],
            "Invited @bob · Bob Lee (name on the server account)."
        );
        assert!(lines.contains(&"brcrew1:abc".to_owned()));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("When @bob sends you a code, let them in with: biorouter crew enroll approve @bob CODE")
        );

        // The deprecated form still sends the legacy parameters.
        let (api, fake) = api_with(OutputFormat::Json, handler);
        run(&api, invite(None, Some(12345)))
            .await
            .expect("legacy invite");
        assert_eq!(
            fake.broker_call("enrollment.invite").expect("invite"),
            json!({"uid": 12345, "public_key": "abcd", "existing_principal_id": BOB, "idempotency_key": "req-1"})
        );
    }

    /// T-13: a host who saves a code is told only that: the broker can't compare it with the
    /// joiner's until their computer claims, so "Approved." promised too much.
    #[tokio::test]
    async fn approving_says_the_code_is_saved_not_that_they_joined() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match body.and_then(|body| body["method"].as_str()) {
                Some("enrollment.approve") => Ok(json!({"approved": true, "username": "bob"})),
                _ => standard(method, path, body),
            }
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Enroll(EnrollmentCommand::Approve {
                    person: "@bob".into(),
                    code: "7QK2-M9XA-3JTP-WZ4D".into(),
                    replace: false,
                }),
            )
            .await
            .expect("approved"),
        );
        assert_eq!(
            lines,
            ["Code saved. @bob joins when their computer confirms the same code."]
        );
    }

    /// T-13/T-14: `join --no-wait` claims as soon as the host saved a code, and when the claim
    /// is refused it reads the status again and reports that (the code doesn't match), never
    /// "Joining…". No second claim is made in the same run.
    #[tokio::test]
    async fn join_no_wait_reports_a_refused_code_and_never_says_joining() {
        let statuses = Mutex::new(vec![
            json!({"status": "code_mismatch", "code": "7QK2-M9XA-3JTP-WZ4D", "workspace_name": "lab",
                   "inviter": {"username": "alice", "display_name": "Alice Chen"}}),
            json!({"status": "approved", "code": "7QK2-M9XA-3JTP-WZ4D", "workspace_name": "lab",
                   "inviter": {"username": "alice", "display_name": "Alice Chen"}}),
        ]);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path.ends_with("/join")) {
                ("GET", true) => Ok(statuses.lock().expect("statuses").pop().expect("a status")),
                ("POST", true) => Err(refuse(
                    409,
                    Some("crew_join_code_mismatch"),
                    "The host hasn't let this computer in.",
                )),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::StreamJson, handler);
        run(&api, CrewCommand::Join(JoinArgs { no_wait: true }))
            .await
            .expect("a refused code is a status, not an error");
        let joins: Vec<&str> = fake
            .sent()
            .iter()
            .filter(|sent| sent.path.ends_with("/join"))
            .map(|sent| {
                if sent.method == "GET" {
                    "status"
                } else {
                    "claim"
                }
            })
            .collect();
        assert_eq!(joins, ["status", "claim", "status"]);

        // What a status still reading `approved` says when the command is not waiting.
        let approved = json!({"status": "approved", "workspace_name": "lab",
                              "inviter": {"username": "alice", "display_name": "Alice Chen"}});
        let lines = join_lines(&approved, false);
        assert!(
            lines.iter().all(|line| !line.contains("Joining")),
            "{lines:?}"
        );
        assert_eq!(
            lines,
            ["Alice saved a code for you, but this computer hasn't joined lab yet. Run biorouter crew join to finish."]
        );
        assert_eq!(join_lines(&approved, true), ["Joining lab…"]);
    }

    fn add_member_command(team: Option<&str>, channels: &[&str]) -> CrewCommand {
        CrewCommand::Members(MembersArgs {
            command: Some(MembersCommand::Add {
                person: "@bob".into(),
                team: team.map(str::to_owned),
                channels: channels.iter().map(|c| (*c).to_owned()).collect(),
            }),
        })
    }

    /// Direct add: `members add @bob --team T --channel C` sends one `team.add_member` with the
    /// confirmed username and the team's channel, the channel confined to that team, and says
    /// what Bob can now see.
    #[tokio::test]
    async fn members_add_puts_a_member_straight_into_a_team_and_its_channels() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match body.and_then(|body| body["method"].as_str()) {
                Some("team.add_member") => Ok(json!({
                    "team_id": TEAM, "principal_id": BOB,
                    "added_channels": [GENERAL, METHODS], "already_member": false
                })),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                add_member_command(Some("Analysis Lab"), &["#methods"]),
            )
            .await
            .expect("added"),
        );
        assert_eq!(
            fake.broker_call("team.add_member")
                .expect("team.add_member"),
            json!({"team_id": TEAM, "principal_id": BOB, "expected_username": "bob",
                   "channel_ids": [METHODS], "idempotency_key": "req-1"})
        );
        assert_eq!(
            lines,
            ["Added \"Bob Lee\" (@bob) to Analysis Lab. They can now see #general and #methods."]
        );
        let selectors = &fake.resolve_bodies()[0]["selectors"];
        assert!(
            selectors
                .as_array()
                .unwrap()
                .contains(&json!({"kind": "channel", "text": "Analysis Lab/#methods"})),
            "{selectors}"
        );

        // Already in everything: a success that says so.
        let already = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match body.and_then(|body| body["method"].as_str()) {
                Some("team.add_member") => Ok(json!({
                    "team_id": TEAM, "principal_id": BOB, "added_channels": [], "already_member": true
                })),
                _ => standard(method, path, body),
            }
        };
        let (api, _) = api_with(OutputFormat::Text, already);
        let lines = said(
            run(&api, add_member_command(Some("Analysis Lab"), &[]))
                .await
                .expect("a no-op add"),
        );
        assert_eq!(
            lines,
            ["\"Bob Lee\" (@bob) is already in everything you chose."]
        );
    }

    /// M11: every team has a `#general`, so a channel added on its own is named with its team
    /// when another of the person's teams has a channel of that name.
    #[tokio::test]
    async fn an_added_channel_names_its_team_when_another_team_shares_its_name() {
        const OTHER_TEAM: &str = "7ea30000-0000-4000-8000-00000000000e";
        const OTHER_GENERAL: &str = "c4a77e10-0000-4000-8000-00000000000e";
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            let body_value = body.cloned().unwrap_or_default();
            match body_value["method"].as_str() {
                Some("workspace.snapshot") => {
                    let mut snapshot = snapshot();
                    snapshot["teams"][0]["members"] = json!([ALICE, BOB]);
                    snapshot["teams"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id": OTHER_TEAM, "name": "Methods Team", "general_channel_id": OTHER_GENERAL, "members": [ALICE]}));
                    snapshot["channels"].as_array_mut().unwrap().push(
                        json!({"id": OTHER_GENERAL, "team_id": OTHER_TEAM, "name": "general", "classification": "restricted"}),
                    );
                    Ok(snapshot)
                }
                Some("channel.add_member") => Ok(json!({
                    "channel_id": body_value["params"]["channel_id"],
                    "principal_id": BOB,
                    "already_member": false,
                })),
                _ => standard(method, path, body),
            }
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                add_member_command(None, &["analysis-lab/general", "#methods"]),
            )
            .await
            .expect("added"),
        );
        assert_eq!(
            lines,
            ["Added \"Bob Lee\" (@bob) to Analysis Lab / #general and #methods."]
        );
    }

    /// Without `--team`, each channel is its own `channel.add_member`, each with its own
    /// idempotency key derived from the one request ID, so a retry replays them all.
    #[tokio::test]
    async fn members_add_to_channels_gives_each_step_its_own_retry_key() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            let body_value = body.cloned().unwrap_or_default();
            match body_value["method"].as_str() {
                Some("channel.add_member") => Ok(json!({
                    "channel_id": body_value["params"]["channel_id"],
                    "principal_id": BOB,
                    "already_member": body_value["params"]["channel_id"] == GENERAL,
                })),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                add_member_command(None, &["#methods", "analysis-lab/general"]),
            )
            .await
            .expect("added"),
        );
        let calls: Vec<Value> = fake
            .sent()
            .into_iter()
            .filter(|sent| sent.path.ends_with("/request"))
            .filter_map(|sent| sent.body)
            .filter(|body| body["method"] == "channel.add_member")
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["params"]["channel_id"], METHODS);
        assert_eq!(calls[0]["params"]["idempotency_key"], "req-1");
        assert_eq!(calls[0]["params"]["expected_username"], "bob");
        assert_eq!(calls[1]["params"]["channel_id"], GENERAL);
        assert_eq!(calls[1]["params"]["idempotency_key"], "req-1:1");
        assert_eq!(calls[1]["request_id"], "req-1:1");
        assert_eq!(lines, ["Added \"Bob Lee\" (@bob) to #methods."]);

        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(&api, add_member_command(None, &[]))
            .await
            .expect_err("nowhere to add them");
        assert!(message(&error).starts_with("Choose where to add them"));
        assert!(fake.broker_calls().is_empty());
    }

    /// A snapshot in which Alice owns #methods but not #general, and Bob is in their team.
    fn owned_snapshot() -> Value {
        let mut snapshot = snapshot();
        snapshot["workspace"]["host_principal_id"] = json!(CAROL);
        snapshot["teams"][0]["members"] = json!([ALICE, BOB]);
        snapshot["channels"][0]["owner_id"] = json!(CAROL);
        snapshot["channels"][1]["owner_id"] = json!(ALICE);
        snapshot
    }

    /// CLI-11: without --team each channel is its own add, so what the person's own view
    /// shows would be refused stops the command before anything is added.
    #[tokio::test]
    async fn members_add_to_channels_checks_every_channel_before_adding_any() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match body.and_then(|body| body["method"].as_str()) {
                Some("workspace.snapshot") => Ok(owned_snapshot()),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let error = run(
            &api,
            add_member_command(None, &["#methods", "analysis-lab/general"]),
        )
        .await
        .expect_err("#general is not Alice's");
        assert_eq!(
            message(&error),
            "You don't own #general. Only its owner or the workspace host can add people to it.\nNothing was added."
        );
        assert!(fake.broker_call("channel.add_member").is_none());
        assert!(!failure(&error, OutputFormat::Text, "req-1", true)
            .to_string()
            .contains("--request-id"));

        let mut snapshot = owned_snapshot();
        snapshot["channels"][1]["archived"] = json!(true);
        snapshot["teams"][0]["members"] = json!([ALICE]);
        let targets = [Target {
            id: METHODS.into(),
            label: None,
            username: None,
        }];
        assert_eq!(
            channel_add_problems(&snapshot, BOB, "bob", &targets),
            ["#methods is archived, so no one can be added to it."]
        );
        snapshot["channels"][1]["archived"] = json!(false);
        assert_eq!(
            channel_add_problems(&snapshot, BOB, "bob", &targets),
            ["@bob isn't in the team #methods belongs to yet. Add them to the team first."]
        );
        // The host may add anyone to any channel, listed or not.
        snapshot["workspace"]["host_principal_id"] = json!(ALICE);
        snapshot["teams"][0]["members"] = json!([ALICE, BOB]);
        snapshot["channels"][1]["owner_id"] = json!(CAROL);
        assert!(channel_add_problems(&snapshot, BOB, "bob", &targets).is_empty());
    }

    /// CLI-11: a channel that fails after another was added says what changed; a refusal
    /// offers no retry, and a lost answer does.
    #[tokio::test]
    async fn a_partial_add_says_what_changed_and_offers_a_retry_only_when_uncertain() {
        for (refused, retry) in [(true, false), (false, true)] {
            let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                let body_value = body.cloned().unwrap_or_default();
                match body_value["method"].as_str() {
                    Some("channel.add_member") if body_value["params"]["channel_id"] == GENERAL => {
                        Err(if refused {
                            refuse_broker(
                                "forbidden",
                                "forbidden: Only the channel's owner or the workspace host can add people to it.",
                            )
                        } else {
                            anyhow!("connection reset")
                        })
                    }
                    Some("channel.add_member") => Ok(json!({
                        "channel_id": body_value["params"]["channel_id"],
                        "principal_id": BOB,
                        "already_member": false,
                    })),
                    _ => standard(method, path, body),
                }
            };
            let (api, _) = api_with(OutputFormat::Text, handler);
            let error = run(
                &api,
                add_member_command(None, &["#methods", "analysis-lab/general"]),
            )
            .await
            .expect_err("the second channel failed");
            let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
            assert!(
                shown.starts_with("Added @bob to #methods, then stopped at #general: "),
                "{shown}"
            );
            assert_eq!(
                shown.contains("Retry safely with --request-id req-1"),
                retry,
                "{shown}"
            );
        }
    }

    /// CLI-15: JSON output of `members` and `channels list` carries what the text shows.
    #[tokio::test]
    async fn json_lists_carry_who_you_are_the_host_and_unread_counts() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                let mut snapshot = snapshot();
                snapshot["unread"] = json!({METHODS: 3});
                return Ok(snapshot);
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, handler);
        let Reply::Show(people, _) = run(&api, CrewCommand::Members(MembersArgs { command: None }))
            .await
            .expect("members")
        else {
            panic!("members is a list")
        };
        assert_eq!(people[0]["id"], ALICE);
        assert_eq!(
            (people[0]["is_you"].clone(), people[0]["is_host"].clone()),
            (json!(true), json!(true))
        );
        assert_eq!(
            (people[1]["is_you"].clone(), people[1]["is_host"].clone()),
            (json!(false), json!(false))
        );

        let Reply::Show(channels, _) = run(
            &api,
            CrewCommand::Channels(ChannelCommand::List { team: None }),
        )
        .await
        .expect("channels") else {
            panic!("channels is a list")
        };
        assert_eq!(channels[0]["id"], GENERAL);
        assert_eq!(channels[0]["unread"], 0);
        assert_eq!(channels[1]["unread"], 3);

        // Without the map (an older broker), nothing is invented.
        assert!(with_unread(json!([{"id": METHODS}]), &snapshot())[0]
            .get("unread")
            .is_none());
    }

    /// M17, F6, SF-F10: `members` and `channels list` come out in a reader's order in text and
    /// JSON alike, whatever order the broker's IDs put them in, and a partial list says so.
    #[tokio::test]
    async fn lists_come_out_in_a_readers_order_and_say_when_they_are_partial() {
        let shuffled = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                let mut snapshot = snapshot();
                snapshot["actor"] =
                    json!({"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001});
                snapshot["principals"] = json!([
                    {"id": CAROL, "username": "carol", "display_name": "Carol Diaz", "uid": 1002},
                    {"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001},
                    {"id": ALICE, "username": "alice", "display_name": "Alice Chen", "uid": 1000}
                ]);
                snapshot["channels"] = json!([
                    {"id": METHODS, "team_id": TEAM, "name": "methods", "classification": "restricted"},
                    {"id": GENERAL, "team_id": TEAM, "name": "general", "classification": "restricted"}
                ]);
                snapshot["totals"] = json!({"channels": 4, "teams": 1});
                return Ok(snapshot);
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, shuffled);
        let Reply::Show(people, _) = run(&api, CrewCommand::Members(MembersArgs { command: None }))
            .await
            .expect("members")
        else {
            panic!("members is a list")
        };
        let ids: Vec<&str> = people
            .as_array()
            .unwrap()
            .iter()
            .map(|person| person["id"].as_str().unwrap())
            .collect();
        // Alice hosts, Bob is you, then Carol by name.
        assert_eq!(ids, [ALICE, BOB, CAROL]);
        // An older broker reports no presence, and none is invented.
        assert!(people[0].get("is_online").is_none());
        let mut present = snapshot();
        present["online_principal_ids"] = json!([BOB]);
        let marked = with_roles(present["principals"].clone(), &present);
        assert_eq!(marked[0]["is_online"], false);
        assert_eq!(marked[1]["is_online"], true);

        let (api, _) = api_with(OutputFormat::Text, shuffled);
        let reply = run(
            &api,
            CrewCommand::Channels(ChannelCommand::List { team: None }),
        )
        .await
        .expect("channels");
        let Reply::Show(ref channels, _) = reply else {
            panic!("channels is a list")
        };
        assert_eq!(channels[0]["id"], GENERAL, "#general first");
        let text = said(reply);
        assert!(
            text[0].ends_with("Showing 2 of your 4 channels."),
            "{text:?}"
        );
    }

    /// CLI-16: a started task is named by the channel the person typed, and a revoked task's
    /// status is the word every other surface uses.
    #[tokio::test]
    async fn a_started_task_names_its_channel_and_statuses_use_the_shared_words() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "POST" && path.ends_with("/runs") {
                return Ok(json!({
                    "run_id": "r-1", "connection_id": CONNECTION, "channel_id": METHODS,
                    "session_id": "20260927_3", "status": "running"
                }));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Tasks(TaskCommand::Start {
                    channel: "methods".into(),
                    prompt: TextInput {
                        text: Some("Sum the counts".into()),
                        input: None,
                    },
                    provider: Some("p".into()),
                    model: Some("m".into()),
                    context_channels: Vec::new(),
                    allow_posting: true,
                }),
            )
            .await
            .expect("started"),
        );
        assert!(
            lines[0].starts_with("Task posting to #methods in Analysis Lab · Working…"),
            "{lines:?}"
        );

        let lines = revoked_lines(
            SESSION,
            &json!({"revoked": true, "remote_revocation_confirmed": true, "task_status": "completed"}),
        )
        .expect("revoked");
        assert_eq!(lines[1], "Its task's status: Done.");
    }

    /// CLI-20: `tasks cancel` sends no body, so a failure offers no `--request-id` that the
    /// route would ignore; running it again is the retry.
    #[tokio::test]
    async fn tasks_cancel_offers_no_request_id_the_route_ignores() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/runs/r-1/cancel") {
                return Err(refuse(
                    503,
                    Some("crew_revocation_unconfirmed"),
                    "Local cancellation requested; retry cancellation to confirm revocation.",
                ));
            }
            standard(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let error = run(
            &api,
            CrewCommand::Tasks(TaskCommand::Cancel { run: "r-1".into() }),
        )
        .await
        .expect_err("unconfirmed");
        let cancel = fake
            .sent()
            .into_iter()
            .find(|sent| sent.path.ends_with("/cancel"))
            .expect("cancel sent");
        assert_eq!((cancel.method.as_str(), cancel.body), ("POST", None));
        let shown = failure(
            &error,
            OutputFormat::Text,
            "req-1",
            api.client.sent.load(Ordering::SeqCst),
        )
        .to_string();
        assert!(!shown.contains("--request-id"), "{shown}");
    }

    /// `(status checks, claims)` join sent: `GET …/join` and `POST …/join`.
    fn join_requests(fake: &FakeDaemon) -> (usize, usize) {
        let sent = fake.sent();
        let count = |method: &str| {
            sent.iter()
                .filter(|sent| sent.method == method && sent.path.ends_with("/join"))
                .count()
        };
        (count("GET"), count("POST"))
    }

    /// Runs `join_until` with `interrupt` standing in for Ctrl-C, and fails rather than hangs
    /// when the press is not heard.
    async fn join_interrupted(
        api: &Api,
        interrupt: impl std::future::Future<Output = std::io::Result<()>>,
    ) -> Reply {
        tokio::time::timeout(
            Duration::from_secs(5),
            join_until(api, JoinArgs { no_wait: false }, interrupt),
        )
        .await
        .expect("the press stops the wait")
        .expect("stopping is not an error")
    }

    /// CLI-18. The fake daemon answers within one poll, so a request can never be pending when
    /// the press lands; each of these tests reaches one `select!` in `join_until` instead, and
    /// fails if that select stops listening for the press.
    ///
    /// The status check: a press already made when join reaches it wins the biased select, so
    /// `GET …/join` (which can wait on a slow SSH connect) is never sent.
    #[tokio::test]
    async fn a_ctrl_c_already_pressed_stops_join_before_the_status_check() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path.ends_with("/join")) {
                ("GET", true) => Ok(json!({"status": "approved", "code": "7QK2-M9XA-3JTP-WZ4D",
                                           "workspace_name": "lab", "add_device": false})),
                ("POST", true) => Ok(
                    json!({"joined": true, "status": "joined", "workspace_name": "lab", "add_device": false}),
                ),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::StreamJson, handler);
        let reply = join_interrupted(&api, async { Ok(()) }).await;
        assert!(matches!(reply, Reply::Streamed));
        assert_eq!(join_requests(&fake), (0, 0), "nothing sent after the press");
    }

    /// The claim: a press made while the status was read (the fake answers "approved" and
    /// presses in the same call) is heard before the claim, so `POST …/join` is never sent.
    #[tokio::test]
    async fn a_ctrl_c_during_the_status_check_stops_join_before_it_claims() {
        let notify = Arc::new(tokio::sync::Notify::new());
        let pressed = Arc::clone(&notify);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path.ends_with("/join")) {
                ("GET", true) => {
                    pressed.notify_one();
                    Ok(json!({"status": "approved", "code": "7QK2-M9XA-3JTP-WZ4D",
                              "workspace_name": "lab", "add_device": false}))
                }
                ("POST", true) => Ok(
                    json!({"joined": true, "status": "joined", "workspace_name": "lab", "add_device": false}),
                ),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::StreamJson, handler);
        let interrupt = async move {
            notify.notified().await;
            Ok(())
        };
        let reply = join_interrupted(&api, interrupt).await;
        assert!(matches!(reply, Reply::Streamed));
        assert_eq!(join_requests(&fake), (1, 0), "no claim after the press");
    }

    /// The wait: a press made while the status was read is kept by the one listener and ends
    /// the sleep that follows. The poll is an hour, so only the sleep's own select can hear it
    /// in time; with a fresh listener per sleep, as before CLI-18, the press was lost.
    #[tokio::test]
    async fn a_ctrl_c_during_the_status_check_ends_the_wait_that_follows() {
        let notify = Arc::new(tokio::sync::Notify::new());
        let pressed = Arc::clone(&notify);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "GET" && path.ends_with("/join") {
                pressed.notify_one();
                return Ok(json!({"status": "invited", "code": "7QK2-M9XA-3JTP-WZ4D",
                                 "workspace_name": "lab"}));
            }
            standard(method, path, body)
        };
        let (mut api, fake) = api_with(OutputFormat::StreamJson, handler);
        api.poll = Duration::from_secs(60 * 60);
        let interrupt = async move {
            notify.notified().await;
            Ok(())
        };
        let reply = join_interrupted(&api, interrupt).await;
        assert!(matches!(reply, Reply::Streamed));
        assert_eq!(
            join_requests(&fake),
            (1, 0),
            "no status check after the press"
        );
    }

    /// A broker that predates direct add says so, and points at the invitation that works.
    #[tokio::test]
    async fn members_add_on_an_older_broker_points_to_an_invitation() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match body.and_then(|body| body["method"].as_str()) {
                Some("team.add_member") => Err(refuse_broker(
                    "unsupported",
                    "unsupported: operation is not supported by this broker",
                )),
                _ => standard(method, path, body),
            }
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let error = run(&api, add_member_command(Some("Analysis Lab"), &[]))
            .await
            .expect_err("unsupported");
        assert!(
            message(&error).contains("can't add people directly yet"),
            "{}",
            message(&error)
        );
    }

    #[tokio::test]
    async fn approve_and_cancel_send_the_username_and_check_the_code_shape() {
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(
            &api,
            CrewCommand::Enroll(EnrollmentCommand::Approve {
                person: "@bob".into(),
                code: "7QK2-M9XA".into(),
                replace: false,
            }),
        )
        .await
        .expect_err("too short");
        assert!(message(&error).starts_with("A code has 16 letters and digits"));
        assert!(fake.broker_calls().is_empty());

        run(
            &api,
            CrewCommand::Enroll(EnrollmentCommand::Approve {
                person: "@bob".into(),
                code: " 7qk2 m9xa 3jtp wz4d ".into(),
                replace: true,
            }),
        )
        .await
        .expect("approved");
        assert_eq!(
            fake.broker_call("enrollment.approve").expect("approve"),
            json!({"username": "bob", "code": "7qk2 m9xa 3jtp wz4d", "replace": true, "idempotency_key": "req-1"})
        );
        run(
            &api,
            CrewCommand::Enroll(EnrollmentCommand::Cancel {
                person: "bob".into(),
            }),
        )
        .await
        .expect("cancelled");
        assert_eq!(
            fake.broker_call("enrollment.cancel").expect("cancel")["username"],
            "bob"
        );
    }

    #[tokio::test]
    async fn tasks_start_says_the_institution_refusal_in_the_desktops_words() {
        const DAEMON: &str = "Crew institution does not match the model's resolved affiliation; choose a local model or a model approved for this institution";
        for (details, expected) in [
            (
                Some(json!({"model": "gpt-5.5", "approved_for": ["ucsf"], "workspace": "foreign-lab", "workspace_institution": "stanford"})),
                "gpt-5.5 is approved for UCSF. foreign-lab uses stanford. Choose a model approved for stanford, or a local model.",
            ),
            (
                None,
                "gpt-5.5 isn't approved for this workspace's institution. Choose a model approved for it, or a local model.",
            ),
        ] {
            let (api, _) = api_with(OutputFormat::Text, move |method, path, body| {
                if path.ends_with("/runs") && method == "POST" {
                    return Err(FakeRefusal {
                        status: 400,
                        code: Some("crew_request_refused".into()),
                        broker_code: None,
                        institution_refusal: details.clone(),
                        connection_institution: None,
                        message: DAEMON.into(),
                        detail: None,
                        modes: None,
                        fields: Default::default(),
                    }
                    .into());
                }
                standard(method, path, body)
            });
            let error = run(
                &api,
                CrewCommand::Tasks(TaskCommand::Start {
                    channel: "#methods".into(),
                    prompt: TextInput {
                        text: Some("Summarize".into()),
                        input: None,
                    },
                    provider: Some("versa_azure".into()),
                    model: Some("gpt-5.5".into()),
                    context_channels: Vec::new(),
                    allow_posting: true,
                }),
            )
            .await
            .expect_err("refused");
            let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
            assert_eq!(shown, expected);
            assert!(!shown.contains("resolved affiliation"), "{shown}");
            assert!(!shown.contains("Daemon returned"), "{shown}");
            // A refusal is a definite answer: no retry line, and scripts keep the code.
            assert_eq!(error_code(&error).as_deref(), Some("crew_request_refused"));
        }
    }

    /// CLI-5: a streamed command ends on one JSON value per line, its last value and its
    /// failure included, and a finished download ends on the word the rows used.
    #[tokio::test]
    async fn streamed_commands_end_on_one_json_line_and_a_download_ends_saved() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/transfers/t-1" {
                return Ok(json!({
                    "id": "t-1", "connection_id": CONNECTION, "channel_id": METHODS,
                    "direction": "download", "state": "completed", "name": "counts.csv",
                    "size": 10, "offset": 10
                }));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, handler);
        let reply = run(
            &api,
            CrewCommand::Files(FileCommand::Watch {
                transfer: "t-1".into(),
            }),
        )
        .await
        .expect("watched");
        let Reply::Last(last, options) = reply else {
            panic!("files watch ends on its last value: {reply:?}")
        };
        assert_eq!(last["direction"], "download");
        assert_eq!(output::render_text(&last, &options), "Transfer Saved.");
        for format in [OutputFormat::Json, OutputFormat::StreamJson] {
            let line = output::formatted(&last, output::stream_format(format), &options)
                .expect("formatted");
            assert!(!line.contains('\n'), "{line}");
        }

        for command in [
            CrewCommand::Watch(WatchArgs {
                channel: "methods".into(),
                after: None,
                from_start: false,
                new_only: false,
            }),
            CrewCommand::Join(JoinArgs { no_wait: false }),
            CrewCommand::Tasks(TaskCommand::Watch { run: "r".into() }),
            CrewCommand::Files(FileCommand::Watch {
                transfer: "t".into(),
            }),
        ] {
            assert!(streams(&command));
        }
        assert!(!streams(&CrewCommand::Status));
        let lost = anyhow!("connection reset");
        let line = failure_json(&lost, "connection reset", "req-1", OutputFormat::StreamJson)
            .expect("json");
        assert!(!line.contains('\n'), "{line}");
        assert!(failure_json(&lost, "x", "req-1", OutputFormat::Json)
            .expect("json")
            .contains('\n'));
        assert!(failure_json(&lost, "x", "req-1", OutputFormat::Text).is_none());
    }

    /// DW-17: history names each attachment, in text and in JSON (`attachment_details`, beside
    /// the unchanged `attachments`), asking about each ID once; `files show ID` says which file
    /// an ID is.
    #[tokio::test]
    async fn history_names_attachments_and_files_show_says_which_file_an_id_is() {
        const CORRECTED: &str = "a1a1a1a1-0000-4000-8000-000000000001";
        const ORIGINAL: &str = "a1a1a1a1-0000-4000-8000-000000000002";
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            let body_value = body.cloned().unwrap_or_default();
            match body_value["method"].as_str() {
                Some("messages.history") => Ok(json!({"messages": [
                    {"id": "m1", "channel_id": METHODS, "actor_id": BOB, "body": "Both files.",
                     "created_at": 0, "attachments": [CORRECTED, ORIGINAL]},
                    {"id": "m2", "channel_id": METHODS, "actor_id": BOB, "body": "Again.",
                     "created_at": 0, "attachments": [CORRECTED]}
                ], "cursor": "m2", "people": {}})),
                Some("blob.status") => {
                    let id = body_value["params"]["blob_id"].as_str().unwrap_or_default();
                    let name = if id == CORRECTED {
                        "counts-fixed.csv"
                    } else {
                        "counts.csv"
                    };
                    Ok(
                        json!({"id": id, "channel_id": METHODS, "owner_id": BOB, "name": name,
                        "size": 55, "media_type": "text/csv", "complete": true}),
                    )
                }
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Json, handler);
        let Reply::Show(page, _) = run(&api, history("methods")).await.expect("history") else {
            panic!("history shows a page")
        };
        assert_eq!(
            page["messages"][0]["attachments"],
            json!([CORRECTED, ORIGINAL])
        );
        assert_eq!(
            page["messages"][0]["attachment_details"][ORIGINAL],
            json!({"name": "counts.csv", "size": 55, "media_type": "text/csv"})
        );
        let lookups = fake
            .broker_calls()
            .into_iter()
            .filter(|(method, _)| method == "blob.status")
            .count();
        assert_eq!(lookups, 2, "each ID is asked about once");

        let (mut api, _) = api_with(OutputFormat::Text, handler);
        api.show_ids = true;
        let text = said(run(&api, history("methods")).await.expect("history")).join("\n");
        assert!(
            text.contains(&format!("    Attachment: counts-fixed.csv (55 B) [attachment ID {CORRECTED}]\n    Attachment: counts.csv (55 B) [attachment ID {ORIGINAL}]")),
            "{text}"
        );

        let (api, _) = api_with(OutputFormat::Text, handler);
        let shown = said(
            run(
                &api,
                CrewCommand::Files(FileCommand::Show {
                    attachment: ORIGINAL.into(),
                }),
            )
            .await
            .expect("files show"),
        );
        assert_eq!(
            shown,
            ["counts.csv · 55 B · text/csv · in #methods · shared by \"Bob Lee\" (@bob)"]
        );
    }

    /// AG-F7: `crew context` leads with the grant's scope in text, taking the channel it posts
    /// in from the grants list, and prints the manifest as it is in JSON.
    #[tokio::test]
    async fn crew_context_leads_with_the_grants_scope() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with(&format!("/sessions/{SESSION}/context")) {
                return Ok(json!({"run_id": "r", "source_channels": [METHODS, GENERAL],
                    "messages": [], "people": {}, "channel_names": {}}));
            }
            if path.ends_with("/grants") {
                return Ok(
                    json!({"grants": [{"session_id": SESSION, "channel_id": METHODS,
                    "source_channels": [METHODS, GENERAL], "expired": false}]}),
                );
            }
            standard(method, path, body)
        };
        let command = || CrewCommand::Context {
            session: SESSION.into(),
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(run(&api, command()).await.expect("context"));
        assert_eq!(
            lines,
            [
                "Access: #methods in Analysis Lab · also reads #general in Analysis Lab",
                "No messages."
            ]
        );
        let (api, _) = api_with(OutputFormat::Json, handler);
        let Reply::Show(manifest, _) = run(&api, command()).await.expect("context") else {
            panic!("JSON is the manifest")
        };
        assert_eq!(manifest["source_channels"], json!([METHODS, GENERAL]));
    }

    /// AGT2-N3: `grants list` reads each task's status, so a task the person stopped reads
    /// Stopped and one that finished reads Ended; JSON carries it as `task_status`.
    #[tokio::test]
    async fn a_stopped_task_reads_stopped_in_the_grants_list() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/grants") {
                return Ok(json!({"grants": [
                    {"session_id": "20260924_4", "run_id": "run-stopped", "kind": "task", "channel_id": METHODS, "source_channels": [METHODS], "expired": true, "revocation": "confirmed"},
                    {"session_id": "20260924_5", "run_id": "run-done", "kind": "task", "channel_id": METHODS, "source_channels": [METHODS], "expired": true, "revocation": "confirmed"},
                    {"session_id": SESSION, "run_id": "run-chat", "kind": "chat", "channel_id": METHODS, "source_channels": [METHODS], "expired": true, "revocation": "confirmed"}
                ], "replaced_grants": []}));
            }
            if path.ends_with("/runs") {
                return Ok(json!({"runs": [
                    {"run_id": "run-stopped", "status": "cancelled", "session_id": "20260924_4"},
                    {"run_id": "run-done", "status": "completed", "session_id": "20260924_5"}
                ]}));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(&api, CrewCommand::Grants(GrantCommand::List))
                .await
                .expect("listed"),
        )
        .join("\n");
        assert!(
            lines.contains("Task 20260924_4 → #methods in Analysis Lab · Stopped"),
            "{lines}"
        );
        assert!(
            lines.contains("Task 20260924_5 → #methods in Analysis Lab · Ended"),
            "{lines}"
        );
        assert!(
            lines.contains("Chat 20260924_2 → #methods in Analysis Lab · Revoked"),
            "{lines}"
        );
        let (api, _) = api_with(OutputFormat::Json, handler);
        let Reply::Show(value, _) = run(&api, CrewCommand::Grants(GrantCommand::List))
            .await
            .expect("listed")
        else {
            panic!("a value");
        };
        assert_eq!(value["grants"][0]["task_status"], "cancelled");
        assert_eq!(value["grants"][1]["task_status"], "completed");
        assert!(
            value["grants"][2].get("task_status").is_none(),
            "a chat has no task"
        );
    }

    /// CLIDOCS-F12: an empty list says what it lists, never "No items.".
    #[tokio::test]
    async fn an_empty_list_names_what_it_lists() {
        let empty = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                let mut snapshot = snapshot();
                snapshot["teams"] = json!([]);
                snapshot["channels"] = json!([]);
                return Ok(snapshot);
            }
            standard(method, path, body)
        };
        for (command, sentence) in [
            (
                CrewCommand::Invites(InvitationCommand::List),
                "No pending invitations.",
            ),
            (CrewCommand::Teams(TeamCommand::List), "No teams."),
            (
                CrewCommand::Channels(ChannelCommand::List { team: None }),
                "No channels.",
            ),
        ] {
            let (api, _) = api_with(OutputFormat::Text, empty);
            let lines = said(run(&api, command).await.expect("listed"));
            assert_eq!(lines, [sentence]);
        }
    }

    /// CLIDOCS-F10, CLIDOCS-F6: `files forget` says what it did in the terminal's words, and an
    /// ID this computer has no receipt for says so and where to look; JSON keeps the daemon's.
    #[tokio::test]
    async fn forgetting_and_an_unknown_transfer_are_said_for_a_person() {
        const TRANSFER: &str = "7ea55000-0000-4000-8000-00000000000d";
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path) {
                ("GET", path) if path == format!("/crew/transfers/{TRANSFER}") => Ok(
                    json!({"id": TRANSFER, "connection_id": CONNECTION, "channel_id": METHODS,
                        "direction": "upload", "state": "needs_file_selection", "name": "counts.csv"}),
                ),
                ("DELETE", path) if path == format!("/crew/transfers/{TRANSFER}") => Ok(json!({
                    "forgotten": true,
                    "message": "Receipt removed after authorized partial cleanup. Remote attachments and published downloads are not deleted."
                })),
                ("GET", path) if path.starts_with("/crew/transfers/") => Err(refuse(
                    400,
                    Some("crew_request_refused"),
                    "Unknown transfer",
                )),
                _ => standard(method, path, body),
            }
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Files(FileCommand::Forget {
                    transfer: TRANSFER.into(),
                    file: None,
                }),
            )
            .await
            .expect("forgotten"),
        );
        assert_eq!(
            lines,
            ["Removed from your list. Files already shared stay in the channel."]
        );
        let (api, _) = api_with(OutputFormat::Json, handler);
        let Reply::Say(value, _) = run(
            &api,
            CrewCommand::Files(FileCommand::Forget {
                transfer: TRANSFER.into(),
                file: None,
            }),
        )
        .await
        .expect("forgotten") else {
            panic!("a sentence");
        };
        assert_eq!(value["forgotten"], true, "JSON is the daemon's answer");

        for command in [
            FileCommand::Status {
                transfer: "7ea55000-0000-4000-8000-0000000000ff".into(),
            },
            FileCommand::Pause {
                transfer: "7ea55000-0000-4000-8000-0000000000ff".into(),
            },
        ] {
            let (api, _) = api_with(OutputFormat::Text, handler);
            let error = run(&api, CrewCommand::Files(command))
                .await
                .expect_err("unknown");
            assert_eq!(
                failure(&error, OutputFormat::Text, "req-1", false).to_string(),
                files::UNKNOWN_TRANSFER
            );
            assert_eq!(error_code(&error).as_deref(), Some("crew_request_refused"));
        }
    }

    /// SF2-N4: `context` for a chat whose access ended says why and the command that grants it
    /// again, naming the chat and its channel, under the daemon's `crew_grant_ended`; an older
    /// daemon's untyped settings-changed refusal is said the same way.
    #[tokio::test]
    async fn context_after_access_ended_says_how_to_grant_it_again() {
        const SETTINGS_CHANGED: &str =
            "Crew settings changed since access was granted. Grant access again from Crew.";
        let ended = |code: &'static str, reason: Option<&'static str>| {
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with(&format!("/sessions/{SESSION}/context")) {
                    let mut fields = serde_json::Map::new();
                    if let Some(reason) = reason {
                        fields.insert("reason".into(), json!(reason));
                    }
                    return Err(FakeRefusal {
                        status: 409,
                        code: Some(code.into()),
                        broker_code: None,
                        institution_refusal: None,
                        connection_institution: None,
                        message: SETTINGS_CHANGED.into(),
                        detail: None,
                        modes: None,
                        fields,
                    }
                    .into());
                }
                if path.ends_with("/grants") {
                    return Ok(
                        json!({"grants": [{"session_id": SESSION, "channel_id": METHODS,
                        "source_channels": [METHODS], "expired": true}]}),
                    );
                }
                standard(method, path, body)
            }
        };
        let context = || CrewCommand::Context {
            session: SESSION.into(),
        };
        for (code, reason, sentence) in [
            (GRANT_ENDED, Some("settings_changed"), "This chat's Crew access ended because Crew settings changed. Run biorouter crew grants grant 20260924_2 methods to grant it again."),
            (GRANT_ENDED, Some("ended"), "This chat's Crew access ended. Run biorouter crew grants grant 20260924_2 methods to grant it again."),
            ("crew_profile_refused", None, "This chat's Crew access ended because Crew settings changed. Run biorouter crew grants grant 20260924_2 methods to grant it again."),
        ] {
            let (api, _) = api_with(OutputFormat::Text, ended(code, reason));
            let error = run(&api, context()).await.expect_err("ended");
            let shown = failure(&error, OutputFormat::Text, "req-1", false).to_string();
            assert_eq!(shown, sentence, "{code} {reason:?}");
            assert!(!shown.contains("from Crew"), "{shown}");
            assert_eq!(error_code(&error).as_deref(), Some(code));
        }
        // A settings refusal that is not this one keeps its own sentence.
        let (api, _) = api_with(
            OutputFormat::Text,
            |method: &str, path: &str, body: Option<&Value>| {
                if path.ends_with("/context") {
                    return Err(refuse(
                        400,
                        Some("crew_profile_refused"),
                        "Crew couldn't read its saved settings.",
                    ));
                }
                standard(method, path, body)
            },
        );
        let error = run(&api, context()).await.expect_err("refused");
        assert_eq!(
            failure(&error, OutputFormat::Text, "req-1", false).to_string(),
            "Crew couldn't read its saved settings."
        );
    }

    /// DW-07: `files watch` names each receipt's channel as `files status` does, and shows
    /// its IDs with `--show-ids`.
    #[tokio::test]
    async fn files_watch_rows_are_named_like_files_status() {
        let (mut api, _) = api_with(OutputFormat::Text, standard);
        api.show_ids = true;
        let options = files::watch_options(&api).await;
        let receipt = json!({"id": "t-1", "connection_id": CONNECTION, "channel_id": METHODS,
            "direction": "download", "state": "downloading", "name": "counts.csv",
            "size": 10, "offset": 5});
        let row = output::render_text(&receipt, &options);
        assert!(
            row.starts_with(&format!(
                "counts.csv · download from #methods [channel ID {METHODS}] · Downloading 50%"
            )),
            "{row}"
        );
        assert!(row.contains("[transfer ID t-1]"), "{row}");
    }

    /// R-8, AG-F17: offline, `grants list` and `files pending` say the names are unavailable
    /// and show each channel's ID, rather than "this channel" on every row.
    #[tokio::test]
    async fn offline_lists_say_names_are_unavailable() {
        let offline = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                return Err(refuse(409, Some("crew_not_connected"), "Not connected."));
            }
            if path.ends_with("/grants") {
                return Ok(json!({"grants": [{"session_id": SESSION, "run_id": "r",
                    "connection_id": CONNECTION, "channel_id": METHODS,
                    "source_channels": [METHODS], "expired": false}]}));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, offline);
        let lines = said(
            run(&api, CrewCommand::Grants(GrantCommand::List))
                .await
                .expect("listed offline"),
        );
        assert_eq!(
            lines,
            [format!("Chat 20260924_2 → a channel in UCSF HPC (names unavailable while disconnected) [channel ID {METHODS}] · Active")]
        );

        // W2-CLI-9, CLIDOCS-F6: an older daemon's untyped refusal is the same fact.
        let older = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                return Err(refuse(
                    400,
                    Some("crew_request_refused"),
                    LEGACY_DISCONNECTED,
                ));
            }
            offline(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, older);
        let lines = said(
            run(&api, CrewCommand::Grants(GrantCommand::List))
                .await
                .expect("listed offline"),
        );
        assert!(
            lines[0].contains("(names unavailable while disconnected)"),
            "{lines:?}"
        );
    }

    /// CLIDOCS-F6: a request on a disconnected connection names the connection and the
    /// command that connects it, whether the daemon typed the refusal (`crew_not_connected`)
    /// or sent an older daemon's untyped sentence; JSON keeps the daemon's code.
    #[tokio::test]
    async fn a_disconnected_connection_is_named_with_the_command_that_connects_it() {
        for (status, code) in [(409, NOT_CONNECTED), (400, "crew_request_refused")] {
            let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with("/request") {
                    return Err(refuse(status, Some(code), LEGACY_DISCONNECTED));
                }
                standard(method, path, body)
            };
            let (api, _) = api_with(OutputFormat::Text, handler);
            let error = run(&api, history("methods"))
                .await
                .expect_err("disconnected");
            let error = api.worded_failure(error).await;
            let shown = failure(&error, OutputFormat::Text, "req-1", false).to_string();
            assert_eq!(
                shown, "UCSF HPC is disconnected. Run biorouter crew connect, then try again.",
                "{code}"
            );
            assert!(!shown.contains("Daemon returned"), "{shown}");
            assert!(!shown.contains("in Crew"), "{shown}");
            assert_eq!(error_code(&error).as_deref(), Some(code));

            // With --connection, the command to run names it too.
            let (mut api, _) = api_with(OutputFormat::Text, handler);
            api.selected = Some(CONNECTION.into());
            let error = run(&api, history("methods"))
                .await
                .expect_err("disconnected");
            let shown = failure(
                &api.worded_failure(error).await,
                OutputFormat::Text,
                "req-1",
                false,
            )
            .to_string();
            assert_eq!(
                shown,
                "UCSF HPC is disconnected. Run biorouter crew --connection 'UCSF HPC' connect, then try again."
            );
        }
        // Where the command could not name the connection, the sentence still says what to do.
        let bare = refuse(409, Some(NOT_CONNECTED), LEGACY_DISCONNECTED);
        assert_eq!(
            failure(&bare, OutputFormat::Text, "req-1", false).to_string(),
            NOT_CONNECTED_SENTENCE
        );
    }

    /// A person is asked to connect only where nothing else does. A refusal that crossed with
    /// Crew's own try says to run the command again, and an ended one says what ended.
    #[tokio::test]
    async fn a_refusal_while_crew_reconnects_asks_for_no_connect() {
        let connect = format!(
            "{CONNECTION_NAME} is disconnected. Run biorouter crew connect, then try again."
        );
        let again =
            format!("Reconnecting to {CONNECTION_NAME}. Nothing was sent; try again in a moment.");
        for (state, reason, says) in [
            ("reconnecting", None, again.clone()),
            ("retrying", Some("network"), again.clone()),
            ("connected", None, again),
            ("needs_you", Some("sign_in_needed"), connect.clone()),
            ("needs_you", Some("stalled"), connect.clone()),
            ("off", Some("person"), connect),
            (
                "ended",
                Some("membership_ended"),
                format!("This computer is no longer a member of {CONNECTION_NAME}. If your host let you in again, run biorouter crew connect."),
            ),
            (
                "ended",
                Some("deleted"),
                format!("The host deleted {CONNECTION_NAME} on the server. Remove it from this computer with biorouter crew connections remove."),
            ),
        ] {
            let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with("/request") {
                    return Err(refuse(409, Some(NOT_CONNECTED), LEGACY_DISCONNECTED));
                }
                let mut answer = standard(method, path, body)?;
                if path == "/crew/connections" {
                    answer["connections"][0]["link"] = json!({"state": state, "reason": reason});
                }
                Ok(answer)
            };
            let (api, _) = api_with(OutputFormat::Text, handler);
            let error = run(&api, history("methods")).await.expect_err("refused");
            let error = api.worded_failure(error).await;
            let shown = failure(&error, OutputFormat::Text, "req-1", false).to_string();
            assert_eq!(shown, says, "{state} {reason:?}");
            assert_eq!(error_code(&error).as_deref(), Some(NOT_CONNECTED));
        }
    }

    /// CLI-6: a watch starts at the newest page by default, after the newest message with
    /// `--new-only`, at the oldest with `--from-start`, and at a cursor with `--after`.
    #[tokio::test]
    async fn a_watch_starts_at_the_newest_messages_unless_asked_otherwise() {
        let start = |after: Option<&str>, from_start: bool, new_only: bool| WatchArgs {
            channel: "methods".into(),
            after: after.map(str::to_owned),
            from_start,
            new_only,
        };
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let shape = |(cursor, initial): (Option<String>, Initial)| {
            (cursor, serde_json::to_value(initial).expect("initial"))
        };
        assert_eq!(
            shape(
                watch_start(&api, METHODS, &start(None, false, false))
                    .await
                    .unwrap()
            ),
            (None, json!("latest"))
        );
        assert_eq!(
            shape(
                watch_start(&api, METHODS, &start(None, true, false))
                    .await
                    .unwrap()
            ),
            (None, json!("all"))
        );
        assert_eq!(
            shape(
                watch_start(&api, METHODS, &start(Some("m-3"), false, false))
                    .await
                    .unwrap()
            ),
            (Some("m-3".into()), json!("all"))
        );
        assert!(fake.broker_calls().is_empty(), "no history read so far");
        assert_eq!(
            shape(
                watch_start(&api, METHODS, &start(None, false, true))
                    .await
                    .unwrap()
            ),
            (Some("m-9".into()), json!("all"))
        );
        assert_eq!(
            fake.broker_call("messages.history").expect("newest"),
            json!({"channel_id": METHODS, "latest": true, "limit": 1})
        );
    }

    /// A watch of `#methods` on a daemon that answers the nth observation with `streams[n]`, and
    /// each look at the connection after a stream's end with the next of `links`: a `(state,
    /// reason)`, or `None` as an older daemon sends no `link`. The last of either stays.
    /// Answers how the watch ended, what each observation asked for (`after`, `initial`), what
    /// was printed and what was said on standard error.
    async fn watched(
        format: OutputFormat,
        streams: Vec<Value>,
        links: Vec<Option<(&'static str, Option<&'static str>)>>,
    ) -> (anyhow::Error, Vec<Value>, Vec<String>, Vec<String>) {
        let observed = std::sync::atomic::AtomicUsize::new(0);
        let looked = std::sync::atomic::AtomicUsize::new(0);
        let (api, fake) = api_with(format, move |method, path, body| {
            if path.ends_with("/observe") {
                let nth = observed.fetch_add(1, Ordering::SeqCst);
                return Ok(streams[nth.min(streams.len() - 1)].clone());
            }
            let mut answer = standard(method, path, body)?;
            if path == "/crew/connections" && observed.load(Ordering::SeqCst) > 0 {
                let nth = looked.fetch_add(1, Ordering::SeqCst);
                if let Some((state, reason)) = links[nth.min(links.len() - 1)] {
                    answer["connections"][0]["link"] = json!({"state": state, "reason": reason});
                }
            }
            Ok(answer)
        });
        let args = WatchArgs {
            channel: "methods".into(),
            after: None,
            from_start: false,
            new_only: false,
        };
        let error = match watch(&api, args).await {
            Ok(_) => panic!("only an error ends a watch here"),
            Err(error) => error,
        };
        let asked = fake
            .sent()
            .into_iter()
            .filter(|sent| sent.path.ends_with("/observe"))
            .map(|sent| {
                let body = sent.body.expect("observe body");
                json!([body["after"], body["initial"]])
            })
            .collect();
        (error, asked, printed(&api), noted(&api))
    }

    /// A frame of `texts`, each a message whose cursor is its text.
    fn messages_frame(texts: &[&str]) -> Value {
        let messages: Vec<Value> = texts
            .iter()
            .map(|text| {
                json!({"id": format!("id-{text}"), "sequence": text, "channel_id": METHODS,
                    "actor_id": BOB, "body": text, "created_at": 1_790_214_015})
            })
            .collect();
        json!({"type": "messages", "channel_id": METHODS, "messages": messages,
            "cursor": texts.last(), "reset": false})
    }

    /// How the daemon ends an observation whose connection dropped.
    fn dropped_frame() -> Value {
        json!({"type": "error", "code": "observation_refused", "error": "Live updates stopped",
            "clear": true})
    }

    fn lost_channel_frame() -> Value {
        json!({"type": "error", "code": "channel_access_changed",
            "error": "You no longer have access to this channel", "clear": true})
    }

    fn state_frame() -> Value {
        json!({"type": "state", "connection_id": CONNECTION, "connection_mode": "private",
            "connection_policy_epoch": 1, "connection_institution_id": "ucsf",
            "snapshot": snapshot(), "runs": []})
    }

    const LOST: &str = "Connection lost. Waiting for Crew to reconnect.";
    const AGAIN: &str = "Connected again.";

    /// A drop ends the daemon's observation, not the watch: it waits while Crew connects again,
    /// and goes on after the last message it printed. Only standard error says so.
    #[tokio::test]
    async fn watch_continues_from_its_cursor_after_a_drop() {
        for format in [OutputFormat::Text, OutputFormat::StreamJson] {
            let (error, asked, out, err) = watched(
                format,
                vec![
                    json!([
                        state_frame(),
                        messages_frame(&["m-1", "m-2"]),
                        dropped_frame()
                    ]),
                    json!([state_frame(), messages_frame(&["m-3"]), dropped_frame()]),
                    json!([
                        state_frame(),
                        messages_frame(&["m-4"]),
                        lost_channel_frame()
                    ]),
                ],
                vec![
                    Some(("reconnecting", None)),
                    Some(("reconnecting", Some("network"))),
                    Some(("retrying", Some("network"))),
                    Some(("connected", None)),
                    Some(("reconnecting", None)),
                    Some(("connected", None)),
                ],
            )
            .await;
            assert_eq!(
                error.to_string(),
                "Stopped watching #methods: You no longer have access to this channel."
            );
            assert_eq!(
                asked,
                [
                    json!([null, "latest"]),
                    json!(["m-2", "all"]),
                    json!(["m-3", "all"])
                ]
            );
            assert_eq!(err, [LOST, AGAIN, LOST, AGAIN]);
            // Every message once, as a watch without a drop prints them.
            let (_, _, whole, quiet) = watched(
                format,
                vec![json!([
                    state_frame(),
                    messages_frame(&["m-1", "m-2", "m-3", "m-4"]),
                    lost_channel_frame()
                ])],
                vec![None],
            )
            .await;
            assert_eq!(out, whole);
            assert_eq!(out.len(), 4, "{out:?}");
            assert!(quiet.is_empty(), "{quiet:?}");
        }
    }

    /// What was posted while the connection was down is printed also where the watch had no
    /// message to go on from: a channel that was empty is read from its first message.
    #[tokio::test]
    async fn a_watch_misses_nothing_posted_during_a_drop() {
        for (before, then) in [
            (
                json!([state_frame(), messages_frame(&[]), dropped_frame()]),
                "all",
            ),
            // Nothing was seen, so it starts as it did.
            (json!([state_frame(), dropped_frame()]), "latest"),
        ] {
            let (_, asked, out, err) = watched(
                OutputFormat::Text,
                vec![
                    before,
                    json!([messages_frame(&["m-1"]), lost_channel_frame()]),
                ],
                vec![Some(("reconnecting", None)), Some(("connected", None))],
            )
            .await;
            assert_eq!(asked, [json!([null, "latest"]), json!([null, then])]);
            assert_eq!(out.len(), 1, "{out:?}");
            assert_eq!(err, [LOST, AGAIN]);
        }
    }

    /// A watch ends where nothing brings the connection back, and says what to do; and at once
    /// when it was refused for good.
    #[tokio::test]
    async fn a_watch_ends_where_crew_does_not_reconnect() {
        let down = format!("Stopped watching #methods: {CONNECTION_NAME} is disconnected. Run biorouter crew connect, then try again.");
        for (link, says) in [
            (Some(("needs_you", Some("sign_in_needed"))), down.clone()),
            (Some(("off", Some("person"))), down),
            (
                Some(("ended", Some("deleted"))),
                format!("Stopped watching #methods: The host deleted {CONNECTION_NAME} on the server. Remove it from this computer with biorouter crew connections remove."),
            ),
            // An older daemon does not say whether it connects again.
            (
                None,
                "Stopped watching #methods: Live updates stopped.".to_owned(),
            ),
        ] {
            let stream = || vec![json!([messages_frame(&["m-1"]), dropped_frame()])];
            let (error, asked, _, err) = watched(OutputFormat::Text, stream(), vec![link]).await;
            assert_eq!(error.to_string(), says);
            assert_eq!(asked.len(), 1);
            assert!(err.is_empty(), "{link:?}: {err:?}");
            let body = failure_body(&error, &says, "req-1");
            assert_eq!(body["code"], "observation_refused");
            assert_eq!(body["clear"], true);

            // Also after a while of waiting.
            let links = vec![Some(("reconnecting", None)), link];
            let (error, asked, _, err) = watched(OutputFormat::Text, stream(), links).await;
            assert_eq!(error.to_string(), says);
            assert_eq!(asked.len(), 1);
            assert_eq!(err, [LOST]);
        }
        let (error, asked, _, err) = watched(
            OutputFormat::Text,
            vec![json!([messages_frame(&["m-1"]), lost_channel_frame()])],
            vec![Some(("reconnecting", None))],
        )
        .await;
        assert_eq!(
            error.to_string(),
            "Stopped watching #methods: You no longer have access to this channel."
        );
        assert_eq!(asked.len(), 1);
        assert!(err.is_empty(), "{err:?}");
    }

    /// A connection that went silent reads connected for some seconds more, and one that came
    /// back at once reads connected again, so a refusal on it is tried again. Not for ever: a
    /// refusal of another kind would go on without a word.
    #[tokio::test]
    async fn a_watch_refused_on_a_live_connection_tries_a_few_times() {
        let connected = || vec![Some(("connected", None))];
        let (error, asked, out, err) = watched(
            OutputFormat::Text,
            vec![
                json!([messages_frame(&["m-1"]), dropped_frame()]),
                json!([dropped_frame()]),
                json!([messages_frame(&["m-2"]), lost_channel_frame()]),
            ],
            connected(),
        )
        .await;
        assert!(error.to_string().contains("You no longer have access"));
        assert_eq!(asked.last(), Some(&json!(["m-1", "all"])));
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(err.is_empty(), "{err:?}");

        let (error, asked, _, err) = watched(
            OutputFormat::Text,
            vec![json!([state_frame(), dropped_frame()])],
            connected(),
        )
        .await;
        assert_eq!(
            error.to_string(),
            "Stopped watching #methods: Live updates stopped."
        );
        assert_eq!(asked.len(), 1 + WATCH_TRIES);
        assert!(err.is_empty(), "{err:?}");
    }

    /// CLI-5: a watch the daemon ended prints one error value, the frame and the failure in
    /// one, not a frame followed by a second error object.
    #[tokio::test]
    async fn a_stopped_watch_is_one_error_value() {
        let (api, _) = api_with(OutputFormat::StreamJson, standard);
        let state = std::sync::Mutex::new(WatchState::default());
        let error = match watch_event(
            &api,
            &state,
            "#methods",
            ObserveEvent::Error {
                code: "channel_access_changed".into(),
                error: "You no longer have access to this channel".into(),
                clear: true,
            },
        )
        .await
        {
            Ok(_) => panic!("an error frame ends the watch"),
            Err(error) => error,
        };
        let message = safe_lines(&error_text(&error));
        assert_eq!(
            message,
            "Stopped watching #methods: You no longer have access to this channel."
        );
        let body = failure_body(&error, &message, "req-1");
        assert_eq!(
            body,
            json!({"type": "error", "code": "channel_access_changed", "clear": true,
                   "error": message, "request_id": "req-1"})
        );
    }

    #[test]
    fn crew_watch_stops_in_a_sentence_without_a_code_or_the_cursor() {
        assert_eq!(
            watch_stopped("#general", "You no longer have access to this channel"),
            "Stopped watching #general: You no longer have access to this channel."
        );
        assert_eq!(
            watch_stopped(
                "#general",
                "Your access to a channel in this workspace changed."
            ),
            "Stopped watching #general: Your access to a channel in this workspace changed."
        );
        assert_eq!(watch_stopped("#general", " "), "Stopped watching #general.");
        // CLI-4: a label the CLI isolated is printed once, not escaped again.
        let stopped = watch_stopped("\u{2068}#données\u{2069}", "Live updates stopped");
        assert_eq!(
            stopped,
            "Stopped watching \u{2068}#données\u{2069}: Live updates stopped."
        );
        assert_eq!(safe_lines(&stopped), stopped);
        let text = watch_stopped("#general", "Live updates stopped");
        assert!(!text.contains('['), "{text}");
        assert!(!text.to_ascii_lowercase().contains("cursor"), "{text}");
    }

    #[tokio::test]
    async fn a_broker_refusal_is_said_in_its_own_words_with_the_flag_that_acts_on_it() {
        let approved = "already_approved: You already entered a code for @bob. If it didn't match their computer, enter the code they sent and choose Replace.";
        let (api, _) = api_with(OutputFormat::Text, move |method, path, body| {
            if path.ends_with("/request")
                && body.and_then(|body| body["method"].as_str()) == Some("enrollment.approve")
            {
                return Err(refuse_broker("already_approved", approved));
            }
            standard(method, path, body)
        });
        let error = run(
            &api,
            CrewCommand::Enroll(EnrollmentCommand::Approve {
                person: "@bob".into(),
                code: "7QK2-M9XA-3JTP-WZ4D".into(),
                replace: false,
            }),
        )
        .await
        .expect_err("already approved");
        let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
        assert_eq!(
            shown,
            "You already entered a code for @bob.\nIf it didn't match their computer, run: biorouter crew enroll approve @bob <code> --replace"
        );
        assert!(!shown.contains("Daemon returned"), "{shown}");
        assert!(!shown.contains("already_approved:"), "{shown}");
        // A refusal is a definite answer, so no retry is offered, and scripts keep both codes.
        assert!(!shown.contains("req-1"));
        assert_eq!(error_code(&error).as_deref(), Some("crew_request_refused"));
        assert_eq!(
            error.chain().find_map(broker_refusal).map(|(code, _)| code),
            Some("already_approved")
        );

        // Without a broker code (another route's refusal), the daemon's own sentence is
        // printed as it is, without the status (FILES2-N4).
        let other = refuse(
            404,
            Some("crew_grant_not_found"),
            "No Crew grant for this session.",
        );
        assert_eq!(
            failure(&other, OutputFormat::Text, "req-1", false).to_string(),
            "No Crew grant for this session."
        );
    }

    /// FILES2-N4, CLIDOCS-F6: a daemon refusal with a code and a sentence of its own prints
    /// that sentence alone, whatever the code; only a refusal with no code keeps the
    /// `Daemon returned NNN:` prefix. JSON keeps the code, and the sentence is its `error`.
    #[test]
    fn a_typed_daemon_refusal_prints_its_own_sentence_without_the_status() {
        let shown =
            |error: &anyhow::Error| failure(error, OutputFormat::Text, "req-1", false).to_string();
        for (code, sentence) in [
            ("crew_folder_shared", "Choose a folder owned by your account that other accounts can't change."),
            ("crew_file_name_hidden", "“.Rprofile” starts with a dot, which Crew doesn't save into your home. Choose a name without the leading dot."),
            ("crew_file_is_program", "“run.sh” is a program. Choose another name, or save it in another folder."),
            ("crew_file_is_credential", "“id_ed25519” looks like a credential file. Crew doesn't share credential files."),
            ("crew_profile_refused", "Crew couldn't read its saved settings."),
            ("crew_transfer_refused", "That file selection expired. Select the file again."),
            ("crew_invitation_conflict", "This invitation doesn't match “lab”, which this computer already has for the same workspace. Ask your host to send it again, and compare the fingerprint."),
            ("crew_grant_not_found", "No Crew grant for this session."),
            ("crew_connection_not_found", "No such connection."),
        ] {
            let error = refuse(400, Some(code), sentence);
            let text = shown(&error);
            assert_eq!(text, sentence, "{code}");
            assert!(!text.contains("Daemon returned"), "{code}: {text}");
            let body = failure_body(&error, &safe_lines(&error_text(&error)), "req-1");
            assert_eq!(body["code"], code);
            assert_eq!(body["error"], sentence);
        }
        // An existing file names the flag that replaces it, not the desktop's Replace button.
        let exists = refuse(
            400,
            Some("crew_destination_exists"),
            "A file named “counts.csv” already exists. Replace it, or choose another name.",
        );
        assert_eq!(
            shown(&exists),
            "A file named “counts.csv” already exists. Add --overwrite to replace it, or save it under another name."
        );
        // A refusal with no code has no sentence of its own the CLI can vouch for.
        let untyped = refuse(400, None, "Something went wrong");
        assert_eq!(shown(&untyped), "Daemon returned 400: Something went wrong");
        // An empty sentence keeps the status too.
        let empty = refuse(409, Some("crew_request_refused"), "  ");
        assert!(shown(&empty).starts_with("Daemon returned 409:"));
    }

    /// SF2-N6, CLIDOCS-F8: a command with several saved connections and no `--connection`, and
    /// `auth` with no terminal, are usage refusals: exit status 2 (`NeedsTerminal` is what
    /// `main` exits 2 on), a code in JSON, and nothing sent.
    #[tokio::test]
    async fn a_missing_connection_choice_and_auth_without_a_terminal_exit_with_the_usage_status() {
        let two = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if (method, path) == ("GET", "/crew/connections") {
                return Ok(json!({"connections": [
                    {"id": CONNECTION, "name": "UCSF HPC", "ssh_target": "bob@hpc", "workspace_id": "w", "status": "connected"},
                    {"id": "c0ffee00-0000-4000-8000-000000000009", "name": "Stanford", "ssh_target": "bob@su", "workspace_id": "v", "status": "connected"}
                ]}));
            }
            standard(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Json, two);
        let error = run(&api, history("methods")).await.expect_err("which one?");
        assert!(fake.broker_calls().is_empty(), "nothing was sent");
        assert_eq!(error_code(&error).as_deref(), Some(CONNECTION_REQUIRED));
        let exit = failure(&error, OutputFormat::Json, "req-1", false);
        assert!(exit.downcast_ref::<NeedsTerminal>().is_some(), "exit 2");
        assert!(exit.to_string().contains("--connection NAME"), "{exit}");
        let body = failure_body(&error, &safe_lines(&error_text(&error)), "req-1");
        assert_eq!(body["code"], CONNECTION_REQUIRED);

        let auth: anyhow::Error =
            needs_terminal::require(false, crate::daemon_client::AUTH_NEEDS_A_TERMINAL)
                .unwrap_err()
                .into();
        let exit = failure(&auth, OutputFormat::Json, "req-1", false);
        assert!(exit.downcast_ref::<NeedsTerminal>().is_some(), "exit 2");
        let body = failure_body(&auth, &safe_lines(&error_text(&auth)), "req-1");
        assert_eq!(body["code"], NEEDS_TERMINAL_CODE);
        assert!(body["error"]
            .as_str()
            .is_some_and(|text| text.contains("biorouter crew connect")));
    }

    /// AGT2-N5: a JSON failure carries the daemon's structured refusal fields, so a script
    /// reads the modes or institutions that failed without parsing the sentence. What the CLI
    /// writes itself (`error`, `request_id`, `code`) is never replaced by the daemon's.
    #[test]
    fn a_json_failure_keeps_the_daemons_structured_refusal_fields() {
        let mode: anyhow::Error = DaemonRefusal::for_test(
            400,
            json!({
                "code": "crew_mode_mismatch",
                "error": "Crew refused this.",
                "actual_mode": "private",
                "expected_mode": "public",
                "request_id": "the-daemons-own",
            }),
        )
        .into();
        let body = failure_body(&mode, &safe_lines(&error_text(&mode)), "req-1");
        assert_eq!(body["code"], "crew_mode_mismatch");
        assert_eq!(body["actual_mode"], "private");
        assert_eq!(body["expected_mode"], "public");
        assert_eq!(body["request_id"], "req-1", "the CLI's own request ID");
        assert_eq!(
            body["error"],
            "Your connection is Private, but this request required Public. Nothing was sent."
        );

        let details = json!({"model": "gpt-5.5", "approved_for": ["ucsf"], "workspace": "okafor-lab", "workspace_institution": "stanford-synthetic"});
        let institution: anyhow::Error = DaemonRefusal::for_test(
            400,
            json!({
                "code": "crew_institution_mismatch",
                "error": "Crew institution does not match the model's resolved affiliation; choose a local model or a model approved for this institution",
                "institution_refusal": details,
                "workspace": "okafor-lab",
            }),
        )
        .into();
        // Worded by a command, the refusal is still its source, so its fields still come out.
        let worded = anyhow::Error::from(Worded {
            sentence: "Said for a person.".into(),
            source: institution,
        });
        let body = failure_body(&worded, &safe_lines(&error_text(&worded)), "req-1");
        assert_eq!(body["institution_refusal"], details);
        assert_eq!(body["workspace"], "okafor-lab");
        assert_eq!(body["code"], "crew_institution_mismatch");
        assert_eq!(body["error"], "Said for a person.");

        // T3-CLI-10: a save refused because its institution is not the workspace's own
        // (T3-BE-4) keeps `workspace_institution`, the one institution a script can retry with.
        let save: anyhow::Error = DaemonRefusal::for_test(
            400,
            json!({
                "code": "crew_institution_mismatch",
                "error": "This connection is for ucsf, but okafor-lab belongs to stanford-synthetic. Use stanford-synthetic here.",
                "connection_institution": "ucsf",
                "workspace_institution": "stanford-synthetic",
                "workspace": "okafor-lab",
            }),
        )
        .into();
        let text = safe_lines(&error_text(&save));
        assert_eq!(
            text,
            "This connection is for ucsf, but okafor-lab belongs to stanford-synthetic. Use stanford-synthetic here."
        );
        let body = failure_body(&save, &text, "req-1");
        assert_eq!(body["code"], "crew_institution_mismatch");
        assert_eq!(body["workspace_institution"], "stanford-synthetic");
        assert_eq!(body["connection_institution"], "ucsf");
        assert_eq!(body["workspace"], "okafor-lab");

        // AGT2-N6: a refusal's diagnostic detail reaches JSON, and never the sentence.
        let unreadable: anyhow::Error = DaemonRefusal::for_test(
            409,
            json!({
                "code": "crew_registry_unreadable",
                "error": "Crew's saved settings can't be read, so nothing was changed. Update Biorouter, then try again.",
                "detail": "unknown variant `bogus_future_variant`, expected one of `chat`, `task`",
            }),
        )
        .into();
        let text = safe_lines(&error_text(&unreadable));
        assert_eq!(
            text,
            "Crew's saved settings can't be read, so nothing was changed. Update Biorouter, then try again."
        );
        let body = failure_body(&unreadable, &text, "req-1");
        assert_eq!(body["code"], "crew_registry_unreadable");
        assert_eq!(
            body["detail"],
            "unknown variant `bogus_future_variant`, expected one of `chat`, `task`"
        );
    }

    /// T3-CLI-10: every field of the daemon's `CrewError`, as the generated OpenAPI document
    /// describes it, is either copied into a JSON failure (`REFUSAL_FIELDS`) or written by the
    /// CLI itself (`CLI_WRITTEN_FIELDS`). A field the daemon adds then fails here instead of
    /// silently leaving `--output-format json`, as `workspace_institution` did. The reverse
    /// holds too, so a misspelt entry that could never match is caught.
    #[test]
    fn every_crew_error_field_reaches_json_output_or_is_written_by_the_cli() {
        use crate::daemon_client::{CLI_WRITTEN_FIELDS, REFUSAL_FIELDS};
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/desktop/openapi.json");
        let document: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("read {}: {error}", path.display())),
        )
        .expect("openapi.json is JSON");
        let properties = document["components"]["schemas"]["CrewError"]["properties"]
            .as_object()
            .expect("openapi.json describes CrewError's properties");
        assert!(
            properties.len() > CLI_WRITTEN_FIELDS.len(),
            "CrewError has only {} properties",
            properties.len()
        );
        let dropped: Vec<&str> = properties
            .keys()
            .map(String::as_str)
            .filter(|key| !REFUSAL_FIELDS.contains(key) && !CLI_WRITTEN_FIELDS.contains(key))
            .collect();
        assert!(
            dropped.is_empty(),
            "CrewError fields a JSON failure would drop: {dropped:?}. Add each to REFUSAL_FIELDS in daemon_client.rs, or write it in failure_body and list it in CLI_WRITTEN_FIELDS."
        );
        let unknown: Vec<&str> = REFUSAL_FIELDS
            .iter()
            .chain(CLI_WRITTEN_FIELDS)
            .copied()
            .filter(|key| !properties.contains_key(*key))
            .collect();
        assert!(
            unknown.is_empty(),
            "fields the CLI keeps that CrewError does not have: {unknown:?}"
        );
        for key in REFUSAL_FIELDS {
            assert!(
                !CLI_WRITTEN_FIELDS.contains(key),
                "{key} is both copied and written by the CLI"
            );
        }
    }

    /// CLI-7: a connect the server refused is said in words with what to run, then the code
    /// the manual's table is keyed on and OpenSSH's own words; JSON keeps the code and detail.
    #[tokio::test]
    async fn a_refused_connect_says_what_to_run_with_the_code_and_details() {
        const TRANSPORT: &str = "Crew SSH failure [ssh_eof; child_before_cleanup=exit_255]: ssh exited; reconnect. Submitted operation outcome may be unknown; inspect history before retrying";
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/connect") {
                return Err(FakeRefusal {
                    status: 400,
                    code: Some("crew_ssh_auth_required".into()),
                    broker_code: None,
                    institution_refusal: None,
                    connection_institution: None,
                    message: TRANSPORT.into(),
                    detail: Some(
                        "bob@hpc: Permission denied (publickey,password).\nsecond line".into(),
                    ),
                    modes: None,
                    fields: Default::default(),
                }
                .into());
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let error = run(&api, CrewCommand::Connect).await.expect_err("refused");
        let shown = failure(&error, OutputFormat::Text, "req-1", false).to_string();
        assert_eq!(
            shown,
            "The server wants your password or a verification code. Run biorouter crew auth to sign in.\n  Code: crew_ssh_auth_required\n  Details: bob@hpc: Permission denied (publickey,password).\n    second line"
        );
        assert!(!shown.contains("Submitted operation"), "{shown}");
        let body = failure_body(&error, &shown, "req-1");
        assert_eq!(body["code"], "crew_ssh_auth_required");
        assert_eq!(
            body["detail"],
            "bob@hpc: Permission denied (publickey,password).\nsecond line"
        );

        for code in [
            "crew_ssh_auth_required",
            "crew_ssh_key_refused",
            "crew_broker_not_running",
            "crew_ssh_host_key_unknown",
            "crew_ssh_host_key_changed",
            "crew_ssh_unreachable",
            "crew_bridge_missing",
            "crew_ssh_failed",
            "crew_workspace_identity_mismatch",
        ] {
            let text = output::connect_failure_text(code).expect(code);
            assert!(text.ends_with('.'), "{code}: {text}");
        }
        assert!(output::connect_failure_text("crew_request_refused").is_none());
        // Another refusal keeps its own sentence.
        let other = refuse(
            404,
            Some("crew_connection_not_found"),
            "No such connection.",
        );
        assert_eq!(
            failure(&other, OutputFormat::Text, "req-1", false).to_string(),
            "No such connection."
        );
    }

    /// A daemon whose broker refuses `method` with `code: text`, as a daemon with `broker_code`
    /// forwards it; `blob.status` places every attachment in #general.
    fn refusing(
        method: &'static str,
        code: &'static str,
        text: &'static str,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method_: &str, path: &str, body: Option<&Value>| match body
            .and_then(|body| body["method"].as_str())
        {
            Some(called) if called == method => Err(refuse_broker(code, text)),
            Some("blob.status") => {
                Ok(json!({"id": "b", "channel_id": GENERAL, "name": "counts.csv"}))
            }
            _ => standard(method_, path, body),
        }
    }

    /// DW-11, M20, FILES-F9: a refusal names the channel the command acted on, and where a
    /// file came from, in text; JSON keeps both codes.
    #[tokio::test]
    async fn a_refusal_names_the_channel_the_command_acted_on() {
        let shown =
            |error: &anyhow::Error| failure(error, OutputFormat::Text, "req-1", true).to_string();
        let (api, _) = api_with(
            OutputFormat::Text,
            refusing(
                "channel.rename",
                "forbidden",
                "forbidden: current owner required",
            ),
        );
        let error = run(
            &api,
            CrewCommand::Channels(ChannelCommand::Rename {
                channel: "methods".into(),
                name: "methods-2".into(),
            }),
        )
        .await
        .expect_err("not the owner");
        assert_eq!(shown(&error), "Only #methods's owner can do this.");
        let body = failure_body(&error, &safe_lines(&error_text(&error)), "req-1");
        assert_eq!(body["code"], "crew_request_refused");
        assert_eq!(body["broker_code"], "forbidden");
        assert_eq!(body["error"], "Only #methods's owner can do this.");

        // An ID the resolver never saw is named from the person's snapshot.
        let (api, _) = api_with(
            OutputFormat::Text,
            refusing(
                "message.post",
                "channel_archived",
                "channel_archived: channel is read-only",
            ),
        );
        let send = |channel: &str, attachments: Vec<String>| {
            CrewCommand::Send(SendArgs {
                channel: channel.into(),
                text: Some("hi".into()),
                input: None,
                attachments,
                references: Vec::new(),
            })
        };
        let error = run(&api, send(METHODS, Vec::new()))
            .await
            .expect_err("archived");
        assert_eq!(shown(&error), "#methods is archived, so it's read-only.");

        let (api, _) = api_with(
            OutputFormat::Text,
            refusing(
                "message.post",
                "forbidden",
                "forbidden: attachment provenance cannot be dropped",
            ),
        );
        let error = run(&api, send("methods", vec!["b".into()]))
            .await
            .expect_err("shared elsewhere");
        assert_eq!(
            shown(&error),
            "That file was shared in #general. Share it there, or upload it again here."
        );
    }

    /// R-2: a server that can no longer save tells its host what to do, and a member whom to
    /// ask; neither is told to "restart and recover".
    #[tokio::test]
    async fn a_server_that_cannot_save_tells_the_host_what_to_do_and_members_whom_to_ask() {
        const WEDGED: &str = "storage_failed: restart and recover before further mutations";
        let (api, _) = api_with(
            OutputFormat::Text,
            refusing("message.post", "storage_failed", WEDGED),
        );
        let post = || {
            CrewCommand::Send(SendArgs {
                channel: "methods".into(),
                text: Some("hi".into()),
                input: None,
                attachments: Vec::new(),
                references: Vec::new(),
            })
        };
        let error = run(&api, post()).await.expect_err("wedged");
        // Alice hosts lab (her UID is the host's), on the server her login names.
        let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
        assert!(
            shown.starts_with("The workspace server can't save changes right now.\nYou host this workspace. Free space on hpc if it is full, then restart Crew there"),
            "{shown}"
        );
        assert!(!shown.contains("--request-id"), "a refusal: {shown}");

        // W2-BRK-3: a change that may have been saved offers the one safe retry.
        const MAYBE: &str = "storage_full: The workspace server ran out of disk space while saving this change, so it may not have been saved. Reading still works. Ask the host to free space on the server and restart Crew.";
        let (api, _) = api_with(
            OutputFormat::Text,
            refusing("message.post", "storage_full", MAYBE),
        );
        let error = run(&api, post()).await.expect_err("maybe saved");
        let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
        assert!(
            shown.ends_with("Retry safely with --request-id req-1"),
            "{shown}"
        );

        let member = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match body.and_then(|body| body["method"].as_str()) {
                Some("workspace.snapshot") => {
                    let mut snapshot = snapshot();
                    snapshot["actor"] = json!({"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001});
                    Ok(snapshot)
                }
                Some("message.post") => Err(refuse_broker("storage_failed", WEDGED)),
                _ => standard(method, path, body),
            }
        };
        let (api, _) = api_with(OutputFormat::Text, member);
        let error = run(&api, post()).await.expect_err("wedged");
        assert_eq!(
            failure(&error, OutputFormat::Text, "req-1", true).to_string(),
            "The workspace server can't save changes right now. Ask \"Alice Chen\" (@alice) to restart Crew."
        );
    }

    /// MSG2-N7: a message over the workspace's 64 KB limit is refused before anything is sent,
    /// as a usage error with the size and what to do instead; the broker's own refusal of one
    /// is said in the same words.
    #[tokio::test]
    async fn a_message_too_long_is_refused_before_it_is_sent() {
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(
            &api,
            CrewCommand::Send(SendArgs {
                channel: "methods".into(),
                text: Some("x".repeat(65_537)),
                input: None,
                attachments: Vec::new(),
                references: Vec::new(),
            }),
        )
        .await
        .expect_err("too long");
        assert!(fake.sent().is_empty(), "nothing was sent");
        let exit = failure(&error, OutputFormat::Text, "req-1", false);
        assert!(exit.downcast_ref::<NeedsTerminal>().is_some(), "exit 2");
        assert_eq!(exit.to_string(), output::MESSAGE_TOO_LONG);
        assert_eq!(error_code(&error).as_deref(), Some(MESSAGE_TOO_LONG_CODE));
        // Control characters count as the broker counts them, escaped.
        let (api, fake) = api_with(OutputFormat::Text, standard);
        run(
            &api,
            CrewCommand::Send(SendArgs {
                channel: "methods".into(),
                text: Some("\u{1}".repeat(30_000)),
                input: None,
                attachments: Vec::new(),
                references: Vec::new(),
            }),
        )
        .await
        .expect_err("too long escaped");
        assert!(fake.sent().is_empty());
        // At the limit, it is posted.
        let (api, fake) = api_with(OutputFormat::Text, standard);
        run(
            &api,
            CrewCommand::Send(SendArgs {
                channel: "methods".into(),
                text: Some("x".repeat(65_536)),
                input: None,
                attachments: Vec::new(),
                references: Vec::new(),
            }),
        )
        .await
        .expect("posted");
        assert!(fake.broker_call("message.post").is_some());
        // The broker's refusal of one says the same.
        let refused = refuse_broker("invalid_params", "invalid_params: message too long");
        assert_eq!(
            failure(&refused, OutputFormat::Text, "req-1", false).to_string(),
            output::MESSAGE_TOO_LONG
        );
    }

    /// MSG2-N6: a full workspace tells its host what the host can do, never to "ask the host";
    /// a member still reads the member's words.
    #[tokio::test]
    async fn a_full_workspace_tells_its_host_what_to_do() {
        let post = || {
            CrewCommand::Send(SendArgs {
                channel: "methods".into(),
                text: Some("hi".into()),
                input: None,
                attachments: Vec::new(),
                references: Vec::new(),
            })
        };
        for (text, host_says) in [
            (
                "quota_exceeded: workspace logical state is full; reads remain available and the host can still remove members and change policy, but further changes require a new workspace; in-place pruning of history is not supported",
                "This workspace is full. Reading still works, and you can still remove members and change its privacy. To keep posting, start a new workspace.",
            ),
            (
                "quota_exceeded: workspace logical state exceeds 16 MiB; reads remain available but further mutations require a new workspace or a supported retention upgrade; in-place pruning is not supported",
                "This workspace has grown past the size Crew supports and cannot take more changes. To keep working together, start a new workspace.",
            ),
        ] {
            // Alice hosts lab.
            let (api, _) = api_with(
                OutputFormat::Text,
                move |method: &str, path: &str, body: Option<&Value>| match body
                    .and_then(|body| body["method"].as_str())
                {
                    Some("message.post") => Err(refuse_broker("quota_exceeded", text)),
                    _ => standard(method, path, body),
                },
            );
            let error = run(&api, post()).await.expect_err("full");
            let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
            assert_eq!(shown, host_says);
            assert!(!shown.contains("Ask the host"), "{shown}");
            let body = failure_body(&error, &safe_lines(&error_text(&error)), "req-1");
            assert_eq!(body["broker_code"], "quota_exceeded");

            // Bob is a member.
            let (api, _) = api_with(
                OutputFormat::Text,
                move |method: &str, path: &str, body: Option<&Value>| match body
                    .and_then(|body| body["method"].as_str())
                {
                    Some("message.post") => Err(refuse_broker("quota_exceeded", text)),
                    Some("workspace.snapshot") => {
                        let mut snapshot = snapshot();
                        snapshot["actor"] = json!({"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001});
                        Ok(snapshot)
                    }
                    _ => standard(method, path, body),
                },
            );
            let error = run(&api, post()).await.expect_err("full");
            let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
            assert!(shown.ends_with("Ask the host about starting a new workspace."), "{shown}");
        }
    }

    /// SF-F4, DW-12: the daemon's typed institution and privacy-mode refusals are said from
    /// their details, naming both sides, and keep their codes.
    #[tokio::test]
    async fn institution_and_mode_refusals_name_both_sides() {
        let typed = |code: &'static str,
                     message: &'static str,
                     details: Option<Value>,
                     modes: Option<(&str, &str)>| {
            let modes = modes.map(|(actual, expected)| (actual.to_owned(), expected.to_owned()));
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with("/grant")
                    || path.ends_with("/request")
                        && body.and_then(|body| body["method"].as_str()) == Some("message.post")
                {
                    return Err(FakeRefusal {
                        status: 400,
                        code: Some(code.into()),
                        broker_code: None,
                        institution_refusal: details.clone(),
                        connection_institution: None,
                        message: message.into(),
                        detail: None,
                        modes: modes.clone(),
                        fields: Default::default(),
                    }
                    .into());
                }
                standard(method, path, body)
            }
        };
        let details = json!({"model": "gpt-5.5", "approved_for": ["ucsf"], "workspace": "okafor-lab", "workspace_institution": "stanford"});
        // The daemon's model refusal as `check_provider` words it (`crew/institution.rs`).
        let (api, _) = api_with(
            OutputFormat::Text,
            typed(
                "crew_institution_mismatch",
                "Crew institution does not match the model's resolved affiliation; choose a local model or a model approved for this institution",
                Some(details),
                None,
            ),
        );
        let error = run(
            &api,
            CrewCommand::Grants(GrantCommand::Grant {
                session: SESSION.into(),
                channel: "methods".into(),
                context_channels: Vec::new(),
            }),
        )
        .await
        .expect_err("another institution");
        assert_eq!(
            failure(&error, OutputFormat::Text, "req-1", true).to_string(),
            "gpt-5.5 is approved for UCSF. okafor-lab uses stanford. Choose a model approved for stanford, or a local model."
        );
        assert_eq!(
            error_code(&error).as_deref(),
            Some("crew_institution_mismatch")
        );

        let (api, _) = api_with(
            OutputFormat::Text,
            typed(
                "crew_mode_mismatch",
                "Crew refused this.",
                None,
                Some(("private", "public")),
            ),
        );
        let error = run(
            &api,
            CrewCommand::Send(SendArgs {
                channel: "methods".into(),
                text: Some("hi".into()),
                input: None,
                attachments: Vec::new(),
                references: Vec::new(),
            }),
        )
        .await
        .expect_err("the other mode");
        let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
        assert_eq!(
            shown,
            "Your connection is Private, but this request required Public. Nothing was sent."
        );
        assert!(!shown.contains("privacy changed"), "{shown}");
        assert_eq!(error_code(&error).as_deref(), Some("crew_mode_mismatch"));
    }

    /// W2-CLI-7: admission refuses a connection set to another institution than the
    /// workspace's before it judges any model, and its refusal carries the model's details as
    /// well as `connection_institution`. That is the daemon's own sentence, as the desktop
    /// prints it, never the model sentence: "gpt-5.5 is approved for ucsf. lab uses ucsf."
    /// contradicts itself, and its advice (a local model) is refused too.
    #[tokio::test]
    async fn a_connection_set_to_another_institution_keeps_the_daemons_sentence() {
        // `crew/institution.rs` admission, for a connection set to stanford in lab (ucsf).
        const SENTENCE: &str = "This connection is for stanford, but lab belongs to ucsf.";
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/grant") || path.ends_with("/runs") && method == "POST" {
                return Err(FakeRefusal {
                    status: 400,
                    code: Some(INSTITUTION_MISMATCH.into()),
                    broker_code: None,
                    institution_refusal: Some(json!({
                        "model": "gpt-5.5",
                        "approved_for": ["ucsf"],
                        "workspace": "lab",
                        "workspace_institution": "ucsf",
                    })),
                    connection_institution: Some("stanford".into()),
                    message: SENTENCE.into(),
                    detail: None,
                    modes: None,
                    fields: Default::default(),
                }
                .into());
            }
            standard(method, path, body)
        };
        let grant = CrewCommand::Grants(GrantCommand::Grant {
            session: SESSION.into(),
            channel: "methods".into(),
            context_channels: Vec::new(),
        });
        let start = CrewCommand::Tasks(TaskCommand::Start {
            channel: "#methods".into(),
            prompt: TextInput {
                text: Some("Summarize".into()),
                input: None,
            },
            provider: Some("versa_azure".into()),
            model: Some("gpt-5.5".into()),
            context_channels: Vec::new(),
            allow_posting: true,
        });
        for (name, command) in [("grants grant", grant), ("tasks start", start)] {
            let (api, _) = api_with(OutputFormat::Text, handler);
            let error = run(&api, command).await.expect_err(name);
            let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
            assert_eq!(shown, SENTENCE, "{name}");
            assert!(!shown.contains("approved for"), "{name}: {shown}");
            assert!(!shown.contains("local model"), "{name}: {shown}");
            assert_eq!(
                error_code(&error).as_deref(),
                Some(INSTITUTION_MISMATCH),
                "{name}"
            );
        }
        // The same details under the model refusal's words are still the model sentence, and
        // so is a daemon's model refusal that names no connection institution.
        for message in [
            "Crew institution does not match the model's resolved affiliation; choose a local model or a model approved for this institution",
            "Crew refused this model.",
        ] {
            assert!(is_model_refusal(message, None), "{message}");
        }
        assert!(is_model_refusal(
            "Crew institution does not match the model's resolved affiliation; choose a local model or a model approved for this institution",
            Some("stanford"),
        ));
        assert!(!is_model_refusal(SENTENCE, Some("stanford")));
    }

    /// W2-CLI-14: a request the daemon never sent is said in the daemon's own sentence, which
    /// names the cause and whether trying again can help, in text and in JSON's `error`, under
    /// the code `crew_not_sent` and with no retry line. These are `lost_request`'s sentences in
    /// `crates/biorouter/src/crew/mod.rs`, for workspace lab and `bob@hpc`.
    #[tokio::test]
    async fn a_request_the_daemon_never_sent_keeps_the_daemons_sentence() {
        const SIGN_IN_REFUSED: &str = "Couldn't sign in to hpc as bob: the server refused this computer's SSH key. Nothing was sent.";
        const SERVER_UNREACHABLE: &str =
            "lab's server couldn't be reached, so nothing was sent. Try again once Crew reconnects.";
        const DROPPED: &str =
            "The connection to lab dropped before it answered. Nothing changed; try again.";
        const UNREACHABLE: &str = "Biorouter couldn't reach lab, so nothing was sent.";
        for sentence in [SIGN_IN_REFUSED, SERVER_UNREACHABLE, DROPPED, UNREACHABLE] {
            let (api, fake) = api_with(
                OutputFormat::Text,
                move |method: &str, path: &str, body: Option<&Value>| {
                    if body.and_then(|body| body["method"].as_str()) == Some("message.post") {
                        return Err(FakeRefusal {
                            status: 503,
                            code: Some(NOT_SENT.into()),
                            broker_code: None,
                            institution_refusal: None,
                            connection_institution: None,
                            message: sentence.into(),
                            detail: None,
                            modes: None,
                            fields: Default::default(),
                        }
                        .into());
                    }
                    standard(method, path, body)
                },
            );
            let error = run(
                &api,
                CrewCommand::Send(SendArgs {
                    channel: "methods".into(),
                    text: Some("hi".into()),
                    input: None,
                    attachments: Vec::new(),
                    references: Vec::new(),
                }),
            )
            .await
            .expect_err(sentence);
            assert!(
                fake.broker_calls()
                    .iter()
                    .any(|(method, _)| method == "message.post"),
                "the post reached the daemon"
            );
            // The post carried the request ID, so a retry line would be offered if the daemon's
            // answer were uncertain. It is not: nothing was sent.
            let shown = failure(&error, OutputFormat::Text, "req-1", true).to_string();
            assert_eq!(shown, sentence);
            assert!(!shown.contains("--request-id"), "{shown}");
            let line = failure_json(
                &error,
                &safe_lines(&error_text(&error)),
                "req-1",
                OutputFormat::Json,
            )
            .expect("JSON output");
            let body: Value = serde_json::from_str(&line).expect("one JSON value");
            assert_eq!(body["error"], sentence);
            assert_eq!(body["code"], NOT_SENT);
        }
        // A key the server refuses is refused every time: nothing tells the person to run the
        // same command again.
        let refused = refuse(503, Some(NOT_SENT), SIGN_IN_REFUSED);
        let shown = failure(&refused, OutputFormat::Text, "req-1", true).to_string();
        assert!(shown.contains("refused this computer's SSH key"), "{shown}");
        assert!(!shown.contains("run it again"), "{shown}");
    }

    #[test]
    fn a_broker_refusal_keeps_terminal_controls_escaped() {
        let error = refuse_broker(
            "not_invited",
            "not_invited: @eve has no pending invitation.\u{1b}[2J Invite them first.",
        );
        let shown = failure(&error, OutputFormat::Text, "req-1", false).to_string();
        assert!(!shown.contains('\u{1b}'), "{shown}");
        assert!(shown.contains("\\u{1b}[2J"), "{shown}");
    }

    /// CLI-14: a confirmation with no terminal to ask in is the usage refusal, status 2, in
    /// text and JSON alike, and nothing is sent.
    #[tokio::test]
    async fn a_confirmation_without_a_terminal_exits_with_the_usage_status() {
        let revoke = CrewCommand::Enroll(EnrollmentCommand::Revoke {
            member: "@bob".into(),
            confirm: None,
        });
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(&api, revoke).await.expect_err("no terminal");
        let shown = failure(&error, OutputFormat::Text, "req-1", false);
        assert!(shown.downcast_ref::<NeedsTerminal>().is_some(), "{shown:?}");
        assert!(shown.to_string().contains("--confirm @bob"), "{shown}");
        assert_eq!(
            failure_body(&error, "m", "req-1")["code"],
            NEEDS_TERMINAL_CODE
        );
        assert!(fake.broker_call("enrollment.revoke").is_none());

        let file = tempfile::NamedTempFile::new().expect("temp file");
        std::fs::write(file.path(), "brcrew1:abc").expect("write invitation");
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/connections/from-invitation" {
                return Ok(preview(&[]));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, handler);
        let mut args = join_args(file.path());
        args.yes = false;
        let error = run(
            &api,
            CrewCommand::Connections(ConnectionCommand::JoinInvitation(Box::new(args))),
        )
        .await
        .expect_err("no terminal");
        let shown = failure(&error, OutputFormat::Json, "req-1", false);
        assert!(shown.downcast_ref::<NeedsTerminal>().is_some(), "{shown:?}");

        // Any other failure keeps the ordinary status.
        let refused = refuse(404, Some("crew_grant_not_found"), "No Crew grant.");
        assert!(failure(&refused, OutputFormat::Text, "req-1", false)
            .downcast_ref::<NeedsTerminal>()
            .is_none());
    }

    /// CLI-10: archiving a channel and removing someone from it ask first, as the desktop
    /// does; without a terminal they need --yes, and nothing is sent without it.
    #[tokio::test]
    async fn archive_and_remove_member_ask_first_and_need_yes_without_a_terminal() {
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(
            &api,
            CrewCommand::Channels(ChannelCommand::Archive {
                channel: "methods".into(),
                yes: false,
            }),
        )
        .await
        .expect_err("no terminal to ask in");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert_eq!(
            message(&error),
            "Archiving #methods is permanent for everyone. There is no terminal to ask in, so add --yes."
        );
        let error = run(
            &api,
            CrewCommand::RemoveMember {
                channel: "methods".into(),
                member: "@bob".into(),
                former: false,
                yes: false,
            },
        )
        .await
        .expect_err("no terminal to ask in");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(message(&error).starts_with("Removing @bob from #methods needs a yes."));
        assert!(fake.broker_call("channel.archive").is_none());
        assert!(fake.broker_call("membership.revoke").is_none());

        assert_eq!(
            yes_or_ask(false, true, "Archive?".into(), "no".into()).expect("asks"),
            Consent::Ask("Archive?".into())
        );
        assert_eq!(
            yes_or_ask(true, false, "Archive?".into(), "no".into()).expect("given"),
            Consent::Given
        );
    }

    /// A daemon with one saved connection whose snapshot is `snapshot`, and which removes it.
    fn removing(snapshot: Value) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| {
            if method == "DELETE" && path == format!("/crew/connections/{CONNECTION}") {
                return Ok(json!({"removed": true}));
            }
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                return Ok(snapshot.clone());
            }
            standard(method, path, body)
        }
    }

    fn remove_connection_command(confirm: Option<&str>, give_up: bool) -> CrewCommand {
        CrewCommand::Connections(ConnectionCommand::Remove {
            confirm: confirm.map(str::to_owned),
            give_up_host_controls: give_up,
        })
    }

    fn deleted(fake: &FakeDaemon) -> bool {
        fake.sent().iter().any(|sent| sent.method == "DELETE")
    }

    /// CLI-1: removing a connection deletes this computer's device key, so the name is typed
    /// again (or given with --confirm), and a host's only computer is refused unless
    /// --give-up-host-controls says so.
    #[tokio::test]
    async fn removing_a_connection_is_confirmed_and_never_silently_ends_the_host_controls() {
        // Alice hosts lab (her UID is the host's) and no other computer of hers is enrolled.
        let (api, fake) = api_with(OutputFormat::Text, removing(snapshot()));
        let error = run(&api, remove_connection_command(Some("UCSF HPC"), false))
            .await
            .expect_err("the host's only computer");
        assert_eq!(
            error_code(&error).as_deref(),
            Some("crew_host_controls_would_end")
        );
        let shown = message(&error);
        assert!(shown.contains("You host lab"), "{shown}");
        assert!(
            shown.contains("biorouter crew enroll invite @alice --add-device"),
            "{shown}"
        );
        assert!(shown.contains("--give-up-host-controls"), "{shown}");
        assert!(!deleted(&fake));

        let lines = said(
            run(&api, remove_connection_command(Some(" ucsf hpc "), true))
                .await
                .expect("given up on purpose"),
        );
        assert!(deleted(&fake));
        assert_eq!(lines, ["Removed UCSF HPC from this computer."]);

        // Bob is a member, not the host.
        let mut member = snapshot();
        member["actor"] =
            json!({"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001});
        let (api, fake) = api_with(OutputFormat::Text, removing(member.clone()));
        let error = run(&api, remove_connection_command(None, false))
            .await
            .expect_err("no terminal, no --confirm");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(
            message(&error).ends_with("so confirm with --confirm 'UCSF HPC'."),
            "{}",
            message(&error)
        );
        let error = run(&api, remove_connection_command(Some("Elsewhere"), false))
            .await
            .expect_err("the wrong name");
        assert_eq!(
            message(&error),
            "Not done: --confirm Elsewhere doesn't match UCSF HPC."
        );
        assert!(!deleted(&fake));
        run(&api, remove_connection_command(Some("UCSF HPC"), false))
            .await
            .expect("a member's confirmed removal");
        assert!(deleted(&fake));

        let mut named = snapshot();
        named["workspace"]["host_principal_id"] = json!(BOB);
        assert_eq!(host_standing(&named, None), HostStanding::NotHost);
        assert_eq!(host_standing(&json!({}), None), HostStanding::Unknown);
        assert_eq!(
            typed_or_ask("UCSF HPC", None, true, "no".into()).expect("asks"),
            Consent::Ask("Type UCSF HPC to confirm:".into())
        );
    }

    /// CLI-1: the snapshot's list of a host's computers never shrinks when one of them removes
    /// its connection (the broker drops a device only when its whole member is revoked), so two
    /// listed computers do not prove the host controls survive removing this one. The removal
    /// goes ahead, but only after saying which other computers must still have the workspace
    /// saved, and this computer is never among them.
    #[tokio::test]
    async fn a_host_with_another_listed_computer_is_told_the_host_controls_depend_on_it() {
        const HERE: &str = "70dcffaf1751a59b0123456789abcdef0123456789abcdef0123456789abcdef";
        let mut two = snapshot();
        two["actor"]["devices"] = json!([
            {"fingerprint": "70DC FFAF 1751 A59B", "added_at": 1_789_000_000, "added_via": "bootstrap"},
            {"fingerprint": "3F2A 9C1E 77B0 D4E1", "added_at": 1_790_200_000, "added_via": "invitation_code"}
        ]);
        let laptop = two["actor"]["devices"][1].clone();
        // Every listed entry being this computer leaves no other one to name.
        let mut twice = two.clone();
        twice["actor"]["devices"][1]["fingerprint"] = json!("70dc-ffaf-1751-a59b");
        assert_eq!(
            host_standing(&twice, Some(HERE)),
            HostStanding::OnlyHostComputer {
                username: "alice".into()
            }
        );
        let connection = json!({"id": CONNECTION, "name": "UCSF HPC", "device_id": HERE});
        assert_eq!(own_device_id(&connection), Some(HERE));
        assert_eq!(own_device_id(&json!({"device_id": ""})), None);
        let standing = host_standing(&two, own_device_id(&connection));
        assert_eq!(
            standing,
            HostStanding::HostElsewhereToo {
                others: vec![laptop.clone()]
            }
        );

        // Both refusal flags aside, it is said, never refused, and names only the laptop.
        let options = HumanOptions::in_utc_at(1_790_214_655);
        for give_up in [false, true] {
            let notice = host_removal_notice(&standing, "lab", true, give_up, &options)
                .expect("not refused: another computer is listed")
                .expect("hosting is always mentioned");
            assert_eq!(
                notice,
                "You host lab. Its host controls continue only if one of your other enrolled computers still has lab saved:\n  3F2A 9C1E 77B0 D4E1 · added Sep 23, 2026 · with an invitation\nA computer stays on this list after its connection is removed there. If none of them still has lab saved, removing it here ends the host controls for good."
            );
            assert!(!notice.contains("70DC"), "{notice}");
        }

        // Without this computer's device ID nothing can be left out, and the notice says so.
        let unknown = host_standing(&two, None);
        assert_eq!(
            unknown,
            HostStanding::HostElsewhereToo {
                others: two["actor"]["devices"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            }
        );
        let notice = host_removal_notice(&unknown, "lab", false, false, &options)
            .expect("not refused")
            .expect("said");
        assert!(
            notice.contains("These computers are enrolled as you, this one among them:"),
            "{notice}"
        );
        assert!(notice.contains("70DC FFAF 1751 A59B"), "{notice}");

        // A member is told nothing about hosting.
        let mut member = two.clone();
        member["workspace"]["host_uid"] = json!(1001);
        assert_eq!(
            host_removal_notice(
                &host_standing(&member, Some(HERE)),
                "lab",
                true,
                false,
                &options
            )
            .expect("not refused"),
            None
        );

        // End to end: without a terminal it still needs the name, and with it the removal
        // goes ahead without --give-up-host-controls.
        let snapshot = two.clone();
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "GET" && path == "/crew/connections" {
                return Ok(json!({"connections": [{
                    "id": CONNECTION, "name": "UCSF HPC", "ssh_target": "bob@hpc",
                    "workspace_id": "w", "status": "connected", "public_key": "k",
                    "device_id": HERE
                }]}));
            }
            removing(snapshot.clone())(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let error = run(&api, remove_connection_command(None, false))
            .await
            .expect_err("no terminal, no --confirm");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(!deleted(&fake));
        let lines = said(
            run(&api, remove_connection_command(Some("UCSF HPC"), false))
                .await
                .expect("another listed computer may still hold the host controls"),
        );
        assert!(deleted(&fake));
        assert_eq!(lines, ["Removed UCSF HPC from this computer."]);
    }

    /// CLI-10: making the connection or the workspace public is confirmed by typing the
    /// workspace's name, as the desktop's typed confirmation is; making it private is not.
    #[tokio::test]
    async fn going_public_needs_the_workspace_name_typed() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "PATCH" {
                return Ok(json!({"id": CONNECTION, "mode": "public"}));
            }
            standard(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let workspace = |mode: PrivacyMode, confirm: Option<&str>| {
            CrewCommand::Privacy(PrivacyCommand::SetWorkspace {
                mode,
                institution_id: None,
                confirm: confirm.map(str::to_owned),
            })
        };
        let error = run(&api, workspace(PrivacyMode::Public, None))
            .await
            .expect_err("no terminal");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(message(&error).starts_with("Allowing Public in lab needs its name typed."));
        let error = run(&api, workspace(PrivacyMode::Public, Some("lab2")))
            .await
            .expect_err("the wrong name");
        assert_eq!(
            message(&error),
            "Not done: --confirm lab2 doesn't match lab."
        );
        assert!(fake.broker_call("policy.set").is_none());
        run(&api, workspace(PrivacyMode::Public, Some("LAB")))
            .await
            .expect("confirmed");
        assert_eq!(
            fake.broker_call("policy.set").expect("set")["mode"],
            "public"
        );
        let (api, fake) = api_with(OutputFormat::Text, handler);
        run(&api, workspace(PrivacyMode::Private, None))
            .await
            .expect("private needs no typed name");
        assert!(fake.broker_call("policy.set").is_some());

        let personal = |confirm: Option<&str>| {
            CrewCommand::Privacy(PrivacyCommand::SetPersonal {
                mode: PrivacyMode::Public,
                institution_id: None,
                confirm: confirm.map(str::to_owned),
            })
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let error = run(&api, personal(None)).await.expect_err("no terminal");
        // SF-F1: lab is Private for everyone, so the prompt says nothing changes yet.
        assert!(
            message(&error).starts_with("Making your lab connection public needs its name typed."),
            "{}",
            message(&error)
        );
        assert!(
            message(&error).starts_with("Making your lab connection public needs its name typed.")
        );
        assert!(!fake.sent().iter().any(|sent| sent.method == "PATCH"));
        let saved = said(run(&api, personal(Some("lab"))).await.expect("confirmed"));
        assert!(fake.sent().iter().any(|sent| sent.method == "PATCH"));
        // SF-F1: saved, and said to change nothing while lab is Private for everyone.
        assert!(
            saved[0].ends_with("Nothing changes while lab is Private for everyone."),
            "{saved:?}"
        );
    }

    /// SF-F1: `status` and `connections list` ask a connected Public connection's workspace
    /// for its privacy, and give the effective privacy; a Private one is Private without
    /// asking, and an offline Public one says its workspace's can't be read.
    #[tokio::test]
    async fn connection_lists_give_the_effective_privacy() {
        let listing = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "GET" && path == "/crew/connections" {
                return Ok(json!({"connections": [
                    {"id": CONNECTION, "name": "lab", "ssh_target": "bob@hpc", "status": "connected",
                     "mode": "public", "institution_id": "ucsf"},
                    {"id": "c0ffee00-0000-4000-8000-000000000009", "name": "other", "ssh_target": "bob@other",
                     "status": "disconnected", "mode": "public"},
                    {"id": "c0ffee00-0000-4000-8000-00000000000a", "name": "clinic", "ssh_target": "bob@clinic",
                     "status": "connected", "mode": "private", "institution_id": "ucsf"}
                ]}));
            }
            standard(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Json, listing);
        let Reply::Show(listed, _) = run(&api, CrewCommand::Status).await.expect("status") else {
            panic!("status shows the list")
        };
        let connections = listed["connections"].as_array().unwrap();
        assert_eq!(connections[0]["effective_mode"], "private");
        assert_eq!(connections[0]["workspace_mode"], "private");
        assert_eq!(connections[0]["workspace_name"], "lab");
        assert_eq!(connections[1]["effective_mode"], Value::Null);
        assert_eq!(connections[2]["effective_mode"], "private");
        let asked = fake
            .broker_calls()
            .into_iter()
            .filter(|(method, _)| method == "workspace.snapshot")
            .count();
        assert_eq!(
            asked, 1,
            "only the connected Public connection's workspace is asked"
        );
        let (api, _) = api_with(OutputFormat::Text, listing);
        let text = said(run(&api, CrewCommand::Status).await.expect("status")).join("\n");
        assert!(
            text.contains("lab · bob@hpc · Connected · Private because lab is Private for everyone · your connection: Public"),
            "{text}"
        );
    }

    #[test]
    fn a_device_code_is_checked_for_its_length_whatever_separates_it() {
        for code in [
            "7QK2-M9XA-3JTP-WZ4D",
            "7qk2m9xa3jtpwz4d",
            "7QK2 M9XA 3JTP WZ4D",
            "7QK2\u{2013}M9XA\u{2013}3JTP\u{2013}WZ4D",
        ] {
            check_device_code(code).unwrap_or_else(|error| panic!("{code}: {error}"));
        }
        for code in [
            "7QK2-M9XA-3JTP",
            "7QK2-M9XA-3JTP-WZ4D-1",
            "7QK2-M9XA-3JTP-WZ4\u{0414}",
        ] {
            assert!(check_device_code(code).is_err(), "{code}");
        }
    }

    #[test]
    fn pending_joins_show_names_and_warnings_but_never_a_code() {
        let lines = pending_lines(
            &json!([
                {"username": "bob", "full_name": "Bob Lee", "add_device": false, "approved": false,
                 "created_at": 0, "expires_at": 7200, "expired": false, "mismatched_attempts": 1},
                {"username": "carol", "full_name": null, "add_device": true, "approved": true,
                 "created_at": 0, "expires_at": 10, "expired": false, "mismatched_attempts": 0}
            ]),
            100,
        );
        assert_eq!(
            lines,
            [
                "Waiting to join (2):",
                "  @bob · Bob Lee (name on the server account) · waiting for their code · expires in 2 hours",
                "    A computer trying to join as @bob showed a different code. Check the code @bob sent you; if you typed it wrong, run enroll approve again with --replace. Don't approve a code you didn't get from @bob.",
                "  @carol · another computer · code saved; joins when their computer confirms the same code · expired",
                "Let someone in with: biorouter crew enroll approve @USERNAME CODE"
            ]
        );
        assert_eq!(pending_lines(&json!([]), 0), ["No one is waiting to join."]);
    }

    /// DW-13: a snapshot without `pending_joins` is not an empty queue. The broker leaves it
    /// out for anyone but the host, who is refused as every other `enroll` command refuses
    /// them; a host whose server cannot join by name is told so. Both exit non-zero.
    #[tokio::test]
    async fn enroll_pending_without_the_list_says_why_instead_of_an_empty_queue() {
        let pending = || CrewCommand::Enroll(EnrollmentCommand::Pending);
        let as_member = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                let mut snapshot = snapshot();
                snapshot["actor"] =
                    json!({"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001});
                return Ok(snapshot);
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, as_member);
        let error = run(&api, pending()).await.expect_err("not the host");
        assert_eq!(
            message(&error),
            "Only the workspace host can see who is waiting to join."
        );
        assert_eq!(error_code(&error).as_deref(), Some("crew_host_required"));

        // Alice hosts lab, and her server's snapshot has no list.
        let (api, _) = api_with(OutputFormat::Text, standard);
        let error = run(&api, pending()).await.expect_err("no joining by name");
        assert_eq!(
            message(&error),
            "This workspace's server doesn't support joining by name."
        );

        // The host's own empty list is an empty queue.
        let empty = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                let mut snapshot = snapshot();
                snapshot["pending_joins"] = json!([]);
                return Ok(snapshot);
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, empty);
        assert_eq!(
            said(run(&api, pending()).await.expect("an empty queue")),
            ["No one is waiting to join."]
        );
    }

    #[tokio::test]
    async fn a_request_id_is_offered_only_after_an_uncertain_mutation() {
        let (api, _) = api_with(OutputFormat::Text, standard);
        run(&api, history("methods")).await.expect("a read");
        assert!(
            !api.client.sent.load(Ordering::SeqCst),
            "reads and name lookups carry no request ID"
        );
        run(
            &api,
            CrewCommand::Channels(ChannelCommand::Archive {
                channel: "methods".into(),
                yes: true,
            }),
        )
        .await
        .expect("a mutation");
        assert!(api.client.sent.load(Ordering::SeqCst));

        let lost = anyhow!("connection reset");
        let hint = "Retry safely with --request-id req-1";
        assert!(failure(&lost, OutputFormat::Text, "req-1", true)
            .to_string()
            .ends_with(hint));
        assert!(!failure(&lost, OutputFormat::Text, "req-1", false)
            .to_string()
            .contains("req-1"));
        let refused = refuse(409, Some("crew_request_refused"), "forbidden");
        assert!(!failure(&refused, OutputFormat::Text, "req-1", true)
            .to_string()
            .contains("req-1"));
        let failed = refuse(503, Some("crew_cancel_persistence_failed"), "ledger");
        assert!(failure(&failed, OutputFormat::Text, "req-1", true)
            .to_string()
            .ends_with(hint));

        // R-3: an outcome the daemon could not confirm may have landed, whatever its status, so
        // the retry is offered, after the daemon's own sentence and with its own code.
        const UNCONFIRMED: &str = "Crew couldn't confirm whether this reached lab. Check the channel, then retry with the same request ID.";
        for status in [400, 503] {
            let unknown = refuse(status, Some("crew_outcome_unknown"), UNCONFIRMED);
            let shown = failure(&unknown, OutputFormat::Text, "req-1", true).to_string();
            assert_eq!(shown, format!("{UNCONFIRMED}\n{hint}"));
            assert_eq!(
                failure_body(&unknown, UNCONFIRMED, "req-1")["code"],
                "crew_outcome_unknown"
            );
        }
        // A request the daemon never sent is a definite answer: no retry ID, and it says so in
        // the daemon's own words (a_request_the_daemon_never_sent_keeps_the_daemons_sentence),
        // or, from a daemon that sent none, in these.
        let not_sent = refuse(503, Some("crew_not_sent"), " ");
        assert_eq!(
            failure(&not_sent, OutputFormat::Text, "req-1", true).to_string(),
            "Nothing was sent; run it again."
        );
        // Nor did one it held back while dialling a broken bridge again (W2-DMN-6).
        const RECONNECTING_TEXT: &str =
            "Reconnecting to lab. Nothing was sent; try again in a moment.";
        let reconnecting = refuse(503, Some("crew_reconnecting"), RECONNECTING_TEXT);
        assert_eq!(
            failure(&reconnecting, OutputFormat::Text, "req-1", true).to_string(),
            RECONNECTING_TEXT
        );
        // The daemon's other typed refusals are its own sentence, without "Daemon returned".
        let fixed = refuse(
            409,
            Some("crew_model_fixed"),
            "This chat's model is fixed by its Crew access. Start a new chat to use another model.",
        );
        assert_eq!(
            failure(&fixed, OutputFormat::Text, "req-1", true).to_string(),
            "This chat's model is fixed by its Crew access. Start a new chat to use another model."
        );
        // M16: nor did one the connection here handed back unsent, though it carried the ID.
        let unsent: anyhow::Error = crate::daemon_client::NotSent::for_test().into();
        let shown = failure(&unsent, OutputFormat::Text, "req-1", true).to_string();
        assert_eq!(
            shown,
            "The daemon connection wasn't ready. Nothing was sent; run it again."
        );
        assert_eq!(error_code(&unsent).as_deref(), Some("crew_not_sent"));

        assert_eq!(
            failure(
                &anyhow!("one\u{1b}[2J\ntwo"),
                OutputFormat::Text,
                "r",
                false
            )
            .to_string(),
            "one\\u{1b}[2J\ntwo"
        );
        assert!(carries_request_id(
            Some(&json!({"params": {"idempotency_key": "r"}})),
            "r"
        ));
        assert!(carries_request_id(Some(&json!({"request_id": "r"})), "r"));
        assert!(!carries_request_id(Some(&json!({"request_id": null})), "r"));
        assert!(!carries_request_id(None, "r"));
    }

    #[test]
    fn a_selector_is_an_id_only_when_it_is_uuid_shaped() {
        assert_eq!(
            Kind::Channel.literal_id(&format!("#{METHODS}")),
            Some(METHODS)
        );
        assert_eq!(Kind::Person.literal_id(&format!("@{BOB}")), Some(BOB));
        assert_eq!(Kind::Team.literal_id(TEAM), Some(TEAM));
        assert_eq!(Kind::Team.literal_id(&format!("#{TEAM}")), None);
        let hex = "ab".repeat(32);
        assert_eq!(Kind::Person.literal_id(&hex), Some(hex.as_str()));
        for name in [
            "methods",
            "#methods",
            "analysis-lab/methods",
            "@bob",
            "bob",
            "lab",
        ] {
            assert_eq!(Kind::Channel.literal_id(name), None);
            assert_eq!(Kind::Person.literal_id(name), None);
        }
    }

    #[test]
    fn names_in_sentences_are_escaped_and_isolated() {
        assert_eq!(name_text("Analysis Lab"), "Analysis Lab");
        assert_eq!(name_text("مختبر"), "\u{2068}مختبر\u{2069}");
        assert_eq!(name_text("a\u{1b}b"), "a\\u{1b}b");
        assert_eq!(channel_text("#methods"), "#methods");
        // F10: a name that holds no right-to-left text is left bare.
        assert_eq!(person_text("bob", Some("Bob Lee")), "\"Bob Lee\" (@bob)");
        assert_eq!(
            person_text("dana", Some("דנה לוי")),
            "\"\u{2068}דנה לוי\u{2069}\" (@dana)"
        );
        assert_eq!(person_text("bob", Some("BOB")), "@bob");
        assert_eq!(shell_word("UCSF HPC"), "'UCSF HPC'");
        assert_eq!(shell_word("lab"), "lab");
        assert_eq!(loose_key("#Data Analysis"), "data-analysis");
        assert_eq!(loose_key("Analysis_Lab."), "analysis-lab");
    }

    // Open workspaces and automatic setup (docs/crew/design/open-workspaces-and-automatic-setup.md).

    /// What a failure prints in text, the way `handle` prints it.
    fn shown_text(error: &anyhow::Error, sent: bool) -> String {
        failure(error, OutputFormat::Text, "req-1", sent).to_string()
    }

    /// A handler whose broker refuses `methods` as a 1.92.1 broker does.
    fn older_broker(
        methods: &'static [&'static str],
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| match body
            .and_then(|body| body["method"].as_str())
        {
            Some(called) if methods.contains(&called) => Err(refuse_broker(
                "unsupported",
                "unsupported: method unavailable",
            )),
            _ => standard(method, path, body),
        }
    }

    fn member_snapshot() -> Value {
        let mut member = snapshot();
        member["actor"] =
            json!({"id": BOB, "username": "bob", "display_name": "Bob Lee", "uid": 1001});
        member
    }

    /// A daemon whose workspace snapshot is `snapshot`.
    fn with_snapshot(snapshot: Value) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                return Ok(snapshot.clone());
            }
            standard(method, path, body)
        }
    }

    /// OW-4: deleting a channel asks first, needs --yes without a terminal, sends the name it was
    /// chosen by so a rename in between is refused, and a team's #general goes only with it.
    #[tokio::test]
    async fn deleting_a_channel_asks_first_and_names_what_it_deletes() {
        let delete = |channel: &str, yes| {
            CrewCommand::Channels(ChannelCommand::Delete {
                channel: channel.into(),
                yes,
            })
        };
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(&api, delete("methods", false))
            .await
            .expect_err("no terminal to ask in");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert_eq!(
            message(&error),
            "Deleting #methods is permanent for everyone. There is no terminal to ask in, so add --yes."
        );
        assert!(fake.broker_call("channel.delete").is_none());

        let lines = said(run(&api, delete("methods", true)).await.expect("deleted"));
        assert_eq!(lines, ["Deleted #methods for everyone."]);
        assert_eq!(
            fake.broker_call("channel.delete").expect("sent"),
            json!({"channel_id": METHODS, "expected_name": "methods", "idempotency_key": "req-1"})
        );

        let (api, fake) = api_with(OutputFormat::Text, standard);
        let error = run(&api, delete("analysis-lab/general", true))
            .await
            .expect_err("#general goes with its team");
        assert_eq!(
            shown_text(&error, false),
            "#general belongs to its team. Delete the team instead: biorouter crew teams delete 'Analysis Lab'"
        );
        assert!(fake.broker_call("channel.delete").is_none());

        // A 1.92.1 broker has no delete: said for a person, the broker's code kept for JSON.
        let (api, _) = api_with(OutputFormat::Text, older_broker(&["channel.delete"]));
        let error = run(&api, delete("methods", true))
            .await
            .expect_err("older broker");
        assert_eq!(
            shown_text(&error, true),
            "This workspace's server can't delete channels yet. Update Crew on the server with biorouter crew setup."
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["broker_code"],
            "unsupported"
        );
    }

    /// OW-4: a team goes with every channel it has, and the answer says how many.
    #[tokio::test]
    async fn deleting_a_team_says_how_many_channels_went_with_it() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("team.delete") {
                return Ok(json!({"deleted": true, "team_id": TEAM, "channels": 2}));
            }
            standard(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let delete = |yes| {
            CrewCommand::Teams(TeamCommand::Delete {
                team: "Analysis Lab".into(),
                yes,
            })
        };
        let error = run(&api, delete(false)).await.expect_err("no terminal");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(fake.broker_call("team.delete").is_none());
        let lines = said(run(&api, delete(true)).await.expect("deleted"));
        assert_eq!(lines, ["Deleted Analysis Lab and its 2 channels."]);
        assert_eq!(
            fake.broker_call("team.delete").expect("sent"),
            json!({"team_id": TEAM, "expected_name": "Analysis Lab", "idempotency_key": "req-1"})
        );

        let (api, _) = api_with(OutputFormat::Text, older_broker(&["team.delete"]));
        let error = run(&api, delete(true)).await.expect_err("older broker");
        assert!(
            shown_text(&error, true).starts_with("This workspace's server can't delete teams yet."),
            "{}",
            shown_text(&error, true)
        );
    }

    const DATA: &str = "c4a77e10-0000-4000-8000-000000000008";
    const IMAGING: &str = "7ea30000-0000-4000-8000-000000000009";

    fn open_snapshot() -> Value {
        let mut open = member_snapshot();
        open["workspace"]["governance"] = json!("open");
        open["joinable_channels"] = json!([
            {"id": DATA, "team_id": TEAM, "name": "data", "classification": "restricted", "member_count": 3}
        ]);
        open["joinable_teams"] = json!([
            {"id": IMAGING, "name": "Imaging Core", "handle": "imaging-core", "member_count": 4}
        ]);
        open
    }

    /// OW-2: in an open workspace a member joins teams and channels themselves. The resolver
    /// knows only what they are in, so a join is looked up in the snapshot's joinable lists.
    #[tokio::test]
    async fn an_open_workspace_lets_a_member_join_teams_and_channels() {
        let join_channel = |channel: &str| {
            CrewCommand::Channels(ChannelCommand::Join {
                channel: channel.into(),
            })
        };
        let (api, fake) = api_with(OutputFormat::Text, with_snapshot(open_snapshot()));
        for selector in ["data", "#data", "analysis-lab/data", DATA] {
            let lines = said(run(&api, join_channel(selector)).await.expect(selector));
            assert_eq!(lines, ["Joined #data in Analysis Lab."], "{selector}");
        }
        assert_eq!(
            fake.broker_call("channel.join").expect("sent"),
            json!({"channel_id": DATA, "idempotency_key": "req-1"})
        );
        let error = run(&api, join_channel("methods"))
            .await
            .expect_err("already in");
        assert_eq!(shown_text(&error, false), "You're already in #methods.");
        let error = run(&api, join_channel("nope")).await.expect_err("unknown");
        assert_eq!(
            shown_text(&error, false),
            "No channel you can join is called #nope."
        );
        assert_eq!(error_code(&error).as_deref(), Some("unknown_name"));

        let lines = said(
            run(
                &api,
                CrewCommand::Teams(TeamCommand::Join {
                    team: "imaging-core".into(),
                }),
            )
            .await
            .expect("team joined"),
        );
        assert_eq!(lines, ["Joined Imaging Core and its #general."]);
        assert_eq!(
            fake.broker_call("team.join").expect("sent"),
            json!({"team_id": IMAGING, "idempotency_key": "req-1"})
        );

        // A managed workspace lists nothing to join, and says who adds people instead.
        let (api, fake) = api_with(OutputFormat::Text, with_snapshot(member_snapshot()));
        let error = run(&api, join_channel("data")).await.expect_err("managed");
        assert!(
            shown_text(&error, false)
                .starts_with("Only an open workspace lets members join channels themselves."),
            "{}",
            shown_text(&error, false)
        );
        assert!(fake.broker_call("channel.join").is_none());
    }

    /// OW-5: only the host deletes the workspace, by typing its name; the daemon then removes
    /// it from this computer. A member is told how to remove it from theirs, and nothing is
    /// sent.
    #[tokio::test]
    async fn only_the_host_deletes_the_workspace_and_types_its_name() {
        let delete = |confirm: Option<&str>| {
            CrewCommand::Workspace(WorkspaceCommand::Delete {
                confirm: confirm.map(str::to_owned),
            })
        };
        let deleted_path = format!("/crew/connections/{CONNECTION}/workspace/delete");
        let posted = |fake: &FakeDaemon| {
            fake.sent()
                .into_iter()
                .find(|sent| sent.path.ends_with("/workspace/delete"))
        };

        let (api, fake) = api_with(OutputFormat::Text, with_snapshot(member_snapshot()));
        let error = run(&api, delete(Some("lab"))).await.expect_err("a member");
        assert_eq!(error_code(&error).as_deref(), Some(HOST_REQUIRED));
        assert_eq!(
            shown_text(&error, false),
            "Only the workspace host can delete lab. To remove it from this computer, run biorouter crew connections remove."
        );
        assert!(posted(&fake).is_none());

        let path = deleted_path.clone();
        let handler = move |method: &str, called: &str, body: Option<&Value>| -> Result<Value> {
            if called == path {
                return Ok(
                    json!({"deleted": true, "workspace_id": "w", "erase_after_seconds": 30}),
                );
            }
            standard(method, called, body)
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let error = run(&api, delete(None)).await.expect_err("no terminal");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(message(&error).ends_with("so confirm with --confirm lab."));
        let error = run(&api, delete(Some("other")))
            .await
            .expect_err("wrong name");
        assert_eq!(
            message(&error),
            "Not done: --confirm other doesn't match lab."
        );
        assert!(posted(&fake).is_none());

        let lines = said(run(&api, delete(Some("LAB"))).await.expect("deleted"));
        assert_eq!(
            lines,
            [
                "Deleted lab on hpc for everyone, and removed it from this computer.",
                "The server erases its files in about 30 seconds, once connected members have heard.",
            ]
        );
        let sent = posted(&fake).expect("posted");
        assert_eq!(sent.method, "POST");
        assert_eq!(
            sent.body,
            Some(json!({"workspace_id": "w", "expected_name": "lab", "request_id": "req-1"}))
        );

        // A daemon that predates the route answers a bare 404.
        let handler = move |method: &str, called: &str, body: Option<&Value>| -> Result<Value> {
            if called.ends_with("/workspace/delete") {
                return Err(refuse(404, None, ""));
            }
            standard(method, called, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let error = run(&api, delete(Some("lab")))
            .await
            .expect_err("old daemon");
        assert_eq!(shown_text(&error, false), RESTART_FOR_WORKSPACE_DELETE);
    }

    /// OW-1: the host opens or manages the workspace; a member is refused before anything is
    /// sent, and an older broker is said for a person.
    #[tokio::test]
    async fn the_host_chooses_who_manages_the_workspace() {
        let governance =
            |governance| CrewCommand::Workspace(WorkspaceCommand::Governance { governance });
        let (api, fake) = api_with(OutputFormat::Text, standard);
        let lines = said(
            run(&api, governance(Governance::Open))
                .await
                .expect("opened"),
        );
        assert!(
            lines[0].starts_with("lab is open: every member can manage"),
            "{lines:?}"
        );
        assert_eq!(
            fake.broker_call("workspace.set_governance").expect("sent"),
            json!({"governance": "open", "idempotency_key": "req-1"})
        );

        let (api, fake) = api_with(OutputFormat::Text, with_snapshot(member_snapshot()));
        let error = run(&api, governance(Governance::Managed))
            .await
            .expect_err("a member");
        assert_eq!(error_code(&error).as_deref(), Some(HOST_REQUIRED));
        assert!(fake.broker_call("workspace.set_governance").is_none());

        let (api, _) = api_with(
            OutputFormat::Text,
            older_broker(&["workspace.set_governance"]),
        );
        let error = run(&api, governance(Governance::Open))
            .await
            .expect_err("older broker");
        assert_eq!(
            shown_text(&error, true),
            "This workspace's server can't change who manages the workspace yet. Update Crew on the server with biorouter crew setup."
        );
    }

    /// A broker that keeps the context document at `revision`, saving each change as the next
    /// one, and a draft from the server.
    fn context_daemon(
        revision: Option<u64>,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| {
            if path.ends_with("/context/draft") {
                return Ok(
                    json!({"draft": "# lab on leo\nNo job scheduler.", "facts": {"schema": 1}}),
                );
            }
            match body.and_then(|body| body["method"].as_str()) {
                Some("workspace.context.get") => {
                    Ok(json!({"context": revision.map(|revision| json!({
                        "text": "# lab\nRun heavy work on the server.", "revision": revision,
                        "updated_by": ALICE, "updated_at": 1_790_000_000
                    }))}))
                }
                Some("workspace.context.set") => Ok(json!({
                    "revision": body.expect("body")["params"]["expected_revision"].as_u64().unwrap_or(0) + 1,
                    "updated_at": 1_790_000_100
                })),
                _ => standard(method, path, body),
            }
        }
    }

    /// OW-8: the context document is read, replaced from a file against the revision just read,
    /// drafted from the server, and refused above its size before anything is sent.
    #[tokio::test]
    async fn the_workspace_context_is_shown_set_and_drafted() {
        let context = |command| CrewCommand::Workspace(WorkspaceCommand::Context(command));
        let (api, _) = api_with(OutputFormat::Text, context_daemon(None));
        let lines = said(
            run(&api, context(ContextCommand::Show))
                .await
                .expect("show"),
        );
        assert_eq!(lines[0], "This workspace has no context document yet.");

        let (api, fake) = api_with(OutputFormat::Text, context_daemon(Some(3)));
        let lines = said(
            run(&api, context(ContextCommand::Show))
                .await
                .expect("show"),
        );
        assert_eq!(lines[..3], ["# lab", "Run heavy work on the server.", ""]);
        assert!(
            lines[3].starts_with("Revision 3 · changed by you · "),
            "{lines:?}"
        );

        let file = tempfile::NamedTempFile::new().expect("temp file");
        std::fs::write(file.path(), "# lab\nUse /pool1 for data.\n").expect("write");
        let lines = said(
            run(
                &api,
                context(ContextCommand::Set {
                    input: file.path().to_owned(),
                }),
            )
            .await
            .expect("set"),
        );
        assert_eq!(
            lines,
            ["Saved the workspace context (revision 4). Every member's agent reads it."]
        );
        assert_eq!(
            fake.broker_call("workspace.context.set").expect("sent"),
            json!({"text": "# lab\nUse /pool1 for data.\n", "expected_revision": 3, "idempotency_key": "req-1"})
        );

        let (api, fake) = api_with(OutputFormat::Text, context_daemon(Some(3)));
        std::fs::write(file.path(), "x".repeat(MAX_CONTEXT_BYTES + 1)).expect("write");
        let error = run(
            &api,
            context(ContextCommand::Set {
                input: file.path().to_owned(),
            }),
        )
        .await
        .expect_err("too large");
        assert!(
            message(&error).starts_with("The workspace context can be up to 64 KB; this is 65 KB."),
            "{}",
            message(&error)
        );
        assert!(fake.broker_call("workspace.context.set").is_none());

        // A draft is printed, and saved only when asked.
        let lines = said(
            run(&api, context(ContextCommand::Draft { save: false }))
                .await
                .expect("draft"),
        );
        assert_eq!(lines[..2], ["# lab on leo", "No job scheduler."]);
        assert!(lines
            .last()
            .expect("hint")
            .starts_with("That is a draft; nothing was saved."));
        assert!(fake.broker_call("workspace.context.set").is_none());
        let lines = said(
            run(&api, context(ContextCommand::Draft { save: true }))
                .await
                .expect("draft --save"),
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Saved the workspace context (revision 4). Every member's agent reads it.")
        );
        assert_eq!(
            fake.broker_call("workspace.context.set").expect("saved")["text"],
            "# lab on leo\nNo job scheduler."
        );

        // Editing needs a terminal for the editor.
        let error = run(&api, context(ContextCommand::Edit))
            .await
            .expect_err("no terminal");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");

        // A daemon that predates drafting answers a bare 404.
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/context/draft") {
                return Err(refuse(404, None, ""));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let error = run(&api, context(ContextCommand::Draft { save: false }))
            .await
            .expect_err("old daemon");
        assert_eq!(shown_text(&error, false), RESTART_FOR_CONTEXT_DRAFT);
    }

    /// A daemon whose one connection reports `connection`'s fields, and which saves edits.
    fn access_daemon(connection: Value) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| {
            if method == "GET" && path == "/crew/connections" {
                return Ok(json!({"connections": [connection.clone()]}));
            }
            if method == "PATCH" {
                let mut saved = body.cloned().unwrap_or_default();
                saved["id"] = json!(CONNECTION);
                saved["policy_epoch"] = json!(4);
                return Ok(saved);
            }
            standard(method, path, body)
        }
    }

    fn connection_with_levels() -> Value {
        json!({
            "id": CONNECTION, "name": "UCSF HPC", "ssh_target": "bob@hpc", "workspace_id": "w",
            "status": "connected", "public_key": "k", "mode": "private", "institution_id": "ucsf",
            "remote_root": null, "remote_execution": false, "remote_access": "folder",
            "policy_epoch": 3,
            "server_access": {"full_access_available": true, "confined_execution_available": false,
                              "home": "/pool1/home/bob", "user": "bob"}
        })
    }

    fn patched(fake: &FakeDaemon) -> Option<Value> {
        fake.sent()
            .into_iter()
            .find(|sent| sent.method == "PATCH")
            .and_then(|sent| sent.body)
    }

    /// OW-6: full access is asked once with what it means, needs a work folder, and is saved as
    /// a level; off and folder are not asked. An older daemon, which cannot save the level, is
    /// told to restart before anything is sent.
    #[tokio::test]
    async fn agent_access_is_off_in_a_folder_or_as_you() {
        let set = |access, folder: Option<&str>, yes| {
            CrewCommand::Connections(ConnectionCommand::SetAccess {
                access,
                folder: folder.map(str::to_owned),
                yes,
            })
        };
        let (api, fake) = api_with(OutputFormat::Text, access_daemon(connection_with_levels()));
        let error = run(&api, set(AgentAccess::Full, Some("~/crew-work/lab"), false))
            .await
            .expect_err("no terminal");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(message(&error).ends_with("so add --yes."));
        assert!(patched(&fake).is_none());
        let error = run(&api, set(AgentAccess::Full, None, true))
            .await
            .expect_err("no folder");
        assert_eq!(error_code(&error).as_deref(), Some(FOLDER_REQUIRED));
        assert!(patched(&fake).is_none());

        let lines = said(
            run(&api, set(AgentAccess::Full, Some("~/crew-work/lab"), true))
                .await
                .expect("full"),
        );
        // Live re-test R6: --yes skips the question, so the result says what full access
        // means, and, since the snapshot names Bob's account the host, the host's authority.
        assert_eq!(
            lines,
            [
                "Agents can work as you on hpc, starting in /pool1/home/bob/crew-work/lab.",
                "Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark. You host UCSF HPC from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of UCSF HPC.",
                "This ended every chat's and task's access through UCSF HPC; grant it again where you need it.",
            ]
        );
        // The question a terminal is asked carries the same words.
        assert_eq!(
            full_access_question("hpc", "UCSF HPC", &full_access_warning(None)),
            format!("Let agents work as you on hpc? Through UCSF HPC, an agent can run any command your account can, read and change any file it can reach, use the network, and start jobs that keep running after its task ends. {FULL_ACCESS_IS_YOU} Public models never get this access.")
        );
        // A member's account is not the host's: the host's sentence is left out.
        let mut member_snapshot = snapshot();
        member_snapshot["actor"] = member_snapshot["principals"][1].clone();
        let daemon = access_daemon(connection_with_levels());
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
                return Ok(member_snapshot.clone());
            }
            daemon(method, path, body)
        };
        let (member_api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &member_api,
                set(AgentAccess::Full, Some("~/crew-work/lab"), true),
            )
            .await
            .expect("full"),
        );
        assert_eq!(lines[1], FULL_ACCESS_IS_YOU);
        let body = patched(&fake).expect("saved");
        assert_eq!(body["remote_root"], "/pool1/home/bob/crew-work/lab");
        assert_eq!(body["remote_execution"], true);
        assert_eq!(body["remote_access"], "full");
        assert_eq!(
            (body["mode"].clone(), body["institution_id"].clone()),
            (json!("private"), json!("ucsf"))
        );

        let (api, fake) = api_with(OutputFormat::Text, access_daemon(connection_with_levels()));
        run(&api, set(AgentAccess::Off, None, false))
            .await
            .expect("off");
        let body = patched(&fake).expect("saved");
        assert_eq!(
            (
                body["remote_root"].clone(),
                body["remote_execution"].clone(),
                body["remote_access"].clone()
            ),
            (Value::Null, json!(false), json!("folder"))
        );

        // A bridge too old for full access is refused here, before a save.
        let mut old_bridge = connection_with_levels();
        old_bridge["server_access"]["full_access_available"] = json!(false);
        let (api, fake) = api_with(OutputFormat::Text, access_daemon(old_bridge));
        let error = run(&api, set(AgentAccess::Full, Some("/data/lab"), true))
            .await
            .expect_err("old bridge");
        assert!(
            shown_text(&error, false)
                .starts_with("The Crew in your account on hpc can't give full access yet."),
            "{}",
            shown_text(&error, false)
        );
        assert!(patched(&fake).is_none());

        // An older daemon knows only the folder: folder access is saved without a level, and
        // full access asks for a restart.
        let mut older = connection_with_levels();
        older
            .as_object_mut()
            .expect("object")
            .remove("remote_access");
        let (api, fake) = api_with(OutputFormat::Text, access_daemon(older));
        run(&api, set(AgentAccess::Folder, Some("/data/lab"), false))
            .await
            .expect("folder");
        let body = patched(&fake).expect("saved");
        assert_eq!(body["remote_root"], "/data/lab");
        assert!(body.get("remote_access").is_none(), "{body}");
        let error = run(&api, set(AgentAccess::Full, Some("/data/lab"), true))
            .await
            .expect_err("older daemon");
        assert_eq!(shown_text(&error, false), RESTART_FOR_FULL_ACCESS);
        let error = run(&api, set(AgentAccess::Folder, Some("crew-work"), false))
            .await
            .expect_err("not a full path");
        assert_eq!(error_code(&error).as_deref(), Some(FOLDER_REQUIRED));
    }

    /// A daemon with `config` as its configuration, answering task starts. Its configured
    /// providers (`GET /config/providers`) are `config["_providers"]`'s names when given, else
    /// every provider the configuration names.
    fn task_daemon(config: Value) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| {
            if path == "/config/read" {
                let key = body.expect("body")["key"].as_str().expect("key");
                return Ok(config.get(key).cloned().unwrap_or(Value::Null));
            }
            if method == "GET" && path == "/config/providers" {
                let configured: Vec<Value> = match config["_providers"].as_array() {
                    Some(names) => names.clone(),
                    None => [
                        config["CREW_TASK_MODEL"]["provider"].clone(),
                        config["BIOROUTER_PROVIDER"].clone(),
                    ]
                    .into_iter()
                    .filter(Value::is_string)
                    .collect(),
                };
                let mut listed: Vec<Value> = configured
                    .iter()
                    .map(|name| json!({"name": name, "is_configured": true}))
                    .collect();
                listed.push(json!({"name": "openai", "is_configured": false}));
                return Ok(Value::Array(listed));
            }
            if method == "POST" && path.ends_with("/runs") {
                return Ok(json!({
                    "run_id": "r-1", "connection_id": CONNECTION, "channel_id": METHODS,
                    "session_id": "20260927_3", "status": "running"
                }));
            }
            standard(method, path, body)
        }
    }

    fn started_run(fake: &FakeDaemon) -> Option<Value> {
        fake.sent()
            .into_iter()
            .find(|sent| sent.method == "POST" && sent.path.ends_with("/runs"))
            .and_then(|sent| sent.body)
    }

    /// A task daemon whose saved connection gives agents `access` in a work folder, and whose
    /// snapshot makes the person the host when `host` (the standard snapshot's host UID).
    fn access_task_daemon(
        access: &'static str,
        host: bool,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let tasks = task_daemon(json!({"_providers": ["versa_azure"]}));
        move |method: &str, path: &str, body: Option<&Value>| {
            if (method, path) == ("GET", "/crew/connections") {
                let mut listed = standard(method, path, body)?;
                listed["connections"][0]["remote_root"] = json!("/home/bob/crew-work");
                listed["connections"][0]["remote_access"] = json!(access);
                return Ok(listed);
            }
            let snapshot_asked = body.is_some_and(|body| body["method"] == "workspace.snapshot");
            if path.ends_with("/request") && snapshot_asked && !host {
                let mut member = snapshot();
                member["actor"]["uid"] = json!(1001);
                return Ok(member);
            }
            tasks(method, path, body)
        }
    }

    /// A task that gets full access says what that lets it do after it starts, as the chat's
    /// task card says it: what full access is (W1), and on the host's account that it can act
    /// as the host (W2). A folder, and JSON output, add nothing.
    #[tokio::test]
    async fn a_task_with_full_access_says_it_works_as_you() {
        let start = || {
            CrewCommand::Tasks(TaskCommand::Start {
                channel: "methods".into(),
                prompt: TextInput {
                    text: Some("Sum the counts".into()),
                    input: None,
                },
                provider: Some("versa_azure".into()),
                model: Some("gpt-5.5".into()),
                context_channels: Vec::new(),
                allow_posting: true,
            })
        };
        let full = "With a private model it can run any command as you on hpc, and read and change any file your account can. Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark.";
        let (api, fake) = api_with(OutputFormat::Text, access_task_daemon("full", false));
        let lines = said(run(&api, start()).await.expect("started"));
        assert!(started_run(&fake).is_some());
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("Task "), "{lines:?}");
        assert_eq!(lines[1], full);

        let (api, _) = api_with(OutputFormat::Text, access_task_daemon("full", true));
        let lines = said(run(&api, start()).await.expect("started"));
        assert_eq!(
            lines[1],
            format!("{full} You host UCSF HPC from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of UCSF HPC.")
        );

        let (api, _) = api_with(OutputFormat::Text, access_task_daemon("folder", true));
        let lines = said(run(&api, start()).await.expect("started"));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(!lines[0].contains("any command as you"), "{lines:?}");

        let (api, _) = api_with(OutputFormat::Json, access_task_daemon("full", true));
        let reply = run(&api, start()).await.expect("started");
        assert!(matches!(reply, Reply::Show(..)), "{reply:?}");
    }

    /// OW-11: a task with no model named starts on the model for Crew tasks, else the default
    /// model for new chats, says which, and with neither fails before anything is looked up.
    #[tokio::test]
    async fn a_task_without_a_model_starts_on_the_crew_tasks_model() {
        let start = || {
            CrewCommand::Tasks(TaskCommand::Start {
                channel: "methods".into(),
                prompt: TextInput {
                    text: Some("Sum the counts".into()),
                    input: None,
                },
                provider: None,
                model: None,
                context_channels: Vec::new(),
                allow_posting: true,
            })
        };
        let (api, fake) = api_with(
            OutputFormat::Text,
            task_daemon(json!({
                "CREW_TASK_MODEL": {"provider": "versa_azure", "model": "gpt-5.5"},
                "BIOROUTER_PROVIDER": "anthropic", "BIOROUTER_MODEL": "claude"
            })),
        );
        let lines = said(run(&api, start()).await.expect("started"));
        assert!(
            lines[0].contains("\n  Model: gpt-5.5 (versa_azure), your model for Crew tasks\n"),
            "{lines:?}"
        );
        let body = started_run(&fake).expect("started");
        assert_eq!(
            (body["provider"].clone(), body["model"].clone()),
            (json!("versa_azure"), json!("gpt-5.5"))
        );

        let (api, fake) = api_with(
            OutputFormat::Json,
            task_daemon(json!({"BIOROUTER_PROVIDER": "anthropic", "BIOROUTER_MODEL": "claude"})),
        );
        let Reply::Show(value, _) = run(&api, start()).await.expect("started") else {
            panic!("a run")
        };
        assert_eq!(
            value["task_model"],
            json!({"provider": "anthropic", "model": "claude", "source": "new_chats"})
        );
        assert_eq!(started_run(&fake).expect("started")["model"], "claude");

        let (api, fake) = api_with(
            OutputFormat::Text,
            task_daemon(json!({"CREW_TASK_MODEL": {"provider": " ", "model": "m"}})),
        );
        let error = run(&api, start()).await.expect_err("no model");
        assert_eq!(error_code(&error).as_deref(), Some(TASK_MODEL_REQUIRED));
        assert!(error.downcast_ref::<Usage>().is_some(), "{error:?}");
        assert!(started_run(&fake).is_none());
        assert!(fake.resolve_bodies().is_empty());

        // `ask` is tasks start with the defaults, posting allowed, its words one prompt.
        let (api, fake) = api_with(
            OutputFormat::Text,
            task_daemon(
                json!({"CREW_TASK_MODEL": {"provider": "versa_azure", "model": "gpt-5.5"}}),
            ),
        );
        run(
            &api,
            CrewCommand::Ask {
                channel: "#methods".into(),
                text: vec!["Sum".into(), "the counts".into()],
            },
        )
        .await
        .expect("asked");
        let body = started_run(&fake).expect("started");
        assert_eq!(body["prompt"], "Sum the counts");
        assert_eq!(body["posting_grant"], true);
        assert_eq!(body["channel_id"], METHODS);
    }

    /// OW-11: the model for Crew tasks is shown with where it comes from, set as one value, and
    /// cleared back to the default model for new chats.
    #[tokio::test]
    async fn defaults_show_set_and_clear_the_crew_tasks_model() {
        let (api, _) = api_with(
            OutputFormat::Text,
            task_daemon(
                json!({"CREW_TASK_MODEL": {"provider": "versa_azure", "model": "gpt-5.5"}}),
            ),
        );
        let lines = said(
            run(&api, CrewCommand::Defaults(DefaultsCommand::Show))
                .await
                .expect("show"),
        );
        assert_eq!(lines, ["Crew tasks start on gpt-5.5 (versa_azure)."]);

        let (api, _) = api_with(
            OutputFormat::Text,
            task_daemon(json!({"BIOROUTER_PROVIDER": "anthropic", "BIOROUTER_MODEL": "claude"})),
        );
        let lines = said(
            run(&api, CrewCommand::Defaults(DefaultsCommand::Show))
                .await
                .expect("show"),
        );
        assert_eq!(
            lines,
            ["Crew tasks use your default model for new chats: claude (anthropic)."]
        );

        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/config/upsert" || path == "/config/remove" {
                return Ok(json!("ok"));
            }
            task_daemon(json!({"CREW_TASK_MODEL": {"provider": "p", "model": "m"}}))(
                method, path, body,
            )
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        run(
            &api,
            CrewCommand::Defaults(DefaultsCommand::Set {
                provider: "versa_azure".into(),
                model: "gpt-5.5".into(),
            }),
        )
        .await
        .expect("set");
        let upsert = fake
            .sent()
            .into_iter()
            .find(|sent| sent.path == "/config/upsert")
            .expect("upserted");
        assert_eq!(
            upsert.body,
            Some(
                json!({"key": "CREW_TASK_MODEL", "value": {"provider": "versa_azure", "model": "gpt-5.5"}, "is_secret": false})
            )
        );
        let lines = said(
            run(&api, CrewCommand::Defaults(DefaultsCommand::Clear))
                .await
                .expect("clear"),
        );
        assert_eq!(
            lines,
            ["Crew tasks now use your default model for new chats, and none is set."]
        );
        assert!(fake.sent().iter().any(|sent| sent.path == "/config/remove"));

        // Nothing set: nothing to remove, which `/config/remove` would answer with a bare 404.
        let (api, fake) = api_with(OutputFormat::Text, task_daemon(json!({})));
        let lines = said(
            run(&api, CrewCommand::Defaults(DefaultsCommand::Clear))
                .await
                .expect("clear"),
        );
        assert!(
            lines[0].starts_with("No model was set for Crew tasks"),
            "{lines:?}"
        );
        assert!(!fake.sent().iter().any(|sent| sent.path == "/config/remove"));
    }

    const PREPARATION: &str = "9e9a0000-0000-4000-8000-00000000000a";
    const JOB: &str = "0123456789abcdef0123456789abcdef";
    const SAVED: &str = "c0ffee00-0000-4000-8000-00000000000b";

    /// A daemon running one setup job: `POST /crew/setup` starts it running, and each look at
    /// it answers the next of `later`, the last one for good.
    fn setup_daemon(later: Vec<Value>) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let looks = std::sync::atomic::AtomicUsize::new(0);
        move |method: &str, path: &str, body: Option<&Value>| {
            match (method, path) {
                ("POST", "/crew/devices/prepare") => {
                    return Ok(
                        json!({"preparation_id": PREPARATION, "public_key": "pk", "device_id": "d"}),
                    )
                }
                ("POST", "/crew/setup") => {
                    return Ok(json!({
                        "job_id": JOB, "intent": body.expect("body")["intent"], "state": "running",
                        "stage": "check", "stages": [{"name": "check", "state": "running"}],
                        "server": {"login": "bob@hpc"}
                    }))
                }
                ("GET", path) if path == format!("/crew/setup/{JOB}") => {
                    let look = looks.fetch_add(1, Ordering::SeqCst).min(later.len() - 1);
                    return Ok(later[look].clone());
                }
                ("DELETE", path) if path == format!("/crew/setup/{JOB}") => {
                    return Ok(json!({"cancelled": true}))
                }
                _ => {}
            }
            standard(method, path, body)
        }
    }

    fn setup_status(intent: &str, state: &str, extra: Value) -> Value {
        let mut status = json!({
            "job_id": JOB, "intent": intent, "state": state, "stage": "install",
            "stages": [
                {"name": "check", "state": "done"},
                {"name": "install", "state": if state == "running" { "running" } else { "done" }}
            ],
            "server": {"login": "bob@hpc", "os": "Linux", "arch": "x86_64", "glibc": "2.35"},
            "artifact": {"version": "1.93.0"}
        });
        if let (Some(status), Some(extra)) = (status.as_object_mut(), extra.as_object()) {
            status.extend(extra.clone());
        }
        status
    }

    fn setup_requests(fake: &FakeDaemon) -> Vec<Value> {
        fake.sent()
            .into_iter()
            .filter(|sent| sent.method == "POST" && sent.path == "/crew/setup")
            .filter_map(|sent| sent.body)
            .collect()
    }

    fn setup_command(server: Option<&str>, check: bool) -> SetupArgs {
        SetupArgs {
            target: ServerArgs {
                server: server.map(str::to_owned),
                port: None,
                identity_file: None,
                proxy_jump: None,
            },
            replace_existing: false,
            keep_older: false,
            restart: false,
            restart_workspace: Vec::new(),
            no_restart: false,
            start: Vec::new(),
            check,
            agent_access: None,
        }
    }

    /// OW-9: setup for a named server is a pending target with this computer's preparation;
    /// for a saved connection it is a member's setup, which connects; doctor only checks.
    #[tokio::test]
    async fn setup_follows_the_job_to_its_end() {
        let finished = setup_status(
            "install",
            "finished",
            json!({"outcome": {"installed_version": "1.93.0", "reused": false}}),
        );
        let (api, fake) = api_with(
            OutputFormat::Text,
            setup_daemon(vec![
                setup_status("install", "running", json!({})),
                finished.clone(),
            ]),
        );
        let reply = setup(
            &api,
            setup_command(Some("bob@hpc"), false),
            std::future::pending(),
        )
        .await
        .expect("set up");
        assert!(matches!(reply, Reply::Streamed));
        // AO-8: a server with nothing saved is set up on the server target, which makes no
        // device key (it was the pending target, with this computer's preparation).
        assert_eq!(
            setup_requests(&fake),
            [json!({"target": {"kind": "server", "ssh_target": "bob@hpc"}, "intent": "install"})]
        );
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.path == "/crew/devices/prepare"));

        let (api, fake) = api_with(
            OutputFormat::StreamJson,
            setup_daemon(vec![finished.clone()]),
        );
        setup(&api, setup_command(None, false), std::future::pending())
            .await
            .expect("member setup");
        // `standard`'s connection has no work folder yet: full access, the setup flow's default.
        assert_eq!(
            setup_requests(&fake),
            [
                json!({"target": {"kind": "connection", "connection_id": CONNECTION}, "intent": "member", "agent_access": "full"})
            ]
        );

        let (api, fake) = api_with(OutputFormat::Text, setup_daemon(vec![finished]));
        run(
            &api,
            CrewCommand::Doctor(setup_command(Some("bob@hpc"), true).target),
        )
        .await
        .expect("doctor");
        assert_eq!(setup_requests(&fake)[0]["intent"], "check");
    }

    /// OW-9: a server that asks for a password with no terminal to sign in at stops the job and
    /// exits with the usage status; a failed job is its code and sentence, with the flag that
    /// acts on it; Ctrl-C stops the job; an older daemon is told to restart.
    #[tokio::test]
    async fn setup_that_cannot_finish_says_why_and_stops_the_job() {
        let cancelled = |fake: &FakeDaemon| fake.sent().iter().any(|sent| sent.method == "DELETE");
        let (api, fake) = api_with(
            OutputFormat::Text,
            setup_daemon(vec![setup_status("install", "needs_sign_in", json!({}))]),
        );
        let error = setup(
            &api,
            setup_command(Some("bob@hpc"), false),
            std::future::pending(),
        )
        .await
        .expect_err("no terminal to sign in at");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(message(&error).starts_with("bob@hpc asks for a password or a verification code"));
        assert!(cancelled(&fake));

        let failed = setup_status(
            "install",
            "failed",
            json!({"error": {"code": "crew_install_unexpected_target", "message": "~/.local/bin/biorouter-crew in your account isn't one Biorouter installed."}}),
        );
        let (api, _) = api_with(OutputFormat::Text, setup_daemon(vec![failed]));
        let error = setup(
            &api,
            setup_command(Some("bob@hpc"), false),
            std::future::pending(),
        )
        .await
        .expect_err("failed");
        assert_eq!(
            shown_text(&error, false),
            "~/.local/bin/biorouter-crew in your account isn't one Biorouter installed.\nSetup never replaces that. Move it out of the way on the server, then run the same command again."
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["code"],
            "crew_install_unexpected_target"
        );

        let (api, fake) = api_with(
            OutputFormat::Text,
            setup_daemon(vec![setup_status("install", "running", json!({}))]),
        );
        let error = setup(
            &api,
            setup_command(Some("bob@hpc"), false),
            std::future::ready(Ok(())),
        )
        .await
        .expect_err("interrupted");
        assert_eq!(
            shown_text(&error, false),
            "Stopped setting up bob@hpc. Run the same command again to finish."
        );
        assert!(cancelled(&fake));

        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/setup" {
                return Err(refuse(404, None, ""));
            }
            setup_daemon(vec![Value::Null])(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let error = setup(
            &api,
            setup_command(Some("bob@hpc"), false),
            std::future::pending(),
        )
        .await
        .expect_err("old daemon");
        assert_eq!(shown_text(&error, false), RESTART_FOR_SETUP);
    }

    fn host_command(institution: Option<&str>, yes: bool) -> HostArgs {
        HostArgs {
            name: "chen-lab".into(),
            server: "alice@leo".into(),
            institution_id: institution.map(str::to_owned),
            mode: PrivacyMode::Private,
            port: None,
            identity_file: None,
            proxy_jump: None,
            fix_permissions: false,
            agent_access: AgentAccess::Full,
            yes,
        }
    }

    /// The connection a host's job saves for `chen-lab` ([`SAVED`]), as the daemon lists it.
    fn hosted_connection_view(account_identity: bool) -> Value {
        json!({
            "id": SAVED, "name": "chen-lab", "ssh_target": "alice@leo", "workspace_id": "w2",
            "status": "connected", "public_key": "pk",
            "remote_root": "/home/alice/crew-work/chen-lab", "remote_access": "full",
            "account_identity": account_identity
        })
    }

    /// A daemon whose one setup job ends as `last`, listing `standard`'s connection and, once
    /// the job saved it, [`SAVED`] with `account_identity`.
    fn host_job_daemon(
        last: Value,
        account_identity: bool,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let daemon = setup_daemon(vec![last]);
        move |method: &str, path: &str, body: Option<&Value>| {
            if (method, path) == ("GET", "/crew/connections") {
                let mut listed = standard(method, path, body)?;
                listed["connections"]
                    .as_array_mut()
                    .expect("connections")
                    .push(hosted_connection_view(account_identity));
                return Ok(listed);
            }
            daemon(method, path, body)
        }
    }

    /// A daemon whose host job (AO-9) starts `chen-lab`, saves it as [`SAVED`], joins it and
    /// sets it up: open, with the context it drafted.
    fn host_daemon() -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let mut finished = setup_status(
            "host",
            "finished",
            json!({"outcome": {
                "installed_version": "1.93.0", "reused": false,
                "host": {"kind": "found", "text": "brcrew1:abc"},
                "work_folder": "/home/alice/crew-work/chen-lab",
                "context_draft": "# chen-lab on leo\nNo job scheduler.",
                "connection_id": SAVED, "remote_access": "full",
                "governance": "open", "context_revision": 1, "steps_left": []
            }}),
        );
        for name in ["start", "save", "join", "configure", "done"] {
            finished["stages"]
                .as_array_mut()
                .expect("stages")
                .push(json!({"name": name, "state": "done"}));
        }
        host_job_daemon(finished, true)
    }

    /// AO-9: host is one setup job that saves, joins and sets the workspace up (`finish`),
    /// with the privacy, institution and agent access asked for; the command sends nothing to
    /// the workspace itself, and says what the job did.
    #[tokio::test]
    async fn host_sets_a_workspace_up_from_start_to_finish() {
        let (api, fake) = api_with(OutputFormat::Text, host_daemon());
        let error = host(&api, host_command(None, true), std::future::pending())
            .await
            .expect_err("no institution");
        assert_eq!(error_code(&error).as_deref(), Some(INSTITUTION_REQUIRED));
        let error = host(
            &api,
            host_command(Some("ucsf"), false),
            std::future::pending(),
        )
        .await
        .expect_err("no terminal to ask in");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert!(fake.sent().is_empty(), "{:?}", fake.sent());

        let (api, fake) = api_with(OutputFormat::StreamJson, host_daemon());
        let reply = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect("hosted");
        assert!(matches!(reply, Reply::Streamed));
        assert_eq!(
            setup_requests(&fake),
            [json!({
                "target": {"kind": "pending", "preparation_id": PREPARATION, "ssh_target": "alice@leo"},
                "intent": "host", "workspace_name": "chen-lab", "finish": true,
                "mode": "private", "institution_id": "ucsf", "agent_access": "full"
            })]
        );
        assert!(fake.broker_calls().is_empty(), "{:?}", fake.broker_calls());
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.path == "/crew/connections/from-invitation"));
        // Every request after the job is for the connection it saved.
        assert_eq!(api.connection_id.get().map(String::as_str), Some(SAVED));

        let mut args = host_command(Some("ucsf"), true);
        args.agent_access = AgentAccess::Folder;
        let (api, fake) = api_with(OutputFormat::Json, host_daemon());
        host(&api, args, std::future::pending())
            .await
            .expect("hosted with a folder");
        assert_eq!(setup_requests(&fake)[0]["agent_access"], "folder");

        // What a finished host says: the job's settings, what agents may do, the context.
        let hosting = Hosting::check(
            &api_with(OutputFormat::Text, standard).0,
            host_command(Some("ucsf"), true),
        )
        .expect("checked");
        let finished = host_daemon()("GET", &format!("/crew/setup/{JOB}"), None).expect("job");
        let done = "Started chen-lab on alice@leo and saved it on this computer";
        // Live re-test R6: --yes skipped the plan, so what full access means on the host's
        // account is said with the result.
        let host_warning = "Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark. You host chen-lab from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of chen-lab.";
        assert_eq!(
            hosted_lines(&hosting, &finished, &hosted_connection_view(true), done, "chen-lab"),
            [
                "Started chen-lab on alice@leo and saved it on this computer.",
                "chen-lab is Private · ucsf and open: every member can manage teams, channels and people.",
                "Your agent can work as you on alice@leo, starting in /home/alice/crew-work/chen-lab. Change that with biorouter crew connections set-access.",
                host_warning,
                "Wrote the workspace context from what alice@leo has (revision 1). Read it with biorouter crew workspace context show.",
                "Next: invite people with biorouter crew --connection chen-lab enroll invite @USERNAME",
            ]
        );
        // Asked on a terminal, the plan said it before anything was done, so the result does
        // not say it again.
        let asked = Hosting::check(
            &api_with(OutputFormat::Text, standard).0,
            host_command(Some("ucsf"), false),
        )
        .expect("checked");
        let plan = asked.plan_lines();
        assert_eq!(
            plan[3..],
            [
                "  make it Private · ucsf and open: every member can manage teams, channels and people,",
                "  and let your agent work as you on alice@leo: it can run any command your account can and reach any file it can.",
                format!("{host_warning} Public models never get this access.").as_str(),
            ]
        );
        assert!(!hosted_lines(
            &asked,
            &finished,
            &hosted_connection_view(true),
            done,
            "chen-lab"
        )
        .iter()
        .any(|line| line.contains(FULL_ACCESS_IS_YOU)));
        let mut folder = host_command(Some("ucsf"), false);
        folder.agent_access = AgentAccess::Folder;
        let folder = Hosting::check(&api_with(OutputFormat::Text, standard).0, folder)
            .expect("checked")
            .plan_lines();
        assert!(!folder.iter().any(|line| line.contains(FULL_ACCESS_IS_YOU)));
        // A start that did not say it created the workspace leaves its settings as steps.
        let mut older = finished.clone();
        older["outcome"]["governance"] = Value::Null;
        older["outcome"]["context_revision"] = Value::Null;
        older["outcome"]["steps_left"] = json!(["privacy", "governance", "context"]);
        older["stages"] = json!([{"name": "configure", "state": "skipped",
            "detail": "Crew on leo didn't say it created the workspace, so its privacy and settings are left for you to set."}]);
        assert_eq!(
            hosted_lines(&hosting, &older, &hosted_connection_view(true), done, "chen-lab")[1..5],
            [
                "Crew on leo didn't say it created the workspace, so its privacy and settings are left for you to set.",
                "Your agent can work as you on alice@leo, starting in /home/alice/crew-work/chen-lab. Change that with biorouter crew connections set-access.",
                host_warning,
                "To finish setting it up, run these in order:",
            ]
        );
    }

    /// AO-9: a host job that stops after the save names what is done and the commands that
    /// finish it, from the steps the job says are left, and offers no request ID: running host
    /// again would start over. Joining as the host is `join` where the server's Crew knows the
    /// account, and `workspace bootstrap` where it does not.
    #[tokio::test]
    async fn a_host_that_stops_after_saving_names_the_commands_that_finish_it() {
        let stopped = setup_status(
            "host",
            "failed",
            json!({
                "outcome": {"connection_id": SAVED, "steps_left": ["join", "privacy", "governance", "context"]},
                "error": {"code": "crew_request_refused", "message": "The workspace refused the request."}
            }),
        );
        for (account, join) in [(false, "workspace bootstrap"), (true, "join")] {
            let (api, fake) = api_with(
                OutputFormat::Text,
                host_job_daemon(stopped.clone(), account),
            );
            let error = host(
                &api,
                host_command(Some("ucsf"), true),
                std::future::pending(),
            )
            .await
            .expect_err("join failed");
            let shown = shown_text(&error, true);
            assert_eq!(
                shown,
                format!(
                    "Started chen-lab on alice@leo and saved it on this computer, but setting it up failed: The workspace refused the request.\n\
                     To finish, run these in order:\n  \
                     biorouter crew --connection chen-lab {join}\n  \
                     biorouter crew --connection chen-lab privacy set-workspace private --institution ucsf\n  \
                     biorouter crew --connection chen-lab workspace governance open\n  \
                     biorouter crew --connection chen-lab workspace context draft --save"
                )
            );
            assert!(!shown.contains("--request-id"), "{shown}");
            assert_eq!(
                failure_body(&error, "m", "req-1")["code"],
                "crew_request_refused"
            );
            assert!(fake.broker_calls().is_empty());
        }
        // A server that wants a password signs in with auth, which connects too.
        let unconnected = setup_status(
            "host",
            "failed",
            json!({
                "outcome": {"connection_id": SAVED, "steps_left": ["connect", "join"]},
                "error": {"code": "crew_ssh_auth_required", "message": "leo asks for a password."}
            }),
        );
        let (api, _) = api_with(OutputFormat::Text, host_job_daemon(unconnected, false));
        let error = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect_err("connect failed");
        let shown = shown_text(&error, true);
        assert!(
            shown.ends_with("To finish, run these in order:\n  biorouter crew --connection chen-lab auth\n  biorouter crew --connection chen-lab workspace bootstrap"),
            "{shown}"
        );
    }

    /// C26: a host whose job started the workspace but could not save it names a save command
    /// with every route choice it was given (the invitation carries none) and `--yes` (it reads
    /// stdin), then every step still to do.
    #[tokio::test]
    async fn a_host_that_could_not_save_names_the_whole_save_and_what_follows() {
        let unsaved = setup_status(
            "host",
            "failed",
            json!({
                "outcome": {
                    "host": {"kind": "found", "text": "brcrew1:abc"},
                    "work_folder": "/home/alice/crew-work/chen-lab",
                    "steps_left": []
                },
                "error": {"code": "crew_credential_store_unavailable", "message": "Biorouter couldn't reach the system keyring."}
            }),
        );
        let (api, _) = api_with(OutputFormat::Text, host_job_daemon(unsaved, true));
        let mut args = host_command(Some("ucsf"), true);
        args.port = Some(2222);
        args.identity_file = Some("/keys/leo".into());
        args.proxy_jump = Some("jump@gw".into());
        // The save carries the key's path as it was sent, made absolute: `/keys/leo` is not
        // absolute on Windows, which writes it under the current drive.
        let identity_file = absolute_local_path("/keys/leo", etcetera::home_dir().ok(), || {
            Ok(std::env::current_dir()?)
        })
        .expect("an absolute path");
        let identity_file = safe_text(&shell_word(&identity_file));
        let error = host(&api, args, std::future::pending())
            .await
            .expect_err("save failed");
        let shown = shown_text(&error, true);
        assert_eq!(
            shown,
            format!(
                "Started chen-lab on alice@leo, but couldn't save it on this computer: Biorouter couldn't reach the system keyring.\n\
                 To save it, run biorouter crew connections join-invitation - --yes --preparation-id {PREPARATION} --ssh-target alice@leo --mode private --port 2222 --identity-file {identity_file} --proxy-jump jump@gw --institution ucsf --remote-root /home/alice/crew-work/chen-lab --remote-execution and paste this line: brcrew1:abc\n\
                 Then run these in order:\n  \
                 biorouter crew --connection chen-lab connect\n  \
                 biorouter crew --connection chen-lab workspace bootstrap\n  \
                 biorouter crew --connection chen-lab privacy set-workspace private --institution ucsf\n  \
                 biorouter crew --connection chen-lab workspace governance open\n  \
                 biorouter crew --connection chen-lab workspace context draft --save\n  \
                 biorouter crew --connection chen-lab connections set-access full"
            )
        );
        assert!(!shown.contains("--request-id"), "{shown}");
    }

    /// AO-9: a name the account already hosts is refused with the daemon's sentence; a running
    /// one adds the command that opens it here, and a stopped one's sentence already names the
    /// start.
    #[tokio::test]
    async fn a_host_name_already_in_use_says_how_to_open_or_start_it() {
        let in_use = |message: &str| {
            setup_status(
                "host",
                "failed",
                json!({"error": {"code": "crew_host_name_in_use", "message": message}}),
            )
        };
        let (api, _) = api_with(
            OutputFormat::Text,
            setup_daemon(vec![in_use(
                "You already host chen-lab on leo. Open it on this computer instead.",
            )]),
        );
        let error = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect_err("in use");
        assert_eq!(
            shown_text(&error, false),
            "You already host chen-lab on leo. Open it on this computer instead.\nRun biorouter crew open chen-lab --server alice@leo."
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["code"],
            "crew_host_name_in_use"
        );
        let stopped = "You already host chen-lab on leo. It is stopped: start it with biorouter crew setup --server alice@leo --start chen-lab, then open it.";
        let (api, _) = api_with(OutputFormat::Text, setup_daemon(vec![in_use(stopped)]));
        let error = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect_err("in use, stopped");
        assert_eq!(shown_text(&error, false), stopped);
    }

    /// L3: `--fix-permissions` asks setup to fix the storage folders; without it a host whose
    /// storage others can write to is refused with the daemon's sentence, the flag, and what the
    /// broker itself said.
    #[tokio::test]
    async fn host_offers_and_sends_the_storage_permissions_fix() {
        let (api, fake) = api_with(OutputFormat::Text, host_daemon());
        let mut args = host_command(Some("ucsf"), true);
        args.fix_permissions = true;
        host(&api, args, std::future::pending())
            .await
            .expect("hosted");
        assert_eq!(setup_requests(&fake)[0]["fix_storage_permissions"], true);
        let (api, fake) = api_with(OutputFormat::Text, host_daemon());
        host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect("hosted");
        assert!(setup_requests(&fake)[0]
            .get("fix_storage_permissions")
            .is_none());

        let unsafe_storage = setup_status(
            "host",
            "failed",
            json!({"error": {
                "code": "crew_host_storage_unsafe",
                "message": "Other accounts can write to /pool1/home/wanjun/.local, so Crew won't keep the workspace under it. Run chmod go-w /pool1/home/wanjun/.local on the server, then try again.",
                "detail": "/pool1/home/wanjun/.local"
            }}),
        );
        let (api, _) = api_with(OutputFormat::Text, setup_daemon(vec![unsafe_storage]));
        let error = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect_err("unsafe storage");
        assert_eq!(
            shown_text(&error, false),
            "Other accounts can write to /pool1/home/wanjun/.local, so Crew won't keep the workspace under it. Run chmod go-w /pool1/home/wanjun/.local on the server, then try again.\nOr run the same command with --fix-permissions, and setup removes that write access for you.\n  Details: /pool1/home/wanjun/.local"
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["code"],
            "crew_host_storage_unsafe"
        );
        // After --fix-permissions ran and could not fix a folder, the flag is not offered again.
        let still_unsafe = setup_status(
            "host",
            "failed",
            json!({"error": {
                "code": "crew_host_storage_unsafe",
                "message": "Biorouter couldn't stop other accounts writing to /pool1/home/wanjun on leo, so Crew won't keep a workspace there.",
                "detail": "/pool1/home/wanjun"
            }}),
        );
        let (api, _) = api_with(OutputFormat::Text, setup_daemon(vec![still_unsafe]));
        let mut args = host_command(Some("ucsf"), true);
        args.fix_permissions = true;
        let error = host(&api, args, std::future::pending())
            .await
            .expect_err("still unsafe");
        assert_eq!(
            shown_text(&error, false),
            "Biorouter couldn't stop other accounts writing to /pool1/home/wanjun on leo, so Crew won't keep a workspace there.\n  Details: /pool1/home/wanjun"
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["code"],
            "crew_host_storage_unsafe"
        );

        // L3: whatever the code, a failed start shows what the broker printed.
        let failed_start = setup_status(
            "host",
            "failed",
            json!({"error": {
                "code": "crew_setup_start_failed",
                "message": "Crew on leo-wj-crew didn't start the workspace.",
                "detail": "biorouter-crew: unsafe_storage: writable non-sticky ancestor\n/pool1/home/wanjun/.local"
            }}),
        );
        let (api, _) = api_with(OutputFormat::Text, setup_daemon(vec![failed_start]));
        let error = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect_err("not started");
        assert_eq!(
            shown_text(&error, false),
            "Crew on leo-wj-crew didn't start the workspace.\n  Details: biorouter-crew: unsafe_storage: writable non-sticky ancestor\n    /pool1/home/wanjun/.local"
        );
        let unknown = setup_status(
            "host",
            "failed",
            json!({"error": {"code": "crew_setup_something_new", "message": "It stopped.", "detail": "broker: no"}}),
        );
        let (api, _) = api_with(OutputFormat::Text, setup_daemon(vec![unknown]));
        let error = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect_err("failed");
        assert_eq!(
            shown_text(&error, false),
            "It stopped.\n  Details: broker: no"
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["code"],
            "crew_setup_something_new"
        );
    }

    /// CREW-15: a pinned server survives daemon restarts and remembers that this connection
    /// was set up before; a missing work folder can then be the person's explicit Off choice.
    #[tokio::test]
    async fn setup_agent_access_preserves_off_and_keeps_new_connection_defaults() {
        let finished = setup_status(
            "member",
            "finished",
            json!({"outcome": {"installed_version": "1.93.0", "reused": true, "connection_id": CONNECTION}}),
        );
        for (label, node_id, server_access, asked, expected) in [
            (
                "previously connected Off after a daemon restart",
                json!("ab".repeat(32)),
                Value::Null,
                None,
                None,
            ),
            (
                "Off after this daemon heard the bridge",
                Value::Null,
                json!({"full_access_available": true}),
                None,
                None,
            ),
            (
                "explicit Full after Off",
                json!("ab".repeat(32)),
                Value::Null,
                Some(AgentAccess::Full),
                Some("full"),
            ),
            (
                "untouched connection default",
                Value::Null,
                Value::Null,
                None,
                Some("full"),
            ),
        ] {
            let mut connection = connection_with_levels();
            connection["status"] = json!("disconnected");
            connection["node_id"] = node_id;
            connection["server_access"] = server_access;
            let daemon = setup_daemon(vec![finished.clone()]);
            let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if method == "GET" && path == "/crew/connections" {
                    return Ok(json!({"connections": [connection.clone()]}));
                }
                daemon(method, path, body)
            };
            let (api, fake) = api_with(OutputFormat::Json, handler);
            let mut args = setup_command(None, false);
            args.agent_access = asked;
            setup(&api, args, std::future::pending())
                .await
                .expect(label);
            let requests = setup_requests(&fake);
            assert_eq!(requests.len(), 1, "{label}: {requests:?}");
            assert_eq!(
                requests[0].get("agent_access").and_then(Value::as_str),
                expected,
                "{label}: {requests:?}"
            );
        }
    }

    /// OW-6, C10: a member's setup asks for full access only for a connection with no work
    /// folder yet, or when --agent-access says which level; a connection with its own folder is
    /// left as it is.
    #[tokio::test]
    async fn a_member_setup_asks_for_agent_access_only_where_the_person_has_not_chosen() {
        let finished = setup_status(
            "member",
            "finished",
            json!({"outcome": {"installed_version": "1.93.0", "reused": true, "connection_id": CONNECTION}}),
        );
        let member = |access: Option<AgentAccess>| SetupArgs {
            agent_access: access,
            ..setup_command(None, false)
        };
        // `standard`'s connection has no work folder: full, the setup flow's default.
        let (api, fake) = api_with(OutputFormat::Json, setup_daemon(vec![finished.clone()]));
        setup(&api, member(None), std::future::pending())
            .await
            .expect("member setup");
        assert_eq!(setup_requests(&fake)[0]["agent_access"], "full");
        let (api, fake) = api_with(OutputFormat::Json, setup_daemon(vec![finished.clone()]));
        setup(&api, member(Some(AgentAccess::Off)), std::future::pending())
            .await
            .expect("member setup");
        assert_eq!(setup_requests(&fake)[0]["agent_access"], "off");

        // A connection that already has its folder keeps it, and its level.
        let mut own = connection_with_levels();
        own["remote_root"] = json!("/scratch/bob/proj");
        own["remote_execution"] = json!(true);
        let daemon = setup_daemon(vec![finished.clone()]);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "GET" && path == "/crew/connections" {
                return Ok(json!({"connections": [own.clone()]}));
            }
            daemon(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Json, handler);
        setup(&api, member(None), std::future::pending())
            .await
            .expect("member setup");
        assert!(setup_requests(&fake)[0].get("agent_access").is_none());
        assert_eq!(
            member_agent_access(
                MemberAccess::Asked(Some(AgentAccess::Folder)),
                &own_connection()
            ),
            Some(AgentAccess::Folder)
        );
        // A setup `join` needed on a connection set up before never sets it.
        assert_eq!(
            member_agent_access(MemberAccess::Unchanged, &json!({"remote_root": null})),
            None
        );
        // On one never set up here (L8) it is setup's default: full without a folder, and a
        // folder saved with the invitation stays as it is.
        assert_eq!(
            member_agent_access(MemberAccess::JoinDefault, &json!({"remote_root": null})),
            Some(AgentAccess::Full)
        );
        assert_eq!(
            member_agent_access(MemberAccess::JoinDefault, &own_connection()),
            None
        );
        // The one warning says how to choose otherwise in the command that gave it.
        let full = Some(AgentAccess::Full);
        let warned = |access| full_access_notice(access, full, &connection_with_levels(), None);
        let setup = warned(MemberAccess::Asked(None)).expect("warned");
        assert!(
            setup.starts_with("Setup lets your agent work as you on hpc: "),
            "{setup}"
        );
        assert!(setup.contains(FULL_ACCESS_IS_YOU), "{setup}");
        assert!(
            setup.ends_with("add --agent-access folder or --agent-access off."),
            "{setup}"
        );
        let join = warned(MemberAccess::JoinDefault).expect("warned");
        assert!(join.contains(FULL_ACCESS_IS_YOU), "{join}");
        assert!(
            join.ends_with("run biorouter crew --connection 'UCSF HPC' connections set-access folder, or set-access off."),
            "{join}"
        );
        // Live re-test R6: --agent-access full, named, is warned too, with nothing to choose.
        assert_eq!(
            warned(MemberAccess::Asked(full)).as_deref(),
            Some(
                "Setup lets your agent work as you on hpc: it can run any command your account can there, starting in a work folder it makes in your home folder. Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark. Public models never get this access."
            )
        );
        // A connection with its folder keeps it, and the warning says where it starts.
        let mut with_folder = connection_with_levels();
        with_folder["remote_root"] = json!("/scratch/bob/proj");
        let named = full_access_notice(MemberAccess::Asked(full), full, &with_folder, None)
            .expect("warned");
        assert!(
            named.contains("there, starting in /scratch/bob/proj. Crew treats"),
            "{named}"
        );
        // On the host's account full access is the host's authority, and the warning says so.
        let hosting = full_access_notice(
            MemberAccess::Asked(None),
            full,
            &connection_with_levels(),
            Some("lab"),
        )
        .expect("warned");
        assert!(
            hosting.contains(&format!(
                "{FULL_ACCESS_IS_YOU} You host lab from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of lab. Public models never get this access."
            )),
            "{hosting}"
        );
        assert_eq!(warned(MemberAccess::Unchanged), None);
        assert_eq!(
            full_access_notice(MemberAccess::JoinDefault, None, &own_connection(), None),
            None
        );
        assert_eq!(
            full_access_notice(
                MemberAccess::Asked(Some(AgentAccess::Folder)),
                Some(AgentAccess::Folder),
                &own_connection(),
                None
            ),
            None
        );
    }

    fn own_connection() -> Value {
        json!({"remote_root": "/scratch/bob/proj"})
    }

    /// L5: `crew join` on a server without Crew in the account sets it up, then joins, in one
    /// command. `standard`'s connection does not say whether it ever connected, so the setup
    /// changes nothing about agent access (L8 is
    /// `join_sets_a_new_connection_up_with_setup_s_access_and_keeps_a_chosen_one`).
    #[tokio::test]
    async fn join_sets_crew_up_when_the_server_has_none_then_joins() {
        let installed = Arc::new(AtomicBool::new(false));
        let finished = setup_status(
            "member",
            "finished",
            json!({"outcome": {"installed_version": "1.93.0", "reused": false, "connection_id": CONNECTION}}),
        );
        let daemon = setup_daemon(vec![finished]);
        let seen = Arc::clone(&installed);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "POST" && path == "/crew/setup" {
                seen.store(true, Ordering::SeqCst);
            }
            let set_up = seen.load(Ordering::SeqCst);
            match (method, path) {
                ("GET", path) if path.ends_with("/join") && !set_up => {
                    Err(refuse(409, Some(NOT_CONNECTED), "Not connected."))
                }
                ("GET", path) if path.ends_with("/join") => {
                    Ok(json!({"status": "joined", "workspace_name": "lab", "add_device": false}))
                }
                ("POST", path) if path.ends_with("/connect") => Err(refuse(
                    409,
                    Some("crew_bridge_missing"),
                    "Crew isn't installed on the server.",
                )),
                _ => daemon(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::StreamJson, handler);
        run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect("joined");
        let requests = setup_requests(&fake);
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert_eq!(
            requests[0],
            json!({"target": {"kind": "connection", "connection_id": CONNECTION}, "intent": "member"})
        );
        assert!(installed.load(Ordering::SeqCst));

        // A server that only wants a password, with no terminal to sign in at, is not set up:
        // the connect failure is said, as before.
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path) {
                ("GET", path) if path.ends_with("/join") => {
                    Err(refuse(409, Some(NOT_CONNECTED), "Not connected."))
                }
                ("POST", path) if path.ends_with("/connect") => Err(refuse(
                    401,
                    Some("crew_ssh_auth_required"),
                    "Sign in first.",
                )),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let error = run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect_err("needs a sign-in");
        assert_eq!(
            error_code(&error).as_deref(),
            Some("crew_ssh_auth_required")
        );
        assert!(setup_requests(&fake).is_empty());
        let auth = refuse(401, Some("crew_ssh_auth_required"), "Sign in first.");
        assert!(join_needs_setup(&auth, true));
        assert!(!join_needs_setup(&auth, false));
        let missing = refuse(409, Some("crew_bridge_missing"), "x");
        assert!(join_needs_setup(&missing, false));
        assert!(!join_needs_setup(
            &refuse(409, Some("crew_ssh_unreachable"), "x"),
            true
        ));
    }

    /// A daemon whose saved connection is `connection` and whose server has no Crew in the
    /// person's account until a member setup runs; then `join` finds the person joined.
    fn joining_a_server_without_crew(
        connection: Value,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let installed = AtomicBool::new(false);
        let finished = setup_status(
            "member",
            "finished",
            json!({"outcome": {"installed_version": "1.93.0", "reused": false, "connection_id": CONNECTION}}),
        );
        let daemon = setup_daemon(vec![finished]);
        move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "POST" && path == "/crew/setup" {
                installed.store(true, Ordering::SeqCst);
            }
            match (method, path) {
                ("GET", "/crew/connections") => Ok(json!({"connections": [connection.clone()]})),
                ("GET", path) if path.ends_with("/join") && !installed.load(Ordering::SeqCst) => {
                    Err(refuse(409, Some(NOT_CONNECTED), "Not connected."))
                }
                ("GET", path) if path.ends_with("/join") => {
                    Ok(json!({"status": "joined", "workspace_name": "lab", "add_device": false}))
                }
                ("POST", path) if path.ends_with("/connect") => Err(refuse(
                    409,
                    Some("crew_bridge_missing"),
                    "Crew isn't installed on the server.",
                )),
                _ => daemon(method, path, body),
            }
        }
    }

    /// L8: `crew join` setting Crew up on a connection never set up from this computer (saved
    /// from an invitation, never connected) gives agents the access `crew setup` gives, full
    /// where there is no work folder. One that connected before and whose person chose off
    /// keeps off (C10), whatever the daemon has heard since it started.
    #[tokio::test]
    async fn join_sets_a_new_connection_up_with_setup_s_access_and_keeps_a_chosen_one() {
        let mut saved = connection_with_levels();
        saved["status"] = json!("disconnected");
        saved["node_id"] = Value::Null;
        saved["server_access"] = Value::Null;
        assert!(never_set_up(&saved));
        for format in [OutputFormat::Text, OutputFormat::StreamJson] {
            let (api, fake) = api_with(format, joining_a_server_without_crew(saved.clone()));
            run(&api, CrewCommand::Join(JoinArgs { no_wait: true }))
                .await
                .expect("joined");
            let requests = setup_requests(&fake);
            assert_eq!(requests.len(), 1, "{requests:?}");
            assert_eq!(requests[0]["agent_access"], "full", "{requests:?}");
        }

        // Set to off after it connected once: its node is pinned, so nothing is sent.
        let mut chosen = saved.clone();
        chosen["node_id"] = json!("ab".repeat(32));
        assert!(!never_set_up(&chosen));
        let (api, fake) = api_with(OutputFormat::Text, joining_a_server_without_crew(chosen));
        run(&api, CrewCommand::Join(JoinArgs { no_wait: true }))
            .await
            .expect("joined");
        let requests = setup_requests(&fake);
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(requests[0].get("agent_access").is_none(), "{requests:?}");

        // A bridge this daemon heard from, or a daemon that does not report the node, is not
        // taken to say never.
        let mut heard = saved.clone();
        heard["server_access"] = json!({"full_access_available": true});
        assert!(!never_set_up(&heard));
        let mut older = saved.clone();
        older.as_object_mut().expect("object").remove("node_id");
        assert!(!never_set_up(&older));
    }

    /// L8: what `join` says before it sets Crew up names whether that also sets agent access.
    #[test]
    fn join_says_whether_its_setup_sets_agent_access() {
        let missing = refuse(409, Some("crew_bridge_missing"), "x");
        let auth = refuse(401, Some("crew_ssh_auth_required"), "x");
        assert_eq!(
            join_setup_line(&missing, "hpc", true),
            "Crew isn't set up in your account on hpc yet, so Biorouter sets it up first, as biorouter crew setup does."
        );
        assert_eq!(
            join_setup_line(&missing, "hpc", false),
            "Crew isn't set up in your account on hpc yet, so Biorouter sets it up first. That doesn't change what agents may do there."
        );
        assert_eq!(
            join_setup_line(&auth, "hpc", true),
            "hpc asks you to sign in. Biorouter signs in with setup, which also installs Crew in your account there if it's missing, as biorouter crew setup does."
        );
        assert_eq!(
            join_setup_line(&auth, "hpc", false),
            "hpc asks you to sign in. Biorouter signs in with setup, which also installs Crew in your account there if it's missing. That doesn't change what agents may do there."
        );
    }

    /// L8: a joined connection that still gives agents nothing on the server (no work folder)
    /// ends `join` with the command that turns it on; one with a folder or full access does not.
    #[test]
    fn join_ends_with_how_to_turn_agent_access_on_only_while_it_is_off() {
        let off = connection_with_levels();
        assert_eq!(
            no_server_access_line(&off).as_deref(),
            Some("Your agent can't work on hpc yet. To let it, run biorouter crew --connection 'UCSF HPC' connections set-access full.")
        );
        // Where full access isn't available, a folder is what turns it on.
        let mut no_full = off.clone();
        no_full["server_access"]["full_access_available"] = json!(false);
        assert_eq!(
            no_server_access_line(&no_full).as_deref(),
            Some("Your agent can't work on hpc yet. To let it, run biorouter crew --connection 'UCSF HPC' connections set-access folder --folder /path/on/the/server.")
        );
        let mut folder = off.clone();
        folder["remote_root"] = json!("/scratch/bob/proj");
        assert_eq!(no_server_access_line(&folder), None);
        let mut full = folder;
        full["remote_access"] = json!("full");
        full["remote_execution"] = json!(true);
        assert_eq!(no_server_access_line(&full), None);
    }

    /// C24: a workspace from before names is deleted by its connection's name, the name the
    /// person sees, while the broker is sent the name it stores: none.
    #[tokio::test]
    async fn an_unnamed_workspace_is_deleted_against_its_stored_name() {
        let mut unnamed = snapshot();
        unnamed["workspace"]
            .as_object_mut()
            .expect("workspace")
            .remove("name");
        let posted = |fake: &FakeDaemon| {
            fake.sent()
                .into_iter()
                .find(|sent| sent.path.ends_with("/workspace/delete"))
                .and_then(|sent| sent.body)
        };
        let deleter = |snapshot: Value| {
            let shown = with_snapshot(snapshot);
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with("/workspace/delete") {
                    return Ok(json!({"deleted": true, "workspace_id": "w"}));
                }
                shown(method, path, body)
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, deleter(unnamed));
        let delete = |confirm: &str| {
            CrewCommand::Workspace(WorkspaceCommand::Delete {
                confirm: Some(confirm.to_owned()),
            })
        };
        run(&api, delete("UCSF HPC")).await.expect("deleted");
        assert_eq!(
            posted(&fake),
            Some(json!({"workspace_id": "w", "expected_name": null, "request_id": "req-1"}))
        );

        // A stored name is sent as it is stored, even one the sentences never show.
        let uuid_name = "1d0c0000-0000-4000-8000-00000000000c";
        let mut odd = snapshot();
        odd["workspace"]["name"] = json!(uuid_name);
        let (api, fake) = api_with(OutputFormat::Text, deleter(odd));
        run(&api, delete("UCSF HPC")).await.expect("deleted");
        assert_eq!(posted(&fake).expect("posted")["expected_name"], uuid_name);
    }

    /// C23: an edit that cannot be saved is kept, and the refusal says where, whatever stopped
    /// it: the workspace's refusal, the size limit or someone else's newer revision.
    #[tokio::test]
    async fn an_edit_of_the_context_that_cannot_be_saved_is_kept() {
        let edited = |text: &str| {
            let mut file = tempfile::Builder::new()
                .prefix("crew-context-test-")
                .suffix(".md")
                .tempfile()
                .expect("temp file");
            file.write_all(text.as_bytes()).expect("write");
            file
        };
        let kept_path = |shown: &str| -> std::path::PathBuf {
            let (_, rest) = shown.split_once("kept in ").expect("names the file");
            std::path::PathBuf::from(rest.split(". ").next().expect("a path"))
        };
        let refusing = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.context.set") {
                return Err(refuse_broker(
                    "forbidden",
                    "forbidden: only the host changes the context of a managed workspace",
                ));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, refusing);
        let error = save_edited_context(&api, edited("# lab\nMine."), "# lab\nMine.", 3)
            .await
            .expect_err("refused");
        let shown = shown_text(&error, true);
        assert!(
            shown.contains("Your edit wasn't saved; it is kept in "),
            "{shown}"
        );
        let path = kept_path(&shown);
        assert_eq!(
            std::fs::read_to_string(&path).expect("kept"),
            "# lab\nMine."
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["broker_code"],
            "forbidden"
        );
        std::fs::remove_file(&path).expect("clean up");

        // Too large: never sent, still kept.
        let big = "x".repeat(MAX_CONTEXT_BYTES + 1);
        let (api, fake) = api_with(OutputFormat::Text, context_daemon(Some(3)));
        let error = save_edited_context(&api, edited(&big), &big, 3)
            .await
            .expect_err("too large");
        let shown = shown_text(&error, false);
        assert!(
            shown.starts_with("The workspace context can be up to 64 KB"),
            "{shown}"
        );
        let path = kept_path(&shown);
        assert_eq!(
            std::fs::read_to_string(&path).expect("kept").len(),
            big.len()
        );
        assert!(fake.broker_call("workspace.context.set").is_none());
        std::fs::remove_file(&path).expect("clean up");

        // Someone else's newer revision: kept, with the command that replaces theirs.
        let conflicting = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if body.and_then(|body| body["method"].as_str()) == Some("workspace.context.set") {
                return Err(refuse_broker(
                    "revision_conflict",
                    "revision_conflict: the context changed",
                ));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, conflicting);
        let error = save_edited_context(&api, edited("theirs?"), "theirs?", 3)
            .await
            .expect_err("conflict");
        let shown = shown_text(&error, false);
        assert!(
            shown.starts_with("Someone changed the workspace context while you edited it"),
            "{shown}"
        );
        let (_, rest) = shown.split_once("Your version is in ").expect("names it");
        let path = std::path::PathBuf::from(rest.split(". Run").next().expect("path"));
        assert_eq!(std::fs::read_to_string(&path).expect("kept"), "theirs?");
        std::fs::remove_file(&path).expect("clean up");

        // Saved: nothing is kept.
        let (api, _) = api_with(OutputFormat::Text, context_daemon(Some(3)));
        let file = edited("# lab\nSaved.");
        let path = file.path().to_owned();
        let lines = said(
            save_edited_context(&api, file, "# lab\nSaved.", 3)
                .await
                .expect("saved"),
        );
        assert_eq!(
            lines,
            ["Saved the workspace context (revision 4). Every member's agent reads it."]
        );
        assert!(!path.exists());

        // A member of a managed workspace is told before an editor opens.
        let (mut api, _) = api_with(OutputFormat::Text, with_snapshot(member_snapshot()));
        api.interactive = true;
        let error = run(
            &api,
            CrewCommand::Workspace(WorkspaceCommand::Context(ContextCommand::Edit)),
        )
        .await
        .expect_err("a member of a managed workspace");
        assert_eq!(error_code(&error).as_deref(), Some(HOST_REQUIRED));
        assert_eq!(
            shown_text(&error, false),
            "Only the host can change lab's context while it is managed. Read it with biorouter crew workspace context show."
        );
    }

    /// C21: in an open workspace any member of a channel may add people to it (OW-2), so the
    /// ownership check that a managed one needs stays out of the way; the archived and team
    /// checks still apply.
    #[tokio::test]
    async fn members_add_to_a_channel_of_an_open_workspace_needs_no_ownership() {
        let open_owned = || {
            let mut snapshot = owned_snapshot();
            snapshot["workspace"]["governance"] = json!("open");
            snapshot
        };
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            let body_value = body.cloned().unwrap_or_default();
            match body_value["method"].as_str() {
                Some("workspace.snapshot") => Ok(open_owned()),
                Some("channel.add_member") => Ok(json!({
                    "channel_id": body_value["params"]["channel_id"],
                    "principal_id": BOB,
                    "already_member": false,
                })),
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(&api, add_member_command(None, &["analysis-lab/general"]))
                .await
                .expect("added in an open workspace"),
        );
        assert_eq!(
            fake.broker_call("channel.add_member").expect("sent")["channel_id"],
            GENERAL
        );
        assert_eq!(lines, ["Added \"Bob Lee\" (@bob) to #general."]);

        let general = [Target {
            id: GENERAL.into(),
            label: None,
            username: None,
        }];
        assert!(channel_add_problems(&open_owned(), BOB, "bob", &general).is_empty());
        let mut archived = open_owned();
        archived["channels"][0]["archived"] = json!(true);
        assert_eq!(
            channel_add_problems(&archived, BOB, "bob", &general),
            ["#general is archived, so no one can be added to it."]
        );
        let mut outside = open_owned();
        outside["teams"][0]["members"] = json!([ALICE]);
        assert_eq!(
            channel_add_problems(&outside, BOB, "bob", &general),
            ["@bob isn't in the team #general belongs to yet. Add them to the team first."]
        );
    }

    /// C30: a task starts on a model the app would start it on: a Crew tasks model whose
    /// provider is no longer configured falls back to the default for new chats. Claude Code
    /// and Codex are defaults like any configured provider (coding-agent parity, CP-1): whether
    /// a workspace admits them is the daemon's to say, by privacy.
    #[tokio::test]
    async fn a_task_model_must_be_one_crew_can_run() {
        let start = || {
            CrewCommand::Tasks(TaskCommand::Start {
                channel: "methods".into(),
                prompt: TextInput {
                    text: Some("Sum the counts".into()),
                    input: None,
                },
                provider: None,
                model: None,
                context_channels: Vec::new(),
                allow_posting: true,
            })
        };
        let stale = json!({
            "CREW_TASK_MODEL": {"provider": "versa_azure", "model": "gpt-5.5"},
            "BIOROUTER_PROVIDER": "anthropic", "BIOROUTER_MODEL": "claude",
            "_providers": ["anthropic"]
        });
        let (api, fake) = api_with(OutputFormat::Json, task_daemon(stale.clone()));
        let Reply::Show(value, _) = run(&api, start()).await.expect("started") else {
            panic!("a run")
        };
        assert_eq!(
            value["task_model"],
            json!({"provider": "anthropic", "model": "claude", "source": "new_chats"})
        );
        assert_eq!(
            started_run(&fake).expect("started")["provider"],
            "anthropic"
        );

        let (api, _) = api_with(OutputFormat::Text, task_daemon(stale));
        let lines = said(
            run(&api, CrewCommand::Defaults(DefaultsCommand::Show))
                .await
                .expect("show"),
        );
        assert_eq!(
            lines,
            [
                "Your model for Crew tasks, gpt-5.5 (versa_azure), can't run a task: that provider isn't configured.",
                "Crew tasks use your default model for new chats: claude (anthropic).",
            ]
        );

        for agent in ["claude_code", "codex"] {
            let (api, fake) = api_with(
                OutputFormat::Json,
                task_daemon(json!({"BIOROUTER_PROVIDER": agent, "BIOROUTER_MODEL": "default"})),
            );
            let Reply::Show(value, _) = run(&api, start()).await.expect("a coding agent") else {
                panic!("a run")
            };
            assert_eq!(
                value["task_model"],
                json!({"provider": agent, "model": "default", "source": "new_chats"}),
                "{agent}"
            );
            assert_eq!(
                started_run(&fake).expect("started")["provider"],
                agent,
                "{agent}"
            );
        }
    }

    /// L6: a connection whose host deleted the workspace is not "disconnected": connecting
    /// cannot help, and removing it is what is left.
    #[tokio::test]
    async fn a_deleted_workspace_is_said_as_deleted_not_disconnected() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path) {
                ("GET", "/crew/connections") => Ok(json!({"connections": [{
                    "id": CONNECTION, "name": "crew-lab", "ssh_target": "bob@leo",
                    "workspace_id": "w", "status": "disconnected", "workspace_deleted": true
                }]})),
                (_, path) if path.ends_with("/request") => {
                    Err(refuse(409, Some(NOT_CONNECTED), LEGACY_DISCONNECTED))
                }
                _ => standard(method, path, body),
            }
        };
        let (mut api, _) = api_with(OutputFormat::Text, handler);
        api.selected = Some(CONNECTION.into());
        let error = run(&api, history(METHODS)).await.expect_err("deleted");
        let error = api.worded_failure(error).await;
        assert_eq!(
            shown_text(&error, false),
            "The host deleted crew-lab on the server. Remove it from this computer with biorouter crew --connection crew-lab connections remove."
        );
        assert_eq!(error_code(&error).as_deref(), Some(NOT_CONNECTED));
    }

    /// L7: removing a connection to a workspace its host deleted asks nothing about host
    /// controls, which went with the workspace, and does not ask the server who hosts it.
    #[tokio::test]
    async fn removing_a_deleted_workspace_skips_the_host_controls_check() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path) {
                ("GET", "/crew/connections") => Ok(json!({"connections": [{
                    "id": CONNECTION, "name": "crew-lab", "ssh_target": "bob@leo",
                    "workspace_id": "w", "status": "disconnected", "workspace_deleted": true
                }]})),
                ("DELETE", path) if path == format!("/crew/connections/{CONNECTION}") => {
                    Ok(json!({"removed": true}))
                }
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Connections(ConnectionCommand::Remove {
                    confirm: Some("crew-lab".into()),
                    give_up_host_controls: false,
                }),
            )
            .await
            .expect("removed"),
        );
        assert_eq!(lines, ["Removed crew-lab from this computer."]);
        assert!(fake.broker_call("workspace.snapshot").is_none());
    }

    /// L7: a member who was offline when the host deleted the workspace finds its connection
    /// down, not marked deleted. Removing it connects once, the connect answers
    /// `crew_workspace_deleted`, and the removal is then said as one of a deleted workspace,
    /// with no warning about host controls.
    #[tokio::test]
    async fn removing_a_connection_that_is_down_learns_the_workspace_was_deleted() {
        let dialled = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&dialled);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path) {
                ("GET", "/crew/connections") => Ok(json!({"connections": [{
                    "id": CONNECTION, "name": "crew-lab", "ssh_target": "bob@leo",
                    "workspace_id": "w", "status": "disconnected",
                    "workspace_deleted": seen.load(Ordering::SeqCst)
                }]})),
                (_, path) if path.ends_with("/request") => {
                    Err(refuse(409, Some(NOT_CONNECTED), LEGACY_DISCONNECTED))
                }
                ("POST", path) if path.ends_with("/connect?look=true") => {
                    seen.store(true, Ordering::SeqCst);
                    Err(refuse(
                        409,
                        Some("crew_workspace_deleted"),
                        "The host deleted crew-lab. Remove it from this computer.",
                    ))
                }
                ("DELETE", path) if path == format!("/crew/connections/{CONNECTION}") => {
                    Ok(json!({"removed": true}))
                }
                _ => standard(method, path, body),
            }
        };
        let (mut api, _) = api_with(OutputFormat::Text, handler);
        api.selected = Some(CONNECTION.into());
        let (_, deleted, snapshot) = removal_view(&api).await.expect("view");
        assert!(dialled.load(Ordering::SeqCst), "connected once to learn it");
        assert!(deleted, "the connect said the host deleted it");
        assert!(snapshot.is_none());
        let lines = said(
            run(
                &api,
                CrewCommand::Connections(ConnectionCommand::Remove {
                    confirm: Some("crew-lab".into()),
                    give_up_host_controls: false,
                }),
            )
            .await
            .expect("removed"),
        );
        assert_eq!(lines, ["Removed crew-lab from this computer."]);
    }

    /// A removal connects once, to see who hosts the workspace. That look is not a Connect of
    /// the person, so whatever they answer, and also when they end the command in the middle of
    /// it, nothing is left to undo. What is over is not looked at: there is nobody to ask.
    #[tokio::test]
    async fn a_removal_that_does_not_go_on_leaves_a_disconnected_connection_so() {
        const LOOK: &str = "/connect?look=true";
        let cases = [
            ("off", "person", true, vec![LOOK]),
            ("off", "person", false, vec![LOOK]),
            ("retrying", "network", false, vec![LOOK]),
            ("ended", "membership_ended", true, vec![]),
            ("ended", "deleted", true, vec![]),
        ];
        let mut asked = Vec::new();
        for (state, reason, connects, _) in &cases {
            let (state, reason, connects) = (*state, *reason, *connects);
            let up = AtomicBool::new(false);
            let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                let connected = up.load(Ordering::SeqCst);
                match (method, path) {
                    ("GET", "/crew/connections") => Ok(json!({"connections": [{
                        "id": CONNECTION, "name": "crew-lab", "ssh_target": "bob@leo",
                        "workspace_id": "w", "link": {"state": state, "reason": reason},
                        "status": if connected { "connected" } else { "disconnected" }
                    }]})),
                    ("POST", path) if path.ends_with("/connect") || path.ends_with(LOOK) => {
                        up.store(connects, Ordering::SeqCst);
                        ensure!(connects, "unreachable");
                        Ok(json!({}))
                    }
                    (_, path) if path.ends_with("/request") && !connected => {
                        Err(refuse(409, Some(NOT_CONNECTED), LEGACY_DISCONNECTED))
                    }
                    _ => standard(method, path, body),
                }
            };
            let (mut api, fake) = api_with(OutputFormat::Text, handler);
            api.selected = Some(CONNECTION.into());
            let remove = ConnectionCommand::Remove {
                confirm: Some("another name".into()),
                give_up_host_controls: false,
            };
            run(&api, CrewCommand::Connections(remove))
                .await
                .expect_err("the name is wrong");
            let sent = fake.sent();
            let of_it = sent
                .iter()
                .filter_map(|sent| sent.path.split_once(CONNECTION))
                .map(|(_, action)| action.to_owned())
                .filter(|action| action.contains("connect"));
            asked.push((state, reason, of_it.collect::<Vec<_>>()));
        }
        let wanted = cases.map(|(state, reason, _, sent)| {
            let sent = sent.into_iter().map(str::to_owned);
            (state, reason, sent.collect::<Vec<_>>())
        });
        assert_eq!(asked, wanted);
    }

    /// L8: `files list` reads a channel's history newest first, page by page, and lists each
    /// attachment once at its newest post, with who shared it and when; one that can no longer
    /// be opened is counted.
    #[tokio::test]
    async fn files_list_finds_a_channels_files_in_its_history() {
        let page = |ids: std::ops::Range<u32>| -> Vec<Value> {
            ids.map(|n| {
                let attachments = match n {
                    5 => json!(["b-old"]),
                    198 => json!(["b-gone"]),
                    199 => json!(["b-csv", "b-pdf"]),
                    150 => json!(["b-csv"]),
                    _ => json!([]),
                };
                json!({"id": format!("m-{n}"), "channel_id": METHODS, "actor_id": BOB,
                       "created_at": 1_790_000_000 + i64::from(n), "attachments": attachments,
                       "run_id": if n == 199 { json!("r-1") } else { Value::Null }})
            })
            .collect()
        };
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            let body_value = body.cloned().unwrap_or_default();
            match body_value["method"].as_str() {
                Some("messages.history") => {
                    let messages = if body_value["params"]["before"] == "m-0" {
                        Vec::new()
                    } else if body_value["params"]["before"].is_null() {
                        page(0..200)
                    } else {
                        bail!("unexpected page {body_value}")
                    };
                    Ok(json!({"messages": messages, "people": {}}))
                }
                Some("blob.status") => match body_value["params"]["blob_id"].as_str() {
                    Some("b-gone") => Err(refuse_broker(
                        "forbidden",
                        "forbidden: attachment unavailable",
                    )),
                    Some(id) => Ok(json!({"id": id, "name": format!("{id}.dat"), "size": 10,
                                          "media_type": "application/octet-stream"})),
                    None => bail!("no blob"),
                },
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::Json, handler);
        let reply = run(
            &api,
            CrewCommand::Files(FileCommand::List {
                channel: "#methods".into(),
                limit: 50,
            }),
        )
        .await
        .expect("listed");
        let Reply::Say(listing, _) = reply else {
            panic!("a listing")
        };
        let ids: Vec<&str> = listing["files"]
            .as_array()
            .expect("files")
            .iter()
            .filter_map(|file| file["attachment_id"].as_str())
            .collect();
        assert_eq!(ids, ["b-csv", "b-pdf", "b-old"]);
        assert_eq!(listing["files"][0]["shared_at"], 1_790_000_199);
        assert_eq!(listing["files"][0]["run_id"], "r-1");
        assert_eq!(listing["files"][0]["shared_by"], BOB);
        assert_eq!(listing["files"][0]["name"], "b-csv.dat");
        assert_eq!(listing["unavailable"], 1);
        assert_eq!(listing["complete"], true);
        assert_eq!(listing["channel_id"], METHODS);
        // The second page was asked for before the oldest message of the first.
        let pages: Vec<Value> = fake
            .broker_calls()
            .into_iter()
            .filter(|(method, _)| method == "messages.history")
            .map(|(_, params)| params)
            .collect();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[1]["before"], "m-0");
        assert_eq!(pages[1]["latest"], true);

        // --limit stops at that many files, and asks about no more.
        let (api, fake) = api_with(OutputFormat::Json, handler);
        let Reply::Say(listing, _) = run(
            &api,
            CrewCommand::Files(FileCommand::List {
                channel: "#methods".into(),
                limit: 1,
            }),
        )
        .await
        .expect("listed") else {
            panic!("a listing")
        };
        assert_eq!(listing["files"].as_array().expect("files").len(), 1);
        let looked_up = fake
            .broker_calls()
            .into_iter()
            .filter(|(method, _)| method == "blob.status")
            .count();
        assert_eq!(looked_up, 1);
    }

    // ---------------------------------------------------------------------------------------
    // Account ownership (design AO-5, AO-8, AO-9, AO-10, AO-12)
    // ---------------------------------------------------------------------------------------

    const LAB_ID: &str = "11111111-0000-4000-8000-000000000001";
    const RUNNING_ID: &str = "11111111-0000-4000-8000-000000000002";

    /// The workspaces on `wanjun@leo` for its account, as a check job lists them (AO-6).
    fn leo_workspaces() -> Value {
        json!([
            {"workspace_id": LAB_ID, "name": "baranzini-lab", "role": "host", "host_username": "wanjun",
             "state": "stopped", "this_computer": "not_saved", "invitation": "brcrew1:lab"},
            {"workspace_id": RUNNING_ID, "name": "running-lab", "role": "host", "host_username": "wanjun",
             "state": "running", "version": "1.94.2", "this_computer": "not_saved", "invitation": "brcrew1:running"},
            {"workspace_id": "11111111-0000-4000-8000-000000000003", "name": "twin", "role": "host",
             "state": "stopped", "this_computer": "not_saved"},
            {"workspace_id": "11111111-0000-4000-8000-000000000004", "name": "twin", "role": "host",
             "state": "stopped", "this_computer": "not_saved"},
            {"workspace_id": "11111111-0000-4000-8000-000000000005", "name": "shared", "role": "member",
             "host_username": "alice", "state": "running", "this_computer": "not_saved", "invitation": "brcrew1:alice"},
            {"workspace_id": "11111111-0000-4000-8000-000000000006", "name": "shared", "role": "invited",
             "host_username": "bob", "state": "running", "this_computer": "not_saved", "invitation": "brcrew1:bob"},
            {"workspace_id": "11111111-0000-4000-8000-000000000007", "name": "gone", "role": "removed",
             "host_username": "alice", "state": "running", "this_computer": "not_saved"}
        ])
    }

    /// A daemon whose setup jobs finish at once on `wanjun@leo`: a check lists `workspaces`, any
    /// other job installs.
    fn listing_daemon(workspaces: Value) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        move |method: &str, path: &str, body: Option<&Value>| {
            match (method, path) {
                ("POST", "/crew/devices/prepare") => {
                    return Ok(
                        json!({"preparation_id": PREPARATION, "public_key": "pk", "device_id": "d"}),
                    )
                }
                ("POST", "/crew/setup") => {
                    let intent = body.expect("body")["intent"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let mut status = setup_status(
                        &intent,
                        "finished",
                        json!({"outcome": {"installed_version": "1.94.2", "reused": true}}),
                    );
                    status["server"]["login"] = json!("wanjun@leo");
                    if intent == "check" {
                        status["workspaces"] = workspaces.clone();
                        status["installed"] = json!({"state": "file", "version": "1.94.2"});
                    }
                    return Ok(status);
                }
                _ => {}
            }
            standard(method, path, body)
        }
    }

    /// A daemon whose setup jobs on `wanjun@leo` finish at once: a check lists `busy-lab`, a
    /// running workspace the account hosts, and any other job leaves it on its older Crew
    /// because 2 other people are connected to it.
    fn busy_lab_daemon() -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        const BUSY: &str = "11111111-0000-4000-8000-000000000009";
        move |method: &str, path: &str, body: Option<&Value>| {
            if (method, path) != ("POST", "/crew/setup") {
                return standard(method, path, body);
            }
            let intent = body.expect("body")["intent"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let mut status = setup_status(
                &intent,
                "finished",
                json!({"outcome": {"installed_version": "1.94.2", "reused": true}}),
            );
            status["server"]["login"] = json!("wanjun@leo");
            if intent == "check" {
                status["workspaces"] = json!([{"workspace_id": BUSY, "name": "busy-lab",
                    "role": "host", "host_username": "wanjun", "state": "running",
                    "version": "1.94.1", "this_computer": "not_saved"}]);
                status["installed"] = json!({"state": "file", "version": "1.94.2"});
            } else {
                status["outcome"]["outdated"] = json!([{"workspace_id": BUSY, "name": "busy-lab",
                    "running_version": "1.94.1", "installed_version": "1.94.2",
                    "others_connected": 2, "reason": "others_connected"}]);
            }
            Ok(status)
        }
    }

    /// C3: what `setup` says about a hosted workspace it left on an older Crew follows what the
    /// command asked. `--no-restart` only looked at it, so it says what restarting does; named
    /// with `--restart-workspace`, it says that one wasn't restarted. Either way the command it
    /// suggests repeats the route flags given and restarts that one workspace alone.
    #[tokio::test]
    async fn setup_says_a_left_workspace_only_when_it_was_asked_to_restart_it() {
        let leo = |args: &mut SetupArgs| {
            args.target.server = Some("wanjun@leo".into());
            args.target.port = Some(2222);
        };
        let (api, _) = api_with(OutputFormat::Text, busy_lab_daemon());
        let mut args = setup_command(None, false);
        leo(&mut args);
        args.no_restart = true;
        setup(&api, args, std::future::pending())
            .await
            .expect("set up");
        let said = printed(&api);
        assert_eq!(
            said.last().map(String::as_str),
            Some("busy-lab runs Crew 1.94.1, not 1.94.2. To restart it on Crew 1.94.2, run biorouter crew setup --server wanjun@leo --port 2222 --restart-workspace busy-lab; 2 other people are connected, and their running agent commands stop."),
            "{said:?}"
        );
        assert!(!said.iter().any(|line| line.contains("wasn't restarted")));

        let (api, _) = api_with(OutputFormat::Text, busy_lab_daemon());
        let mut args = setup_command(None, false);
        leo(&mut args);
        args.restart_workspace = vec!["busy-lab".into()];
        setup(&api, args, std::future::pending())
            .await
            .expect("set up");
        let said = printed(&api);
        assert_eq!(
            said.last().map(String::as_str),
            Some("busy-lab still runs Crew 1.94.1, not Crew 1.94.2, and 2 other people are connected to it, so it wasn't restarted. To restart it anyway, run biorouter crew setup --server wanjun@leo --port 2222 --restart-workspace busy-lab; their running agent commands stop."),
            "{said:?}"
        );
    }

    /// AO-8: setup for a server with nothing saved uses the server target, which makes no device
    /// key, and sends the choices made; `--start NAME` is matched to a stopped workspace the
    /// account hosts in a check job's listing first, and a name it can't match is refused before
    /// anything is changed.
    #[tokio::test]
    async fn setup_sends_the_account_choices_and_starts_a_workspace_by_name() {
        let leo = |args: &mut SetupArgs| {
            args.target.server = Some("wanjun@leo".into());
        };
        let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
        let mut args = setup_command(None, false);
        leo(&mut args);
        args.keep_older = true;
        args.restart = true;
        args.start = vec!["Baranzini-Lab".into()];
        setup(&api, args, std::future::pending())
            .await
            .expect("set up");
        let server = json!({"kind": "server", "ssh_target": "wanjun@leo"});
        assert_eq!(
            setup_requests(&fake),
            [
                json!({"target": server, "intent": "check"}),
                json!({"target": server, "intent": "install", "keep_older": true,
                       "restart_workspaces": true, "start_workspaces": [LAB_ID]}),
            ]
        );
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.path == "/crew/devices/prepare"));

        // No choices: nothing but the target and the intent. A daemon from before the server
        // target refuses it and gets the pending target instead (finding 36).
        let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
        let mut args = setup_command(None, false);
        leo(&mut args);
        setup(&api, args, std::future::pending())
            .await
            .expect("set up");
        assert_eq!(
            setup_requests(&fake),
            [json!({"target": server, "intent": "install"})]
        );
        let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
        let mut args = setup_command(None, false);
        leo(&mut args);
        args.no_restart = true;
        setup(&api, args, std::future::pending())
            .await
            .expect("set up");
        assert_eq!(setup_requests(&fake)[0]["restart_workspaces"], false);

        // Doctor checks the server the same way.
        let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
        run(
            &api,
            CrewCommand::Doctor(ServerArgs {
                server: Some("wanjun@leo".into()),
                port: Some(2222),
                identity_file: None,
                proxy_jump: None,
            }),
        )
        .await
        .expect("doctor");
        assert_eq!(
            setup_requests(&fake),
            [
                json!({"target": {"kind": "server", "ssh_target": "wanjun@leo", "port": 2222}, "intent": "check"})
            ]
        );

        for (name, said) in [
            ("missing-lab", "You don't host a workspace named missing-lab on wanjun@leo."),
            ("twin", "You host 2 workspaces named twin on wanjun@leo, so Biorouter can't tell which one to start."),
            ("running-lab", "running-lab is already running on wanjun@leo, so there is nothing to start."),
            ("shared", "You don't host a workspace named shared on wanjun@leo."),
        ] {
            let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
            let mut args = setup_command(None, false);
            leo(&mut args);
            args.start = vec![name.into()];
            let error = setup(&api, args, std::future::pending())
                .await
                .expect_err("not started");
            assert_eq!(message(&error), said);
            assert_eq!(setup_requests(&fake).len(), 1, "only the check ran");
        }

        // A saved connection is checked over its own connection, then set up as a member's.
        let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
        let mut args = setup_command(None, false);
        args.start = vec!["baranzini-lab".into()];
        setup(&api, args, std::future::pending())
            .await
            .expect("member setup");
        let requests = setup_requests(&fake);
        assert_eq!(
            requests[0],
            json!({"target": {"kind": "connection", "connection_id": CONNECTION}, "intent": "check"})
        );
        assert_eq!(requests[1]["intent"], "member");
        assert_eq!(requests[1]["start_workspaces"], json!([LAB_ID]));
    }

    /// A daemon on `wanjun@leo` that lists [`leo_workspaces`], saves what it is given as
    /// [`SAVED`], and answers that connection's join status with each of `statuses` in turn.
    fn opening_daemon(
        statuses: Vec<Value>,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let listing = listing_daemon(leo_workspaces());
        let statuses = Mutex::new(statuses);
        move |method: &str, path: &str, body: Option<&Value>| {
            let join = format!("/crew/connections/{SAVED}/join");
            match (method, path) {
                ("POST", "/crew/connections/from-invitation") => Ok(json!({"connection": {
                    "id": SAVED, "name": "baranzini-lab", "ssh_target": "wanjun@leo",
                    "workspace_id": "w2", "status": "connected", "public_key": "pk"
                }})),
                ("GET", "/crew/connections") => {
                    let mut listed = standard(method, path, body)?;
                    listed["connections"]
                        .as_array_mut()
                        .expect("connections")
                        .push(json!({"id": SAVED, "name": "baranzini-lab", "ssh_target": "wanjun@leo",
                                     "workspace_id": "w2", "status": "connected", "public_key": "pk",
                                     "remote_root": "/home/wanjun/crew-work/lab"}));
                    Ok(listed)
                }
                ("GET", path) if path == join => {
                    let mut statuses = statuses.lock().expect("statuses");
                    Ok(if statuses.len() > 1 {
                        statuses.remove(0)
                    } else {
                        statuses[0].clone()
                    })
                }
                ("POST", path) if path == join => Ok(
                    json!({"status": "joined", "workspace_name": "running-lab", "add_device": false}),
                ),
                _ => listing(method, path, body),
            }
        }
    }

    fn open_args(name: &str) -> OpenArgs {
        OpenArgs {
            workspace: name.into(),
            server: "wanjun@leo".into(),
            host: None,
            port: None,
            identity_file: None,
            proxy_jump: None,
            agent_access: None,
            local_name: None,
        }
    }

    /// AO-9: open checks the server with this computer's prepared device, picks the workspace
    /// by name, saves it from its invitation line with the login the check used, and joins on
    /// `ready` as the account; the saved connection is the one every request is for after it,
    /// although another one is saved too.
    #[tokio::test]
    async fn open_finds_the_workspace_saves_it_and_joins_as_the_account() {
        let ready =
            json!({"status": "ready", "workspace_name": "running-lab", "add_device": false});
        let (api, fake) = api_with(
            OutputFormat::StreamJson,
            opening_daemon(vec![ready.clone()]),
        );
        let mut args = open_args("running-lab");
        args.local_name = Some("Lab on leo".into());
        let reply = open(&api, args, std::future::pending())
            .await
            .expect("opened");
        assert!(matches!(reply, Reply::Streamed));
        assert_eq!(
            setup_requests(&fake),
            [
                json!({"target": {"kind": "server", "ssh_target": "wanjun@leo", "preparation_id": PREPARATION}, "intent": "check"})
            ]
        );
        let save = fake
            .sent()
            .into_iter()
            .find(|sent| sent.path == "/crew/connections/from-invitation")
            .and_then(|sent| sent.body)
            .expect("saved");
        assert_eq!(
            save,
            json!({"invitation": "brcrew1:running", "preview": false, "advanced": {
                "preparation_id": PREPARATION, "ssh_target": "wanjun@leo", "name": "Lab on leo"
            }})
        );
        let joins: Vec<String> = fake
            .sent()
            .into_iter()
            .filter(|sent| sent.path.ends_with("/join"))
            .map(|sent| format!("{} {}", sent.method, sent.path))
            .collect();
        assert_eq!(
            joins,
            [
                format!("GET /crew/connections/{SAVED}/join"),
                format!("POST /crew/connections/{SAVED}/join"),
            ]
        );
        assert_eq!(
            output::joined_as_line(Some("running-lab"), "host"),
            "You're in running-lab as its host."
        );
        assert_eq!(
            output::joined_as_line(Some("shared"), "member"),
            "You're in shared as a member."
        );

        // Two hosts with a workspace of that name: both are named, and nothing is saved.
        let (api, fake) = api_with(OutputFormat::Json, opening_daemon(vec![ready.clone()]));
        let error = open(&api, open_args("shared"), std::future::pending())
            .await
            .expect_err("two hosts");
        assert_eq!(
            message(&error),
            "More than one host on wanjun@leo has a workspace named shared: @alice, @bob. Choose one with --host USERNAME."
        );
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.path == "/crew/connections/from-invitation"));
        // --host chooses one.
        let (api, fake) = api_with(OutputFormat::Json, opening_daemon(vec![ready.clone()]));
        let mut args = open_args("shared");
        args.host = Some("@bob".into());
        open(&api, args, std::future::pending())
            .await
            .expect("opened bob's");
        let save = fake
            .sent()
            .into_iter()
            .find(|sent| sent.path == "/crew/connections/from-invitation")
            .and_then(|sent| sent.body)
            .expect("saved");
        assert_eq!(save["invitation"], "brcrew1:bob");

        for (name, said) in [
            ("nope", "No workspace named nope on wanjun@leo is yours or invites you."),
            ("baranzini-lab", "baranzini-lab is stopped. Start it with biorouter crew setup --server wanjun@leo --start baranzini-lab, then open it."),
            ("gone", "You were removed from gone. Ask a member to invite you again."),
        ] {
            let (api, fake) = api_with(OutputFormat::Json, opening_daemon(vec![ready.clone()]));
            let error = open(&api, open_args(name), std::future::pending())
                .await
                .expect_err("not opened");
            assert_eq!(message(&error), said);
            assert!(!fake
                .sent()
                .iter()
                .any(|sent| sent.path == "/crew/connections/from-invitation"));
        }

        // A workspace this computer already has saved is joined there, not saved again.
        let mut listed = leo_workspaces();
        listed[1]["saved_connection_id"] = json!(SAVED);
        listed[1]["this_computer"] = json!("saved");
        let listing = listing_daemon(listed);
        let opening = opening_daemon(vec![
            json!({"status": "joined", "workspace_name": "running-lab", "add_device": false}),
        ]);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/setup" {
                return listing(method, path, body);
            }
            opening(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Json, handler);
        open(&api, open_args("running-lab"), std::future::pending())
            .await
            .expect("already saved");
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.path == "/crew/connections/from-invitation"));
        assert_eq!(api.connection_id.get().map(String::as_str), Some(SAVED));

        let (api, _) = api_with(OutputFormat::Json, opening_daemon(vec![ready]));
        let mut selected = api;
        selected.selected = Some(CONNECTION.into());
        let error = open(&selected, open_args("running-lab"), std::future::pending())
            .await
            .expect_err("--connection");
        assert!(message(&error).contains("takes no --connection"));
    }

    /// The canonical full-access words (W1) and host clause (W2), for `running-lab`, as written.
    const CANONICAL_W1: &str = "Crew treats anything running as your account as you, so your agent can also add a computer to your account and post in Crew as you, with no agent mark.";
    const CANONICAL_W2_RUNNING_LAB: &str = "You host running-lab from this account, so your agent can also read the workspace's own files on the server, including channels you're not in. It can also act as the host of running-lab.";

    /// `open running-lab --server wanjun@leo --agent-access full`'s daemon: its check lists
    /// running-lab with the account's place in it as `role`. With `saved_login`, this computer
    /// already has running-lab saved as that login's connection, which the listing names; with
    /// none, open saves it with the login it checked. The connection's own snapshot says its
    /// account hosts running-lab when `hosts`.
    fn full_access_open_daemon(
        role: &'static str,
        saved_login: Option<&'static str>,
        hosts: bool,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let mut listed = leo_workspaces();
        listed[1]["role"] = json!(role);
        if saved_login.is_some() {
            listed[1]["saved_connection_id"] = json!(SAVED);
            listed[1]["this_computer"] = json!("connected");
        }
        let listing = listing_daemon(listed);
        let saved = json!({"id": SAVED, "name": "running-lab",
            "ssh_target": saved_login.unwrap_or("wanjun@leo"), "workspace_id": RUNNING_ID,
            "status": "connected", "public_key": "pk", "remote_root": "/home/crew-work/lab"});
        move |method: &str, path: &str, body: Option<&Value>| {
            let own = format!("/crew/connections/{SAVED}");
            match (method, path) {
                ("POST", "/crew/connections/from-invitation") => {
                    assert!(
                        saved_login.is_none(),
                        "a saved connection is not saved again"
                    );
                    Ok(json!({"connection": saved.clone()}))
                }
                ("GET", "/crew/connections") => {
                    let mut listed = standard(method, path, body)?;
                    listed["connections"]
                        .as_array_mut()
                        .expect("connections")
                        .push(saved.clone());
                    Ok(listed)
                }
                ("POST", path)
                    if path == format!("{own}/request")
                        && body.is_some_and(|body| body["method"] == "workspace.snapshot") =>
                {
                    let mut snapshot = snapshot();
                    if !hosts {
                        snapshot["workspace"]["host_uid"] = json!(1001);
                    }
                    Ok(snapshot)
                }
                ("GET", path) if path == format!("{own}/join") => Ok(
                    json!({"status": "joined", "workspace_name": "running-lab", "add_device": false}),
                ),
                _ => listing(method, path, body),
            }
        }
    }

    /// Runs `open running-lab --agent-access full` on `daemon` and answers what it printed and
    /// the member setup it asked for.
    async fn open_with_full_access(
        daemon: impl Fn(&str, &str, Option<&Value>) -> Result<Value> + Send + Sync + 'static,
    ) -> (Vec<String>, Value) {
        let (api, fake) = api_with(OutputFormat::Text, daemon);
        let mut args = open_args("running-lab");
        args.agent_access = Some(AgentAccess::Full);
        open(&api, args, std::future::pending())
            .await
            .expect("opened");
        let member = setup_requests(&fake)
            .into_iter()
            .find(|request| request["intent"] == "member")
            .expect("a member setup");
        (printed(&api), member)
    }

    /// W1, W2 (review of 2026-11): `open --agent-access full` warns before its member setup, and
    /// on the account that hosts the workspace the warning says what the host's account adds.
    /// The check's listing says so for the login it checked, without asking the workspace: here
    /// the snapshot would say otherwise, so only the listing can have named the host.
    #[tokio::test]
    async fn open_with_full_access_on_the_hosts_account_warns_as_its_host() {
        let (shown, member) =
            open_with_full_access(full_access_open_daemon("host", None, false)).await;
        assert_eq!(
            member,
            json!({"target": {"kind": "connection", "connection_id": SAVED}, "intent": "member", "agent_access": "full"})
        );
        let notice = shown
            .iter()
            .find(|line| line.starts_with("Setup lets your agent work as you on "))
            .unwrap_or_else(|| panic!("no full-access notice: {shown:#?}"));
        assert!(
            notice.ends_with(&format!(
                " {CANONICAL_W1} {CANONICAL_W2_RUNNING_LAB} Public models never get this access."
            )),
            "{notice}"
        );
    }

    /// The review's finding on `Api::hosted_workspace`: `open` goes on with the connection this
    /// computer already has saved, which may be another login's on the same server, and the
    /// listing names the place of the account it checked. The warning follows the connection
    /// that gets full access, from that account's own snapshot: the host's clause is said when
    /// that account hosts the workspace although the checked one is a member, and left out when
    /// it does not although the checked one hosts it.
    #[tokio::test]
    async fn open_with_full_access_through_another_logins_connection_asks_that_account() {
        let (shown, member) = open_with_full_access(full_access_open_daemon(
            "member",
            Some("gbellucci@leo"),
            true,
        ))
        .await;
        assert_eq!(member["target"]["connection_id"], SAVED);
        let notice = shown
            .iter()
            .find(|line| line.contains(CANONICAL_W1))
            .unwrap_or_else(|| panic!("no full-access notice: {shown:#?}"));
        assert!(
            notice.contains(&format!("{CANONICAL_W1} {CANONICAL_W2_RUNNING_LAB}")),
            "{notice}"
        );

        let (shown, _) = open_with_full_access(full_access_open_daemon(
            "host",
            Some("gbellucci@leo"),
            false,
        ))
        .await;
        let notice = shown
            .iter()
            .find(|line| line.contains(CANONICAL_W1))
            .unwrap_or_else(|| panic!("no full-access notice: {shown:#?}"));
        assert!(!notice.contains("You host"), "{notice}");
        assert!(
            notice.ends_with(&format!(
                " {CANONICAL_W1} Public models never get this access."
            )),
            "{notice}"
        );
    }

    /// AO-9: join on a server whose Crew knows the account joins on `ready` with the claim an
    /// approved code takes, and `removed` ends the command with AO-2's sentence and its code.
    #[tokio::test]
    async fn join_on_ready_joins_as_the_account_and_a_removal_says_so() {
        let statuses = Mutex::new(vec![
            json!({"status": "ready", "workspace_name": "lab", "add_device": false}),
        ]);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            match (method, path.ends_with("/join")) {
                ("GET", true) => Ok(statuses.lock().expect("statuses").pop().expect("a status")),
                ("POST", true) => {
                    Ok(json!({"status": "joined", "workspace_name": "lab", "add_device": false}))
                }
                _ => standard(method, path, body),
            }
        };
        let (api, fake) = api_with(OutputFormat::StreamJson, handler);
        run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect("joined");
        let claims = fake
            .sent()
            .iter()
            .filter(|sent| sent.method == "POST" && sent.path.ends_with("/join"))
            .count();
        assert_eq!(claims, 1);

        let removed = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/join") {
                return Ok(
                    json!({"status": "removed", "workspace_name": "lab", "add_device": false}),
                );
            }
            standard(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Json, removed);
        let error = run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect_err("removed");
        assert_eq!(
            message(&error),
            "You were removed from lab. Ask a member to invite you again."
        );
        assert_eq!(error_code(&error).as_deref(), Some(JOIN_REMOVED));
        assert!(!fake.sent().iter().any(|sent| sent.method == "POST"));

        let ready = json!({"status": "ready", "workspace_name": "lab"});
        assert_eq!(join_lines(&ready, true), ["Joining lab…"]);
        assert_eq!(
            join_lines(&ready, false),
            ["This computer can join lab as your account on the server. Run biorouter crew join to join."]
        );
    }

    /// AO-9: rejoin gives the selected connection a new key in place, connecting first when it
    /// is down, and says which computer the workspace removed to stay within its limit. A
    /// daemon without the route is told to restart, and a refusal is the daemon's own sentence.
    #[tokio::test]
    async fn rejoin_adds_this_computer_again_and_names_the_computer_it_replaced() {
        let path = format!("/crew/connections/{CONNECTION}/rejoin");
        let down = Arc::new(AtomicBool::new(true));
        let handler = {
            let path = path.clone();
            let down = Arc::clone(&down);
            move |method: &str, sent: &str, body: Option<&Value>| -> Result<Value> {
                if sent == path {
                    if down.swap(false, Ordering::SeqCst) {
                        return Err(refuse(409, Some(NOT_CONNECTED), "The connection is down."));
                    }
                    return Ok(json!({
                        "status": {"status": "joined", "workspace_name": "lab", "add_device": false},
                        "role": "member", "admitted": "device",
                        "principal": {"username": "bob", "display_name": "Bob Lee"},
                        "evicted_device": {"fingerprint": "3F2A 9C1E 77B0 D4E1", "added_at": 1_790_200_000}
                    }));
                }
                if sent.ends_with("/connect") {
                    return Ok(json!({"status": "connected"}));
                }
                standard(method, sent, body)
            }
        };
        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(run(&api, CrewCommand::Rejoin).await.expect("rejoined"));
        // The desktop's words (`rejoinCopy`), then this terminal's command.
        assert_eq!(
            lines,
            [
                "This computer is back in lab. Chats that had Crew access through it need access again.",
                "To make room, the workspace removed your oldest computer, 3F2A 9C1E 77B0 D4E1.",
                "Give a chat access again with biorouter crew grants grant SESSION CHANNEL.",
            ]
        );
        let order: Vec<String> = fake
            .sent()
            .into_iter()
            .filter(|sent| sent.method == "POST")
            .map(|sent| sent.path)
            .collect();
        assert_eq!(
            order,
            [
                path.clone(),
                format!("/crew/connections/{CONNECTION}/connect"),
                path.clone()
            ]
        );

        let old = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/rejoin") {
                return Err(refuse(404, None, ""));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, old);
        let error = run(&api, CrewCommand::Rejoin)
            .await
            .expect_err("old daemon");
        assert_eq!(message(&error), RESTART_FOR_ACCOUNT);

        let unsupported = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/rejoin") {
                return Err(refuse(
                    409,
                    Some("crew_account_unsupported"),
                    "lab's server runs an older Crew. Ask @alice to update it.",
                ));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, unsupported);
        let error = run(&api, CrewCommand::Rejoin)
            .await
            .expect_err("older broker");
        assert_eq!(
            shown_text(&error, false),
            "lab's server runs an older Crew. Ask @alice to update it."
        );
        assert_eq!(
            failure_body(&error, "m", "req-1")["code"],
            "crew_account_unsupported"
        );
    }

    /// AO-9: the daemon's sentences for a lost or unrecognized device key name the desktop's
    /// button; the terminal says the command that does the same.
    #[test]
    fn a_lost_device_key_points_at_rejoin() {
        for (code, daemon, terminal) in [
            (
                DEVICE_KEY_MISSING,
                "This computer no longer has its key for lab. Choose Add this computer again to make a new one.",
                "This computer no longer has its key for lab. Run biorouter crew rejoin to make a new one.",
            ),
            (
                DEVICE_NOT_RECOGNIZED,
                "lab no longer recognizes this computer. Choose Add this computer again while you are still a member.",
                "lab no longer recognizes this computer. Run biorouter crew rejoin while you are still a member.",
            ),
        ] {
            let error = refuse(409, Some(code), daemon);
            assert_eq!(shown_text(&error, false), terminal);
            assert_eq!(failure_body(&error, "m", "req-1")["code"], code);
        }
        assert_eq!(
            output::rejoin_sentence("lab lost this computer."),
            "lab lost this computer. Run biorouter crew rejoin."
        );
    }

    /// The person's own computers in `lab`: this one, added at setup, and one added by signing
    /// in as the account, which is new.
    fn devices_snapshot() -> Value {
        let mut snapshot = snapshot();
        snapshot["actor"]["devices"] = json!([
            {"fingerprint": "70DC FFAF 1751 A59B", "added_at": 1_789_000_000, "added_via": "bootstrap", "this_device": true},
            {"fingerprint": "3F2A 9C1E 77B0 D4E1", "added_at": 1_790_200_000, "added_via": "account", "this_device": false}
        ]);
        snapshot
    }

    /// A daemon whose saved connection reports the account-added computer as new (AO-10), whose
    /// snapshot lists both, and which acknowledges.
    fn devices_daemon(method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        if (method, path) == ("GET", "/crew/connections") {
            let mut listed = standard(method, path, body)?;
            listed["connections"][0]["new_devices"] = json!([
                {"fingerprint": "3F2A 9C1E 77B0 D4E1", "added_via": "account", "added_at": 1_790_200_000}
            ]);
            return Ok(listed);
        }
        if path.ends_with("/devices/acknowledge") {
            return Ok(json!({}));
        }
        if body.and_then(|body| body["method"].as_str()) == Some("workspace.snapshot") {
            return Ok(devices_snapshot());
        }
        standard(method, path, body)
    }

    /// AO-10, AO-5: profile devices lists the person's computers with this one and the new one
    /// marked, and --acknowledge marks the new one seen; status names a new computer until
    /// then.
    #[tokio::test]
    async fn profile_devices_marks_this_computer_and_new_ones_and_acknowledges_them() {
        let (api, fake) = api_with(OutputFormat::Text, devices_daemon);
        let lines = said(
            run(
                &api,
                CrewCommand::Profile(ProfileCommand::Devices { acknowledge: false }),
            )
            .await
            .expect("devices"),
        );
        assert_eq!(lines[0], "Computers enrolled as you in lab:");
        assert!(
            lines[1].starts_with("  70DC FFAF 1751 A59B · added ")
                && lines[1].ends_with(" · when the workspace was created · This computer"),
            "{lines:?}"
        );
        assert!(
            lines[2].starts_with("  3F2A 9C1E 77B0 D4E1 · added ")
                && lines[2].ends_with(" · by signing in to the server · new"),
            "{lines:?}"
        );
        assert!(lines[3].starts_with("1 computer was added since you last looked. If one isn't yours, take its SSH access to the server away first"), "{lines:?}");
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.path.ends_with("/devices/acknowledge")));

        let (api, fake) = api_with(OutputFormat::Text, devices_daemon);
        let lines = said(
            run(
                &api,
                CrewCommand::Profile(ProfileCommand::Devices { acknowledge: true }),
            )
            .await
            .expect("acknowledged"),
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Marked 1 new computer as seen.")
        );
        assert!(fake.sent().iter().any(|sent| sent.method == "POST"
            && sent.path == format!("/crew/connections/{CONNECTION}/devices/acknowledge")));

        let (api, _) = api_with(OutputFormat::Text, devices_daemon);
        let shown = said(run(&api, CrewCommand::Status).await.expect("status")).join("\n");
        // C2: in the desktop notice's words (`newDevicesCopy.one`), then the command that checks.
        assert!(
            shown.contains("  New computer on your account: 3F2A 9C1E 77B0 D4E1, added "),
            "{shown}"
        );
        assert!(
            shown.contains(", 2026 by signing in to the server. Check it with biorouter crew --connection 'UCSF HPC' profile devices."),
            "{shown}"
        );

        // Live re-test: profile devices is refused while the connection is down, as every read
        // is, so on a disconnected connection the line names connect first.
        let disconnected = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            let mut answer = devices_daemon(method, path, body)?;
            if (method, path) == ("GET", "/crew/connections") {
                answer["connections"][0]["status"] = json!("disconnected");
            }
            Ok(answer)
        };
        let (api, _) = api_with(OutputFormat::Text, disconnected);
        let shown = said(run(&api, CrewCommand::Status).await.expect("status")).join("\n");
        assert!(
            shown.contains(", 2026 by signing in to the server. Connect with biorouter crew --connection 'UCSF HPC' connect, then check it with biorouter crew --connection 'UCSF HPC' profile devices."),
            "{shown}"
        );
    }

    fn revoke_device_command(fingerprint: &[&str], this_device: bool, yes: bool) -> CrewCommand {
        CrewCommand::Profile(ProfileCommand::RevokeDevice {
            fingerprint: fingerprint.iter().map(|part| (*part).to_owned()).collect(),
            this_device,
            yes,
        })
    }

    /// AO-5: a device is removed by its fingerprint, however it was spaced, or as this
    /// computer; it asks first, a fingerprint none of the person's computers has is refused
    /// before anything is sent, and removing this computer says how to add it again. A person
    /// reads "Remove" throughout, the warning and the question in the desktop's words.
    #[tokio::test]
    async fn a_person_revokes_their_own_computers() {
        let (api, fake) = api_with(OutputFormat::Text, devices_daemon);
        let lines = said(
            run(
                &api,
                revoke_device_command(&["3f2a9c1e", "77b0-d4e1"], false, true),
            )
            .await
            .expect("revoked"),
        );
        assert_eq!(
            fake.broker_call("device.revoke"),
            Some(json!({"fingerprint": "3F2A 9C1E 77B0 D4E1", "idempotency_key": "req-1"}))
        );
        assert_eq!(
            lines,
            ["Removed 3F2A 9C1E 77B0 D4E1. That computer can no longer use lab as you."]
        );

        let (api, fake) = api_with(OutputFormat::Text, devices_daemon);
        let lines = said(
            run(&api, revoke_device_command(&[], true, true))
                .await
                .expect("revoked this computer"),
        );
        assert_eq!(
            fake.broker_call("device.revoke").expect("sent")["fingerprint"],
            "70DC FFAF 1751 A59B"
        );
        assert_eq!(
            lines,
            [
                "Removed this computer. It can no longer use lab as you.",
                "Add this computer again with biorouter crew rejoin."
            ]
        );

        let (api, fake) = api_with(OutputFormat::Text, devices_daemon);
        let error = run(
            &api,
            revoke_device_command(&["3F2A 9C1E 77B0 D4E1"], false, false),
        )
        .await
        .expect_err("no terminal to ask in");
        assert!(error.downcast_ref::<NeedsTerminal>().is_some(), "{error:?}");
        assert_eq!(
            message(&error),
            "Removing a computer needs a yes. There is no terminal to ask in, so add --yes."
        );
        assert!(fake.broker_call("device.revoke").is_none());
        for (typed, said) in [
            (&["AAAA BBBB CCCC DDDD"][..], "None of your computers has the fingerprint AAAA BBBB CCCC DDDD. biorouter crew profile devices lists them."),
            (&["XYZ"][..], "A fingerprint has 16 letters and digits, like 3F2A 9C1E 77B0 D4E1. biorouter crew profile devices lists yours."),
        ] {
            let (api, fake) = api_with(OutputFormat::Text, devices_daemon);
            let error = run(&api, revoke_device_command(typed, false, true))
                .await
                .expect_err("refused");
            assert_eq!(message(&error), said);
            assert!(fake.broker_call("device.revoke").is_none());
        }
        assert_eq!(
            output::remove_device_warning(false),
            "A lost computer can still sign in as you while it has an SSH key or password for your account. First remove its key from ~/.ssh/authorized_keys on the server, or change your password. Then remove it here."
        );
        assert_eq!(
            output::remove_device_warning(true),
            "This computer stops reaching the workspace until you add it again with biorouter crew rejoin."
        );
        assert_eq!(
            output::remove_device_question("3F2A 9C1E 77B0 D4E1", false),
            "Remove 3F2A 9C1E 77B0 D4E1 from your account?"
        );
        assert_eq!(
            output::remove_device_question("70DC FFAF 1751 A59B", true),
            "Remove this computer from your account?"
        );
    }

    /// A removal daemon whose saved connection says whether its verified hello advertises the
    /// account path (`account_identity`, AO-9).
    fn removing_with(
        account_identity: Value,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let removing = removing(snapshot());
        move |method: &str, path: &str, body: Option<&Value>| {
            if (method, path) == ("GET", "/crew/connections") {
                let mut listed = standard(method, path, body)?;
                listed["connections"][0]["account_identity"] = account_identity.clone();
                return Ok(listed);
            }
            removing(method, path, body)
        }
    }

    /// AO-9: on a server whose Crew knows the account, a host's only computer is removed with
    /// the typed name alone, and --give-up-host-controls changes nothing; on an older one, or
    /// one that hasn't said, the guard stays and says that updating Crew there keeps the host
    /// controls.
    #[tokio::test]
    async fn the_removal_guard_follows_the_broker_kind() {
        for give_up in [false, true] {
            let (api, fake) = api_with(OutputFormat::Text, removing_with(json!(true)));
            let lines = said(
                run(&api, remove_connection_command(Some("UCSF HPC"), give_up))
                    .await
                    .expect("removed: the account keeps the workspace"),
            );
            assert!(deleted(&fake));
            assert_eq!(lines, ["Removed UCSF HPC from this computer."]);
        }
        assert_eq!(
            output::account_removal_notice(true, "lab", "lab", "hpc", "bob@hpc"),
            "You host lab. The host controls stay with your account on hpc: open it again from any computer that signs in as it, with biorouter crew open lab --server bob@hpc."
        );
        assert_eq!(
            output::account_removal_notice(false, "lab", "lab", "hpc", "bob@hpc"),
            "You can open lab again from any computer that signs in as your account on hpc, with biorouter crew open lab --server bob@hpc."
        );

        for account in [json!(false), Value::Null] {
            let (api, fake) = api_with(OutputFormat::Text, removing_with(account));
            let error = run(&api, remove_connection_command(Some("UCSF HPC"), false))
                .await
                .expect_err("the host's only computer on an older Crew");
            assert_eq!(
                error_code(&error).as_deref(),
                Some("crew_host_controls_would_end")
            );
            let shown = message(&error);
            assert!(shown.contains("--give-up-host-controls"), "{shown}");
            assert!(
                shown.ends_with("\nOr first update Crew on hpc with biorouter crew setup --server bob@hpc: then the host controls follow your account there, from any computer that signs in as it."),
                "{shown}"
            );
            assert!(!deleted(&fake));
        }
    }

    /// AO-12: the grants list shows a chat the person let read a workspace as them, by the
    /// saved connection's name, and `grants revoke --reads` withdraws it.
    #[tokio::test]
    async fn a_chat_reading_as_the_person_is_listed_and_withdrawn() {
        let reads_path = format!("/crew/sessions/{SESSION}/reads/{CONNECTION}");
        let handler = {
            let reads_path = reads_path.clone();
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with("/grants") {
                    return Ok(json!({"grants": [], "person_reads": [
                        {"session_id": SESSION, "connection_id": CONNECTION, "session_incarnation": 4,
                         "granted_at": 1_790_200_000, "session_name": "Counts"}
                    ]}));
                }
                if (method, path) == ("DELETE", reads_path.as_str()) {
                    return Ok(json!({}));
                }
                standard(method, path, body)
            }
        };
        let (api, _) = api_with(OutputFormat::Text, handler.clone());
        let Reply::Show(listed, options) = run(&api, CrewCommand::Grants(GrantCommand::List))
            .await
            .expect("listed")
        else {
            panic!("a listing")
        };
        assert_eq!(listed["person_reads"][0]["connection_name"], "UCSF HPC");
        let text = output::render_text(&listed, &options);
        assert!(
            text.starts_with("Chat \"Counts\" (chat 20260924_2) reads UCSF HPC as you · since "),
            "{text}"
        );
        assert!(!text.contains("No chats have Crew access."), "{text}");

        let (api, fake) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Grants(GrantCommand::Revoke {
                    session: SESSION.into(),
                    reads: true,
                }),
            )
            .await
            .expect("withdrawn"),
        );
        assert_eq!(
            lines,
            ["Chat 20260924_2 can no longer read UCSF HPC as you."]
        );
        assert!(fake
            .sent()
            .iter()
            .any(|sent| sent.method == "DELETE" && sent.path == reads_path));
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.path.ends_with("/revoke")));

        let none = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if method == "DELETE" && path.contains("/reads/") {
                return Err(refuse(404, Some("crew_not_found"), "Not found."));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, none);
        let error = run(
            &api,
            CrewCommand::Grants(GrantCommand::Revoke {
                session: SESSION.into(),
                reads: true,
            }),
        )
        .await
        .expect_err("none to withdraw");
        assert_eq!(
            message(&error),
            "Chat 20260924_2 had no permission to read UCSF HPC as you."
        );
        assert_eq!(error_code(&error).as_deref(), Some("crew_not_found"));
    }

    /// AO-12: auth --setup-job signs in only for a job that waits for it, and an older daemon
    /// is told to restart.
    #[tokio::test]
    async fn auth_for_a_setup_job_signs_in_only_when_it_waits() {
        let waiting = |state: &'static str| {
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path == format!("/crew/setup/{JOB}") {
                    return Ok(
                        json!({"job_id": JOB, "state": state, "server": {"login": "bob@hpc"}}),
                    );
                }
                standard(method, path, body)
            }
        };
        let auth = |job: &str| {
            CrewCommand::Auth(AuthArgs {
                setup_job: Some(job.into()),
            })
        };
        let (api, _) = api_with(OutputFormat::Text, waiting("running"));
        let error = run(&api, auth(JOB)).await.expect_err("not waiting");
        assert_eq!(
            message(&error),
            "This setup isn't waiting for anyone to sign in."
        );
        assert_eq!(
            error_code(&error).as_deref(),
            Some("crew_setup_not_waiting_for_sign_in")
        );
        // A job that waits goes to the sign-in terminal, which only the real daemon serves.
        let (api, _) = api_with(OutputFormat::Text, waiting("needs_sign_in"));
        let error = run(&api, auth(JOB)).await.expect_err("no stream here");
        assert_eq!(message(&error), "The test daemon serves no streams");
        let old = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.starts_with("/crew/setup/") {
                return Err(refuse(404, None, ""));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, old);
        let error = run(&api, auth(JOB)).await.expect_err("old daemon");
        assert_eq!(message(&error), RESTART_FOR_SETUP);
        let (api, fake) = api_with(OutputFormat::Text, waiting("running"));
        assert!(run(&api, auth("../x")).await.is_err());
        assert!(fake.sent().is_empty());
    }

    /// A daemon refusal with its other fields, as `daemon_client` keeps them.
    fn refuse_with(status: u16, code: &str, message: &str, fields: Value) -> anyhow::Error {
        FakeRefusal {
            status,
            code: Some(code.into()),
            broker_code: None,
            institution_refusal: None,
            connection_institution: None,
            message: message.to_owned(),
            detail: None,
            modes: None,
            fields: fields.as_object().cloned().unwrap_or_default(),
        }
        .into()
    }

    const OLDER_FOR_HOST: &str =
        "running-lab's server runs an older Crew. Update it with biorouter crew setup --server wanjun@leo.";
    const OLDER_FOR_MEMBER: &str = "shared's server runs an older Crew. Ask @alice to update it.";
    const ENROLLMENT_TOKEN: &str = "This workspace's server can't let people join with a code yet. Ask the host for an enrollment token instead.";

    /// `GET …/account` on a server whose Crew predates the account path: the daemon's
    /// `crew_account_unsupported`, for the host when `host`, else for a member.
    fn older_account(host: bool) -> anyhow::Error {
        if host {
            refuse_with(
                409,
                ACCOUNT_UNSUPPORTED,
                OLDER_FOR_HOST,
                json!({"is_host": true, "server_login": "wanjun@leo"}),
            )
        } else {
            refuse_with(
                409,
                ACCOUNT_UNSUPPORTED,
                OLDER_FOR_MEMBER,
                json!({"is_host": false, "host_username": "alice"}),
            )
        }
    }

    /// [`opening_daemon`] on a server whose Crew predates the account path: the join status is
    /// `state`, and `GET …/account` answers [`older_account`].
    fn older_opening(
        state: &'static str,
        host: bool,
    ) -> impl Fn(&str, &str, Option<&Value>) -> Result<Value> {
        let opening = opening_daemon(vec![
            json!({"status": state, "workspace_name": "running-lab", "add_device": false}),
        ]);
        move |method: &str, path: &str, body: Option<&Value>| {
            if (method, path) == ("GET", &format!("/crew/connections/{SAVED}/account")) {
                return Err(older_account(host));
            }
            opening(method, path, body)
        }
    }

    /// Findings 12 and 15: `open` and `join` against a server whose Crew predates the account
    /// path end with `crew_account_unsupported` in AO-9's words for the person's role, instead
    /// of waiting for an invitation nobody can send or pointing the host at an enrollment
    /// token. An invited person and a newcomer keep the older join.
    #[tokio::test]
    async fn an_older_crew_on_the_server_is_said_by_role_instead_of_waited_on() {
        let opened = |state: &'static str, host: bool, name: &str, from: Option<&str>| {
            let (api, fake) = api_with(OutputFormat::Text, older_opening(state, host));
            let mut args = open_args(name);
            args.host = from.map(str::to_owned);
            async move {
                let outcome = tokio::time::timeout(
                    Duration::from_secs(5),
                    open(&api, args, std::future::pending()),
                )
                .await
                .expect("open must not wait for an invitation nobody can send");
                (outcome, fake)
            }
        };
        // The host, on a server without joining by name: the update, not an enrollment token.
        let (outcome, fake) = opened("unsupported", true, "running-lab", None).await;
        let error = outcome.expect_err("older Crew");
        assert_eq!(shown_text(&error, false), OLDER_FOR_HOST);
        assert_eq!(error_code(&error).as_deref(), Some(ACCOUNT_UNSUPPORTED));
        assert!(!fake
            .sent()
            .iter()
            .any(|sent| sent.method == "POST" && sent.path.ends_with("/join")));
        // The account already has the newer Crew, which the workspace still waits to run.
        let mut listed = leo_workspaces();
        listed[1]["binary_current"] = json!(false);
        let listing = listing_daemon(listed);
        let older = older_opening("not_invited", true);
        let handler = move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path == "/crew/setup" {
                return listing(method, path, body);
            }
            older(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let mut args = open_args("running-lab");
        args.port = Some(2222);
        let error = tokio::time::timeout(
            Duration::from_secs(5),
            open(&api, args, std::future::pending()),
        )
        .await
        .expect("open must not wait")
        .expect_err("older Crew still running");
        assert_eq!(
            shown_text(&error, false),
            format!("{OLDER_FOR_HOST}\nThe Crew installed in your account there is already newer. To restart running-lab on it now, run biorouter crew setup --server wanjun@leo --port 2222 --restart-workspace running-lab; members' running agent commands stop.")
        );
        assert_eq!(error_code(&error).as_deref(), Some(ACCOUNT_UNSUPPORTED));
        // A member's new computer, where an older Crew says nobody invited it.
        let (outcome, _) = opened("not_invited", false, "shared", Some("alice")).await;
        let error = outcome.expect_err("older Crew");
        assert_eq!(shown_text(&error, false), OLDER_FOR_MEMBER);
        // An invited person still joins as before: the enrollment token is theirs to ask for.
        let (outcome, _) = opened("unsupported", false, "shared", Some("bob")).await;
        assert_eq!(
            shown_text(&outcome.expect_err("no join by name"), false),
            ENROLLMENT_TOKEN
        );

        // `join` asks too, and tells the host apart by the daemon's `is_host`.
        let joining = |host: bool| {
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                match (method, path) {
                    ("GET", path) if path.ends_with("/join") => {
                        Ok(json!({"status": "unsupported", "workspace_name": "lab"}))
                    }
                    ("GET", path) if path.ends_with("/account") => Err(older_account(host)),
                    _ => standard(method, path, body),
                }
            }
        };
        let (api, _) = api_with(OutputFormat::Text, joining(true));
        let error = run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect_err("older Crew");
        assert_eq!(shown_text(&error, false), OLDER_FOR_HOST);
        let (api, _) = api_with(OutputFormat::Text, joining(false));
        let error = run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect_err("no join by name");
        assert_eq!(shown_text(&error, false), ENROLLMENT_TOKEN);

        // The daemon's own refusal of the join status ends the command in its words.
        let refused = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if path.ends_with("/join") {
                return Err(older_account(true));
            }
            standard(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Text, refused);
        let error = run(&api, CrewCommand::Join(JoinArgs { no_wait: false }))
            .await
            .expect_err("older Crew");
        assert_eq!(shown_text(&error, false), OLDER_FOR_HOST);
    }

    /// A host job whose last status is `last`, stopped by Ctrl-C (`interrupted`) or elsewhere.
    async fn host_stopped_with(last: Value, interrupted: bool, route: bool) -> anyhow::Error {
        let (api, fake) = api_with(OutputFormat::Text, host_job_daemon(last, true));
        let mut args = host_command(Some("ucsf"), true);
        if route {
            args.port = Some(2222);
            args.proxy_jump = Some("jump@gw".into());
        }
        let error = if interrupted {
            host(&api, args, std::future::ready(Ok(()))).await
        } else {
            host(&api, args, std::future::pending()).await
        }
        .expect_err("stopped");
        assert_eq!(
            fake.sent().iter().any(|sent| sent.method == "DELETE"),
            interrupted
        );
        error
    }

    /// Finding 13: a host job stopped after its start is said like a failed one, from what it
    /// did: the steps left after the save, or `open` (with the route given) and the settings
    /// before it. Running host again would be refused as a name in use. A job stopped before
    /// anything started still says to run the same command again.
    #[tokio::test]
    async fn a_host_stopped_after_its_start_says_what_is_left_not_to_start_again() {
        let cancelled = |outcome: Value| {
            let mut status = setup_status(
                "host",
                "cancelled",
                json!({"outcome": outcome, "error": {"code": SETUP_CANCELLED, "message": "Stopped. Nothing more will be done on leo."}}),
            );
            status["server"]["login"] = json!("alice@leo");
            status
        };
        let saved = cancelled(
            json!({"connection_id": SAVED, "steps_left": ["join", "privacy", "governance", "context"]}),
        );
        for interrupted in [true, false] {
            let error = host_stopped_with(saved.clone(), interrupted, false).await;
            assert_eq!(
                shown_text(&error, true),
                "Started chen-lab on alice@leo and saved it on this computer, then setup was stopped before setting it up.\n\
                 To finish, run these in order:\n  \
                 biorouter crew --connection chen-lab join\n  \
                 biorouter crew --connection chen-lab privacy set-workspace private --institution ucsf\n  \
                 biorouter crew --connection chen-lab workspace governance open\n  \
                 biorouter crew --connection chen-lab workspace context draft --save"
            );
            assert_eq!(error_code(&error).as_deref(), Some(SETUP_CANCELLED));
        }
        let started = cancelled(json!({"host": {"kind": "found", "text": "brcrew1:abc"}}));
        let error = host_stopped_with(started, true, true).await;
        assert_eq!(
            shown_text(&error, true),
            "Started chen-lab on alice@leo, then setup was stopped before it saved it on this computer.\n\
             To finish, run these in order:\n  \
             biorouter crew open chen-lab --server alice@leo --port 2222 --proxy-jump jump@gw --agent-access full\n  \
             biorouter crew --connection chen-lab privacy set-workspace private --institution ucsf\n  \
             biorouter crew --connection chen-lab workspace governance open\n  \
             biorouter crew --connection chen-lab workspace context draft --save"
        );
        let error = host_stopped_with(cancelled(json!({})), true, false).await;
        assert_eq!(
            shown_text(&error, true),
            "Stopped setting up alice@leo. Run the same command again to finish."
        );
        let error = host_stopped_with(cancelled(json!({})), false, false).await;
        assert_eq!(
            shown_text(&error, true),
            "Setting up alice@leo was stopped before it finished. Run the same command again to finish."
        );
    }

    /// Finding 36: a daemon from before the account path refuses a request with the server
    /// target or a new choice (400 `crew_request_invalid`, its fixed sentence). Setup and doctor
    /// with nothing newer asked fall back to the pending target it always took; anything else
    /// says to restart the daemon.
    #[tokio::test]
    async fn an_older_daemon_gets_the_setup_it_reads_or_the_restart_sentence() {
        let older = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if (method, path) == ("POST", "/crew/setup") {
                let request = body.expect("body");
                if uses_newer_setup(request) {
                    return Err(refuse(
                        400,
                        Some("crew_request_invalid"),
                        SETUP_REQUEST_SHAPE,
                    ));
                }
            }
            listing_daemon(json!([]))(method, path, body)
        };
        let (api, fake) = api_with(OutputFormat::Json, older);
        let mut args = setup_command(Some("wanjun@leo"), false);
        args.replace_existing = true;
        setup(&api, args, std::future::pending())
            .await
            .expect("set up as before");
        let requests = setup_requests(&fake);
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[1],
            json!({"target": {"kind": "pending", "preparation_id": PREPARATION, "ssh_target": "wanjun@leo"},
                   "intent": "install", "replace_existing": true})
        );
        let (api, fake) = api_with(OutputFormat::Json, older);
        run(
            &api,
            CrewCommand::Doctor(ServerArgs {
                server: Some("wanjun@leo".into()),
                port: Some(2222),
                identity_file: None,
                proxy_jump: None,
            }),
        )
        .await
        .expect("checked as before");
        assert_eq!(setup_requests(&fake)[1]["target"]["kind"], "pending");
        assert_eq!(setup_requests(&fake)[1]["target"]["port"], 2222);

        let (api, _) = api_with(OutputFormat::Json, older);
        let mut args = setup_command(Some("wanjun@leo"), false);
        args.keep_older = true;
        let error = setup(&api, args, std::future::pending())
            .await
            .expect_err("a choice it can't read");
        assert_eq!(shown_text(&error, false), RESTART_FOR_SETUP);
        let (api, fake) = api_with(OutputFormat::Json, older);
        let error = host(
            &api,
            host_command(Some("ucsf"), true),
            std::future::pending(),
        )
        .await
        .expect_err("host needs the account path");
        assert_eq!(shown_text(&error, false), RESTART_FOR_SETUP);
        assert_eq!(setup_requests(&fake).len(), 1);
        // A current daemon's other refusals keep their own words.
        let invalid = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if (method, path) == ("POST", "/crew/setup") {
                return Err(refuse(
                    400,
                    Some("crew_request_invalid"),
                    "Name each workspace to restart by its ID.",
                ));
            }
            listing_daemon(json!([]))(method, path, body)
        };
        let (api, _) = api_with(OutputFormat::Json, invalid);
        let error = setup(
            &api,
            setup_command(Some("wanjun@leo"), false),
            std::future::pending(),
        )
        .await
        .expect_err("refused");
        assert_eq!(
            shown_text(&error, false),
            "Name each workspace to restart by its ID."
        );
    }

    /// Finding 39: the commands suggested for a name in use, or a stopped workspace, repeat
    /// the port, jump route and key file the person gave.
    #[tokio::test]
    async fn suggested_commands_keep_the_route_given() {
        let in_use = |message: &str| {
            setup_status(
                "host",
                "failed",
                json!({"error": {"code": HOST_NAME_IN_USE, "message": message}}),
            )
        };
        let routed = || {
            let mut args = host_command(Some("ucsf"), true);
            args.port = Some(2222);
            args.proxy_jump = Some("jump@gw".into());
            args
        };
        let (api, _) = api_with(
            OutputFormat::Text,
            setup_daemon(vec![in_use(
                "You already host chen-lab on leo. Open it on this computer instead.",
            )]),
        );
        let error = host(&api, routed(), std::future::pending())
            .await
            .expect_err("in use");
        assert_eq!(
            shown_text(&error, false),
            "You already host chen-lab on leo. Open it on this computer instead.\nRun biorouter crew open chen-lab --server alice@leo --port 2222 --proxy-jump jump@gw."
        );
        let (api, _) = api_with(
            OutputFormat::Text,
            setup_daemon(vec![in_use("You already host chen-lab on leo. It is stopped: start it with biorouter crew setup --server alice@leo --start chen-lab, then open it.")]),
        );
        let error = host(&api, routed(), std::future::pending())
            .await
            .expect_err("in use, stopped");
        assert_eq!(
            shown_text(&error, false),
            "You already host chen-lab on leo. It is stopped: start it with biorouter crew setup --server alice@leo --port 2222 --proxy-jump jump@gw --start chen-lab, then open it."
        );
        // open's own sentence for a stopped workspace it found.
        let (api, _) = api_with(OutputFormat::Json, opening_daemon(vec![Value::Null]));
        let mut args = open_args("baranzini-lab");
        args.port = Some(2222);
        let error = open(&api, args, std::future::pending())
            .await
            .expect_err("stopped");
        assert_eq!(
            message(&error),
            "baranzini-lab is stopped. Start it with biorouter crew setup --server wanjun@leo --port 2222 --start baranzini-lab, then open it."
        );
    }

    /// L1: inviting on a server whose Crew knows the account says the person joins when they
    /// open the workspace, with no code; an older Crew still sends the host a code.
    #[test]
    fn an_invitation_says_how_the_person_gets_in() {
        let result = json!({"username": "bob", "add_device": false});
        assert_eq!(
            invite_lines(&result, "bob", None, true)
                .last()
                .map(String::as_str),
            Some("@bob joins as soon as they open the workspace. There is no code to approve.")
        );
        assert_eq!(
            invite_lines(&result, "bob", None, false).last().map(String::as_str),
            Some("When @bob sends you a code, let them in with: biorouter crew enroll approve @bob CODE")
        );
    }

    /// L1, end to end: the connection says its server's Crew knows the account.
    #[tokio::test]
    async fn the_host_invites_on_an_account_server_without_a_code_line() {
        let handler = |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
            if (method, path) == ("GET", "/crew/connections") {
                let mut listed = standard(method, path, body)?;
                listed["connections"][0]["account_identity"] = json!(true);
                return Ok(listed);
            }
            if path.contains("/invitation?") {
                return Ok(
                    json!({"message": "Join lab on Crew.\nbrcrew1:abc", "line": "brcrew1:abc"}),
                );
            }
            match body.and_then(|body| body["method"].as_str()) {
                Some("enrollment.invite") => Ok(json!({"username": "bob", "add_device": false})),
                _ => standard(method, path, body),
            }
        };
        let (api, _) = api_with(OutputFormat::Text, handler);
        let lines = said(
            run(
                &api,
                CrewCommand::Enroll(EnrollmentCommand::Invite(EnrollInviteArgs {
                    username: Some("@bob".into()),
                    add_device: false,
                    uid: None,
                    public_key: None,
                    existing_principal: None,
                })),
            )
            .await
            .expect("invited"),
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("@bob joins as soon as they open the workspace. There is no code to approve.")
        );
        assert!(!lines.iter().any(|line| line.contains("enroll approve")));
    }

    /// `profile devices --acknowledge` sends the route exactly the fingerprints it showed
    /// (finding 37): the route refuses an empty body, and a device added after the list was
    /// read stays new.
    #[tokio::test]
    async fn acknowledging_sends_the_fingerprints_shown() {
        let (api, fake) = api_with(OutputFormat::Text, devices_daemon);
        run(
            &api,
            CrewCommand::Profile(ProfileCommand::Devices { acknowledge: true }),
        )
        .await
        .expect("acknowledged");
        let body = fake
            .sent()
            .into_iter()
            .find(|sent| sent.path.ends_with("/devices/acknowledge"))
            .and_then(|sent| sent.body)
            .expect("acknowledged");
        assert_eq!(body, json!({"fingerprints": ["3F2A 9C1E 77B0 D4E1"]}));
        assert_eq!(
            shown_fingerprints(&json!([
                {"fingerprint": "AA"}, {"fingerprint": "AA"}, {"fingerprint": " "}, {}, {"fingerprint": "BB"}
            ])),
            ["AA", "BB"]
        );
    }

    /// `--restart-workspace NAME` restarts the one running workspace the account hosts under
    /// that name, by its ID from the listing, and `--restart` still means all of them. A name
    /// it hosts none of, more than one of, or one that is stopped, is refused before anything
    /// changes.
    #[tokio::test]
    async fn setup_restarts_a_workspace_by_name() {
        let leo = || {
            let mut args = setup_command(Some("wanjun@leo"), false);
            args.target.port = Some(2222);
            args
        };
        let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
        let mut args = leo();
        args.restart_workspace = vec!["Running-Lab".into()];
        args.no_restart = true;
        setup(&api, args, std::future::pending())
            .await
            .expect("set up");
        let server = json!({"kind": "server", "ssh_target": "wanjun@leo", "port": 2222});
        assert_eq!(
            setup_requests(&fake),
            [
                json!({"target": server, "intent": "check"}),
                json!({"target": server, "intent": "install", "restart_workspaces": false,
                       "restart_workspace_ids": [RUNNING_ID]}),
            ]
        );
        for (name, said) in [
            ("missing-lab", "You don't host a workspace named missing-lab on wanjun@leo."),
            ("twin", "You host 2 workspaces named twin on wanjun@leo, so Biorouter can't tell which one to restart."),
            ("baranzini-lab", "baranzini-lab is stopped on wanjun@leo, so there is nothing to restart. Start it with biorouter crew setup --server wanjun@leo --port 2222 --start baranzini-lab."),
        ] {
            let (api, fake) = api_with(OutputFormat::Json, listing_daemon(leo_workspaces()));
            let mut args = leo();
            args.restart_workspace = vec![name.into()];
            let error = setup(&api, args, std::future::pending())
                .await
                .expect_err("not restarted");
            assert_eq!(message(&error), said);
            assert_eq!(setup_requests(&fake).len(), 1, "only the check ran");
        }
    }

    /// Two rows with one workspace ID are two rows when their host or key differs, and one row
    /// when all three agree; a workspace kept in more than one folder is refused in the
    /// server's own words.
    #[tokio::test]
    async fn listed_rows_are_told_apart_by_id_host_and_key() {
        let entry = |host: &str, uid: u32, key: &str| {
            json!({"workspace_id": RUNNING_ID, "name": "lab", "role": "member", "host_username": host,
                   "host_uid": uid, "workspace_key_fingerprint": key, "state": "running",
                   "this_computer": "not_saved", "invitation": "brcrew1:lab"})
        };
        let (api, _) = api_with(
            OutputFormat::Json,
            listing_daemon(json!([
                entry("alice", 1001, "K1"),
                entry("bob", 1002, "K1")
            ])),
        );
        let error = open(&api, open_args("lab"), std::future::pending())
            .await
            .expect_err("two hosts");
        assert_eq!(
            message(&error),
            "More than one host on wanjun@leo has a workspace named lab: @alice, @bob. Choose one with --host USERNAME."
        );
        let (api, fake) = api_with(
            OutputFormat::Json,
            listing_daemon(json!([
                entry("alice", 1001, "K1"),
                entry("alice", 1001, "K1")
            ])),
        );
        // One row listed twice: it is chosen, and the save is the next step.
        let error = open(&api, open_args("lab"), std::future::pending())
            .await
            .expect_err("the test daemon saves nothing");
        assert!(!message(&error).contains("more than one"), "{error:#}");
        assert!(fake
            .sent()
            .iter()
            .any(|sent| sent.path == "/crew/connections/from-invitation"));

        let conflict = "identity_conflict: Workspace 11111111-0000-4000-8000-000000000002 is kept in more than one folder of ~/.local/share/biorouter-crew (lab, lab-2). Move every copy out of that folder, keeping the workspace's own, then try again.";
        let mut hosted = entry("wanjun", 1020, "K1");
        hosted["role"] = json!("host");
        hosted["state"] = json!("unknown");
        hosted["error"] = json!(conflict);
        let listed = json!({"workspaces": [hosted.clone(), hosted]});
        let said = conflict.trim_start_matches("identity_conflict: ");
        assert_eq!(
            output::workspace_to_start(&listed, "lab", "leo"),
            Err(said.to_owned())
        );
        assert_eq!(
            output::workspace_to_restart(&listed, "lab", "leo", ""),
            Err(said.to_owned())
        );
        assert_eq!(
            output::workspace_to_open(&listed, "lab", None, "leo", "").map(|_| ()),
            Err(said.to_owned())
        );
    }

    /// Finding 20: a host whose renamed account collides with a member's name is told what
    /// only they can do, not to ask their host; a member keeps the daemon's sentence.
    #[tokio::test]
    async fn a_host_whose_rename_collides_is_told_what_to_do() {
        let daemon_sentence = "Another member of this workspace already has your username. Ask your host to remove the old account first.";
        let renamed = |role: &'static str| {
            move |method: &str, path: &str, body: Option<&Value>| -> Result<Value> {
                if path.ends_with("/rejoin") {
                    return Err(refuse(409, Some(JOIN_IDENTITY_CONFLICT), daemon_sentence));
                }
                if path.ends_with("/account") {
                    return Ok(
                        json!({"role": role, "workspace_name": "lab", "username": "alice", "expired": false}),
                    );
                }
                standard(method, path, body)
            }
        };
        let (api, _) = api_with(OutputFormat::Text, renamed("host"));
        let error = run(&api, CrewCommand::Rejoin).await.expect_err("conflict");
        assert_eq!(
            shown_text(&error, false),
            "Crew can't follow your account's new name, because another member already uses it in lab. Rename the account back to @alice on the server and remove that member from lab before renaming it again."
        );
        assert_eq!(error_code(&error).as_deref(), Some(JOIN_IDENTITY_CONFLICT));
        let (api, _) = api_with(OutputFormat::Text, renamed("member"));
        let error = run(&api, CrewCommand::Rejoin).await.expect_err("conflict");
        assert_eq!(shown_text(&error, false), daemon_sentence);
    }

    /// AO-9: a watch that stops because this computer lost its key, or the workspace no longer
    /// recognizes it, says how to add it again.
    #[tokio::test]
    async fn a_watch_stopped_by_a_lost_key_points_at_rejoin() {
        let (api, _) = api_with(OutputFormat::Text, standard);
        for (code, error) in [
            (
                DEVICE_KEY_MISSING,
                "This computer no longer has its key for this workspace",
            ),
            (
                DEVICE_NOT_RECOGNIZED,
                "This workspace no longer recognizes this computer",
            ),
        ] {
            let state = std::sync::Mutex::new(WatchState::default());
            let stopped = match watch_event(
                &api,
                &state,
                "#methods",
                ObserveEvent::Error {
                    code: code.into(),
                    error: error.into(),
                    clear: true,
                },
            )
            .await
            {
                Ok(_) => panic!("an error frame ends the watch"),
                Err(stopped) => stopped,
            };
            assert_eq!(
                error_text(&stopped),
                format!("Stopped watching #methods: {error}. Run biorouter crew rejoin.")
            );
            assert_eq!(failure_body(&stopped, "m", "req-1")["code"], code);
        }
    }
}
