//! A turn that did not finish and could not say so (its process was killed, or its reply
//! failed) must not be run again by the next message.
//!
//! The chat then ends on the person's side, and consecutive rows of one side reach the model
//! as one message, so the old request and the new one were read as a single request. These
//! tests drive the real reply loop and look at the messages the next request hands the
//! provider. A stream that is dropped leaves what a killed process leaves: the rows stored so
//! far, and nothing after them.

biorouter::sandbox_this_test_binary!();

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use biorouter::agents::stopped_turn::{
    TurnEnd, TURN_CUT_OFF_NOTICE, TURN_ENDED_EARLY_NOTICE, TURN_STOPPED_NOTICE,
};
use biorouter::agents::usage_limit::{self, ChatLimitOverride};
use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::Message;
use biorouter::model::ModelConfig;
use biorouter::privacy::SessionClassification;
use biorouter::providers::base::{
    MessageStream, Provider, ProviderMetadata, ProviderStreamItem, ProviderUsage, Usage,
};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::{SessionType, DB_NAME, SESSIONS_FOLDER};
use biorouter::session::SessionManager;
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, Role, Tool};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// How long a failing test takes to say so.
const BOUND: Duration = Duration::from_secs(30);

const OLD: &str = "Count the chairs.";
const NEW: &str = "Name a colour.";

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
    /// Call a tool that does not exist, so the turn goes on to another request.
    Call,
    /// Refuse the request for good.
    Fail,
}

struct Script {
    steps: Mutex<VecDeque<Step>>,
    seen: Mutex<Vec<Vec<Message>>>,
    stalled: mpsc::UnboundedSender<()>,
    /// Whether a title or a summary fails.
    no_summary: AtomicBool,
}

