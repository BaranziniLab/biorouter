//! A question that holds the turn: `a2ui__present_surface` with `wait: true`, asked by the real
//! built-in server through the real extension manager and reply loop.
//!
//! What is worth proving here is who can be asked. The server's request is answered in a task of
//! rmcp's own, so whether a person is there has to travel with the call. Every `timeout` is a bound
//! on a failing run, never a rendezvous.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use biorouter::action_required_manager::{ActionRequiredManager, ElicitationOutcome};
use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::extension_manager::ExtensionManager;
use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::{ActionRequiredData, Message, MessageContent};
use biorouter::model::ModelConfig;
use biorouter::privacy::CallCapability;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use biorouter::user_surface::{this_host_ends_questions, without_human_surface};
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, Tool};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const BOUND: Duration = Duration::from_secs(30);
const QUESTION: &str = r#"arm = Question("Which arm?", ["Stage II", "Stage III"], "Stage II")
root = Column([arm])"#;
const NO_ANSWER: &str = "No answer yet.";
/// Longer than any question waits, and than [`SHORT`].
const TOO_LONG: Duration = Duration::from_secs(241);
/// A timeout somebody set on an extension, shorter than a question waits.
const SHORT: Duration = Duration::from_secs(60);

fn extension(name: &str) -> ExtensionConfig {
    let (name, description) = (name.to_owned(), String::new());
    if name == "code_execution" {
        return ExtensionConfig::Platform {
            name,
            description,
            bundled: Some(true),
            available_tools: vec![],
        };
    }
    ExtensionConfig::Builtin {
        name,
        description,
        display_name: None,
        timeout: Some(SHORT.as_secs()),
        bundled: Some(true),
        available_tools: vec![],
    }
}

fn call(name: &str, arguments: Value) -> CallToolRequestParams {
    CallToolRequestParams {
        task: None,
        meta: None,
        name: name.to_owned().into(),
        arguments: arguments.as_object().cloned(),
    }
}

async fn chat(sessions: &SessionManager, kind: SessionType) -> String {
    let folder = std::env::temp_dir();
    let session = sessions.create_session(folder, "waiting question".into(), kind);
    session.await.unwrap().id
}

fn question_in(message: &Message) -> Option<&ActionRequiredData> {
    message.content.iter().find_map(|content| match content {
        MessageContent::ActionRequired(action) => {
            matches!(action.data, ActionRequiredData::Elicitation { .. }).then_some(&action.data)
        }
        _ => None,
    })
}

/// The extension manager of a chat with A2UI and Code Execution.
async fn with_a2ui_and_scripts(sessions: &Arc<SessionManager>) -> Arc<ExtensionManager> {
    let manager = Arc::new(ExtensionManager::new(
        Arc::new(tokio::sync::Mutex::new(None)),
        Arc::clone(sessions),
    ));
    for name in ["a2ui", "code_execution"] {
        manager.add_extension(extension(name)).await.unwrap();
    }
    manager
}

/// A run nobody watches and a subagent ask the same question, and neither may hold its call open
/// for it: the view comes back at once, to be answered in the chat.
#[tokio::test(flavor = "multi_thread")]
async fn where_nobody_can_answer_the_view_comes_back_at_once() {
    let data = TempDir::new().unwrap();
    let sessions = Arc::new(SessionManager::new(data.path().to_path_buf()));
    let manager = with_a2ui_and_scripts(&sessions).await;
    let view = json!({ "express": QUESTION, "wait": true });
    let person = chat(&sessions, SessionType::User).await;
    let child = chat(&sessions, SessionType::SubAgent).await;
    let unread = "20991231_1".to_owned();
    let ask = || call("a2ui__present_surface", view.clone());

    for (case, session, call, watched) in [
        // A schedule's run and `POST /agent/call_tool` mark themselves the same way.
        ("a run without a person", &person, ask(), false),
        ("a subagent", &child, ask(), true),
        // It may be a subagent's.
        ("a chat that cannot be read", &unread, ask(), true),
        // A headless terminal run ends other extensions' questions with a word to the person. This
        // one needs none: its view is in the answer.
        ("a headless run", &person, ask(), false),
    ] {
        if case == "a headless run" {
            this_host_ends_questions();
        }
        let run = async {
            let cap = CallCapability::public_enforced();
            let stop = CancellationToken::new();
            let running = manager.dispatch_tool_call(session, call, cap, stop);
            running.await.unwrap().result.await.unwrap()
        };
        let run = async {
            if watched {
                run.await
            } else {
                without_human_surface(run).await
            }
        };
        let result = tokio::time::timeout(BOUND, run)
            .await
            .unwrap_or_else(|_| panic!("{case} waited for an answer"));
        assert_ne!(result.is_error, Some(true), "{case}: {result:?}");
        let text = serde_json::to_string(&result.content).unwrap();
        assert!(text.contains(NO_ANSWER), "{case}: {text}");
        let asked = ActionRequiredManager::global().drain_requests(session);
        assert!(asked.is_empty(), "{case} asked anyway: {asked:?}");
    }
}

