//! `biorouterd` that ends while a turn runs, and the chat's next message to the daemon after it.
//!
//! The desktop app, `biorouter serve` and every other client of the daemon send their messages
//! to `/reply`. The next request has to show the model two requests with the note for it between
//! them, and the chat has to show the person theirs.

#![cfg(unix)]

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::response::IntoResponse;
use biorouter::agents::stopped_turn::TURN_CUT_OFF_NOTICE;
use biorouter::conversation::message::Message;
use serde_json::{json, Value};

const SECRET: &str = "synthetic-daemon-secret";
const STEP: Duration = Duration::from_secs(60);
const OLD: &str = "Count the chairs.";
const NEW: &str = "Name a colour.";

/// The messages of each turn's request.
type Requests = Arc<Mutex<Vec<Vec<Value>>>>;

/// A provider that never answers [`OLD`] and answers anything else.
async fn provider() -> (String, Requests) {
    let requests = Requests::default();
    let kept = Arc::clone(&requests);
    let answer = move |axum::Json(request): axum::Json<Value>| {
        let kept = Arc::clone(&kept);
        async move {
            let messages = request["messages"].as_array().cloned().unwrap_or_default();
            let last = messages.last().map(Value::to_string).unwrap_or_default();
            if request["tools"].is_array() {
                kept.lock().unwrap().push(messages);
                if !last.contains(NEW) {
                    std::future::pending::<()>().await;
                }
            }
            let message = json!({"role": "assistant", "content": "Blue."});
            let mut body = json!({"id": "fixture", "created": 1, "model": "gpt-4o-mini",
                "object": "chat.completion",
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
                "choices": [{"index": 0, "message": message, "finish_reason": "stop"}]});
            if request["stream"] != true {
                return axum::Json(body).into_response();
            }
            body["object"] = json!("chat.completion.chunk");
            body["choices"] = json!([{"index": 0, "delta": message, "finish_reason": "stop"}]);
            let events = format!("data: {body}\n\ndata: [DONE]\n\n");
            ([("content-type", "text/event-stream")], events).into_response()
        }
    };
    let router = axum::Router::new().route("/v1/chat/completions", axum::routing::post(answer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (endpoint, requests)
}

struct Daemon {
    child: tokio::process::Child,
    url: String,
    http: reqwest::Client,
}

impl Daemon {
    async fn start(scratch: &std::path::Path, provider: &str) -> Self {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_biorouterd"));
        command
            .arg("agent")
            .env_clear()
            .env("HOME", scratch.join("home"))
            .env("BIOROUTER_PATH_ROOT", scratch.join("root"))
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env("BIOROUTER_PORT", port.to_string())
            .env("BIOROUTER_SERVER__SECRET_KEY", SECRET)
            .env("BIOROUTER_PROVIDER", "openai")
            .env("BIOROUTER_MODEL", "gpt-4o-mini")
            .env("OPENAI_HOST", provider)
            .env("OPENAI_API_KEY", "synthetic-loopback-key")
            .env("DO_NOT_TRACK", "1")
            .current_dir(scratch.join("work"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ["PATH", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let daemon = Self {
            child: command.spawn().unwrap(),
            url: format!("http://127.0.0.1:{port}"),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        };
        let deadline = Instant::now() + STEP;
        while daemon
            .http
            .get(format!("{}/status", daemon.url))
            .send()
            .await
            .is_err()
        {
            assert!(Instant::now() < deadline, "the daemon does not answer");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        daemon
    }

    async fn post(&self, path: &str, body: Value) -> reqwest::Response {
        let request = self
            .http
            .post(format!("{}{path}", self.url))
            .header("X-Secret-Key", SECRET)
            .json(&body);
        let answer = request.send().await.unwrap();
        assert!(answer.status().is_success(), "{path}: {}", answer.status());
        answer
    }

    async fn get(&self, path: &str) -> Value {
        let request = self
            .http
            .get(format!("{}{path}", self.url))
            .header("X-Secret-Key", SECRET);
        let answer = request.send().await.unwrap();
        assert!(answer.status().is_success(), "{path}: {}", answer.status());
        answer.json().await.unwrap()
    }

    async fn reply(&self, chat: &str, words: &str) -> reqwest::Response {
        let message = Message::user().with_text(words);
        self.post(
            "/reply",
            json!({"session_id": chat, "user_message": message}),
        )
        .await
    }
}

async fn ended_by(signal: i32) {
    let scratch = tempfile::tempdir().unwrap();
    for folder in ["home", "root", "work"] {
        std::fs::create_dir(scratch.path().join(folder)).unwrap();
    }
    let (endpoint, requests) = provider().await;

    let mut daemon = Daemon::start(scratch.path(), &endpoint).await;
    let folder = json!({"working_dir": scratch.path().join("work")});
    let chat: Value = daemon
        .post("/agent/start", folder)
        .await
        .json()
        .await
        .unwrap();
    let chat = chat["id"].as_str().expect("a chat").to_owned();
    let answer = daemon.reply(&chat, OLD).await;
    let deadline = Instant::now() + STEP;
    while requests.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the turn made no request");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pid = i32::try_from(daemon.child.id().unwrap()).unwrap();
    assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    drop(answer);
    tokio::time::timeout(STEP, daemon.child.wait())
        .await
        .expect("the daemon ends")
        .unwrap();

    let daemon = Daemon::start(scratch.path(), &endpoint).await;
    let answer = daemon.reply(&chat, NEW).await;
    let events = tokio::time::timeout(STEP, answer.text()).await.unwrap();
    assert!(events.unwrap().contains("Blue."));
    let requests = requests.lock().unwrap().clone();
    let messages = requests.last().unwrap();
    // Behind the instructions.
    let [old, note, new] = &messages[1..] else {
        panic!("{messages:#?}");
    };
    assert!(old.to_string().contains(OLD) && !old.to_string().contains(NEW));
    assert_eq!(note["role"], "assistant");
    assert_eq!(
        note["content"],
        "Note from Biorouter, not from the assistant: Biorouter stopped before it finished this \
         turn. No tool call was running then, and every call that ran is listed above."
    );
    assert!(new.to_string().contains(NEW));

    let opened = daemon.get(&format!("/sessions/{chat}")).await;
    let rows: Vec<Message> = serde_json::from_value(opened["conversation"].clone()).unwrap();
    let shown: Vec<String> = rows
        .iter()
        .filter(|row| row.is_user_visible())
        .map(Message::as_concat_text)
        .collect();
    assert_eq!(shown, [OLD, TURN_CUT_OFF_NOTICE, NEW, "Blue."]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_that_was_killed() {
    ended_by(libc::SIGKILL).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_that_was_told_to_end() {
    ended_by(libc::SIGTERM).await;
}
