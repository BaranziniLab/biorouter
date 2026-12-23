//! A chat's Settings tools on the daemon's side (agent-settings S5): the host `biorouterd`
//! installs (`routes::settings_tools`), with every card answered through the real routes and
//! the desktop's proof, as the person's click does.
//!
//! What is pinned:
//!
//! * a direct config change writes `config.yaml`, publishes exactly one settings delta, and
//!   `settings__read get` and `/config/read` agree on it;
//! * a change that needs the person parks one proof-backed card in the calling chat, naming
//!   the enabled schedules; allowing it with only the daemon secret changes nothing, and with
//!   the proof applies it; a denied card changes nothing;
//! * an allowed approval-mode change sets the calling chat's mode and not another open chat's;
//! * `/agent/call_tool` refuses both tools, whatever the chat;
//! * `settings__change` dispatched through the chat's extension manager applies a direct change
//!   at once and a card change on the person's proof, and answers with the row item the desktop
//!   draws Undo from, for the person only;
//! * a Claude Code child makes one direct and one card change through the coding-agent bridge
//!   (DESIGN, "Coding-agent bridge"): both are listed to it, both apply, the card needs the
//!   proof, the child never reads the row item, and the transcript keeps it.
//!
//! Its own binary: the user-action digest, the host, the bridge's base address and the pending
//! cards are process-global (`settings_no_user_key.rs` installs no digest). So every test runs
//! on one runtime against one daemon state, as `models_tools.rs` does: the host is installed
//! once, bound to the first state, and a state whose runtime a finished test dropped would
//! leave it holding nothing.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use biorouter::agents::settings_extension::{CHANGE_TOOL, READ_TOOL, TOOL_ROW_ITEM};
use biorouter::agents::{Agent, AgentEvent, ExtensionConfig, SessionConfig};
use biorouter::catalog::CatalogEvents;
use biorouter::config::{BioRouterMode, Config};
use biorouter::conversation::message::{Message, MessageContent};
use biorouter::model::ModelConfig;
use biorouter::pending_user_action::PendingUserActions;
use biorouter::privacy::CallCapability;
use biorouter::providers::base::{MessageStream, Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::coding_agent::{bridge, mirror};
use biorouter::providers::errors::ProviderError;
use biorouter::scheduler::ScheduledJob;
use biorouter::session::session_manager::SessionType;
use biorouter::settings::host::{self, ChangeAsked, SetOutcome};
use biorouter_server::state::AppState;
use futures::StreamExt;
use rmcp::model::{CallToolRequestParams, Tool};
use serde_json::{json, Value};
use serial_test::serial;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const SECRET: &str = "settings-tools-secret";
const USER_KEY: &str = "settings-tools-user-action-key";

fn install_the_desktop_key() {
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(USER_KEY.as_bytes()).into();
    biorouter_server::auth::install_user_action_digest(Some(digest));
    biorouter::pending_user_action::set_user_proof_available(true);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("X-User-Action", USER_KEY.parse().unwrap());
    assert!(
        biorouter_server::auth::is_user_action(&headers),
        "the digest did not take, so every positive arm below would be measuring a refusal"
    );
}

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("a runtime")
});

static STATE: tokio::sync::OnceCell<Arc<AppState>> = tokio::sync::OnceCell::const_new();

fn run<F: std::future::Future<Output = ()>>(test: F) {
    RUNTIME.block_on(test);
}

/// The daemon's state, made once, with the desktop's user-action digest, the Settings host and
/// a published bridge address, as `biorouterd agent` installs them.
async fn daemon() -> Arc<AppState> {
    STATE
        .get_or_init(|| async {
            install_the_desktop_key();
            let state = AppState::new().await.unwrap();
            biorouter_server::routes::settings_tools::install(state.clone(), true);
            // Nothing listens here: the child below reaches the bridge through its router.
            bridge::publish_base_url("http://127.0.0.1:65535");
            state
        })
        .await
        .clone()
}

