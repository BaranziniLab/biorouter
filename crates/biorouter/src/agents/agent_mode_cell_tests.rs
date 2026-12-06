//! S0 of the agent settings design: an agent's approval mode lives in a
//! `ModeCell`, and `Agent::set_mode` reaches the calling chat at its next tool
//! call.
//!
//! Before it, `AgentConfig::biorouter_mode` was a plain value fixed when the
//! agent was built, the reply loop read it once per turn, and the system prompt
//! read `BIOROUTER_MODE` from the configuration on every build. A mode change
//! made for a chat therefore reached neither its gates nor, consistently, its
//! prompt.

use super::*;
use crate::agents::AgentConfig;
use crate::config::permission::PermissionManager;
use crate::config::BioRouterMode;
use crate::model::ModelConfig;
use crate::providers::base::{ProviderMetadata, ProviderUsage, Usage};
use crate::security::browser_use::ModeForbidsBrowser;
use crate::security::computer_use::ModeForbidsComputerUse;
use std::sync::atomic::AtomicUsize;
use std::sync::{Mutex as StdMutex, Weak};
use tempfile::TempDir;

/// An extension name no tier list knows, so nothing but the mode decides
/// whether its tool runs.
const EXTENSION: &str = "modecheck";
const TOOL: &str = "modecheck__data_sources";
const CHAT_ONLY: &str = "Right now you are in the chat only mode";

/// A model that answers from a script and, before answering call `n`, sets the
/// chat's mode to `modes[n]` when there is one, the way a settings change made
/// during the turn would. It records the newest tool result it was shown.
struct Scripted {
    script: Vec<Message>,
    modes: Vec<Option<BioRouterMode>>,
    calls: AtomicUsize,
    agent: StdMutex<Option<Weak<Agent>>>,
    seen: StdMutex<Vec<String>>,
}

impl Scripted {
    fn new(script: Vec<Message>, modes: Vec<Option<BioRouterMode>>) -> Arc<Self> {
        Arc::new(Self {
            script,
            modes,
            calls: AtomicUsize::new(0),
            agent: StdMutex::new(None),
            seen: StdMutex::new(Vec::new()),
        })
    }

    fn serve(&self, agent: &Arc<Agent>) {
        *self.agent.lock().unwrap() = Some(Arc::downgrade(agent));
    }

    fn shown(&self, call: usize) -> String {
        self.seen
            .lock()
            .unwrap()
            .get(call)
            .cloned()
            .unwrap_or_else(|| panic!("the model was called fewer than {} times", call + 1))
    }
}

/// The newest tool result in `messages`, as text.
fn newest_tool_result(messages: &[Message]) -> String {
    messages
        .iter()
        .rev()
        .flat_map(|message| message.content.iter().rev())
        .find_map(|content| match content {
            MessageContent::ToolResponse(response) => Some(match &response.tool_result {
                Ok(result) => result
                    .content
                    .iter()
                    .filter_map(|c| c.as_text().map(|t| t.text.clone()))
                    .collect::<Vec<_>>()
                    .join("\n"),
                Err(error) => error.message.to_string(),
            }),
            _ => None,
        })
        .unwrap_or_default()
}

#[async_trait::async_trait]
impl Provider for Scripted {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "mode_cell_scripted"
    }

    fn tier(&self) -> ProviderTier {
        ProviderTier::Public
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
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(Some(mode)) = self.modes.get(n) {
            let agent = self
                .agent
                .lock()
                .unwrap()
                .as_ref()
                .and_then(Weak::upgrade)
                .expect("the agent outlives its turn");
            agent.set_mode(*mode);
        }
        self.seen.lock().unwrap().push(newest_tool_result(messages));
        let reply = self
            .script
            .get(n)
            .cloned()
            .unwrap_or_else(|| Message::assistant().with_text("(script exhausted)"));
        Ok((
            reply,
            ProviderUsage::new(
                "scripted-model".to_string(),
                Usage::new(Some(10), Some(5), Some(15)),
            ),
        ))
    }
}

