//! What a chat says stays out of the daemon's log file, and out of what the daemon writes to its
//! standard output and its error output, which the desktop app keeps in a log of its own. The real
//! `biorouterd agent` holds a chat with two tool calls against a fake model on loopback, over the
//! routes the desktop app uses, at the debug level it runs at. `log_support` says what the logs are
//! held to.
//!
//! A second daemon runs a schedule by hand whose workflow command fails. The answer says what the
//! command printed; the log and the two outputs do not. A third is refused by a provider that
//! quotes the request in its error.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[path = "../../biorouter/tests/budget_support/mod.rs"]
mod budget_support;

#[path = "../../biorouter/tests/log_support/mod.rs"]
mod log_support;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use biorouter::conversation::message::Message;
use log_support::{prompt, ScriptedModel, COMMAND_WORD, REFUSAL_CODE};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::task::JoinHandle;

const SECRET: &str = "log-test-secret";

/// A `biorouterd agent` of its own, in a fresh root, with what it prints collected.
struct Daemon {
    process: tokio::process::Child,
    stdout: JoinHandle<String>,
    stderr: JoinHandle<String>,
    client: reqwest::Client,
    url: String,
}

/// What a daemon printed. The desktop app keeps both.
struct Console {
    stdout: String,
    stderr: String,
}

