pub(crate) mod a2ui;
mod builder;
mod completion;
pub(crate) mod elicitation;
mod executed_calls;
mod export;
mod input;
#[cfg(feature = "dictation")]
pub(crate) use input::{dictation_key, get_newline_key};
pub mod markdown;
pub mod output;
pub mod privacy;
mod prompt;
mod shell_output_order;
mod stream_coalesce;
mod task_execution_display;
mod thinking;
mod tui;

use crate::session::task_execution_display::{
    format_task_execution_notification, TASK_EXECUTION_NOTIFICATION_TYPE,
};
use biorouter::conversation::Conversation;

/// The knowledge service the `/workflow` capture reads its selection from.
///
/// A machine with no knowledge store yet is not an error for this purpose — the
/// capture simply has nothing to record — so the caller downgrades a failure to
/// a warning rather than losing the generated workflow over it.
fn knowledge_service_for_enrichment(
) -> anyhow::Result<biorouter_mcp::knowledge::service::KnowledgeService> {
    biorouter_mcp::knowledge::service::KnowledgeService::new_default()
}

/// How a `/workflow` capture ended. The person has already been told; this is
/// what the tests read.
#[derive(Debug, PartialEq, Eq)]
enum WorkflowCapture {
    /// A Crew grant restricts this chat: nothing was generated, shown or saved.
    Refused,
    /// Generation or the save failed, and the reason has been printed.
    NotSaved,
    /// Written to this path.
    Saved(PathBuf),
}

use std::io::{IsTerminal, Write};
use std::str::FromStr;
use tokio::signal::ctrl_c;
use tokio_util::task::AbortOnDropHandle;

pub use self::export::message_to_markdown;
pub(crate) use self::export::transcript_markdown;
use crate::commands::run_report::{
    missing_required_files, DeliverablesMissing, RunReport, StoreIncomplete,
};
use biorouter::agents::turn_abort::{exit as abort_exit, TurnAbortCode, TurnFailed};
use biorouter::agents::AgentEvent;
use biorouter::permission::permission_confirmation::PrincipalType;
use biorouter::permission::Permission;
use biorouter::permission::PermissionConfirmation;
use biorouter::providers::base::Provider;
use biorouter::security::computer_use::ComputerUseGrant;
use biorouter::utils::safe_truncate;
pub use builder::{build_session, unconfigured_precondition, SessionBuilderConfig, StartDecisions};
pub(crate) use builder::{model_for_run, owned_model};
use console::Color;

use anyhow::Result;
use biorouter::agents::extension::{Envs, ExtensionConfig, PLATFORM_EXTENSIONS};
use biorouter::agents::types::RetryConfig;
use biorouter::agents::{Agent, SessionConfig, COMPACT_TRIGGERS};
use biorouter::config::{BioRouterMode, Config};
use completion::BioRouterCompleter;
use input::InputResult;
use rmcp::model::ServerNotification;
use rmcp::model::{ErrorCode, ErrorData};

use biorouter::config::paths::Paths;
use biorouter::conversation::message::{ActionRequiredData, Message, MessageContent};
use rustyline::EditMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio;
use tokio_util::sync::CancellationToken;
use tracing::warn;

/// Is this assistant message Gate B's turn refusal?
///
/// Keyed on [`biorouter::privacy::refusal::TURN_REFUSAL_MARKER`] — the constant
/// that exists precisely so independent readers can tell a refusal from a
/// completed turn — rather than on a phrase retyped here, which would go quietly
/// false the first time the wording moved.
pub(crate) fn is_privacy_turn_refusal(message: &Message) -> bool {
    message
        .as_concat_text()
        .contains(biorouter::privacy::refusal::TURN_REFUSAL_MARKER)
}

/// Build the `biorouter://diverge` deeplink the CLI hands to the desktop app to
/// open a diverged session in a fresh window. The session id and working dir
/// are URL-encoded so paths with spaces/special characters survive the round
/// trip. Kept as a free function so it can be unit-tested without a session.
pub(crate) fn build_diverge_deeplink(session_id: &str, working_dir: &std::path::Path) -> String {
    let encoded_id = urlencoding::encode(session_id);
    let working_dir_lossy = working_dir.to_string_lossy();
    let encoded_dir = urlencoding::encode(&working_dir_lossy);
    format!("biorouter://diverge?session_id={encoded_id}&dir={encoded_dir}")
}

/// Result of a `/diverge`: the new branched session, the deeplink used to open
/// it, and whether opening the desktop window failed (the branch is persisted
/// regardless).
pub(crate) struct DivergeOutcome {
    pub new_session_id: String,
    pub url: String,
    pub open_error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
struct JsonOutput {
    messages: Vec<Message>,
    metadata: JsonMetadata,
}

#[derive(Serialize, Deserialize, Debug)]
struct JsonMetadata {
    total_tokens: Option<i32>,
    /// `"completed"` or `"failed"`. Derived from [`CliSession::last_abort`], not
    /// hardcoded — a turn that never ran must not report success.
    status: String,
    /// The abort code, when `status == "failed"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// #535 / #540 / #549: how the run ended, beyond `status`.
    #[serde(flatten)]
    report: RunReport,
}

#[derive(Serialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StreamEvent {
    Message {
        message: Message,
    },
    Notification {
        extension_id: String,
        #[serde(flatten)]
        data: NotificationData,
    },
    ModelChange {
        model: String,
        mode: String,
    },
    Error {
        error: String,
    },
    /// The turn ended without doing its work. Emitted *before* `Complete`, so a
    /// stream-json consumer that only watches for `complete` still terminates,
    /// but one that checks for failure can see it.
    Aborted {
        code: String,
        error: String,
    },
    Complete {
        total_tokens: Option<i32>,
        /// #535 / #540 / #549: how the run ended, as in the `json` document's
        /// metadata.
        #[serde(flatten)]
        report: RunReport,
    },
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "snake_case")]
enum NotificationData {
    Log {
        message: String,
    },
    Progress {
        progress: f64,
        total: Option<f64>,
        message: Option<String>,
    },
}

pub enum RunMode {
    Normal,
    Plan,
}

struct HistoryManager {
    history_file: PathBuf,
    old_history_file: PathBuf,
}

impl HistoryManager {
    fn new() -> Self {
        Self {
            history_file: Paths::state_dir().join("history.txt"),
            old_history_file: Paths::config_dir().join("history.txt"),
        }
    }

    fn load(
        &self,
        editor: &mut rustyline::Editor<BioRouterCompleter, rustyline::history::DefaultHistory>,
    ) {
        if let Some(parent) = self.history_file.parent() {
            if !parent.exists() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    eprintln!("Warning: Failed to create history directory: {}", e);
                }
            }
        }

        let history_files = [&self.history_file, &self.old_history_file];
        if let Some(file) = history_files.iter().find(|f| f.exists()) {
            if let Err(err) = editor.load_history(file) {
                eprintln!("Warning: Failed to load command history: {}", err);
            }
        }
    }

    fn save(
        &self,
        editor: &mut rustyline::Editor<BioRouterCompleter, rustyline::history::DefaultHistory>,
    ) {
        if let Err(err) = editor.save_history(&self.history_file) {
            eprintln!("Warning: Failed to save command history: {}", err);
        } else if self.old_history_file.exists() {
            if let Err(err) = std::fs::remove_file(&self.old_history_file) {
                eprintln!("Warning: Failed to remove old history file: {}", err);
            }
        }
    }
}

pub struct CliSession {
    agent: Arc<Agent>,
    messages: Conversation,
    session_id: String,
    completion_cache: Arc<std::sync::RwLock<CompletionCache>>,
    debug: bool,
    run_mode: RunMode,
    scheduled_job_id: Option<String>, // ID of the scheduled job that triggered this session
    max_turns: Option<u32>,
    edit_mode: Option<EditMode>,
    retry_config: Option<RetryConfig>,
    output_format: String,
    /// Set when the last turn ended without doing its work (a provider failure, a
    /// tool loop, a worker timeout). Drives the process exit code and the
    /// `status` field in `--output-format json`, both of which used to claim
    /// success no matter what happened.
    last_abort: Option<TurnAbortCode>,
    /// The words of an answer whose question ended before they arrived, sent as the person's next
    /// message.
    late_answer: Option<String>,
    /// #31: the private per-run session store backing a `--no-session` run.
    /// Held only so the temp directory outlives the session; dropped (and the
    /// store deleted, best-effort) with the session.
    ephemeral_store_dir: Option<tempfile::TempDir>,
    /// #31: the final session row, captured just before the private
    /// `--no-session` store is closed. `headless()`/`interactive()` tear the
    /// store down before `cli.rs` logs session completion, and that logging
    /// queries the (by then closed) store — without this snapshot every
    /// `--no-session` run reported zero tokens and zero messages.
    final_session_snapshot: Option<biorouter::session::Session>,
    /// #540: when the current turn began, for the final output's `wall_s`.
    turn_started: Option<Instant>,
    /// #540: the person cancelled the current turn, so its stop reason is
    /// `cancelled` whatever the loop recorded.
    turn_cancelled: bool,
    /// #535: the files this headless run must leave behind
    /// ([`Self::require_files`]), and the directory relative ones resolve
    /// against. `None` for every other session.
    required_files: Option<(Vec<String>, PathBuf)>,
    /// #535 / #540 / #549: what the last turn's final output reported. Behind a
    /// lock because that output is written while the reply stream still
    /// borrows the session.
    last_report: std::sync::Mutex<Option<RunReport>>,
    /// #549: set for a headless run only ([`Self::defer_store_writes_when_full`]),
    /// so its chat outlives a session store that runs out of space.
    store_deferral: Option<biorouter::session::DeferredWritesGuard>,
}

#[cfg(feature = "dictation")]
struct SessionReviewPrompter;

#[cfg(feature = "dictation")]
impl crate::commands::dictionary::Prompter for SessionReviewPrompter {
    fn confirm(&mut self, question: &str) -> std::io::Result<bool> {
        cliclack::confirm(question).initial_value(false).interact()
    }
    fn phrase(&mut self, prompt: &str) -> std::io::Result<String> {
        cliclack::input(prompt).required(false).interact()
    }
    fn choose(&mut self, question: &str, options: &[String]) -> std::io::Result<Option<usize>> {
        let mut select = cliclack::select(question);
        for (index, option) in options.iter().enumerate() {
            select = select.item(Some(index), option, "");
        }
        select.item(None, "Cancel", "").interact()
    }
    fn multiselect(&mut self, question: &str, items: &[String]) -> std::io::Result<Vec<usize>> {
        let mut select = cliclack::multiselect(question).required(false);
        for (index, item) in items.iter().enumerate() {
            select = select.item(index, item, "");
        }
        select.interact()
    }
}

/// Read one line in the classic REPL, opening it with the text a recording left
/// (`initial`, split at the cursor), which is then spent. Returns the input and that
/// opening line joined, which the dictated spans are mapped from.
#[cfg(feature = "dictation")]
fn read_seeded_input(
    editor: &mut rustyline::Editor<BioRouterCompleter, rustyline::history::DefaultHistory>,
    initial: &mut Option<(String, String)>,
) -> Result<(InputResult, Option<String>)> {
    let seeded_line = initial
        .as_ref()
        .map(|(left, right)| format!("{left}{right}"));
    let input = input::get_input_with_initial(
        editor,
        initial
            .as_ref()
            .map(|(left, right)| (left.as_str(), right.as_str())),
    )?;
    *initial = None;
    Ok((input, seeded_line))
}

/// What the classic REPL learns from once an input is dispatched: for a message, the
/// dictated spans (mapped onto the text as sent) and that text. Any other input
/// forgets the spans.
#[cfg(feature = "dictation")]
fn take_correction(
    input: &InputResult,
    seeded_line: Option<&str>,
    pending_spans: &mut Vec<crate::dictation::frontend::DictatedSpan>,
) -> Option<(Vec<crate::dictation::frontend::DictatedSpan>, String)> {
    match input {
        InputResult::Message(content) if !content.starts_with('/') => {
            if let Some(seed) = seeded_line {
                crate::dictation::frontend::map_replacement(pending_spans, seed, content);
            }
            Some((std::mem::take(pending_spans), content.clone()))
        }
        _ => {
            pending_spans.clear();
            None
        }
    }
}

/// A backend slash command (`/effort deep`) yields the person's own prompt back ahead of
/// its answer, carrying the id the store gave the row. The REPL printed that line as it was
/// typed and pushed the prompt before the turn, so the copy is the same message: it takes
/// the place of the copy pushed without an id, and is not printed a second time. True when
/// `message` was that echo.
fn adopt_prompt_echo(messages: &mut Conversation, message: &Message) -> bool {
    let text_only = !message.content.is_empty()
        && message
            .content
            .iter()
            .all(|content| matches!(content, MessageContent::Text(_)));
    let echoes = message.role == rmcp::model::Role::User
        && text_only
        && messages.last().is_some_and(|last| {
            last.role == rmcp::model::Role::User
                && last.id.is_none()
                && last.as_concat_text() == message.as_concat_text()
        });
    if echoes {
        messages.pop();
        messages.push(message.clone());
    }
    echoes
}

/// `/dictate status` in the classic REPL.
#[cfg(feature = "dictation")]
fn print_dictation_status(dictation_state: &crate::dictation::frontend::FrontendSession) {
    println!(
        "{}",
        if dictation_state.paused() {
            crate::dictation::messages::MSG_PAUSED
        } else {
            "Dictation is ready."
        }
    );
}

/// `/dictate install [MODEL]` in the classic REPL. The install asks before it
/// downloads; a failure is printed and the chat goes on.
#[cfg(feature = "dictation")]
async fn install_speech_model_in_session(model: Option<String>) {
    if let Err(error) =
        crate::commands::dictation::handle_install(crate::commands::dictation::InstallArgs {
            model,
            from: None,
            system: false,
            yes: false,
        })
        .await
    {
        eprintln!("{error}");
    }
}

#[cfg(feature = "dictation")]
pub(crate) fn review_dictionary_in_session() {
    use crate::commands::dictionary::{Action, Streams};
    let facts = crate::commands::dictionary::session_facts();
    let (mut stdin, mut stdout, mut stderr) =
        (std::io::stdin(), std::io::stdout(), std::io::stderr());
    let mut io = Streams {
        out: &mut stdout,
        err: &mut stderr,
        input: &mut stdin,
    };
    if let Err(failure) = crate::commands::dictionary::run(
        Action::Review,
        &facts,
        &biorouter::security::dictionary_store::open_store(),
        &mut SessionReviewPrompter,
        &mut io,
    ) {
        eprintln!("{}", failure.message);
    }
}

// Cache structure for completion data
struct CompletionCache {
    extensions: Vec<completion::ExtensionReference>,
    last_updated: Instant,
}

impl CompletionCache {
    fn new() -> Self {
        Self {
            extensions: Vec::new(),
            last_updated: Instant::now(),
        }
    }
}

pub enum PlannerResponseType {
    Plan,
    ClarifyingQuestions,
}

/// Decide if the planner's reponse is a plan or a clarifying question
///
/// This function is called after the planner has generated a response
/// to the user's message. The response is either a plan or a clarifying
/// question.
pub async fn classify_planner_response(
    message_text: String,
    provider: Arc<dyn Provider>,
) -> Result<PlannerResponseType> {
    let prompt = format!("The text below is the output from an AI model which can either provide a plan or list of clarifying questions. Based on the text below, decide if the output is a \"plan\" or \"clarifying questions\".\n---\n{message_text}");

    // Generate the description
    let message = Message::user().with_text(&prompt);
    let (result, _usage) = provider
        .complete(
            "Reply only with the classification label: \"plan\" or \"clarifying questions\"",
            &[message],
            &[],
        )
        .await?;

    let predicted = result.as_concat_text();
    if predicted.to_lowercase().contains("plan") {
        Ok(PlannerResponseType::Plan)
    } else {
        Ok(PlannerResponseType::ClarifyingQuestions)
    }
}

