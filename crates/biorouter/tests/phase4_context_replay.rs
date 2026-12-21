biorouter::sandbox_this_test_binary!();

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::{Agent, AgentConfig, SessionConfig};
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::context_mgmt::elision::list_tool_results;
use biorouter::context_mgmt::DEFAULT_COMPACT_KEEP_LAST_TURNS;
use biorouter::conversation::message::{Message, MessageContent};
use biorouter::conversation::Conversation;
use biorouter::model::ModelConfig;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::{SessionManager, SessionType};
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, CallToolResult, Content, Role, Tool};
use rmcp::object;
use tempfile::tempdir;

const OLD_FACT: &str = "Raw archive entry: the reference is harbor-39.";
const OLD_RESULT: &str = "Archive lookup\nDetail below the preview: harbor-39.";
const PIN: &str = "The routing alias is zircon.";
const KEEP_NOTES: &str = "Retain the archive reference.";
const LATEST_PROMPT: &str = "Use the routing alias and archive reference for this reply.";
const LATEST_RESULT: &str = "Latest status: approved-green.";
const SUMMARY: &str = "## User Intent\nThe user is checking a route.\n\
    ## Technical Concepts\nArchive reference harbor-39.\n\
    ## Files\nNone.\n## Pending Tasks\nVerify the route.\n";

