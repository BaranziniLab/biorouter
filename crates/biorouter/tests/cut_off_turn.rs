//! A turn that did not finish and could not say so (its process was killed, or its reply
//! failed) must not be run again by the next message.
//!
//! The chat then ends on the person's side, and consecutive rows of one side reach the model
//! as one message, so the old request and the new one were read as a single request. These
//! tests drive the real reply loop and look at the messages the next request hands the
//! provider. A stream that is dropped leaves what a killed process leaves: the rows stored so
//! far, and nothing after them.
//!
//! A call that was running is not among those rows, so the model's note says what is known of
//! it. The person reads a short sentence instead, and neither reads the other's.

biorouter::sandbox_this_test_binary!();

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use biorouter::agents::stopped_turn::{TurnEnd, TURN_CUT_OFF_NOTICE, TURN_STOPPED_NOTICE};
use biorouter::agents::usage_limit::{self, ChatLimitOverride};
use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::{ActionRequiredData, Message, MessageContent};
use biorouter::model::ModelConfig;
use biorouter::permission::permission_confirmation::PrincipalType;
use biorouter::permission::{Permission, PermissionConfirmation};
use biorouter::privacy::SessionClassification;
use biorouter::providers::base::{
    MessageStream, Provider, ProviderMetadata, ProviderStreamItem, ProviderUsage, Usage,
};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::{SessionType, DB_NAME, SESSIONS_FOLDER};
use biorouter::session::SessionManager;
use futures::StreamExt;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, Content, Role, ServerCapabilities, ServerInfo, Tool,
};
use rmcp::{tool, tool_handler, tool_router, ErrorData, ServerHandler};
use tempfile::TempDir;
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

/// How long a failing test takes to say so.
const BOUND: Duration = Duration::from_secs(30);

const OLD: &str = "Count the chairs.";
const NEW: &str = "Name a colour.";

/// What the model reads when Biorouter ended before the turn did, and when the turn ended early
/// while Biorouter lived on. Then come the words about its calls.
const STOPPED: &str = "Biorouter stopped before it finished this turn.";
const ENDED: &str = "this turn ended before it finished.";
const NONE_RAN: &str = "No tool call was running then, and every call that ran is listed above.";
const NOT_KNOWN: &str =
    "Some of its steps may have run, and a step that was running is not listed above.";
const WAIT_RAN: &str =
    "while a call of `chairs__wait` was running. That call came after the calls \
                        listed above and is not listed, but it had started and may have had \
                        effects. The assistant must not say that it did not run: it should check, \
                        or say that it cannot tell.";

#[ctor::ctor]
fn sandbox_global_config() {
    if biorouter::config::paths::Paths::path_root_override().is_some() {
        return;
    }
    let root = TempDir::new().expect("scratch config root");
    std::env::set_var("BIOROUTER_PATH_ROOT", root.path());
    static ROOT: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let _ = ROOT.set(root);
}

/// What the provider does with one request. With no step left it answers.
enum Step {
    /// Stream this text, then nothing more.
    Stall(&'static str),
    /// Call these tools at once ([`Chairs`]). One that does not exist is answered too.
    Call(&'static [&'static str]),
    /// Refuse the request for good.
    Fail,
}

struct Script {
    steps: Mutex<VecDeque<Step>>,
    seen: Mutex<Vec<Vec<Message>>>,
    stalled: mpsc::UnboundedSender<()>,
    /// Whether a title or a summary fails.
    no_summary: AtomicBool,
    /// Whether it runs tools of its own, as a coding agent does.
    coding_agent: AtomicBool,
}

impl Script {
    fn new(steps: impl IntoIterator<Item = Step>) -> (Arc<Self>, mpsc::UnboundedReceiver<()>) {
        let (stalled, reached) = mpsc::unbounded_channel();
        let script = Self {
            steps: Mutex::new(steps.into_iter().collect()),
            seen: Mutex::default(),
            stalled,
            no_summary: AtomicBool::new(false),
            coding_agent: AtomicBool::new(false),
        };
        (Arc::new(script), reached)
    }

    /// The last request, one line for each message the model reads, without the context the
    /// loop adds.
    fn last_request(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        lines(seen.last().expect("a request was made"))
    }
}

fn lines(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message.is_agent_visible())
        .map(|message| {
            let side = match message.role {
                Role::User => "person",
                Role::Assistant => "agent",
            };
            let text = message.as_concat_text();
            let text = text.split("<info-msg>").next().unwrap_or_default().trim();
            let part = if message.is_tool_call() {
                " (call)"
            } else if message.is_tool_response() {
                " (result)"
            } else {
                ""
            };
            format!("{side}{part}: {text}").trim_end().to_string()
        })
        .collect()
}

fn usage() -> ProviderUsage {
    ProviderUsage::new(
        "mock-model".to_string(),
        Usage::new(Some(10), Some(5), Some(15)),
    )
}

