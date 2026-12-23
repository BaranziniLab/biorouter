//! What a Code Execution script receives from the tools it calls, and what the
//! model receives from the script, through the real `ExtensionManager`, the real
//! Developer server and the real script engine.
//!
//! A script is a program: it must get a command's whole output, whole numbers
//! must stay whole, and what a script obtained before it stopped must not be
//! lost. A direct call from the model keeps its short preview.

#![cfg(unix)]

biorouter::sandbox_this_test_binary!();

use std::path::{Path, PathBuf};
use std::sync::Arc;

use biorouter::agents::extension::ExtensionConfig;
use biorouter::agents::extension_manager::ExtensionManager;
use biorouter::session::{SessionManager, SessionType};
use rmcp::model::{CallToolRequestParams, CallToolResult, Role};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// The most characters a foreground command may return to a script.
const SHELL_LIMIT: usize = 400_000;

struct Chat {
    manager: Arc<ExtensionManager>,
    session: String,
    work: PathBuf,
    _store: tempfile::TempDir,
    _work: tempfile::TempDir,
}

/// A chat in an empty folder of its own, with Developer and Code Execution on.
async fn chat() -> Chat {
    let store = tempfile::tempdir().unwrap();
    let work_dir = tempfile::tempdir().unwrap();
    let work = work_dir.path().canonicalize().unwrap();
    let sessions = Arc::new(SessionManager::new(store.path().to_path_buf()));
    let session = sessions
        .create_session(work.clone(), "script results".into(), SessionType::User)
        .await
        .unwrap()
        .id;
    let manager = Arc::new(ExtensionManager::new(Arc::new(Mutex::new(None)), sessions));
    manager.set_working_dir(work.clone()).await;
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
            description: "Execute JavaScript code in a sandboxed environment".into(),
            bundled: Some(true),
            available_tools: vec![],
        },
    ] {
        manager.add_extension(config).await.expect("add extension");
    }
    Chat {
        manager,
        session,
        work,
        _store: store,
        _work: work_dir,
    }
}

impl Chat {
    async fn call(&self, name: &str, arguments: Value) -> CallToolResult {
        self.manager
            .dispatch_tool_call(
                &self.session,
                CallToolRequestParams {
                    task: None,
                    meta: None,
                    name: name.to_string().into(),
                    arguments: arguments.as_object().cloned(),
                },
                biorouter::privacy::CallCapability::public_enforced(),
                CancellationToken::new(),
            )
            .await
            .expect("dispatch")
            .result
            .await
            .expect("tool result")
    }

    async fn script(&self, code: &str) -> CallToolResult {
        self.call("code_execution__execute_code", json!({ "code": code }))
            .await
    }

    async fn script_ok(&self, code: &str) -> String {
        let result = self.script(code).await;
        let text = text_of(&result);
        assert_ne!(result.is_error, Some(true), "{text}");
        text
    }

    fn write(&self, name: &str, body: &str) -> String {
        let path = self.work.join(name);
        std::fs::write(&path, body).unwrap();
        path.to_string_lossy().into_owned()
    }
}

fn text_of(result: &CallToolResult) -> String {
    text_for(result, None)
}

