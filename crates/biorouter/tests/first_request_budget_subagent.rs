//! First-request budget, subagent roster: the first request a delegated child sends to its model.
//!
//! A chat on the default roster for a new session, in Completely Autonomous mode, delegates one
//! task; the child's first request (its system text and its tools) is recorded by the provider,
//! which tells the child from the parent by the system text `subagent_system.md` opens with. The
//! counts are compared with `tests/budget/first-request-ceilings.json` (see `budget_support`).
//!
//! In process, so this binary clears its own environment before `main` (`isolate_this_process`):
//! a provider key or a `BIOROUTER_*` variable in the developer's shell must not change the roster.

biorouter::keep_this_test_binary_off_the_os_credential_store!();

mod budget_support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::paths::Paths;
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::{ActionRequiredData, Message, MessageContent};
use biorouter::model::ModelConfig;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, Tool};
use rmcp::object;

use budget_support::{FirstRequest, Scrub, FIRST_MESSAGE};

/// The opening words of `subagent_system.md`: a system text carrying them is a child's.
const CHILD: &str = "You are a specialized subagent";

/// The task the parent delegates. Fixed, so the child's prompt is too.
const TASK: &str = "Reply with the single word ready.";

/// The scratch folder this binary's environment points into, made before `main`.
static SCRATCH: OnceLock<PathBuf> = OnceLock::new();

#[ctor::ctor]
fn isolate() {
    let scratch = tempfile::tempdir().expect("a scratch folder").keep();
    if Paths::path_root_override().is_none() {
        let root = scratch.join("root");
        std::fs::create_dir_all(&root).expect("a scratch root");
        std::env::set_var("BIOROUTER_PATH_ROOT", &root);
    }
    let home = scratch.join("home");
    std::fs::create_dir_all(&home).expect("a scratch home");
    budget_support::isolate_this_process(&home);
    let _ = SCRATCH.set(scratch);
}

/// Serves the parent (one `subagent` call, then text) and records the child's first request.
struct RecordingProvider {
    parent_calls: AtomicUsize,
    child: Mutex<Option<FirstRequest>>,
}

impl RecordingProvider {
    fn usage() -> ProviderUsage {
        ProviderUsage::new(
            "mock-model".to_string(),
            Usage::new(Some(10), Some(5), Some(15)),
        )
    }
}

#[async_trait]
impl Provider for RecordingProvider {
    async fn complete(
        &self,
        system_prompt: &str,
        _messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        if system_prompt.contains(CHILD) {
            let mut child = self.child.lock().unwrap();
            if child.is_none() {
                let tools = tools
                    .iter()
                    .map(|tool| {
                        FirstRequest::tool(
                            &tool.name,
                            tool.description.as_deref().unwrap_or_default(),
                            serde_json::Value::Object((*tool.input_schema).clone()),
                        )
                    })
                    .collect();
                *child = Some(FirstRequest::new(system_prompt, tools));
            }
            return Ok((Message::assistant().with_text("ready"), Self::usage()));
        }
        if self.parent_calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let call = Message::assistant().with_tool_request(
                "budget-subagent-call",
                Ok(CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: "subagent".into(),
                    arguments: Some(object!({ "instructions": TASK })),
                }),
            );
            return Ok((call, Self::usage()));
        }
        Ok((Message::assistant().with_text("done"), Self::usage()))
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

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new("mock-model").unwrap()
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata {
            name: "mock".to_string(),
            display_name: "Mock Provider".to_string(),
            description: "Records a subagent's first request".to_string(),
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
        "mock-budget-subagent"
    }
}

/// The child's own session id, which `subagent_system.md` prints, is fresh for every spawn.
fn scrub_subagent_id(system: &str) -> String {
    const LABEL: &str = "**Subagent ID**: ";
    system
        .split('\n')
        .map(|line| match line.strip_prefix(LABEL) {
            Some(_) => format!("{LABEL}<subagent id>"),
            None => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_request_of_a_subagent_fits_its_ceilings() {
    let scratch = SCRATCH.get().expect("the scratch folder made before main");
    let root = PathBuf::from(Paths::path_root_override().expect("a scratch root"));
    assert!(
        !Paths::config_dir().join("config.yaml").exists(),
        "the budget needs a fresh root, and {} already holds a config.yaml",
        root.display()
    );
    let work = scratch.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let session_manager = Arc::new(SessionManager::new(scratch.join("sessions")));
    let agent = Agent::with_config(AgentConfig::new(
        session_manager.clone(),
        PermissionManager::instance(),
        None,
        BioRouterMode::Auto,
    ));
    let session = session_manager
        .create_session(
            work.clone(),
            "first-request budget".to_string(),
            SessionType::User,
        )
        .await
        .unwrap();
    let provider = Arc::new(RecordingProvider {
        parent_calls: AtomicUsize::new(0),
        child: Mutex::new(None),
    });
    agent
        .update_provider(provider.clone(), &session.id)
        .await
        .unwrap();
    // The roster a new chat gets from a fresh configuration: no `extensions:` key, so the
    // defaults are seeded.
    for extension in biorouter::config::resolve_extensions_for_new_session(None, None) {
        let name = extension.key();
        agent
            .add_extension(extension)
            .await
            .unwrap_or_else(|e| panic!("the default extension {name} did not load: {e}"));
    }
    // Biorouter Copilot is offered here on every OS, whatever this machine's runtime and grants.
    biorouter_mcp::computer_use::support::test_support::pin(Some(
        biorouter_mcp::Support::Supported,
    ));

    let stream = agent
        .reply(
            Message::user().with_text(FIRST_MESSAGE),
            SessionConfig {
                id: session.id.clone(),
                schedule_id: None,
                max_turns: Some(4),
                max_tool_calls: None,
                budget: None,
                retry_config: None,
                reasoning_effort: None,
            },
            None,
        )
        .await
        .unwrap();
    tokio::pin!(stream);
    let turn = async {
        while let Some(event) = stream.next().await {
            if let AgentEvent::Message(message) = event.unwrap() {
                if let Some(MessageContent::ActionRequired(action)) = message.content.first() {
                    if let ActionRequiredData::ToolConfirmation { id, .. } = &action.data {
                        agent
                            .handle_confirmation(
                                id.clone(),
                                biorouter::permission::PermissionConfirmation {
                                    principal_type: biorouter::permission::permission_confirmation::PrincipalType::Tool,
                                    permission: biorouter::permission::Permission::AllowOnce,
                                },
                            )
                            .await;
                    }
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(120), turn)
        .await
        .expect("the parent's turn did not finish within two minutes");

    // The child runs in the background; wait for its first request.
    let mut child = None;
    for _ in 0..600 {
        child = provider.child.lock().unwrap().clone();
        if child.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let child = child.expect("the delegated child never sent a request");

    let scrub = Scrub::new().path(scratch, "<root>").path(&root, "<root>");
    let mut request = scrub.request(&child);
    request.system = scrub_subagent_id(&request.system);
    budget_support::check("subagent", &request).await;
}