#[async_trait]
impl Provider for Script {
    async fn complete(
        &self,
        _system_prompt: &str,
        _messages: &[Message],
        _tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        // A title or a summary, never a turn's request.
        if self.no_summary.load(Ordering::SeqCst) {
            return Err(ProviderError::Authentication("the key was refused".into()));
        }
        let summary = "The person asked for the chairs to be counted, and there are four of them.";
        Ok((Message::assistant().with_text(summary), usage()))
    }

    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        system_prompt: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.complete(system_prompt, messages, tools).await
    }

    async fn stream(
        &self,
        _system: &str,
        messages: &[Message],
        _tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        let request = {
            let mut seen = self.seen.lock().unwrap();
            seen.push(messages.to_vec());
            seen.len()
        };
        let step = self.steps.lock().unwrap().pop_front();
        let (reply, stalls) = match step {
            None => (Message::assistant().with_text("Answered."), false),
            Some(Step::Call(tools)) => {
                let mut reply = Message::assistant();
                for (at, tool) in tools.iter().enumerate() {
                    let call = CallToolRequestParams {
                        meta: None,
                        name: (*tool).into(),
                        arguments: None,
                        task: None,
                    };
                    reply = reply.with_tool_request(format!("call-{request}-{at}"), Ok(call));
                }
                (reply, false)
            }
            Some(Step::Stall(text)) => (Message::assistant().with_text(text), true),
            Some(Step::Fail) => {
                return Err(ProviderError::Authentication("the key was refused".into()))
            }
        };
        let item: ProviderStreamItem = (Some(reply), (!stalls).then(usage), None);
        let first = futures::stream::iter(vec![Ok(item)]);
        if !stalls {
            return Ok(Box::pin(first));
        }
        let stalled = self.stalled.clone();
        let rest = futures::stream::once(async move {
            let _ = stalled.send(());
            std::future::pending::<Result<ProviderStreamItem, ProviderError>>().await
        });
        Ok(Box::pin(first.chain(rest)))
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new("mock-model").unwrap()
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata {
            name: "mock".to_string(),
            display_name: "Mock Provider".to_string(),
            description: "Mock provider for the cut-off turn tests".to_string(),
            default_model: "mock-model".to_string(),
            known_models: vec![],
            model_doc_link: String::new(),
            config_keys: vec![],
            allows_unlisted_models: false,
            tier: Default::default(),
            runs_locally: false,
            institutions: Vec::new(),
            live_model_catalogue: false,
        }
    }

    fn get_name(&self) -> &str {
        "mock-cut-off"
    }

    fn uses_tool_bridge(&self) -> bool {
        self.coding_agent.load(Ordering::SeqCst)
    }
}

/// The chat's tools.
struct Chairs {
    tool_router: ToolRouter<Self>,
    counted: Notify,
    /// Told when a call waits for ever.
    waits: mpsc::UnboundedSender<()>,
}

#[tool_router]
impl Chairs {
    fn new(waits: mpsc::UnboundedSender<()>) -> Self {
        Self {
            tool_router: Self::tool_router(),
            counted: Notify::new(),
            waits,
        }
    }

    #[tool(description = "Count the chairs")]
    async fn count(&self) -> Result<CallToolResult, ErrorData> {
        self.counted.notify_one();
        Ok(CallToolResult::success(vec![Content::text("four")]))
    }

    #[tool(description = "Wait for ever")]
    async fn wait(&self) -> Result<CallToolResult, ErrorData> {
        let _ = self.waits.send(());
        std::future::pending().await
    }

    #[tool(description = "Wait for a count, then for ever")]
    async fn wait_after_count(&self) -> Result<CallToolResult, ErrorData> {
        self.counted.notified().await;
        self.wait().await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Chairs {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            ..Default::default()
        }
    }
}

struct Chat {
    agent: Agent,
    id: String,
    script: Arc<Script>,
    stalled: mpsc::UnboundedReceiver<()>,
    folder: Arc<TempDir>,
}

/// An agent of a process of its own, over the store in `folder`.
async fn agent(folder: &Path, mode: BioRouterMode) -> Agent {
    Agent::with_config(AgentConfig::new(
        Arc::new(SessionManager::new(folder.to_path_buf())),
        PermissionManager::instance(),
        None,
        mode,
    ))
}

async fn chat(steps: impl IntoIterator<Item = Step>) -> Chat {
    chat_in(BioRouterMode::Auto, steps).await
}

async fn chat_in(mode: BioRouterMode, steps: impl IntoIterator<Item = Step>) -> Chat {
    let folder = Arc::new(TempDir::new().unwrap());
    let agent = agent(folder.path(), mode).await;
    let session = agent
        .config
        .session_manager
        .create_session(
            folder.path().to_path_buf(),
            "cut-off-turn".to_string(),
            SessionType::Hidden,
        )
        .await
        .unwrap();
    let (script, stalled) = Script::new(steps);
    let chat = Chat {
        agent,
        id: session.id,
        script,
        stalled,
        folder,
    };
    chat.bind().await;
    chat
}

