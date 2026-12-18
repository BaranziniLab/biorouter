//! The real `biorouter` binary, run the way a script runs it: stdin, stdout and
//! stderr all pipes, against a throwaway `BIOROUTER_PATH_ROOT` (QA-D F5a / F9,
//! QA-F F9).
//!
//! The unit tests beside each command pin the decisions; this pins what only a
//! separate process can show — the exit status `main` maps the refusal to, that
//! the sentence (and not cliclack's `Error: not connected`) reaches stderr, and
//! that the files on disk are untouched afterwards.
//!
//! ⚠ Every child gets its own `HOME`, `XDG_CONFIG_HOME` and
//! `BIOROUTER_PATH_ROOT`, so nothing here can reach the developer's real
//! configuration or session store, whatever the parent process was started with.

// Each `tests/*.rs` is its own crate, so the lib's `#[cfg(test)] mod
// test_sandbox;` is not compiled into this binary. Declare its own copy, so
// anything here that reaches a process-global cell resolves under a throwaway
// root rather than the developer's real config and session store. The children
// this file spawns pass their own `BIOROUTER_PATH_ROOT`, which still wins.
#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use biorouter::conversation::message::Message;
use biorouter::session::session_manager::SessionType;
use biorouter::session::SessionManager;

struct Sandbox {
    _dir: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::TempDir::new().unwrap();
        let home = dir.path().join("home");
        let root = dir.path().join("root");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        Self {
            _dir: dir,
            home,
            root,
        }
    }

    fn config_yaml(&self) -> PathBuf {
        self.root.join("config").join("config.yaml")
    }

    /// Run `biorouter <args>` with every stream a pipe, `stdin` written and
    /// closed — `echo … | biorouter …`.
    fn run(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_biorouter"))
            .args(args)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("BIOROUTER_PATH_ROOT", &self.root)
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env_remove("BIOROUTER_PROVIDER")
            .env_remove("BIOROUTER_MODEL")
            .env_remove("BIOROUTER_SERVER__SECRET_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn the biorouter binary");
        // Best effort: a command that refuses before reading may already have
        // exited and closed its end, and that is exactly the case under test.
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        child.wait_with_output().unwrap()
    }

    /// Run `biorouter <args>` with standard output a pipe whose reader has already gone, as
    /// it is once `head` has read what it wanted. Every write the command makes to it fails
    /// with a broken pipe, whatever the timing.
    fn run_into_closed_stdout(&self, args: &[&str]) -> Output {
        let (reader, writer) = std::io::pipe().expect("a pipe");
        drop(reader);
        Command::new(env!("CARGO_BIN_EXE_biorouter"))
            .args(args)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("BIOROUTER_PATH_ROOT", &self.root)
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env_remove("BIOROUTER_PROVIDER")
            .env_remove("BIOROUTER_MODEL")
            .env_remove("BIOROUTER_SERVER__SECRET_KEY")
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn the biorouter binary")
            .wait_with_output()
            .unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

enum OutputScenario {
    PrivacyControl,
    TextOnly,
    AlwaysRead,
    WriteAfterGate { path: PathBuf },
    AuthFailure,
    Says(&'static str),
}

struct OutputFixture {
    calls: AtomicUsize,
    external_file: PathBuf,
    scenario: OutputScenario,
    requests: Mutex<Vec<serde_json::Value>>,
}

async fn output_fixture_completion(
    axum::extract::State(fixture): axum::extract::State<Arc<OutputFixture>>,
    axum::Json(request): axum::Json<serde_json::Value>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let call_index = fixture.calls.fetch_add(1, Ordering::SeqCst);
    if matches!(&fixture.scenario, OutputScenario::PrivacyControl) || call_index < 3 {
        fixture.requests.lock().unwrap().push(request.clone());
    }
    if matches!(&fixture.scenario, OutputScenario::AuthFailure) {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({
                "error":{"message":"synthetic credential rejection","type":"authentication_error"}
            })),
        )
            .into_response();
    }
    let completion_id = format!("cli-output-fixture-{call_index}");
    let editor_advertised = request["tools"].as_array().is_some_and(|tools| {
        tools
            .iter()
            .any(|tool| tool["function"]["name"] == "developer__text_editor")
    });
    let tool_completed = request["messages"]
        .as_array()
        .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
    let message = match &fixture.scenario {
        OutputScenario::PrivacyControl => {
            if editor_advertised && !tool_completed {
                serde_json::json!({"role":"assistant", "content":null, "tool_calls":[{
                    "id":"cli-output-read", "type":"function", "function":{
                        "name":"developer__text_editor",
                        "arguments":serde_json::json!({"command":"view", "path":fixture.external_file}).to_string()
                    }
                }]})
            } else {
                serde_json::json!({"role":"assistant", "content":"CLI_OUTPUT_CONTROL"})
            }
        }
        OutputScenario::AlwaysRead if editor_advertised && call_index < 4 => {
            serde_json::json!({"role":"assistant", "content":null, "tool_calls":[{
                "id":format!("cli-output-read-{call_index}"), "type":"function", "function":{
                    "name":"developer__text_editor",
                    "arguments":serde_json::json!({"command":"view", "path":fixture.external_file}).to_string()
                }
            }]})
        }
        OutputScenario::WriteAfterGate { path } if call_index == 1 && editor_advertised => {
            serde_json::json!({"role":"assistant", "content":null, "tool_calls":[{
                "id":"cli-output-write", "type":"function", "function":{
                    "name":"developer__text_editor",
                    "arguments":serde_json::json!({"command":"write", "path":path,"file_text":"42\n"}).to_string()
                }
            }]})
        }
        OutputScenario::Says(words) => {
            serde_json::json!({"role":"assistant", "content":words})
        }
        _ => serde_json::json!({"role":"assistant", "content":"CLI_OUTPUT_CONTROL"}),
    };
    let reason = if message["tool_calls"].is_array() {
        "tool_calls"
    } else {
        "stop"
    };
    if request["stream"] == true {
        let mut delta = message.clone();
        if let Some(calls) = delta["tool_calls"].as_array_mut() {
            calls[0]["index"] = serde_json::json!(0);
        }
        let chunk = serde_json::json!({
            "id":completion_id, "object":"chat.completion.chunk",
            "created":1, "model":"cli-output-fixture:local",
            "choices":[{"index":0,"delta":delta,"finish_reason":null}]
        });
        let end = serde_json::json!({
            "id":completion_id, "object":"chat.completion.chunk",
            "created":1, "model":"cli-output-fixture:local",
            "choices":[{"index":0,"delta":{},"finish_reason":reason}]
        });
        (
            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
            format!("data: {chunk}\n\ndata: {end}\n\ndata: [DONE]\n\n"),
        )
            .into_response()
    } else {
        axum::Json(serde_json::json!({
            "id":completion_id, "object":"chat.completion",
            "created":1, "model":"cli-output-fixture:local",
            "choices":[{"index":0,"message":message,"finish_reason":reason}]
        }))
        .into_response()
    }
}

