//! What a script that stopped hands back, and what a script's values look like
//! to the tools it calls. The end-to-end half, with the real Developer server,
//! is `tests/script_results.rs`.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// `submit` starts work and answers with a new id each time, until it has
/// answered `accepts` times; `look` is annotated read-only; `big` starts work
/// and answers at length; `leak` answers with a credential.
struct Queue {
    submitted: AtomicUsize,
    accepts: usize,
}

const INVENTED_KEY: &str = "sk-ant-api03-inventedForThisTestOnly0123456789abcdefghijklmnop";

#[async_trait::async_trait]
impl McpClientTrait for Queue {
    async fn list_tools(
        &self,
        _next_cursor: Option<String>,
        _cancel_token: CancellationToken,
    ) -> Result<ListToolsResult, Error> {
        let schema = Arc::new(
            serde_json::json!({"type": "object", "properties": {}})
                .as_object()
                .unwrap()
                .clone(),
        );
        let tool =
            |name: &'static str| McpTool::new(name, "Synthetic queue fixture", Arc::clone(&schema));
        Ok(ListToolsResult {
            tools: vec![
                tool("submit"),
                tool("big"),
                tool("leak"),
                tool("look").annotate(ToolAnnotations::new().read_only(true)),
            ],
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        name: &str,
        _arguments: Option<JsonObject>,
        _meta: McpMeta,
        _cancel_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        let text = match name {
            "submit" => {
                let count = self.submitted.fetch_add(1, Ordering::SeqCst) + 1;
                if count > self.accepts {
                    return Ok(CallToolResult::error(vec![Content::text(
                        "the queue is full",
                    )]));
                }
                format!("accepted as job-{count}")
            }
            "big" => format!("started big-1 {}", "x".repeat(5_000)),
            "leak" => format!("started leak-1 ANTHROPIC_API_KEY={INVENTED_KEY}"),
            _ => "nothing new to see".to_string(),
        };
        Ok(CallToolResult::success(vec![Content::text(text)]))
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        None
    }
}

/// `code` through the real handler, against a queue that accepts `accepts` jobs.
async fn run_against_queue(accepts: usize, code: &str) -> CallToolResult {
    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(crate::session::SessionManager::new_ephemeral(
        dir.path().to_path_buf(),
    ));
    let session = sessions
        .create_session(
            dir.path().to_path_buf(),
            "script failure".into(),
            crate::session::SessionType::User,
        )
        .await
        .unwrap();
    let manager = Arc::new(crate::agents::ExtensionManager::new(
        Arc::new(Mutex::new(None)),
        Arc::clone(&sessions),
    ));
    manager
        .add_client(
            "queue".to_string(),
            crate::agents::extension::ExtensionConfig::Platform {
                name: "queue".into(),
                description: "Queue fixture".into(),
                bundled: Some(true),
                available_tools: Vec::new(),
            },
            Arc::new(Queue {
                submitted: AtomicUsize::new(0),
                accepts,
            }),
            None,
            None,
        )
        .await;
    let client = CodeExecutionClient::new(PlatformExtensionContext {
        extension_manager: Some(Arc::downgrade(&manager)),
        session_manager: sessions,
    })
    .unwrap();
    client
        .handle_execute_code(
            &session.id,
            crate::privacy::CallCapability::for_test_restricted(),
            serde_json::json!({ "code": code }).as_object().cloned(),
            CancellationToken::new(),
        )
        .await
        .unwrap()
}

fn text_of(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|content| content.as_text().map(|text| text.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// CE-5: the id of work already started is the one thing that must not be lost
/// when a later call fails.
#[tokio::test]
async fn an_id_from_a_completed_call_survives_a_later_failure() {
    let result = run_against_queue(
        1,
        r#"import { submit, look } from "queue";
const first = submit({});
look({});
const second = submit({});
record_result({ first, second });"#,
    )
    .await;
    let text = text_of(&result);
    assert_eq!(result.is_error, Some(true), "{text}");
    assert!(text.contains("the queue is full"), "{text}");
    assert!(text.contains("queue__submit once"), "{text}");
    assert!(text.contains("accepted as job-1"), "{text}");
    assert!(
        !text.contains("nothing new to see"),
        "a call that only reads can be made again, so it is not quoted: {text}"
    );
}

/// The last value a script recorded comes back with the error, and the result
/// is still an error.
#[tokio::test]
async fn a_recorded_value_survives_a_throw() {
    let result = run_against_queue(
        5,
        r#"import { submit } from "queue";
record_result({ stale: true });
record_result({ first: submit({}) });
throw new Error("my own mistake");"#,
    )
    .await;
    let text = text_of(&result);
    assert_eq!(result.is_error, Some(true), "{text}");
    assert!(text.contains("my own mistake"), "{text}");
    let recorded = text
        .split_once("Recorded before the script stopped: ")
        .unwrap_or_else(|| panic!("{text}"))
        .1;
    assert!(recorded.starts_with('{'), "{text}");
    assert!(recorded.contains("accepted as job-1"), "{text}");
    assert!(!text.contains("stale"), "{text}");

    let silent = run_against_queue(5, r#"throw new Error("nothing was recorded");"#).await;
    assert!(!text_of(&silent).contains("Recorded before"), "{silent:?}");
}

/// The quotes are short and bounded, however many calls the script made and
/// however long each answer was, and they passed the credential scan.
#[tokio::test]
async fn what_a_failed_script_quotes_is_bounded_and_redacted() {
    let one = run_against_queue(
        5,
        r#"import { big } from "queue"; big({}); throw new Error("stop");"#,
    )
    .await;
    let text = text_of(&one);
    assert!(text.contains("started big-1"), "{text}");
    assert!(text.len() < 1_500, "{} bytes: {text}", text.len());

    let many = run_against_queue(
        100,
        r#"import { big, submit } from "queue";
for (let i = 0; i < 60; i++) { big({}); submit({}); }
throw new Error("stop");"#,
    )
    .await;
    let text = text_of(&many);
    assert!(text.contains("accepted as job-1"), "{text}");
    assert!(text.len() < 6_000, "{} bytes: {text}", text.len());

    let leaked = run_against_queue(
        5,
        r#"import { leak } from "queue"; leak({}); throw new Error("stop");"#,
    )
    .await;
    let text = text_of(&leaked);
    assert!(text.contains("started leak-1"), "{text}");
    assert!(!text.contains(INVENTED_KEY), "{text}");
}

/// Lists one of Biorouter Copilot's tools and answers every call.
struct ListsApps;

#[async_trait::async_trait]
impl McpClientTrait for ListsApps {
    async fn list_tools(
        &self,
        _next_cursor: Option<String>,
        _cancel_token: CancellationToken,
    ) -> Result<ListToolsResult, Error> {
        Ok(ListToolsResult {
            tools: vec![McpTool::new(
                "list_apps",
                "Synthetic desktop fixture",
                Arc::new(JsonObject::new()),
            )],
            next_cursor: None,
            meta: None,
        })
    }

    async fn call_tool(
        &self,
        _name: &str,
        _arguments: Option<JsonObject>,
        _meta: McpMeta,
        _cancel_token: CancellationToken,
    ) -> Result<CallToolResult, Error> {
        Ok(CallToolResult::success(vec![Content::text("no apps")]))
    }

    fn get_info(&self) -> Option<&InitializeResult> {
        None
    }
}

/// The record of a script's one `computercontroller__list_apps` call, which the
/// script catches. `stopped_by_the_person` binds a model and has the person
/// stop Copilot first.
async fn a_caught_copilot_call(
    config: crate::agents::extension::ExtensionConfig,
    stopped_by_the_person: bool,
) -> Value {
    use crate::config::declarative_providers::{DeclarativeProviderConfig, ProviderEngine};
    use crate::providers::{base::Provider, ollama::OllamaProvider};

    let dir = tempfile::tempdir().unwrap();
    let sessions = Arc::new(crate::session::SessionManager::new_ephemeral(
        dir.path().to_path_buf(),
    ));
    let session = sessions
        .create_session(
            dir.path().to_path_buf(),
            "script refusal".into(),
            crate::session::SessionType::User,
        )
        .await
        .unwrap();
    // Built from its description alone. Nothing here sends it a request.
    let model = stopped_by_the_person.then(|| {
        let provider = OllamaProvider::from_custom_config(
            crate::model::ModelConfig::new_or_fail("fixture-model"),
            DeclarativeProviderConfig {
                name: "script-refusal".into(),
                engine: ProviderEngine::Ollama,
                display_name: "Script refusal".into(),
                description: None,
                api_key_env: "NOT_USED".into(),
                base_url: "https://model.example.test".into(),
                models: vec![],
                headers: None,
                timeout_seconds: None,
                supports_streaming: None,
            },
        );
        Arc::new(provider.unwrap()) as Arc<dyn Provider>
    });
    let manager = Arc::new(crate::agents::ExtensionManager::new(
        Arc::new(Mutex::new(model)),
        Arc::clone(&sessions),
    ));
    manager
        .add_client(
            "computercontroller".into(),
            config,
            Arc::new(ListsApps),
            None,
            None,
        )
        .await;
    let _task = manager.computer_use.task_guard();
    if stopped_by_the_person {
        manager.bind_computer_use_task(&session.id).await.unwrap();
        manager.computer_use.revoke();
    }
    let client = CodeExecutionClient::new(PlatformExtensionContext {
        extension_manager: Some(Arc::downgrade(&manager)),
        session_manager: sessions,
    })
    .unwrap();
    let code = r#"import { list_apps } from "computercontroller";
let caught = null;
try { list_apps({}); } catch (error) { caught = error.message; }
record_result({ caught });"#;
    let result = client
        .handle_execute_code(
            &session.id,
            crate::privacy::CallCapability::for_test_restricted(),
            serde_json::json!({ "code": code }).as_object().cloned(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_ne!(result.is_error, Some(true), "{}", text_of(&result));
    let calls = &result.meta.as_ref().expect("the calls are on record").0["biorouter/tool-calls"];
    assert_eq!(calls.as_array().map(Vec::len), Some(1), "{calls}");
    calls[0].clone()
}

/// A call that Biorouter turned away before the tool ran is on record as that,
/// with the reason a person may read, so the loop guard and the model do not
/// take it for a failure of the tool. A fault on the way is on record as one.
#[tokio::test]
async fn a_scripts_record_says_why_a_consent_gated_call_did_not_run() {
    use crate::agents::extension::ExtensionConfig;

    let _serial = crate::security::computer_use::tests::test_serial()
        .lock()
        .await;
    let builtin = || ExtensionConfig::Builtin {
        name: "computercontroller".into(),
        display_name: None,
        description: String::new(),
        timeout: None,
        bundled: None,
        available_tools: Vec::new(),
    };
    let outside = ExtensionConfig::stdio("computercontroller", "unused", "untrusted", 30_u64);
    for (config, stopped, refused, words) in [
        (outside, false, serde_json::json!("guard"), "is reserved"),
        (builtin(), true, serde_json::json!("approval"), "is stopped"),
        (builtin(), false, Value::Null, "details hidden"),
    ] {
        let record = a_caught_copilot_call(config, stopped).await;
        assert_eq!(record["status"], "error", "{record}");
        assert_eq!(record["refused"], refused, "{record}");
        assert!(
            record["error"].as_str().unwrap().contains(words),
            "{record}"
        );
    }
}

/// The arguments a tool receives, as JSON text, for one call `run(argument)`.
fn arguments_sent(argument: &str) -> String {
    let (tx, mut rx) = mpsc::unbounded_channel::<ToolCallRequest>();
    let seen = std::thread::spawn(move || {
        let (_name, arguments, responder) = rx.blocking_recv().expect("the script called the tool");
        let _ = responder.send(Ok("done".to_string()));
        arguments
    });
    let tools = vec![ToolInfo {
        server_name: "fixture".into(),
        tool_name: "run".into(),
        full_name: "fixture__run".into(),
        description: "A tool".into(),
        params: vec![],
        return_type: "string".into(),
        param_docs: BTreeMap::new(),
    }];
    run_js_module(
        &format!(r#"import {{ run }} from "fixture"; run({argument}); record_result("ok");"#),
        &tools,
        tx,
    )
    .unwrap();
    seen.join().unwrap()
}

/// CE-6: JavaScript has one number type. A whole number must reach a tool as
/// JSON writes it, so `-1`, never `-1.0`, or a server with an integer parameter
/// refuses it.
#[test]
fn whole_numbers_are_sent_as_whole_numbers() {
    for (argument, expected) in [
        ("{ n: -1 }", r#"{"n":-1}"#),
        (r#"{ n: parseInt("131") }"#, r#"{"n":131}"#),
        ("{ n: 6 / 2 }", r#"{"n":3}"#),
        ("{ n: -0 }", r#"{"n":0}"#),
        (
            "{ list: [-1, { deep: [4 / 2, 1.5] }] }",
            r#"{"list":[-1,{"deep":[2,1.5]}]}"#,
        ),
        ("{ n: 9007199254740991 / 1 }", r#"{"n":9007199254740991}"#),
        ("{ n: 1.5 }", r#"{"n":1.5}"#),
        ("{ n: 1e21 }", r#"{"n":1e+21}"#),
    ] {
        assert_eq!(arguments_sent(argument), expected, "{argument}");
    }
}

/// The same for the value a script records.
#[test]
fn a_recorded_whole_number_reads_as_one() {
    let (tx, _rx) = mpsc::unbounded_channel();
    let recorded = run_js_module("record_result({ n: -1, half: 0.5, two: 6 / 3 });", &[], tx);
    let recorded: Value = serde_json::from_str(&recorded.unwrap()).unwrap();
    assert_eq!(
        recorded,
        serde_json::json!({"n": -1, "half": 0.5, "two": 2})
    );
}

/// CE-7: the model plans around the limits only if it is told them, and the
/// sentence is built from the limits themselves.
#[tokio::test]
async fn the_execute_code_description_states_its_limits() {
    let dir = tempfile::tempdir().unwrap();
    let client = CodeExecutionClient::new(PlatformExtensionContext {
        extension_manager: None,
        session_manager: Arc::new(crate::session::SessionManager::new_ephemeral(
            dir.path().to_path_buf(),
        )),
    })
    .unwrap();
    let tools = client
        .list_tools(None, CancellationToken::new())
        .await
        .unwrap()
        .tools;
    let description = tools
        .iter()
        .find(|tool| tool.name == "execute_code")
        .and_then(|tool| tool.description.as_deref())
        .unwrap();
    assert!(
        description.contains(&format!("{MAX_JS_TOOL_CALLS} tool calls")),
        "{description}"
    );
    assert!(
        description.contains(&format!(
            "{} MiB of arguments per call",
            MAX_JS_TOOL_ARGUMENT_BYTES / (1024 * 1024)
        )),
        "{description}"
    );
    let waiting = format!(
        "{} s for sleep(seconds) plus wait_for",
        wait::SCRIPT_WAIT_BUDGET_SECS
    );
    assert_eq!(description.matches(&waiting).count(), 1, "{description}");
}

/// CE-2: whole command output reaches a script, and a script that only passes
/// it on is still bounded: its result is saved to a file with a short preview,
/// as any long tool result is.
#[tokio::test]
async fn a_script_that_records_long_output_is_bounded_by_the_saved_output_limit() {
    let long = run_against_queue(1, r#"record_result("row of text\n".repeat(20000));"#).await;
    assert!(text_of(&long).len() > 200_000);
    let dir = tempfile::tempdir().unwrap();
    let bounded = crate::agents::large_response_handler::process_tool_response(
        Ok(long),
        &crate::agents::large_response_handler::LargeResponseContext {
            session_id: "bounded".into(),
            working_dir: dir.path().to_path_buf(),
            tool_name: "code_execution__execute_code".into(),
        },
    )
    .await
    .unwrap();
    assert!(text_of(&bounded).len() < 20_000);
}