fn call_tool(id: &str) -> Message {
    Message::assistant().with_tool_request(
        id,
        Ok(CallToolRequestParams {
            task: None,
            meta: None,
            name: TOOL.into(),
            arguments: Some(rmcp::object!({})),
        }),
    )
}

struct Fixture {
    agent: Arc<Agent>,
    session_id: String,
    _dirs: Vec<TempDir>,
}

/// An agent on its own store in `mode`, with one chat bound to `provider` and
/// one in-process extension loaded.
async fn fixture(mode: BioRouterMode, provider: Arc<dyn Provider>) -> Fixture {
    let data = TempDir::new().unwrap();
    let work = TempDir::new().unwrap();
    let permissions = TempDir::new().unwrap();
    let session_manager = Arc::new(SessionManager::new(data.path().to_path_buf()));
    let agent = Arc::new(Agent::with_config(
        AgentConfig::new(
            Arc::clone(&session_manager),
            Arc::new(PermissionManager::new(permissions.path().to_path_buf())),
            None,
            mode,
        )
        .with_project_hooks(false),
    ));
    agent
        .extension_manager
        .add_inprocess_server(
            EXTENSION,
            biorouter_mcp::datasql::server::DataSqlServer::new(HashMap::new()),
        )
        .await
        .expect("inject the extension");
    let session = session_manager
        .create_session(
            work.path().to_path_buf(),
            "mode cell".to_string(),
            SessionType::User,
        )
        .await
        .unwrap();
    agent
        .update_provider(provider, &session.id)
        .await
        .expect("bind the chat's model");
    Fixture {
        agent,
        session_id: session.id,
        _dirs: vec![data, work, permissions],
    }
}

async fn turn(fixture: &Fixture, prompt: &str) {
    let stream = fixture
        .agent
        .reply(
            Message::user().with_text(prompt),
            SessionConfig {
                id: fixture.session_id.clone(),
                schedule_id: None,
                max_turns: Some(10),
                max_tool_calls: None,
                budget: None,
                retry_config: None,
                reasoning_effort: None,
            },
            None,
        )
        .await
        .expect("the turn starts");
    tokio::pin!(stream);
    while let Some(event) = stream.next().await {
        event.expect("the turn runs");
    }
}

/// The headline: a mode change made while a turn runs reaches that chat at its
/// next tool call, in both directions, without waiting for the next turn.
#[tokio::test]
async fn a_mode_change_reaches_the_chat_at_its_next_tool_call() {
    let model = Scripted::new(
        vec![
            call_tool("first"),
            call_tool("second"),
            call_tool("third"),
            Message::assistant().with_text("done"),
        ],
        vec![None, Some(BioRouterMode::Chat), Some(BioRouterMode::Auto)],
    );
    let fx = fixture(BioRouterMode::Auto, model.clone()).await;
    model.serve(&fx.agent);

    turn(&fx, "look at the data sources three times").await;

    let first = model.shown(1);
    assert!(
        !first.contains(CHAT_MODE_TOOL_SKIPPED_RESPONSE) && !first.is_empty(),
        "the first call, made in Completely Autonomous, ran: {first}"
    );
    let second = model.shown(2);
    assert!(
        second.contains(CHAT_MODE_TOOL_SKIPPED_RESPONSE),
        "the chat was put in Chat only before its second call was judged, and the call \
         ran anyway: {second}"
    );
    let third = model.shown(3);
    assert!(
        !third.contains(CHAT_MODE_TOOL_SKIPPED_RESPONSE) && !third.is_empty(),
        "the chat was put back in Completely Autonomous before its third call, and the \
         call was still skipped: {third}"
    );
    assert_eq!(fx.agent.mode(), BioRouterMode::Auto);
}

