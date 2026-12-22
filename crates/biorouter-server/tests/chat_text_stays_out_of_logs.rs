//! What a chat says stays out of the daemon's log file, and out of what the daemon writes to its
//! error output, which the desktop app keeps in a log of its own. The real `biorouterd agent` holds
//! a chat with two tool calls against a fake model on loopback, over the routes the desktop app
//! uses, at the debug level it runs at. `log_support` says what the logs are held to.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

#[path = "../../biorouter/tests/budget_support/mod.rs"]
mod budget_support;

#[path = "../../biorouter/tests/log_support/mod.rs"]
mod log_support;

use std::process::Stdio;
use std::time::Duration;

use biorouter::conversation::message::Message;
use log_support::{prompt, ScriptedModel};
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

const SECRET: &str = "log-test-secret";

async fn post(client: &reqwest::Client, url: String, body: Value) -> String {
    let response = client
        .post(&url)
        .header("X-Secret-Key", SECRET)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    assert!(status.is_success(), "{url}: {status}: {text}");
    text
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_desktop_chat_leaves_no_text_in_the_logs() {
    let scratch = tempfile::tempdir().unwrap();
    // Spelled the way the process will see it: macOS temporary folders are behind a link.
    let base = scratch.path().canonicalize().unwrap();
    let (root, work) = (base.join("root"), base.join("work"));
    for path in [&base.join("home"), &root.join("config"), &root.join("data")] {
        std::fs::create_dir_all(path).unwrap();
    }
    log_support::work_folder(&work);
    let model = ScriptedModel::start(&work).await;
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
        .envs(model.environment(&root, &base))
        .env("BIOROUTER_HOST", "127.0.0.1")
        .env("BIOROUTER_PORT", port.to_string())
        .env("BIOROUTER_SERVER__SECRET_KEY", SECRET)
        .current_dir(&work)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in budget_support::PASSED_THROUGH {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut daemon = command.spawn().unwrap();
    let mut stderr = daemon.stderr.take().unwrap();
    let console = tokio::spawn(async move {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes).await;
        String::from_utf8_lossy(&bytes).into_owned()
    });

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(180))
        .build()
        .unwrap();
    let daemon_url = format!("http://127.0.0.1:{port}");
    let started = std::time::Instant::now();
    while client
        .get(format!("{daemon_url}/status"))
        .send()
        .await
        .is_err()
    {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "biorouterd did not answer within two minutes"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let chat = post(
        &client,
        format!("{daemon_url}/agent/start"),
        json!({"working_dir": work}),
    )
    .await;
    let session_id = serde_json::from_str::<Value>(&chat).unwrap()["id"].clone();
    let stream = post(
        &client,
        format!("{daemon_url}/reply"),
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

    daemon.kill().await.unwrap();
    let console = console.await.unwrap();
    model.stop().await;

    log_support::assert_no_chat_text(&root, "server");
    log_support::assert_private(&root);
    let found = log_support::words_in(&console, "the daemon's error output");
    assert!(
        found.is_empty(),
        "chat text reached the daemon's error output:\n{}",
        found.join("\n")
    );
}