#[derive(Default)]
struct ReplayProvider {
    requests: Mutex<Vec<Vec<Message>>>,
    summaries: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl Provider for ReplayProvider {
    async fn complete_with_model(
        &self,
        _model: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        let usage = ProviderUsage::new(self.get_name().to_owned(), Usage::default());
        let text = prompt_text(messages);
        if messages.len() == 1 && text.starts_with("Please summarize the conversation history") {
            self.summaries
                .lock()
                .unwrap()
                .push((system.to_owned(), text));
            return Ok((Message::assistant().with_text(SUMMARY), usage));
        }
        if system.contains("You are a loop monitor") {
            return Ok((
                Message::assistant().with_text(r#"{"looping":false}"#),
                usage,
            ));
        }

        assert!(tools.iter().any(|tool| tool.name == "context"));
        let mut requests = self.requests.lock().unwrap();
        // Production providers omit person-only rows when formatting the payload.
        requests.push(
            messages
                .iter()
                .filter(|message| message.is_agent_visible())
                .cloned()
                .collect(),
        );
        let reply = match requests.len() {
            1 => tool_call(
                tool_call(
                    Message::assistant(),
                    "drop-archive",
                    "context",
                    object!({"action": "drop", "result_id": "archive"}),
                ),
                "pin-route",
                "context",
                object!({"action": "pin", "note": PIN}),
            ),
            2 | 4 => Message::assistant().with_text("Done."),
            3 => tool_call(
                Message::assistant(),
                "compact-chat",
                "context",
                object!({"action": "compact", "notes": KEEP_NOTES}),
            ),
            _ => panic!("unexpected agent request"),
        };
        Ok((reply, usage))
    }

    fn get_model_config(&self) -> ModelConfig {
        let mut model = ModelConfig::new_or_fail(self.get_name());
        model.context_limit = Some(100_000);
        model
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata {
            name: "context-replay-mock".to_owned(),
            display_name: "Context replay mock".to_owned(),
            description: "Scripted context requests".to_owned(),
            default_model: "context-replay-mock".to_owned(),
            known_models: vec![],
            model_doc_link: String::new(),
            config_keys: vec![],
            allows_unlisted_models: false,
            tier: Default::default(),
            runs_locally: false,
            institutions: vec![],
            live_model_catalogue: false,
        }
    }

    fn get_name(&self) -> &str {
        "context-replay-mock"
    }
}

fn tool_call(
    message: Message,
    id: &str,
    name: &str,
    args: serde_json::Map<String, serde_json::Value>,
) -> Message {
    message.with_tool_request(
        id,
        Ok(CallToolRequestParams {
            name: name.to_owned().into(),
            arguments: Some(args),
            task: None,
            meta: None,
        }),
    )
}

fn tool_pair(id: &str, result: &str) -> [Message; 2] {
    [
        tool_call(
            Message::assistant(),
            id,
            "developer__shell",
            object!({"command": "printf fixture"}),
        ),
        Message::user().with_tool_response(
            id,
            Ok(CallToolResult::success(vec![Content::text(
                result.to_owned(),
            )])),
        ),
    ]
}

fn response_text(messages: &[Message], id: &str) -> String {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .find(|part| {
            part.as_tool_response()
                .is_some_and(|response| response.id == id)
        })
        .and_then(MessageContent::as_tool_response_text)
        .unwrap_or_else(|| panic!("missing response for {id}"))
}

fn has_request(messages: &[Message], id: &str) -> bool {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(MessageContent::as_tool_request)
        .any(|request| request.id == id)
}

fn prompt_text(messages: &[Message]) -> String {
    messages
        .iter()
        .map(Message::as_concat_text)
        .collect::<Vec<_>>()
        .join("\n")
}

async fn stored(sessions: &SessionManager, id: &str) -> Conversation {
    sessions
        .get_session(id, true)
        .await
        .unwrap()
        .conversation
        .unwrap()
}

async fn run_turn(agent: &Agent, id: &str, prompt: &str) {
    tokio::time::timeout(Duration::from_secs(30), async {
        let config = SessionConfig {
            id: id.to_owned(),
            schedule_id: None,
            max_turns: Some(8),
            max_tool_calls: None,
            retry_config: None,
            budget: None,
            reasoning_effort: None,
        };
        let stream = agent
            .reply(Message::user().with_text(prompt), config, None)
            .await
            .unwrap();
        tokio::pin!(stream);
        while let Some(event) = stream.next().await {
            event.unwrap();
        }
    })
    .await
    .expect("scripted context turn must finish");
}

#[tokio::test]
async fn context_actions_replay_a_long_chat() {
    let work = tempdir().unwrap();
    let data = tempdir().unwrap();
    let permissions = tempdir().unwrap();
    let sessions = Arc::new(SessionManager::new(data.path().to_owned()));
    let agent = Agent::with_config(AgentConfig::new(
        sessions.clone(),
        Arc::new(PermissionManager::new(permissions.path().to_owned())),
        None,
        BioRouterMode::Auto,
    ));
    agent
        .extension_manager
        .set_working_dir(work.path().to_owned())
        .await;
    agent
        .add_extension(ExtensionConfig::Builtin {
            name: "developer".to_owned(),
            description: "developer".to_owned(),
            display_name: Some("Developer".to_owned()),
            timeout: Some(30),
            bundled: Some(true),
            available_tools: vec![],
        })
        .await
        .unwrap();
    agent
        .override_system_prompt("You are a test agent.".to_owned())
        .await;
    let session = sessions
        .create_session(
            work.path().to_owned(),
            "context replay".to_owned(),
            SessionType::Hidden,
        )
        .await
        .unwrap();
    let id = &session.id;
    let provider = Arc::new(ReplayProvider::default());
    agent.update_provider(provider.clone(), id).await.unwrap();

    sessions
        .add_message(id, &Message::user().with_text(OLD_FACT))
        .await
        .unwrap();
    for message in tool_pair("archive", OLD_RESULT) {
        sessions.add_message(id, &message).await.unwrap();
    }
    run_turn(
        &agent,
        id,
        "Keep the route handy and save the archive lookup.",
    )
    .await;

    let after_drop = stored(&sessions, id).await;
    let output = list_tool_results(&sessions, id, &after_drop, true)
        .await
        .unwrap();
    let path = &output
        .elided
        .get("archive")
        .expect("drop persisted a saved file")
        .path;
    assert_eq!(std::fs::read_to_string(path).unwrap(), OLD_RESULT);
    assert_eq!(response_text(after_drop.messages(), "archive"), OLD_RESULT);
    {
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(response_text(&requests[0], "archive").contains(OLD_RESULT));
        assert!(has_request(&requests[1], "archive"));
        let stub = response_text(&requests[1], "archive");
        assert!(stub.contains(path.as_str()), "{stub}");
        assert!(!stub.contains("Detail below the preview"), "{stub}");
        assert!(prompt_text(&requests[1]).contains(PIN));
    }

    // Advance the durable chat far enough to put the pin before the recent window.
    for turn in 0..DEFAULT_COMPACT_KEEP_LAST_TURNS + 2 {
        sessions
            .add_message(
                id,
                &Message::user().with_text(format!("Earlier turn {turn}")),
            )
            .await
            .unwrap();
        sessions
            .add_message(
                id,
                &Message::assistant().with_text(format!("Earlier answer {turn}")),
            )
            .await
            .unwrap();
    }
    sessions
        .add_message(id, &Message::user().with_text("Check the latest status."))
        .await
        .unwrap();
    for message in tool_pair("latest", LATEST_RESULT) {
        sessions.add_message(id, &message).await.unwrap();
    }
    run_turn(&agent, id, LATEST_PROMPT).await;

    {
        let summaries = provider.summaries.lock().unwrap();
        assert_eq!(summaries.len(), 1, "one requested compaction");
        let (transcript, instruction) = &summaries[0];
        assert!(transcript.contains(OLD_FACT));
        assert!(instruction.contains(&format!("\"{KEEP_NOTES}\"")));
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        let replay = &requests[3];
        let replay_text = prompt_text(replay);
        assert!(replay
            .first()
            .is_some_and(|message| message.role == Role::User));
        assert!(replay
            .iter()
            .any(|message| { message.role == Role::Assistant && message.as_concat_text() == PIN }));
        assert_eq!(
            replay_text.matches(PIN).count(),
            1,
            "replayed context: {replay_text}"
        );
        assert_eq!(replay_text.matches(LATEST_PROMPT).count(), 1);
        assert!(replay_text.contains("Archive reference harbor-39."));
        assert!(!replay_text.contains(OLD_FACT));
        assert!(!has_request(replay, "archive"));
        assert!(has_request(replay, "latest"));
        assert!(response_text(replay, "latest").contains(LATEST_RESULT));
    }

    let compacted = stored(&sessions, id).await;
    let original = compacted
        .messages()
        .iter()
        .find(|message| message.as_concat_text() == OLD_FACT)
        .expect("the original still exists in the transcript");
    assert!(original.is_user_visible());
    assert!(!original.is_agent_visible());
    assert_eq!(response_text(compacted.messages(), "archive"), OLD_RESULT);
    assert!(compacted.messages().iter().any(|message| {
        message.as_concat_text() == PIN && message.is_pinned() && message.is_agent_visible()
    }));
}
