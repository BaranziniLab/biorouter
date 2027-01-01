//! `/multiplex <task>`, from the typed line to the model's request.
//!
//! The whole reply runs; only the model is scripted. What matters to a person: the command
//! gives the model the steps and the task, a chat that cannot run it says so and spends nothing,
//! and the model is never told that the command exists.

biorouter::sandbox_this_test_binary!();

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::{session_skills, Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::permission::PermissionManager;
use biorouter::config::{with_config_overrides, BioRouterMode};
use biorouter::conversation::message::{
    Message, MessageContent, MessageProvenance, ProvenanceKind,
};
use biorouter::model::ModelConfig;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use futures::StreamExt;
use rmcp::model::Tool;
use tempfile::TempDir;

/// A sentence of the steps, and how the task follows them.
const A_STEP: &str = "Start one subagent per piece, all in one message.";
const TASK: &str = "Compare the two reports";

/// What one request held: the system text with the tools, and the messages.
struct Request {
    fixed: String,
    messages: Vec<Message>,
}

/// Answers "done" and keeps every request.
#[derive(Default)]
struct Recorder(Mutex<Vec<Request>>);

#[async_trait]
impl Provider for Recorder {
    async fn complete(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.0.lock().unwrap().push(Request {
            fixed: format!("{system}\n{}", serde_json::to_string(tools).unwrap()),
            messages: messages.to_vec(),
        });
        Ok((
            Message::assistant().with_text("done"),
            ProviderUsage::new("mock-model".to_string(), Usage::default()),
        ))
    }

    async fn complete_with_model(
        &self,
        _model: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.complete(system, messages, tools).await
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new("mock-model").unwrap()
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "mock"
    }
}

struct Chat {
    agent: Agent,
    sessions: Arc<SessionManager>,
    id: String,
    model: Arc<Recorder>,
    _folder: TempDir,
}

impl Chat {
    async fn new(mode: BioRouterMode, kind: SessionType) -> Self {
        let folder = TempDir::new().unwrap();
        let sessions = Arc::new(SessionManager::new(folder.path().to_path_buf()));
        let agent = Agent::with_config(AgentConfig::new(
            sessions.clone(),
            PermissionManager::instance(),
            None,
            mode,
        ));
        let session = sessions
            .create_session(folder.path().to_path_buf(), "chat".to_string(), kind)
            .await
            .unwrap();
        let model = Arc::new(Recorder::default());
        agent
            .update_provider(model.clone(), &session.id)
            .await
            .unwrap();
        for name in ["developer", "skills"] {
            let extension = match name {
                "skills" => ExtensionConfig::Platform {
                    name: name.to_string(),
                    description: String::new(),
                    bundled: Some(true),
                    available_tools: vec![],
                },
                _ => ExtensionConfig::Builtin {
                    name: name.to_string(),
                    description: String::new(),
                    display_name: None,
                    timeout: None,
                    bundled: Some(true),
                    available_tools: vec![],
                },
            };
            agent.add_extension(extension).await.unwrap();
        }
        Self {
            agent,
            sessions,
            id: session.id,
            model,
            _folder: folder,
        }
    }

    async fn autonomous() -> Self {
        Self::new(BioRouterMode::Auto, SessionType::User).await
    }

    /// Send one message and return the texts the person is shown.
    async fn send(&self, message: Message) -> Vec<String> {
        let config = SessionConfig {
            id: self.id.clone(),
            schedule_id: None,
            max_turns: Some(5),
            max_tool_calls: None,
            budget: None,
            retry_config: None,
            reasoning_effort: None,
        };
        let stream = self.agent.reply(message, config, None).await.unwrap();
        tokio::pin!(stream);
        let mut shown = Vec::new();
        while let Some(event) = stream.next().await {
            if let AgentEvent::Message(message) = event.unwrap() {
                shown.push(words(&message));
            }
        }
        shown
    }

    async fn type_in(&self, line: &str) -> Vec<String> {
        self.send(Message::user().with_text(line)).await
    }

    /// Everything the chat's own requests held. A title request has no tools' worth of text.
    fn requests(&self) -> Vec<(String, String)> {
        (self.model.0.lock().unwrap().iter())
            .filter(|request| request.fixed.contains("developer__shell"))
            .map(|request| {
                // Every provider drops what the model may not read.
                let read = request.messages.iter().filter(|m| m.is_agent_visible());
                let messages = read.map(words).collect::<Vec<_>>();
                (request.fixed.clone(), messages.join("\n"))
            })
            .collect()
    }
}

fn words(message: &Message) -> String {
    (message.content.iter())
        .filter_map(|part| match part {
            MessageContent::Text(text) => Some(text.text.clone()),
            MessageContent::SystemNotification(notice) => Some(notice.msg.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The steps and the task reach the model, with a picture sent beside them. The person's row
/// keeps what was typed.
#[tokio::test]
async fn the_command_gives_the_model_the_steps_and_the_task() {
    let chat = Chat::autonomous().await;
    chat.send(
        Message::user()
            .with_text(format!("/multiplex {TASK}"))
            .with_image("YWJj", "image/png"),
    )
    .await;

    let requests = chat.requests();
    assert_eq!(requests.len(), 1);
    let (_, messages) = &requests[0];
    assert!(messages.contains(A_STEP), "{messages}");
    assert!(
        messages.contains(&format!("The task:\n{TASK}")),
        "{messages}"
    );
    assert!(
        !messages.contains(&format!("/multiplex {TASK}")),
        "{messages}"
    );

    let stored = chat.sessions.get_session(&chat.id, true).await.unwrap();
    let rows = stored.conversation.unwrap();
    let typed = &rows.messages()[0];
    assert_eq!(words(typed), format!("/multiplex {TASK}"));
    assert!(typed.is_user_visible() && !typed.is_agent_visible());
    let steps = &rows.messages()[1];
    assert!(!steps.is_user_visible() && steps.is_agent_visible());
    assert!(
        steps.metadata.pinned,
        "a long run compacts, and must keep them"
    );
    assert!(
        (steps.content.iter()).any(|part| matches!(part, MessageContent::Image(_))),
        "the picture is for the model"
    );
}

/// Each use carries the whole text: the first one may be far back or summarised by then.
#[tokio::test]
async fn a_second_use_carries_the_steps_again() {
    let chat = Chat::autonomous().await;
    chat.type_in(&format!("/multiplex {TASK}")).await;
    chat.type_in("/multiplex Now the other two").await;
    let requests = chat.requests();
    let (_, messages) = requests.last().unwrap();
    assert_eq!(messages.matches(A_STEP).count(), 2, "{messages}");
    assert!(messages.contains("The task:\nNow the other two"));
}

/// Only the person starts it, so no request of an ordinary chat names it: not the system text,
/// not the tools, not a switch this chat has set.
#[tokio::test]
async fn an_ordinary_request_never_names_it() {
    let chat = Chat::autonomous().await;
    let switch = ["multiplex".to_string()];
    chat.type_in("hello").await;
    session_skills::apply(&chat.sessions, &chat.id, &switch, &[])
        .await
        .unwrap();
    chat.type_in("hello again").await;
    session_skills::apply(&chat.sessions, &chat.id, &[], &switch)
        .await
        .unwrap();
    chat.type_in("and again").await;
    let requests = chat.requests();
    assert_eq!(requests.len(), 3);
    for (fixed, messages) in requests {
        assert!(fixed.contains("workspace__subagent"), "the control");
        // The line on this repository's own branch may hold any word.
        let named = (fixed.lines().filter(|line| !line.starts_with("- git:")))
            .find(|line| line.to_lowercase().contains("multiplex"));
        assert_eq!(named, None);
        assert!(!messages.to_lowercase().contains("multiplex"), "{messages}");
    }
}

/// A chat that cannot run it says why in one sentence, and no model is asked.
#[tokio::test]
async fn a_chat_that_cannot_run_it_says_so_and_asks_no_model() {
    let chat = Chat::autonomous().await;
    assert_eq!(
        chat.type_in("/multiplex").await.last().unwrap(),
        "Type the task after /multiplex."
    );
    assert!(chat.requests().is_empty());

    let asking = Chat::new(BioRouterMode::Approve, SessionType::User).await;
    let shown = asking.type_in(&format!("/multiplex {TASK}")).await;
    assert!(
        shown
            .last()
            .unwrap()
            .starts_with("This chat cannot start subagents"),
        "{shown:?}"
    );
    assert!(asking.requests().is_empty());
}

/// The Context's own switches hold, the chat's over the one in Settings.
#[tokio::test]
async fn the_contexts_switches_hold() {
    let chat = Chat::autonomous().await;
    let line = format!("/multiplex {TASK}");
    let switch = ["multiplex".to_string()];
    let off = HashMap::from([("CONTEXT_MULTIPLEX".to_string(), "false".to_string())]);

    let shown = with_config_overrides(off.clone(), chat.type_in(&line)).await;
    assert!(
        shown
            .last()
            .unwrap()
            .starts_with("Multiplex is switched off."),
        "{shown:?}"
    );
    assert!(chat.requests().is_empty());

    session_skills::apply(&chat.sessions, &chat.id, &switch, &[])
        .await
        .unwrap();
    with_config_overrides(off, chat.type_in(&line)).await;
    assert_eq!(chat.requests().len(), 1, "on for this chat");

    session_skills::apply(&chat.sessions, &chat.id, &[], &switch)
        .await
        .unwrap();
    chat.type_in(&line).await;
    assert_eq!(chat.requests().len(), 1, "off for this chat");
}

/// Another chat's agent, and a subagent, send a sentence and not the command.
#[tokio::test]
async fn an_agent_cannot_start_it() {
    let chat = Chat::autonomous().await;
    let line = format!("/multiplex {TASK}");
    let sent = Message::user()
        .with_text(&line)
        .with_provenance(MessageProvenance {
            kind: ProvenanceKind::AgentInjection,
            from_session_id: None,
            from_session_name: None,
        });
    chat.send(sent).await;
    let child = Chat::new(BioRouterMode::Auto, SessionType::SubAgent).await;
    child.type_in(&line).await;
    for chat in [chat, child] {
        let requests = chat.requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].1.contains(&line));
        assert!(!requests[0].1.contains(A_STEP));
    }
}