/// A script cannot wait: what it presents is drawn nowhere, so a question asked from one used to be
/// told it stays open while nobody could see it, and the model asked the person to answer it (live
/// check F6). Refused before the server is reached, with words that send the model to the direct
/// call, whether or not a person watches.
#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_waits_is_sent_to_the_direct_call() {
    let data = TempDir::new().unwrap();
    let sessions = Arc::new(SessionManager::new(data.path().to_path_buf()));
    let manager = with_a2ui_and_scripts(&sessions).await;
    let view = json!({ "express": QUESTION, "wait": true });
    let script = format!(
        "import {{ present_surface }} from \"a2ui\"; record_result(present_surface({view}));"
    );
    let person = chat(&sessions, SessionType::User).await;
    for watched in [true, false] {
        let run = async {
            let script = call("code_execution__execute_code", json!({ "code": &script }));
            let cap = CallCapability::public_enforced();
            let stop = CancellationToken::new();
            let running = manager.dispatch_tool_call(&person, script, cap, stop);
            running.await.unwrap().result.await
        };
        let run = async {
            if watched {
                run.await
            } else {
                without_human_surface(run).await
            }
        };
        let said = match tokio::time::timeout(BOUND, run).await {
            Ok(Ok(result)) => serde_json::to_string(&result.content).unwrap(),
            Ok(Err(error)) => error.message.to_string(),
            Err(_) => panic!("a script waited for an answer"),
        };
        assert!(
            said.contains("A script cannot wait for an answer"),
            "{said}"
        );
        assert!(said.contains("a2ui__present_surface` directly"), "{said}");
        for claim in [NO_ANSWER, "stays open"] {
            assert!(!said.contains(claim), "{said}");
        }
        let asked = ActionRequiredManager::global().drain_requests(&person);
        assert!(asked.is_empty(), "a script asked anyway: {asked:?}");
    }
}

/// Asks the question in its first reply and ends the turn in its second.
struct Asks {
    calls: AtomicUsize,
    seen: Mutex<Vec<Message>>,
}

#[async_trait]
impl Provider for Asks {
    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        _system_prompt: &str,
        messages: &[Message],
        _tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        let usage = ProviderUsage::new("mock-model".into(), Usage::default());
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let ask = json!({ "express": QUESTION, "wait": true });
            let request = Ok(call("a2ui__present_surface", ask));
            return Ok((
                Message::assistant().with_tool_request("ask", request),
                usage,
            ));
        }
        *self.seen.lock().unwrap() = messages.to_vec();
        Ok((Message::assistant().with_text("Done."), usage))
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new("mock-model").unwrap()
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "mock-asks"
    }
}

/// What a turn with a question left behind.
struct Asked {
    /// The tool's result, as the model read it.
    result: String,
    /// Every text row the model read after it.
    words: String,
    /// The chat as it was stored.
    chat: Vec<Message>,
}