impl Script {
    fn new(steps: impl IntoIterator<Item = Step>) -> (Arc<Self>, mpsc::UnboundedReceiver<()>) {
        let (stalled, reached) = mpsc::unbounded_channel();
        let script = Self {
            steps: Mutex::new(steps.into_iter().collect()),
            seen: Mutex::default(),
            stalled,
            no_summary: AtomicBool::new(false),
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
        self.seen.lock().unwrap().push(messages.to_vec());
        let step = self.steps.lock().unwrap().pop_front();
        let (reply, stalls) = match step {
            None => (Message::assistant().with_text("Answered."), false),
            Some(Step::Call) => {
                let call = CallToolRequestParams {
                    meta: None,
                    name: "chairs__count".into(),
                    arguments: None,
                    task: None,
                };
                (
                    Message::assistant().with_tool_request("call-1", Ok(call)),
                    false,
                )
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
}

struct Chat {
    agent: Agent,
    id: String,
    script: Arc<Script>,
    stalled: mpsc::UnboundedReceiver<()>,
    folder: Arc<TempDir>,
}

/// An agent of a process of its own, over the store in `folder`.
async fn agent(folder: &Path) -> Agent {
    Agent::with_config(AgentConfig::new(
        Arc::new(SessionManager::new(folder.to_path_buf())),
        PermissionManager::instance(),
        None,
        BioRouterMode::Auto,
    ))
}

async fn chat(steps: impl IntoIterator<Item = Step>) -> Chat {
    let folder = Arc::new(TempDir::new().unwrap());
    let agent = agent(folder.path()).await;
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
    }

    /// The same chat opened by another process.
    async fn reopened(&self, steps: impl IntoIterator<Item = Step>) -> Chat {
        let (script, stalled) = Script::new(steps);
        let chat = Chat {
            agent: agent(self.folder.path()).await,
            id: self.id.clone(),
            script,
            stalled,
            folder: Arc::clone(&self.folder),
        };
        chat.bind().await;
        chat
    }

    /// Run a turn until its request stalls, then drop it where it stands.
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
        .expect("the request stalls");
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

    /// How many stored rows are a note for a turn that did not finish.
    async fn notes(&self) -> usize {
        let rows = self.rows().await;
        let texts = rows.iter().map(|row| row.as_concat_text());
        texts
            .filter(|text| [TURN_CUT_OFF_NOTICE, TURN_ENDED_EARLY_NOTICE].contains(&text.trim()))
            .count()
    }
}

fn person(text: &str) -> String {
    format!("person: {text}")
}

fn model(text: &str) -> String {
    format!("agent: {text}")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_off_turn_and_the_next_message_are_two_requests() {
    let mut chat = chat([Step::Stall("One, two")]).await;
    chat.cut_off(says(OLD), None).await;

    let events = chat.run(says(NEW)).await;
    assert_eq!(
        chat.script.last_request(),
        [person(OLD), model(TURN_CUT_OFF_NOTICE), person(NEW)]
    );
    let note = chat.rows().await.into_iter().nth(1).unwrap();
    assert!(note.is_user_visible() && note.is_agent_visible());
    // Named to the client, so that its count of the rows agrees with the store's.
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::MessagesPersisted(rows)
            if rows.iter().any(|row| Some(&row.id) == note.id.as_ref())
    )));

    chat.run(says("And another.")).await;
    assert_eq!(chat.notes().await, 1, "said once");
    assert_eq!(chat.script.last_request().len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_process_says_it_after_a_tool_result() {
    let mut chat = chat([Step::Call, Step::Stall("One")]).await;
    chat.cut_off(says(OLD), None).await;

    let reopened = chat.reopened([]).await;
    reopened.run(says(NEW)).await;
    let request = reopened.script.last_request();
    assert_eq!(request.len(), 5, "{request:#?}");
    assert_eq!(request[0], person(OLD));
    assert!(request[1].starts_with("agent (call)"), "{request:#?}");
    assert!(request[2].starts_with("person (result)"), "{request:#?}");
    assert_eq!(request[3..], [model(TURN_CUT_OFF_NOTICE), person(NEW)]);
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
        [
            person(OLD),
            model(TURN_ENDED_EARLY_NOTICE),
            person("Try again.")
        ]
    );
    let rows = chat.rows().await;
    let note = rows
        .iter()
        .find(|row| row.as_concat_text() == TURN_ENDED_EARLY_NOTICE)
        .unwrap();
    assert!(!note.is_user_visible(), "the person was shown the error");
    chat.run(says(NEW)).await;
    assert_eq!(chat.notes().await, 1);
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
        [person(OLD), model(TURN_ENDED_EARLY_NOTICE), person(NEW)]
    );
    let rows = chat.rows().await;
    let note = rows
        .iter()
        .find(|row| row.as_concat_text() == TURN_ENDED_EARLY_NOTICE)
        .unwrap();
    assert!(!note.is_user_visible(), "the person was shown the error");
    assert_eq!(chat.notes().await, 1);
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
    assert_eq!(chat.notes().await, 0);
    assert_eq!(chat.script.last_request()[1], model(TURN_STOPPED_NOTICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_something_else_stopped_is_closed_for_the_model_alone() {
    let mut chat = chat([Step::Stall("One")]).await;
    chat.cut_off(says(OLD), Some(CancellationToken::new()))
        .await;
    chat.agent.record_turn_ended(&chat.id).await.unwrap();
    chat.run(says(NEW)).await;
    assert_eq!(
        chat.script.last_request(),
        [person(OLD), model(TURN_ENDED_EARLY_NOTICE), person(NEW)]
    );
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
    assert_eq!(chat.notes().await, 0);

    // A compaction between turns repeats the last message for the model, at the end.
    compact(&chat).await;
    let last = chat.rows().await.pop().unwrap();
    assert_eq!(last.as_concat_text(), NEW, "premise: the replay is last");
    assert!(last.is_agent_visible());
    chat.run(says("And another.")).await;
    assert_eq!(chat.notes().await, 0);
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
    assert_eq!(chat.notes().await, 0);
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
    assert!(request[request.len() - 2].ends_with(TURN_CUT_OFF_NOTICE));
    chat.run(says("And another.")).await;
    assert_eq!(chat.notes().await, 1);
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
    assert_eq!(chat.notes().await, 0);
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
        assert_eq!(chat.notes().await, 0, "{:#?}", chat.rows().await);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_goes_on_with_the_turn_that_was_cut_off() {
    let mut chat = chat([Step::Stall("One")]).await;
    let prompt = says(OLD).with_id("sent-once");
    chat.cut_off(prompt.clone(), None).await;
    chat.run(prompt).await;
    assert_eq!(chat.script.last_request(), [person(OLD)]);
    assert_eq!(chat.notes().await, 0);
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

/// The store fails for a moment, just when the note is due. Sent all the same, the new message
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
            [person(OLD), model(TURN_CUT_OFF_NOTICE), person(NEW)],
            "{fault}"
        );
        assert_eq!(chat.script.seen.lock().unwrap().len(), 2, "{fault}");
        assert_eq!(chat.notes().await, 1, "{fault}");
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
    for (edited_at, notes) in [(2_000, 1), (1_000, 0)] {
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
    let folder = chat.folder.path().join("sessions").join("open-turns");
    let marks = || std::fs::read_dir(&folder).unwrap().count();
    chat.cut_off(says(OLD), None).await;
    assert_eq!(marks(), 1);
    chat.sessions().delete_session(&chat.id).await.unwrap();
    assert_eq!(marks(), 0);
}