fn config(id: &str) -> SessionConfig {
    SessionConfig {
        id: id.to_string(),
        schedule_id: None,
        max_turns: Some(4),
        max_tool_calls: None,
        retry_config: None,
        budget: None,
        reasoning_effort: None,
    }
}

fn says(text: &str) -> Message {
    Message::user().with_text(text)
}

impl Chat {
    async fn bind(&self) {
        self.agent
            .update_provider(Arc::clone(&self.script) as Arc<dyn Provider>, &self.id)
            .await
            .unwrap();
        self.agent
            .override_system_prompt("You are a test agent.".to_string())
            .await;
        let chairs = Chairs::new(self.script.stalled.clone());
        let tools = &self.agent.extension_manager;
        tools.add_inprocess_server("chairs", chairs).await.unwrap();
    }

    /// The same chat opened by another process.
    async fn reopened(&self, steps: impl IntoIterator<Item = Step>) -> Chat {
        let (script, stalled) = Script::new(steps);
        let chat = Chat {
            agent: agent(self.folder.path(), BioRouterMode::Auto).await,
            id: self.id.clone(),
            script,
            stalled,
            folder: Arc::clone(&self.folder),
        };
        chat.bind().await;
        chat
    }

    /// Run a turn until its request or one of its calls stalls, then drop it where it stands.
    async fn cut_off(&mut self, prompt: Message, cancel: Option<CancellationToken>) {
        let stream = self
            .agent
            .reply(prompt, config(&self.id), cancel.clone())
            .await
            .expect("the reply stream opens");
        tokio::pin!(stream);
        let stalled = &mut self.stalled;
        tokio::time::timeout(BOUND, async {
            loop {
                tokio::select! {
                    biased;
                    Some(()) = stalled.recv() => return,
                    event = stream.next() => {
                        event.expect("the turn runs").expect("the turn does not fail");
                    }
                }
            }
        })
        .await
        .expect("the turn stalls");
        if let Some(cancel) = cancel {
            cancel.cancel();
        }
    }

    async fn run(&self, prompt: Message) -> Vec<AgentEvent> {
        let stream = self
            .agent
            .reply(prompt, config(&self.id), None)
            .await
            .expect("the reply stream opens");
        tokio::time::timeout(
            BOUND,
            stream.map(|event| event.expect("no error")).collect(),
        )
        .await
        .expect("the turn ends")
    }

    fn sessions(&self) -> &SessionManager {
        &self.agent.config.session_manager
    }

    /// Change the store behind the agent's back.
    async fn sql(&self, statement: &str) {
        let store = self.folder.path().join(SESSIONS_FOLDER).join(DB_NAME);
        let options = sqlx::sqlite::SqliteConnectOptions::new().filename(store);
        let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
        sqlx::query(statement).execute(&pool).await.unwrap();
        pool.close().await;
    }

    /// Set how much of the model's window the chat is taken to fill.
    async fn used_tokens(&self, tokens: i32) {
        let update = self.sessions().update(&self.id);
        update.total_tokens(Some(tokens)).apply().await.unwrap();
    }

    async fn rows(&self) -> Vec<Message> {
        let session = self.sessions().get_session(&self.id, true).await.unwrap();
        session.conversation.unwrap_or_default().messages().to_vec()
    }

    /// How many stored rows close a turn that did not finish: for the model, and for the
    /// person.
    async fn notes(&self) -> (usize, usize) {
        let rows = self.rows().await;
        let hidden = |row: &&Message| row.is_agent_visible() && !row.is_user_visible();
        let shown = |row: &&Message| row.is_user_visible() && !row.is_agent_visible();
        let says = |row: &Message, words: &str| row.as_concat_text().trim().starts_with(words);
        (
            rows.iter()
                .filter(hidden)
                .filter(|row| says(row, "Note from Biorouter, not from the assistant: "))
                .count(),
            rows.iter()
                .filter(shown)
                .filter(|row| says(row, TURN_CUT_OFF_NOTICE))
                .count(),
        )
    }

    /// The file that says whether the chat's last turn finished.
    fn mark(&self) -> std::path::PathBuf {
        let marks = self.folder.path().join(SESSIONS_FOLDER).join("open-turns");
        let mark = std::fs::read_dir(marks).unwrap().next();
        mark.expect("the chat has a mark").unwrap().path()
    }
}

fn person(text: &str) -> String {
    format!("person: {text}")
}

fn model(text: &str) -> String {
    format!("agent: {text}")
}

