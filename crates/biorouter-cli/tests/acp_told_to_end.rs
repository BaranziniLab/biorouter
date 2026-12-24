//! `biorouter acp` told to end (SIGINT, SIGTERM), or killed, while it has work.
//!
//! The Developer shell puts each command in a process group of its own, so the signals a client
//! sends to the group of `biorouter acp` never reach the command. Jupyter AI sends both, one
//! right after the other, and kills the process after five seconds. By then the commands have to
//! be gone, and the chat has to say that the turn did not finish. A process that is killed says
//! nothing, so the next one does. A client that only goes away ends its turn and nothing else.
//!
//! The model is also told which commands were running, in a note that the person never sees.

#![cfg(unix)]

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::response::IntoResponse;
use biorouter::agents::stopped_turn::{TURN_CUT_OFF_NOTICE, TURN_STOPPED_NOTICE};
use biorouter::conversation::message::Message;
use biorouter::session::SessionManager;
use biorouter::workspace_services::{
    DetachedTurnReach, KbPrimaryChoice, KbSelectionView, WorkspaceServices, WorkspaceTurnLease,
};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sqlx::Connection as _;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::Message as Frame;

/// How long Jupyter AI waits before it kills the process.
const CLIENT_WAITS: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_secs(60);
const TOKEN: &str = "synthetic-loopback-socket-token";

/// Both ignore the polite signals, so only a kill of their group ends them.
const FOREGROUND: &str = "trap '' TERM INT; echo $$ > foreground.pid; sleep 300; true";
const BACKGROUND: &str = "trap '' TERM INT; echo $$ > background.pid; sleep 300; true";
/// The shell that leads this group ends when it is told to, and the program it started does not.
const LEFT: &str = "sh -c 'trap \"\" TERM INT; echo $PPID > left.pid; sleep 300; true' \
                    >/dev/null 2>&1; echo done";

/// A background tool job: a script that runs a command.
const JOB: &str = "import { shell } from \"developer\";\n\
                   shell({ command: \"echo $$ > job.pid; sleep 300; true\" });";
/// Set for [`serves_with_background_tool_jobs`] when it is a server: where it listens.
const SERVES_AT: &str = "ACP_TOLD_TO_END_SERVES_AT";

const RUN_ALL: &str = "Run the commands.";
const RUN_ONE: &str = "Start the program.";
const RUN_JOB: &str = "Start the script.";
const NEXT: &str = "Which program was it?";

/// How the model's notes begin, for the two commands of [`RUN_ALL`] and for none.
const FOR_THE_MODEL: &str = "Note from Biorouter, not from the assistant: ";
const STOPPED: &str = "Biorouter stopped while 2 tool calls were running: `developer__shell`. ";
const ENDED: &str = "this turn ended while 2 tool calls were running: `developer__shell`. ";
const NONE_RAN: &str = "Biorouter stopped before it finished this turn. No tool call was running \
                        then, and every call that ran is listed above.";

type Requests = Arc<Mutex<Vec<Value>>>;

/// A provider that answers [`RUN_ALL`], [`RUN_ONE`] and [`RUN_JOB`] with their commands, and
/// anything else with one word. It keeps the messages of every request that offers tools.
async fn provider() -> (String, Requests) {
    let requests = Requests::default();
    let kept = Arc::clone(&requests);
    let answer = move |axum::Json(request): axum::Json<Value>| {
        let kept = Arc::clone(&kept);
        async move { answer(&request, &kept) }
    };
    let router = axum::Router::new().route("/v1/chat/completions", axum::routing::post(answer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (endpoint, requests)
}

fn answer(request: &Value, kept: &Requests) -> axum::response::Response {
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    let asked = messages
        .last()
        .filter(|last| last["role"] == "user" && request["tools"].is_array())
        .map(|last| last["content"].to_string())
        .unwrap_or_default();
    if request["tools"].is_array() {
        kept.lock().unwrap().push(Value::Array(messages));
    }
    let shell = |command: &str, background: bool| {
        let arguments = json!({"command": command, "background": background});
        ("developer__shell", arguments)
    };
    let commands = if asked.contains(NEXT) {
        vec![]
    } else if asked.contains(RUN_ALL) {
        vec![shell(BACKGROUND, true), shell(FOREGROUND, false)]
    } else if asked.contains(RUN_ONE) {
        vec![shell(LEFT, true)]
    } else if asked.contains(RUN_JOB) {
        let arguments = json!({"code": JOB, "tool_graph": [], "_biorouter_background": true});
        vec![("code_execution__execute_code", arguments)]
    } else {
        vec![]
    };
    let calls: Vec<Value> = commands
        .iter()
        .enumerate()
        .map(|(index, (tool, arguments))| {
            json!({"index": index, "id": format!("call-{index}"), "type": "function",
                "function": {"name": tool, "arguments": arguments.to_string()}})
        })
        .collect();
    let (message, end) = if calls.is_empty() {
        (json!({"role": "assistant", "content": "done"}), "stop")
    } else {
        (
            json!({"role": "assistant", "tool_calls": calls}),
            "tool_calls",
        )
    };
    let usage = json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2});
    let mut body = json!({"id": "fixture", "created": 1, "model": "gpt-4o-mini", "usage": usage,
        "object": "chat.completion",
        "choices": [{"index": 0, "message": message, "finish_reason": end}]});
    if request["stream"] != true {
        return axum::Json(body).into_response();
    }
    body["object"] = json!("chat.completion.chunk");
    body["choices"] = json!([{"index": 0, "delta": message, "finish_reason": end}]);
    let events = format!("data: {body}\n\ndata: [DONE]\n\n");
    ([("content-type", "text/event-stream")], events).into_response()
}

