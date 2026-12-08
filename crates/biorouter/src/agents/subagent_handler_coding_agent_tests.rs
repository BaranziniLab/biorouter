//! A Claude Code or Codex child holds what a child on any other model holds.
//!
//! The owner reported on 2026-12-07 that such a child got none of Biorouter's tools. The run
//! filtered its roster down to Knowledge, Skills and the Extension Manager before writing its
//! prompt and its runtime profile, so the child was told it had nothing else and, from its
//! second turn on (a steer, a follow-up, the person typing in its tab), had nothing else: a cold
//! restore loads only what the profile granted.

use super::*;
use crate::agents::extension::ExtensionConfig;
use crate::agents::subagent_runtime_profile::persisted_subagent_extension_projection;
use crate::model::ModelConfig;
use crate::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use crate::providers::errors::ProviderError;
use crate::session::session_manager::SessionType;
use rmcp::model::Tool;

/// A provider answering to `name`, so a `claude_code` or `codex` child takes the coding-agent
/// bridge as the real ones do (`provider_uses_bridge` reads the registry id), and replying with
/// text, so the run ends after one request.
struct NamedProvider {
    name: &'static str,
}

#[async_trait::async_trait]
impl Provider for NamedProvider {
    fn metadata() -> ProviderMetadata {
        ProviderMetadata::new(
            "named-child-test",
            "Named child test",
            "",
            "named-child-model",
            vec!["named-child-model"],
            "",
            vec![],
        )
    }

    fn get_name(&self) -> &str {
        self.name
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("named-child-model")
    }

    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        _system: &str,
        _messages: &[Message],
        _tools: &[Tool],
    ) -> std::result::Result<(Message, ProviderUsage), ProviderError> {
        Ok((
            Message::assistant().with_text("child done"),
            ProviderUsage::new("named-child-model".into(), Usage::default()),
        ))
    }
}

/// The To Do capability, as a chat holds it.
fn todo() -> ExtensionConfig {
    ExtensionConfig::Platform {
        name: "todo".into(),
        description: "To Do".into(),
        bundled: Some(true),
        available_tools: Vec::new(),
    }
}

/// One child run on `provider_name` with `extensions`, to completion. Returns the session
/// store, the child's id, and the folder that keeps the store alive.
async fn run_child(
    provider_name: &'static str,
    extensions: Vec<ExtensionConfig>,
) -> (Arc<SessionManager>, String, tempfile::TempDir) {
    let temp = tempfile::TempDir::new().unwrap();
    let sm = Arc::new(SessionManager::new(temp.path().to_path_buf()));
    let child = sm
        .create_session(
            temp.path().to_path_buf(),
            format!("{provider_name} child"),
            SessionType::SubAgent,
        )
        .await
        .unwrap();
    let config = AgentConfig::new(
        sm.clone(),
        crate::config::permission::PermissionManager::instance(),
        None,
        crate::config::BioRouterMode::Auto,
    );
    let workflow: Workflow = serde_json::from_value(serde_json::json!({
        "title": "t", "description": "d",
        "instructions": "add a to-do item", "prompt": "go"
    }))
    .unwrap();
    let provider: Arc<dyn Provider> = Arc::new(NamedProvider {
        name: provider_name,
    });
    let task_config = TaskConfig::new(provider, "parent-1", temp.path(), extensions);
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        run_complete_subagent_task(config, workflow, task_config, true, child.id.clone(), None),
    )
    .await
    .expect("the child run finishes");
    (sm, child.id, temp)
}

/// The runtime profile the run wrote, as stored.
async fn stored_profile(sm: &SessionManager, child_id: &str) -> serde_json::Value {
    let session = sm.get_session(child_id, false).await.unwrap();
    session
        .extension_data
        .get_extension_state("subagent_runtime_profile", "v2")
        .cloned()
        .expect("the run writes the child's runtime profile")
}

/// The grant the child's tab and its cold restore read, for `key`.
async fn granted_tools(sm: &SessionManager, child_id: &str, key: &str) -> Vec<String> {
    let session = sm.get_session(child_id, false).await.unwrap();
    let projection = persisted_subagent_extension_projection(&session.extension_data)
        .unwrap()
        .expect("the run writes the child's runtime profile");
    let extension = projection
        .iter()
        .find(|config| config.key() == key)
        .unwrap_or_else(|| panic!("{key} is granted: {projection:?}"));
    match extension {
        ExtensionConfig::Platform {
            available_tools, ..
        } => available_tools.clone(),
        other => panic!("{key} keeps its kind: {other:?}"),
    }
}