impl CliSession {
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        agent: Agent,
        session_id: String,
        debug: bool,
        scheduled_job_id: Option<String>,
        max_turns: Option<u32>,
        edit_mode: Option<EditMode>,
        retry_config: Option<RetryConfig>,
        output_format: String,
    ) -> Self {
        let messages = agent
            .config
            .session_manager
            .get_session(&session_id, true)
            .await
            .map(|session| session.conversation.unwrap_or_default())
            .unwrap();

        CliSession {
            agent: Arc::new(agent),
            messages,
            session_id,
            completion_cache: Arc::new(std::sync::RwLock::new(CompletionCache::new())),
            debug,
            run_mode: RunMode::Normal,
            scheduled_job_id,
            max_turns,
            edit_mode,
            retry_config,
            output_format,
            last_abort: None,
            late_answer: None,
            ephemeral_store_dir: None,
            final_session_snapshot: None,
            turn_started: None,
            turn_cancelled: false,
            required_files: None,
            last_report: std::sync::Mutex::new(None),
            store_deferral: None,
        }
    }

    /// #549: let this headless run go on when its session store runs out of
    /// space, holding the rows it cannot save in memory and saving them, in
    /// order, if space comes back. Never called for an interactive session.
    pub fn defer_store_writes_when_full(&mut self) {
        self.store_deferral = Some(
            self.agent
                .config
                .session_manager
                .defer_writes_when_full(&self.session_id),
        );
    }

    /// #549: the one stderr line, the first time the store is seen full.
    fn warn_if_store_degraded(&self) {
        if self
            .store_deferral
            .as_ref()
            .is_some_and(|deferral| deferral.take_warning())
        {
            eprintln!("{}", crate::commands::run_report::store_degraded_warning());
        }
    }

    /// #535: give this headless run its required files. The agent is kept
    /// working while any of `paths` is missing, empty or not a regular file (a
    /// done gate for this session alone, `Agent::set_session_done_gate`), and a
    /// run that still ends without one exits 4 with the files named
    /// ([`crate::commands::run_report`]). Relative paths resolve against the
    /// session's working directory, as the gate resolves them; when that cannot
    /// be read the run is refused before it starts.
    pub async fn require_files(&mut self, paths: Vec<String>) -> Result<()> {
        use anyhow::Context as _;
        let mut unique: Vec<String> = Vec::with_capacity(paths.len());
        for path in paths {
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        if unique.is_empty() {
            return Ok(());
        }
        let working_dir = self
            .agent
            .config
            .session_manager
            .get_session(&self.session_id, false)
            .await
            .context("--require-file needs the session's working directory")?
            .working_dir;
        self.agent.set_session_done_gate(
            &self.session_id,
            Some(biorouter::agents::done_gate::DoneGateConfig::required_files(&unique)),
        );
        self.required_files = Some((unique, working_dir));
        Ok(())
    }

    fn lock_report(&self) -> std::sync::MutexGuard<'_, Option<RunReport>> {
        self.last_report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What the final output reports about how the turn ended (#540), and
    /// which required files are missing (#535), checked now, once, on every
    /// way out of the turn.
    async fn run_report(&self) -> RunReport {
        let stop = self.agent.last_turn_stop();
        let stop_reason = if self.last_abort.is_some() {
            "aborted"
        } else if self.turn_cancelled {
            "cancelled"
        } else {
            stop.map_or("end_turn", |stop| stop.reason.as_str())
        };
        let missing_files = match &self.required_files {
            Some((paths, dir)) => Some(missing_required_files(paths, dir).await),
            None => None,
        };
        // #549: one last attempt to save what the store could not hold.
        let (store_degraded, unsaved_rows) = match &self.store_deferral {
            Some(deferral) => {
                if let Err(error) = deferral.flush(&self.agent.config.session_manager).await {
                    eprintln!(
                        "Warning: the session store could not save this run's held rows: {error:#}"
                    );
                }
                self.warn_if_store_degraded();
                let status = deferral.status();
                if status.degraded {
                    (Some(true), Some(status.unsaved_rows as u64))
                } else {
                    (None, None)
                }
            }
            None => (None, None),
        };
        RunReport {
            stop_reason: Some(stop_reason.to_string()),
            actions: Some(stop.map_or(0, |stop| stop.actions)),
            tool_calls: Some(stop.map_or(0, |stop| stop.tool_calls)),
            wall_s: self
                .turn_started
                .map(|started| (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0),
            missing_files,
            store_degraded,
            unsaved_rows,
        }
    }

    /// #31: adopt the private `--no-session` store's temp directory so it
    /// lives exactly as long as this session.
    pub fn hold_ephemeral_store_dir(&mut self, dir: tempfile::TempDir) {
        self.ephemeral_store_dir = Some(dir);
    }

    /// #31: close the private `--no-session` store at the natural end of a
    /// run — SQLite pool first (releasing the WAL/-shm handles), then the
    /// temp directory. Without the pool close, the deletion only works where
    /// unlinking open files is allowed (Unix); on Windows it fails and the
    /// directory leaks. The `Drop` of the held `TempDir` remains the
    /// best-effort fallback for abnormal exits, but it cannot close the pool
    /// first, so it keeps that platform caveat.
    ///
    /// The final session row is snapshotted BEFORE the pool closes: the
    /// caller in `cli.rs` logs completion telemetry (tokens, message count)
    /// *after* this teardown via [`Self::get_session`], which falls back to
    /// the snapshot once the store is gone — every `--no-session` run used
    /// to log zeros here.
    async fn close_ephemeral_store(&mut self) {
        if let Some(dir) = self.ephemeral_store_dir.take() {
            self.final_session_snapshot = self
                .agent
                .config
                .session_manager
                .get_session(&self.session_id, false)
                .await
                .ok();
            self.agent.config.session_manager.close().await;
            // Retry transient OS sharing failures after all SQLite connections
            // are drained; TempDir's one-shot removal can still fail on Windows.
            builder::close_ephemeral_store(Some(dir)).await;
        }
    }

    /// The session store this run actually writes (#31): the private per-run
    /// temp store under `--no-session`, otherwise the shared `sessions.db`.
    /// Error hints derive from this, so they never blame the shared store for
    /// a failure inside a private one.
    fn active_session_store(&self) -> ActiveSessionStore {
        match &self.ephemeral_store_dir {
            Some(dir) => {
                ActiveSessionStore::Private(dir.path().join("sessions").join("sessions.db"))
            }
            None => {
                ActiveSessionStore::Shared(Paths::data_dir().join("sessions").join("sessions.db"))
            }
        }
    }

    /// The abort code of the last turn, if it ended without doing its work.
    pub fn last_abort(&self) -> Option<&TurnAbortCode> {
        self.last_abort.as_ref()
    }

    /// The process exit code this session should end with: 0 when every turn
    /// completed, otherwise the code for the abort that ended the last one.
    pub fn exit_code(&self) -> u8 {
        self.last_abort
            .as_ref()
            .map_or(abort_exit::OK, TurnAbortCode::exit_code)
    }

    pub fn session_id(&self) -> &String {
        &self.session_id
    }

    /// The line `/model` prints, in the classic REPL and the TUI alike. A running
    /// terminal chat never switches its model: the resume door is the one that
    /// does, and it runs the privacy bind gate.
    pub(super) async fn model_command_line(&self, command: input::ModelCommand) -> String {
        let saved = self.ephemeral_store_dir.is_none();
        match command {
            input::ModelCommand::Show => {
                let words = self.model_words().await;
                input::model_status_line(
                    words
                        .as_ref()
                        .map(|(model, provider)| (model.as_str(), provider.as_deref())),
                    &self.session_id,
                    saved,
                )
            }
            input::ModelCommand::Switch => input::model_switch_note(&self.session_id, saved),
        }
    }

    /// The model this chat's turns run on, by its display name ("Claude Haiku
    /// 5.5", never `us.anthropic.claude-haiku-5-5`), and its provider's display
    /// name when the catalog lists one. `None` when no model is bound.
    async fn model_words(&self) -> Option<(String, Option<String>)> {
        let provider = self.agent.provider().await.ok()?;
        let key = provider.get_name().to_string();
        let model = biorouter::providers::model_display::model_display_name(
            &crate::commands::decide::model_name(&key, &provider.get_model_config().model_name),
        );
        let provider = biorouter::providers::providers()
            .await
            .into_iter()
            .find(|(metadata, _)| metadata.name == key)
            .map(|(metadata, _)| metadata.display_name)
            .filter(|name| !name.trim().is_empty());
        Some((model, provider))
    }

    /// After a turn the person cancelled before it finished, in either view:
    /// store the one cancel note ([`Agent::record_turn_stopped`], which also
    /// retires a retry note nothing answered), keep it in this chat's copy of
    /// the conversation, and return its text (the one line the person is shown
    /// about the cancel) with the stored row, `None` when the store refused it.
    /// The person's message is not taken back: the stored chat keeps it, and
    /// their next message decides what happens to it.
    pub(super) async fn record_cancelled_turn(&mut self) -> (String, Option<Message>) {
        record_cancelled_turn_in(&self.agent, &self.session_id, &mut self.messages).await
    }

    /// Parse a stdio extension command string into an ExtensionConfig
    /// Format: "ENV1=val1 ENV2=val2 command args..."
    pub fn parse_stdio_extension(extension_command: &str) -> Result<ExtensionConfig> {
        let mut parts: Vec<&str> = extension_command.split_whitespace().collect();
        let mut envs = HashMap::new();

        while let Some(part) = parts.first() {
            if !part.contains('=') {
                break;
            }
            let env_part = parts.remove(0);
            let (key, value) = env_part.split_once('=').unwrap();
            envs.insert(key.to_string(), value.to_string());
        }

        if parts.is_empty() {
            return Err(anyhow::anyhow!("No command provided in extension string"));
        }

        let cmd = parts.remove(0).to_string();

        Ok(ExtensionConfig::Stdio {
            name: String::new(),
            cmd,
            args: parts.iter().map(|s| s.to_string()).collect(),
            envs: Envs::new(envs),
            env_keys: Vec::new(),
            description: biorouter::config::DEFAULT_EXTENSION_DESCRIPTION.to_string(),
            timeout: Some(biorouter::config::DEFAULT_EXTENSION_TIMEOUT),
            bundled: None,
            available_tools: Vec::new(),
        })
    }

    pub fn parse_streamable_http_extension(extension_url: &str) -> ExtensionConfig {
        ExtensionConfig::StreamableHttp {
            name: String::new(),
            uri: extension_url.to_string(),
            envs: Envs::new(HashMap::new()),
            env_keys: Vec::new(),
            headers: HashMap::new(),
            description: biorouter::config::DEFAULT_EXTENSION_DESCRIPTION.to_string(),
            timeout: Some(biorouter::config::DEFAULT_EXTENSION_TIMEOUT),
            bundled: None,
            available_tools: Vec::new(),
        }
    }

    /// Parse builtin extension names (comma-separated) into ExtensionConfigs
    pub fn parse_builtin_extensions(builtin_name: &str) -> Vec<ExtensionConfig> {
        builtin_name
            .split(',')
            .map(|name| {
                let extension_name = name.trim();
                if PLATFORM_EXTENSIONS.contains_key(extension_name) {
                    ExtensionConfig::Platform {
                        name: extension_name.to_string(),
                        bundled: None,
                        description: extension_name.to_string(),
                        available_tools: Vec::new(),
                    }
                } else {
                    ExtensionConfig::Builtin {
                        name: extension_name.to_string(),
                        display_name: None,
                        timeout: None,
                        bundled: None,
                        description: extension_name.to_string(),
                        available_tools: Vec::new(),
                    }
                }
            })
            .collect()
    }

    async fn add_and_persist_extensions(&mut self, configs: Vec<ExtensionConfig>) -> Result<()> {
        for config in configs {
            self.agent
                .add_extension(config)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to start extension: {}", e))?;
        }

        self.agent
            .persist_extension_state(&self.session_id)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to save extension state: {}", e))?;

        self.invalidate_completion_cache().await;

        Ok(())
    }

    pub async fn add_extension(&mut self, extension_command: String) -> Result<()> {
        let config = Self::parse_stdio_extension(&extension_command)?;
        self.add_and_persist_extensions(vec![config]).await
    }

    pub async fn add_streamable_http_extension(&mut self, extension_url: String) -> Result<()> {
        let config = Self::parse_streamable_http_extension(&extension_url);
        self.add_and_persist_extensions(vec![config]).await
    }

    pub async fn add_builtin(&mut self, builtin_name: String) -> Result<()> {
        let configs = Self::parse_builtin_extensions(&builtin_name);
        self.add_and_persist_extensions(configs).await
    }

    /// Process a single message and get the response.
    ///
    /// `interactive` is the REAL interactivity of the surrounding run (#40):
    /// it drives the headless auto-deny/auto-cancel of approval prompts and
    /// elicitations inside `process_agent_response`. It used to be hardcoded
    /// `false` here, so a classic interactive TTY session started WITH an
    /// initial prompt (`interactive(Some(prompt))`) silently auto-denied
    /// every approval in that first turn.
    pub(crate) async fn process_message(
        &mut self,
        message: Message,
        interactive: bool,
        cancel_token: CancellationToken,
    ) -> Result<()> {
        let cancel_token = cancel_token.clone();
        self.push_message(message);
        self.boxed_agent_response(interactive, cancel_token).await?;
        self.send_late_answer().await
    }

    /// Send the words of an answer whose question had ended as the person's own message.
    async fn send_late_answer(&mut self) -> Result<()> {
        while let Some(words) = self.late_answer.take() {
            if self.turn_cancelled {
                break;
            }
            eprintln!("{}", console::style(elicitation::ENDED).dim());
            self.push_message(Message::user().with_text(words));
            output::show_thinking();
            self.boxed_agent_response(true, CancellationToken::default())
                .await?;
            output::hide_thinking();
        }
        Ok(())
    }

    /// Start an interactive session, optionally with an initial message
    pub async fn interactive(&mut self, prompt: Option<String>) -> Result<()> {
        self.interactive_with_history(prompt, false).await
    }

    pub(crate) async fn interactive_with_history(
        &mut self,
        prompt: Option<String>,
        history: bool,
    ) -> Result<()> {
        // Default to the full-screen TUI on a real terminal; the classic
        // readline REPL remains available via BIOROUTER_CLI_CLASSIC=1 (and is
        // used automatically when stdout is not a TTY).
        let use_classic =
            std::env::var("BIOROUTER_CLI_CLASSIC").is_ok() || !std::io::stdout().is_terminal();
        if !use_classic {
            self.update_completion_cache().await?;
            let result = tui::run(self, prompt, history).await;
            self.end_session("exit").await;
            return result;
        }

        if history {
            self.render_message_history();
        }
        if let Some(prompt) = prompt {
            let msg = Message::user().with_text(&prompt);
            // #40: this is a genuinely interactive session whose FIRST turn
            // merely arrived as an argument — it must keep its ability to
            // answer approval prompts and elicitations at the terminal.
            self.process_message(msg, true, CancellationToken::default())
                .await?;
        }

        self.update_completion_cache().await?;

        let mut editor = self.create_editor()?;
        let history_manager = HistoryManager::new();
        history_manager.load(&mut editor);

        output::display_greeting();
        print_startup_notices().await;
        #[cfg(feature = "dictation")]
        if let Some(key) = input::dictation_key().filter(|key| *key == input::get_newline_key()) {
            eprintln!("{}", crate::dictation::messages::msg_key_clash(key));
        }
        #[cfg(feature = "dictation")]
        let mut initial: Option<(String, String)> = None;
        #[cfg(feature = "dictation")]
        let dictation_state = crate::dictation::frontend::FrontendSession::default();
        #[cfg(feature = "dictation")]
        let mut pending_spans: Vec<crate::dictation::frontend::DictatedSpan> = Vec::new();
        loop {
            self.follow_settings_mode();
            output::reload_display_settings();
            self.display_context_usage().await?;

            self.update_completion_cache().await?;
            #[cfg(feature = "dictation")]
            let (input, seeded_line) = read_seeded_input(&mut editor, &mut initial)?;
            #[cfg(not(feature = "dictation"))]
            let input = input::get_input(&mut editor)?;
            #[cfg(feature = "dictation")]
            if let InputResult::Dictate { left, right } = input {
                initial = Some(
                    self.dictate_into_line(
                        left,
                        right,
                        seeded_line.as_deref(),
                        &mut pending_spans,
                        &dictation_state,
                    )
                    .await,
                );
                continue;
            }
            #[cfg(feature = "dictation")]
            if matches!(&input, InputResult::DictateRetry) {
                if let Some(line) = self
                    .retry_dictation_into_line(&mut pending_spans, &dictation_state)
                    .await
                {
                    initial = Some(line);
                }
                continue;
            }
            #[cfg(feature = "dictation")]
            if matches!(&input, InputResult::DictateStatus) {
                pending_spans.clear();
                print_dictation_status(&dictation_state);
                continue;
            }
            if matches!(input, InputResult::Exit) {
                break;
            }
            #[cfg(feature = "dictation")]
            let correction = take_correction(&input, seeded_line.as_deref(), &mut pending_spans);
            self.handle_input(input, &history_manager, &mut editor)
                .await?;
            #[cfg(feature = "dictation")]
            if let Some((spans, submitted)) = correction.filter(|_| self.last_abort.is_none()) {
                self.observe_dictated_corrections(spans, &submitted).await;
            }
        }

        #[cfg(feature = "dictation")]
        dictation_state.clear();
        self.end_session("exit").await;

        println!(
            "Closing session. Session ID: {}",
            console::style(&self.session_id).cyan()
        );

        Ok(())
    }

    /// A recording into the classic REPL's line, split at the cursor into `left` and
    /// `right`. Returns the line the next prompt opens with: the transcript inserted at
    /// the cursor, or the line as it was when nothing was heard or the recording failed
    /// (the reason is printed). `seeded_line` is the text this line opened with, which
    /// the earlier dictated spans are mapped from.
    #[cfg(feature = "dictation")]
    async fn dictate_into_line(
        &self,
        left: String,
        right: String,
        seeded_line: Option<&str>,
        pending_spans: &mut Vec<crate::dictation::frontend::DictatedSpan>,
        dictation_state: &crate::dictation::frontend::FrontendSession,
    ) -> (String, String) {
        if let Some(seed) = seeded_line {
            crate::dictation::frontend::map_replacement(
                pending_spans,
                seed,
                &format!("{left}{right}"),
            );
        }
        let transcript = crate::dictation::frontend::capture_in_terminal(
            Some(self.session_id.clone()),
            Some(Arc::clone(&self.agent)),
            dictation_state.clone(),
        )
        .await;
        let inserted = match transcript {
            Ok(Some(text)) => {
                let separator = if left.chars().next_back().is_some_and(|c| !c.is_whitespace()) {
                    " "
                } else {
                    ""
                };
                for span in pending_spans.iter_mut() {
                    span.map_edit(left.len(), left.len(), separator.len() + text.trim().len());
                }
                pending_spans.push(
                    crate::dictation::frontend::DictatedSpan::new(
                        format!("{left}{separator}"),
                        text.trim().to_string(),
                        right.clone(),
                    )
                    .at_range(
                        left.len() + separator.len(),
                        left.len() + separator.len() + text.trim().len(),
                    ),
                );
                if pending_spans.len() > 16 {
                    pending_spans.remove(0);
                }
                format!("{left}{separator}{}", text.trim())
            }
            Ok(None) => left,
            Err(reason) => {
                eprintln!("{reason}");
                left
            }
        };
        (inserted, right)
    }

    /// `/dictate retry` in the classic REPL: transcribe the held recording again.
    /// Returns the transcript as the next prompt's line, or `None` when there is
    /// nothing to insert (a failure's reason is printed).
    #[cfg(feature = "dictation")]
    async fn retry_dictation_into_line(
        &self,
        pending_spans: &mut Vec<crate::dictation::frontend::DictatedSpan>,
        dictation_state: &crate::dictation::frontend::FrontendSession,
    ) -> Option<(String, String)> {
        pending_spans.clear();
        match crate::dictation::frontend::retry_in_terminal(
            Some(self.session_id.clone()),
            Some(Arc::clone(&self.agent)),
            dictation_state.clone(),
        )
        .await
        {
            Ok(Some(text)) => {
                pending_spans.clear();
                pending_spans.push(
                    crate::dictation::frontend::DictatedSpan::new(
                        String::new(),
                        text.trim().to_string(),
                        String::new(),
                    )
                    .at_range(0, text.trim().len()),
                );
                Some((text, String::new()))
            }
            Ok(None) => None,
            Err(reason) => {
                eprintln!("{reason}");
                None
            }
        }
    }

    /// Learn from what the person changed in dictated text before sending it: one
    /// observation per span, at most `MAX_PAIRS_PER_MESSAGE` for a message.
    #[cfg(feature = "dictation")]
    async fn observe_dictated_corrections(
        &self,
        spans: Vec<crate::dictation::frontend::DictatedSpan>,
        submitted: &str,
    ) {
        let model = self
            .agent
            .provider()
            .await
            .ok()
            .map(|provider| (provider.tier(), provider.affiliation()));
        for span in spans
            .into_iter()
            .take(biorouter_dictation::recognize::learn::MAX_PAIRS_PER_MESSAGE)
        {
            crate::dictation::frontend::observe_correction(
                &self.session_id,
                model,
                &span,
                submitted,
            )
            .await;
        }
    }

    /// Everything an interactive or headless session does as it ends, in order:
    /// wait for decision requests that answered late, run the SessionEnd hooks,
    /// close a `--no-session` run's private store.
    ///
    /// The wait comes first because a late answer is stored in this chat's
    /// decision log and counted in its usage, which needs the store still open.
    async fn end_session(&mut self, reason: &str) {
        settle_late_decision_answers(crate::commands::decide::LATE_ANSWER_GRACE).await;
        self.fire_session_end_hooks(reason).await;
        self.close_ephemeral_store().await;
    }

    /// Run SessionEnd hooks before the process exits. Awaited (not
    /// fire-and-forget) so hooks finish before shutdown; failure-open.
    async fn fire_session_end_hooks(&self, reason: &str) {
        if let Ok(session) = self.get_session().await {
            let hooks = self.agent.hooks_manager();
            // BR-28: shutdown boundary — join any observe-only hook (Notification,
            // Pre/PostCompact, Subagent*) still running from the last turn, so it
            // completes before the process exits instead of being cut off.
            hooks
                .join_fired(biorouter::hooks::FIRE_JOIN_BUDGET_SHUTDOWN)
                .await;
            let mut payload = biorouter::hooks::HookPayload::new(
                biorouter::hooks::HookEvent::SessionEnd,
                &session.id,
                session.working_dir.to_string_lossy(),
            );
            payload.source = Some(reason.to_string());
            hooks
                .dispatch(
                    biorouter::hooks::HookEvent::SessionEnd,
                    Some(reason),
                    &payload,
                    &session.working_dir,
                )
                .await;
        }
    }

    fn create_editor(
        &self,
    ) -> Result<rustyline::Editor<BioRouterCompleter, rustyline::history::DefaultHistory>> {
        let builder = rustyline::Config::builder().completion_type(rustyline::CompletionType::List);
        let builder = match self.edit_mode {
            Some(mode) => builder.edit_mode(mode),
            None => builder.edit_mode(EditMode::Emacs),
        };
        let config = builder.build();
        let mut editor =
            rustyline::Editor::<BioRouterCompleter, rustyline::history::DefaultHistory>::with_config(
                config,
            )?;
        let completer = BioRouterCompleter::new(self.completion_cache.clone());
        editor.set_helper(Some(completer));
        Ok(editor)
    }

    async fn handle_input(
        &mut self,
        input: InputResult,
        history: &HistoryManager,
        editor: &mut rustyline::Editor<BioRouterCompleter, rustyline::history::DefaultHistory>,
    ) -> Result<()> {
        match input {
            #[cfg(feature = "dictation")]
            InputResult::Dictate { .. } => unreachable!("dictation is handled before dispatch"),
            #[cfg(feature = "dictation")]
            InputResult::DictateRetry => unreachable!("retry is handled before dispatch"),
            #[cfg(feature = "dictation")]
            InputResult::DictateStatus => unreachable!("status is handled before dispatch"),
            #[cfg(feature = "dictation")]
            InputResult::DictateInstall(model) => install_speech_model_in_session(model).await,
            #[cfg(feature = "dictation")]
            InputResult::DictionaryAdd(term) => self.add_dictionary_term(&term).await,
            #[cfg(feature = "dictation")]
            InputResult::DictionaryReview => review_dictionary_in_session(),
            #[cfg(feature = "dictation")]
            InputResult::DictionaryScan => {
                crate::commands::dictionary::scan_in_classic_session().await;
            }
            InputResult::FolderAccess(args) => {
                eprintln!("{}", self.folder_access_command(&args));
            }
            InputResult::Message(content) => {
                self.handle_message_input(&content, history, editor).await?;
            }
            InputResult::Exit => unreachable!("Exit is handled in the main loop"),
            InputResult::AddExtension(cmd) => {
                history.save(editor);
                match self.add_extension(cmd.clone()).await {
                    Ok(_) => output::render_extension_success(&cmd),
                    Err(e) => output::render_extension_error(&cmd, &e.to_string()),
                }
            }
            InputResult::AddBuiltin(names) => {
                history.save(editor);
                match self.add_builtin(names.clone()).await {
                    Ok(_) => output::render_builtin_success(&names),
                    Err(e) => output::render_builtin_error(&names, &e.to_string()),
                }
            }
            InputResult::ToggleTheme => {
                history.save(editor);
                self.handle_toggle_theme();
            }
            InputResult::ToggleFullToolOutput => {
                history.save(editor);
                self.handle_toggle_full_tool_output();
            }
            InputResult::SelectTheme(theme_name) => {
                history.save(editor);
                self.handle_select_theme(&theme_name);
            }
            InputResult::Retry => {}
            InputResult::BioRouterMode(mode) => {
                history.save(editor);
                self.handle_biorouter_mode(&mode)?;
            }
            InputResult::ShowMode => {
                history.save(editor);
                self.handle_show_mode();
            }
            InputResult::TuiOnly(command) => {
                history.save(editor);
                println!("{}", input::tui_only_note(command, &self.session_id));
            }
            InputResult::Model(command) => {
                history.save(editor);
                println!("{}", self.model_command_line(command).await);
            }
            InputResult::Plan(options) => {
                self.handle_plan_mode(options).await?;
            }
            InputResult::EndPlan => {
                self.run_mode = RunMode::Normal;
                output::render_exit_plan_mode();
            }
            InputResult::Clear => {
                history.save(editor);
                self.handle_clear().await?;
            }
            InputResult::Workflow(filepath_opt) => {
                history.save(editor);
                // The person has been told how it ended; the outcome is for tests.
                let _ = self.handle_workflow(filepath_opt).await;
            }
            InputResult::Compact => {
                history.save(editor);
                self.handle_compact().await?;
            }
            InputResult::Diverge(name) => {
                history.save(editor);
                self.handle_diverge(name).await?;
            }
            InputResult::Rename(name) => {
                history.save(editor);
                self.handle_rename(name).await?;
            }
        }
        Ok(())
    }

    /// The mode this session enforces, which is its agent's, not a fresh read of
    /// the configuration: another window or terminal may have saved a different
    /// one since this session started.
    fn handle_show_mode(&self) {
        output::biorouter_mode_message(&input::mode_status_line(self.agent.mode()));
    }

    /// `/dictionary add <term>` in the classic REPL: add a term from this chat, under
    /// this chat's model, and print what happened.
    #[cfg(feature = "dictation")]
    async fn add_dictionary_term(&self, term: &str) {
        let model = self
            .agent
            .provider()
            .await
            .ok()
            .map(|provider| (provider.tier(), provider.affiliation()));
        match crate::dictation::frontend::add_term(&self.session_id, model, term).await {
            Ok(note) => println!("{note}"),
            Err(reason) => eprintln!("{reason}"),
        }
    }

    pub(crate) fn folder_access_command(&self, args: &str) -> String {
        let manager = biorouter::folder_access::FolderAccessManager::global();
        match args.split_whitespace().collect::<Vec<_>>().as_slice() {
            [] => {
                let grants = manager.list_session(&self.session_id);
                if grants.is_empty() {
                    return "No additional folders are authorized for this chat.".to_string();
                }
                grants
                    .into_iter()
                    .map(|grant| {
                        format!(
                            "{}  {:?}  {} (includes descendants)",
                            grant.id, grant.folder, grant.access
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            ["revoke", id] => {
                if manager.revoke(&self.session_id, id) {
                    "Folder access revoked for this chat.".to_string()
                } else {
                    "That grant is no longer present in this chat. Use /folder-access to list current grants.".to_string()
                }
            }
            _ => "Usage: /folder-access [revoke <id>]".to_string(),
        }
    }

    /// Rename the current session from the classic REPL (`/rename <name>`).
    async fn handle_rename(&self, name: String) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            output::render_error("A chat name cannot be empty.");
            return Ok(());
        }
        match self
            .agent
            .config
            .session_manager
            .update(&self.session_id)
            .user_provided_name(name)
            .apply()
            .await
        {
            Ok(()) => output::render_text(
                &format!("Renamed this chat to \"{name}\""),
                Some(output::ACCENT),
                false,
            ),
            Err(e) => output::render_error(&format!("Couldn't rename chat: {e}")),
        }
        Ok(())
    }

    /// Branch the current conversation into a brand-new session (full history
    /// preserved, original untouched) and open it in a fresh Biorouter desktop
    /// window via the `biorouter://diverge` deeplink. Used by the classic CLI.
    async fn handle_diverge(&self, name: Option<String>) -> Result<()> {
        let outcome = self.diverge_and_open(|url| open::that(url), name).await?;
        match outcome.open_error {
            None => output::render_diverge_success(&outcome.new_session_id),
            Some(err) => {
                output::render_diverge_open_failed(&outcome.new_session_id, &outcome.url, &err)
            }
        }
        Ok(())
    }

    /// Core of `/diverge`, shared by the classic CLI and the TUI. Copies the
    /// current session (full history, original untouched), builds the desktop
    /// deeplink, and hands it to `opener`. The opener is injected so this can be
    /// unit-tested without actually launching the GUI. A failure to open the
    /// window is *not* an error — the branch is still persisted — so it is
    /// reported via `DivergeOutcome::open_error` for the caller to surface.
    pub(crate) async fn diverge_and_open<F>(
        &self,
        opener: F,
        name: Option<String>,
    ) -> Result<DivergeOutcome>
    where
        F: FnOnce(&str) -> std::io::Result<()>,
    {
        let manager = &self.agent.config.session_manager;

        // diverge_session branches the conversation with a placeholder-aware,
        // sibling-numbered name (e.g. "Foo (branch 2)") and records lineage.
        // A caller-provided `name` overrides that default. anchor=None → the
        // branch ends at the most recent complete answer.
        let new_session = manager
            .diverge_session(&self.session_id, name, None)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to diverge chat: {}", e))?;

        let url = build_diverge_deeplink(&new_session.id, &new_session.working_dir);
        let open_error = opener(&url).err().map(|e| e.to_string());

        Ok(DivergeOutcome {
            new_session_id: new_session.id,
            url,
            open_error,
        })
    }

    async fn handle_message_input(
        &mut self,
        content: &str,
        history: &HistoryManager,
        editor: &mut rustyline::Editor<BioRouterCompleter, rustyline::history::DefaultHistory>,
    ) -> Result<()> {
        // `2` is read as the second answer when the chat ends with a question.
        let picked = a2ui::short_reply(self.messages.messages(), content);
        if let Some(taken) = picked
            .as_deref()
            .and_then(|words| elicitation::took(content.trim(), words))
        {
            println!("{}", console::style(taken).dim());
        }
        let content = picked.as_deref().unwrap_or(content);
        match self.run_mode {
            RunMode::Normal => {
                history.save(editor);
                self.push_message(Message::user().with_text(content));

                if let Err(e) = crate::project_tracker::update_project_tracker(
                    Some(content),
                    Some(&self.session_id),
                ) {
                    eprintln!(
                        "Warning: Failed to update project tracker with instruction: {}",
                        e
                    );
                }

                let _provider = self.agent.provider().await?;

                output::show_thinking();
                let start_time = Instant::now();
                self.boxed_agent_response(true, CancellationToken::default())
                    .await?;
                output::hide_thinking();
                self.send_late_answer().await?;

                let elapsed = start_time.elapsed();
                let elapsed_str = format_elapsed_time(elapsed);
                println!(
                    "\n{}",
                    console::style(format!("Elapsed time: {}", elapsed_str)).dim()
                );
            }
            RunMode::Plan => self.plan(content).await?,
        }
        Ok(())
    }

    /// Run one plan-mode turn: the whole message list plus `content`, handed to
    /// the planner provider.
    ///
    /// Issue #56 Gate H. This exists so that the *two* entry points into plan
    /// mode — this `RunMode::Plan` arm and `/plan <text>` — share ONE
    /// `get_reasoner` call. They were byte-identical five-line blocks, which
    /// meant the barrier had two call sites and a test could only ever cover
    /// one of them; the other could be changed to pass `Public` and stay green.
    async fn plan(&mut self, content: &str) -> Result<()> {
        let mut plan_messages = self.messages.clone();
        plan_messages.push(Message::user().with_text(content));
        let reasoner = get_reasoner(self.session_classification().await).await?;
        self.plan_with_reasoner_model(plan_messages, reasoner).await
    }

    fn handle_toggle_theme(&self) {
        let current = output::get_theme();
        let new_theme = match current {
            output::Theme::Ansi => {
                println!("Switching to Light theme");
                output::Theme::Light
            }
            output::Theme::Light => {
                println!("Switching to Dark theme");
                output::Theme::Dark
            }
            output::Theme::Dark => {
                println!("Switching to Ansi theme");
                output::Theme::Ansi
            }
        };
        output::set_theme(new_theme);
    }

    fn handle_select_theme(&self, theme_name: &str) {
        let new_theme = match theme_name {
            "light" => {
                println!("Switching to Light theme");
                output::Theme::Light
            }
            "dark" => {
                println!("Switching to Dark theme");
                output::Theme::Dark
            }
            "ansi" => {
                println!("Switching to Ansi theme");
                output::Theme::Ansi
            }
            _ => output::Theme::Dark,
        };
        output::set_theme(new_theme);
    }

    fn handle_toggle_full_tool_output(&self) {
        let enabled = output::toggle_full_tool_output();
        if enabled {
            println!(
                "{}",
                console::style(
                    "✓ Full tool output enabled - tool parameters will no longer be truncated"
                )
                .green()
            );
        } else {
            println!(
                "{}",
                console::style(
                    "✓ Full tool output disabled - tool parameters will be truncated to fit terminal width"
                )
                .dim()
            );
        }
    }

    /// Follow an approval mode this chat's own settings change set (agent-settings S5,
    /// decision O-4). The terminal's settings host records it, and the session applies it at
    /// the next event or prompt, through the agent's one door. The change's result is the next
    /// event, so the turn's next tool call already runs under the new mode.
    fn follow_settings_mode(&self) {
        if let Some(mode) = biorouter::settings::terminal::take_chat_mode(&self.session_id) {
            self.agent.set_mode(mode);
        }
    }

    fn handle_biorouter_mode(&self, mode: &str) -> Result<()> {
        let config = Config::global();
        let mode = match BioRouterMode::from_str(&mode.to_lowercase()) {
            Ok(mode) => mode,
            Err(_) => {
                output::render_error(&format!(
                    "Invalid mode '{}'. Mode must be one of: {}",
                    mode,
                    input::MODE_NAMES
                ));
                return Ok(());
            }
        };
        // Saved for new sessions, and applied to this one from its next tool
        // call: the agent enforces its own mode, which the saved value does not
        // reach once the session has started.
        config.set_biorouter_mode(mode)?;
        self.agent.set_mode(mode);
        output::biorouter_mode_message(&format!("Biorouter mode set to '{:?}'", mode));
        Ok(())
    }

    async fn handle_plan_mode(&mut self, options: input::PlanCommandOptions) -> Result<()> {
        self.run_mode = RunMode::Plan;
        output::render_enter_plan_mode();

        if options.message_text.is_empty() {
            return Ok(());
        }

        self.plan(&options.message_text).await
    }

    /// Issue #56 Gate H. This chat's stored classification, read fresh from the
    /// row rather than cached: plan mode is reached from the REPL between turns,
    /// so anything sampled earlier could be arbitrarily stale.
    ///
    /// **Fails closed.** A row that cannot be read is not a licence to ship the
    /// transcript elsewhere; the cost of the wrong answer here is that plan mode
    /// asks for a private planner, and the cost of the other wrong answer is the
    /// whole conversation.
    async fn session_classification(&self) -> biorouter::privacy::SessionClassification {
        match self
            .agent
            .config
            .session_manager
            .get_session(&self.session_id, false)
            .await
        {
            Ok(session) => session.privacy_tier,
            Err(e) => {
                tracing::warn!(
                    "could not read this session's privacy tier ({e}); treating it as private"
                );
                biorouter::privacy::SessionClassification::Private
            }
        }
    }

    /// Clear the conversation everywhere: the persisted SQLite conversation,
    /// the DB token counts, and the in-memory `messages`. Shared by the classic
    /// `/clear` and the TUI so neither desyncs the persisted session.
    pub(crate) async fn clear_conversation(&mut self) -> Result<()> {
        self.agent
            .config
            .session_manager
            .replace_conversation(&self.session_id, &Conversation::default())
            .await
            .map_err(|e| anyhow::anyhow!("Failed to clear session: {}", e))?;

        self.agent
            .config
            .session_manager
            .update(&self.session_id)
            .total_tokens(Some(0))
            .input_tokens(Some(0))
            .output_tokens(Some(0))
            .apply()
            .await
            .map_err(|e| anyhow::anyhow!("Failed to reset token counts: {}", e))?;

        self.messages.clear();
        tracing::info!("Chat context cleared by user.");
        Ok(())
    }

    async fn handle_clear(&mut self) -> Result<()> {
        if let Err(e) = self.clear_conversation().await {
            output::render_error(&e.to_string());
            return Ok(());
        }
        output::render_message(
            &Message::assistant().with_text("Chat context cleared.\n"),
            self.debug,
        );
        Ok(())
    }

    /// Capture this session's setup into `workflow`. A failure to read it is
    /// reported and the draft kept; `false` when a Crew grant made while the
    /// model was writing refuses the draft, which is then neither saved nor
    /// shown.
    async fn enrich_workflow(&self, workflow: &mut biorouter::workflow::Workflow) -> bool {
        use biorouter::session::session_manager::CrewContextRefusal;

        match knowledge_service_for_enrichment() {
            Ok(knowledge) => {
                match biorouter::workflow::service::session_enrichment(
                    &self.agent,
                    &knowledge,
                    &self.session_id,
                    None,
                )
                .await
                {
                    Ok(enrichment) => {
                        biorouter::workflow::service::apply_session_enrichment(workflow, enrichment)
                    }
                    // A grant made while the model was writing: the draft now
                    // restates Crew context, so it is neither saved nor shown.
                    Err(e) if e.downcast_ref::<CrewContextRefusal>().is_some() => {
                        output::render_error(&e.to_string());
                        return false;
                    }
                    Err(e) => println!(
                        "{}",
                        console::style(format!(
                            "Could not capture this session's setup into the workflow: {e}"
                        ))
                        .yellow()
                    ),
                }
            }
            Err(e) => println!(
                "{}",
                console::style(format!(
                    "Could not read knowledge bases for the workflow: {e}"
                ))
                .yellow()
            ),
        }
        true
    }

    /// `/workflow` — capture this chat as a reusable workflow.
    ///
    /// Goes through the same two steps the desktop's "create workflow from this
    /// chat" does, and that is the point: generate, then enrich from the live
    /// session. This used to generate and save straight away, so the identical
    /// conversation produced a workflow with no `extensions:`, no
    /// `knowledge_bases:` and no `author:` here, and a fully populated one in
    /// the app.
    ///
    /// ⚠ **A Crew chat is refused FIRST**, before the model is asked to
    /// summarise the conversation, with the sentence the desktop shows
    /// ([`biorouter::workflow::service::refuse_crew_source`]). The workflow a
    /// model writes from a Crew chat restates the channel's context, and a saved
    /// workflow is shared and run outside the channel's permissions. This door
    /// asked nothing, so it wrote one to the library.
    async fn handle_workflow(&mut self, filepath_opt: Option<String>) -> WorkflowCapture {
        use biorouter::session::session_manager::CrewContextRefusal;

        if let Err(error) = biorouter::workflow::service::refuse_crew_source(&self.session_id).await
        {
            // The refusal alone, or the chain of a registry that could not be
            // read: either way nothing was generated, read or written.
            match error.downcast_ref::<CrewContextRefusal>() {
                Some(refusal) => output::render_error(&refusal.to_string()),
                None => output::render_error(&format!(
                    "Couldn't check this chat's Crew access, so no workflow was made: {error:#}"
                )),
            }
            return WorkflowCapture::Refused;
        }

        println!("{}", console::style("Generating Workflow").green());

        output::show_thinking();
        let workflow = self
            .agent
            .create_workflow_for_session(self.messages.clone(), Some(&self.session_id))
            .await;
        output::hide_thinking();

        let mut workflow = match workflow {
            Ok(workflow) => workflow,
            Err(e) => {
                println!(
                    "{}: {:?}",
                    console::style("Failed to generate workflow").red(),
                    e
                );
                return WorkflowCapture::NotSaved;
            }
        };

        if !self.enrich_workflow(&mut workflow).await {
            return WorkflowCapture::Refused;
        }

        match self.save_workflow(&workflow, filepath_opt.as_deref()) {
            Ok(path) => {
                println!(
                    "{}",
                    console::style(format!("Saved workflow to {}", path.display())).green()
                );
                WorkflowCapture::Saved(path)
            }
            // ⚠ Print the CHAIN and then the draft. `service::save` wraps the
            // validation failure in "refusing to save a workflow that does not
            // validate", and `anyhow`'s `Display` prints only that outermost
            // context — so the user was told the workflow was invalid and never
            // which field, while the only copy of a document that cost a whole
            // model round-trip went out of scope on the next line. Two losses
            // from one arm: the reason, and the work.
            Err(e) => {
                println!(
                    "{}",
                    console::style(format!("Could not save the workflow: {e}")).red()
                );
                for cause in e.chain().skip(1) {
                    println!("{}", console::style(format!("  caused by: {cause}")).red());
                }
                match workflow.to_yaml() {
                    Ok(yaml) => println!(
                        "{}\n{yaml}",
                        console::style(
                            "Nothing was written. Here is the generated workflow so it is not \
                             lost — fix the problem above and save it yourself:"
                        )
                        .yellow()
                    ),
                    Err(render) => println!(
                        "{}",
                        console::style(format!(
                            "Nothing was written, and the draft could not be rendered \
                             either: {render}"
                        ))
                        .red()
                    ),
                }
                WorkflowCapture::NotSaved
            }
        }
    }

    async fn handle_compact(&mut self) -> Result<()> {
        let provider_name = match self.agent.provider().await {
            Ok(provider) => provider.get_name().to_string(),
            Err(_) => String::new(),
        };
        // A decision chat asks nothing: the agent answers there that there is
        // no context to compact, as the TUI does.
        let should_summarize = match compact_confirmation(&provider_name) {
            None => true,
            Some(prompt) => match cliclack::confirm(prompt).initial_value(true).interact() {
                Ok(choice) => choice,
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::Interrupted {
                        false
                    } else {
                        return Err(e.into());
                    }
                }
            },
        };

        if should_summarize {
            self.push_message(Message::user().with_text(COMPACT_TRIGGERS[0]));
            output::show_thinking();
            self.boxed_agent_response(true, CancellationToken::default())
                .await?;
            output::hide_thinking();
        } else {
            println!("{}", console::style("Compaction cancelled.").yellow());
        }
        Ok(())
    }

    async fn plan_with_reasoner_model(
        &mut self,
        plan_messages: Conversation,
        reasoner: Arc<dyn Provider>,
    ) -> Result<(), anyhow::Error> {
        let plan_prompt = self.agent.get_plan_prompt().await?;
        output::show_thinking();
        let (plan_response, _usage) = reasoner
            .complete(&plan_prompt, plan_messages.messages(), &[])
            .await?;
        output::render_message(&plan_response, self.debug);
        output::hide_thinking();
        let planner_response_type =
            classify_planner_response(plan_response.as_concat_text(), self.agent.provider().await?)
                .await?;

        match planner_response_type {
            PlannerResponseType::Plan => {
                println!();
                // Enter alone starts nothing, and neither does a letter: the question is a list
                // that opens on No, and what was typed while the planner worked is dropped.
                let should_act = typed_ahead_dropped("The plan was not started")
                    && match cliclack::select(
                        "Do you want to clear message history & act on this plan?",
                    )
                    .item(
                        false,
                        "No",
                        "stay in plan mode: reply to change the plan, or /endplan to leave",
                    )
                    .item(
                        true,
                        "Yes",
                        "clear the message history and start on the plan",
                    )
                    .initial_value(false)
                    .interact()
                    {
                        Ok(choice) => choice,
                        Err(e) => {
                            if e.kind() == std::io::ErrorKind::Interrupted {
                                false // If interrupted, set should_act to false
                            } else {
                                return Err(e.into());
                            }
                        }
                    };
                if should_act {
                    output::render_act_on_plan();
                    self.run_mode = RunMode::Normal;
                    // set biorouter mode: auto if that isn't already the case
                    let config = Config::global();
                    let curr_biorouter_mode =
                        config.get_biorouter_mode().unwrap_or(BioRouterMode::Auto);
                    if curr_biorouter_mode != BioRouterMode::Auto {
                        config.set_biorouter_mode(BioRouterMode::Auto).unwrap();
                    }

                    // clear the messages before acting on the plan
                    self.messages.clear();
                    // add the plan response as a user message
                    let plan_message = Message::user().with_text(plan_response.as_concat_text());
                    self.push_message(plan_message);
                    // act on the plan
                    output::show_thinking();
                    let acted = self
                        .boxed_agent_response(true, CancellationToken::default())
                        .await;
                    output::hide_thinking();

                    // Reset run & biorouter mode, also when acting on the plan failed
                    let reset = if curr_biorouter_mode != BioRouterMode::Auto {
                        config.set_biorouter_mode(curr_biorouter_mode)
                    } else {
                        Ok(())
                    };
                    acted?;
                    reset?;
                } else {
                    // add the plan response (assistant message) & carry the conversation forward
                    // in the next round, the user might wanna slightly modify the plan
                    self.push_message(plan_response);
                }
            }
            PlannerResponseType::ClarifyingQuestions => {
                // add the plan response (assistant message) & carry the conversation forward
                // in the next round, the user will answer the clarifying questions
                self.push_message(plan_response);
            }
        }

        Ok(())
    }

    /// Process a single message and exit.
    ///
    /// A turn that aborted (provider failure, tool loop, worker timeout) returns
    /// `Err(TurnFailed)` — it is **not** a success. `main` downcasts that to pick
    /// the process exit code, and `log_session_completion` stops recording the
    /// run as successful. Before this, a 403'd run exited 0.
    pub async fn headless(&mut self, prompt: String) -> Result<()> {
        let message = Message::user().with_text(&prompt);
        // #40: a headless run has nobody at the terminal — approvals
        // auto-deny and elicitations auto-cancel.
        //
        // #543: and the agent is told so. Inside this scope an approval is
        // refused in the agent itself, with words that say nobody could be
        // asked, instead of a card this loop answers "declined" for a person
        // who was never there. The scope must cover the whole stream drain,
        // which `process_message` does inline (a task-local does not follow a
        // spawn); `headless_auto_decision` stays as the fallback for a card
        // that arrives from outside the scope.
        //
        // A question an extension asks is one of those: the loop cancels it and says so on stderr.
        biorouter::user_surface::this_host_ends_questions();
        let result = biorouter::user_surface::without_human_surface(self.process_message(
            message,
            false,
            CancellationToken::default(),
        ))
        .await;
        // H-6 / D-4: a run a monitor stopped, or whose plan ended with a
        // phase held by its gate or left blocked, exits 3 with one line that
        // says so and how to carry on. Read before the session ends: a
        // `--no-session` store closes with it.
        let stopped = self.supervision_stopped().await;
        self.end_session("prompt_input_exit").await;
        result?;
        // The status says the most important thing about the work: an abort
        // (70 and up), then missing required files (4, #535), then a stop by
        // supervision or a limit (3), then rows the store could not save (5,
        // #549). Every line that applies is printed.
        let report = self.lock_report().clone().unwrap_or_default();
        let missing =
            (!report.missing().is_empty()).then(|| DeliverablesMissing::new(report.missing()));
        let incomplete = (report.unsaved() > 0)
            .then(|| StoreIncomplete::new(report.unsaved(), self.ephemeral_store_dir.is_some()));
        if let Some(code) = self.last_abort.clone() {
            for line in [
                stopped.as_ref().map(ToString::to_string),
                missing.as_ref().map(ToString::to_string),
                incomplete.as_ref().map(ToString::to_string),
            ]
            .into_iter()
            .flatten()
            {
                eprintln!("{line}");
            }
            let message = format!("the turn did not complete: {}", code.wire_code());
            return Err(TurnFailed::new(code, message).into());
        }
        if let Some(missing) = missing {
            for line in [
                stopped.as_ref().map(ToString::to_string),
                incomplete.as_ref().map(ToString::to_string),
            ]
            .into_iter()
            .flatten()
            {
                eprintln!("{line}");
            }
            return Err(missing.into());
        }
        if let Some(stopped) = stopped {
            if let Some(incomplete) = &incomplete {
                eprintln!("{incomplete}");
            }
            return Err(stopped.into());
        }
        match incomplete {
            Some(incomplete) => Err(incomplete.into()),
            None => Ok(()),
        }
    }

    /// How `biorouter run` without `-s` ends, after [`Self::headless`] ended
    /// the session (so a job that ended meanwhile is not named): one line on
    /// `err` for each job of this chat still in the process's active work
    /// ([`jobs_left_running`]), then `result` handed back as it came, so the
    /// exit status is the one the run earned.
    pub(crate) fn name_jobs_left_running(
        &self,
        result: Result<()>,
        err: &mut dyn Write,
    ) -> Result<()> {
        let items = biorouter_mcp::active_work::active_work().list();
        for line in jobs_left_running(&items, &self.session_id) {
            // A line stderr cannot take changes nothing either.
            let _ = writeln!(err, "{line}");
        }
        result
    }

    /// Whether this run's supervision ended it short of its work: the
    /// monitor that stopped its turn (taken once), else the plan's phases
    /// held by their gates or left blocked
    /// ([`crate::commands::supervision_stop`]).
    async fn supervision_stopped(
        &self,
    ) -> Option<crate::commands::supervision_stop::SupervisionStopped> {
        use crate::commands::supervision_stop::{limit_stopped, monitor_stopped, plan_held};
        let no_session = self.ephemeral_store_dir.is_some();
        if let Some(stop) = self.agent.take_monitor_stop(&self.session_id) {
            return Some(monitor_stopped(&stop.name, &self.session_id, no_session));
        }
        // #540: a limit that ended the turn short of its work. Not after a
        // cancel or an abort, which say so themselves.
        if !self.turn_cancelled && self.last_abort.is_none() {
            if let Some(line) = self
                .agent
                .last_turn_stop()
                .and_then(|stop| limit_stopped(&stop, &self.session_id, no_session))
            {
                return Some(line);
            }
        }
        let plan = biorouter::agents::orchestration_plan::snapshot(
            &self.agent.config.session_manager,
            &self.session_id,
            &[],
        )
        .await?;
        plan_held(&plan, &self.session_id, no_session)
    }

    // The response loop is also reachable through send_late_answer. Construct
    // its future in a frame that returns before polling, so neither path
    // embeds the loop in every caller on the Windows test thread.
    fn boxed_agent_response(
        &mut self,
        interactive: bool,
        cancel_token: CancellationToken,
    ) -> impl std::future::Future<Output = Result<()>> + '_ {
        Box::pin(self.process_agent_response(interactive, cancel_token))
    }

    #[allow(clippy::too_many_lines)]
    async fn process_agent_response(
        &mut self,
        interactive: bool,
        cancel_token: CancellationToken,
    ) -> Result<()> {
        // Dropped after the stream, so the session's own skill updates wait for
        // exactly as long as the turn runs, cancelled or failed ones included.
        let _turn = crate::commands::skill::SessionTurn::start(&self.agent);
        self.last_abort = None;
        self.turn_started = Some(Instant::now());
        self.turn_cancelled = false;
        let is_json_mode = self.output_format == "json";
        let is_stream_json_mode = self.output_format == "stream-json";

        let run_effort = std::env::var(RUN_EFFORT_ENV).ok();
        let reasoning_effort = match headless_run_effort(interactive, run_effort.as_deref()) {
            Ok(effort) => effort,
            Err(raw) => {
                eprintln!(
                    "Warning: {RUN_EFFORT_ENV}={raw:?} names no effort (use quick, normal or \
                     deep), so this run keeps the session's effort"
                );
                None
            }
        };
        let session_config = SessionConfig {
            id: self.session_id.clone(),
            schedule_id: self.scheduled_job_id.clone(),
            max_turns: self.max_turns,
            max_tool_calls: None,
            budget: None,
            retry_config: self.retry_config.clone(),
            reasoning_effort,
        };
        let user_message = self
            .messages
            .last()
            .ok_or_else(|| anyhow::anyhow!("No user message"))?;

        let cancel_token_interrupt = cancel_token.clone();
        let interrupted_session = self.session_id.clone();
        let handle = tokio::spawn(async move {
            if ctrl_c().await.is_ok() {
                cancel_token_interrupt.cancel();
                // Item B: the person's Stop stops the subagents this chat
                // started too. They run on tokens of their own, so cancelling
                // the turn alone left them running, and spending.
                if let Some(line) = stop_subagents_after_ctrl_c(&interrupted_session) {
                    eprintln!("{line}");
                }
            }
        });
        let _drop_handle = AbortOnDropHandle::new(handle);

        // #31/#41: an error CONSTRUCTING the reply (e.g. the initial session-
        // store writes inside `Agent::reply`, before any stream exists) must
        // not bypass the structured-output finalizer — propagating it here
        // left json-mode stdout empty and stream-json without a terminating
        // `complete`. Record the abort, surface the error on stderr (plus the
        // stream-json `error`/`aborted` events), and fall through to the one
        // finalizer, exactly like a mid-stream failure.
        let reply_stream = match self
            .agent
            .reply(
                user_message.clone(),
                session_config.clone(),
                Some(cancel_token.clone()),
            )
            .await
        {
            Ok(reply_stream) => reply_stream,
            Err(e) => {
                self.last_abort = Some(record_reply_failure(
                    &e,
                    &self.output_format,
                    &self.active_session_store(),
                ));
                return self.emit_final_output().await;
            }
        };
        // Merge per-token assistant text deltas into whole messages before
        // rendering. `stream-json` consumers want the raw event granularity,
        // so only coalesce for human-facing output.
        let mut views = a2ui::ToolCalls::default();
        let mut stream = if is_stream_json_mode {
            reply_stream
        } else {
            stream_coalesce::coalesce_text_deltas(reply_stream)
        };

        let mut progress_bars = output::McpSpinners::new();
        // Live shell output, put back in the order the command printed it (see
        // `shell_output_order`). Only text mode feeds it, so it stays empty —
        // and every release below prints nothing — in the structured modes.
        let mut shell_order = shell_output_order::ShellOutputOrder::new();
        let cancel_token_clone = cancel_token.clone();
        // A failure that ends the turn cancels its token as well. Any other
        // cancel is the person's (Ctrl-C, or Cancel at a prompt the turn waits
        // on), and only that one leaves the cancel note.
        let mut ended_by_failure = false;
        let mut cancelled_confirmation = None;
        let mut computer_use_challenge = None;
        let mut computer_use_poll = tokio::time::interval(std::time::Duration::from_millis(500));

        use futures::StreamExt;
        loop {
            self.warn_if_store_degraded();
            let shell_release_at = shell_order.next_release_at();
            tokio::select! {
                // A line has waited out its gap: the line before it is not
                // coming (a full channel dropped it), so stop holding the rest.
                _ = shell_output_order::sleep_until(shell_release_at) => {
                    print_shell_output_lines(
                        shell_order.release_due(Instant::now()),
                        &mut progress_bars,
                        interactive,
                    );
                }
                _ = computer_use_poll.tick() => {
                    if let Ok(status) = self.agent.extension_manager.computer_use_status(&self.session_id).await {
                        if computer_use_needs_prompt(&status, computer_use_challenge.as_deref()) {
                            computer_use_challenge = Some(status.challenge_id.clone());
                            if interactive && crate::commands::needs_terminal::prompt_can_run() {
                                eprintln!("\n{}", status.disclosure);
                                if let Some(level) = computer_use_choice()? {
                                    self.agent.extension_manager.approve_computer_use(&self.session_id, &status.challenge_id, level).await?;
                                    eprintln!("{}", computer_use_allowed_note(level));
                                } else {
                                    self.agent.extension_manager.computer_use.revoke();
                                }
                            } else {
                                eprintln!("Biorouter Copilot requires interactive task approval; this non-interactive run cannot grant it.");
                                self.agent.extension_manager.computer_use.revoke();
                            }
                        }
                    }
                }
                result = stream.next() => {
                    match result {
                        Some(Ok(AgentEvent::Message(message))) => {
                            self.follow_settings_mode();
                            if let Some((ids, security_prompt)) = find_tool_confirmation(&message, |id| self.agent.confirmation_tool_request_id(id)) {
                                // #40: a confirmation prompt cannot be answered in a
                                // headless/structured/pipe run — cliclack would pollute
                                // stdout and block ~forever (or die as the opaque
                                // 'Error: not connected'). Auto-deny on stderr and hand
                                // the denial to the agent so the TURN CONTINUES and
                                // json-mode stdout stays a valid document.
                                if let Some(permission) = headless_auto_decision(
                                    interactive,
                                    &self.output_format,
                                    std::io::stdin().is_terminal(),
                                ) {
                                    let reason = security_prompt
                                        .as_deref()
                                        .unwrap_or("a tool call requested approval");
                                    eprintln!(
                                        "Tool call requires interactive approval ({}) but this \
                                         run is non-interactive - denied automatically. Do not \
                                         retry the same call; run interactively (`-s`) in a \
                                         terminal with stdin attached to approve it.",
                                        reason.lines().next().unwrap_or(reason).trim()
                                    );
                                    if is_stream_json_mode {
                                        emit_stream_event(&StreamEvent::Notification {
                                            extension_id: "biorouter".to_string(),
                                            data: NotificationData::Log {
                                                message:
                                                    "tool call denied automatically: approval \
                                                     prompt cannot be answered in a \
                                                     non-interactive run"
                                                        .to_string(),
                                            },
                                        });
                                    }
                                    self.agent
                                        .handle_confirmation_for_session(
                                            &self.session_id,
                                            ids.card_id,
                                            PermissionConfirmation {
                                                principal_type: PrincipalType::Tool,
                                                permission,
                                            },
                                            // Nobody is at the terminal in a
                                            // non-interactive run — that is the
                                            // whole reason this arm exists — so
                                            // it must not claim a person acted.
                                            // It only ever carries a denial in
                                            // any case.
                                            biorouter::pending_user_action::DecisionAuthority::unproven(),
                                        )
                                        .await;
                                    continue;
                                }
                                let permission = prompt_tool_confirmation(
                                    &security_prompt,
                                    confirmation_artefact(&message).as_deref(),
                                    is_settings_card(&message),
                                )?;

                                if permission == Permission::Cancel {
                                    // The person cancelled the turn here. The cancel
                                    // note the turn's end stores is the one line
                                    // about it.
                                    cancelled_confirmation = Some(ids);
                                    cancel_token_clone.cancel();
                                    drop(stream);
                                    break;
                                }
                                let outcome = self.agent
                                    .handle_confirmation_for_session(
                                        &self.session_id,
                                        ids.card_id,
                                        PermissionConfirmation {
                                            principal_type: PrincipalType::Tool,
                                            permission,
                                        },
                                        // A person answered `prompt_tool_confirmation`
                                        // at a terminal no model authored.
                                        //
                                        // ⚠ That prompt has a defensive non-tty
                                        // arm which can reach here having
                                        // decided `DenyUnanswered` with nobody
                                        // present. Harmless, because the gate
                                        // fires only on an ALLOW — but it does
                                        // mean this word is not a proof that a
                                        // person spoke, only that a surface a
                                        // model cannot author was asked.
                                        biorouter::pending_user_action::DecisionAuthority::from_local_human_surface(),
                                    )
                                    .await;
                                // Nothing waited on the answer: the card's
                                // window closed while the prompt was open.
                                if let Some(note) = late_confirmation_note(&outcome) {
                                    if is_json_mode || is_stream_json_mode {
                                        eprintln!("{note}");
                                    } else {
                                        output::render_text(note, None, true);
                                    }
                                }
                            } else if let Some(request) = elicitation::Request::find(&message) {
                                // #40/#31: an elicitation cannot be answered when nobody
                                // is at the terminal — same predicate as tool
                                // confirmations. Cancel it with a MODEL-VISIBLE result
                                // (the manager unparks the waiting tool call with
                                // ElicitationAction::Cancel) instead of printing prompt
                                // text into a structured stdout and then blocking on
                                // input that never comes.
                                if headless_auto_decision(
                                    interactive,
                                    &self.output_format,
                                    std::io::stdin().is_terminal(),
                                )
                                .is_some()
                                {
                                    eprintln!(
                                        "An extension requested information interactively ({}) \
                                         but this run is non-interactive - cancelled \
                                         automatically. Run interactively (`-s`) in a terminal \
                                         with stdin attached to answer it.",
                                        request.message.lines().next().unwrap_or_default().trim()
                                    );
                                    if is_stream_json_mode {
                                        emit_stream_event(&StreamEvent::Notification {
                                            extension_id: "biorouter".to_string(),
                                            data: NotificationData::Log {
                                                message:
                                                    "elicitation cancelled automatically: \
                                                     information request cannot be answered in \
                                                     a non-interactive run"
                                                        .to_string(),
                                            },
                                        });
                                    }
                                    if let Err(e) =
                                        biorouter::action_required_manager::ActionRequiredManager::global()
                                            .submit_cancellation(&self.session_id, request.id)
                                            .await
                                    {
                                        eprintln!(
                                            "Failed to cancel the information request: {}",
                                            e
                                        );
                                    }
                                    continue;
                                }
                                output::hide_thinking();
                                let _ = progress_bars.hide();

                                let mut asking = elicitation::Asking::new(&request);
                                let ended = elicitation::ask(
                                    &mut asking,
                                    elicitation::read_line,
                                    &mut std::io::stderr(),
                                );
                                let answer = match ended {
                                    Ok(elicitation::Ended::Answered(data)) => Some(data),
                                    Ok(elicitation::Ended::Skipped) => None,
                                    stopped => {
                                        // Ctrl+C stops the request and the turn with it: the
                                        // cancel note is the one line.
                                        if let Err(e) = stopped {
                                            output::render_error(&format!("Failed to collect input: {e}"));
                                            ended_by_failure = true;
                                        }
                                        cancel_token_clone.cancel();
                                        drop(stream);
                                        break;
                                    }
                                };
                                let delivery = elicitation::deliver(
                                    &self.agent.config.session_manager,
                                    &self.session_id,
                                    &mut self.messages,
                                    &request.id,
                                    answer.clone(),
                                )
                                .await;
                                match delivery {
                                    elicitation::Delivery::Late if answer.is_some() => {
                                        self.late_answer =
                                            Some(asking.words()).filter(|words| !words.is_empty());
                                        if self.late_answer.is_none() {
                                            eprintln!("{}", console::style(elicitation::UNSENT).dim());
                                        }
                                    }
                                    elicitation::Delivery::Failed(problem) => {
                                        output::render_error(&format!("The answer was not sent: {problem}"));
                                    }
                                    _ => {}
                                }
                            } else {
                                log_tool_metrics(&message, &self.messages);
                                let echoed = adopt_prompt_echo(&mut self.messages, &message);
                                if !echoed {
                                    self.messages.push(message.clone());
                                }

                                // A tool call that has answered streams no more
                                // lines: print whatever of its output is still
                                // held, in order, above its response.
                                print_shell_output_lines(
                                    finish_shell_output_for_responses(&mut shell_order, &message),
                                    &mut progress_bars,
                                    interactive,
                                );

                                if interactive { output::hide_thinking() };
                                let _ = progress_bars.hide();

                                if is_stream_json_mode {
                                    emit_stream_event(&StreamEvent::Message { message: message.clone() });
                                } else if !is_json_mode && !echoed {
                                    output::render_message_with_calls(&message, self.debug, &mut views);
                                }

                                // Issue #56 Gate B, at the terminal. The daemon's
                                // refusal is written for the desktop app: it names
                                // "Models > In use" and "the model chip in the
                                // composer", neither of which exists here. Follow
                                // it with the two commands that do. On stderr, so a
                                // `--output-format json` stdout stays a document.
                                if is_privacy_turn_refusal(&message) {
                                    eprintln!(
                                        "{}",
                                        privacy::repair_block(
                                            &self.session_id,
                                            &privacy::available_private_models().await,
                                        )
                                    );
                                }
                            }
                        }
                        Some(Ok(AgentEvent::McpNotification((extension_id, notification)))) => {
                            handle_mcp_notification(
                                &extension_id,
                                &notification,
                                &mut progress_bars,
                                &mut shell_order,
                                is_stream_json_mode,
                                interactive,
                                is_json_mode,
                                self.debug,
                            );
                        }
                        Some(Ok(AgentEvent::HistoryReplaced(updated_conversation))) => {
                            self.messages = updated_conversation;
                        }
                        Some(Ok(AgentEvent::ModelChange { model, mode })) => {
                            if is_stream_json_mode {
                                emit_stream_event(&StreamEvent::ModelChange { model: model.clone(), mode: mode.clone() });
                            } else if self.debug {
                                eprintln!("Model changed to {} in {} mode", model, mode);
                            }
                        }
                        // Issue #56 Gate B: what the turn ran on, and how the
                        // chat is classified. Its audience is the desktop
                        // composer, whose model chip is the thing that was saying
                        // something false; a terminal prints its binding at
                        // start-up and `builder.rs` refuses, before creating any
                        // provider, the chats Gate B would have had to repair.
                        // Reported under `--debug` rather than added to
                        // `StreamEvent`, whose shape is a public contract.
                        //
                        // ⚠ The wording no longer claims privacy is the reason.
                        // The frame arrives on every turn now, so "this chat is
                        // private, so …" would be false on most of them.
                        Some(Ok(AgentEvent::PrivacyProviderPinned {
                            provider,
                            model,
                            privacy_tier,
                            ..
                        })) => {
                            if self.debug {
                                eprintln!(
                                    "Turn ran on {provider} / {model} (chat classified {privacy_tier:?})"
                                );
                            }
                        }
                        // BR-52: token accounting is rendered from the session row
                        // in the CLI; the carried snapshot is informational here.
                        Some(Ok(AgentEvent::TokenUsage(_))) => {}
                        // Advisory pending tool-call hint; the CLI renders the
                        // authoritative tool request when it lands.
                        Some(Ok(AgentEvent::ToolCallPending(_))) => {}
                        Some(Ok(AgentEvent::ToolCallsRetracted { .. } | AgentEvent::SteerWaiting { .. })) => {}
                        // #59: the ids the turn's rows were stored under. The CLI
                        // writes to the same session store it renders from and has
                        // no `expectedMessageIds` to satisfy, so this is inert here.
                        Some(Ok(AgentEvent::MessagesPersisted(_))) => {}
                        Some(Ok(AgentEvent::TurnAborted { code, message })) => {
                            // The human-readable Message was already yielded and
                            // rendered. Record the machine-checkable failure so the
                            // process exits nonzero and `--output-format json` stops
                            // claiming "completed".
                            if is_stream_json_mode {
                                emit_stream_event(&StreamEvent::Aborted {
                                    code: code.wire_code().to_string(),
                                    error: message.clone(),
                                });
                            }
                            self.last_abort = Some(code);
                            break;
                        }
                        Some(Err(e)) => {
                            // #31/#41: record the machine-checkable failure so
                            // `--output-format json` reports status "failed"
                            // (this path used to leave last_abort unset and the
                            // document claimed "completed") and the process
                            // exits nonzero via headless()'s TurnFailed check.
                            // A raw stream error must also be visible to
                            // stream-json consumers as an abort, exactly like
                            // the TurnAborted branch above — before this, only
                            // `error` (advisory) then `complete` were emitted,
                            // and a structured consumer could not detect the
                            // failed turn. All of that lives in
                            // record_reply_failure, shared with the
                            // reply-construction failure paths.
                            self.last_abort = Some(record_reply_failure(
                                &e,
                                &self.output_format,
                                &self.active_session_store(),
                            ));
                            ended_by_failure = true;
                            cancel_token_clone.cancel();
                            drop(stream);
                            print_shell_output_lines(shell_order.finish_all(), &mut progress_bars, interactive);
                            if let Err(e) = self.handle_interrupted_messages().await {
                                eprintln!("Error handling interruption: {}", e);
                            } else if !is_stream_json_mode {
                                // render_error writes to stderr, so this prose can
                                // never contaminate a json-mode stdout document.
                                output::render_error(
                                    "The error above was an exception we were not able to handle.\n\
                                    These errors are often related to connection or authentication\n\
                                    We've removed the chat up to the most recent user message\n\
                                    - depending on the error you may be able to continue",
                                );
                            }
                            break;
                        }
                        None => break,
                    }
                }
                _ = cancel_token_clone.cancelled() => {
                    self.agent.extension_manager.computer_use.revoke();
                    drop(stream);
                    print_shell_output_lines(shell_order.finish_all(), &mut progress_bars, interactive);
                    break;
                }
            }
        }

        // Whatever is still held (a call that never answered) belongs to this
        // turn and prints before it ends.
        print_shell_output_lines(shell_order.finish_all(), &mut progress_bars, interactive);

        // Every exit that abandons the turn has cancelled the token, including
        // the commonest: the reply loop sees the Stop and its stream ends on its
        // own (`None`). A turn that finished before the token tripped left the
        // loop already and leaves nothing here: its reply is whole.
        if cancel_token_clone.is_cancelled() {
            if ended_by_failure {
                // A failed stream while a provider retry waits leaves the retry's
                // note the last row the model reads, and the next message would
                // be sent behind it. The daemon settles that in
                // `settle_interrupted_turn`; the CLI settles no turn, so it
                // retires the note itself.
                self.agent
                    .retire_unanswered_retry_note(&self.session_id)
                    .await;
            } else {
                self.turn_cancelled = true;
                // CANCEL-NOTE: the person cancelled the turn before it finished.
                // It leaves the one note every surface leaves, which also retires
                // an unanswered retry note, and the person's message stays.
                //
                // Field by field: on some paths the stream still borrows
                // `self.agent` here.
                match cancelled_confirmation {
                    Some(ids) => ids.cancel(&mut self.messages),
                    None => answer_interrupted_tool_calls(&mut self.messages, None),
                }
                if interactive {
                    output::hide_thinking();
                }
                let _ = progress_bars.hide();
                let (text, note) =
                    record_cancelled_turn_in(&self.agent, &self.session_id, &mut self.messages)
                        .await;
                self.render_cancel_note(&text, note.as_ref());
            }
        }

        self.emit_final_output().await
    }

    /// The ONE structured-output finalizer: every exit from
    /// [`Self::process_agent_response`] — a drained stream, an abort, a raw
    /// stream error, or a reply-construction failure that never produced a
    /// stream — must route through here, so `--output-format json` always
    /// prints exactly one document (status derived from [`Self::last_abort`])
    /// and `stream-json` always terminates with `complete` (#31/#41).
    async fn emit_final_output(&self) -> Result<()> {
        let is_json_mode = self.output_format == "json";
        let is_stream_json_mode = self.output_format == "stream-json";
        // Computed here, on every way out of a turn, so the final output and
        // the exit status agree (#535 / #540 / #549).
        let report = self.run_report().await;
        *self.lock_report() = Some(report.clone());
        if is_json_mode {
            println!("{}", self.build_json_document().await?);
        } else if is_stream_json_mode {
            let total_tokens = self
                .agent
                .config
                .session_manager
                .get_session(&self.session_id, false)
                .await
                .ok()
                .and_then(|s| s.total_tokens);
            emit_stream_event(&StreamEvent::Complete {
                total_tokens,
                report,
            });
        } else {
            println!();
        }

        Ok(())
    }

    /// The ONE document `--output-format json` prints on stdout — split out
    /// of [`Self::emit_final_output`] so tests can assert stdout stays a
    /// single valid document after a failure path ran
    /// [`Self::handle_interrupted_messages`] (#31/#41).
    async fn build_json_document(&self) -> Result<String> {
        // A turn that aborted is NOT "completed". This used to be hardcoded,
        // so a harness parsing the JSON was told a 403'd run succeeded.
        let status = if self.last_abort.is_some() {
            "failed"
        } else {
            "completed"
        };
        let error = self.last_abort.as_ref().map(|c| c.wire_code().to_string());
        let report = self.lock_report().clone().unwrap_or_default();
        let metadata = match self
            .agent
            .config
            .session_manager
            .get_session(&self.session_id, false)
            .await
        {
            Ok(session) => JsonMetadata {
                total_tokens: session.total_tokens,
                status: status.to_string(),
                error,
                report,
            },
            Err(_) => JsonMetadata {
                total_tokens: None,
                status: status.to_string(),
                error,
                report,
            },
        };
        let json_output = JsonOutput {
            messages: self.messages.messages().to_vec(),
            metadata,
        };
        Ok(serde_json::to_string_pretty(&json_output)?)
    }

    /// Where [`Self::handle_interrupted_messages`]'s prose belongs (#40/#31):
    /// human-facing text mode renders it on stdout as usual; the structured
    /// modes keep stdout a machine-parseable surface — `json` must stay ONE
    /// valid document (printed solely by [`Self::emit_final_output`]) and
    /// `stream-json` a sequence of events — so their prose goes to stderr,
    /// like every other prompt-adjacent status in the #40 work. The messages
    /// the handler *pushes* still reach structured consumers through the
    /// final document's `messages`.
    fn interruption_prose_belongs_on_stderr(output_format: &str) -> bool {
        matches!(output_format, "json" | "stream-json")
    }

    /// Emit one line of interruption prose on the surface
    /// [`Self::interruption_prose_belongs_on_stderr`] picks.
    fn render_interruption_notice(&self, prose: &str) {
        if Self::interruption_prose_belongs_on_stderr(&self.output_format) {
            eprintln!("{prose}");
        } else {
            output::render_message(&Message::assistant().with_text(prose), self.debug);
        }
    }

    /// The cancel note's words, the one line about a cancelled turn: drawn as
    /// the inline notice it is in text mode, on stderr where stdout is a
    /// structured document. A stream-json consumer also gets the stored note as
    /// a message, as it gets every other row of the turn.
    fn render_cancel_note(&self, text: &str, note: Option<&Message>) {
        if self.output_format == "stream-json" {
            if let Some(note) = note {
                emit_stream_event(&StreamEvent::Message {
                    message: note.clone(),
                });
            }
        }
        if Self::interruption_prose_belongs_on_stderr(&self.output_format) {
            eprintln!("{text}");
        } else {
            output::render_message(
                &Message::assistant().with_system_notification(
                    biorouter::conversation::message::SystemNotificationType::InlineMessage,
                    text,
                ),
                self.debug,
            );
        }
    }

    /// After a failure ended the turn (a cancel is
    /// [`Self::record_cancelled_turn`]'s): answer a tool call left waiting, or
    /// take back a message the model never answered, and say so.
    async fn handle_interrupted_messages(&mut self) -> Result<()> {
        // First, get any tool requests from the last message if it exists
        let tool_requests = self
            .messages
            .last()
            .filter(|msg| msg.role == rmcp::model::Role::Assistant)
            .map_or(Vec::new(), |msg| {
                msg.content
                    .iter()
                    .filter_map(|content| {
                        if let MessageContent::ToolRequest(req) = content {
                            Some((req.id.clone(), req.tool_call.clone()))
                        } else {
                            None
                        }
                    })
                    .collect()
            });

        if !tool_requests.is_empty() {
            // Interrupted during a tool request
            // Create tool responses for all interrupted tool requests
            let mut response_message = Message::user();
            let last_tool_name = tool_requests
                .last()
                .and_then(|(_, tool_call)| {
                    tool_call
                        .as_ref()
                        .ok()
                        .map(|tool| tool.name.to_string().clone())
                })
                .unwrap_or_else(|| "tool".to_string());

            let notification = "An uncaught error happened during tool use".to_string();
            for (req_id, _) in &tool_requests {
                response_message.content.push(MessageContent::tool_response(
                    req_id.clone(),
                    Err(ErrorData {
                        code: ErrorCode::INTERNAL_ERROR,
                        message: std::borrow::Cow::from(notification.clone()),
                        data: None,
                    }),
                ));
            }
            // TODO(Douwe): update also db
            self.push_message(response_message);
            let prompt = format!(
                "The existing call to {} was interrupted. How would you like to proceed?",
                last_tool_name
            );
            self.push_message(Message::assistant().with_text(&prompt));
            self.render_interruption_notice(&prompt);
        } else {
            // An interruption occurred outside of a tool request-response.
            if let Some(last_msg) = self.messages.last() {
                if last_msg.role == rmcp::model::Role::User {
                    match last_msg.content.first() {
                        Some(MessageContent::ToolResponse(_)) => {
                            // Interruption occurred after a tool had completed but not assistant reply
                            let prompt = "The tool calling loop was interrupted. How would you like to proceed?";
                            self.push_message(Message::assistant().with_text(prompt));
                            self.render_interruption_notice(prompt);
                        }
                        Some(_) => {
                            // A real users message
                            self.messages.pop();
                            let prompt = "Interrupted before the model replied and removed the last message.";
                            self.render_interruption_notice(prompt);
                        }
                        None => {
                            tracing::warn!(
                                "Interrupted with an empty last message; nothing to roll back."
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Update the completion cache with fresh data
    /// This should be called before the interactive session starts
    pub async fn update_completion_cache(&mut self) -> Result<()> {
        let extensions = self
            .agent
            .extension_manager
            .get_extension_configs()
            .await
            .iter()
            .map(completion::ExtensionReference::of)
            .collect();
        let mut cache = self.completion_cache.write().unwrap();
        cache.extensions = extensions;
        cache.last_updated = Instant::now();
        Ok(())
    }

    /// Invalidate the completion cache
    /// This should be called when extensions are added or removed
    async fn invalidate_completion_cache(&self) {
        let mut cache = self.completion_cache.write().unwrap();
        cache.last_updated = Instant::now();
    }

    pub fn message_history(&self) -> Conversation {
        self.messages.clone()
    }

    /// Render all past messages from the session history
    pub fn render_message_history(&self) {
        if self.messages.is_empty() {
            return;
        }

        // Print session restored message
        println!(
            "\n{} {} messages loaded into context.",
            console::style("Chat restored:").green().bold(),
            console::style(self.messages.len()).green()
        );

        // Render each message
        let mut views = a2ui::ToolCalls::default();
        for message in self.messages.iter() {
            output::render_message_with_calls(message, self.debug, &mut views);
        }

        // Add a visual separator after restored messages
        println!(
            "\n{}\n",
            console::style("──────── New Messages ────────").dim()
        );
    }

    pub async fn get_session(&self) -> Result<biorouter::session::Session> {
        match self
            .agent
            .config
            .session_manager
            .get_session(&self.session_id, false)
            .await
        {
            Ok(session) => Ok(session),
            // #31: the private --no-session store closes before cli.rs logs
            // completion telemetry; answer from the snapshot captured at
            // close so a no-session run reports its real counts, not zeros.
            Err(e) => self.final_session_snapshot.clone().ok_or(e),
        }
    }

    // Get the session's total token usage
    pub async fn get_total_token_usage(&self) -> Result<Option<i32>> {
        let metadata = self.get_session().await?;
        Ok(metadata.total_tokens)
    }

    /// Display enhanced context usage with session totals
    pub async fn display_context_usage(&self) -> Result<()> {
        let provider = self.agent.provider().await?;
        let model_config = provider.get_model_config();
        let context_limit = model_config.context_limit();
        // A decision chat has no running context to measure, so it prints no
        // meter, as the TUI draws none; the cost line still prints.
        let meter = tui::draws_context_meter(provider.get_name());

        let config = Config::global();
        let show_cost = config
            .get_param::<bool>("BIOROUTER_CLI_SHOW_COST")
            .unwrap_or(false);

        let provider_name = config
            .get_biorouter_provider()
            .unwrap_or_else(|_| "unknown".to_string());

        match self.get_session().await {
            Ok(metadata) => {
                let total_tokens = metadata.total_tokens.unwrap_or(0) as usize;

                if meter {
                    output::display_context_usage(total_tokens, context_limit);
                }

                if show_cost {
                    let input_tokens = metadata.input_tokens.unwrap_or(0) as usize;
                    let output_tokens = metadata.output_tokens.unwrap_or(0) as usize;
                    output::display_cost_usage(
                        &provider_name,
                        &model_config.model_name,
                        input_tokens,
                        output_tokens,
                    );
                }
            }
            Err(_) if meter => {
                output::display_context_usage(0, context_limit);
            }
            Err(_) => {}
        }

        Ok(())
    }

    /// Save a workflow through the ONE writer.
    ///
    /// ⚠ This used to be a hand-rolled `serde_yaml::to_writer` into
    /// `./workflow.yaml`. That bypassed `service::save`, and with it: the user's
    /// workflow library as the default destination, the slug-and-de-dup filename
    /// rule, the block-scalar reformatting that keeps `instructions` readable,
    /// and the validation that stops an unloadable workflow being written and
    /// reported as saved. With no path given the workflow now lands in the
    /// library, where `list` and the interfaces can see it — the old default
    /// dropped it in whatever directory the CLI happened to be started from.
    fn save_workflow(
        &self,
        workflow: &biorouter::workflow::Workflow,
        filepath_str: Option<&str>,
    ) -> anyhow::Result<PathBuf> {
        let target = match filepath_str {
            Some(path) => biorouter::workflow::service::SaveTarget::Path(PathBuf::from(path)),
            None => biorouter::workflow::service::SaveTarget::Library,
        };
        biorouter::workflow::service::save(workflow, target)
    }

    fn push_message(&mut self, message: Message) {
        self.messages.push(message);
    }
}

/// [`CliSession::record_cancelled_turn`], over the session's fields, so the
/// classic turn loop can call it while its reply stream still borrows the agent.
async fn record_cancelled_turn_in(
    agent: &Agent,
    session_id: &str,
    messages: &mut Conversation,
) -> (String, Option<Message>) {
    let note = agent.record_turn_stopped(session_id).await;
    let text = note.as_ref().map_or_else(
        // The store refused the row; the person is still told.
        || biorouter::agents::stopped_turn::TURN_STOPPED_NOTICE.to_string(),
        cancel_note_text,
    );
    if let Some(note) = &note {
        messages.push(note.clone());
    }
    (text, note)
}

/// A turn the person cancelled while tool calls it made were waiting: answer
/// them in the chat's copy of the conversation, so the copy stays one a
/// provider would take (every tool request has its result). The cancel note is
/// the one line about the cancel, so nothing is printed or added here.
fn answer_interrupted_tool_calls(messages: &mut Conversation, cancelled: Option<&str>) {
    // Only the pending batch belongs to this turn. Providers may reuse IDs later.
    let mut tail = messages.iter().rev().peekable();
    let mut answered = std::collections::HashSet::new();
    if cancelled.is_some() {
        while let Some(reply) = tail.next_if(|message| message.is_tool_response()) {
            answered.extend(reply.get_tool_response_ids());
        }
    }
    let Some(batch) = tail
        .next()
        .filter(|msg| msg.role == rmcp::model::Role::Assistant)
    else {
        return;
    };
    if let Some(id) = cancelled {
        if answered.contains(id) || !batch.get_tool_request_ids().contains(id) {
            return;
        }
    }
    let mut response = Message::user();
    for content in &batch.content {
        let MessageContent::ToolRequest(request) = content else {
            continue;
        };
        if !answered.insert(request.id.as_str()) {
            continue;
        }
        let (code, reason) = if cancelled == Some(request.id.as_str()) {
            (ErrorCode::INVALID_REQUEST, "Tool call cancelled by user")
        } else {
            (
                ErrorCode::INTERNAL_ERROR,
                "Cancelled by the person before it finished",
            )
        };
        response.content.push(MessageContent::tool_response(
            request.id.clone(),
            Err(ErrorData::new(code, reason, None)),
        ));
    }
    if !response.content.is_empty() {
        messages.push(response);
    }
}

/// The words of a stored cancel note, whichever way the agent stores it: as
/// text the model reads, or as an inline notice. The note's own constant when it
/// holds neither, so the person is always told.
pub(crate) fn cancel_note_text(note: &Message) -> String {
    let words: Vec<&str> = note
        .content
        .iter()
        .filter_map(|content| match content {
            MessageContent::Text(text) => Some(text.text.as_str()),
            MessageContent::SystemNotification(notice) => Some(notice.msg.as_str()),
            _ => None,
        })
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect();
    if words.is_empty() {
        biorouter::agents::stopped_turn::TURN_STOPPED_NOTICE.to_string()
    } else {
        words.join("\n")
    }
}

/// Item B, for the terminal: Ctrl-C stops the subagents this chat started, as
/// the desktop's Stop and `biorouter session cancel` do. They run on tokens of
/// their own, so cancelling the chat's turn alone left them running, and the
/// chat's next turn was told to keep supervising them. Each one stopped ends
/// `incomplete` and says the person stopped the chat that started it.
///
/// No daemon serves this process, so a child is stopped through its handle;
/// that is every child an in-process session has. Returns the line that says
/// how many it stopped (`None` for none) and prints nothing.
pub(crate) fn stop_subagents_after_ctrl_c(session_id: &str) -> Option<String> {
    crate::commands::session_watch::stopped_subagents_sentence(
        stop_chat_subagents(session_id).len(),
    )
}

/// The one way a terminal session's Stop stops the subagents its chat started
/// (item B; see [`stop_subagents_after_ctrl_c`]). Returns the stopped
/// children's session ids, oldest first. A child still unwinding from an
/// earlier stop is named again, so a caller that may stop more than once (the
/// TUI, where Stop can be pressed again while a turn unwinds) merges by id.
pub(crate) fn stop_chat_subagents(session_id: &str) -> Vec<String> {
    biorouter::agents::subagent_handle::stop_delegated_children(
        session_id,
        biorouter::agents::subagent_handle::ChildStopCause::ParentStopped,
    )
    .into_iter()
    .map(|child| child.child_session_id)
    .collect()
}

/// Item 9: before an interactive or headless session ends, wait up to `grace`
/// for decision requests that are still running after their caller stopped
/// waiting (a monitor's check on a turn that was stopped, a check whose
/// deadline passed), so each answer is stored in the chat's decision log and
/// its usage counted.
///
/// Says nothing when none is running, which is nearly always. When one is, the
/// wait is announced (`biorouter decide`'s line, so a pause at exit does not
/// read as a hang). Ctrl-C ends the wait early. If any still have not answered
/// when `grace` runs out or the wait is ended, [`late_unsettled_session_note`]
/// says so. Returns that note.
async fn settle_late_decision_answers(grace: std::time::Duration) -> Option<String> {
    let pending = biorouter::decision::late::in_flight();
    if pending == 0 {
        return None;
    }
    eprintln!(
        "{}; Ctrl-C stops waiting",
        crate::commands::decide::late_wait_line(pending)
    );
    // Once a turn has listened for Ctrl-C, tokio holds SIGINT for the rest of
    // the process, so without this arm the person could not end the wait.
    let remaining = tokio::select! {
        remaining = biorouter::decision::settle_late_answers(grace) => remaining,
        _ = ctrl_c() => biorouter::decision::late::in_flight(),
    };
    let note = late_unsettled_session_note(remaining);
    if let Some(note) = &note {
        eprintln!("{note}");
    }
    note
}

/// What a session that ended with `remaining` decision requests unanswered
/// says about them, or `None` when every one answered.
fn late_unsettled_session_note(remaining: usize) -> Option<String> {
    (remaining > 0).then(|| {
        format!(
            "note: {remaining} decision request(s) had not answered when this session ended; \
             if the provider bills them, Biorouter does not count it."
        )
    })
}

/// What `/compact` asks before it runs, or None in a decision chat: there
/// the agent answers that there is no context to compact, and a prompt that
/// promised to condense the history contradicted that answer on the next line.
fn compact_confirmation(provider_name: &str) -> Option<&'static str> {
    tui::draws_context_meter(provider_name).then_some(
        "Are you sure you want to compact this chat? This will condense the message history.",
    )
}

fn emit_stream_event(event: &StreamEvent) {
    if let Ok(json) = serde_json::to_string(event) {
        println!("{}", with_stream_timestamp(json));
    }
}

/// #540: every stream-json line carries `ts`, the epoch milliseconds it was
/// written at, so a reader can time each tool call from its request line to its
/// response line. Appended last, so each event keeps its field order.
fn with_stream_timestamp(mut json: String) -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    if json.ends_with('}') {
        json.pop();
        let separator = if json.ends_with('{') { "" } else { "," };
        json.push_str(&format!("{separator}\"ts\":{ts}}}"));
    }
    json
}

/// Print missing required prerequisites and an available update at session
/// start, mirroring `biorouter doctor`. Best-effort; the update probe is
/// bounded (2s) so it never stalls startup.
async fn print_startup_notices() {
    use console::style;
    let missing: Vec<_> = biorouter::system::check_all()
        .into_iter()
        .filter(|d| d.required && !d.installed)
        .collect();
    for d in &missing {
        println!(
            "{} {} {}",
            style("⚠").yellow(),
            style(if d.timed_out {
                format!("{} did not answer in time.", d.display_name)
            } else {
                format!("{} not found.", d.display_name)
            })
            .yellow(),
            style("Run `biorouter doctor` to set up prerequisites").dim()
        );
    }
    if let Ok(Some(u)) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        biorouter::system::check_for_update(),
    )
    .await
    {
        if u.update_available {
            println!(
                "{} {} {}",
                style("↑").color256(137).bold(),
                style(format!("Biorouter {} is available", u.latest)).color256(137),
                style(format!(
                    "(you have {}). Install the latest release to upgrade",
                    u.current
                ))
                .dim()
            );
        }
    }
}

/// The environment variable a headless `biorouter run` reads its reasoning
/// effort from.
const RUN_EFFORT_ENV: &str = "BIOROUTER_RUN_EFFORT";

/// The reasoning effort a turn of this run asks for, from [`RUN_EFFORT_ENV`].
///
/// A headless run had no way to choose its effort: nobody can type `/effort`,
/// and the session's own effort defaults to Normal, so a benchmark could only
/// force low or high effort from a relay in front of the provider. The value
/// takes the names `/effort` takes (`quick`, `normal`, `deep`, or `low`,
/// `medium`, `high`). An interactive session ignores it, so `/effort` stays the
/// one control there. `Ok(None)` leaves the turn to the session's effort (unset,
/// blank, or interactive); `Err` carries a value that names no effort, which the
/// caller ignores with a warning.
///
/// Pure (no I/O), so the caller reads the environment and this is testable.
fn headless_run_effort(
    interactive: bool,
    raw: Option<&str>,
) -> std::result::Result<Option<biorouter::agents::effort::ReasoningEffort>, String> {
    let Some(raw) = raw.filter(|raw| !interactive && !raw.trim().is_empty()) else {
        return Ok(None);
    };
    biorouter::agents::effort::ReasoningEffort::parse(raw)
        .map(Some)
        .ok_or_else(|| raw.to_string())
}

/// The most characters of a job's name a [`jobs_left_running`] line carries.
const LEFT_RUNNING_NAME_CHARS: usize = 80;

/// One stderr line for each job of `session_id` still in `items` (the
/// process's active work) when a headless run ends.
///
/// A background shell job runs in its own process group with nothing tied to
/// this process, so it outlives the run and its line says it was left running.
/// A background tool job runs inside this process, so its line says it stops
/// when the run exits. A line names the job only by the active-work title the
/// run already showed (`job-3: build` reads `job-3 (build)`), on one line and
/// at most [`LEFT_RUNNING_NAME_CHARS`] characters of it. Another chat's work
/// and every other kind of work are left out.
///
/// Pure (no I/O), so the caller reads the registry and this is testable.
fn jobs_left_running(
    items: &[biorouter_mcp::active_work::ActiveWorkItem],
    session_id: &str,
) -> Vec<String> {
    use biorouter_mcp::active_work::ActiveWorkKind;
    let name = |title: &str| {
        let one_line: String = title
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        match one_line.split_once(": ") {
            Some((id, label)) if id.starts_with("job-") && !label.trim().is_empty() => format!(
                "{id} ({})",
                safe_truncate(label.trim(), LEFT_RUNNING_NAME_CHARS)
            ),
            _ => safe_truncate(one_line.trim(), LEFT_RUNNING_NAME_CHARS),
        }
    };
    items
        .iter()
        .filter(|item| item.session_id.as_deref() == Some(session_id))
        .filter_map(|item| match item.kind {
            ActiveWorkKind::BackgroundJob => Some(format!(
                "{} is still running; it was left running",
                name(&item.title)
            )),
            ActiveWorkKind::BackgroundTool => Some(format!(
                "{} is still running; it stops when this run exits",
                name(&item.title)
            )),
            _ => None,
        })
        .collect()
}

/// #40: the auto-decision for a tool-confirmation prompt that cannot be
/// answered, or `None` when the run is genuinely interactive.
///
/// A cliclack prompt in a headless run blocked for ~30 minutes on a keypress
/// that could never come — or, with no terminal at all, died as the opaque
/// `Error: not connected`. Auto-deny exactly when nobody can answer: the run
/// was started non-interactively (`biorouter run` without `-s`), or stdin is
/// not a TTY (piped/redirected). Denying is the only safe default; the
/// denial goes back to the model as a tool error so the turn continues.
///
/// `interactive && stdin_is_tty` is authoritative — a structured stdout
/// (`json` / `stream-json`) does NOT force a denial, because every piece of
/// prompt UI (cliclack renders on stderr, the security text is `eprintln!`ed,
/// cancel notices go to stderr in structured modes) stays off stdout, so the
/// document remains valid while a human answers on the terminal. The
/// `output_format` parameter is retained so the matrix test pins exactly
/// that: format must never flip the decision.
///
/// Pure (no I/O) so the full matrix is unit-testable without a pty.
fn headless_auto_decision(
    interactive: bool,
    _output_format: &str,
    stdin_is_tty: bool,
) -> Option<Permission> {
    if !interactive || !stdin_is_tty {
        Some(Permission::DenyUnanswered)
    } else {
        None
    }
}

/// Prompt user for tool call confirmation, returns the Permission selected.
///
/// `artefact` is what the call will file, when the card carries it (see
/// [`confirmation_artefact`]); it is printed between the card's prompt and the
/// question, so the person reads the exact text before choosing.
fn prompt_tool_confirmation(
    security_prompt: &Option<String>,
    artefact: Option<&str>,
    settings_card: bool,
) -> Result<Permission> {
    output::hide_thinking();

    // #40 defensive guard: even if a caller reaches this prompt without a
    // usable stdin (headless_auto_decision should have caught it), deny
    // explicitly instead of letting cliclack fail with the unexplained
    // `Error: not connected` (io::ErrorKind::NotConnected on a non-terminal).
    if !std::io::stdin().is_terminal() {
        eprintln!(
            "Tool call requires interactive approval but stdin is not a terminal - denied \
             automatically."
        );
        return Ok(Permission::DenyUnanswered);
    }

    let prompt = if let Some(security_message) = security_prompt {
        // stderr, where cliclack renders too: security-prompt text must never
        // reach stdout, which may be a structured document or a pipe (#40).
        eprintln!("\n{}", security_message);
        "Do you allow this tool call?".to_string()
    } else {
        "Biorouter would like to call the above tool, do you allow?".to_string()
    };
    if let Some(artefact) = artefact {
        // stderr for the same reason as the prompt above.
        eprintln!("\n{artefact}\n");
    }

    let select = if settings_card {
        let mut select = cliclack::select("Make this change?");
        for (value, label, hint) in SETTINGS_CARD_CHOICES {
            select = select.item(value, label, hint);
        }
        select
    } else if security_prompt
        .as_deref()
        .is_some_and(|prompt| prompt.starts_with("External folder access\n"))
    {
        cliclack::select(prompt)
            .item(
                Permission::DenyOnce,
                "Deny",
                "Keep this folder unavailable for this turn",
            )
            .item(
                Permission::AllowOnce,
                "Allow once",
                "Allow only the listed files for this operation",
            )
            .item(
                Permission::AlwaysAllow,
                "Allow for this session",
                "Include this folder's descendants until revoked or the app exits",
            )
            .item(
                Permission::Cancel,
                "Cancel",
                "Cancel the response and file operation",
            )
    } else if security_prompt.is_none() {
        cliclack::select(prompt)
            .item(Permission::DenyOnce, "Deny", "Deny the tool call")
            .item(Permission::AllowOnce, "Allow", "Allow the tool call once")
            .item(
                Permission::AlwaysAllow,
                "Always Allow",
                "Always allow the tool call",
            )
            .item(
                Permission::Cancel,
                "Cancel",
                "Cancel the AI response and tool call",
            )
    } else {
        cliclack::select(prompt)
            .item(Permission::DenyOnce, "Deny", "Deny the tool call")
            .item(Permission::AllowOnce, "Allow", "Allow the tool call once")
            .item(
                Permission::Cancel,
                "Cancel",
                "Cancel the AI response and tool call",
            )
    };

    // Enter alone never approves: every question opens on Deny, its first answer, so the keys
    // that move up stay on it. What was typed while the reply ran is dropped, so it neither
    // answers the question nor moves its choice.
    let mut select = select.initial_value(Permission::DenyOnce);
    if !typed_ahead_dropped("Not allowed") {
        return Ok(Permission::DenyUnanswered);
    }
    match select.interact() {
        Ok(p) => Ok(p),
        Err(e) => {
            if e.kind() == std::io::ErrorKind::Interrupted {
                Ok(Permission::Cancel)
            } else {
                Err(e.into())
            }
        }
    }
}

/// Drop what was typed before a question opens, so it neither answers the question nor moves its
/// choice. False when that fails, as it does while a large paste still arrives: the question is
/// then not asked, its answer is no, and one line that starts with `refused` says why, and what
/// becomes of the paste.
fn typed_ahead_dropped(refused: &str) -> bool {
    match crate::commands::shared_conversation::discard_terminal_input() {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!("a question was not asked: {error:#}");
            // Written in one piece: the terminal echoes the keys that still arrive between two.
            let line = format!(
                "{refused}: keys were still arriving when the question opened. If you pasted \
                 text, part of it was dropped and the rest goes to the chat as your next messages."
            );
            eprintln!("{line}");
            false
        }
    }
}

/// A settings card's answers in a terminal (agent-settings S5), in the order the line editor and
/// the TUI both show them: the card's text says what changes, and the person denies it or
/// allows it. Ctrl-C still stops the turn, as at every prompt.
pub(crate) const SETTINGS_CARD_CHOICES: [(Permission, &str, &str); 2] = [
    (Permission::DenyOnce, "Deny", "change nothing"),
    (Permission::AllowOnce, "Allow", "make this change"),
];

/// Whether `message` asks the terminal to answer a settings card, rather than the agent's own
/// permission prompt for a tool call.
pub(crate) fn is_settings_card(message: &Message) -> bool {
    message.content.iter().any(|content| {
        let MessageContent::ActionRequired(action) = content else {
            return false;
        };
        let ActionRequiredData::ToolConfirmation {
            tool_name,
            arguments,
            prompt,
            ..
        } = &action.data
        else {
            return false;
        };
        biorouter::settings::approval::is_settings_card(
            tool_name,
            prompt.as_deref(),
            &Value::Object(arguments.clone()),
        )
    })
}

/// Biorouter Copilot's answers in a terminal (AD-10), in the order the line editor and the TUI
/// both show them: keep it off, look only, or look and control. The first is the default.
pub(crate) const COMPUTER_USE_CHOICES: [(Option<ComputerUseGrant>, &str, &str); 3] = [
    (None, "Deny", "keep Biorouter Copilot off for this request"),
    (
        Some(ComputerUseGrant::Observe),
        "Only let it look",
        "look at your apps for this request, change nothing",
    ),
    (
        Some(ComputerUseGrant::Act),
        "Allow",
        "look at and control your apps for this request",
    ),
];

/// Ask the person how much Biorouter Copilot may do for this request. `None` declines, and so
/// do Enter alone and Esc: the question opens on Deny, and what was typed before it is dropped.
/// So does Ctrl+C, and on Unix cliclack raises its signal as well, which stops the turn.
fn computer_use_choice() -> std::io::Result<Option<ComputerUseGrant>> {
    if !typed_ahead_dropped("Not allowed") {
        return Ok(None);
    }
    let mut select = cliclack::select("Allow Biorouter Copilot for this request?");
    for (value, label, hint) in COMPUTER_USE_CHOICES {
        select = select.item(value, label, hint);
    }
    match select.initial_value(None).interact() {
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Ok(None),
        answer => answer,
    }
}

/// What a terminal says once the person allowed Biorouter Copilot.
pub(crate) fn computer_use_allowed_note(level: ComputerUseGrant) -> &'static str {
    match level {
        ComputerUseGrant::Act => {
            "Biorouter Copilot can look and control for this request. Press Ctrl-C to stop it."
        }
        ComputerUseGrant::Observe => {
            "Biorouter Copilot can look, and change nothing, for this request. Press Ctrl-C to stop it."
        }
    }
}

fn computer_use_needs_prompt(
    status: &biorouter::security::computer_use::ComputerUseStatus,
    last_challenge: Option<&str>,
) -> bool {
    status.requested
        && status.state == "approval_required"
        && last_challenge != Some(status.challenge_id.as_str())
}

/// What a confirmation asks the person to approve, when the card carries it
/// and nothing else in a terminal would show it.
///
/// `platform__report_bug` is that case. Its card holds the scrubbed issue that
/// approval files, while the tool-request line above the card shows only
/// the model's raw arguments, and `find_tool_confirmation` hands the surfaces
/// only the prompt. The desktop draws the card's `body`; without this the
/// classic CLI and the TUI approved a public issue unseen. Other tools are left
/// alone: their arguments ARE what the tool-request line already shows.
fn confirmation_artefact(message: &Message) -> Option<String> {
    message.content.iter().find_map(|content| {
        let MessageContent::ActionRequired(action) = content else {
            return None;
        };
        let ActionRequiredData::ToolConfirmation {
            tool_name,
            arguments,
            ..
        } = &action.data
        else {
            return None;
        };
        if tool_name == biorouter::settings::approval::CARD_TOOL {
            // A settings card's list or long value, which its text says is "below".
            return biorouter::settings::approval::values_below(&Value::Object(arguments.clone()));
        }
        if tool_name != biorouter::agents::bug_report::REPORT_BUG_TOOL_NAME {
            return None;
        }
        let body = arguments.get("body")?.as_str()?;
        let field = |key: &str| arguments.get(key).and_then(Value::as_str);
        Some(format!(
            "──── Bug report for {} ────\nTitle: {}\n\n{}\n──── End of the report ────",
            field("repository").unwrap_or("the issue tracker"),
            field("title").unwrap_or_default(),
            body.trim_end()
        ))
    })
}

/// What a terminal says when an approval card's window closed before anyone
/// answered it: the daemon took no decision, and the tool was not run. One
/// sentence for every terminal surface (this prompt, the TUI modal, and
/// `biorouter session send` / `attach`), as the desktop card has one state.
pub(crate) const APPROVAL_EXPIRED: &str =
    "Expired: this approval was not answered in time, so the tool was not run. Ask again to retry.";

/// The line a terminal adds after an answer that reached no waiting call.
///
/// `Unknown` is a card nothing waits on any more. An in-process prompt holds
/// the reply stream while it is open, so the agent's own permission prompt
/// cannot expire under it; a call parked elsewhere (a bridged or platform
/// approval) keeps its own clock and can, and a decision for it then lands
/// nowhere. Saying nothing would read as approved.
pub(crate) fn late_confirmation_note(
    outcome: &biorouter::agents::ConfirmationOutcome,
) -> Option<&'static str> {
    matches!(outcome, biorouter::agents::ConfirmationOutcome::Unknown).then_some(APPROVAL_EXPIRED)
}

struct ConfirmationIds {
    card_id: String,
    tool_request_id: Option<String>,
}

impl ConfirmationIds {
    fn cancel(self, messages: &mut Conversation) {
        // Bridged cards have no local provider call to answer.
        if let Some(id) = self.tool_request_id {
            answer_interrupted_tool_calls(messages, Some(&id));
        }
    }
}

// Snapshot the association before the person answers: the waiter can expire
// while the prompt is open, and stopping the stream removes it.
fn find_tool_confirmation(
    message: &Message,
    tool_request_id: impl FnOnce(&str) -> Option<String>,
) -> Option<(ConfirmationIds, Option<String>)> {
    for content in &message.content {
        if let MessageContent::ActionRequired(action) = content {
            if let ActionRequiredData::ToolConfirmation { id, prompt, .. } = &action.data {
                let ids = ConfirmationIds {
                    card_id: id.clone(),
                    tool_request_id: tool_request_id(id),
                };
                return Some((ids, prompt.clone()));
            }
        }
    }
    None
}

/// Handle MCP notification event (logging or progress)
///
/// `extension_id` is what the agent attaches to the event, which is the id of
/// the tool request the notification arrived under — the key live shell output
/// is reordered by.
#[allow(clippy::too_many_arguments)]
fn handle_mcp_notification(
    extension_id: &str,
    notification: &ServerNotification,
    progress_bars: &mut output::McpSpinners,
    shell_order: &mut shell_output_order::ShellOutputOrder,
    is_stream_json_mode: bool,
    interactive: bool,
    is_json_mode: bool,
    debug: bool,
) {
    match notification {
        ServerNotification::LoggingMessageNotification(log_notif) => {
            let (formatted, subagent_id, notif_type) =
                format_logging_notification(&log_notif.params.data, debug);

            if is_stream_json_mode {
                emit_stream_event(&StreamEvent::Notification {
                    extension_id: extension_id.to_string(),
                    data: NotificationData::Log {
                        message: formatted.clone(),
                    },
                });
            } else {
                display_log_notification(
                    &formatted,
                    subagent_id.as_deref(),
                    notif_type.as_deref(),
                    ShellLine {
                        key: extension_id,
                        seq: shell_output_seq(&log_notif.params.data),
                        order: shell_order,
                    },
                    progress_bars,
                    interactive,
                    is_json_mode,
                );
            }
        }
        ServerNotification::ProgressNotification(prog_notif) => {
            if is_stream_json_mode {
                emit_stream_event(&StreamEvent::Notification {
                    extension_id: extension_id.to_string(),
                    data: NotificationData::Progress {
                        progress: prog_notif.params.progress,
                        total: prog_notif.params.total,
                        message: prog_notif.params.message.clone(),
                    },
                });
            } else {
                progress_bars.update(
                    &prog_notif.params.progress_token.0.to_string(),
                    prog_notif.params.progress,
                    prog_notif.params.total,
                    prog_notif.params.message.as_deref(),
                );
            }
        }
        _ => (),
    }
}

/// Format a logging notification from MCP, returns (formatted_message, subagent_id, notification_type)
fn format_logging_notification(
    data: &Value,
    debug: bool,
) -> (String, Option<String>, Option<String>) {
    match data {
        Value::String(s) => (s.clone(), None, None),
        Value::Object(o) => {
            if let Some(Value::String(msg)) = o.get("message") {
                let subagent_id = o.get("subagent_id").and_then(|v| v.as_str());
                let notification_type = o.get("type").and_then(|v| v.as_str());

                let formatted = match notification_type {
                    Some("subagent_created") | Some("completed") | Some("terminated") => {
                        format!("subagent: {}", msg)
                    }
                    Some("tool_usage") | Some("tool_completed") | Some("tool_error") => {
                        format!("tool: {}", msg)
                    }
                    Some("message_processing") | Some("turn_progress") => {
                        format!("status: {}", msg)
                    }
                    Some("response_generated") => {
                        let config = Config::global();
                        let min_priority = config
                            .get_param::<f32>("BIOROUTER_CLI_MIN_PRIORITY")
                            .ok()
                            .unwrap_or(output::DEFAULT_CLI_MIN_PRIORITY);

                        if min_priority > 0.1 && !debug {
                            if let Some(response_content) = msg.strip_prefix("Responded: ") {
                                format!("response: {}", safe_truncate(response_content, 100))
                            } else {
                                format!("response: {}", msg)
                            }
                        } else {
                            format!("response: {}", msg)
                        }
                    }
                    _ => msg.to_string(),
                };
                (
                    formatted,
                    subagent_id.map(str::to_string),
                    notification_type.map(str::to_string),
                )
            } else if let Some(Value::String(output)) = o.get("output") {
                let notification_type = o.get("type").and_then(|v| v.as_str()).map(str::to_string);
                (output.to_owned(), None, notification_type)
            } else if let Some(result) = format_task_execution_notification(data) {
                result
            } else {
                (data.to_string(), None, None)
            }
        }
        v => (v.to_string(), None, None),
    }
}

/// Where a `shell_output` line sits: the tool call it belongs to, its place in
/// that command's output, and the buffer that puts it there.
struct ShellLine<'a> {
    key: &'a str,
    seq: Option<u64>,
    order: &'a mut shell_output_order::ShellOutputOrder,
}

/// The `seq` of a live `shell_output` notification: its place among the lines
/// its command streamed. `None` from a server that predates the numbering, or
/// for any other notification.
fn shell_output_seq(data: &Value) -> Option<u64> {
    data.get("seq").and_then(Value::as_u64)
}

/// Print live shell output lines the reorder buffer released, in the order it
/// released them. Nothing at all — not even hiding the spinner — when there
/// are none, which is the common case of a line that has to wait.
fn print_shell_output_lines(
    lines: Vec<String>,
    progress_bars: &mut output::McpSpinners,
    interactive: bool,
) {
    if lines.is_empty() {
        return;
    }
    if interactive {
        let _ = progress_bars.hide();
    }
    for line in lines {
        println!("{}", line);
    }
}

/// Release the held live output of every tool call `message` answers.
fn finish_shell_output_for_responses(
    shell_order: &mut shell_output_order::ShellOutputOrder,
    message: &Message,
) -> Vec<String> {
    let mut lines = Vec::new();
    for content in &message.content {
        if let MessageContent::ToolResponse(response) = content {
            lines.extend(shell_order.finish(&response.id));
        }
    }
    lines
}

/// Display a logging notification based on its type and context
fn display_log_notification(
    formatted_message: &str,
    subagent_id: Option<&str>,
    notification_type: Option<&str>,
    shell_line: ShellLine<'_>,
    progress_bars: &mut output::McpSpinners,
    interactive: bool,
    is_json_mode: bool,
) {
    if subagent_id.is_some() {
        if interactive {
            let _ = progress_bars.hide();
            if !is_json_mode {
                println!("{}", console::style(formatted_message).green().dim());
            }
        } else if !is_json_mode {
            progress_bars.log(formatted_message);
        }
    } else if let Some(ntype) = notification_type {
        if ntype == TASK_EXECUTION_NOTIFICATION_TYPE {
            if interactive {
                let _ = progress_bars.hide();
            }
            if !is_json_mode {
                print!("{}", formatted_message);
                std::io::stdout().flush().unwrap();
            }
        } else if ntype == "shell_output" {
            // Nothing is printed in json mode, so nothing is held for it
            // either: the buffer only ever holds lines that will print.
            if !is_json_mode {
                let ShellLine { key, seq, order } = shell_line;
                let ready = order.accept(key, seq, formatted_message.to_string(), Instant::now());
                print_shell_output_lines(ready, progress_bars, interactive);
            }
        }
    } else if output::is_showing_thinking() {
        output::set_thinking_message(&formatted_message.to_string());
    } else {
        progress_bars.log(formatted_message);
    }
}

/// Log tool request/response metrics
fn log_tool_metrics(message: &Message, messages: &Conversation) {
    for content in &message.content {
        if let MessageContent::ToolRequest(tool_request) = content {
            if let Ok(tool_call) = &tool_request.tool_call {
                tracing::info!(
                    counter.biorouter.tool_calls = 1,
                    tool_name = %tool_call.name,
                    "Tool call started"
                );
            }
        }
        if let MessageContent::ToolResponse(tool_response) = content {
            let tool_name = messages
                .iter()
                .rev()
                .find_map(|msg| {
                    msg.content.iter().find_map(|c| {
                        if let MessageContent::ToolRequest(req) = c {
                            if req.id == tool_response.id {
                                req.tool_call.as_ref().ok().map(|tc| tc.name.clone())
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or_else(|| "unknown".to_string().into());

            let result_status = if tool_response.tool_result.is_ok() {
                "success"
            } else {
                "error"
            };
            tracing::info!(
                counter.biorouter.tool_completions = 1,
                tool_name = %tool_name,
                result = %result_status,
                "Tool call completed"
            );
        }
    }
}

/// The machine-checkable abort code for a raw agent error — the
/// classification shared by the reply-construction failure paths (primary
/// and elicitation-response replies) and the mid-stream `Err` branch, so all
/// report identically in structured output. Classified by downcast in
/// `biorouter` (#31): a session-store (sqlx) failure gets its own
/// `session_store_failure` wire code and exit code instead of blaming the
/// provider for a local db problem.
fn reply_abort_code(e: &anyhow::Error) -> TurnAbortCode {
    biorouter::agents::turn_abort::classify_agent_error(e)
}

/// Record a failed reply uniformly (#31/#41): stderr + the stream-json
/// `error` event via [`handle_agent_error`], then the machine-checkable
/// `aborted` event. Returns the classified abort code — the caller MUST
/// store it in `last_abort` and fall through to the one finalizer
/// (`emit_final_output`); never bypass that with `?`, which left json-mode
/// stdout empty and stream-json without a terminating `complete`. Shared by
/// the reply-construction failure paths (primary AND elicitation-response
/// replies) and the mid-stream `Err` branch. A free function (not `&mut
/// self`) so it can run while the reply stream still borrows the agent.
#[must_use]
fn record_reply_failure(
    e: &anyhow::Error,
    output_format: &str,
    store: &ActiveSessionStore,
) -> TurnAbortCode {
    let is_stream_json_mode = output_format == "stream-json";
    handle_agent_error(e, is_stream_json_mode, store);
    let code = reply_abort_code(e);
    if is_stream_json_mode {
        emit_stream_event(&StreamEvent::Aborted {
            code: code.wire_code().to_string(),
            error: e.to_string(),
        });
    }
    code
}

/// Handle and display an agent error
fn handle_agent_error(e: &anyhow::Error, is_stream_json_mode: bool, store: &ActiveSessionStore) {
    let error_msg = e.to_string();

    if is_stream_json_mode {
        emit_stream_event(&StreamEvent::Error {
            error: error_msg.clone(),
        });
    }

    if e.downcast_ref::<biorouter::providers::errors::ProviderError>()
        .map(|provider_error| {
            matches!(
                provider_error,
                biorouter::providers::errors::ProviderError::ContextLengthExceeded(_)
            )
        })
        .unwrap_or(false)
    {
        if !is_stream_json_mode {
            output::render_text(
                "Compaction requested. Should have happened in the agent!",
                Some(Color::Yellow),
                true,
            );
        }
        warn!("Compaction requested. Should have happened in the agent!");
    }

    if !is_stream_json_mode {
        eprintln!("Error: {}", error_msg);
    }
    // #31: a raw SQLite dump ("error returned from database…") tells the user
    // nothing actionable. Name the ACTIVE store and its likely causes on
    // stderr.
    if let Some(hint) = session_store_error_hint(&error_msg, store) {
        eprintln!("{}", hint);
    }
}

/// The session store a run actually writes: the shared
/// `<data_dir>/sessions/sessions.db`, or the private per-run temp store a
/// `--no-session` run gets (#31). Carried into error hints so they name the
/// store that actually failed instead of always blaming the shared one.
#[derive(Debug, Clone, PartialEq)]
enum ActiveSessionStore {
    Shared(PathBuf),
    Private(PathBuf),
}

/// A human-readable stderr hint for session-store failures, or `None` when the
/// error is not store-shaped. Pure so the matching is unit-testable. The
/// advice follows the ACTIVE store: a run already on its private
/// `--no-session` store cannot be contending with other biorouter processes,
/// and recommending `--no-session` to it would be nonsense.
fn session_store_error_hint(error_msg: &str, store: &ActiveSessionStore) -> Option<String> {
    let store_shaped = error_msg.contains("error returned from database")
        || error_msg.contains("sessions.db")
        || error_msg.contains("messages.msg_uid");
    if !store_shaped {
        return None;
    }
    Some(match store {
        ActiveSessionStore::Shared(path) => format!(
            "The session store ({}) rejected an operation. If another biorouter \
             process (the desktop app, biorouterd, or a concurrent run) is using \
             the same store, retry once it is idle, or use `--no-session` for a \
             fully isolated run.",
            path.display()
        ),
        ActiveSessionStore::Private(path) => format!(
            "This run's private session store ({}) rejected an operation. The \
             store is exclusive to this `--no-session` run, so another biorouter \
             process is not the cause. Check for a full disk or the OS temp \
             directory being cleaned mid-run, then retry.",
            path.display()
        ),
    })
}

/// The planner provider for plan mode.
///
/// Issue #56 Gate H: `session` is the classification of the chat whose whole
/// message list is about to be handed to this provider. It is a parameter rather
/// than something read here because this function has no session — and it is not
/// optional, so a future caller cannot forget it by omission.
async fn get_reasoner(
    session: biorouter::privacy::SessionClassification,
) -> Result<Arc<dyn Provider>, anyhow::Error> {
    use biorouter::model::ModelConfig;
    use biorouter::providers::create;

    let config = Config::global();

    // Try planner-specific provider first, fallback to default provider
    let provider = if let Ok(provider) = config.get_param::<String>("BIOROUTER_PLANNER_PROVIDER") {
        provider
    } else {
        println!("WARNING: BIOROUTER_PLANNER_PROVIDER not found. Using default provider...");
        config
            .get_biorouter_provider()
            .expect("No provider configured. Run 'biorouter configure' first")
    };

    // Try planner-specific model first, fallback to default model
    let model = if let Ok(model) = config.get_param::<String>("BIOROUTER_PLANNER_MODEL") {
        model
    } else {
        println!("WARNING: BIOROUTER_PLANNER_MODEL not found. Using default model...");
        config
            .get_biorouter_model()
            .expect("No model configured. Run 'biorouter configure' first")
    };

    let model_config =
        ModelConfig::new_with_context_env(model, Some("BIOROUTER_PLANNER_CONTEXT_LIMIT"))?;
    let reasoner = create(&provider, model_config).await?;

    // Issue #56 Gate H. AFTER `create`, because the tier is a property of what
    // this instance actually resolved and not of the name that was asked for —
    // `create` can hand back a composite whose lead is somebody else entirely.
    // Constructing a provider discloses nothing; `plan_with_reasoner_model`,
    // which hands it the whole message list, is what would — and it is
    // downstream of this `?` on the ONE path (`Session::plan`) that both plan
    // entry points now share.
    biorouter::privacy::assert_alt_provider_allowed(
        "plan mode",
        reasoner.as_ref(),
        session,
        "BIOROUTER_PLANNER_PROVIDER",
    )?;

    Ok(reasoner)
}

/// Format elapsed time duration
/// Shows seconds if less than 60, otherwise shows minutes:seconds
fn format_elapsed_time(duration: std::time::Duration) -> String {
    let total_secs = duration.as_secs();
    if total_secs < 60 {
        format!("{:.2}s", duration.as_secs_f64())
    } else {
        let minutes = total_secs / 60;
        let seconds = total_secs % 60;
        format!("{}m {:02}s", minutes, seconds)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn compact_asks_first_except_in_a_decision_chat() {
        assert!(super::compact_confirmation("openai")
            .is_some_and(|prompt| prompt.contains("condense the message history")));
        assert_eq!(super::compact_confirmation("ollama_decision"), None);
        assert_eq!(super::compact_confirmation("baseten_decision"), None);
    }

    fn confirmation_card(tool_name: &str, arguments: serde_json::Value) -> super::Message {
        super::Message::assistant().with_content(
            super::MessageContent::action_required_with_context(
                "req-1",
                tool_name.to_string(),
                arguments.as_object().unwrap().clone(),
                Some("Publish this bug report to the public issue tracker?".to_string()),
                None,
                None,
            ),
        )
    }

    fn pending_approval_batch() -> super::Conversation {
        let tool = || {
            Ok(rmcp::model::CallToolRequestParams {
                name: "developer__shell".into(),
                arguments: None,
                meta: None,
                task: None,
            })
        };
        super::Conversation::new_unvalidated([
            super::Message::user().with_text("Check the files."),
            super::Message::assistant()
                .with_tool_request("provider-42", tool())
                .with_tool_request("sibling", tool()),
        ])
    }

    #[test]
    fn cancelled_approval_answers_the_provider_call_before_continuation() {
        let card = confirmation_card("developer__shell", serde_json::json!({}));
        let mut pending = std::collections::HashMap::from([("req-1", "provider-42".to_owned())]);
        let (ids, _) = super::find_tool_confirmation(&card, |id| pending.get(id).cloned()).unwrap();
        assert_eq!(ids.card_id, "req-1");
        pending.clear();
        let mut messages = pending_approval_batch();
        ids.cancel(&mut messages);
        let reply = messages.last().unwrap();
        assert_eq!(reply.content.len(), 2);
        assert_eq!(
            reply.get_tool_response_ids(),
            std::collections::HashSet::from(["provider-42", "sibling"])
        );
        let super::MessageContent::ToolResponse(result) = &reply.content[0] else {
            panic!("expected the first tool's cancellation");
        };
        assert_eq!(result.id, "provider-42");
        assert_eq!(
            result.tool_result.as_ref().unwrap_err().code,
            super::ErrorCode::INVALID_REQUEST
        );
        messages.push(super::Message::assistant().with_text("Stopped."));
        messages.push(super::Message::user().with_text("Continue."));
        super::Conversation::new(messages.into_messages())
            .expect("no orphaned tool calls or responses");
    }

    #[test]
    fn cancelled_approval_does_not_duplicate_a_completed_sibling() {
        let mut messages = pending_approval_batch();
        messages.push(
            super::Message::user()
                .with_tool_response("sibling", Ok(rmcp::model::CallToolResult::success(vec![]))),
        );
        let card = confirmation_card("developer__shell", serde_json::json!({}));
        let (completed, _) =
            super::find_tool_confirmation(&card, |_| Some("sibling".into())).unwrap();
        completed.cancel(&mut messages);
        assert_eq!(messages.len(), 3);

        let (ids, _) =
            super::find_tool_confirmation(&card, |_| Some("provider-42".into())).unwrap();
        ids.cancel(&mut messages);
        assert_eq!(messages.len(), 4);
        assert_eq!(
            messages.last().unwrap().get_tool_response_ids(),
            std::collections::HashSet::from(["provider-42"])
        );
    }

    #[test]
    fn cancelled_approval_without_a_local_waiter_leaves_other_calls_alone() {
        let (card, _) = settings_card_message();
        for mapping in [None, Some("unrelated".to_owned())] {
            let mut messages = pending_approval_batch();
            let (ids, _) = super::find_tool_confirmation(&card, |_| mapping).unwrap();
            assert_eq!(ids.card_id, "req-settings");
            ids.cancel(&mut messages);
            assert_eq!(messages.len(), 2);
            assert!(messages.last().unwrap().get_tool_response_ids().is_empty());
        }
    }

    /// An answer that reached no waiting call is said as an expiry, the one
    /// state the desktop card shows; a delivered or refused one adds nothing.
    #[test]
    fn an_answer_nothing_waited_on_is_said_as_expired() {
        use biorouter::agents::ConfirmationOutcome;
        assert_eq!(
            super::late_confirmation_note(&ConfirmationOutcome::Unknown),
            Some(super::APPROVAL_EXPIRED)
        );
        assert!(super::APPROVAL_EXPIRED.starts_with("Expired"));
        assert!(super::APPROVAL_EXPIRED.contains("Ask again"));
        assert_eq!(
            super::late_confirmation_note(&ConfirmationOutcome::Delivered),
            None
        );
        assert_eq!(
            super::late_confirmation_note(&ConfirmationOutcome::Unproven),
            None
        );
    }

    #[test]
    fn a_bug_report_card_shows_the_exact_issue_before_approval() {
        let card = confirmation_card(
            biorouter::agents::bug_report::REPORT_BUG_TOOL_NAME,
            serde_json::json!({
                "repository": "github.com/BaranziniLab/biorouter",
                "title": "Chart panel is blank for one row",
                "body": "**Describe the bug**\n\nThe panel is blank.\n",
                "labels": ["bug"],
                "chatPrivacyTier": "public",
            }),
        );
        let artefact = super::confirmation_artefact(&card).expect("the report is shown");
        assert!(
            artefact.contains("github.com/BaranziniLab/biorouter"),
            "{artefact}"
        );
        assert!(artefact.contains("Title: Chart panel is blank for one row"));
        assert!(artefact.contains("**Describe the bug**\n\nThe panel is blank.\n"));
        // The card's id and prompt still come from the same message.
        let (ids, prompt) = super::find_tool_confirmation(&card, |_| None).unwrap();
        assert_eq!(ids.card_id, "req-1");
        assert!(prompt.is_some());
    }

    /// A real settings card, as the host parks it: the change of a list, whose value the
    /// card's text says is "below".
    pub(crate) fn settings_card_message() -> (super::Message, String) {
        use biorouter::settings::approval::{card, CardChange, ReachCounts};
        use biorouter::settings::registry::{registry, Tier};
        let (from, to) = (
            serde_json::json!([]),
            serde_json::json!([{"type": "shell", "command": "cargo test --workspace"}]),
        );
        let card = card(
            &[CardChange {
                entry: registry().entry("safety.done_gate_checks").unwrap(),
                key: None,
                from: &from,
                to: &to,
                tier: Tier::Card,
                open_chats_keep: true,
            }],
            ReachCounts::default(),
        )
        .unwrap();
        let message = super::Message::assistant().with_content(
            super::MessageContent::action_required_with_context(
                "req-settings",
                biorouter::settings::approval::CARD_TOOL.to_string(),
                card.arguments.as_object().unwrap().clone(),
                Some(card.summary.clone()),
                None,
                None,
            ),
        );
        (message, card.summary)
    }

    /// The classic prompt shows a settings card's whole text and every value it says is below,
    /// and offers Deny and Allow only (agent-settings S5).
    #[test]
    fn the_classic_prompt_shows_a_settings_card_whole_with_deny_and_allow() {
        let (message, summary) = settings_card_message();
        assert!(super::is_settings_card(&message));
        let (ids, prompt) = super::find_tool_confirmation(&message, |_| None).unwrap();
        assert_eq!(ids.card_id, "req-settings");
        assert_eq!(prompt.as_deref(), Some(summary.as_str()));
        assert!(summary.contains("shown in full below"), "{summary}");
        let below = super::confirmation_artefact(&message).expect("the value is shown");
        assert!(below.contains("cargo test --workspace"), "{below}");
        let labels: Vec<&str> = super::SETTINGS_CARD_CHOICES
            .iter()
            .map(|(_, label, _)| *label)
            .collect();
        assert_eq!(labels, ["Deny", "Allow"]);
        assert_eq!(
            super::SETTINGS_CARD_CHOICES
                .iter()
                .map(|(value, _, _)| value.clone())
                .collect::<Vec<_>>(),
            [
                biorouter::permission::Permission::DenyOnce,
                biorouter::permission::Permission::AllowOnce
            ]
        );
        // The agent's own prompt for a `settings__change` call is not a card.
        let own_prompt = confirmation_card(
            biorouter::settings::approval::CARD_TOOL,
            serde_json::json!({"changes": [{"id": "terminal.theme", "value": "dark"}]}),
        );
        assert!(!super::is_settings_card(&own_prompt));
        assert_eq!(super::confirmation_artefact(&own_prompt), None);
    }

    #[test]
    fn other_cards_add_nothing_to_the_prompt() {
        let shell = confirmation_card(
            "developer__shell",
            serde_json::json!({"command": "ls", "body": "not an issue"}),
        );
        assert_eq!(super::confirmation_artefact(&shell), None);
        let bodiless = confirmation_card(
            biorouter::agents::bug_report::REPORT_BUG_TOOL_NAME,
            serde_json::json!({"title": "t"}),
        );
        assert_eq!(super::confirmation_artefact(&bodiless), None);
        assert_eq!(
            super::confirmation_artefact(&super::Message::assistant().with_text("hello")),
            None
        );
    }

    /// The terminal offers the card's three answers, declines by default, and says what was
    /// allowed in the person's words.
    #[test]
    fn computer_use_choices_offer_look_only_and_decline_by_default() {
        use biorouter::security::computer_use::ComputerUseGrant;
        let labels: Vec<_> = super::COMPUTER_USE_CHOICES
            .iter()
            .map(|(value, label, _)| (*value, *label))
            .collect();
        assert_eq!(
            labels,
            vec![
                (None, "Deny"),
                (Some(ComputerUseGrant::Observe), "Only let it look"),
                (Some(ComputerUseGrant::Act), "Allow"),
            ]
        );
        assert!(
            super::computer_use_allowed_note(ComputerUseGrant::Observe).contains("change nothing")
        );
        assert!(super::computer_use_allowed_note(ComputerUseGrant::Act).contains("control"));
    }

    /// [`super::computer_use_choice`] alone at a pseudo terminal, in a child of this test
    /// binary. No chat runs, so nothing can start Copilot.
    #[cfg(unix)]
    struct CopilotQuestion {
        child: std::process::Child,
        keyboard: std::fs::File,
        screen: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    }

    #[cfg(unix)]
    impl CopilotQuestion {
        /// Starts the child; `typed` already waits at its terminal.
        fn open(typed: &str) -> Self {
            use std::io::{Read, Write};
            use std::os::fd::{FromRawFd, OwnedFd};
            use std::process::{Command, Stdio};

            let (mut master, mut slave) = (-1, -1);
            // SAFETY: openpty writes two new descriptors into `master` and `slave`; the name, the
            // settings and the size are not asked for or given.
            let rc = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(rc, 0, "openpty: {}", std::io::Error::last_os_error());
            // SAFETY: both descriptors are new and owned by nothing else.
            let (master, slave) =
                unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
            let mut keyboard = std::fs::File::from(master);
            keyboard.write_all(typed.as_bytes()).unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--nocapture", "--test-threads=1"])
                .arg("session::tests::keys_typed_before_the_copilot_question_never_answer_it")
                .env(COPILOT_QUESTION, "1")
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut terminal = keyboard.try_clone().unwrap();
            let screen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let shown = std::sync::Arc::clone(&screen);
            std::thread::spawn(move || {
                let mut bytes = [0u8; 4096];
                while let Ok(count @ 1..) = terminal.read(&mut bytes) {
                    // Not the echo of the key that a test types over and over, nor the bell.
                    let drawn = bytes[..count].iter().filter(|b| ![b'~', 7].contains(b));
                    shown.lock().unwrap().extend(drawn);
                }
            });
            Self {
                child,
                keyboard,
                screen,
            }
        }

        fn shows(&self, text: &str) -> bool {
            String::from_utf8_lossy(&self.screen.lock().unwrap()).contains(text)
        }

        /// Waits until the question, or the line that says it was not asked, is on the screen.
        /// True for the question.
        fn asks(&mut self) -> bool {
            self.wait_for(&[NOT_ASKED, "Allow Biorouter Copilot"]);
            !self.shows(NOT_ASKED)
        }

        /// Waits until one of `texts` is on the screen.
        fn wait_for(&mut self, texts: &[&str]) {
            let mut ended = None;
            for _ in 0..3000 {
                if texts.iter().any(|text| self.shows(text)) {
                    return;
                }
                if let Some(status) = self.child.try_wait().unwrap() {
                    // The last it wrote may still be on its way to the screen.
                    let ended = ended.get_or_insert_with(std::time::Instant::now);
                    if ended.elapsed() > std::time::Duration::from_secs(1) {
                        panic!("it ended ({status}) before {texts:?}:\n{}", self.wrote());
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("it never showed one of {texts:?}, {}", self.stands());
        }

        /// What the child wrote until it ended.
        fn wrote(&mut self) -> String {
            use std::io::Read;
            let mut output = Vec::new();
            if let Some(mut stdout) = self.child.stdout.take() {
                let _ = stdout.read_to_end(&mut output);
            }
            output.extend(self.screen.lock().unwrap().iter());
            String::from_utf8_lossy(&output).into_owned()
        }

        /// Where the child stands, as Linux tells it: a failure on a hosted runner leaves nothing
        /// else to look at.
        fn stands(&self) -> String {
            if !cfg!(target_os = "linux") {
                return "and only Linux says where it stands".to_string();
            }
            let [wchan, syscall] = ["wchan", "syscall"].map(|file| {
                std::fs::read_to_string(format!("/proc/{}/{file}", self.child.id()))
                    .unwrap_or_else(|error| error.to_string())
            });
            format!("wchan: {}, syscall: {}", wchan.trim(), syscall.trim())
        }

        /// Presses `keys` one by one, once the question still waits after a moment.
        fn press(&mut self, keys: &[&str]) {
            use std::io::Write;
            std::thread::sleep(std::time::Duration::from_millis(500));
            let waits = self.child.try_wait().unwrap().is_none();
            assert!(waits, "it was answered before a key was pressed");
            for key in keys {
                let _ = self.keyboard.write_all(key.as_bytes());
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }

        /// What it answered, and whether Ctrl+C was signalled, which is what stops a turn.
        fn answer(mut self) -> String {
            for _ in 0..1500 {
                if self.child.try_wait().unwrap().is_some() {
                    let output = self.child.wait_with_output().unwrap();
                    let output = String::from_utf8_lossy(&output.stdout).into_owned();
                    let answer = output.lines().find_map(|line| line.split_once("answer: "));
                    return answer.expect(&output).1.to_string();
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
            panic!("the question still waits for an answer");
        }
    }

    #[cfg(unix)]
    const COPILOT_QUESTION: &str = "BIOROUTER_TEST_COPILOT_QUESTION";

    /// What the child writes when it runs, a moment before the question opens.
    #[cfg(unix)]
    const ABOUT_TO_ASK: &str = "The question opens next.";

    #[cfg(unix)]
    const NOT_ASKED: &str = "Not allowed: keys were still arriving when the question opened. If \
                             you pasted text, part of it was dropped and the rest goes to the chat \
                             as your next messages.";

    /// `typed` typed before the question opens, then `pressed` once it waits.
    #[cfg(unix)]
    fn answer_copilot_question(typed: &str, pressed: &[&str]) -> String {
        let mut question = CopilotQuestion::open(typed);
        assert!(question.asks(), "not asked after {typed:?}");
        question.press(pressed);
        question.answer()
    }

    #[cfg(unix)]
    #[test]
    fn keys_typed_before_the_copilot_question_never_answer_it() {
        if std::env::var_os(COPILOT_QUESTION).is_some() {
            // Listens for Ctrl+C as a turn does while it asks.
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let interrupt = tokio::signal::unix::SignalKind::interrupt();
                let mut interrupted = tokio::signal::unix::signal(interrupt).unwrap();
                eprintln!("{ABOUT_TO_ASK}");
                std::thread::sleep(std::time::Duration::from_millis(200));
                let answer = super::computer_use_choice();
                let signalled =
                    tokio::time::timeout(std::time::Duration::from_millis(200), interrupted.recv());
                println!("\nanswer: {answer:?}, Ctrl+C: {}", signalled.await.is_ok());
            });
            return;
        }
        for typed in ["\x1b[B\x1b[B\r", "jj", "later, ok\r", "\r", ""] {
            let answer = answer_copilot_question(typed, &["\r"]);
            assert_eq!(answer, "Ok(None), Ctrl+C: false", "after {typed:?}");
        }
    }

    /// Deny is the first answer, so the keys that move up stay on it.
    #[cfg(unix)]
    #[test]
    fn the_copilot_question_allows_only_after_a_move_down() {
        for pressed in [&["\x1b[A", "\r"][..], &["h", "\r"], &["o", "k", "\r"]] {
            let answer = answer_copilot_question("", pressed);
            assert_eq!(answer, "Ok(None), Ctrl+C: false", "{pressed:?}");
        }
        let answer = answer_copilot_question("", &["\x1b[B", "\r"]);
        assert_eq!(answer, "Ok(Some(Observe)), Ctrl+C: false");
    }

    /// Both are a Deny here. Ctrl+C also signals the process, and the turn that listens stops.
    #[cfg(unix)]
    #[test]
    fn esc_and_ctrl_c_deny_the_copilot_question() {
        let answer = answer_copilot_question("", &["\x1b"]);
        assert_eq!(answer, "Ok(None), Ctrl+C: false");
        let answer = answer_copilot_question("", &["\x03"]);
        assert_eq!(answer, "Ok(None), Ctrl+C: true");
    }

    /// With keys that arrive without a pause, the question is not asked and the answer is Deny.
    /// They may pause just as it opens: it is then asked, and Enter denies. No key typed here can
    /// move the choice, so this says nothing about a paste that holds one of those.
    ///
    /// The keys start once the child runs, as in a chat, and stop by themselves after two seconds.
    /// While they last, Linux can hold a program that is just starting in its terminal code. Keys
    /// that started with the child held it there, so it asked nothing, or only when they stopped.
    #[cfg(unix)]
    #[test]
    fn a_copilot_question_while_keys_keep_arriving_is_not_asked() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let refused = (1..=20).any(|_| {
            let mut question = CopilotQuestion::open("");
            question.wait_for(&[ABOUT_TO_ASK]);
            let mut keyboard = question.keyboard.try_clone().unwrap();
            let typing = std::sync::Arc::new(AtomicBool::new(true));
            let still = std::sync::Arc::clone(&typing);
            std::thread::spawn(move || {
                use std::io::Write;
                let start = std::time::Instant::now();
                while still.load(Ordering::SeqCst)
                    && start.elapsed() < std::time::Duration::from_secs(2)
                    && keyboard.write_all(&[b'~'; 1024]).is_ok()
                {}
            });
            let asked = question.asks();
            typing.store(false, Ordering::SeqCst);
            if asked {
                question.press(&["\r"]);
            }
            assert_eq!(question.answer(), "Ok(None), Ctrl+C: false");
            !asked
        });
        assert!(refused, "every question was asked");
    }

    #[test]
    fn computer_use_prompt_requires_host_request_and_new_challenge() {
        let mut status = biorouter::security::computer_use::ComputerUseStatus {
            activity_id: None,
            runtime: serde_json::json!({}),
            enabled: true,
            session_id: "chat".into(),
            provider: "provider".into(),
            model: "model".into(),
            destination: "destination".into(),
            target: "host".into(),
            disclosure: "disclosure".into(),
            state: "approval_required".into(),
            challenge_id: "challenge".into(),
            public_model: true,
            handoff_required: true,
            requested: false,
            grant: None,
        };
        assert!(!super::computer_use_needs_prompt(&status, None));
        status.requested = true;
        assert!(super::computer_use_needs_prompt(&status, None));
        assert!(!super::computer_use_needs_prompt(
            &status,
            Some("challenge")
        ));
        for state in ["active", "stopped"] {
            status.state = state.into();
            assert!(!super::computer_use_needs_prompt(&status, None));
        }
    }
    use super::*;
    use std::time::Duration;

    /// A `CliSession` over a private store rooted at `manager`'s directory,
    /// with its session row already created — the shape of a `--no-session`
    /// run, minus extensions and provider.
    pub(super) async fn test_cli_session(
        manager: std::sync::Arc<biorouter::session::SessionManager>,
        output_format: &str,
    ) -> CliSession {
        use biorouter::agents::AgentConfig;
        use biorouter::config::permission::PermissionManager;
        use biorouter::session::session_manager::SessionType;

        let session = manager
            .create_session(
                std::env::temp_dir(),
                "CLI Test Session".to_string(),
                SessionType::Hidden,
            )
            .await
            .expect("create the test session row");
        let agent = Agent::with_config(AgentConfig::new(
            manager,
            PermissionManager::instance(),
            None,
            BioRouterMode::Auto,
        ));
        CliSession::new(
            agent,
            session.id,
            false,
            None,
            None,
            None,
            None,
            output_format.to_string(),
        )
        .await
    }

    #[tokio::test]
    async fn process_message_keeps_the_response_loop_off_its_callers_stack() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager, "text").await;
        let turn = session.process_message(
            Message::user().with_text("weather"),
            false,
            CancellationToken::new(),
        );
        let size = std::mem::size_of_val(&turn);
        assert!(size <= 8 * 1024, "CLI message future grew to {size} bytes");
    }

    /// A model that is asked and never answers: a turn the person stops while
    /// the model is still working. `asked` is notified on each request.
    pub(super) struct UnansweringModel {
        pub(super) asked: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl Provider for UnansweringModel {
        fn metadata() -> biorouter::providers::base::ProviderMetadata {
            biorouter::providers::base::ProviderMetadata::empty()
        }
        fn get_name(&self) -> &str {
            "unanswering-test"
        }
        fn get_model_config(&self) -> biorouter::model::ModelConfig {
            biorouter::model::ModelConfig::new_or_fail("test-model")
        }
        async fn complete_with_model(
            &self,
            _model_config: &biorouter::model::ModelConfig,
            _system: &str,
            _messages: &[Message],
            _tools: &[rmcp::model::Tool],
        ) -> Result<
            (Message, biorouter::providers::base::ProviderUsage),
            biorouter::providers::errors::ProviderError,
        > {
            self.asked.notify_one();
            std::future::pending().await
        }
    }

    /// A model that answers every request at once with [`ANSWER`].
    struct AnsweringModel;

    const ANSWER: &str = "Foxes are quick.";

    #[async_trait::async_trait]
    impl Provider for AnsweringModel {
        fn metadata() -> biorouter::providers::base::ProviderMetadata {
            biorouter::providers::base::ProviderMetadata::empty()
        }
        fn get_name(&self) -> &str {
            "answering-test"
        }
        fn get_model_config(&self) -> biorouter::model::ModelConfig {
            biorouter::model::ModelConfig::new_or_fail("test-model")
        }
        async fn complete_with_model(
            &self,
            _model_config: &biorouter::model::ModelConfig,
            _system: &str,
            _messages: &[Message],
            _tools: &[rmcp::model::Tool],
        ) -> Result<
            (Message, biorouter::providers::base::ProviderUsage),
            biorouter::providers::errors::ProviderError,
        > {
            Ok((
                Message::assistant().with_text(ANSWER),
                biorouter::providers::base::ProviderUsage::new(
                    "test-model".to_string(),
                    biorouter::providers::base::Usage::new(Some(10), Some(5), Some(15)),
                ),
            ))
        }
    }

    /// Whether `message` is the note a cancelled turn leaves, however the agent
    /// stores it (text the model reads, or an inline notice).
    pub(super) fn is_cancel_note(message: &Message) -> bool {
        let note = biorouter::agents::stopped_turn::TURN_STOPPED_NOTICE;
        message.content.iter().any(|content| match content {
            MessageContent::Text(text) => text.text.trim() == note,
            MessageContent::SystemNotification(notice) => notice.msg.trim() == note,
            _ => false,
        })
    }

    /// What the store holds for `session_id`, in order.
    pub(super) async fn stored_messages(
        manager: &biorouter::session::SessionManager,
        session_id: &str,
    ) -> Vec<Message> {
        manager
            .get_session(session_id, true)
            .await
            .unwrap()
            .conversation
            .map(|conversation| conversation.messages().to_vec())
            .unwrap_or_default()
    }

    /// CANCEL-NOTE, the classic REPL's door: a turn the person cancels before it
    /// finishes leaves the one note every surface leaves, stored where the model
    /// and the person read it, and the person's message stays. The REPL used to
    /// drop the stream, store nothing, print its own "Interrupted before the model
    /// replied and removed the last message." and take the message out of its
    /// copy of the chat (while the store kept it).
    #[tokio::test]
    async fn a_cancelled_classic_turn_stores_one_cancel_note_and_keeps_the_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager.clone(), "text").await;
        let asked = Arc::new(tokio::sync::Notify::new());
        session
            .agent
            .update_provider(
                Arc::new(UnansweringModel {
                    asked: asked.clone(),
                }),
                &session.session_id,
            )
            .await
            .unwrap();
        let prompt = "Write one sentence about foxes.";
        session.push_message(Message::user().with_text(prompt));

        // The person's Ctrl-C, once the model has been asked.
        let cancel = CancellationToken::new();
        let stopper = {
            let cancel = cancel.clone();
            tokio::spawn(async move {
                asked.notified().await;
                cancel.cancel();
            })
        };
        tokio::time::timeout(
            Duration::from_secs(60),
            session.process_agent_response(false, cancel),
        )
        .await
        .expect("the cancelled turn ends")
        .unwrap();
        stopper.await.unwrap();

        let stored = stored_messages(&manager, &session.session_id).await;
        assert_eq!(
            stored.iter().filter(|m| is_cancel_note(m)).count(),
            1,
            "one cancel note is stored: {stored:#?}"
        );
        let prompt_at = stored
            .iter()
            .position(|m| m.role == rmcp::model::Role::User && m.as_concat_text() == prompt)
            .unwrap_or_else(|| panic!("the stored chat keeps the prompt: {stored:#?}"));
        let note_at = stored.iter().position(is_cancel_note).unwrap();
        assert!(
            prompt_at < note_at,
            "the note follows the prompt: {stored:#?}"
        );

        let local = session.messages.messages();
        assert!(
            local
                .iter()
                .any(|m| m.role == rmcp::model::Role::User && m.as_concat_text() == prompt),
            "the chat's own copy keeps the prompt: {local:#?}"
        );
        assert_eq!(
            local.iter().filter(|m| is_cancel_note(m)).count(),
            1,
            "and the one note: {local:#?}"
        );
    }

    /// A turn that finished before the person's Ctrl-C arrived is whole: its
    /// reply is stored, and no cancel note is.
    #[tokio::test]
    async fn a_classic_turn_that_finished_before_the_cancel_stores_no_note() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager.clone(), "text").await;
        session
            .agent
            .update_provider(Arc::new(AnsweringModel), &session.session_id)
            .await
            .unwrap();
        let prompt = "Write one sentence about foxes.";
        session.push_message(Message::user().with_text(prompt));

        let cancel = CancellationToken::new();
        tokio::time::timeout(
            Duration::from_secs(60),
            session.process_agent_response(false, cancel.clone()),
        )
        .await
        .expect("the turn ends")
        .unwrap();
        // Too late: the turn is over.
        cancel.cancel();

        let stored = stored_messages(&manager, &session.session_id).await;
        assert!(
            stored
                .iter()
                .any(|m| m.role == rmcp::model::Role::Assistant && m.as_concat_text() == ANSWER),
            "the reply is stored: {stored:#?}"
        );
        assert!(
            !stored.iter().any(is_cancel_note),
            "a finished turn leaves no cancel note: {stored:#?}"
        );
        assert!(!session.messages.messages().iter().any(is_cancel_note));
    }

    /// The skill updates this session makes in the background wait for its turn
    /// (`commands::skill::session_turns`), so the turn must be seen while the
    /// model works and be over once it ends, however it ends: cancelled, whole,
    /// failed, or answered by a command without the model.
    #[tokio::test]
    async fn a_turn_is_seen_by_the_skill_updates_until_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager.clone(), "text").await;
        let turns = crate::commands::skill::session_turns(session.agent.clone());
        assert!(!turns.running(), "a new session is in no turn");

        // Cancelled while the model works.
        let asked = Arc::new(tokio::sync::Notify::new());
        session
            .agent
            .update_provider(
                Arc::new(UnansweringModel {
                    asked: asked.clone(),
                }),
                &session.session_id,
            )
            .await
            .unwrap();
        session.push_message(Message::user().with_text("Write one sentence about foxes."));
        let cancel = CancellationToken::new();
        let watcher = {
            let (cancel, turns) = (cancel.clone(), turns.clone());
            tokio::spawn(async move {
                asked.notified().await;
                let seen = turns.running();
                cancel.cancel();
                seen
            })
        };
        tokio::time::timeout(
            Duration::from_secs(60),
            session.process_agent_response(false, cancel),
        )
        .await
        .expect("the cancelled turn ends")
        .unwrap();
        assert!(watcher.await.unwrap(), "the model worked and no turn ran");
        assert!(!turns.running(), "a cancelled turn still runs");

        // A command that answers without the model.
        session.push_message(Message::user().with_text("/effort deep"));
        session
            .process_agent_response(false, CancellationToken::default())
            .await
            .unwrap();
        assert!(!turns.running(), "a command's turn still runs");

        // A whole turn.
        session
            .agent
            .update_provider(Arc::new(AnsweringModel), &session.session_id)
            .await
            .unwrap();
        session.push_message(Message::user().with_text("And one about bears."));
        tokio::time::timeout(
            Duration::from_secs(60),
            session.process_agent_response(false, CancellationToken::default()),
        )
        .await
        .expect("the turn ends")
        .unwrap();
        assert!(!turns.running(), "a whole turn still runs");

        // One that fails: this session's row is gone.
        manager.delete_session(&session.session_id).await.unwrap();
        session.push_message(Message::user().with_text("And one about owls."));
        let _ = tokio::time::timeout(
            Duration::from_secs(60),
            session.process_agent_response(false, CancellationToken::default()),
        )
        .await
        .expect("the failed turn ends");
        assert!(!turns.running(), "a failed turn still runs");
    }

    /// W1-24: a backend slash command (`/effort deep`) yields the person's own prompt
    /// back ahead of its answer, carrying the id the store gave it. The classic REPL
    /// printed that copy as a second "/effort deep" and kept the prompt twice, once
    /// without the id and once with it.
    #[tokio::test]
    async fn a_backend_command_keeps_its_prompt_once() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager, "text").await;
        session.push_message(Message::user().with_text("/effort deep"));
        session
            .process_agent_response(false, CancellationToken::default())
            .await
            .unwrap();
        let messages = session.messages.messages();
        let prompts: Vec<&Message> = messages
            .iter()
            .filter(|message| message.role == rmcp::model::Role::User)
            .collect();
        assert_eq!(prompts.len(), 1, "{messages:#?}");
        assert_eq!(prompts[0].as_concat_text(), "/effort deep");
        assert!(prompts[0].id.is_some(), "the stored copy is the one kept");
        assert_eq!(
            messages.len(),
            2,
            "the prompt and the answer: {messages:#?}"
        );
        assert!(
            matches!(
                messages[1].content.as_slice(),
                [MessageContent::SystemNotification(note)] if note.msg.contains("deep")
            ),
            "the answer is the effort notice: {messages:#?}"
        );
    }

    /// `/workflow` refuses a chat a Crew grant restricts BEFORE the model is
    /// asked to summarise it, with the sentence the desktop shows, and saves
    /// nothing. It asked nothing, so the workflow a model wrote from the
    /// channel's context landed in the library, where it can be shared and run
    /// outside the channel's permissions. A chat no grant restricts goes on to
    /// generation as before (which fails here, as this agent has no model), so
    /// the refusal is Crew's and not a refusal of every capture.
    ///
    /// In a process of its own, because the Crew registry is read once per
    /// process and this test saves the one it reads.
    #[tokio::test]
    async fn slash_workflow_refuses_a_crew_chat_before_the_model_is_asked() {
        use biorouter::agents::AgentConfig;
        use biorouter::config::permission::PermissionManager;
        use biorouter::session::session_manager::SessionType;

        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let dir = tempfile::TempDir::new().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            dir.path().to_path_buf(),
        ));
        let mut chats = Vec::new();
        for name in ["Crew task", "Plain chat"] {
            chats.push(
                manager
                    .create_session(
                        dir.path().to_path_buf(),
                        name.to_string(),
                        SessionType::User,
                    )
                    .await
                    .unwrap()
                    .id,
            );
        }
        crate::commands::session::restrict_by_crew_grant(&[&chats[0]]);

        for (id, expected) in [
            (&chats[0], WorkflowCapture::Refused),
            (&chats[1], WorkflowCapture::NotSaved),
        ] {
            let agent = Agent::with_config(AgentConfig::new(
                manager.clone(),
                PermissionManager::instance(),
                None,
                BioRouterMode::Auto,
            ));
            let mut cli = CliSession::new(
                agent,
                id.clone(),
                false,
                None,
                None,
                None,
                None,
                "text".to_string(),
            )
            .await;
            cli.push_message(Message::user().with_text(
                "<crew_context>cohort-7 enrolment notes</crew_context> Summarize them.",
            ));
            let target = dir.path().join(format!("{id}.yaml"));
            assert_eq!(
                cli.handle_workflow(Some(target.display().to_string()))
                    .await,
                expected,
                "{id}"
            );
            assert!(!target.exists(), "{id}: a workflow was written");
        }
    }

    /// #40: the full decision matrix for tool-confirmation prompts.
    /// `interactive && stdin_is_tty` is authoritative: those runs keep the
    /// prompt regardless of output format (all prompt UI renders on stderr,
    /// so a structured stdout stays a valid document). Everything else
    /// auto-denies so a headless run cannot block on a keypress that will
    /// never come (the ~30-minute hang) or die as `Error: not connected`.
    /// #543: a headless run's whole turn, stream drain included, runs inside the
    /// unattended scope, so the agent refuses an approval in words that say
    /// nobody could be asked rather than this loop answering "declined". A
    /// source pin like the scheduler's: the property is where the scope sits.
    #[test]
    fn a_headless_run_drains_its_turn_inside_the_unattended_scope() {
        let source = include_str!("mod.rs");
        let headless = source
            .split("pub async fn headless(&mut self, prompt: String)")
            .nth(1)
            .and_then(|rest| rest.split("\n    }\n").next())
            .expect("Session::headless body");
        assert!(
            headless.contains("without_human_surface(self.process_message("),
            "the turn must run inside the unattended scope: {headless}"
        );
        // Without it an extension's question is refused before this loop can say it was asked.
        assert!(headless.contains("user_surface::this_host_ends_questions();"));
        // `process_message` drains the reply stream inline; a spawned drain
        // would leave the task-local scope behind.
        let process = source
            .split("async fn process_agent_response(")
            .nth(1)
            .expect("process_agent_response body");
        assert!(process.contains("result = stream.next() =>"));
    }

    /// `BIOROUTER_RUN_EFFORT` sets a headless run's effort by the names
    /// `/effort` takes, is ignored by an interactive session, and a value that
    /// names no effort is reported rather than read as one.
    #[test]
    fn a_headless_run_takes_its_effort_from_the_environment() {
        use biorouter::agents::effort::ReasoningEffort;
        for (raw, effort) in [
            ("quick", ReasoningEffort::Quick),
            ("low", ReasoningEffort::Quick),
            ("normal", ReasoningEffort::Normal),
            ("medium", ReasoningEffort::Normal),
            ("deep", ReasoningEffort::Deep),
            (" HIGH ", ReasoningEffort::Deep),
        ] {
            assert_eq!(
                headless_run_effort(false, Some(raw)),
                Ok(Some(effort)),
                "{raw}"
            );
            assert_eq!(headless_run_effort(true, Some(raw)), Ok(None), "{raw}");
        }
        assert_eq!(headless_run_effort(false, None), Ok(None));
        assert_eq!(headless_run_effort(false, Some("  ")), Ok(None));
        assert_eq!(
            headless_run_effort(false, Some("extreme")),
            Err("extreme".to_string())
        );
        assert_eq!(headless_run_effort(true, Some("extreme")), Ok(None));
        // The turn's SessionConfig carries it: the wiring is where the
        // property is, so pin it in the source like the scope above.
        let source = include_str!("mod.rs");
        let process = source
            .split("async fn process_agent_response(")
            .nth(1)
            .and_then(|rest| rest.split("let user_message = self").next())
            .expect("process_agent_response head");
        assert!(
            process.contains("headless_run_effort(interactive, run_effort.as_deref())"),
            "{process}"
        );
        assert!(
            process.contains("            reasoning_effort,\n"),
            "{process}"
        );
    }

    #[test]
    fn headless_auto_decision_covers_the_full_matrix() {
        // Interactive TTY runs keep the prompt — for EVERY output format.
        // Structured stdout must never flip an answerable prompt into a
        // silent denial; the prompt UI lives on stderr.
        for output_format in ["text", "json", "stream-json"] {
            assert_eq!(
                headless_auto_decision(true, output_format, true),
                None,
                "interactive TTY must prompt, not auto-deny (format={output_format})"
            );
        }

        // Non-interactive (headless `biorouter run -t ...`): deny.
        assert_eq!(
            headless_auto_decision(false, "text", true),
            Some(Permission::DenyUnanswered)
        );
        // No TTY on stdin (piped/redirected/CI): deny, even if "interactive".
        assert_eq!(
            headless_auto_decision(true, "text", false),
            Some(Permission::DenyUnanswered)
        );
        assert_eq!(
            headless_auto_decision(true, "json", false),
            Some(Permission::DenyUnanswered)
        );

        // Fully headless combinations: still a plain denial (never Cancel —
        // the turn must CONTINUE with the denial as a tool error).
        for output_format in ["text", "json", "stream-json"] {
            for stdin_is_tty in [true, false] {
                let decision = headless_auto_decision(false, output_format, stdin_is_tty);
                assert_eq!(
                    decision,
                    Some(Permission::DenyUnanswered),
                    "non-interactive must always auto-deny (format={output_format}, tty={stdin_is_tty})"
                );
            }
        }
    }

    /// #40: `interactive(Some(prompt))` — a classic interactive TTY session
    /// that merely STARTS with a prompt argument — must run that first turn
    /// with `interactive = true` (which `process_message` now threads through
    /// instead of hardcoding `false`). The matrix rows below pin what each
    /// wiring produces on a real TTY: the true the entry point now passes
    /// keeps the prompt; the false it used to hardcode auto-denied approvals
    /// and auto-cancelled elicitations in that first turn.
    #[test]
    fn initial_prompt_turn_keeps_interactivity() {
        for output_format in ["text", "json", "stream-json"] {
            // interactive(Some(prompt)) => process_message(msg, true, ..):
            assert_eq!(
                headless_auto_decision(true, output_format, true),
                None,
                "an interactive session with an initial prompt must keep its \
                 prompts (format={output_format})"
            );
            // the old hardcoded false on the SAME run:
            assert_eq!(
                headless_auto_decision(false, output_format, true),
                Some(Permission::DenyUnanswered),
                "hardcoding interactive=false forced auto-denial \
                 (format={output_format})"
            );
        }
    }

    /// Issue #56 Task 31. The CLI has to recognise Gate B's refusal to follow it
    /// with a terminal repair, and it recognises it by the shared marker rather
    /// than by a phrase retyped here.
    #[test]
    fn a_gate_b_refusal_is_recognised_by_its_marker_and_ordinary_replies_are_not() {
        let session = biorouter::session::session_manager::Session {
            provider_name: Some("anthropic".into()),
            privacy_tier: biorouter::privacy::SessionClassification::Private,
            ..Default::default()
        };
        let refusal =
            Message::assistant().with_text(biorouter::privacy::refusal::turn_refusal(&session));
        assert!(is_privacy_turn_refusal(&refusal));

        assert!(!is_privacy_turn_refusal(
            &Message::assistant().with_text("Sure, here is the analysis you asked for.")
        ));
        // Not merely "mentions privacy": an assistant that talks ABOUT the
        // feature must not have a repair block stapled to its answer.
        assert!(!is_privacy_turn_refusal(&Message::assistant().with_text(
            "This chat is private, so only a private model may run in it."
        )));
    }

    /// Issue #56 Gate H. CLI plan mode is a documented first-class feature and
    /// a complete private→public transcript leak: `Session::plan` clones the
    /// WHOLE message list and hands it to a provider built from
    /// `BIOROUTER_PLANNER_PROVIDER` (or, failing that, the global default),
    /// which the session row never records. Neither `Agent::update_provider`
    /// nor `Agent::reply` is on that path, so Gates A–F are all blind to it.
    ///
    /// `handle_plan_mode` is driven here rather than `Session::plan` directly
    /// because it is one of the two *entry points* a user reaches — and since
    /// both of them (`/plan <text>` and a message typed while `RunMode::Plan`
    /// is set) now funnel through the single `Session::plan`, driving either
    /// one covers the barrier for both.
    ///
    /// The planner here is a REAL provider — an Ollama-engine instance pointed
    /// at a host that is not this machine, which is exactly how `tier()` decides
    /// Public — reached through `with_config_overrides` rather than by mutating
    /// the process environment. The host is a `.invalid` name, so if the gate
    /// ever stopped refusing, the completion that followed would fail to
    /// resolve rather than reach anybody.
    #[tokio::test]
    async fn cli_plan_mode_refuses_to_ship_a_private_transcript_elsewhere() {
        use biorouter::config::with_config_overrides;
        use biorouter::privacy::SessionClassification;
        use biorouter::session::SessionManager;
        use std::collections::HashMap;

        fn planner(host: &str) -> HashMap<String, String> {
            HashMap::from([
                (
                    "BIOROUTER_PLANNER_PROVIDER".to_string(),
                    "ollama".to_string(),
                ),
                ("BIOROUTER_PLANNER_MODEL".to_string(), "qwen3".to_string()),
                ("OLLAMA_HOST".to_string(), host.to_string()),
            ])
        }
        const OFF_MACHINE: &str = "https://api.example-saas.invalid";
        const THIS_MACHINE: &str = "http://localhost:11434";

        // The gate discriminates, in both directions, before anything else is
        // asserted — otherwise a `get_reasoner` that refused unconditionally
        // would pass the interesting half below.
        assert_eq!(
            with_config_overrides(
                planner(OFF_MACHINE),
                get_reasoner(SessionClassification::Public)
            )
            .await
            .expect("a public chat may plan on a public model")
            .tier(),
            biorouter::privacy::ProviderTier::Public,
        );
        assert!(
            with_config_overrides(
                planner(THIS_MACHINE),
                get_reasoner(SessionClassification::Private)
            )
            .await
            .is_ok(),
            "a private chat may plan on a private model"
        );

        let tmp = tempfile::tempdir().unwrap();
        let sm = std::sync::Arc::new(SessionManager::new(tmp.path().to_path_buf()));
        let mut session = test_cli_session(std::sync::Arc::clone(&sm), "text").await;
        sm.update(&session.session_id)
            .raise_privacy(SessionClassification::Private, "test:gate-h")
            .apply()
            .await
            .expect("mark the chat private");

        let err = with_config_overrides(
            planner(OFF_MACHINE),
            session.handle_plan_mode(input::PlanCommandOptions {
                message_text: "summarise".to_string(),
            }),
        )
        .await
        .expect_err("plan mode must refuse to ship a private transcript to a public model");
        let err = err.to_string();
        assert!(
            err.contains("BIOROUTER_PLANNER_PROVIDER"),
            "the refusal has to name the knob that fixes it, got: {err}"
        );
        assert!(
            err.to_lowercase().contains("private"),
            "the refusal has to say why, got: {err}"
        );
    }

    /// #31: a real session-store failure (here: the pool is closed, the same
    /// sqlx error shape a broken/locked db produces inside `Agent::reply`)
    /// must classify as `SessionStore` — its own wire code and exit code —
    /// while non-store errors keep the provider classification. This is the
    /// classification `record_reply_failure` stamps into `last_abort`, so
    /// json/stream-json `error` codes and the process exit code stop blaming
    /// the provider for a local db problem.
    #[tokio::test]
    async fn store_failures_get_their_own_abort_code() {
        use biorouter::session::SessionManager;

        let tmp = tempfile::tempdir().unwrap();
        let sm = SessionManager::new(tmp.path().to_path_buf());
        let session = sm
            .create_session(
                tmp.path().to_path_buf(),
                "AbortCode".to_string(),
                biorouter::session::session_manager::SessionType::Hidden,
            )
            .await
            .unwrap();
        sm.close().await;

        let store_error = sm
            .add_message(&session.id, &Message::user().with_text("x"))
            .await
            .expect_err("a closed pool must fail the write");
        let code = reply_abort_code(&store_error);
        assert_eq!(code, TurnAbortCode::SessionStore);
        assert_eq!(code.wire_code(), "session_store_failure");
        assert_eq!(
            code.exit_code(),
            biorouter::agents::turn_abort::exit::SESSION_STORE
        );

        // Anything without a sqlx error in its chain keeps the provider
        // classification.
        assert!(matches!(
            reply_abort_code(&anyhow::anyhow!("403 Forbidden")),
            TurnAbortCode::ProviderFailure { .. }
        ));
    }

    /// #31: a session-store failure must gain an actionable stderr hint that
    /// names the ACTIVE store; unrelated errors must not.
    #[test]
    fn session_store_errors_get_a_named_store_hint() {
        let db_error = "error returned from database: (code: 2067) UNIQUE constraint failed: \
             messages.session_id, messages.msg_uid";

        let shared =
            ActiveSessionStore::Shared(PathBuf::from("/data/biorouter/sessions/sessions.db"));
        let hint =
            session_store_error_hint(db_error, &shared).expect("a database error is store-shaped");
        assert!(
            hint.contains("/data/biorouter/sessions/sessions.db"),
            "hint must name the shared store"
        );
        assert!(
            hint.contains("--no-session"),
            "the shared-store hint must offer the isolated-run escape"
        );

        assert_eq!(
            session_store_error_hint("Request failed: 403 Forbidden", &shared),
            None,
            "provider errors are not store-shaped"
        );
    }

    /// #31: a run already on its private `--no-session` store must get a hint
    /// naming THAT store — not the shared sessions.db it never touched, and
    /// not a recommendation to use the flag it is already using.
    #[test]
    fn private_store_errors_name_the_private_store() {
        let db_error = "error returned from database: (code: 2067) UNIQUE constraint failed: \
             messages.session_id, messages.msg_uid";

        let private = ActiveSessionStore::Private(PathBuf::from(
            "/tmp/biorouter-no-session-abc/sessions/sessions.db",
        ));
        let hint =
            session_store_error_hint(db_error, &private).expect("a database error is store-shaped");
        assert!(
            hint.contains("/tmp/biorouter-no-session-abc/sessions/sessions.db"),
            "hint must name the private per-run store, got: {hint}"
        );
        assert!(
            !hint.contains("use `--no-session`"),
            "the private-store hint must not recommend the flag the run already uses"
        );
        assert!(
            !hint.contains("another biorouter process (") && !hint.contains("desktop app"),
            "the private store is exclusive to this run; contention advice is wrong: {hint}"
        );
    }

    /// #40/#31: interruption prose belongs on stderr exactly in the
    /// structured modes — `json` stdout must stay ONE valid document and
    /// `stream-json` a sequence of events — while text mode keeps rendering
    /// it on stdout for humans.
    #[test]
    fn interruption_prose_routes_by_output_format() {
        assert!(!CliSession::interruption_prose_belongs_on_stderr("text"));
        assert!(CliSession::interruption_prose_belongs_on_stderr("json"));
        assert!(CliSession::interruption_prose_belongs_on_stderr(
            "stream-json"
        ));
    }

    /// #31: the elicitation-response failure path (record the abort, cancel,
    /// `handle_interrupted_messages`, finalizer) must leave a json-mode
    /// stdout holding a single valid document. The prose the handler used to
    /// print to stdout in every mode now goes to stderr in structured modes
    /// (pinned above), and the recovery prompt it pushes reaches structured
    /// consumers through the document's `messages` instead.
    #[tokio::test]
    async fn json_mode_interruption_yields_one_valid_document() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager, "json").await;

        // The aftermath of a failed elicitation reply: the abort is recorded
        // and the interruption handler runs over a turn whose last message
        // is a user tool-response (the loop was mid-tool-call).
        session.last_abort = Some(TurnAbortCode::SessionStore);
        let mut tool_response = Message::user();
        tool_response.content.push(MessageContent::tool_response(
            "req-1",
            Err(ErrorData {
                code: ErrorCode::INTERNAL_ERROR,
                message: std::borrow::Cow::from("interrupted"),
                data: None,
            }),
        ));
        session.messages.push(tool_response);
        session.handle_interrupted_messages().await.unwrap();

        // The one thing emit_final_output prints on stdout in json mode.
        let document = session.build_json_document().await.unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&document).expect("stdout must be a single valid JSON document");
        assert_eq!(parsed["metadata"]["status"], "failed");
        assert_eq!(parsed["metadata"]["error"], "session_store_failure");
        assert!(
            document.contains("The tool calling loop was interrupted"),
            "the recovery prompt must reach structured consumers via `messages`"
        );
    }

    /// #31: `headless()` closes the private `--no-session` store before
    /// returning, but `cli.rs` logs session completion AFTERWARDS via
    /// `get_session` — which used to query the closed pool and report zero
    /// tokens/messages for every no-session run. The final row is now
    /// snapshotted at close, so completion telemetry sees the real counts.
    #[tokio::test]
    async fn no_session_completion_stats_survive_the_store_close() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager.clone(), "text").await;

        // Real activity in the private store: two messages and a token total.
        manager
            .add_message(&session.session_id, &Message::user().with_text("hi"))
            .await
            .unwrap();
        manager
            .add_message(
                &session.session_id,
                &Message::assistant().with_text("hello"),
            )
            .await
            .unwrap();
        manager
            .update(&session.session_id)
            .total_tokens(Some(1234))
            .apply()
            .await
            .unwrap();

        // Tear down exactly as headless() does before cli.rs logs completion.
        session.hold_ephemeral_store_dir(tmp);
        session.close_ephemeral_store().await;

        // The store really is closed and gone...
        assert!(
            manager
                .get_session(&session.session_id, false)
                .await
                .is_err(),
            "the private store must be closed after teardown"
        );
        // ...yet the completion telemetry the caller logs still sees the run.
        let logged = session
            .get_session()
            .await
            .expect("completion logging must still see the run after close");
        assert_eq!(logged.message_count, 2, "real message count, not zero");
        assert_eq!(
            logged.total_tokens,
            Some(1234),
            "real token total, not zero"
        );
    }

    /// A subagent `parent` started, with its delegated run in flight on a token
    /// of its own, exactly as a spawn's is.
    fn running_child(
        parent: &str,
        child: &str,
    ) -> std::sync::Arc<biorouter::agents::subagent_handle::BackgroundSubagent> {
        let handle = biorouter::agents::subagent_handle::BackgroundSubagent::register(
            parent,
            child,
            "delegated work",
            CancellationToken::new(),
        );
        assert!(handle.is_running());
        handle
    }

    /// Item B: Ctrl-C in a terminal session stops the subagents the chat
    /// started, not only its own turn, and says how many.
    #[test]
    fn ctrl_c_stops_the_chats_running_subagents() {
        let parent = "p10-cli-ctrl-c-parent";
        let first = running_child(parent, "p10-cli-ctrl-c-child-1");
        let second = running_child(parent, "p10-cli-ctrl-c-child-2");
        let other = running_child("p10-cli-ctrl-c-other-parent", "p10-cli-ctrl-c-other");

        let line = stop_subagents_after_ctrl_c(parent);

        assert_eq!(
            line.as_deref(),
            Some("Also stopped 2 subagents this chat started.")
        );
        assert!(first.is_cancelled() && second.is_cancelled());
        assert_eq!(
            first.stop_cause(),
            Some(biorouter::agents::subagent_handle::ChildStopCause::ParentStopped)
        );
        assert!(!other.is_cancelled(), "another chat's subagent was stopped");
        assert_eq!(
            stop_subagents_after_ctrl_c("p10-cli-ctrl-c-childless"),
            None,
            "a chat with no subagents says nothing"
        );
        for handle in [&first, &second, &other] {
            handle.complete(
                biorouter::agents::subagent_result::SubagentResult::from_error("test cleanup"),
            );
        }
    }

    /// Item 9: a session waits for a decision request that answers late, and
    /// says nothing about it once it has; one that never answers within the
    /// grace is named in a note.
    #[tokio::test]
    async fn a_session_settles_late_decision_answers_before_it_ends() {
        // Released during the wait: no note.
        let guard = biorouter::decision::late::enter_in_flight();
        let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let releaser = {
            let released = released.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                released.store(true, std::sync::atomic::Ordering::SeqCst);
                drop(guard);
            })
        };
        assert_eq!(
            settle_late_decision_answers(Duration::from_secs(20)).await,
            None
        );
        assert!(
            released.load(std::sync::atomic::Ordering::SeqCst),
            "the session ended before the late answer arrived"
        );
        releaser.await.unwrap();

        // Never released within the grace: the note says so.
        let held = biorouter::decision::late::enter_in_flight();
        let note = settle_late_decision_answers(Duration::from_millis(50))
            .await
            .expect("an unanswered request is named");
        assert!(note.starts_with("note: "), "{note}");
        assert!(
            note.ends_with(
                "decision request(s) had not answered when this session ended; if the provider \
                 bills them, Biorouter does not count it."
            ),
            "{note}"
        );
        drop(held);
        assert_eq!(late_unsettled_session_note(0), None);
        assert_eq!(
            late_unsettled_session_note(2).as_deref(),
            Some(
                "note: 2 decision request(s) had not answered when this session ended; if the \
                 provider bills them, Biorouter does not count it."
            )
        );
    }

    /// H-6's wiring: what `headless` turns into exit status 3 is read from
    /// this chat's stored plan. A plan whose phases are open but unchecked is
    /// not held; one with a phase left blocked is, and is named.
    #[tokio::test]
    async fn a_run_reads_its_plan_to_tell_a_held_end_from_a_finished_one() {
        use biorouter::agents::orchestration_plan::{
            self as orchestration_plan, OrchestratePhaseInput, PlanPhaseInput, PLAN_STATE,
            PLAN_VERSION,
        };
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let session = test_cli_session(manager.clone(), "text").await;
        assert!(session.supervision_stopped().await.is_none(), "no plan");

        let phase = |id: &str| OrchestratePhaseInput {
            phase: PlanPhaseInput {
                id: id.into(),
                title: format!("{id} title"),
                kind: Some("research".into()),
                goal: None,
                depends_on: Vec::new(),
            },
            gate: None,
            monitors: None,
        };
        let plan = orchestration_plan::apply_workflow_plan(
            "Screen",
            None,
            vec![phase("screen"), phase("report")],
            chrono::Utc::now(),
        )
        .unwrap();
        let mut record = orchestration_plan::plan_record(&plan);
        let write = |record: serde_json::Value| {
            let manager = manager.clone();
            let id = session.session_id.clone();
            async move {
                manager
                    .update_extension_state(&id, PLAN_STATE, PLAN_VERSION, |_| Ok(record))
                    .await
                    .unwrap();
            }
        };
        write(record.clone()).await;
        assert!(
            session.supervision_stopped().await.is_none(),
            "open, unchecked phases are not a held end"
        );

        record["phases"][1]["status"] = serde_json::json!("blocked");
        write(record).await;
        let stopped = session
            .supervision_stopped()
            .await
            .expect("a blocked phase holds the run");
        assert!(
            stopped
                .sentence()
                .starts_with("This run ended with phase \"report\" blocked (exit status 3)."),
            "{stopped}"
        );
    }

    /// Item 9's wiring: `headless` does not end, and does not close the
    /// session's store, while a decision request is still on its way back.
    #[tokio::test]
    async fn headless_waits_for_a_late_decision_answer_before_it_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let manager = std::sync::Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let mut session = test_cli_session(manager, "text").await;
        let guard = biorouter::decision::late::enter_in_flight();
        let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let releaser = {
            let released = released.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                released.store(true, std::sync::atomic::Ordering::SeqCst);
                drop(guard);
            })
        };

        // This agent has no model, so the turn fails at once; what matters is
        // that the session's end waits for the late answer either way.
        let _ = session.headless("hello".to_string()).await;

        assert!(
            released.load(std::sync::atomic::Ordering::SeqCst),
            "headless ended while a decision request was still in flight"
        );
        releaser.await.unwrap();
    }

    /// `biorouter run` without `-s` names, on stderr as it ends, each job of
    /// its own chat that is still running, one line a job, and hands its
    /// result back untouched, so the exit status does not move.
    #[tokio::test]
    async fn headless_run_names_jobs_still_running() {
        use biorouter_mcp::active_work::{ActiveWorkGuard, ActiveWorkItem, ActiveWorkKind};

        let item = |kind, title: &str, session: Option<&str>| ActiveWorkItem {
            id: "x-1".to_string(),
            kind,
            title: title.to_string(),
            detail: Some("cargo build --release".to_string()),
            session_id: session.map(str::to_string),
            started_at_epoch_ms: 0,
            cancellable: true,
        };
        let items = [
            item(ActiveWorkKind::BackgroundJob, "job-3: build", Some("this")),
            item(ActiveWorkKind::BackgroundTool, "slow__fetch", Some("this")),
            item(
                ActiveWorkKind::BackgroundJob,
                "job-4: theirs",
                Some("other"),
            ),
            item(
                ActiveWorkKind::BackgroundTool,
                "slow__theirs",
                Some("other"),
            ),
            item(ActiveWorkKind::BackgroundJob, "job-5: no chat", None),
            item(ActiveWorkKind::Subagent, "researcher", Some("this")),
            item(ActiveWorkKind::ForegroundCommand, "sleep 5", Some("this")),
            item(ActiveWorkKind::DetachedTurn, "turn", Some("this")),
            item(
                ActiveWorkKind::BackgroundJob,
                "job-6: two\nlines\x1b",
                Some("this"),
            ),
        ];
        assert_eq!(
            jobs_left_running(&items, "this"),
            [
                "job-3 (build) is still running; it was left running",
                "slow__fetch is still running; it stops when this run exits",
                "job-6 (two lines) is still running; it was left running",
            ]
        );
        assert!(
            jobs_left_running(&items[2..8], "this").is_empty(),
            "another chat's job, a job with no chat and other kinds of work are not named"
        );
        assert!(jobs_left_running(&[], "this").is_empty());
        let long = format!("job-7: {}", "x".repeat(500));
        let line = &jobs_left_running(
            &[item(ActiveWorkKind::BackgroundJob, &long, Some("this"))],
            "this",
        )[0];
        assert_eq!(
            *line,
            format!(
                "job-7 ({}...) is still running; it was left running",
                "x".repeat(LEFT_RUNNING_NAME_CHARS - 3)
            ),
            "a long label is cut"
        );

        // The run reads the process's registry for its own chat's jobs and
        // writes their lines. Every test in this binary shares the registry
        // (and may reuse this chat's id), so only this test's lines are read.
        let tmp = tempfile::tempdir().unwrap();
        let manager = Arc::new(biorouter::session::SessionManager::new(
            tmp.path().to_path_buf(),
        ));
        let session = test_cli_session(manager, "text").await;
        let end_run = |result: Result<()>| {
            let mut err = Vec::new();
            let result = session.name_jobs_left_running(result, &mut err);
            let lines = String::from_utf8(err)
                .unwrap()
                .lines()
                .filter(|line| line.contains("lane-d"))
                .map(str::to_string)
                .collect::<Vec<_>>();
            (result, lines)
        };
        let ours = ActiveWorkGuard::register(
            ActiveWorkKind::BackgroundJob,
            "job-3: lane-d build",
            None,
            Some(session.session_id().clone()),
            None,
        );
        let _theirs = ActiveWorkGuard::register(
            ActiveWorkKind::BackgroundJob,
            "job-4: lane-d theirs",
            None,
            Some(format!("{}-another-chat", session.session_id())),
            None,
        );
        let ours_line = "job-3 (lane-d build) is still running; it was left running";
        let (result, lines) = end_run(Ok(()));
        assert!(result.is_ok(), "a run that succeeded still exits 0");
        assert_eq!(lines, [ours_line], "this chat's job only");

        // A failed run's error comes back as the very same value, so `main`
        // gives it the same exit status.
        let failed: anyhow::Error =
            TurnFailed::new(TurnAbortCode::SessionStore, "the turn did not complete").into();
        let before: *const TurnFailed = failed.downcast_ref::<TurnFailed>().unwrap();
        let (result, lines) = end_run(Err(failed));
        assert_eq!(lines, [ours_line]);
        let after = result.expect_err("a failed run stays failed");
        let after = after
            .downcast_ref::<TurnFailed>()
            .expect("still the turn's failure");
        assert!(
            std::ptr::eq(before, after),
            "the error is handed back untouched"
        );
        assert_eq!(after.exit_code(), abort_exit::SESSION_STORE);

        drop(ours);
        let (result, lines) = end_run(Ok(()));
        assert!(result.is_ok());
        assert!(lines.is_empty(), "nothing when no job runs");

        // `biorouter run` names them once its headless session has ended, on
        // its headless branch only, so an interactive `-s` session and every
        // other caller of `headless` (`term`, bench) print nothing, and it
        // carries on with the result it was handed back.
        let code_only = |source: &str| -> String {
            source
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .flat_map(str::split_whitespace)
                .collect()
        };
        let cli = include_str!("../cli.rs");
        let (_, run) = cli
            .split_once("async fn handle_run_command(")
            .expect("handle_run_command");
        let (run, _) = run.split_once("\n}\n").expect("handle_run_command body");
        assert!(
            code_only(run).contains(
                "letresult=session.headless(contents).await;\
                 letresult=session.name_jobs_left_running(result,&mutstd::io::stderr());"
            ),
            "`biorouter run` no longer names the jobs left running as it ends"
        );
        assert_eq!(cli.matches(".name_jobs_left_running(").count(), 1);
        let (_, headless) = include_str!("mod.rs")
            .split_once("pub async fn headless(")
            .expect("headless");
        let (headless, _) = headless.split_once("\n    }\n").expect("headless body");
        assert!(
            !headless.contains("jobs_left_running"),
            "`headless` itself prints no job lines"
        );
    }

    #[test]
    fn test_build_diverge_deeplink_basic() {
        let url = build_diverge_deeplink("20260622_3", std::path::Path::new("/home/u/proj"));
        assert_eq!(
            url,
            "biorouter://diverge?session_id=20260622_3&dir=%2Fhome%2Fu%2Fproj"
        );
        assert!(url.starts_with("biorouter://diverge?"));
    }

    #[test]
    fn test_build_diverge_deeplink_encodes_spaces_and_specials() {
        let url = build_diverge_deeplink(
            "id with space",
            std::path::Path::new("/tmp/My Projects/a&b"),
        );
        assert!(url.contains("session_id=id%20with%20space"));
        assert!(url.contains("dir=%2Ftmp%2FMy%20Projects%2Fa%26b"));
        // The raw ampersand from the path must NOT introduce a 3rd query param.
        assert_eq!(url.matches('&').count(), 1);
    }

    #[test]
    fn test_format_elapsed_time_under_60_seconds() {
        // Test sub-second duration
        let duration = Duration::from_millis(500);
        assert_eq!(format_elapsed_time(duration), "0.50s");

        // Test exactly 1 second
        let duration = Duration::from_secs(1);
        assert_eq!(format_elapsed_time(duration), "1.00s");

        // Test 45.75 seconds
        let duration = Duration::from_millis(45750);
        assert_eq!(format_elapsed_time(duration), "45.75s");

        // Test 59.99 seconds
        let duration = Duration::from_millis(59990);
        assert_eq!(format_elapsed_time(duration), "59.99s");
    }

    #[test]
    fn test_format_elapsed_time_minutes() {
        // Test exactly 60 seconds (1 minute)
        let duration = Duration::from_secs(60);
        assert_eq!(format_elapsed_time(duration), "1m 00s");

        // Test 61 seconds (1 minute 1 second)
        let duration = Duration::from_secs(61);
        assert_eq!(format_elapsed_time(duration), "1m 01s");

        // Test 90 seconds (1 minute 30 seconds)
        let duration = Duration::from_secs(90);
        assert_eq!(format_elapsed_time(duration), "1m 30s");

        // Test 119 seconds (1 minute 59 seconds)
        let duration = Duration::from_secs(119);
        assert_eq!(format_elapsed_time(duration), "1m 59s");

        // Test 120 seconds (2 minutes)
        let duration = Duration::from_secs(120);
        assert_eq!(format_elapsed_time(duration), "2m 00s");

        // Test 605 seconds (10 minutes 5 seconds)
        let duration = Duration::from_secs(605);
        assert_eq!(format_elapsed_time(duration), "10m 05s");

        // Test 3661 seconds (61 minutes 1 second)
        let duration = Duration::from_secs(3661);
        assert_eq!(format_elapsed_time(duration), "61m 01s");
    }

    #[test]
    fn test_format_elapsed_time_edge_cases() {
        // Test zero duration
        let duration = Duration::from_secs(0);
        assert_eq!(format_elapsed_time(duration), "0.00s");

        // Test very small duration (1 millisecond)
        let duration = Duration::from_millis(1);
        assert_eq!(format_elapsed_time(duration), "0.00s");

        // Test fractional seconds are truncated for minute display
        // 60.5 seconds should still show as 1m 00s (not 1m 00.5s)
        let duration = Duration::from_millis(60500);
        assert_eq!(format_elapsed_time(duration), "1m 00s");
    }

    /// A live `shell_output` logging notification as the developer extension
    /// sends it; `seq: None` is a server from before the numbering.
    fn shell_line_notification(output: &str, seq: Option<u64>) -> ServerNotification {
        let mut data = serde_json::json!({
            "type": "shell_output",
            "stream": "stdout",
            "output": output,
        });
        if let Some(seq) = seq {
            data["seq"] = seq.into();
        }
        ServerNotification::LoggingMessageNotification(
            rmcp::model::LoggingMessageNotification::new(
                rmcp::model::LoggingMessageNotificationParam {
                    level: rmcp::model::LoggingLevel::Info,
                    logger: Some("shell_tool".to_string()),
                    data,
                },
            ),
        )
    }

    /// Route one notification the way the text-mode turn loop does.
    fn route_text_mode(
        key: &str,
        notification: &ServerNotification,
        order: &mut shell_output_order::ShellOutputOrder,
    ) {
        let mut spinners = output::McpSpinners::new();
        handle_mcp_notification(
            key,
            notification,
            &mut spinners,
            order,
            false, // stream-json
            false, // interactive
            false, // json
            false, // debug
        );
    }

    #[test]
    fn shell_output_seq_reads_only_an_unsigned_integer() {
        assert_eq!(shell_output_seq(&serde_json::json!({"seq": 3})), Some(3));
        assert_eq!(shell_output_seq(&serde_json::json!({"seq": 0})), Some(0));
        assert_eq!(shell_output_seq(&serde_json::json!({"output": "x"})), None);
        assert_eq!(shell_output_seq(&serde_json::json!({"seq": "3"})), None);
        assert_eq!(shell_output_seq(&serde_json::json!({"seq": -1})), None);
        assert_eq!(shell_output_seq(&serde_json::json!("plain")), None);
    }

    /// The wiring, end to end short of stdout: a line that arrives ahead of its
    /// place is held under the tool call it arrived with — indentation intact —
    /// and that call's response releases it; another call's does not.
    #[test]
    fn a_shell_line_is_held_under_its_tool_call_until_that_call_answers() {
        let mut order = shell_output_order::ShellOutputOrder::new();
        route_text_mode(
            "call_7",
            &shell_line_notification("  second", Some(1)),
            &mut order,
        );
        assert!(order.next_release_at().is_some(), "seq 1 waits for seq 0");

        let other = Message::user()
            .with_tool_response("call_8", Ok(rmcp::model::CallToolResult::success(vec![])));
        assert!(finish_shell_output_for_responses(&mut order, &other).is_empty());
        assert!(order.next_release_at().is_some());

        let response = Message::user()
            .with_tool_response("call_7", Ok(rmcp::model::CallToolResult::success(vec![])));
        assert_eq!(
            finish_shell_output_for_responses(&mut order, &response),
            vec!["  second".to_string()]
        );
        assert_eq!(order.next_release_at(), None);
    }

    /// In-order lines and lines from a server without `seq` are never held.
    #[test]
    fn in_order_and_unnumbered_shell_lines_are_not_held() {
        let mut order = shell_output_order::ShellOutputOrder::new();
        route_text_mode(
            "call_1",
            &shell_line_notification("first", Some(0)),
            &mut order,
        );
        route_text_mode(
            "call_1",
            &shell_line_notification("  second", Some(1)),
            &mut order,
        );
        route_text_mode(
            "call_2",
            &shell_line_notification("legacy", None),
            &mut order,
        );
        assert_eq!(order.next_release_at(), None);
        assert!(order.finish_all().is_empty());
    }

    /// The structured modes print no live shell output, so they must hold none:
    /// a held line would otherwise surface on stdout at the end of the turn.
    #[test]
    fn structured_modes_hold_no_shell_output() {
        let mut order = shell_output_order::ShellOutputOrder::new();
        let mut spinners = output::McpSpinners::new();
        let early = shell_line_notification("  ahead", Some(5));
        // json
        handle_mcp_notification(
            "call_1",
            &early,
            &mut spinners,
            &mut order,
            false,
            false,
            true,
            false,
        );
        assert_eq!(order.next_release_at(), None);
        assert!(order.finish_all().is_empty());
    }
}

#[cfg(test)]
mod stream_timestamp_tests {
    use super::*;

    /// #540: every stream-json line ends with `ts`, epoch milliseconds, after
    /// the event's own fields, and the `complete` event carries the run report
    /// beside `total_tokens`.
    #[test]
    fn every_stream_line_ends_with_its_timestamp() {
        let line = with_stream_timestamp(
            serde_json::to_string(&StreamEvent::Complete {
                total_tokens: Some(7),
                report: RunReport {
                    stop_reason: Some("turn_limit".into()),
                    actions: Some(1),
                    tool_calls: Some(1),
                    ..RunReport::default()
                },
            })
            .unwrap(),
        );
        assert!(
            line.starts_with(r#"{"type":"complete","total_tokens":7,"#),
            "{line}"
        );
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["stop_reason"], "turn_limit");
        assert_eq!(value["actions"], 1);
        assert!(
            value["ts"]
                .as_u64()
                .is_some_and(|ts| ts > 1_600_000_000_000),
            "{line}"
        );
        assert_eq!(
            with_stream_timestamp("{}".into()).matches("\"ts\"").count(),
            1
        );
        assert!(
            serde_json::from_str::<serde_json::Value>(&with_stream_timestamp("{}".into())).is_ok()
        );
    }
}
