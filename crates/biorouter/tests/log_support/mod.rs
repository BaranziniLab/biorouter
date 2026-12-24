//! Shared helpers for the tests that hold chat text out of Biorouter's own log files.
//!
//! Each test starts the real binary in a fresh root against a fake model on loopback and holds one
//! chat: a prompt, a tool call that succeeds, a tool call that fails, and an answer. The prompt, the
//! tool arguments, the tool result and the answer each carry a word of their own, so a failure names
//! which part of a chat reached a log. The folder is then read back: no word may be in a component
//! log (`logs/cli/`, `logs/server/`) or in a request log (`logs/llm_request.*.jsonl`), and on Unix
//! only the person may open the folder and its files.
//!
//! Included by path from `biorouter-cli` and `biorouter-server`, so it uses only dependencies both
//! have.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

/// In the person's message.
pub const PROMPT_WORD: &str = "zebraprompt";
/// In a tool argument: the name of the file the model asks for.
pub const ARGUMENT_WORD: &str = "zebraargument";
/// In a tool result: what that file holds.
pub const RESULT_WORD: &str = "zebraresult";
/// In the model's answer.
pub const ANSWER_WORD: &str = "zebraanswer";
/// In a workflow's own command, and in what that command prints. Only the test that runs one uses it.
pub const COMMAND_WORD: &str = "zebracommand";

pub const WORDS: &[&str] = &[
    PROMPT_WORD,
    ARGUMENT_WORD,
    RESULT_WORD,
    ANSWER_WORD,
    COMMAND_WORD,
];

/// The message the chat starts with.
pub fn prompt() -> String {
    format!("Read the file for {PROMPT_WORD} and say what it holds.")
}

/// Make the chat's working folder, with the file the model reads.
pub fn work_folder(work: &Path) {
    std::fs::create_dir_all(work).unwrap();
    std::fs::write(present(work), format!("the file holds {RESULT_WORD}\n")).unwrap();
}

fn present(work: &Path) -> PathBuf {
    work.join(format!("{ARGUMENT_WORD}.txt"))
}

fn missing(work: &Path) -> PathBuf {
    work.join(format!("{ARGUMENT_WORD}-missing.txt"))
}

/// A model on loopback that reads one file, asks for one that is not there, and answers.
pub struct ScriptedModel {
    pub endpoint: String,
    /// How many tool results the last request of the chat carried.
    results: Arc<Mutex<usize>>,
    stop: tokio_util::sync::CancellationToken,
    server: Option<tokio::task::JoinHandle<()>>,
}

impl ScriptedModel {
    pub async fn start(work: &Path) -> Self {
        use axum::response::IntoResponse;
        let results = Arc::new(Mutex::new(0usize));
        let seen = results.clone();
        let work = work.to_path_buf();
        let router = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |axum::Json(request): axum::Json<Value>| {
                let seen = seen.clone();
                let work = work.clone();
                async move {
                    let results = tool_results(&request);
                    let (message, finish) = reply_to(&request, &work, results);
                    let mut most = seen.lock().unwrap();
                    *most = results.max(*most);
                    drop(most);
                    let usage =
                        json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2});
                    if request["stream"] == true {
                        let chunk = json!({
                            "id": "scripted", "object": "chat.completion.chunk", "created": 1,
                            "model": "gpt-4o",
                            "choices": [{"index": 0, "delta": message, "finish_reason": finish}],
                            "usage": usage,
                        });
                        (
                            [("content-type", "text/event-stream")],
                            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                        )
                            .into_response()
                    } else {
                        axum::Json(json!({
                            "id": "scripted", "object": "chat.completion", "created": 1,
                            "model": "gpt-4o",
                            "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                            "usage": usage,
                        }))
                        .into_response()
                    }
                }
            }),
        );
        // Venice's address on this host.
        let router = router.route("/api/v1/chat/completions", axum::routing::post(refusal));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = tokio_util::sync::CancellationToken::new();
        let server_stop = stop.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(server_stop.cancelled_owned())
                .await
                .unwrap();
        });
        Self {
            endpoint,
            results,
            stop,
            server: Some(server),
        }
    }

    /// How many tool results the model was shown. Two means the whole chat ran.
    pub fn tool_results_seen(&self) -> usize {
        *self.results.lock().unwrap()
    }

    pub async fn stop(mut self) {
        self.stop.cancel();
        if let Some(server) = self.server.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
        }
    }

    /// The environment that points a Biorouter process at this model and at `root`, with the shell's
    /// own settings cleared by the caller.
    pub fn environment(&self, root: &Path, scratch: &Path) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("BIOROUTER_PATH_ROOT", root.to_path_buf()),
            ("BIOROUTER_PROVIDER", PathBuf::from("openai")),
            ("BIOROUTER_MODEL", PathBuf::from("gpt-4o")),
            ("BIOROUTER_MODE", PathBuf::from("auto")),
            ("OPENAI_HOST", PathBuf::from(&self.endpoint)),
            (
                "OPENAI_BASE_PATH",
                PathBuf::from("v1/chat/completions".to_string()),
            ),
            (
                "OPENAI_API_KEY",
                PathBuf::from("synthetic-loopback-log-key".to_string()),
            ),
            ("BIOROUTER_COMPUTER_USE_DIR", scratch.join("missing")),
            ("TOKIO_WORKER_THREADS", PathBuf::from("2")),
            ("DO_NOT_TRACK", PathBuf::from("1")),
        ]
    }

    /// The same, for a chat on Venice, whose requests this model refuses.
    pub fn refusing_environment(
        &self,
        root: &Path,
        scratch: &Path,
    ) -> Vec<(&'static str, PathBuf)> {
        let mut environment = self.environment(root, scratch);
        environment.retain(|(key, _)| *key != "BIOROUTER_PROVIDER");
        environment.extend([
            ("BIOROUTER_PROVIDER", PathBuf::from("venice")),
            ("VENICE_HOST", PathBuf::from(&self.endpoint)),
            (
                "VENICE_API_KEY",
                PathBuf::from("synthetic-loopback-log-key".to_string()),
            ),
        ]);
        environment
    }
}