/// F1: the child is granted, and told, every tool of what it loaded. The grant used to keep
/// none of To Do's tools (an empty grant, which a cold restore loads nothing for) and the
/// prompt said "You have access to 0 tools".
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_coding_agent_child_is_granted_and_told_its_whole_roster() {
    for provider_name in ["claude_code", "codex"] {
        let (sm, child_id, _temp) = run_child(provider_name, vec![todo()]).await;

        let granted = granted_tools(&sm, &child_id, "todo").await;
        assert!(
            granted.iter().any(|tool| tool == "todo_write"),
            "{provider_name}: the child's grant keeps To Do's tools: {granted:?}"
        );

        let profile = stored_profile(&sm, &child_id).await;
        let prompt = profile["system_prompt"].as_str().unwrap_or_default();
        assert!(
            prompt.contains("todo__todo_write"),
            "{provider_name}: the prompt names the tools the child holds: {prompt}"
        );
        assert!(
            !prompt.contains("You have access to 0 tools"),
            "{provider_name}: {prompt}"
        );
        // The prompt names what the child's bridge serves, so never a tool only the agent
        // loop runs, and never Workspace Control.
        assert!(!prompt.contains("workspace__"), "{provider_name}: {prompt}");
    }
}

/// F1, the parity it is for: the same roster gives a Claude Code child, a Codex child and a
/// child on an API model the same grant.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_coding_agent_child_and_an_api_child_get_the_same_grant() {
    let mut grants = Vec::new();
    for provider_name in ["anthropic", "claude_code", "codex"] {
        let (sm, child_id, _temp) = run_child(provider_name, vec![todo()]).await;
        let profile = stored_profile(&sm, &child_id).await;
        grants.push((provider_name, profile["extension_grants"].clone()));
    }
    let (_, api) = &grants[0];
    assert!(
        api.as_array().is_some_and(|grants| !grants.is_empty()),
        "precondition: the API child is granted To Do: {api}"
    );
    for (provider_name, grant) in &grants[1..] {
        assert_eq!(
            grant, api,
            "{provider_name}'s grant differs from the API child's"
        );
    }
}

/// F1, the half that failed every time: a finished Claude Code or Codex child restored cold (a
/// steer, a follow-up, the person typing in its tab) loads its tools back, and its next turn's
/// bridge lists them. Its grant used to be empty, so the restored child held nothing.
#[tokio::test]
#[serial_test::parallel(workspace_services)]
#[serial_test::serial(subagent_session_bus, agent_manager_pin)]
async fn a_cold_coding_agent_child_keeps_its_tools() {
    for provider_name in ["claude_code", "codex"] {
        let (sm, child_id, _temp) = run_child(provider_name, vec![todo()]).await;
        let stored = sm.get_session(&child_id, false).await.unwrap();

        let cold = Arc::new(Agent::with_config(AgentConfig::new(
            sm.clone(),
            crate::config::permission::PermissionManager::instance(),
            None,
            crate::config::BioRouterMode::Auto,
        )));
        assert!(cold
            .restore_subagent_runtime_profile(&stored)
            .await
            .expect("the child's profile restores"));
        let provider: Arc<dyn Provider> = Arc::new(NamedProvider {
            name: provider_name,
        });
        cold.update_provider(Arc::clone(&provider), &child_id)
            .await
            .expect("the restored child binds its model");
        let tools = cold.list_tools(&child_id, None).await;
        let plan = cold
            .prepare_coding_agent_bridge_plan(&child_id, &provider, &tools)
            .await
            .expect("a coding agent needs a bridge plan");
        let bridged: Vec<String> = plan
            .tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert!(
            bridged.iter().any(|name| name == "todo__todo_write"),
            "{provider_name}: the restored child is bridged its tools: {bridged:?}"
        );
        // R6 on the bridge: a subagent's plan holds no workspace tool and no Crew tool.
        assert!(
            bridged
                .iter()
                .all(|name| !name.starts_with("workspace__") && !name.starts_with("crew__")),
            "{provider_name}: {bridged:?}"
        );
        // The names a child's prompt lists are this same bridge's.
        assert_eq!(
            cold.coding_agent_bridge_tool_names(&child_id, &tools).await,
            Some(bridged),
            "{provider_name}"
        );
    }
}