fn output_fixture_router(fixture: Arc<OutputFixture>) -> axum::Router {
    use axum::routing::{get, post};
    axum::Router::new()
        .route(
            "/api/show",
            post(|| async {
                axum::Json(serde_json::json!({
                    "capabilities":["completion","tools"],
                    "model_info":{"general.architecture":"llama","llama.context_length":1048576},
                    "parameters":"num_ctx 1048576"
                }))
            }),
        )
        .route(
            "/api/version",
            get(|| async { axum::Json(serde_json::json!({"version":"0.12.0"})) }),
        )
        .route(
            "/api/tags",
            get(|| async {
                axum::Json(serde_json::json!({"models":[{"name":"cli-output-fixture:local"}]}))
            }),
        )
        .route(
            "/api/chat",
            post(|| async { (axum::http::StatusCode::NOT_FOUND, "404 page not found") }),
        )
        .route("/v1/chat/completions", post(output_fixture_completion))
        .with_state(fixture)
}

#[derive(Clone, Copy, Debug)]
enum OutputInput {
    Text,
    ParameterizedWorkflow,
}

async fn run_output_format(
    sandbox: &Sandbox,
    endpoint: &str,
    format: &str,
    input: OutputInput,
) -> Output {
    run_output_format_with_args(sandbox, endpoint, format, input, &[]).await
}