/// The clock jumps ahead while everything else stays as it is. Needs a runtime of one thread.
async fn after(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
    // Whatever the clock ended gets its turn.
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// Runs one turn that asks, and lets `answer` act on the waiting question.
async fn turn_with<F>(answer: impl FnOnce(Arc<Agent>, String, String) -> F) -> Asked
where
    F: std::future::Future<Output = ()>,
{
    let data = TempDir::new().unwrap();
    let sessions = Arc::new(SessionManager::new(data.path().to_path_buf()));
    let agent = Arc::new(Agent::with_config(AgentConfig::new(
        Arc::clone(&sessions),
        PermissionManager::instance(),
        None,
        BioRouterMode::Auto,
    )));
    let session = chat(&sessions, SessionType::User).await;
    let provider = Arc::new(Asks {
        calls: AtomicUsize::new(0),
        seen: Mutex::default(),
    });
    let bound = Arc::clone(&provider) as Arc<dyn Provider>;
    agent.update_provider(bound, &session).await.unwrap();
    agent.add_extension(extension("a2ui")).await.unwrap();

    let (tx, mut events) = mpsc::unbounded_channel();
    let (running, id) = (Arc::clone(&agent), session.clone());
    let turn = tokio::spawn(async move {
        let config = SessionConfig {
            id,
            schedule_id: None,
            max_turns: Some(6),
            max_tool_calls: None,
            retry_config: None,
            budget: None,
            reasoning_effort: None,
        };
        let asks = Message::user().with_text("Compare the arms.");
        let mut stream = running.reply(asks, config, None).await.unwrap();
        while let Some(event) = stream.next().await {
            let _ = tx.send(event.unwrap());
        }
    });
    let question = tokio::time::timeout(BOUND, async {
        while let Some(event) = events.recv().await {
            if let AgentEvent::Message(message) = event {
                if let Some(question) = question_in(&message) {
                    return question.clone();
                }
            }
        }
        panic!("the turn ended without asking");
    })
    .await
    .expect("the question reaches the chat");
    let ActionRequiredData::Elicitation {
        id,
        surface,
        server,
        ..
    } = question
    else {
        unreachable!()
    };
    assert_eq!(server.as_deref(), Some("a2ui"));
    let shown = serde_json::to_string(&surface.expect("the built-in's view is kept")).unwrap();
    assert!(shown.contains("Stage III"), "{shown}");

    answer(agent, session.clone(), id).await;
    tokio::time::timeout(BOUND, turn).await.unwrap().unwrap();
    let seen = std::mem::take(&mut *provider.seen.lock().unwrap());
    let result = seen.iter().flat_map(|row| &row.content);
    let result = result.filter(|part| matches!(part, MessageContent::ToolResponse(_)));
    let result = serde_json::to_string(&result.collect::<Vec<_>>()).unwrap();
    let words: Vec<_> = seen.iter().map(Message::as_concat_text).collect();
    let stored = sessions.get_session(&session, true).await.unwrap();
    Asked {
        result,
        words: words.join("\n"),
        chat: stored.conversation.unwrap().messages().clone(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_comes_back_inside_the_turn() {
    let Asked { result, .. } = turn_with(|_, session, id| async move {
        let answer = json!({ "arm": "Stage III" });
        let questions = ActionRequiredManager::global();
        let claim = questions
            .claim_ordinary_elicitation(&session, &id, Some(&answer))
            .unwrap();
        // The words the chat keeps are the ones the model gets.
        assert_eq!(claim.readable(&answer), "Stage III");
        claim.finish(ElicitationOutcome::Answered(answer));
    })
    .await;
    assert!(result.contains("The person answered"), "{result}");
    assert!(result.contains("Stage III"), "{result}");
}

/// The person writes instead. The app sends their words first and passes the question once they
/// are taken, so the words must be waiting when the tool gives up, and reach the model after it.
#[tokio::test(flavor = "multi_thread")]
async fn words_sent_instead_of_an_answer_reach_the_model() {
    let words = "Neither, use the pooled arm";
    let Asked {
        result,
        words: read,
        ..
    } = turn_with(|agent, session, id| async move {
        agent
            .try_queue_soft_interrupt(words.into(), None)
            .expect("a turn that waits for an answer takes a message");
        let questions = ActionRequiredManager::global();
        questions.submit_decline(&session, id).await.unwrap();
    })
    .await;
    assert!(result.contains("did not pick an answer here"), "{result}");
    assert!(read.contains(words), "{read}");
}

/// Nobody answers in time. The model is told that the question stays open, and it does: the chat
/// keeps the card it drew, unanswered, and an answer is the person's next message. The result holds
/// no second copy of the view, or the chat would draw the question twice.
#[tokio::test]
async fn a_question_nobody_answered_in_time_stays_open_in_the_chat() {
    let asked = turn_with(|_, session, id| async move {
        after(TOO_LONG).await;
        let late = json!({ "arm": "Stage III" });
        let questions = ActionRequiredManager::global();
        assert!(
            questions
                .claim_ordinary_elicitation(&session, &id, Some(&late))
                .is_err(),
            "nothing waits for this answer any more"
        );
    })
    .await;
    let result = &asked.result;
    assert!(result.contains(NO_ANSWER), "{result}");
    assert!(result.contains("The question stays open"), "{result}");
    assert!(!result.contains("ui://"), "{result}");
    let rows = asked.chat.iter().filter_map(question_in);
    let [ActionRequiredData::Elicitation { surface, .. }] = &rows.collect::<Vec<_>>()[..] else {
        panic!("the chat keeps one question")
    };
    let view = surface
        .as_ref()
        .expect("the chat keeps the view")
        .to_string();
    assert!(view.contains("Stage III"), "{view}");
    let answered = serde_json::to_string(&asked.chat).unwrap();
    assert!(!answered.contains("elicitationResponse"), "{answered}");
}

/// The extension's own timeout is for its work. The person takes longer than that to answer, and
/// the answer still counts.
#[tokio::test]
async fn a_timeout_of_the_extension_does_not_end_a_question() {
    let Asked { result, .. } = turn_with(|_, session, id| async move {
        after(SHORT * 3).await;
        let answer = json!({ "arm": "Stage III" });
        let questions = ActionRequiredManager::global();
        let claim = questions
            .claim_ordinary_elicitation(&session, &id, Some(&answer))
            .expect("the question still waits");
        claim.finish(ElicitationOutcome::Answered(answer));
    })
    .await;
    assert!(result.contains("The person answered"), "{result}");
}

/// The answer arrived in time and was still being stored when the time ran out. The chat shows it,
/// so the model gets it too.
#[tokio::test]
async fn an_answer_claimed_in_time_reaches_the_model() {
    let Asked { result, .. } = turn_with(|_, session, id| async move {
        let answer = json!({ "arm": "Stage III" });
        let questions = ActionRequiredManager::global();
        let claim = questions
            .claim_ordinary_elicitation(&session, &id, Some(&answer))
            .unwrap();
        after(TOO_LONG).await;
        assert!(
            !claim.is_closed(),
            "the call waits for the answer it was promised"
        );
        claim.finish(ElicitationOutcome::Answered(answer));
    })
    .await;
    assert!(result.contains("The person answered"), "{result}");
    assert!(!result.contains(NO_ANSWER), "{result}");
}
