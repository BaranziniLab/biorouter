#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::path::Path;
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

const TOOL: &str = "fixture__lookup";
const DESCRIPTION: &str = "Look up a fixture record.";
const SECOND_SENTENCE: &str = "This sentence belongs only in the full description.";
const NONCE: &str = "synthetic-test-door-nonce";
const ROUTE: &str = "/tool_bridge/synthetic-test-door-nonce";
const RESULT_TEXT: &str = "Fixture record found.";
const REFUSAL_TEXT: &str = "The fixture tool refused the request.";
const OUTSIDE_SHELL: &str = "biorouter tool works only inside a Biorouter chat's shell.";
const DOOR_ENDED: &str =
    "This command's chat tool call ended, so biorouter tool can't reach its tools any more.";

#[derive(Clone, Copy)]
enum Reply {
    Success,
    Refusal,
    Closed,
}

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {"query": {"type": "string"}},
        "required": ["query"]
    })
}

fn call_result() -> Value {
    json!({
        "content": [
            {"type": "text", "text": RESULT_TEXT},
            {"type": "text", "text": "Second text block."}
        ],
        "structuredContent": {"count": 1},
        "isError": false
    })
}

fn rpc_reply(request: &Value, reply: Reply) -> Value {
    let id = &request["id"];
    if matches!(reply, Reply::Closed) {
        // The real bridge's wording is deliberately independent of the CLI notice.
        return json!({
            "jsonrpc": "2.0", "id": id,
            "error": {"code": -32001, "message": "Synthetic stale grant"}
        });
    }

    let result = match request["method"].as_str() {
        Some("tools/list") => json!({
            "tools": [{
                "name": TOOL,
                "description": format!("{DESCRIPTION} {SECOND_SENTENCE}"),
                "inputSchema": schema()
            }]
        }),
        Some("tools/call") if matches!(reply, Reply::Refusal) => json!({
            "content": [{"type": "text", "text": REFUSAL_TEXT}],
            "isError": true
        }),
        Some("tools/call") => call_result(),
        method => {
            return json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": format!("Unexpected method: {method:?}")}
            });
        }
    };
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

struct Door {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    server: tokio::task::JoinHandle<()>,
}

impl Door {
    async fn start(reply: Reply) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}{ROUTE}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let router = axum::Router::new().route(
            ROUTE,
            axum::routing::post(move |axum::Json(request): axum::Json<Value>| {
                let captured = Arc::clone(&captured);
                async move {
                    let response = rpc_reply(&request, reply);
                    captured.lock().unwrap().push(request);
                    axum::Json(response)
                }
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self {
            url,
            requests,
            server,
        }
    }

    fn assert_request(&self, method: &str) -> Value {
        let requests = self.requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "{requests:?}");
        let request = &requests[0];
        assert_eq!(request["jsonrpc"], "2.0");
        assert!(!request["id"].is_null(), "{request:?}");
        assert_eq!(request["method"], method);
        request.clone()
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn run_tool(root: &Path, door: Option<&str>, args: &[&str], stdin: Option<&str>) -> Output {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_biorouter"));
    command
        .arg("tool")
        .args(args)
        .env_clear()
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env("BIOROUTER_PATH_ROOT", root)
        .env("BIOROUTER_TERMINAL", "1")
        .env("DO_NOT_TRACK", "1")
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("APPDATA", root.join("AppData/Roaming"))
        .env("LOCALAPPDATA", root.join("AppData/Local"))
        .env("XDG_CONFIG_HOME", root.join(".config"))
        .env("XDG_DATA_HOME", root.join(".local/share"))
        .env("XDG_STATE_HOME", root.join(".local/state"))
        .current_dir(root)
        .kill_on_drop(true)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in ["PATH", "SystemRoot", "WINDIR", "TMP", "TEMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    if let Some(url) = door {
        command.env("BIOROUTER_TOOL_DOOR", url);
    }

    let mut child = command.spawn().unwrap();
    let output = tokio::time::timeout(Duration::from_secs(20), async move {
        if let Some(input) = stdin {
            let mut writer = child.stdin.take().unwrap();
            // The baseline CLI may exit before reading this small fixture.
            if let Err(error) = writer.write_all(input.as_bytes()).await {
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            }
        }
        child.wait_with_output().await.unwrap()
    })
    .await
    .expect("tool command finishes against the loopback fixture");
    for stream in [&output.stdout, &output.stderr] {
        assert!(
            !String::from_utf8_lossy(stream).contains(NONCE),
            "door URL leaked"
        );
    }
    output
}

fn assert_exit(output: &Output, expected: i32) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn list_prints_names_and_first_sentences() {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Success).await;
    let output = run_tool(scratch.path(), Some(&door.url), &["list"], None).await;
    assert_exit(&output, 0);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(TOOL), "{stdout}");
    assert!(stdout.contains(DESCRIPTION), "{stdout}");
    assert!(!stdout.contains(SECOND_SENTENCE), "{stdout}");
    door.assert_request("tools/list");
}