/// The model's note, with the words about its calls.
fn note(ended: &str, calls: &str) -> String {
    model(&format!(
        "Note from Biorouter, not from the assistant: {ended} {calls}"
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_off_turn_and_the_next_message_are_two_requests() {
    let mut chat = chat([Step::Stall("One, two")]).await;
    chat.cut_off(says(OLD), None).await;

    let events = chat.run(says(NEW)).await;
    assert_eq!(
        chat.script.last_request(),
        [person(OLD), note(STOPPED, NONE_RAN), person(NEW)]
    );
    // The person reads their own words, in the same place.
    let rows = chat.rows().await;
    let read: Vec<_> = rows.iter().filter(|row| row.is_user_visible()).collect();
    assert_eq!(read[1].as_concat_text(), TURN_CUT_OFF_NOTICE);
    assert_eq!(read[2].as_concat_text(), NEW);
    // Named to the client, so that its count of the rows agrees with the store's.
    for note in &rows[1..3] {
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::MessagesPersisted(rows)
                if rows.iter().any(|row| Some(&row.id) == note.id.as_ref())
        )));
    }

    chat.run(says("And another.")).await;
    assert_eq!(chat.notes().await, (1, 1), "said once");
    assert_eq!(chat.script.last_request().len(), 5);
}

/// The call is not in the chat, and the model must not take that as proof that it never ran.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_was_running_is_named_to_the_model() {
    let mut chat = chat([Step::Call(&["chairs__wait"])]).await;
    chat.cut_off(says(OLD), None).await;

    let reopened = chat.reopened([]).await;
    reopened.run(says(NEW)).await;
    assert_eq!(
        reopened.script.last_request(),
        [
            person(OLD),
            note("Biorouter stopped", WAIT_RAN),
            person(NEW)
        ]
    );
    assert_eq!(chat.notes().await, (1, 1));
}

/// A process that is told to end says so itself, before it leaves.
#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_is_told_to_end_names_the_call_too() {
    let mut chat = chat([Step::Call(&["chairs__wait"])]).await;
    chat.cut_off(says(OLD), None).await;
    let told = chat.agent.record_turn_end(&chat.id, TurnEnd::CutOff).await;
    assert_eq!(told.unwrap().as_concat_text(), TURN_CUT_OFF_NOTICE);
    let again = chat.agent.record_turn_end(&chat.id, TurnEnd::CutOff).await;
    assert_eq!(again, None);

    let reopened = chat.reopened([]).await;
    reopened.run(says(NEW)).await;
    assert_eq!(
        reopened.script.last_request(),
        [
            person(OLD),
            note("Biorouter stopped", WAIT_RAN),
            person(NEW)
        ]
    );
    assert_eq!(chat.notes().await, (1, 1), "said once");
}

/// The results of one step are stored together, so a call that has finished is missing with the
/// one that has not.
#[tokio::test(flavor = "multi_thread")]
async fn two_calls_at_once_are_both_named_when_one_has_finished() {
    let mut chat = chat([Step::Call(&["chairs__count", "chairs__wait_after_count"])]).await;
    chat.cut_off(says(OLD), None).await;
    chat.run(says(NEW)).await;
    let request = chat.script.last_request();
    assert_eq!(request.len(), 3, "{request:#?}");
    for words in [
        "Biorouter stopped while 2 tool calls were running: `chairs__",
        "`chairs__count`",
        "`chairs__wait_after_count`",
        "they had started, some may have finished, and each may have had effects.",
        "The assistant must not say that they did not run",
    ] {
        assert!(request[1].contains(words), "{words}: {request:#?}");
    }
}