/// The code of [`refusal`].
pub const REFUSAL_CODE: &str = "scripted_refusal";

/// Refuse a request the way a provider that quotes it back does.
async fn refusal(
    axum::Json(request): axum::Json<Value>,
) -> (axum::http::StatusCode, axum::Json<Value>) {
    (
        axum::http::StatusCode::BAD_REQUEST,
        axum::Json(json!({
            "error": {"code": REFUSAL_CODE, "message": "The request is not valid."},
            "details": {"request": request},
        })),
    )
}

fn tool_results(request: &Value) -> usize {
    request["messages"].as_array().map_or(0, |messages| {
        messages
            .iter()
            .filter(|message| message["role"] == "tool")
            .count()
    })
}

/// The next step of the script. A request that offers no tools (a title, a summary) gets text.
fn reply_to(request: &Value, work: &Path, results: usize) -> (Value, &'static str) {
    let offered = |name: &str| {
        request["tools"].as_array().is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool["function"]["name"].as_str() == Some(name))
        })
    };
    let path = match results {
        0 => present(work),
        1 => missing(work),
        _ => return answer(),
    };
    let view = json!({"command": "view", "path": path});
    // Both ways a tool runs: inside a script, and called on its own.
    let script = json!({
        "code": format!(
            "import {{ text_editor }} from \"developer\";\ntext_editor({view});"
        ),
    });
    let (name, arguments) = if offered("code_execution__execute_code") {
        ("code_execution__execute_code", script)
    } else if offered("developer__text_editor") {
        ("developer__text_editor", view)
    } else {
        return answer();
    };
    (
        json!({
            "role": "assistant",
            "content": format!("Looking for it ({ANSWER_WORD})."),
            "tool_calls": [{
                "index": 0,
                "id": format!("call_{results}"),
                "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()},
            }],
        }),
        "tool_calls",
    )
}

fn answer() -> (Value, &'static str) {
    (
        json!({"role": "assistant", "content": format!("It holds {ANSWER_WORD}.")}),
        "stop",
    )
}

/// Every file under `dir`, at any depth.
pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/// Where a process run in `root` keeps its logs.
pub fn logs_folder(root: &Path) -> PathBuf {
    root.join("state").join("logs")
}

/// Hold the logs a run left in `root` to the rule in this module's header. `component` is the folder
/// this surface writes, and it must hold at least one line that says the chat ran, or the sweep
/// would pass on an empty file. The chat must have left a request log too.
pub fn assert_no_chat_text(root: &Path, component: &str) {
    let logs = logs_folder(root);
    let written = files_under(&logs.join(component));
    assert!(
        !written.is_empty(),
        "no {component} log in {}; the sweep would check nothing",
        logs.display()
    );
    let mut found = Vec::new();
    let mut saw_the_tool_call = false;
    for file in ["cli", "server"]
        .iter()
        .flat_map(|component| files_under(&logs.join(component)))
    {
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        saw_the_tool_call |= text.contains("TOOL_EXEC_END");
        found.extend(words_in(&text, &file.display().to_string()));
    }
    let mut requests = 0;
    for entry in std::fs::read_dir(&logs).unwrap().flatten() {
        let file = entry.path();
        if file.is_file() {
            let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
            requests += usize::from(text.contains("\"model_config\""));
            found.extend(words_in(&text, &file.display().to_string()));
        }
    }
    assert!(requests > 0, "the chat left no request log to read");
    assert!(
        saw_the_tool_call,
        "the {component} log has no debug line for the tool call, so it is not the debug log this \
         test is about"
    );
    assert!(
        found.is_empty(),
        "chat text reached a log file:\n{}",
        found.join("\n")
    );
}

/// The words of the chat in `text`, each with the line it was on (cut short: a line can be long).
pub fn words_in(text: &str, place: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, line) in text.lines().enumerate() {
        for word in WORDS.iter().filter(|word| line.contains(**word)) {
            let line: String = line.chars().take(400).collect();
            found.push(format!("{word} in {place}:{}: {line}", at + 1));
        }
    }
    found
}

/// Only the person may open the log folder and what is in it.
#[cfg(unix)]
pub fn assert_private(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let logs = logs_folder(root);
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let mut wrong = Vec::new();
    let mut folders = vec![logs.clone()];
    while let Some(folder) = folders.pop() {
        if mode(&folder) != 0o700 {
            wrong.push(format!("{:o} {}", mode(&folder), folder.display()));
        }
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if mode(&path) != 0o600 {
                wrong.push(format!("{:o} {}", mode(&path), path.display()));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "folders must be 700 and files 600:\n{}",
        wrong.join("\n")
    );
}

#[cfg(not(unix))]
pub fn assert_private(_root: &Path) {}