#[tokio::test]
async fn show_prints_the_named_tools_input_schema() {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Success).await;
    let output = run_tool(scratch.path(), Some(&door.url), &["show", TOOL], None).await;
    assert_exit(&output, 0);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("\"properties\""), "{stdout}");
    assert!(stdout.contains("\"query\""), "{stdout}");
    assert!(stdout.contains("\"string\""), "{stdout}");
    assert!(stdout.contains("\"required\""), "{stdout}");
    door.assert_request("tools/list");
}

enum ArgumentSource {
    Inline,
    File,
    Stdin,
}

async fn assert_call_passes_arguments_and_prints_text(source: ArgumentSource) {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Success).await;
    let input = r#"{"query":"fixture request"}"#;
    let mut args = vec!["call", TOOL];
    let file = scratch.path().join("tool arguments.json");
    match &source {
        ArgumentSource::Inline => args.extend(["--args", input]),
        ArgumentSource::File => {
            std::fs::write(&file, input).unwrap();
            args.extend(["--args-file", file.to_str().unwrap()]);
        }
        ArgumentSource::Stdin => {}
    }
    let output = run_tool(
        scratch.path(),
        Some(&door.url),
        &args,
        matches!(source, ArgumentSource::Stdin).then_some(input),
    )
    .await;
    assert_exit(&output, 0);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(RESULT_TEXT), "{stdout}");
    assert!(stdout.contains("Second text block."), "{stdout}");
    let request = door.assert_request("tools/call");
    assert_eq!(request["params"]["name"], TOOL);
    assert_eq!(
        request["params"]["arguments"],
        json!({"query": "fixture request"})
    );
}

#[tokio::test]
async fn call_accepts_inline_json() {
    assert_call_passes_arguments_and_prints_text(ArgumentSource::Inline).await;
}

#[tokio::test]
async fn call_accepts_an_argument_file() {
    assert_call_passes_arguments_and_prints_text(ArgumentSource::File).await;
}

#[tokio::test]
async fn call_accepts_json_on_stdin() {
    assert_call_passes_arguments_and_prints_text(ArgumentSource::Stdin).await;
}

#[tokio::test]
async fn call_without_input_sends_an_empty_object() {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Success).await;
    let output = run_tool(scratch.path(), Some(&door.url), &["call", TOOL], None).await;
    assert_exit(&output, 0);
    let request = door.assert_request("tools/call");
    assert_eq!(request["params"]["arguments"], json!({}));
}

#[tokio::test]
async fn tool_call_leaves_project_history_untouched() {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let projects = data.join("projects.json");
    let original = r#"{"projects":{}}"#;
    std::fs::write(&projects, original).unwrap();

    let door = Door::start(Reply::Success).await;
    let output = run_tool(scratch.path(), Some(&door.url), &["call", TOOL], None).await;
    assert_exit(&output, 0);
    door.assert_request("tools/call");
    assert_eq!(std::fs::read_to_string(&projects).unwrap(), original);
}

#[tokio::test]
async fn call_rejects_non_object_arguments_before_contacting_the_door() {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Success).await;
    let output = run_tool(
        scratch.path(),
        Some(&door.url),
        &["call", TOOL, "--args", "[]"],
        None,
    )
    .await;
    assert_exit(&output, 1);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Tool arguments must be a JSON object.")
    );
    assert!(door.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn call_json_prints_the_raw_rpc_result() {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Success).await;
    let output = run_tool(
        scratch.path(),
        Some(&door.url),
        &[
            "call",
            TOOL,
            "--args",
            r#"{"query":"fixture request"}"#,
            "--json",
        ],
        None,
    )
    .await;
    assert_exit(&output, 0);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        call_result()
    );
    door.assert_request("tools/call");
}

#[tokio::test]
async fn tool_refusal_is_exit_one_with_its_text_on_stderr() {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Refusal).await;
    let output = run_tool(
        scratch.path(),
        Some(&door.url),
        &["call", TOOL, "--args", r#"{"query":"fixture request"}"#],
        None,
    )
    .await;
    assert_exit(&output, 1);
    assert!(String::from_utf8_lossy(&output.stderr).contains(REFUSAL_TEXT));
    assert!(!String::from_utf8_lossy(&output.stdout).contains(REFUSAL_TEXT));
    door.assert_request("tools/call");
}

#[tokio::test]
async fn absent_door_is_exit_two_with_guidance() {
    let scratch = tempfile::tempdir().unwrap();
    let output = run_tool(scratch.path(), None, &["list"], None).await;
    assert_exit(&output, 2);
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim(),
        OUTSIDE_SHELL
    );
    assert!(output.stdout.is_empty());
}

#[tokio::test]
async fn non_loopback_door_never_sends_a_request() {
    let scratch = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    // An unspecified address can reach the local listener on some platforms.
    // Using it keeps even a broken client from contacting an external host.
    let url = format!("http://0.0.0.0:{port}{ROUTE}");
    let output = run_tool(scratch.path(), Some(&url), &["list"], None).await;
    assert_exit(&output, 2);
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn closed_door_is_exit_two_based_on_the_rpc_code() {
    let scratch = tempfile::tempdir().unwrap();
    let door = Door::start(Reply::Closed).await;
    let output = run_tool(scratch.path(), Some(&door.url), &["list"], None).await;
    assert_exit(&output, 2);
    assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), DOOR_ENDED);
    assert!(output.stdout.is_empty());
    door.assert_request("tools/list");
}
