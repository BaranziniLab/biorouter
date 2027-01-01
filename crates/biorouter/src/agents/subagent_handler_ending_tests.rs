//! How a child's run ends, and that its result says so: a limit, silence, and a
//! structured result written as an ordinary reply.

use super::*;
use crate::agents::subagent_result::SubagentStatus;
use crate::config::BioRouterMode;
use crate::conversation::message::Message;
use crate::model::ModelConfig;
use crate::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use crate::providers::errors::ProviderError;
use crate::session::session_manager::SessionType;
use futures::future::BoxFuture;
use rmcp::model::{CallToolRequestParams, Tool};
use std::sync::atomic::{AtomicUsize, Ordering};

const MINUTE: Duration = Duration::from_secs(60);

/// A model that answers each request with what `answer` gives for it, counted
/// from zero, and records the last text it was shown.
struct Scripted<F> {
    answer: F,
    calls: Arc<AtomicUsize>,
    shown: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl<F> Provider for Scripted<F>
where
    F: Fn(usize) -> BoxFuture<'static, Message> + Send + Sync,
{
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "scripted"
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("scripted-model")
    }

    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        _system: &str,
        messages: &[Message],
        _tools: &[Tool],
    ) -> std::result::Result<(Message, ProviderUsage), ProviderError> {
        self.shown
            .lock()
            .unwrap()
            .push(messages.last().map(Message::as_concat_text).unwrap());
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        Ok((
            (self.answer)(call).await,
            ProviderUsage::new("scripted-model".into(), Usage::default()),
        ))
    }
}

fn says(text: &str) -> Message {
    Message::assistant().with_text(text)
}

/// A reply that says something and calls a tool, so the run goes on.
fn works(text: &str, call: usize) -> Message {
    says(text).with_tool_request(
        format!("call-{call}"),
        Ok(CallToolRequestParams {
            name: "nothing__here".into(),
            arguments: None,
            meta: None,
            task: None,
        }),
    )
}

/// The runtime's clock stands still and jumps to the next timer while this
/// lives. Held only while the model is waited for: on a stopped clock the
/// session store's own waits would run out at once.
struct ClockHeld;

impl ClockHeld {
    fn new() -> Self {
        tokio::time::pause();
        Self
    }
}

impl Drop for ClockHeld {
    fn drop(&mut self) {
        tokio::time::resume();
    }
}

struct Ended {
    result: SubagentResult,
    cancelled: bool,
    /// The reason the run's own terminal gave an observer.
    reason: String,
    /// The last text each request showed the model.
    shown: Vec<String>,
}

/// Run a child to its end the way a spawn does.
async fn run<F>(answer: F, max_turns: usize, response: Option<serde_json::Value>) -> Ended
where
    F: Fn(usize) -> BoxFuture<'static, Message> + Send + Sync + 'static,
{
    run_until(answer, max_turns, response, None).await
}

/// [`run`], with the token a person's Stop cancels.
async fn run_until<F>(
    answer: F,
    max_turns: usize,
    response: Option<serde_json::Value>,
    stop: Option<CancellationToken>,
) -> Ended
where
    F: Fn(usize) -> BoxFuture<'static, Message> + Send + Sync + 'static,
{
    use crate::session_events::SessionBusEvent;

    let temp = tempfile::TempDir::new().unwrap();
    let sessions = Arc::new(SessionManager::new(temp.path().to_path_buf()));
    let child = sessions
        .create_session(
            temp.path().to_path_buf(),
            "child".into(),
            SessionType::SubAgent,
        )
        .await
        .unwrap();
    let config = AgentConfig::new(
        sessions.clone(),
        crate::config::permission::PermissionManager::instance(),
        None,
        BioRouterMode::Auto,
    );
    let mut workflow = serde_json::json!({
        "title": "t", "description": "d",
        "instructions": "Count the notes.", "prompt": "go"
    });
    if let Some(schema) = response {
        workflow["response"] = serde_json::json!({ "json_schema": schema });
    }
    let shown = Arc::new(std::sync::Mutex::new(Vec::new()));
    let provider = Arc::new(Scripted {
        answer,
        calls: Arc::new(AtomicUsize::new(0)),
        shown: shown.clone(),
    });
    let mut task = TaskConfig::new(provider, "parent-of-an-ending-child", temp.path(), vec![]);
    task.max_turns = Some(max_turns);

    let mut events = crate::session_events::subscribe(&child.id);
    let outcome = tokio::time::timeout(
        24 * 60 * MINUTE,
        run_complete_subagent_task_outcome(
            config,
            serde_json::from_value(workflow).unwrap(),
            task,
            true,
            child.id.clone(),
            stop,
        ),
    )
    .await
    .expect("the run must end by itself");
    let reason = loop {
        let event = tokio::time::timeout(MINUTE, events.recv()).await;
        if let SessionBusEvent::TurnFinished { reason, .. } = event.unwrap().unwrap() {
            break reason;
        }
    };
    let shown = shown.lock().unwrap().clone();
    Ended {
        result: outcome.result,
        cancelled: outcome.cancelled,
        reason,
        shown,
    }
}