/// The process ends when the result of a call is in the chat and the next request is not made.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_is_stored_was_not_running() {
    let chat = chat([Step::Call(&["chairs__count"])]).await;
    let stream = chat.agent.reply(says(OLD), config(&chat.id), None);
    let mut stream = stream.await.unwrap();
    let stored = |rows: Vec<Message>| rows.iter().any(Message::is_tool_response);
    tokio::time::timeout(BOUND, async {
        while !stored(chat.rows().await) {
            stream.next().await.expect("the turn runs").unwrap();
        }
    })
    .await
    .expect("the result is stored");
    drop(stream);
    chat.run(says(NEW)).await;
    let request = chat.script.last_request();
    assert_eq!(request.len(), 5, "{request:#?}");
    assert!(request[2].starts_with("person (result)"), "{request:#?}");
    assert_eq!(request[3..], [note(STOPPED, NONE_RAN), person(NEW)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_waits_for_approval_did_not_run() {
    let mut chat = chat_in(
        BioRouterMode::Approve,
        [
            Step::Call(&["chairs__wait"]),
            Step::Call(&["chairs__wait"]),
            Step::Stall("One"),
        ],
    )
    .await;
    for (prompt, allowed) in [(OLD, false), ("Count them now.", true)] {
        let stream = chat.agent.reply(says(prompt), config(&chat.id), None);
        let mut stream = stream.await.unwrap();
        let stalled = &mut chat.stalled;
        tokio::time::timeout(BOUND, async {
            loop {
                let event = tokio::select! {
                    biased;
                    Some(()) = stalled.recv() => return,
                    event = stream.next() => event.expect("the turn runs").unwrap(),
                };
                let AgentEvent::Message(message) = event else {
                    continue;
                };
                let Some(id) = asks_to_run(&message) else {
                    continue;
                };
                if !allowed {
                    return;
                }
                let confirmation = PermissionConfirmation {
                    principal_type: PrincipalType::Tool,
                    permission: Permission::AllowOnce,
                };
                chat.agent.handle_confirmation(id, confirmation).await;
            }
        })
        .await
        .expect("the call waits");
    }
    chat.cut_off(says(NEW), None).await;
    assert_eq!(
        chat.script.last_request(),
        [
            person(OLD),
            note(STOPPED, NONE_RAN),
            person("Count them now."),
            note("Biorouter stopped", WAIT_RAN),
            person(NEW)
        ]
    );
}

fn asks_to_run(message: &Message) -> Option<String> {
    message.content.iter().find_map(|part| match part {
        MessageContent::ActionRequired(action) => match &action.data {
            ActionRequiredData::ToolConfirmation { id, .. } => Some(id.clone()),
            _ => None,
        },
        _ => None,
    })
}

/// A coding agent runs calls of its own, which nobody writes down, so none can be ruled out.
#[tokio::test(flavor = "multi_thread")]
async fn a_coding_agent_may_have_run_something() {
    let mut chat = chat([Step::Stall("One")]).await;
    chat.script.coding_agent.store(true, Ordering::SeqCst);
    chat.cut_off(says(OLD), None).await;
    chat.run(says(NEW)).await;
    assert_eq!(
        chat.script.last_request(),
        [person(OLD), note(STOPPED, NOT_KNOWN), person(NEW)]
    );
}

/// An earlier version marked an open turn without its calls, and closed one with a sentence
/// that the person and the model shared.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_from_an_earlier_version_is_read_as_it_is() {
    let mut chat = chat([
        Step::Call(&["chairs__wait"]),
        Step::Call(&["chairs__wait"]),
        Step::Stall("One"),
    ])
    .await;
    chat.cut_off(says(OLD), None).await;
    let mark = std::fs::read_to_string(chat.mark()).unwrap();
    std::fs::write(chat.mark(), mark.lines().next().unwrap()).unwrap();
    chat.cut_off(says("Count them now."), None).await;
    assert_eq!(chat.notes().await, (1, 1));

    chat.sessions()
        .add_message(
            &chat.id,
            &Message::assistant().with_text(TURN_CUT_OFF_NOTICE),
        )
        .await
        .unwrap();
    chat.cut_off(says(NEW), None).await;
    assert_eq!(chat.notes().await, (1, 1), "the turn is closed already");
    assert_eq!(
        chat.script.last_request(),
        [
            person(OLD),
            note(STOPPED, NOT_KNOWN),
            person("Count them now."),
            model(TURN_CUT_OFF_NOTICE),
            person(NEW)
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_process_says_it_after_a_tool_result() {
    let mut chat = chat([Step::Call(&["chairs__missing"]), Step::Stall("One")]).await;
    chat.cut_off(says(OLD), None).await;

    let reopened = chat.reopened([]).await;
    reopened.run(says(NEW)).await;
    let request = reopened.script.last_request();
    assert_eq!(request.len(), 5, "{request:#?}");
    assert_eq!(request[0], person(OLD));
    assert!(request[1].starts_with("agent (call)"), "{request:#?}");
    assert!(request[2].starts_with("person (result)"), "{request:#?}");
    assert_eq!(request[3..], [note(STOPPED, NONE_RAN), person(NEW)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_is_closed_for_the_model_alone() {
    let chat = chat([Step::Fail]).await;
    let events = chat.run(says(OLD)).await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::TurnAborted { .. })),
        "premise: the turn failed"
    );
    chat.run(says("Try again.")).await;
    assert_eq!(
        chat.script.last_request(),
        [person(OLD), note(ENDED, NONE_RAN), person("Try again.")]
    );
    assert_eq!(chat.notes().await, (1, 0), "the person was shown the error");
    chat.run(says(NEW)).await;
    assert_eq!(chat.notes().await, (1, 0));
}

/// The chat had to be made shorter first and could not be. The person reads that in an ordinary
/// message, so nothing but the mark says that the turn failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_whose_compaction_failed_is_closed_for_the_model_alone() {
    let chat = chat([]).await;
    chat.run(says(&"A chair. ".repeat(1_000))).await;
    chat.used_tokens(110_000).await;
    chat.script.no_summary.store(true, Ordering::SeqCst);
    let events = chat.run(says(OLD)).await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::Message(message)
            if message.as_concat_text().starts_with("Ran into this error trying to compact"))),
        "premise: the compaction failed: {events:#?}"
    );
    assert_eq!(chat.script.seen.lock().unwrap().len(), 1, "premise");

    chat.script.no_summary.store(false, Ordering::SeqCst);
    chat.used_tokens(15).await;
    chat.run(says(NEW)).await;
    let request = chat.script.last_request();
    assert_eq!(
        request[2..],
        [person(OLD), note(ENDED, NONE_RAN), person(NEW)]
    );
    assert_eq!(chat.notes().await, (1, 0), "the person was shown the error");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_canceled_turn_has_one_note() {
    // The person's cancel is recorded where it is made, and closes the turn already.
    let mut chat = chat([Step::Stall("One")]).await;
    chat.cut_off(says(OLD), Some(CancellationToken::new()))
        .await;
    chat.agent.record_turn_stopped(&chat.id).await.unwrap();
    // The record of a settings change that was undone, the next row the model reads.
    chat.sessions()
        .add_message(&chat.id, &says("The change was undone."))
        .await
        .unwrap();
    chat.run(says(NEW)).await;
    assert_eq!(chat.notes().await, (0, 0));
    assert_eq!(chat.script.last_request()[1], model(TURN_STOPPED_NOTICE));
}

/// The cancel note says who ended the turn and nothing about a call that was running, so the
/// model reads that in a row of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_canceled_call_is_named_to_the_model() {
    // A terminal still holds the turn's stream when it stores the note.
    for held in [false, true] {
        let mut chat = chat([Step::Call(&["chairs__wait"])]).await;
        let cancel = CancellationToken::new();
        let turn = config(&chat.id);
        let stream = chat.agent.reply(says(OLD), turn, Some(cancel.clone()));
        let mut stream = stream.await.unwrap();
        tokio::time::timeout(BOUND, async {
            tokio::select! {
                _ = chat.stalled.recv() => {}
                () = async { while stream.next().await.is_some() {} } => panic!("the call waits"),
            }
        })
        .await
        .expect("the call runs");
        cancel.cancel();
        let stream = held.then_some(stream);
        let shown = chat.agent.record_turn_stopped(&chat.id).await.unwrap();
        drop(stream);
        assert_eq!(shown.as_concat_text().trim(), TURN_STOPPED_NOTICE);

        chat.run(says(NEW)).await;
        let ran = note("this turn ended", WAIT_RAN);
        assert_eq!(
            chat.script.last_request(),
            [
                person(OLD),
                format!("{ran}\n\n{TURN_STOPPED_NOTICE}"),
                person(NEW)
            ],
            "held: {held}"
        );
        assert_eq!(chat.notes().await, (1, 0), "said once");
        let rows = chat.rows().await;
        let read = rows.iter().filter(|row| row.is_user_visible());
        let read: Vec<String> = read
            .map(|row| row.as_concat_text().trim().to_string())
            .collect();
        assert_eq!(read, [OLD, TURN_STOPPED_NOTICE, NEW, "Answered."]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_canceled_coding_agent_may_have_run_something() {
    let mut chat = chat([Step::Stall("One")]).await;
    chat.script.coding_agent.store(true, Ordering::SeqCst);
    chat.cut_off(says(OLD), Some(CancellationToken::new()))
        .await;
    chat.agent.record_turn_stopped(&chat.id).await.unwrap();
    chat.run(says(NEW)).await;
    let ran = note(ENDED, NOT_KNOWN);
    assert_eq!(
        chat.script.last_request()[1],
        format!("{ran}\n\n{TURN_STOPPED_NOTICE}")
    );
}

/// What a stopped reply had said is kept, so the chat does not end on the person's side. The
/// call that came with it is still missing.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_is_named_after_the_words_that_came_with_it() {
    const SAID: &str = "Let me count.";
    for end in [
        TurnEnd::CancelledByThePerson,
        TurnEnd::CancelledOtherwise,
        TurnEnd::CutOff,
    ] {
        let mut chat = chat([Step::Call(&["chairs__wait"])]).await;
        let cancel = (end != TurnEnd::CutOff).then(CancellationToken::new);
        chat.cut_off(says(OLD), cancel).await;
        let said = [Message::assistant().with_id("said").with_text(SAID)];
        let settled = chat.agent.settle_interrupted_turn_as(&chat.id, &said, end);
        let settled = settled.await.unwrap();
        assert_eq!(settled.prose.len(), 1, "premise: it is kept");
        chat.run(says(NEW)).await;
        let (ended, then, for_the_person) = match end {
            TurnEnd::CancelledByThePerson => {
                ("this turn ended", format!("\n\n{TURN_STOPPED_NOTICE}"), 0)
            }
            TurnEnd::CancelledOtherwise => ("this turn ended", String::new(), 0),
            _ => ("Biorouter stopped", String::new(), 1),
        };
        let ran = note(ended, WAIT_RAN);
        let ran = ran.strip_prefix("agent: ").unwrap();
        assert_eq!(
            chat.script.last_request(),
            [
                person(OLD),
                model(&format!("{SAID}\n\n{ran}{then}")),
                person(NEW)
            ],
            "{end:?}"
        );
        assert_eq!(chat.notes().await, (1, for_the_person), "{end:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_something_else_stopped_is_closed_for_the_model_alone() {
    let mut chat = chat([Step::Call(&["chairs__wait"])]).await;
    chat.cut_off(says(OLD), Some(CancellationToken::new()))
        .await;
    chat.agent.record_turn_ended(&chat.id).await.unwrap();
    chat.run(says(NEW)).await;
    assert_eq!(
        chat.script.last_request(),
        [person(OLD), note("this turn ended", WAIT_RAN), person(NEW)]
    );
    assert_eq!(chat.notes().await, (1, 0), "the person has a line already");
}

/// What a finished turn leaves can end on the person's side too.
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_turn_was_not_cut_off() {
    let chat = chat([]).await;
    chat.run(says(OLD)).await;
    chat.sessions()
        .add_message(&chat.id, &says("The change was undone."))
        .await
        .unwrap();
    chat.run(says(NEW)).await;
    assert_eq!(chat.notes().await, (0, 0));

    // A compaction between turns repeats the last message for the model, at the end.
    compact(&chat).await;
    let last = chat.rows().await.pop().unwrap();
    assert_eq!(last.as_concat_text(), NEW, "premise: the replay is last");
    assert!(last.is_agent_visible());
    chat.run(says("And another.")).await;
    assert_eq!(chat.notes().await, (0, 0));
}

/// The process can end after the reply is stored and before the turn says that it finished.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_whose_reply_is_stored_was_not_cut_off() {
    let chat = chat([]).await;
    let stream = chat.agent.reply(says(OLD), config(&chat.id), None);
    let mut stream = stream.await.unwrap();
    tokio::time::timeout(BOUND, async {
        while chat.rows().await.len() < 2 {
            stream.next().await.expect("the turn runs").unwrap();
        }
    })
    .await
    .expect("the reply is stored");
    drop(stream);
    // Nor when the process is told to end just then.
    let told = chat.agent.record_turn_end(&chat.id, TurnEnd::CutOff).await;
    assert_eq!(told, None);
    let opened = chat.reopened([]).await;
    opened.run(says(NEW)).await;
    assert_eq!(
        opened.script.last_request(),
        [person(OLD), model("Answered."), person(NEW)]
    );
    assert_eq!(chat.notes().await, (0, 0));
}

async fn compact(chat: &Chat) {
    let rows = biorouter::conversation::Conversation::new_unvalidated(chat.rows().await);
    let provider: &dyn Provider = chat.script.as_ref();
    let (compacted, _) = biorouter::context_mgmt::compact_messages(provider, &rows, false)
        .await
        .unwrap();
    chat.sessions()
        .replace_conversation(&chat.id, &compacted)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_compacted_chat_that_was_cut_off_says_so_once() {
    let mut chat = chat([Step::Stall("One")]).await;
    chat.cut_off(says(OLD), None).await;
    compact(&chat).await;
    chat.run(says(NEW)).await;
    let request = chat.script.last_request();
    assert_eq!(request[request.len() - 1], person(NEW), "{request:#?}");
    assert!(request[request.len() - 2].ends_with(NONE_RAN));
    chat.run(says("And another.")).await;
    assert_eq!(chat.notes().await, (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_that_waits_at_its_usage_limit_was_not_cut_off() {
    let chat = chat([]).await;
    let limit = ChatLimitOverride::Limit {
        max_tokens: Some(1),
        max_usd: None,
    };
    usage_limit::set_for_session(chat.sessions(), &chat.id, Some(limit))
        .await
        .unwrap();
    chat.run(says(OLD)).await;
    assert!(
        chat.script.seen.lock().unwrap().is_empty(),
        "premise: the limit held the request back"
    );
    usage_limit::set_for_session(
        chat.sessions(),
        &chat.id,
        Some(ChatLimitOverride::Unlimited),
    )
    .await
    .unwrap();
    chat.run(says(NEW)).await;
    assert_eq!(chat.notes().await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_still_runs_in_another_process_was_not_cut_off() {
    let mut chat = chat([Step::Stall("One")]).await;
    let (other, branch) = (chat.reopened([]).await, chat.reopened([]).await);
    let running = chat
        .agent
        .reply(says(OLD), config(&chat.id), None)
        .await
        .unwrap();
    tokio::pin!(running);
    tokio::time::timeout(BOUND, async {
        tokio::select! {
            _ = chat.stalled.recv() => {}
            () = async { while running.next().await.is_some() {} } => panic!("the turn stalls"),
        }
    })
    .await
    .unwrap();
    // A copy made meanwhile knows nothing of the turn.
    let copy = chat.sessions().copy_session(&chat.id, "copy".to_string());
    let copy = Chat {
        id: copy.await.unwrap().id,
        ..branch
    };
    copy.bind().await;
    for chat in [other, copy] {
        chat.run(says(NEW)).await;
        assert_eq!(chat.notes().await, (0, 0), "{:#?}", chat.rows().await);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_goes_on_with_the_turn_that_was_cut_off() {
    let mut chat = chat([Step::Call(&["chairs__wait"]), Step::Stall("One")]).await;
    let prompt = says(OLD).with_id("sent-once");
    chat.cut_off(prompt.clone(), None).await;
    chat.cut_off(prompt, None).await;
    assert_eq!(chat.script.last_request(), [person(OLD)]);
    assert_eq!(chat.notes().await, (0, 0));
    // Its first try ran a call that is still missing.
    chat.run(says(NEW)).await;
    assert_eq!(
        chat.script.last_request(),
        [
            person(OLD),
            note("Biorouter stopped", WAIT_RAN),
            person(NEW)
        ]
    );
}

/// A message that is refused leaves nothing behind, so the note waits for one that is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_message_stores_no_note() {
    let mut chat = chat([Step::Stall("One")]).await;
    chat.cut_off(says(OLD), None).await;
    chat.sessions()
        .update(&chat.id)
        .raise_privacy(SessionClassification::Private, "fixture")
        .apply()
        .await
        .unwrap();
    let before = chat.sessions().get_session(&chat.id, false).await.unwrap();
    chat.run(says(NEW)).await;
    let after = chat.sessions().get_session(&chat.id, false).await.unwrap();
    assert_eq!(chat.rows().await.len(), 1, "{:#?}", chat.rows().await);
    assert_eq!(before.updated_at, after.updated_at);
}

/// The store fails for a moment, just when the notes are due, and takes neither of them: the
/// first of the two is written before the one it refuses. Sent all the same, the new message
/// would reach the model joined with the old one, and with the old one's mark gone no later
/// message could be kept apart from it either.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_waits_until_the_note_before_it_can_be_stored() {
    let no_note = format!(
        "CREATE TRIGGER no_note BEFORE INSERT ON messages \
         WHEN NEW.content_json LIKE '%{TURN_CUT_OFF_NOTICE}%' \
         BEGIN SELECT RAISE(ABORT, 'injected store failure'); END"
    );
    let no_write = (no_note.as_str(), "DROP TRIGGER no_note");
    let no_read = (
        "UPDATE messages SET content_json = '{' || content_json",
        "UPDATE messages SET content_json = substr(content_json, 2)",
    );
    for (fault, repair) in [no_write, no_read] {
        let mut chat = chat([Step::Stall("One")]).await;
        chat.cut_off(says(OLD), None).await;

        chat.sql(fault).await;
        let refused = chat.agent.reply(says(NEW), config(&chat.id), None).await;
        let error = refused.err().expect("the message is refused").to_string();
        assert!(error.contains("Send it again"), "{error}");
        chat.sql(repair).await;
        assert_eq!(lines(&chat.rows().await), [person(OLD)], "{fault}");

        chat.run(says(NEW)).await;
        assert_eq!(
            chat.script.last_request(),
            [person(OLD), note(STOPPED, NONE_RAN), person(NEW)],
            "{fault}"
        );
        assert_eq!(chat.script.seen.lock().unwrap().len(), 2, "{fault}");
        assert_eq!(chat.notes().await, (1, 1), "{fault}");
    }
}

/// An edit takes out every row from the edited message's time on.
#[tokio::test(flavor = "multi_thread")]
async fn the_note_belongs_to_the_turn_it_closes() {
    let sent_at = |text: &str, created: i64| {
        let mut message = says(text);
        message.created = created;
        message
    };
    for (edited_at, notes) in [(2_000, (1, 1)), (1_000, (0, 0))] {
        let mut chat = chat([Step::Stall("One")]).await;
        chat.cut_off(sent_at(OLD, 1_000), None).await;
        chat.run(sent_at(NEW, 2_000)).await;
        chat.sessions()
            .truncate_conversation(&chat.id, edited_at)
            .await
            .unwrap();
        assert_eq!(chat.notes().await, notes, "edited the row of {edited_at}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_chat_leaves_no_mark() {
    let mut chat = chat([Step::Stall("One")]).await;
    let folder = chat.folder.path().join(SESSIONS_FOLDER).join("open-turns");
    let marks = || std::fs::read_dir(&folder).unwrap().count();
    chat.cut_off(says(OLD), None).await;
    assert_eq!(marks(), 1);
    chat.sessions().delete_session(&chat.id).await.unwrap();
    assert_eq!(marks(), 0);
}
