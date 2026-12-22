//! What a chat says stays out of the log files the command line and ACP write, at the debug level
//! both run at. The real binary holds a chat with two tool calls against a fake model on loopback,
//! once as `biorouter run` and once as `biorouter acp` over standard input and output (what an ACP
//! client such as Jupyter AI starts). `log_support` says what the logs are held to.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[path = "../../biorouter/tests/budget_support/mod.rs"]
mod budget_support;

#[path = "../../biorouter/tests/log_support/mod.rs"]
mod log_support;

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use log_support::{prompt, ScriptedModel, ARGUMENT_WORD, RESULT_WORD};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Code Execution turned off, so the model calls the tool itself.
const CODE_EXECUTION_OFF: &str = "extensions:\n  code_execution:\n    enabled: false\n    type: platform\n    name: code_execution\n    description: ''\n    bundled: true\n    available_tools: []\n  developer:\n    enabled: true\n    type: builtin\n    name: developer\n    description: ''\n    bundled: true\n    available_tools: []\n";

struct Scene {
    _scratch: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
    model: ScriptedModel,
}

impl Scene {
    async fn new(config_yaml: Option<&str>) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        // Spelled the way the process will see it: macOS temporary folders are behind a link.
        let base = scratch.path().canonicalize().unwrap();
        let root = base.join("root");
        let work = base.join("work");
        for path in [&base.join("home"), &root.join("config"), &root.join("data")] {
            std::fs::create_dir_all(path).unwrap();
        }
        log_support::work_folder(&work);
        if let Some(yaml) = config_yaml {
            std::fs::write(root.join("config").join("config.yaml"), yaml).unwrap();
        }
        let model = ScriptedModel::start(&work).await;
        Self {
            _scratch: scratch,
            root,
            work,
            model,
        }
    }

    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let base = self.root.parent().unwrap();
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_biorouter"));
        command
            .args(args)
            .env_clear()
            .envs(budget_support::home_environment(&base.join("home")))
            .envs(self.model.environment(&self.root, base))
            .current_dir(&self.work)
            .kill_on_drop(true);
        for key in budget_support::PASSED_THROUGH {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command
    }

    async fn check(self) {
        assert_eq!(
            self.model.tool_results_seen(),
            2,
            "the chat did not run both tool calls, so the logs were not put to the test"
        );
        self.model.stop().await;
        log_support::assert_no_chat_text(&self.root, "cli");
        log_support::assert_private(&self.root);
    }
}