async fn run_output_format_with_args(
    sandbox: &Sandbox,
    endpoint: &str,
    format: &str,
    input: OutputInput,
    extra_args: &[&str],
) -> Output {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_biorouter"));
    command
        .args(["run", "--output-format", format])
        .args(extra_args);
    match input {
        OutputInput::Text => {
            command.args(["--text", "Output fixture control"]);
        }
        OutputInput::ParameterizedWorkflow => {
            let workflow = sandbox.home.join("output-control.yaml");
            std::fs::write(
                &workflow,
                r#"version: 1.0.0
title: CLI parameter output control
description: Synthetic workflow output and folder authorization control
parameters:
  - key: control
    input_type: string
    requirement: required
    description: Synthetic parameter value
extensions:
  - type: builtin
    name: developer
    display_name: Developer
    timeout: 60
    bundled: true
    description: Synthetic file authorization control
prompt: "Output fixture {{ control }}"
"#,
            )
            .unwrap();
            command
                .arg("--workflow")
                .arg(workflow)
                .args(["--params", "control=PARAMETER_OUTPUT_CONTROL"]);
        }
    }
    command
        .env_clear()
        .env("HOME", &sandbox.home)
        .env("USERPROFILE", &sandbox.home)
        .env("APPDATA", sandbox.home.join("AppData/Roaming"))
        .env("LOCALAPPDATA", sandbox.home.join("AppData/Local"))
        .env("XDG_CONFIG_HOME", sandbox.home.join(".config"))
        .env("XDG_DATA_HOME", sandbox.home.join(".local/share"))
        .env("XDG_STATE_HOME", sandbox.home.join(".local/state"))
        .env("BIOROUTER_PATH_ROOT", &sandbox.root)
        .env("BIOROUTER_DISABLE_KEYRING", "true")
        .env("BIOROUTER_CLASSIC", "1")
        .env("OLLAMA_HOST", endpoint)
        .env("OLLAMA_NUM_CTX", "1048576")
        .env("TOKIO_WORKER_THREADS", "2")
        .env("DO_NOT_TRACK", "1")
        .current_dir(&sandbox.home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in ["PATH", "SystemRoot", "WINDIR", "TMP", "TEMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    tokio::time::timeout(std::time::Duration::from_secs(60), command.output())
        .await
        .expect("the isolated CLI must finish within 60 seconds")
        .expect("run the isolated CLI")
}

fn assert_output_format(output: &Output, format: &str) {
    let stdout = text(&output.stdout);
    assert!(
        output.status.success(),
        "{format}: {stdout}\n{}",
        text(&output.stderr)
    );
    assert!(stdout.contains("CLI_OUTPUT_CONTROL"), "{format}: {stdout}");
    assert!(stdout.contains("permission_denied"), "{format}: {stdout}");
    assert!(
        !stdout.contains("refused by the user") && !stdout.contains("The user declined"),
        "unattended refusal must not invent a human decision: {format}: {stdout}"
    );
    assert!(
        stdout.contains("authorization_required"),
        "missing actual refusal for {format}: {stdout}"
    );
    assert!(
        !stdout.contains("UNAPPROVED_CONTENT_MUST_NOT_APPEAR"),
        "{format}: {stdout}"
    );
    match format {
        "json" => {
            let document: serde_json::Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|error| {
                    panic!("entire stdout must be one JSON object: {error}\n{stdout}")
                });
            assert_eq!(document["metadata"]["status"], "completed");
            assert!(document["messages"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|message| message["content"].as_array().unwrap())
                .any(
                    |content| content["toolResult"]["error_data"]["data"]["code"]
                        == "authorization_required"
                ));
        }
        "stream-json" => {
            let events: Vec<serde_json::Value> = stdout
                .lines()
                .map(|line| {
                    serde_json::from_str(line).unwrap_or_else(|error| {
                        panic!("every stdout line must be JSON: {error}\n{stdout}")
                    })
                })
                .collect();
            assert_eq!(events.last().unwrap()["type"], "complete");
        }
        "text" => {
            for expected in [
                "starting chat",
                "provider",
                "ollama",
                "model",
                "cli-output-fixture:local",
                "session",
                "privacy",
                "(at start)",
                "workdir",
            ] {
                assert!(
                    stdout.contains(expected),
                    "missing human banner {expected}: {stdout}"
                );
            }
        }
        _ => unreachable!(),
    }
}

/// A question in an answer is numbered for a person. A program reads what the model wrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_is_numbered_for_a_person_and_untouched_for_a_program() {
    const ANSWER: &str = "CLI_OUTPUT_CONTROL\n<a2ui>\nroot = Question(\"Which patients next?\", [\"Stage II\", \"Stage III\"])\n</a2ui>";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let fixture = Arc::new(OutputFixture {
        calls: AtomicUsize::new(0),
        external_file: PathBuf::new(),
        scenario: OutputScenario::Says(ANSWER),
        requests: Mutex::new(Vec::new()),
    });
    let router = output_fixture_router(fixture);
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    for format in ["json", "stream-json", "text"] {
        let sandbox = Sandbox::new();
        let config = "BIOROUTER_PROVIDER: ollama\nBIOROUTER_MODEL: cli-output-fixture:local\n";
        std::fs::write(sandbox.config_yaml(), config).unwrap();
        let output = run_output_format(&sandbox, &endpoint, format, OutputInput::Text).await;
        let stdout = text(&output.stdout);
        assert!(output.status.success(), "{format}: {stdout}");
        assert_eq!(
            stdout.contains("2. Stage III"),
            format == "text",
            "{stdout}"
        );
        if format != "text" {
            let written = serde_json::to_string(ANSWER).unwrap();
            assert!(
                stdout.contains(written.trim_matches('"')),
                "{format}: {stdout}"
            );
        }
        assert_eq!(stdout.contains("<a2ui>"), format != "text", "{stdout}");
    }
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_output_formats_keep_machine_stdout_parseable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let external = tempfile::TempDir::new().unwrap();
    let external_file = external.path().join("read-denied.txt");
    std::fs::write(&external_file, "UNAPPROVED_CONTENT_MUST_NOT_APPEAR\n").unwrap();
    let fixture = Arc::new(OutputFixture {
        calls: AtomicUsize::new(0),
        external_file,
        scenario: OutputScenario::PrivacyControl,
        requests: Mutex::new(Vec::new()),
    });
    let shutdown = tokio_util::sync::CancellationToken::new();
    let stop = shutdown.clone();
    let router = output_fixture_router(fixture.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap();
    });

    for input in [OutputInput::Text, OutputInput::ParameterizedWorkflow] {
        for format in ["json", "stream-json", "text"] {
            let sandbox = Sandbox::new();
            std::fs::write(
                sandbox.config_yaml(),
                "BIOROUTER_PROVIDER: ollama\nBIOROUTER_MODEL: cli-output-fixture:local\ncomputer_use_capabilities_version: 2\nextensions:\n  code_execution:\n    enabled: false\n    type: platform\n    name: code_execution\n    description: Disabled for direct file-access fixture\n    bundled: true\n    available_tools: []\n",
            )
            .unwrap();
            let before = fixture.calls.load(Ordering::SeqCst);
            let output = run_output_format(&sandbox, &endpoint, format, input).await;
            assert!(
                fixture.calls.load(Ordering::SeqCst) > before,
                "no actual fixture completion for {input:?} {format}"
            );
            assert_output_format(&output, format);
            if matches!(input, OutputInput::ParameterizedWorkflow) {
                let stderr = text(&output.stderr);
                assert!(stderr.contains("Parameters used to load this workflow:"));
                assert!(stderr.contains("control: PARAMETER_OUTPUT_CONTROL"));
            }
        }
    }
    assert_eq!(
        std::fs::read_to_string(&fixture.external_file).unwrap(),
        "UNAPPROVED_CONTENT_MUST_NOT_APPEAR\n"
    );
    shutdown.cancel();
    server.await.unwrap();
}