/// The loop closes a run at its action limit with an assistant message, which
/// used to read as the child's finished answer.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_child_stopped_at_its_action_limit_is_incomplete() {
    let ended = run(
        |call| Box::pin(async move { works(&format!("Counted file {call}."), call) }),
        3,
        None,
    )
    .await;

    let result = ended.result;
    assert_eq!(result.status, SubagentStatus::Incomplete, "{result:?}");
    assert!(
        result
            .summary
            .starts_with("Stopped by a limit (turn_limit) after 3 actions, before it finished."),
        "{}",
        result.summary
    );
    assert!(
        result.summary.contains("Counted file 2."),
        "the child's own last words stay: {}",
        result.summary
    );
    assert!(
        !result.summary.contains("action limit for this turn"),
        "the loop's sentence is not the child's answer: {}",
        result.summary
    );
    assert!(!ended.cancelled);
}

/// A child that answers with its last allowed action has finished.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_child_that_answers_with_its_last_action_is_completed() {
    let ended = run(
        |call| {
            Box::pin(async move {
                match call {
                    0 => works("Counting.", call),
                    _ => says("There are 3 notes."),
                }
            })
        },
        2,
        None,
    )
    .await;

    assert_eq!(ended.result.status, SubagentStatus::Completed);
    assert_eq!(ended.result.summary, "There are 3 notes.");
}

/// A stuck child ends by itself and says why. Nobody stopped it, so it is a
/// failure with a reason and not a cancelled run.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_silent_child_is_stopped_after_sixty_five_minutes() {
    let ended = run(
        |call| {
            Box::pin(async move {
                if call == 0 {
                    return works("Counted file 0.", call);
                }
                let _held = ClockHeld::new();
                std::future::pending().await
            })
        },
        25,
        None,
    )
    .await;

    let result = ended.result;
    assert_eq!(result.status, SubagentStatus::Error, "{result:?}");
    assert_eq!(
        result.error.as_deref(),
        Some("It gave no sign of work for 65 minutes, so Biorouter stopped it.")
    );
    assert!(
        result.summary.contains("(time_limit)") && result.summary.contains("Counted file 0."),
        "the reason and the work so far: {}",
        result.summary
    );
    assert!(!ended.cancelled, "nobody stopped this child");
    assert_eq!(ended.reason, "error");
}

/// The quiet limit stops what the child started and not only the wait for it.
#[tokio::test(start_paused = true)]
async fn the_quiet_limit_cancels_the_childs_own_work() {
    let quiet_stop = CancellationToken::new();
    let mut silent = futures::stream::pending::<Result<AgentEvent>>();
    let ended = next_event(&mut silent, Some(65 * MINUTE), &quiet_stop).await;
    assert!(
        matches!(&ended, Some(Err(("time_limit", _)))),
        "a silent run ends at the limit"
    );
    assert!(quiet_stop.is_cancelled());
}