fn collect(mut output: impl AsyncRead + Unpin + Send + 'static) -> JoinHandle<String> {
    tokio::spawn(async move {
        let mut bytes = Vec::new();
        let _ = output.read_to_end(&mut bytes).await;
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

impl Daemon {
    async fn start(environment: Vec<(&'static str, PathBuf)>, base: &Path, work: &Path) -> Self {
        let root = base.join("root");
        for path in [&base.join("home"), &root.join("config"), &root.join("data")] {
            std::fs::create_dir_all(path).unwrap();
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();

        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_biorouterd"));
        command
            .arg("agent")
            .env_clear()
            .envs(budget_support::home_environment(&base.join("home")))
            .envs(environment)
            .env("BIOROUTER_HOST", "127.0.0.1")
            .env("BIOROUTER_PORT", port.to_string())
            .env("BIOROUTER_SERVER__SECRET_KEY", SECRET)
            .current_dir(work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for key in budget_support::PASSED_THROUGH {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut process = command.spawn().unwrap();
        let stdout = collect(process.stdout.take().unwrap());
        let stderr = collect(process.stderr.take().unwrap());

        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(180))
            .build()
            .unwrap();
        let url = format!("http://127.0.0.1:{port}");
        let started = std::time::Instant::now();
        while client.get(format!("{url}/status")).send().await.is_err() {
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "biorouterd did not answer within two minutes"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Self {
            process,
            stdout,
            stderr,
            client,
            url,
        }
    }

    async fn post(&self, path: &str, body: Value) -> (reqwest::StatusCode, String) {
        let response = self
            .client
            .post(format!("{}{path}", self.url))
            .header("X-Secret-Key", SECRET)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.text().await.unwrap())
    }

    async fn post_ok(&self, path: &str, body: Value) -> String {
        let (status, text) = self.post(path, body).await;
        assert!(status.is_success(), "{path}: {status}: {text}");
        text
    }

    /// Stop the daemon and return what it printed.
    async fn stop(mut self) -> Console {
        self.process.kill().await.unwrap();
        Console {
            stdout: self.stdout.await.unwrap(),
            stderr: self.stderr.await.unwrap(),
        }
    }
}

fn assert_nothing_on_the_console(console: &Console) {
    let mut found = log_support::words_in(&console.stdout, "the daemon's standard output");
    found.extend(log_support::words_in(
        &console.stderr,
        "the daemon's error output",
    ));
    assert!(
        found.is_empty(),
        "chat text reached what the daemon prints:\n{}",
        found.join("\n")
    );
}

/// The daemon's log, held to none of the marked words.
fn server_log_without_words(root: &Path) -> String {
    let mut log = String::new();
    for file in log_support::files_under(&log_support::logs_folder(root).join("server")) {
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        let found = log_support::words_in(&text, &file.display().to_string());
        assert!(found.is_empty(), "{}", found.join("\n"));
        log.push_str(&text);
    }
    log
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_desktop_chat_leaves_no_text_in_the_logs() {
    let scratch = tempfile::tempdir().unwrap();
    // Spelled the way the process will see it: macOS temporary folders are behind a link.
    let base = scratch.path().canonicalize().unwrap();
    let (root, work) = (base.join("root"), base.join("work"));
    log_support::work_folder(&work);
    let model = ScriptedModel::start(&work).await;
    let daemon = Daemon::start(model.environment(&root, &base), &base, &work).await;

    let chat = daemon
        .post_ok("/agent/start", json!({"working_dir": work}))
        .await;
    let session_id = serde_json::from_str::<Value>(&chat).unwrap()["id"].clone();
    let stream = daemon
        .post_ok(
            "/reply",
            json!({
                "user_message": Message::user().with_text(prompt()),
                "session_id": session_id,
            }),
        )
        .await;
    assert_eq!(
        model.tool_results_seen(),
        2,
        "the chat did not run both tool calls, so the logs were not put to the test:\n{stream}"
    );

    let console = daemon.stop().await;
    model.stop().await;

    log_support::assert_no_chat_text(&root, "server");
    log_support::assert_private(&root);
    assert_nothing_on_the_console(&console);
}

/// **Run now**, for a workflow whose `on_failure` command fails. The person who asked for the run is
/// told the command and what it printed. The log says that the run failed and where to read why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_run_now_is_answered_whole_and_logged_without_its_reason() {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let (root, work) = (base.join("root"), base.join("work"));
    log_support::work_folder(&work);
    let workflow = work.join("retry.yaml");
    std::fs::write(
        &workflow,
        format!(
            "version: 1.0.0\ntitle: Retry\ndescription: probe\nprompt: test\nextensions: []\n\
             retry:\n  max_retries: 1\n  checks:\n  - {{type: file_exists, path: '{}'}}\n  \
             on_failure: echo {COMMAND_WORD} 1>&2 && exit 7\n",
            work.join("never-written").display()
        ),
    )
    .unwrap();
    let model = ScriptedModel::start(&work).await;
    let daemon = Daemon::start(model.environment(&root, &base), &base, &work).await;

    daemon
        .post_ok(
            "/schedule/create",
            // Midnight on the first of January, so only the request below runs it.
            json!({"id": "broken", "workflow_source": workflow, "cron": "0 0 0 1 1 *"}),
        )
        .await;
    let (status, answer) = daemon.post("/schedule/broken/run_now", json!({})).await;
    assert_eq!(status.as_u16(), 500, "{answer}");
    assert!(
        answer.contains(COMMAND_WORD),
        "the person who ran it must be told why it failed: {answer}"
    );

    let console = daemon.stop().await;
    model.stop().await;

    assert_nothing_on_the_console(&console);
    assert!(
        server_log_without_words(&root).contains("Run now of schedule 'broken' failed"),
        "the log does not say that the run failed"
    );
}

/// Venice's error quotes the request it refused, prompt and all. The log keeps the status and the
/// error's code, and nothing is printed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_providers_error_is_logged_without_what_it_quotes() {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let (root, work) = (base.join("root"), base.join("work"));
    log_support::work_folder(&work);
    let model = ScriptedModel::start(&work).await;
    let daemon = Daemon::start(model.refusing_environment(&root, &base), &base, &work).await;

    let chat = daemon
        .post_ok("/agent/start", json!({"working_dir": work}))
        .await;
    let session_id = serde_json::from_str::<Value>(&chat).unwrap()["id"].clone();
    let stream = daemon
        .post_ok(
            "/reply",
            json!({
                "user_message": Message::user().with_text(prompt()),
                "session_id": session_id,
            }),
        )
        .await;
    assert!(
        stream.contains(r#""code":"provider_failure""#),
        "the provider did not refuse the chat, so its error was not put to the test:\n{stream}"
    );

    let console = daemon.stop().await;
    model.stop().await;

    assert_nothing_on_the_console(&console);
    let log = server_log_without_words(&root);
    let line = log
        .lines()
        .find(|line| line.contains("Venice returned an error"))
        .expect("the log does not say that the provider refused the request");
    assert!(
        line.contains("400") && line.contains(REFUSAL_CODE),
        "{line}"
    );
}