async fn run_finalizer_fixture(
    sandbox: &Sandbox,
    format: &str,
    scenario: OutputScenario,
    extra_args: &[&str],
) -> (Output, Arc<OutputFixture>) {
    std::fs::write(
        sandbox.config_yaml(),
        "BIOROUTER_PROVIDER: ollama\nBIOROUTER_MODEL: cli-output-fixture:local\ncomputer_use_capabilities_version: 2\nBIOROUTER_DONE_GATE_MAX_ITERATIONS: 1\nextensions:\n  code_execution:\n    enabled: false\n    type: platform\n    name: code_execution\n    description: Disabled for direct file-access fixture\n    bundled: true\n    available_tools: []\n",
    )
    .unwrap();
    let external_file = sandbox.home.join("control-input.txt");
    std::fs::write(&external_file, "CAP_READ_CONTROL\n").unwrap();
    let fixture = Arc::new(OutputFixture {
        calls: AtomicUsize::new(0),
        external_file,
        scenario,
        requests: Mutex::new(Vec::new()),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let shutdown = tokio_util::sync::CancellationToken::new();
    let stop = shutdown.clone();
    let router = output_fixture_router(fixture.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap();
    });
    let output =
        run_output_format_with_args(sandbox, &endpoint, format, OutputInput::Text, extra_args)
            .await;
    shutdown.cancel();
    server.await.unwrap();
    (output, fixture)
}

fn finalizer_report(output: &Output, format: &str, expected_exit: i32) -> serde_json::Value {
    let stdout = text(&output.stdout);
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "{format}: {stdout}\n{}",
        text(&output.stderr)
    );
    match format {
        "json" => {
            let document: serde_json::Value = serde_json::from_slice(&output.stdout)
                .unwrap_or_else(|error| {
                    panic!("entire stdout must be one JSON object: {error}\n{stdout}")
                });
            assert!(document.is_object(), "{format}: {stdout}");
            assert!(document["messages"].is_array(), "{format}: {stdout}");
            assert_eq!(
                document["metadata"]["status"],
                if expected_exit == 75 {
                    "failed"
                } else {
                    "completed"
                }
            );
            if expected_exit == 75 {
                assert_eq!(document["metadata"]["error"], "provider_failure");
            }
            document["metadata"].clone()
        }
        "stream-json" => {
            let events: Vec<serde_json::Value> = stdout
                .lines()
                .map(|line| {
                    serde_json::from_str(line).unwrap_or_else(|error| {
                        panic!("every stdout line must be JSON: {error}\n{stdout}")
                    })
                })
                .collect();
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event["type"] == "complete")
                    .count(),
                1,
                "{format}: {stdout}"
            );
            assert_eq!(events.last().unwrap()["type"], "complete");
            let aborted: Vec<_> = events
                .iter()
                .enumerate()
                .filter(|(_, event)| event["type"] == "aborted")
                .collect();
            let errors: Vec<_> = events
                .iter()
                .enumerate()
                .filter(|(_, event)| event["type"] == "error")
                .collect();
            if expected_exit == 75 {
                assert_eq!(aborted.len(), 1, "{format}: {stdout}");
                assert_eq!(aborted[0].1["code"], "provider_failure");
                assert!(aborted[0].0 < events.len() - 1);
                assert!(errors.iter().all(|(index, _)| *index < aborted[0].0));
            } else {
                assert!(aborted.is_empty(), "{format}: {stdout}");
                assert!(errors.is_empty(), "{format}: {stdout}");
            }
            events.last().unwrap().clone()
        }
        _ => unreachable!(),
    }
}

fn assert_turn_report(report: &serde_json::Value, reason: &str, actions: u64, tool_calls: u64) {
    assert_eq!(report["stop_reason"], reason, "{report}");
    assert_eq!(report["actions"].as_u64(), Some(actions), "{report}");
    assert_eq!(report["tool_calls"].as_u64(), Some(tool_calls), "{report}");
    assert!(
        report["wall_s"]
            .as_f64()
            .is_some_and(|wall_s| wall_s >= 0.0),
        "{report}"
    );
}