/// Process groups this test started. Whatever is left of them is killed when it ends.
#[derive(Default)]
struct Started(Vec<i32>);

impl Drop for Started {
    fn drop(&mut self) {
        for group in &self.0 {
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
    }
}

fn runs(group: i32) -> bool {
    unsafe { libc::kill(-group, 0) == 0 }
}

async fn pid_in(file: &Path) -> i32 {
    let deadline = Instant::now() + STEP;
    loop {
        let pid = std::fs::read_to_string(file).ok();
        if let Some(pid) = pid.and_then(|pid| pid.trim().parse().ok()) {
            return pid;
        }
        assert!(Instant::now() < deadline, "no {}", file.display());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// One connection to `biorouter acp`. What it says is kept as text.
struct Client {
    say: tokio::sync::mpsc::UnboundedSender<String>,
    heard: tokio::sync::mpsc::UnboundedReceiver<String>,
    /// What it said before it answered.
    before_answers: String,
}

impl Client {
    fn stdio(child: &mut tokio::process::Child) -> Self {
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (hear, heard) = tokio::sync::mpsc::unbounded_channel();
        let mut stdin = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        // Holds stdin open for as long as the client lives, as an editor does.
        tokio::spawn(async move {
            while let Some(line) = said.recv().await {
                let _ = stdin.write_all(format!("{line}\n").as_bytes()).await;
            }
        });
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = hear.send(line);
            }
        });
        Self {
            say,
            heard,
            before_answers: String::new(),
        }
    }

    async fn socket(address: &str) -> Self {
        let url = format!("ws://{address}/?token={TOKEN}");
        let deadline = Instant::now() + STEP;
        let (mut write, mut read) = loop {
            match tokio_tungstenite::connect_async(&url).await {
                Ok((socket, _)) => break socket.split(),
                Err(error) => assert!(Instant::now() < deadline, "{error}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (hear, heard) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(line) = said.recv().await {
                let _ = write.send(Frame::text(line)).await;
            }
            let _ = write.close().await;
        });
        tokio::spawn(async move {
            while let Some(Ok(Frame::Text(text))) = read.next().await {
                let _ = hear.send(text.to_string());
            }
        });
        Self {
            say,
            heard,
            before_answers: String::new(),
        }
    }

    fn send(&self, id: u64, method: &str, params: Value) {
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.say.send(request.to_string()).unwrap();
    }

    async fn ask(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(id, method, params);
        self.answer(id).await
    }

    async fn answer(&mut self, id: u64) -> Value {
        let answered = async {
            loop {
                let line = self.heard.recv().await.expect("biorouter acp still runs");
                let message: Value = serde_json::from_str(&line).unwrap();
                if message["id"] == id && message.get("method").is_none() {
                    return message["result"].clone();
                }
                self.before_answers.push_str(&line);
            }
        };
        let answer = tokio::time::timeout(STEP, answered).await;
        answer.unwrap_or_else(|_| panic!("no answer to {id}"))
    }

    async fn initialize(&mut self) {
        let start = json!({"protocolVersion": 1, "clientCapabilities": {}});
        self.ask(1, "initialize", start).await;
    }
}

