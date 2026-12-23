//! A failure that Code Execution scripts keep handling has a bound in the real
//! `Agent::reply()` loop.
//!
//! Each script here is written differently, catches the error of the tool it
//! calls and returns, so neither the repetition guard nor the failure guard has
//! anything to stop on the script tool. The stop is on the tool inside.

#![cfg(unix)]

biorouter::sandbox_this_test_binary!();

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::{Agent, AgentConfig, AgentEvent, SessionConfig};
use biorouter::config::permission::PermissionManager;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::{Message, MessageContent};
use biorouter::model::ModelConfig;
use biorouter::providers::base::{Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, CallToolResult, RawContent, Tool};
use serde_json::{json, Value};
use tempfile::TempDir;

const SCRIPT: &str = "code_execution__execute_code";

/// Sends `scripts` one after another, then answers.
struct ScriptingProvider {
    scripts: Vec<String>,
    requests: Mutex<Vec<Vec<Message>>>,
}

fn scripts_sent(messages: &[Message]) -> usize {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .filter(|content| {
            matches!(content, MessageContent::ToolRequest(request)
                if request.tool_call.as_ref().is_ok_and(|call| call.name == SCRIPT))
        })
        .count()
}

#[async_trait]
impl Provider for ScriptingProvider {
    async fn complete(
        &self,
        _system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        let usage = ProviderUsage::new(
            "mock-model".to_string(),
            Usage::new(Some(10), Some(5), Some(15)),
        );
        // A side request (a title, a check of the turn) offers no tools.
        if tools.is_empty() {
            return Ok((Message::assistant().with_text("ok"), usage));
        }
        self.requests.lock().unwrap().push(messages.to_vec());
        let sent = scripts_sent(messages);
        let reply = match self.scripts.get(sent) {
            Some(code) => Message::assistant().with_tool_request(
                format!("script-{sent}"),
                Ok(CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: SCRIPT.into(),
                    arguments: json!({ "code": code }).as_object().cloned(),
                }),
            ),
            None => Message::assistant().with_text("done"),
        };
        Ok((reply, usage))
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
        "mock-test"
    }
}

/// What one script did: whether it returned, what it said, and its calls.
struct Ran {
    returned: bool,
    text: String,
    calls: Vec<Value>,
}

fn ran(result: &CallToolResult) -> Ran {
    Ran {
        returned: result.is_error != Some(true),
        text: result
            .content
            .iter()
            .filter_map(|content| match &content.raw {
                RawContent::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect(),
        calls: result
            .meta
            .as_ref()
            .and_then(|meta| meta.get("biorouter/tool-calls"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    }
}

/// One turn in which the model sends `scripts`, with every script's result and
/// everything the model was sent.
async fn turn(scripts: Vec<String>) -> (Vec<Ran>, String) {
    let work = TempDir::new().unwrap();
    std::fs::write(work.path().join(".env"), "NAME=value\n").unwrap();
    let store = TempDir::new().unwrap();
    let sessions = Arc::new(SessionManager::new(store.path().join("sessions")));
    let agent = Agent::with_config(AgentConfig::new(
        sessions.clone(),
        Arc::new(PermissionManager::new(store.path().join("config"))),
        None,
        BioRouterMode::Auto,
    ));
    let session = sessions
        .create_session(
            work.path().canonicalize().unwrap(),
            "handled failures".into(),
            SessionType::Hidden,
        )
        .await
        .unwrap();
    let provider = Arc::new(ScriptingProvider {
        scripts,
        requests: Mutex::new(Vec::new()),
    });
    agent
        .update_provider(provider.clone(), &session.id)
        .await
        .unwrap();
    agent
        .extension_manager
        .set_working_dir(work.path().canonicalize().unwrap())
        .await;
    for config in [
        ExtensionConfig::Builtin {
            name: "developer".into(),
            description: "developer".into(),
            display_name: Some("Developer".into()),
            timeout: Some(300),
            bundled: Some(true),
            available_tools: vec![],
        },
        ExtensionConfig::Platform {
            name: "code_execution".into(),
            description: "code execution".into(),
            bundled: Some(true),
            available_tools: vec![],
        },
    ] {
        agent.add_extension(config).await.unwrap();
    }

    let stream = agent
        .reply(
            Message::user().with_text("Please look into it."),
            SessionConfig {
                id: session.id.clone(),
                schedule_id: None,
                max_turns: Some(30),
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
    let mut results = Vec::new();
    while let Some(event) = stream.next().await {
        if let AgentEvent::Message(message) = event.unwrap() {
            for content in &message.content {
                if let MessageContent::ToolResponse(response) = content {
                    results.push(ran(response.tool_result.as_ref().unwrap()));
                }
            }
        }
    }
    let requests = provider.requests.lock().unwrap();
    let told = requests
        .iter()
        .flatten()
        .map(Message::as_concat_text)
        .collect::<Vec<_>>()
        .join("\n");
    (results, told)
}

/// Nine scripts, no two alike, that each catch what `call` throws.
fn scripts_catching(call: &str) -> Vec<String> {
    (0..9)
        .map(|n| {
            format!(
                "import {{ shell }} from \"developer\";\n{}\
                 try {{ {call}; }} catch (error) {{ record_result({{ step{n}: error.message }}); }}",
                format!("var note{n} = {n} * {n};\n").repeat(n + 1)
            )
        })
        .collect()
}

fn assert_bounded(results: &[Ran], first_six: impl Fn(&Value) -> bool) {
    assert_eq!(results.len(), 9);
    for (index, script) in results.iter().enumerate() {
        assert!(
            script.returned,
            "script {index} was blocked: {}",
            script.text
        );
        assert_eq!(script.calls.len(), 1, "script {index}: {}", script.text);
        let call = &script.calls[0];
        if index < 6 {
            assert!(first_six(call), "script {index}: {call}");
        } else {
            assert_eq!(call["refused"], "repeated", "script {index}: {call}");
            assert!(script.text.contains("did NOT decline"), "{}", script.text);
        }
    }
}

#[tokio::test]
async fn scripts_that_keep_catching_a_refusal_lose_the_tool_and_not_the_script_tool() {
    let (results, told) = turn(scripts_catching(r#"shell({ command: "cat .env" })"#)).await;
    assert_bounded(&results, |call| call["refused"] == "guard");
    assert!(told.contains("Biorouter refused 'developer__shell'"));
    assert!(told.contains("Scripts cannot call 'developer__shell'"));
}

#[tokio::test]
async fn scripts_that_keep_catching_the_same_failure_lose_the_tool_too() {
    let (results, told) = turn(scripts_catching(
        r#"shell({ command: "echo no such cohort; exit 3" })"#,
    ))
    .await;
    assert_bounded(&results, |call| {
        call["status"] == "error" && call.get("refused").is_none()
    });
    assert!(told.contains("No progress on 'developer__shell'"));
}

#[tokio::test]
async fn a_tool_that_also_answers_the_scripts_is_never_stopped() {
    let scripts = scripts_catching(r#"shell({ command: "echo no such cohort; exit 3" })"#)
        .into_iter()
        .map(|script| format!("{script}\nshell({{ command: \"echo fine\" }});"))
        .collect();
    let (results, _) = turn(scripts).await;
    assert_eq!(results.len(), 9);
    for script in &results {
        assert!(script.returned, "{}", script.text);
        assert_eq!(script.calls.len(), 2, "{}", script.text);
        assert!(script
            .calls
            .iter()
            .all(|call| call.get("refused").is_none()));
    }
}