fn assert_missing_files(report: &serde_json::Value, paths: &[&str]) {
    let missing = report["missing_files"].as_array().unwrap();
    assert_eq!(missing.len(), paths.len(), "{report}");
    for path in paths {
        assert!(
            missing
                .iter()
                .any(|failure| failure.to_string().contains(path)),
            "missing required-file failure for {path}: {report}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finalizer_defaults_remain_unchanged_without_require_file() {
    for format in ["json", "stream-json"] {
        let sandbox = Sandbox::new();
        let answer = sandbox.home.join("answer.txt");
        let (output, fixture) = run_finalizer_fixture(
            &sandbox,
            format,
            OutputScenario::WriteAfterGate {
                path: answer.clone(),
            },
            &[],
        )
        .await;
        let report = finalizer_report(&output, format, 0);
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        assert!(!answer.exists());
        assert!(text(&output.stdout).contains("CLI_OUTPUT_CONTROL"));
        assert_turn_report(&report, "end_turn", 1, 0);
        assert!(
            report["missing_files"].is_null() || report["missing_files"] == serde_json::json!([]),
            "{report}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_turn_limit_reports_exit_3() {
    for format in ["json", "stream-json"] {
        let sandbox = Sandbox::new();
        let (output, fixture) = run_finalizer_fixture(
            &sandbox,
            format,
            OutputScenario::AlwaysRead,
            &["--max-turns", "1"],
        )
        .await;
        let report = finalizer_report(&output, format, 3);
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        assert_turn_report(&report, "turn_limit", 1, 1);
        assert!(text(&output.stdout).contains("CAP_READ_CONTROL"));
        assert_eq!(
            std::fs::read_to_string(&fixture.external_file).unwrap(),
            "CAP_READ_CONTROL\n"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn require_file_continues_then_reports_success() {
    for format in ["json", "stream-json"] {
        let sandbox = Sandbox::new();
        let answer = sandbox.home.join("answer.txt");
        let (output, fixture) = run_finalizer_fixture(
            &sandbox,
            format,
            OutputScenario::WriteAfterGate {
                path: answer.clone(),
            },
            &["--require-file", "answer.txt"],
        )
        .await;
        let report = finalizer_report(&output, format, 0);
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 3);
        assert_eq!(std::fs::read(&answer).unwrap(), b"42\n");
        assert_missing_files(&report, &[]);
        assert_turn_report(&report, "end_turn", 3, 1);
        let requests = fixture.requests.lock().unwrap();
        let corrective_messages = requests[1]["messages"].to_string();
        assert!(corrective_messages.contains("answer.txt"));
        assert!(corrective_messages.to_lowercase().contains("write"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn require_file_exhaustion_reports_exit_4() {
    for format in ["json", "stream-json"] {
        let sandbox = Sandbox::new();
        let absent = sandbox.home.join("answer.txt");
        let empty = sandbox.home.join("trace.md");
        let directory = sandbox.home.join("result-dir");
        std::fs::write(&empty, b"").unwrap();
        std::fs::create_dir(&directory).unwrap();
        let (output, fixture) = run_finalizer_fixture(
            &sandbox,
            format,
            OutputScenario::TextOnly,
            &[
                "--require-file",
                "answer.txt",
                "--require-file",
                "trace.md",
                "--require-file",
                "result-dir",
            ],
        )
        .await;
        let report = finalizer_report(&output, format, 4);
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
        assert_missing_files(&report, &["answer.txt", "trace.md", "result-dir"]);
        assert!(!absent.exists());
        assert!(empty.is_file());
        assert_eq!(std::fs::metadata(&empty).unwrap().len(), 0);
        assert!(directory.is_dir());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_required_file_dominates_an_explicit_cap() {
    for format in ["json", "stream-json"] {
        let sandbox = Sandbox::new();
        let (output, fixture) = run_finalizer_fixture(
            &sandbox,
            format,
            OutputScenario::AlwaysRead,
            &["--max-turns", "1", "--require-file", "answer.txt"],
        )
        .await;
        let report = finalizer_report(&output, format, 4);
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        assert_turn_report(&report, "turn_limit", 1, 1);
        assert_missing_files(&report, &["answer.txt"]);
        assert!(!sandbox.home.join("answer.txt").exists());
        assert!(text(&output.stdout).contains("CAP_READ_CONTROL"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_genuine_abort_dominates_caps_and_required_files() {
    for format in ["json", "stream-json"] {
        let sandbox = Sandbox::new();
        let (output, fixture) = run_finalizer_fixture(
            &sandbox,
            format,
            OutputScenario::AuthFailure,
            &["--max-turns", "1", "--require-file", "answer.txt"],
        )
        .await;
        let report = finalizer_report(&output, format, 75);
        assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
        assert_eq!(report["stop_reason"], "aborted");
        assert_missing_files(&report, &["answer.txt"]);
        assert!(!sandbox.home.join("answer.txt").exists());
    }
}

/// Every file under `dir` with its bytes, sorted by path.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                files.push((path.strip_prefix(dir).unwrap().to_path_buf(), bytes));
            }
        }
    }
    files.sort();
    files
}

/// SF-F8: `biorouter --version` names the program, and a version or help probe, the first
/// thing an install script runs, writes nothing: no `config.yaml`, no privacy master-switch
/// record, no log directory. The root starts empty and stays empty.
#[test]
fn a_version_or_help_probe_names_the_program_and_writes_nothing() {
    let dir = tempfile::TempDir::new().unwrap();
    let home = dir.path().join("home");
    let root = dir.path().join("root");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let probe = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_biorouter"))
            .args(args)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("BIOROUTER_PATH_ROOT", &root)
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .stdin(Stdio::null())
            .output()
            .expect("run the biorouter binary")
    };
    let version = probe(&["--version"]);
    assert_eq!(version.status.code(), Some(0), "{}", text(&version.stderr));
    assert_eq!(
        text(&version.stdout),
        format!("biorouter {}\n", env!("CARGO_PKG_VERSION"))
    );
    for args in [
        &["--help"][..],
        &["session", "--help"],
        &["configure", "--help"],
        &["help", "run"],
        &["-V"],
    ] {
        let out = probe(args);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{args:?}: {}",
            text(&out.stderr)
        );
    }
    for written in [&root, &home] {
        assert_eq!(
            snapshot(written),
            Vec::new(),
            "a probe wrote under {}",
            written.display()
        );
        let entries: Vec<_> = std::fs::read_dir(written).unwrap().collect();
        assert!(entries.is_empty(), "a probe created {entries:?}");
    }
}

#[test]
fn bare_command_routes_a_fresh_or_still_empty_profile_to_setup() {
    let sandbox = Sandbox::new();
    for _ in 0..2 {
        let out = sandbox.run(&[], "");
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("`biorouter configure` is interactive and needs a terminal"),
            "{stderr}"
        );
        assert!(sandbox.config_yaml().is_file());
    }
}

/// `echo | biorouter configure` exits 2 with the sentence, and the whole
/// configuration directory is byte-identical afterwards.
///
/// The sandbox is started once first. Every `biorouter` process that runs a
/// command runs the privacy master switch's one-time migration at start-up,
/// which writes `privacy-tiers.json` beside a config that lacks one; a real
/// install already has it. Snapshotting after that start makes the comparison
/// about what `configure` does, not about what start-up does once per install.
/// `info` starts up and only reads; `--version` no longer starts up at all.
#[test]
fn configure_under_a_pipe_exits_2_with_guidance_and_leaves_config_byte_identical() {
    let sandbox = Sandbox::new();
    let original = b"# hand-edited\nBIOROUTER_PROVIDER:   versa_azure\nBIOROUTER_MODEL: gpt-5.5\n";
    std::fs::write(sandbox.config_yaml(), original).unwrap();
    let warm = sandbox.run(&["info"], "");
    assert_eq!(warm.status.code(), Some(0), "{}", text(&warm.stderr));
    let before = snapshot(&sandbox.root.join("config"));
    assert!(
        before
            .iter()
            .any(|(path, _)| path == Path::new("config.yaml")),
        "{before:?}"
    );

    let out = sandbox.run(&["configure"], "\n");
    let stderr = text(&out.stderr);

    assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("`biorouter configure` is interactive and needs a terminal"),
        "{stderr}"
    );
    assert!(
        stderr.contains("biorouter models set --provider"),
        "{stderr}"
    );
    assert!(!stderr.contains("not connected"), "{stderr}");
    assert_eq!(std::fs::read(sandbox.config_yaml()).unwrap(), original);
    assert_eq!(
        snapshot(&sandbox.root.join("config")),
        before,
        "a refused configure changed the configuration directory"
    );
}

/// Both project commands refuse under a pipe with the same exit status.
#[test]
fn project_and_projects_under_a_pipe_exit_2_with_guidance() {
    let sandbox = Sandbox::new();
    let project_dir = sandbox.home.display().to_string();
    std::fs::write(
        sandbox.root.join("data").join("projects.json"),
        serde_json::json!({
            "projects": {
                project_dir.clone(): {
                    "path": project_dir,
                    "last_accessed": "2026-09-10T12:00:00Z",
                    "last_instruction": null,
                    "last_session_id": null
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    for command in ["project", "projects"] {
        let out = sandbox.run(&[command], "\n");
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{command}: {stderr}");
        assert!(
            stderr.contains(&format!("`biorouter {command}` is interactive")),
            "{command}: {stderr}"
        );
        assert!(!stderr.contains("not connected"), "{command}: {stderr}");
    }
}

/// A store with a chat that has a message, a message-less chat, and a
/// subagent run. Returns their ids in that order.
async fn seed_three_row_kinds(data_dir: &Path) -> (String, String, String) {
    let sm = SessionManager::new(data_dir.to_path_buf());
    let chat = sm
        .create_session(
            data_dir.to_path_buf(),
            "Cohort review".into(),
            SessionType::User,
        )
        .await
        .unwrap();
    sm.add_message(&chat.id, &Message::user().with_text("hello"))
        .await
        .unwrap();
    let empty = sm
        .create_session(
            data_dir.to_path_buf(),
            "CLI Session".into(),
            SessionType::User,
        )
        .await
        .unwrap();
    let subagent = sm
        .create_session(
            data_dir.to_path_buf(),
            "Subagent: audit".into(),
            SessionType::SubAgent,
        )
        .await
        .unwrap();
    sm.close().await;
    (chat.id, empty.id, subagent.id)
}

async fn exists(data_dir: &Path, id: &str) -> bool {
    let sm = SessionManager::new(data_dir.to_path_buf());
    let found = sm.get_session(id, false).await.is_ok();
    sm.close().await;
    found
}

/// `session remove` under a pipe: without `--yes` it exits 2 and deletes
/// nothing, even with `y` piped in; with `--yes` it removes a message-less row
/// and a subagent run — the two kinds it used to answer "not found" for.
#[tokio::test]
async fn session_remove_under_a_pipe_needs_yes_and_then_reaches_every_row_kind() {
    let sandbox = Sandbox::new();
    let data = sandbox.root.join("data");
    let (chat, empty, subagent) = seed_three_row_kinds(&data).await;

    let out = sandbox.run(&["session", "remove", "--session-id", &empty], "y\n");
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--yes"), "{stderr}");
    assert!(!stderr.contains("not connected"), "{stderr}");
    assert!(
        exists(&data, &empty).await,
        "a refused remove deleted the row"
    );

    for id in [&empty, &subagent] {
        let out = sandbox.run(&["session", "remove", "--session-id", id, "--yes"], "");
        let stdout = text(&out.stdout);
        assert_eq!(
            out.status.code(),
            Some(0),
            "remove {id}: {stdout}{}",
            text(&out.stderr)
        );
        assert!(
            stdout.contains(&format!("Session `{id}` removed.")),
            "{stdout}"
        );
        assert!(!exists(&data, id).await, "{id} is still in the store");
    }
    assert!(exists(&data, &chat).await, "only the named rows go");
}

/// W1-12: `biorouter session list | head` ends quietly once `head` has what it wanted. The
/// listing printed with `println!`, which panics with "failed printing to stdout: Broken
/// pipe" when the reader has gone.
#[tokio::test]
async fn session_list_into_a_closed_pipe_does_not_panic() {
    let sandbox = Sandbox::new();
    seed_three_row_kinds(&sandbox.root.join("data")).await;

    for args in [
        &["session", "list"][..],
        &["session", "list", "--format", "json"],
        &["session", "list", "--subagents"],
    ] {
        let out = sandbox.run_into_closed_stdout(args);
        let stderr = text(&out.stderr);
        assert!(!stderr.contains("panicked"), "{args:?}: {stderr}");
        assert_eq!(out.status.code(), Some(0), "{args:?}: {stderr}");
    }
}

/// R-30: resuming a chat in the terminal is opening it, not activity in it.
///
/// `biorouter session --resume` binds the model the chat records and saves the
/// extension roster it loaded, and both writes used to stamp `updated_at`, so a
/// resume moved the chat to the top of `session list` (and of the desktop's
/// lists, which read the same store). Measured before the fix, 2026-10-11:
/// index 115 to 0 in `session list`, even for a resume the person then
/// cancelled at the missing-extension prompt, because the bind runs before it.
///
/// Three resumes of the older of two chats, each against a fresh copy of the
/// same store: one that continues (stdin closed, so the interactive loop ends
/// at once), one cancelled at the missing-extension prompt, and one where the
/// person typed a different `--model`. The first two must leave the chat where
/// it was. The third is a model switch, which still moves it, and it is what
/// proves the run reached the bind at all: without it "unchanged" could mean
/// the CLI never got that far.
#[tokio::test]
async fn resuming_a_chat_in_the_terminal_does_not_move_it_but_switching_its_model_does() {
    use biorouter::model::ModelConfig;

    const MODEL: &str = "claude-sonnet-4-5";

    /// Two chats, the older one recording `anthropic` and `roster` as its
    /// extensions, each written in a second of its own (`datetime('now')` has
    /// one-second resolution). Returns (older, newer).
    async fn seed(data: &Path, roster: serde_json::Value) -> (String, String) {
        let sm = SessionManager::new(data.to_path_buf());
        let older = sm
            .create_session(data.to_path_buf(), "Older chat".into(), SessionType::User)
            .await
            .unwrap();
        sm.add_message(&older.id, &Message::user().with_text("hello"))
            .await
            .unwrap();
        sm.update(&older.id)
            .provider_name("anthropic")
            .model_config(ModelConfig::new(MODEL).unwrap())
            .apply()
            .await
            .unwrap();
        sm.update_extension_state(&older.id, "enabled_extensions", "v0", move |_| Ok(roster))
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        let newer = sm
            .create_session(data.to_path_buf(), "Newer chat".into(), SessionType::User)
            .await
            .unwrap();
        sm.add_message(&newer.id, &Message::user().with_text("hello"))
            .await
            .unwrap();
        // The resume below runs in a later second than anything seeded, so a
        // stamp cannot hide inside a second the rows already hold.
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        sm.close().await;
        (older.id, newer.id)
    }

    async fn updated_at(data: &Path, id: &str) -> chrono::DateTime<chrono::Utc> {
        let sm = SessionManager::new(data.to_path_buf());
        let at = sm.get_session(id, false).await.unwrap().updated_at;
        sm.close().await;
        at
    }

    /// The ids `biorouter session list --format json` prints, in its order.
    fn listed(sandbox: &Sandbox) -> Vec<String> {
        let out = sandbox.run(&["session", "list", "--format", "json"], "");
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", text(&out.stdout)));
        rows.iter()
            .filter_map(|row| row["id"].as_str().map(str::to_string))
            .collect()
    }

    /// `biorouter session --resume --session-id <id> [extra…]` with a
    /// placeholder key: constructing the provider opens no connection, and
    /// nothing here sends a message.
    fn resume(sandbox: &Sandbox, id: &str, extra: &[&str]) -> Output {
        let mut args = vec!["session", "--resume", "--session-id", id];
        args.extend_from_slice(extra);
        let mut child = Command::new(env!("CARGO_BIN_EXE_biorouter"))
            .args(&args)
            .env("HOME", &sandbox.home)
            .env("XDG_CONFIG_HOME", sandbox.home.join(".config"))
            .env("BIOROUTER_PATH_ROOT", &sandbox.root)
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env("ANTHROPIC_API_KEY", "placeholder-never-sent")
            .env_remove("BIOROUTER_PROVIDER")
            .env_remove("BIOROUTER_MODEL")
            .env_remove("BIOROUTER_SERVER__SECRET_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn the biorouter binary");
        drop(child.stdin.take());
        child.wait_with_output().unwrap()
    }

    let cases: [(&str, serde_json::Value, &[&str], bool); 4] = [
        (
            "a resume that continues",
            serde_json::json!({ "extensions": [] }),
            &[],
            false,
        ),
        (
            // Typing the model the chat already records restores it: that is
            // not a switch, so the chat stays where it was.
            "a resume that names the model the chat already records",
            serde_json::json!({ "extensions": [] }),
            &["--provider", "anthropic", "--model", MODEL],
            false,
        ),
        (
            "a resume cancelled at the missing-extension prompt",
            serde_json::json!({ "extensions": [{
                "type": "stdio",
                "name": "r30-extension-that-is-not-installed",
                "cmd": "r30-extension-that-is-not-installed",
                "args": [],
                "description": "named by the chat, installed nowhere",
            }] }),
            &[],
            false,
        ),
        (
            "a resume that switches the model",
            serde_json::json!({ "extensions": [] }),
            &["--model", "claude-opus-4-1"],
            true,
        ),
    ];
    for (case, roster, extra, moves) in cases {
        let sandbox = Sandbox::new();
        std::fs::write(
            sandbox.config_yaml(),
            format!("BIOROUTER_PROVIDER: anthropic\nBIOROUTER_MODEL: {MODEL}\n"),
        )
        .unwrap();
        let data = sandbox.root.join("data");
        let (older, newer) = seed(&data, roster).await;
        let before = updated_at(&data, &older).await;
        assert_eq!(
            listed(&sandbox),
            [newer.clone(), older.clone()],
            "{case}: premise"
        );

        let out = resume(&sandbox, &older, extra);
        let stderr = text(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{case}: {}{stderr}",
            text(&out.stdout)
        );
        assert!(
            !stderr.contains("Failed to initialize agent"),
            "{case}: {stderr}"
        );

        let after = updated_at(&data, &older).await;
        if moves {
            assert!(after > before, "{case}: a model switch moves the chat");
            assert_eq!(listed(&sandbox), [older.clone(), newer.clone()], "{case}");
        } else {
            assert_eq!(
                after, before,
                "{case}: opening a chat is not activity (R-30)"
            );
            assert_eq!(listed(&sandbox), [newer.clone(), older.clone()], "{case}");
        }
    }
}

/// R-30, the other half, from the terminal: renaming a chat IS activity.
/// `biorouter session rename` moves the chat to the top of `session list`, and
/// so of the desktop's lists, which read the same store. The resume test above
/// pins that opening does not; this pins that the CLI's own rename still does.
#[tokio::test]
async fn renaming_a_chat_in_the_terminal_moves_it_to_the_top_of_session_list() {
    let sandbox = Sandbox::new();
    let data = sandbox.root.join("data");
    let sm = SessionManager::new(data.clone());
    let mut ids = Vec::new();
    for name in ["Older chat", "Newer chat"] {
        let id = sm
            .create_session(data.clone(), name.into(), SessionType::User)
            .await
            .unwrap()
            .id;
        sm.add_message(&id, &Message::user().with_text("hello"))
            .await
            .unwrap();
        ids.push(id);
        // `datetime('now')` has one-second resolution: each write, and the
        // rename below, in a second of its own, so nothing ties.
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    }
    sm.close().await;
    let (older, newer) = (ids[0].clone(), ids[1].clone());

    let listed = || -> Vec<String> {
        let out = sandbox.run(&["session", "list", "--format", "json"], "");
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", text(&out.stdout)));
        rows.iter()
            .filter_map(|row| row["id"].as_str().map(str::to_string))
            .collect()
    };
    assert_eq!(listed(), [newer.clone(), older.clone()], "premise");

    let out = sandbox.run(
        &[
            "session",
            "rename",
            "--session-id",
            &older,
            "--new-name",
            "Renamed in the terminal",
        ],
        "",
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(
        listed(),
        [older, newer],
        "a rename is activity (R-30): the renamed chat heads the list"
    );
}

/// H-3 and H-9, from the binary: `run --workflow <file> --explain` refuses a
/// workflow `run` would refuse (exit 1, the refusal on stderr, no Supervision
/// section), and for a valid one says what each monitor does and when the
/// models are checked.
#[test]
fn explain_refuses_what_run_refuses_and_says_what_a_monitor_does() {
    let sandbox = Sandbox::new();
    let valid = "title: Cohort screen\ndescription: Screen notes\nprompt: Screen them.\n\
         decision_settings:\n  monitors:\n    - id: off-task\n      name: Off task\n      \
         question:\n        instructions: Has the agent stopped screening?\n        \
         kind: {binary: {}}\n      threshold: 0.8\n      action: stop\n\
         orchestration_plan:\n  title: Screen and verify\n  phases:\n    - {id: screen, title: \
         Screen, kind: research}\n    - id: verify\n      title: Verify\n      gate:\n        \
         questions: {counted: Does it give the cohort size?}\n        threshold: 0.8\n";
    let good = sandbox.home.join("good.yaml");
    std::fs::write(&good, valid).unwrap();
    let out = sandbox.run(
        &["run", "--workflow", good.to_str().unwrap(), "--explain"],
        "",
    );
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        stdout.contains(
            "Monitor 'Off task': after each iteration, asks the chat's default decision \
             model \"Has the agent stopped screening?\"; when P(yes) ≥ 0.80, it stops the turn"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("Phase plan \"Screen and verify\": 2 phases: screen, verify"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Each decision model is checked when the run starts"),
        "{stdout}"
    );

    let bad = sandbox.home.join("bad.yaml");
    std::fs::write(&bad, valid.replace("threshold: 0.8\n", "threshold: 1.7\n")).unwrap();
    let out = sandbox.run(
        &["run", "--workflow", bad.to_str().unwrap(), "--explain"],
        "",
    );
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("This workflow would not start: "),
        "{stderr}"
    );
    assert!(!text(&out.stdout).contains("Supervision"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issue543_headless_approval_refusal_reaches_the_fixture_without_claiming_a_user_decline() {
    let sandbox = Sandbox::new();
    let file = sandbox.home.join("issue543-unapproved.txt");
    std::fs::write(&file, "ISSUE543_UNAPPROVED_BYTES_MUST_NOT_APPEAR").unwrap();
    std::fs::write(sandbox.config_yaml(),
        "BIOROUTER_PROVIDER: ollama\nBIOROUTER_MODEL: cli-output-fixture:local\nBIOROUTER_MODE: approve\ncomputer_use_capabilities_version: 2\nextensions:\n  code_execution:\n    enabled: false\n    type: platform\n    name: code_execution\n    description: Disabled for direct approval fixture\n    bundled: true\n    available_tools: []\n",
    ).unwrap();
    let fixture = Arc::new(OutputFixture {
        calls: AtomicUsize::new(0),
        external_file: file,
        scenario: OutputScenario::PrivacyControl,
        requests: std::sync::Mutex::new(Vec::new()),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let shutdown = tokio_util::sync::CancellationToken::new();
    let stop = shutdown.clone();
    let router = output_fixture_router(Arc::clone(&fixture));
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(stop.cancelled_owned())
            .await
            .unwrap();
    });
    let output = run_output_format(&sandbox, &endpoint, "json", OutputInput::Text).await;
    shutdown.cancel();
    server.await.unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        text(&output.stdout),
        text(&output.stderr)
    );
    let document: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("one JSON output document");
    assert!(document.to_string().contains("CLI_OUTPUT_CONTROL"));
    assert!(
        fixture.calls.load(Ordering::SeqCst) >= 2,
        "the refusal must reach a later real fixture request"
    );
    let requests = fixture.requests.lock().unwrap();
    let replies: Vec<_> = requests
        .iter()
        .filter_map(|request| request["messages"].as_array())
        .flatten()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert!(
        !replies.is_empty(),
        "the fixture never received the denied tool's result"
    );
    for reply in replies {
        let lower = reply.to_lowercase();
        assert!(
            !lower.contains("user has declined") && !lower.contains("user declined"),
            "{reply}"
        );
        assert!(lower.contains("not run"), "{reply}");
        assert!(
            ["nobody", "unattended", "no human", "no person"]
                .iter()
                .any(|word| lower.contains(word)),
            "{reply}"
        );
        assert!(
            !reply.contains("ISSUE543_UNAPPROVED_BYTES_MUST_NOT_APPEAR"),
            "unapproved content reached the fixture"
        );
    }
    assert!(!text(&output.stdout).contains("ISSUE543_UNAPPROVED_BYTES_MUST_NOT_APPEAR"));
    assert_eq!(
        std::fs::read_to_string(&fixture.external_file).unwrap(),
        "ISSUE543_UNAPPROVED_BYTES_MUST_NOT_APPEAR"
    );
}