/// The prompt describes the mode the agent enforces, whatever the configuration
/// says, and follows `Agent::set_mode`.
#[tokio::test]
async fn the_prompt_follows_the_agents_mode_not_the_configuration() {
    let model = Scripted::new(Vec::new(), Vec::new());
    let fx = fixture(BioRouterMode::Auto, model).await;
    let work = std::env::current_dir().unwrap();
    let prompt = |configured: &'static str| {
        let agent = Arc::clone(&fx.agent);
        let session_id = fx.session_id.clone();
        let work = work.clone();
        crate::config::with_config_overrides(
            HashMap::from([("BIOROUTER_MODE".to_string(), configured.to_string())]),
            async move {
                agent
                    .prepare_tools_and_prompt(&session_id, &work)
                    .await
                    .expect("the prompt builds")
                    .2
            },
        )
    };

    assert!(
        !prompt("chat").await.contains(CHAT_ONLY),
        "an agent in Completely Autonomous was told it is in Chat only because the \
         configuration says so"
    );

    assert_eq!(fx.agent.set_mode(BioRouterMode::Chat), BioRouterMode::Auto);
    assert_eq!(
        prompt("auto").await.matches(CHAT_ONLY).count(),
        1,
        "an agent put in Chat only was not told so"
    );

    fx.agent.set_mode(BioRouterMode::Approve);
    assert!(!prompt("chat").await.contains(CHAT_ONLY));
}

/// `Agent::set_mode` tells Biorouter Copilot and the Biorouter Browser, which
/// refuse every call in Chat only and accept calls again when it ends.
#[tokio::test]
async fn set_mode_reaches_copilot_and_the_browser() {
    let model = Scripted::new(Vec::new(), Vec::new());
    let fx = fixture(BioRouterMode::Auto, model).await;
    let manager = &fx.agent.extension_manager;
    let copilot_forbidden = |result: anyhow::Result<()>| {
        result
            .err()
            .is_some_and(|error| error.downcast_ref::<ModeForbidsComputerUse>().is_some())
    };
    let browser_forbidden = |result: anyhow::Result<()>| {
        result
            .err()
            .is_some_and(|error| error.downcast_ref::<ModeForbidsBrowser>().is_some())
    };

    assert!(!copilot_forbidden(
        manager
            .computer_use_status(&fx.session_id)
            .await
            .map(|_| ())
    ));
    assert!(!browser_forbidden(
        manager.browser_use_status(&fx.session_id).await.map(|_| ())
    ));

    fx.agent.set_mode(BioRouterMode::Chat);
    assert!(
        copilot_forbidden(
            manager
                .computer_use_status(&fx.session_id)
                .await
                .map(|_| ())
        ),
        "Biorouter Copilot still answers in Chat only"
    );
    assert!(
        browser_forbidden(manager.browser_use_status(&fx.session_id).await.map(|_| ())),
        "the Biorouter Browser still answers in Chat only"
    );

    fx.agent.set_mode(BioRouterMode::SmartApprove);
    assert!(!copilot_forbidden(
        manager
            .computer_use_status(&fx.session_id)
            .await
            .map(|_| ())
    ));
    assert!(!browser_forbidden(
        manager.browser_use_status(&fx.session_id).await.map(|_| ())
    ));
}

/// A mode change reaches only the chat it is made for. A subagent's config is
/// a clone of its parent's, which copies the mode, so the two never share a
/// cell; the bridge and a script's call judge hold a live handle.
#[tokio::test]
async fn set_mode_reaches_its_own_agent_and_its_handles_only() {
    let first = fixture(BioRouterMode::Auto, Scripted::new(Vec::new(), Vec::new())).await;
    let second = fixture(BioRouterMode::Auto, Scripted::new(Vec::new(), Vec::new())).await;
    let handle = first.agent.config.biorouter_mode.handle();
    let copied = first.agent.config.clone();

    assert_eq!(
        first.agent.set_mode(BioRouterMode::Approve),
        BioRouterMode::Auto
    );
    assert_eq!(first.agent.mode(), BioRouterMode::Approve);
    assert_eq!(
        handle.get(),
        BioRouterMode::Approve,
        "a handle follows its agent"
    );
    assert_eq!(
        second.agent.mode(),
        BioRouterMode::Auto,
        "another chat's agent kept its own mode"
    );
    assert_eq!(
        copied.biorouter_mode.get(),
        BioRouterMode::Auto,
        "a cloned config is a copy taken before the change"
    );
    assert_eq!(
        first.agent.set_mode(BioRouterMode::Approve),
        BioRouterMode::Approve,
        "setting the same mode again returns it"
    );
}