/// The folders of one test, and the provider every process of it uses.
struct Place {
    _scratch: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
    folder: PathBuf,
    endpoint: String,
    requests: Requests,
}

/// One `biorouter acp` and the client that talks to it.
struct Server {
    child: tokio::process::Child,
    group: i32,
    client: Client,
}

impl Place {
    async fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let (home, root) = (scratch.path().join("home"), scratch.path().join("root"));
        let folder = scratch.path().join("chat");
        for path in [&home, &folder, &root.join("config"), &root.join("data")] {
            std::fs::create_dir_all(path).unwrap();
        }
        // The commands' names in the folder must not depend on a link such as macOS's /var.
        let folder = folder.canonicalize().unwrap();
        std::fs::write(
            root.join("config/config.yaml"),
            "extensions:\n  developer:\n    enabled: true\n    type: builtin\n    name: developer\n    display_name: Developer\n    description: Runs the commands\n    bundled: true\n    available_tools: []\n  code_execution:\n    enabled: false\n    type: platform\n    name: code_execution\n    description: Off\n    bundled: true\n    available_tools: []\n",
        )
        .unwrap();
        let (endpoint, requests) = provider().await;
        Self {
            _scratch: scratch,
            home,
            root,
            folder,
            endpoint,
            requests,
        }
    }

    async fn start(&self, socket: Option<&str>) -> Server {
        let mut command = self.command(env!("CARGO_BIN_EXE_biorouter").as_ref());
        command.arg("acp");
        if let Some(address) = socket {
            command.args(["--with-builtin", "developer", "--ws", address]);
        }
        Server::run(command, socket).await
    }

    fn command(&self, program: &Path) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(program);
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("BIOROUTER_PATH_ROOT", &self.root)
            .env("BIOROUTER_DISABLE_KEYRING", "true")
            .env("BIOROUTER_PROVIDER", "openai")
            .env("BIOROUTER_MODEL", "gpt-4o-mini")
            .env("BIOROUTER_MODE", "auto")
            .env("BIOROUTER_ACP_WS_TOKEN", TOKEN)
            .env("OPENAI_HOST", &self.endpoint)
            .env("OPENAI_API_KEY", "synthetic-loopback-key")
            .env("DO_NOT_TRACK", "1")
            .current_dir(&self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .process_group(0)
            .kill_on_drop(true);
        for key in ["PATH", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command
    }

    async fn new_chat(&self, server: &mut Server) -> String {
        let open = json!({"cwd": self.folder, "mcpServers": []});
        let opened = server.client.ask(2, "session/new", open).await;
        opened["sessionId"].as_str().expect("a chat").to_owned()
    }

    /// The group of the command that writes this file.
    async fn group_in(&self, file: &str) -> i32 {
        pid_in(&self.folder.join(file)).await
    }

    async fn rows(&self, chat: &str) -> Vec<Message> {
        let store = SessionManager::new(self.root.join("data"));
        let stored = store.get_session(chat, true).await.unwrap();
        store.close().await;
        stored.conversation.unwrap_or_default().messages().to_vec()
    }

    async fn last_row(&self, chat: &str) -> Message {
        self.rows(chat).await.pop().expect("a stored chat")
    }

    /// The person reads this sentence and not the model's note, in a client that opens the chat
    /// again and in an export of it.
    async fn the_person_reads_only(&self, sentence: &str, chat: &str) {
        let mut acp = self.start(None).await;
        self.load(&mut acp, chat).await;
        let mut export = self.command(env!("CARGO_BIN_EXE_biorouter").as_ref());
        export.args(["session", "export", "--session-id", chat]);
        let exported = export.output().await.unwrap();
        assert!(exported.status.success(), "{exported:?}");
        let exported = String::from_utf8(exported.stdout).unwrap();
        for read in [acp.client.before_answers, exported] {
            assert!(read.contains(RUN_ALL), "{read}");
            assert_eq!(read.matches(sentence).count(), 1, "{read}");
            assert!(!read.contains(FOR_THE_MODEL.trim()), "{read}");
        }
    }

    /// The store of the chats, opened past Biorouter.
    async fn store(&self) -> sqlx::SqliteConnection {
        let file = self.root.join("data/sessions/sessions.db");
        let options = sqlx::sqlite::SqliteConnectOptions::new().filename(file);
        sqlx::SqliteConnection::connect_with(&options)
            .await
            .unwrap()
    }

    /// Send [`NEXT`] to a chat whose turn of [`RUN_ALL`] ended early, and one message more. In
    /// both requests `note` stands between the two, once.
    async fn the_next_requests_have(&self, server: &mut Server, chat: &str, note: &str) {
        for (id, words) in [(3, NEXT), (4, "Thank you.")] {
            server
                .client
                .ask(id, "session/prompt", prompt(chat, words))
                .await;
            let requests = self.requests.lock().unwrap();
            let messages = requests.last().unwrap().as_array().unwrap();
            let at = |words: &str| -> Vec<usize> {
                let holds = |(at, message): (usize, &Value)| {
                    message.to_string().contains(words).then_some(at)
                };
                messages.iter().enumerate().filter_map(holds).collect()
            };
            let old = at(RUN_ALL);
            assert_eq!(old.len(), 1, "{messages:#?}");
            assert_eq!(at(note), [old[0] + 1], "{messages:#?}");
            assert_eq!(at(NEXT), [old[0] + 2], "{messages:#?}");
            assert_eq!(messages[old[0] + 1]["role"], "assistant");
        }
    }

    /// Open a stored chat. The turn of a client that went away can hold it a moment longer.
    async fn load(&self, server: &mut Server, chat: &str) {
        let deadline = Instant::now() + STEP;
        let open = json!({"sessionId": chat, "cwd": self.folder, "mcpServers": []});
        while server
            .client
            .ask(2, "session/load", open.clone())
            .await
            .is_null()
        {
            assert!(Instant::now() < deadline, "the chat stays busy");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

fn prompt(chat: &str, words: &str) -> Value {
    json!({"sessionId": chat, "prompt": [{"type": "text", "text": words}]})
}

fn free_address() -> String {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    free.local_addr().unwrap().to_string()
}

impl Server {
    async fn run(mut command: tokio::process::Command, socket: Option<&str>) -> Self {
        let mut child = command.spawn().unwrap();
        let group = i32::try_from(child.id().unwrap()).unwrap();
        let mut client = match socket {
            Some(address) => Client::socket(address).await,
            None => Client::stdio(&mut child),
        };
        client.initialize().await;
        Self {
            child,
            group,
            client,
        }
    }

    /// Tell it to end as Jupyter AI does, and wait as long as Jupyter AI waits.
    async fn tell_to_end(&mut self) {
        let told = Instant::now();
        for signal in [libc::SIGINT, libc::SIGTERM] {
            assert_eq!(unsafe { libc::kill(-self.group, signal) }, 0);
        }
        let ended = tokio::time::timeout(CLIENT_WAITS, self.child.wait()).await;
        let ended = ended.expect("the client would have killed it").unwrap();
        println!("ended after {:?}", told.elapsed());
        // As a shell reports a program that a signal ended.
        assert!(matches!(ended.code(), Some(130 | 143)), "{ended}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn told_to_end_during_a_turn(socket: Option<&str>) {
    let place = Place::new().await;
    let mut acp = place.start(socket).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client.send(3, "session/prompt", prompt(&chat, RUN_ALL));
    let foreground = place.group_in("foreground.pid").await;
    let background = place.group_in("background.pid").await;
    started.0.extend([foreground, background]);
    assert!(runs(foreground) && runs(background), "premise: both run");

    acp.tell_to_end().await;
    assert!(!runs(foreground), "the turn's own command still runs");
    assert!(!runs(background), "the background command still runs");

    // Nobody canceled the prompt, so the client must learn of the end from the process alone.
    while let Ok(line) = acp.client.heard.try_recv() {
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_ne!(message["id"], 3, "the prompt was answered: {message}");
    }
    let mut rows = place.rows(&chat).await;
    let person = rows.pop().unwrap();
    assert_eq!(person.as_concat_text(), TURN_CUT_OFF_NOTICE);
    assert!(person.is_user_visible() && !person.is_agent_visible());
    let model = rows.pop().unwrap();
    let note = model.as_concat_text();
    assert!(
        note.starts_with(&format!("{FOR_THE_MODEL}{STOPPED}")),
        "{note}"
    );
    assert!(model.is_agent_visible() && !model.is_user_visible());
    place
        .the_person_reads_only(TURN_CUT_OFF_NOTICE, &chat)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn over_stdio_the_commands_end_and_the_chat_says_so() {
    told_to_end_during_a_turn(None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn over_a_socket_the_commands_end_and_the_chat_says_so() {
    told_to_end_during_a_turn(Some(&free_address())).await;
}

/// The command counts as ended once its shell has, and the program it started still runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_that_outlives_its_shell_ends_too() {
    let place = Place::new().await;
    let mut acp = place.start(None).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client
        .ask(3, "session/prompt", prompt(&chat, RUN_ONE))
        .await;
    let left = place.group_in("left.pid").await;
    started.0.push(left);
    assert!(runs(left), "premise: it runs");

    acp.tell_to_end().await;
    assert!(!runs(left), "the program still runs");
    let last = place.last_row(&chat).await;
    assert_eq!(last.as_concat_text(), "done", "the turn had finished");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_kill_the_next_process_says_so_before_the_next_message() {
    let place = Place::new().await;
    let mut acp = place.start(None).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client.send(3, "session/prompt", prompt(&chat, RUN_ALL));
    started.0.push(place.group_in("foreground.pid").await);
    started.0.push(place.group_in("background.pid").await);
    acp.child.kill().await.unwrap();
    let last = place.last_row(&chat).await;
    assert!(last.as_concat_text().contains(RUN_ALL), "{last:?}");

    let mut acp = place.start(None).await;
    started.0.push(acp.group);
    place.load(&mut acp, &chat).await;
    place.the_next_requests_have(&mut acp, &chat, STOPPED).await;
    place
        .the_person_reads_only(TURN_CUT_OFF_NOTICE, &chat)
        .await;
}

/// Nobody answers whether the commands may run, and then the process is killed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_that_wait_for_approval_did_not_run() {
    let place = Place::new().await;
    let mut command = place.command(env!("CARGO_BIN_EXE_biorouter").as_ref());
    command.arg("acp").env("BIOROUTER_MODE", "approve");
    let mut acp = Server::run(command, None).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client.send(3, "session/prompt", prompt(&chat, RUN_ALL));
    let asked = async {
        while let Some(line) = acp.client.heard.recv().await {
            if line.contains("session/request_permission") {
                return;
            }
        }
        panic!("the server ended");
    };
    tokio::time::timeout(STEP, asked).await.expect("it asks");
    acp.child.kill().await.unwrap();

    let mut acp = place.start(None).await;
    started.0.push(acp.group);
    place.load(&mut acp, &chat).await;
    place
        .the_next_requests_have(&mut acp, &chat, NONE_RAN)
        .await;
    assert!(!place.folder.join("foreground.pid").exists(), "premise");
}

/// The store takes nothing while the process ends, as when another process writes to it for
/// long. Then the chat's next message brings the note, and the person sees it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_that_could_not_be_stored_in_time_comes_with_the_next_message() {
    let place = Place::new().await;
    let mut acp = place.start(None).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client.send(3, "session/prompt", prompt(&chat, RUN_ALL));
    started.0.push(place.group_in("foreground.pid").await);
    started.0.push(place.group_in("background.pid").await);

    let mut store = place.store().await;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut store)
        .await
        .unwrap();
    acp.tell_to_end().await;
    store.close().await.unwrap();
    let last = place.last_row(&chat).await;
    assert!(last.as_concat_text().contains(RUN_ALL), "premise: {last:?}");

    let mut acp = place.start(None).await;
    started.0.push(acp.group);
    place.load(&mut acp, &chat).await;
    place.the_next_requests_have(&mut acp, &chat, STOPPED).await;
    place
        .the_person_reads_only(TURN_CUT_OFF_NOTICE, &chat)
        .await;
}

/// The person cancels the prompt while its commands run, and the server goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canceled_prompt_names_its_commands_to_the_model() {
    let place = Place::new().await;
    let mut acp = place.start(None).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client.send(3, "session/prompt", prompt(&chat, RUN_ALL));
    started.0.push(place.group_in("foreground.pid").await);
    started.0.push(place.group_in("background.pid").await);
    let cancel = json!({"jsonrpc": "2.0", "method": "session/cancel",
        "params": {"sessionId": chat}});
    acp.client.say.send(cancel.to_string()).unwrap();
    assert_eq!(acp.client.answer(3).await["stopReason"], "cancelled");

    place.the_next_requests_have(&mut acp, &chat, ENDED).await;
    let last = place.requests.lock().unwrap().last().unwrap().to_string();
    assert_eq!(last.matches(TURN_STOPPED_NOTICE).count(), 1, "{last}");
    place
        .the_person_reads_only(TURN_STOPPED_NOTICE, &chat)
        .await;
}

/// The client goes away and the server goes on, so nobody may say that Biorouter stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_goes_away_ends_its_turn_and_not_biorouter() {
    let place = Place::new().await;
    let address = free_address();
    let mut acp = place.start(Some(&address)).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client.send(3, "session/prompt", prompt(&chat, RUN_ALL));
    let foreground = place.group_in("foreground.pid").await;
    let background = place.group_in("background.pid").await;
    started.0.extend([foreground, background]);

    acp.client = Client::socket(&address).await;
    acp.client.initialize().await;
    let gone = Instant::now() + STEP;
    while runs(foreground) {
        assert!(Instant::now() < gone, "the turn's own command still runs");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(runs(background), "the server and its background job go on");
    place.load(&mut acp, &chat).await;
    place.the_next_requests_have(&mut acp, &chat, ENDED).await;
    for row in place.rows(&chat).await {
        let text = row.as_concat_text();
        assert_ne!(text.trim(), TURN_CUT_OFF_NOTICE);
        assert!(!(text.contains(ENDED) && row.is_user_visible()), "{row:?}");
    }
}

/// What a chat needs to start background tool jobs. Only the daemon has it today.
struct Jobs;

#[async_trait::async_trait]
impl WorkspaceServices for Jobs {
    fn gui_attached(&self) -> bool {
        false
    }
    fn layout_snapshot(&self) -> Option<Value> {
        None
    }
    fn is_turn_active(&self, _: &str) -> bool {
        false
    }
    fn cancel_turn(&self, _: &str) -> Option<String> {
        None
    }
    fn begin_turn(
        &self,
        _: &str,
        _: tokio_util::sync::CancellationToken,
    ) -> Result<Box<dyn WorkspaceTurnLease>, String> {
        Err("not here".into())
    }
    async fn stop_agent(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn start_detached_turn(
        &self,
        _: &str,
        _: Message,
        _: DetachedTurnReach,
    ) -> Result<String, String> {
        Err("not here".into())
    }
    async fn start_session(
        &self,
        _: PathBuf,
        _: Option<Vec<String>>,
        _: Vec<String>,
        _: KbPrimaryChoice,
    ) -> Result<String, String> {
        Err("not here".into())
    }
    fn set_knowledge_bases(
        &self,
        _: &str,
        _: &[String],
        _: KbPrimaryChoice,
    ) -> Result<KbSelectionView, String> {
        Err("not here".into())
    }
    fn knowledge_selection(&self, _: &str) -> KbSelectionView {
        KbSelectionView::default()
    }
    async fn gui_command(&self, _: Value, _: bool) -> Result<Value, String> {
        Err("not here".into())
    }
}

/// The server of the test below, in a process of its own.
#[test]
fn serves_with_background_tool_jobs() {
    let Ok(address) = std::env::var(SERVES_AT) else {
        return;
    };
    biorouter::workspace_services::install(Arc::new(Jobs));
    let builtins = ["developer", "code_execution"].map(String::from).to_vec();
    // As `biorouter` starts it.
    biorouter::execution::runtime::build_agent_runtime()
        .unwrap()
        .block_on(biorouter_acp::server::run_ws(builtins, address))
        .unwrap();
}

/// Nobody cancels the job. It ends as it does when the process dies, and so does its command.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_background_tool_job_is_interrupted_and_not_cancelled() {
    let place = Place::new().await;
    let address = free_address();
    let mut command = place.command(&std::env::current_exe().unwrap());
    command
        .args(["--exact", "serves_with_background_tool_jobs"])
        .env(SERVES_AT, &address);
    let mut acp = Server::run(command, Some(&address)).await;
    let mut started = Started(vec![acp.group]);
    let chat = place.new_chat(&mut acp).await;
    acp.client
        .ask(3, "session/prompt", prompt(&chat, RUN_JOB))
        .await;
    let job = place.group_in("job.pid").await;
    started.0.push(job);
    assert!(runs(job), "premise: it runs");

    acp.tell_to_end().await;
    assert!(!runs(job), "the job's command still runs");
    let mut store = place.store().await;
    let states: Vec<String> = sqlx::query_scalar("SELECT state FROM background_tool_jobs")
        .fetch_all(&mut store)
        .await
        .unwrap();
    assert_eq!(states, ["interrupted"]);
    let last = serde_json::to_string(&place.last_row(&chat).await).unwrap();
    assert!(last.contains("Tool job interrupted"), "{last}");
}