/// One request through the daemon's routes behind `check_token`, with the person's proof
/// (`proof`) or with the secret alone. The body as text.
async fn http(
    state: &Arc<AppState>,
    method: &str,
    uri: &str,
    body: Value,
    proof: bool,
) -> (StatusCode, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Secret-Key", SECRET)
        .header("content-type", "application/json");
    if proof {
        builder = builder.header("X-User-Action", USER_KEY);
    }
    let request = if body.is_null() {
        builder.body(Body::empty()).unwrap()
    } else {
        builder.body(Body::from(body.to_string())).unwrap()
    };
    let app = biorouter_server::routes::configure(state.clone(), SECRET.into()).layer(
        axum::middleware::from_fn_with_state(
            SECRET.to_string(),
            biorouter_server::auth::check_token,
        ),
    );
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn chat(state: &Arc<AppState>, name: &str) -> String {
    let dir = std::env::temp_dir().join("settings_tools");
    std::fs::create_dir_all(&dir).unwrap();
    state
        .session_manager()
        .create_session(dir, name.to_string(), SessionType::User)
        .await
        .unwrap()
        .id
}

/// `chat`'s agent in Approve mode with the Settings capability on, as a person's chat holds it.
async fn agent_with_settings(state: &Arc<AppState>, chat: &str) -> Arc<Agent> {
    let agent = state.get_agent(chat.to_string()).await.unwrap();
    agent.set_mode(BioRouterMode::Approve);
    agent
        .add_extension(ExtensionConfig::Platform {
            name: "settings".to_string(),
            bundled: None,
            description: "settings".to_string(),
            available_tools: vec![],
        })
        .await
        .unwrap();
    agent
}

/// `settings__change`'s arguments for one `set`.
fn set_arguments(id: &str, value: Value) -> Value {
    json!({"action": "set", "params": {"changes": [{"id": id, "value": value}]}})
}

/// The row item in serialized content blocks: the `settings_row` object a block addressed to
/// the person alone carries, read past the untrusted-data frame when the guardrail wrote one
/// (the desktop takes the frame off before it parses, `getToolResultContent`).
fn settings_row(content: &Value) -> Option<Value> {
    content.as_array()?.iter().find_map(|block| {
        if block["annotations"]["audience"] != json!(["user"]) {
            return None;
        }
        let text = block["text"].as_str()?;
        let start = text.find(&format!("{{\"{TOOL_ROW_ITEM}\""))?;
        let item = serde_json::Deserializer::from_str(text.get(start..)?)
            .into_iter::<Value>()
            .next()?
            .ok()?;
        Some(item[TOOL_ROW_ITEM].clone())
    })
}

async fn set(chat: &str, id: &str, value: Value) -> SetOutcome {
    host::get()
        .expect("the daemon's settings host is installed")
        .set(
            chat,
            &[ChangeAsked {
                id: id.to_string(),
                value,
            }],
            &|_| false,
            None,
        )
        .await
}

/// The one card parked in `chat`: its id and its text, once it is there.
async fn parked_card(chat: &str) -> (String, String) {
    for _ in 0..500 {
        let found = PendingUserActions::global()
            .pending_cards_for_session(chat)
            .iter()
            .find_map(|message| {
                let shown = serde_json::to_value(message).unwrap();
                let data = &shown["content"][0]["data"];
                Some((
                    data["id"].as_str()?.to_string(),
                    data["prompt"].as_str().unwrap_or_default().to_string(),
                ))
            });
        if let Some(found) = found {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no card was parked in {chat}");
}

/// Answer the card `id` in `chat` through `/action-required/tool-confirmation`.
async fn answer(
    state: &Arc<AppState>,
    chat: &str,
    id: &str,
    action: &str,
    proof: bool,
) -> (StatusCode, String) {
    http(
        state,
        "POST",
        "/action-required/tool-confirmation",
        json!({
            "id": id,
            "action": action,
            "principalType": "Tool",
            "sessionId": chat,
        }),
        proof,
    )
    .await
}

fn mode() -> Option<String> {
    Config::global().get_param::<String>("BIOROUTER_MODE").ok()
}

#[test]
#[serial]
fn a_chats_settings_change_applies_directly_or_on_the_persons_card() {
    run(async {
        let state = daemon().await;
        let config = Config::global();

        // One enabled schedule, so the approval-mode card has a count to name.
        let dir = tempfile::tempdir().unwrap();
        let workflow = dir.path().join("probe.yaml");
        std::fs::write(
            &workflow,
            "version: 1.0.0\ntitle: Settings card probe\ndescription: probe\n\
         prompt: Reply with the single word OK.\n",
        )
        .unwrap();
        state
            .scheduler()
            .add_scheduled_job(
                ScheduledJob {
                    id: "settings-tools-probe".to_string(),
                    source: workflow.to_string_lossy().into_owned(),
                    cron: "0 0 0 1 1 *".to_string(),
                    last_run: None,
                    currently_running: false,
                    paused: false,
                    current_session_id: None,
                    process_start_time: None,
                    run_count: 0,
                    max_runs: None,
                    creator_session_id: None,
                    last_error: None,
                    last_attempt: None,
                    owns_source: None,
                    armed_with_private_reach: None,
                    accepted_public_model: None,
                },
                true,
            )
            .await
            .unwrap();

        let calling = chat(&state, "Settings tools, calling chat").await;
        let other = chat(&state, "Settings tools, another open chat").await;
        let calling_agent = state.get_agent(calling.clone()).await.unwrap();
        let other_agent = state.get_agent(other.clone()).await.unwrap();
        calling_agent.set_mode(BioRouterMode::Approve);
        other_agent.set_mode(BioRouterMode::Approve);
        config.set_param("BIOROUTER_MODE", "approve").unwrap();

        // A direct change writes, publishes one delta, and every reader agrees.
        let since = CatalogEvents::global().revision();
        let outcome = set(&calling, "terminal.theme", json!("light")).await;
        assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
        assert_eq!(
            config.get_param::<String>("BIOROUTER_CLI_THEME").unwrap(),
            "light"
        );
        let published: Vec<_> = CatalogEvents::global()
            .since(since)
            .changes
            .into_iter()
            .filter(|change| {
                change
                    .settings
                    .iter()
                    .any(|delta| delta.id == "terminal.theme")
            })
            .collect();
        assert_eq!(published.len(), 1, "one delta per change: {published:?}");
        let entry = biorouter::settings::registry::registry()
            .entry("terminal.theme")
            .unwrap();
        let read = host::get().unwrap().read(&calling, entry, None).await;
        assert_eq!(read, Ok(json!("light")));

        // A loosening parks one card, naming the enabled schedules.
        let change = tokio::spawn({
            let calling = calling.clone();
            async move { set(&calling, "approvals.mode", json!("auto")).await }
        });
        let (card, text) = parked_card(&calling).await;
        assert!(
            PendingUserActions::global().requires_user_proof_in_session(&calling, &card),
            "the card is proof-backed"
        );
        // Every enabled schedule this daemon holds, ours among them (the scheduler may hold one of
        // its own, such as the skill update run).
        let enabled = state
            .scheduler()
            .list_scheduled_jobs()
            .await
            .iter()
            .filter(|job| !job.paused)
            .count();
        assert!(enabled >= 1);
        let named = if enabled == 1 {
            "1 scheduled run ".to_string()
        } else {
            format!("{enabled} scheduled runs")
        };
        assert!(text.contains(&named), "{named}: {text}");
        // The secret alone cannot allow it.
        let (status, body) = answer(&state, &calling, &card, "allow_once", false).await;
        assert_ne!(status, StatusCode::OK, "{body}");
        assert_eq!(mode().as_deref(), Some("approve"));
        // The person's proof does.
        let (status, body) = answer(&state, &calling, &card, "allow_once", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let outcome = change.await.unwrap();
        assert_eq!(outcome.applied.len(), 1, "{}", outcome.text);
        assert_eq!(mode().as_deref(), Some("auto"));
        // The desktop's own reader of the key agrees (`/config/read` serves only the keys it
        // declares plaintext, which the approval mode is and the terminal theme is not).
        let (status, body) = http(
            &state,
            "POST",
            "/config/read",
            json!({"key": "BIOROUTER_MODE", "is_secret": false}),
            false,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("auto"), "{body}");
        // The calling chat follows it; another open chat keeps its own.
        assert_eq!(calling_agent.mode(), BioRouterMode::Auto);
        assert_eq!(other_agent.mode(), BioRouterMode::Approve);

        // A denied card changes nothing.
        config.set_param("BIOROUTER_MODE", "approve").unwrap();
        let change = tokio::spawn({
            let calling = calling.clone();
            async move { set(&calling, "approvals.mode", json!("auto")).await }
        });
        let (card, _) = parked_card(&calling).await;
        let (status, body) = answer(&state, &calling, &card, "deny_once", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let outcome = change.await.unwrap();
        assert!(outcome.applied.is_empty(), "{}", outcome.text);
        assert_eq!(mode().as_deref(), Some("approve"));

        // `/agent/call_tool` reaches neither tool: their cards need a turn.
        calling_agent
            .add_extension(biorouter::agents::ExtensionConfig::Platform {
                name: "settings".to_string(),
                bundled: None,
                description: "settings".to_string(),
                available_tools: vec![],
            })
            .await
            .unwrap();
        for tool in [READ_TOOL, CHANGE_TOOL] {
            let (status, body) = http(
                &state,
                "POST",
                "/agent/call_tool",
                json!({
                    "session_id": calling,
                    "name": tool,
                    "arguments": {"action": "describe"},
                }),
                true,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{tool}: {body}");
            assert!(
                body.contains(biorouter::agents::person_tools::SETTINGS_DIRECT_CALL_REFUSAL),
                "{tool}: {body}"
            );
        }
    });
}

/// One `settings__change` call through `chat`'s extension manager, the door every tool call of
/// the agent loop and the bridge reaches, with no turn around it.
async fn dispatch(agent: Arc<Agent>, chat: String, id: &str, value: Value) -> Value {
    let call = CallToolRequestParams {
        name: CHANGE_TOOL.into(),
        arguments: set_arguments(id, value).as_object().cloned(),
        meta: None,
        task: None,
    };
    let dispatched = agent
        .extension_manager
        .dispatch_tool_call(
            &chat,
            call,
            CallCapability::public_enforced(),
            CancellationToken::new(),
        )
        .await
        .expect("dispatched");
    let result = dispatched.result.await.expect("a tool result");
    serde_json::to_value(&result).unwrap()
}

#[test]
#[serial]
fn a_dispatched_settings_change_applies_and_answers_with_the_row_item() {
    run(async {
        let state = daemon().await;
        let config = Config::global();
        config.set_param("BIOROUTER_MODE", "approve").unwrap();
        config.set_param("BIOROUTER_CLI_THEME", "light").unwrap();
        let chat = chat(&state, "Settings tools, dispatched").await;
        let agent = agent_with_settings(&state, &chat).await;

        // A direct change applies at once and names its change for Undo, to the person only.
        let result = dispatch(agent.clone(), chat.clone(), "terminal.theme", json!("ansi")).await;
        assert_ne!(result["isError"], json!(true), "{result}");
        assert_eq!(
            config.get_param::<String>("BIOROUTER_CLI_THEME").unwrap(),
            "ansi"
        );
        let row = settings_row(&result["content"]).unwrap_or_else(|| panic!("no row: {result}"));
        assert_eq!(row["changes"][0]["id"], json!("terminal.theme"), "{row}");
        assert!(
            row["changes"][0]["changeId"]
                .as_str()
                .is_some_and(|id| id.starts_with('c')),
            "{row}"
        );
        let model_blocks: Vec<&Value> = result["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| block["annotations"]["audience"] != json!(["user"]))
            .collect();
        assert!(
            model_blocks
                .iter()
                .all(|block| !block.to_string().contains(TOOL_ROW_ITEM)),
            "the row item reached a block a model reads: {result}"
        );

        // A loosening waits for the person's card, and applies on the proof.
        let change = tokio::spawn(dispatch(
            agent.clone(),
            chat.clone(),
            "approvals.mode",
            json!("auto"),
        ));
        let (card, text) = parked_card(&chat).await;
        assert!(text.contains("Change Approval mode from"), "{text}");
        assert!(
            PendingUserActions::global().requires_user_proof_in_session(&chat, &card),
            "the card is proof-backed"
        );
        let (status, body) = answer(&state, &chat, &card, "allow_once", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let result = change.await.unwrap();
        assert_ne!(result["isError"], json!(true), "{result}");
        assert_eq!(mode().as_deref(), Some("auto"));
        assert_eq!(agent.mode(), BioRouterMode::Auto);
        let row = settings_row(&result["content"]).unwrap_or_else(|| panic!("no row: {result}"));
        assert_eq!(row["changes"][0]["id"], json!("approvals.mode"), "{row}");

        config.set_param("BIOROUTER_MODE", "approve").unwrap();
        agent.set_mode(BioRouterMode::Approve);
    });
}

/// The two changes the Claude Code child makes, in order: its own call id, the setting, the
/// value. The first needs no card, the second needs the person's.
const CHILD_CHANGES: [(&str, &str, &str); 2] = [
    ("toolu_settings_direct", "terminal.theme", "dark"),
    ("toolu_settings_card", "approvals.mode", "auto"),
];

/// What the child saw over the bridge.
#[derive(Default)]
struct ChildSaw {
    /// The tools `tools/list` gave it.
    listed: Vec<String>,
    /// Each call's JSON-RPC answer, by the child's call id.
    answers: Vec<(String, Value)>,
    /// Whether the bridge kept each call's full result for the transcript.
    kept: Vec<bool>,
}

/// A provider shaped like `claude_code`: it needs the bridge and streams, and, standing in for
/// the child process, it calls back over the bridge's real route before it answers, then mirrors
/// each call into the transcript the way the provider's decoder does.
#[derive(Default)]
struct ClaudeCodeChild {
    turns: AtomicUsize,
    saw: Mutex<ChildSaw>,
}

/// One JSON-RPC request to the bridge's route, as the child's MCP client sends it.
async fn bridge_rpc(nonce: &str, request: Value) -> Value {
    let response = biorouter_server::routes::tool_bridge::routes()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/tool_bridge/{nonce}"))
                .header("content-type", "application/json")
                .body(Body::from(request.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn child_usage() -> ProviderUsage {
    ProviderUsage::new(
        "claude-3-5-sonnet-20241022".into(),
        Usage::new(Some(10), Some(5), Some(15)),
    )
}

#[async_trait::async_trait]
impl Provider for ClaudeCodeChild {
    fn metadata() -> ProviderMetadata
    where
        Self: Sized,
    {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "claude_code"
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("claude-3-5-sonnet-20241022")
    }

    fn uses_tool_bridge(&self) -> bool {
        true
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    async fn complete_with_model(
        &self,
        _model_config: &ModelConfig,
        _system: &str,
        _messages: &[Message],
        _tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        Ok((
            Message::assistant().with_text("Terminal colours"),
            child_usage(),
        ))
    }

    async fn stream(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        if self.turns.fetch_add(1, SeqCst) > 0 {
            let done = Message::assistant().with_text("Done.");
            return Ok(Box::pin(futures::stream::iter(vec![Ok((
                Some(done),
                Some(child_usage()),
                None,
            ))])));
        }
        // Read at construction, as both real providers do: the scope is gone once the stream
        // is polled.
        let url = bridge::active_bridge_url()
            .ok_or_else(|| ProviderError::ExecutionError("no bridge was offered".into()))?;
        let nonce = url.rsplit('/').next().unwrap_or_default().to_string();

        let listed = bridge_rpc(
            &nonce,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        )
        .await;
        let listed = listed["result"]["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        self.saw.lock().unwrap().listed = listed;

        let mut frames = Vec::new();
        for (n, (call_id, id, value)) in CHILD_CHANGES.into_iter().enumerate() {
            let arguments = set_arguments(id, json!(value));
            let answer = bridge_rpc(
                &nonce,
                json!({
                    "jsonrpc": "2.0",
                    "id": n + 2,
                    "method": "tools/call",
                    "params": {
                        "name": CHANGE_TOOL,
                        "arguments": arguments,
                        "_meta": {"claudecode/toolUseId": call_id},
                    },
                }),
            )
            .await;
            let echoed = answer["result"].clone();
            let is_error = echoed["isError"].as_bool().unwrap_or(false);
            let kept = mirror::stored_bridged_result(Some(&url), call_id, &echoed, is_error);
            {
                let mut saw = self.saw.lock().unwrap();
                saw.answers.push((call_id.to_string(), answer));
                saw.kept.push(kept.is_some());
            }
            let response = match kept {
                Some(result) => mirror::response_message_with_result(
                    call_id,
                    result,
                    mirror::Execution::Bridged,
                ),
                None => mirror::response_message(
                    call_id,
                    mirror::content_from_value(&echoed["content"]),
                    is_error,
                    mirror::Execution::Bridged,
                ),
            };
            let request = mirror::request_message(
                call_id,
                &format!("mcp__biorouter__{CHANGE_TOOL}"),
                arguments,
                mirror::Execution::Bridged,
            );
            frames.push(Ok((Some(request), None, None)));
            frames.push(Ok((Some(response), None, None)));
        }
        let done = Message::assistant().with_text("Dark terminal colours, and no more asking.");
        frames.push(Ok((Some(done), Some(child_usage()), None)));
        Ok(Box::pin(futures::stream::iter(frames)))
    }
}

#[test]
#[serial]
fn a_claude_code_child_changes_settings_directly_and_on_the_persons_card() {
    run(async {
        let state = daemon().await;
        let config = Config::global();
        config.set_param("BIOROUTER_MODE", "approve").unwrap();
        config.set_param("BIOROUTER_CLI_THEME", "light").unwrap();
        let chat = chat(&state, "Settings tools, a Claude Code chat").await;
        let agent = agent_with_settings(&state, &chat).await;
        let child = Arc::new(ClaudeCodeChild::default());
        agent
            .update_provider(child.clone() as Arc<dyn Provider>, &chat)
            .await
            .unwrap();

        let turn = tokio::spawn({
            let agent = Arc::clone(&agent);
            let chat = chat.clone();
            async move {
                let mut stream = agent
                    .reply(
                        Message::user().with_text("Dark terminal colours, and stop asking me."),
                        SessionConfig {
                            id: chat,
                            schedule_id: None,
                            max_turns: Some(3),
                            max_tool_calls: None,
                            budget: None,
                            retry_config: None,
                            reasoning_effort: None,
                        },
                        Some(CancellationToken::new()),
                    )
                    .await
                    .expect("the turn starts");
                let mut messages = Vec::new();
                while let Some(event) = stream.next().await {
                    if let AgentEvent::Message(message) = event.expect("the turn runs") {
                        messages.push(message);
                    }
                }
                messages
            }
        });

        // The direct change needed no card; the loosening parks the person's card.
        let (card, text) = parked_card(&chat).await;
        assert!(text.contains("Change Approval mode from"), "{text}");
        assert!(
            PendingUserActions::global().requires_user_proof_in_session(&chat, &card),
            "the card is proof-backed"
        );
        assert_eq!(
            config.get_param::<String>("BIOROUTER_CLI_THEME").unwrap(),
            "dark",
            "the direct change applied before the card was answered"
        );
        let (status, body) = answer(&state, &chat, &card, "allow_once", false).await;
        assert_ne!(status, StatusCode::OK, "{body}");
        assert_eq!(mode().as_deref(), Some("approve"));
        let (status, body) = answer(&state, &chat, &card, "allow_once", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        let messages = tokio::time::timeout(Duration::from_secs(120), turn)
            .await
            .expect("the turn ends")
            .unwrap();
        assert_eq!(mode().as_deref(), Some("auto"));
        assert_eq!(agent.mode(), BioRouterMode::Auto);

        let saw = std::mem::take(&mut *child.saw.lock().unwrap());
        for tool in [READ_TOOL, CHANGE_TOOL] {
            assert!(
                saw.listed.iter().any(|listed| listed == tool),
                "{tool} was not listed to the child: {:?}",
                saw.listed
            );
        }
        assert_eq!(saw.answers.len(), CHILD_CHANGES.len());
        for (call_id, answer) in &saw.answers {
            assert_ne!(
                answer["result"]["isError"],
                json!(true),
                "{call_id}: {answer}"
            );
            assert!(
                !answer.to_string().contains(TOOL_ROW_ITEM),
                "the child read the person's row item: {answer}"
            );
        }
        assert_eq!(saw.kept, vec![true, true], "the bridge kept both results");

        // The transcript keeps each change's row item, for the person.
        for (call_id, id, _) in CHILD_CHANGES {
            let stored = messages
                .iter()
                .flat_map(|message| message.content.iter())
                .find_map(|content| match content {
                    MessageContent::ToolResponse(response) if response.id == call_id => {
                        response.tool_result.as_ref().ok().cloned()
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{call_id} is not in the transcript"));
            let content = serde_json::to_value(&stored.content).unwrap();
            let row = settings_row(&content)
                .unwrap_or_else(|| panic!("{call_id} kept no row item: {content}"));
            assert_eq!(row["changes"][0]["id"], json!(id), "{row}");
        }

        config.set_param("BIOROUTER_MODE", "approve").unwrap();
        agent.set_mode(BioRouterMode::Approve);
    });
}