/// The text blocks `role` is meant to read, or every one of them.
fn text_for(result: &CallToolResult, role: Option<Role>) -> String {
    result
        .content
        .iter()
        .filter(|content| match (&role, content.audience()) {
            (Some(role), Some(audience)) => audience.contains(role),
            _ => true,
        })
        .filter_map(|content| content.as_text().map(|text| text.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn js(value: impl serde::Serialize) -> String {
    serde_json::to_string(&value).unwrap()
}

fn numbered_lines(count: usize) -> String {
    (1..=count).map(|n| format!("line {n}\n")).collect()
}

fn records(result: &CallToolResult) -> Vec<Value> {
    result
        .meta
        .as_ref()
        .and_then(|meta| meta.get("biorouter/tool-calls"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// CE-2: a 341-line file read by a script and written back used to come out as
/// its last 100 lines under a note written for the model.
#[tokio::test]
async fn a_script_that_reads_a_file_and_writes_it_back_leaves_it_unchanged() {
    let chat = chat().await;
    let body = numbered_lines(341);
    let source = chat.write("calculator.R", &body);
    let copy = chat.work.join("copy.R");
    let text = chat
        .script_ok(&format!(
            r#"import {{ shell, text_editor }} from "developer";
const text = shell({{ command: "cat " + {source} }});
text_editor({{ command: "write", path: {source}, file_text: text }});
text_editor({{ command: "write", path: {copy}, file_text: text }});
record_result({{ lines: text.split("\n").filter(line => line.length > 0).length }});"#,
            source = js(&source),
            copy = js(copy.to_str().unwrap()),
        ))
        .await;
    assert!(text.contains("341"), "{text}");
    for path in [Path::new(&source), copy.as_path()] {
        assert_eq!(std::fs::read_to_string(path).unwrap(), body);
    }
}

/// The model's own call keeps its short preview, and so does what the person sees.
#[tokio::test]
async fn a_direct_shell_call_still_returns_a_preview() {
    let chat = chat().await;
    let source = chat.write("long.txt", &numbered_lines(341));
    let result = chat
        .call(
            "developer__shell",
            json!({ "command": format!("cat {source}") }),
        )
        .await;
    let shown = text_for(&result, Some(Role::Assistant));
    assert!(shown.contains("341 lines"), "{shown}");
    assert!(!shown.contains("line 170\n"), "{shown}");
    assert!(!text_for(&result, Some(Role::User)).contains("line 170\n"));
}

/// Over the limit a script gets a clear failure that says where the output is.
#[tokio::test]
async fn output_over_the_limit_fails_and_names_the_file_that_holds_it() {
    let chat = chat().await;
    let body = numbered_lines(45_000);
    assert!(body.len() > SHELL_LIMIT);
    let source = chat.write("huge.txt", &body);
    let command = json!({ "command": format!("cat {source}") });
    let caught = chat
        .script_ok(&format!(
            r#"import {{ shell }} from "developer";
let said = "nothing was thrown";
try {{ shell({command}); }} catch (error) {{ said = error.message; }}
record_result(said);"#,
        ))
        .await;
    assert!(caught.contains("400000"), "{caught}");
    let saved = saved_output_path(&caught);
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), body, "{caught}");
    std::fs::remove_file(saved).unwrap();
}

/// The path the failure names, between "saved to " and the sentence after it.
fn saved_output_path(said: &str) -> PathBuf {
    let (_, rest) = said
        .split_once("saved to ")
        .unwrap_or_else(|| panic!("no file is named: {said}"));
    let (path, _) = rest.split_once(". ").expect("the path ends a sentence");
    PathBuf::from(path)
}

/// The whole output passes the same credential scan as the preview did.
#[tokio::test]
async fn a_credential_in_whole_output_is_still_withheld() {
    let chat = chat().await;
    let invented = "sk-ant-api03-inventedForThisTestOnly0123456789abcdefghijklmnop";
    let body = format!(
        "{}ANTHROPIC_API_KEY={invented}\n{}",
        numbered_lines(170),
        numbered_lines(171)
    );
    let source = chat.write("notes.txt", &body);
    let text = chat
        .script_ok(&format!(
            r#"import {{ shell }} from "developer";
const text = shell({{ command: "cat " + {} }});
const lines = text.split("\n");
record_result({{ first: lines[0], last: lines[341], middle: lines[170] }});"#,
            js(&source)
        ))
        .await;
    assert!(
        text.contains("line 1\"") && text.contains("line 171"),
        "{text}"
    );
    assert!(text.contains("ANTHROPIC_API_KEY"), "{text}");
    assert!(!text.contains(invented), "{text}");
}

/// CE-6: `insert_line: -1` is the file editor's documented way to append, and a
/// computed line number is a whole number too.
#[tokio::test]
async fn whole_numbers_from_a_script_reach_a_tool_as_whole_numbers() {
    let chat = chat().await;
    let source = chat.write("notes.md", "one\ntwo\nthree\nfour\n");
    chat.script_ok(&format!(
        r#"import {{ text_editor }} from "developer";
const path = {};
text_editor({{ command: "insert", path, insert_line: -1, new_str: "last" }});
text_editor({{ command: "insert", path, insert_line: 4 / 2, new_str: "after two" }});
text_editor({{ command: "insert", path, insert_line: parseInt("0"), new_str: "first" }});
record_result("done");"#,
        js(&source)
    ))
    .await;
    assert_eq!(
        std::fs::read_to_string(&source).unwrap().trim_end(),
        "first\none\ntwo\nafter two\nthree\nfour\nlast"
    );
}

/// SG-5: the person reads why an inner call was refused, in the guard's own
/// words, rather than "details hidden".
#[tokio::test]
async fn a_refused_inner_call_shows_the_guards_own_reason() {
    let chat = chat().await;
    chat.write(".env", "NAME=value\n");
    let result = chat
        .script(
            r#"import { shell } from "developer";
try { shell({ command: "cat .env" }); } catch (error) { record_result(error.message); }"#,
        )
        .await;
    let records = records(&result);
    assert_eq!(records.len(), 1, "{result:?}");
    assert_eq!(records[0]["status"], "error");
    let shown = records[0]["error"].as_str().unwrap();
    assert!(shown.contains("is blocked"), "{shown}");
    assert!(!shown.contains("details hidden"), "{shown}");
    assert_eq!(records[0]["refused"], "guard");
    assert_eq!(records[0]["failure"]["kind"], "permission_denied");
    assert_eq!(records[0]["failure"]["retryable"], false);
}

/// The same admission step also turns down a call that is written wrong. That
/// one must be corrected, so it is not recorded as refused.
#[tokio::test]
async fn a_malformed_inner_call_is_not_recorded_as_refused() {
    let chat = chat().await;
    let result = chat
        .script(
            r#"import { text_editor } from "developer";
try { text_editor({ command: "view" }); } catch (error) { record_result(error.message); }"#,
        )
        .await;
    let records = records(&result);
    assert_eq!(records.len(), 1, "{result:?}");
    assert_eq!(records[0]["status"], "error");
    assert!(records[0].get("refused").is_none(), "{records:?}");
    assert_ne!(records[0]["failure"]["kind"], "permission_denied");
}

/// The editor's refusal of a protected file comes from that admission step too.
#[tokio::test]
async fn an_editor_refusal_of_a_protected_file_is_recorded_as_refused() {
    let chat = chat().await;
    let path = chat.write(".env", "NAME=value\n");
    let result = chat
        .script(&format!(
            r#"import {{ text_editor }} from "developer";
try {{ text_editor({{ command: "view", path: {} }}); }} catch (error) {{ record_result(error.message); }}"#,
            json!(path)
        ))
        .await;
    let records = records(&result);
    assert_eq!(records.len(), 1, "{result:?}");
    assert_eq!(records[0]["refused"], "guard", "{records:?}");
}

/// CE-5: what a script obtained before it stopped comes back with the error.
#[tokio::test]
async fn a_script_that_stops_returns_what_it_had_recorded() {
    let chat = chat().await;
    let result = chat
        .script(
            r#"import { shell } from "developer";
record_result({ job: shell({ command: "echo job-4711" }).trim() });
shell({ command: "echo gone-wrong; exit 3" });"#,
        )
        .await;
    let text = text_of(&result);
    assert_eq!(result.is_error, Some(true), "{text}");
    assert!(text.contains("exited with status 3"), "{text}");
    assert!(
        text.contains("Recorded before the script stopped:") && text.contains("\"job\""),
        "{text}"
    );
    assert!(text.contains("job-4711"), "{text}");
}