async fn run_one_chat(config_yaml: Option<&str>) {
    let scene = Scene::new(config_yaml).await;
    let output = tokio::time::timeout(
        Duration::from_secs(180),
        scene
            .command(&["run", "--text", &prompt()])
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .expect("biorouter run did not finish within three minutes")
    .unwrap();
    assert!(
        output.status.success(),
        "biorouter run failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    scene.check().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_line_chat_leaves_no_text_in_the_logs() {
    run_one_chat(None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_line_chat_without_code_execution_leaves_no_text_in_the_logs() {
    run_one_chat(Some(CODE_EXECUTION_OFF)).await;
}

/// Run a workflow whose retry settings are `retry`, and answer what the person was shown.
async fn run_a_workflow(retry: Value) -> String {
    let scene = Scene::new(None).await;
    let workflow = scene.work.join("retry.json");
    let document = json!({
        "version": "1.0.0",
        "title": "Retry",
        "description": "A workflow with a check",
        "prompt": "Say that you are done.",
        "extensions": [],
        "retry": retry,
    });
    std::fs::write(&workflow, document.to_string()).unwrap();
    let output = tokio::time::timeout(
        Duration::from_secs(180),
        scene
            .command(&["run", "--workflow"])
            .arg(&workflow)
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .expect("biorouter run did not finish within three minutes")
    .unwrap();
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let mut logs = String::new();
    for file in log_support::files_under(&log_support::logs_folder(&scene.root).join("cli")) {
        logs.push_str(&std::fs::read_to_string(file).unwrap());
    }
    assert!(
        logs.contains("Retry logic failed"),
        "the log does not say that the retry failed, so it was not put to the test. The run \
         showed:\n{shown}"
    );
    let found = log_support::words_in(&logs, "logs/cli");
    assert!(found.is_empty(), "{}", found.join("\n"));
    scene.model.stop().await;
    shown
}

/// What a workflow's own command is and what it prints is the chat's, as a tool call is: the chat
/// shows it, and the log says only how the command ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_on_failure_command_is_shown_and_not_logged() {
    let shown = run_a_workflow(json!({
        "max_retries": 1,
        "checks": [{"type": "file_exists", "path": "never-written.txt"}],
        "on_failure": format!("echo {RESULT_WORD} {ARGUMENT_WORD} 1>&2 && exit 7"),
    }))
    .await;
    assert!(shown.contains(RESULT_WORD), "{shown}");
}

/// The same for a check that runs out of time, whose error names the command.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_that_runs_out_of_time_is_shown_and_not_logged() {
    let slow = if cfg!(target_os = "windows") {
        "ping -n 30 127.0.0.1 >NUL"
    } else {
        "sleep 30"
    };
    let shown = run_a_workflow(json!({
        "max_retries": 1,
        "checks": [{"type": "shell", "command": format!("echo {ARGUMENT_WORD} && {slow}")}],
        "timeout_seconds": 1,
    }))
    .await;
    assert!(shown.contains(ARGUMENT_WORD), "{shown}");
}

/// One ACP connection over the child's standard input and output.
struct Acp {
    child: tokio::process::Child,
    input: Option<tokio::process::ChildStdin>,
    output: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
}

impl Acp {
    /// Send one request and read until its answer. A request from the agent is refused: the client
    /// here offers it nothing.
    async fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        let message = self.answer(id, method, params).await;
        assert!(message.get("error").is_none(), "{method}: {message}");
        message["result"].clone()
    }

    async fn answer(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let line = tokio::time::timeout(Duration::from_secs(180), self.output.next_line())
                .await
                .unwrap_or_else(|_| panic!("{method} got no answer within three minutes"))
                .unwrap()
                .unwrap_or_else(|| panic!("the agent stopped before answering {method}"));
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("method").is_some() {
                if let Some(asked) = message.get("id") {
                    self.send(json!({
                        "jsonrpc": "2.0", "id": asked,
                        "error": {"code": -32601, "message": "not offered"},
                    }))
                    .await;
                }
            } else if message["id"] == id {
                return message;
            }
        }
    }

    async fn send(&mut self, message: Value) {
        let input = self.input.as_mut().unwrap();
        input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        input.flush().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_acp_chat_leaves_no_text_in_the_logs() {
    let scene = Scene::new(None).await;
    let mut child = scene
        .command(&["acp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut acp = Acp {
        input: child.stdin.take(),
        output: BufReader::new(child.stdout.take().unwrap()).lines(),
        child,
    };
    acp.request(
        1,
        "initialize",
        json!({"protocolVersion": 1, "clientCapabilities": {}}),
    )
    .await;
    let session = acp
        .request(
            2,
            "session/new",
            json!({"cwd": scene.work, "mcpServers": []}),
        )
        .await;
    let answer = acp
        .request(
            3,
            "session/prompt",
            json!({
                "sessionId": session["sessionId"],
                "prompt": [{"type": "text", "text": prompt()}],
            }),
        )
        .await;
    assert_eq!(answer["stopReason"], "end_turn", "{answer}");
    // Something for the log to warn about.
    let refused = acp
        .answer(
            4,
            "session/load",
            json!({"sessionId": "20000101_1", "cwd": scene.work, "mcpServers": []}),
        )
        .await;
    assert!(refused.get("error").is_some(), "{refused}");
    // Closing the input ends the agent, which writes out what it still holds.
    drop(acp.input.take());
    if tokio::time::timeout(Duration::from_secs(30), acp.child.wait())
        .await
        .is_err()
    {
        acp.child.kill().await.unwrap();
    }
    the_warning_reaches_diagnostics(&scene, session["sessionId"].as_str().unwrap()).await;
    scene.check().await;
}

/// `biorouter session diagnostics` collects the warnings of the ACP process's log, which is not the
/// newest one: the command has just started its own.
async fn the_warning_reaches_diagnostics(scene: &Scene, session: &str) {
    let bundle = scene.root.join("diagnostics.zip");
    let output = scene
        .command(&["session", "diagnostics", "--session-id", session, "-o"])
        .arg(&bundle)
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&bundle).unwrap()).unwrap();
    let names: Vec<String> = zip.file_names().map(str::to_owned).collect();
    let name = names
        .iter()
        .find(|name| name.starts_with("logs/cli/") && name.ends_with("-acp.log"))
        .unwrap_or_else(|| panic!("no ACP log in {names:?}"));
    let mut text = String::new();
    std::io::Read::read_to_string(&mut zip.by_name(name).unwrap(), &mut text).unwrap();
    assert!(text.contains(" WARN "), "{text}");
    assert!(log_support::words_in(&text, name).is_empty(), "{text}");
}