/// A person's Stop reaches the child: it finishes no further request.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_stop_reaches_the_child() {
    let stop = CancellationToken::new();
    let pressed = stop.clone();
    let ended = run_until(
        move |call| {
            let pressed = pressed.clone();
            Box::pin(async move {
                if call == 1 {
                    pressed.cancel();
                }
                match call {
                    0..2 => works(&format!("Counted file {call}."), call),
                    _ => says("There are 3 notes."),
                }
            })
        },
        25,
        None,
        Some(stop),
    )
    .await;

    assert_eq!(ended.shown.len(), 2, "no request follows the stop");
    assert!(ended.cancelled);
    assert_eq!(ended.result.status, SubagentStatus::Incomplete);
    assert_eq!(ended.reason, "cancelled");
}

/// Every sign of work starts the wait again, so a slow child may run far longer
/// than the quiet limit.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_slow_child_that_still_works_is_not_stopped() {
    let ended = run(
        |call| {
            Box::pin(async move {
                {
                    let _held = ClockHeld::new();
                    tokio::time::sleep(64 * MINUTE).await;
                }
                match call {
                    0..3 => works("Still counting.", call),
                    _ => says("There are 3 notes."),
                }
            })
        },
        25,
        None,
    )
    .await;

    assert_eq!(ended.result.status, SubagentStatus::Completed);
    assert_eq!(ended.result.summary, "There are 3 notes.");
    assert_eq!(ended.reason, "stop");
}

/// The limit leaves room for every healthy silence, and goes away where one has no end.
#[test]
#[serial_test::serial(subagent_session_bus)]
fn the_quiet_limit_is_longer_than_every_healthy_silence() {
    use crate::agents::extension::ExtensionConfig;

    let limit = |card: Option<&str>, call: Option<&str>, extensions: &[ExtensionConfig]| {
        let _env = env_lock::lock_env([
            ("BIOROUTER_CONFIRMATION_TIMEOUT_SECS", card),
            ("BIOROUTER_CODING_AGENT_TOOL_TIMEOUT_SECS", call),
        ]);
        quiet_limit(false, extensions)
    };
    let slow = ExtensionConfig::stdio("slow", "slow", "", 7_200_u64);

    assert_eq!(limit(None, None, &[]), Some(65 * MINUTE));
    // Cards that wait for ever: a child behind one is silent for as long.
    assert_eq!(limit(Some("0"), None, &[]), None);
    // A model on this computer answers one chat after the other.
    assert_eq!(quiet_limit(true, &[]), None);
    // A coding agent's own call outlasts a short wait for cards.
    assert_eq!(limit(Some("60"), None, &[]), Some(36 * MINUTE));
    assert_eq!(limit(None, Some("7200"), &[]), Some(125 * MINUTE));
    // So does an extension whose calls may take two hours.
    assert_eq!(limit(None, None, &[slow]), Some(180 * MINUTE));
}

fn a_count() -> Option<serde_json::Value> {
    Some(serde_json::json!({
        "type": "object",
        "properties": { "count": { "type": "integer" } },
        "required": ["count"]
    }))
}

/// A child whose model cannot call `final_output` writes the JSON as its
/// reply. It used to be asked again until its action limit.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn json_written_as_the_reply_is_the_structured_result() {
    let ended = run(
        |call| {
            Box::pin(async move {
                match call {
                    0 => says("There are 3 notes."),
                    1 => says(r#"{"count": "three"}"#),
                    _ => says("```json\n{\n  \"count\": 3\n}\n```"),
                }
            })
        },
        25,
        a_count(),
    )
    .await;

    assert_eq!(ended.result.status, SubagentStatus::Completed);
    assert_eq!(ended.result.summary, r#"{"count":3}"#);
    assert_eq!(
        ended.shown.len(),
        3,
        "prose and a wrong value are asked about, the right value ends the run: {:?}",
        ended.shown
    );
    for asked in &ended.shown[1..] {
        assert!(asked.contains("reply with only the JSON"), "{asked}");
    }
}
