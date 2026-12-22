//! What a client is told while a chat works: how a turn ended, what an approval asks and offers,
//! what a tool did, and what happens to a message sent while another one runs.
//!
//! The client here speaks raw JSON, so these tests hold the wire and not the Rust types.

biorouter::sandbox_this_test_binary!();

use async_trait::async_trait;
use biorouter::config::BioRouterMode;
use biorouter::conversation::message::Message;
use biorouter::model::ModelConfig;
use biorouter::providers::base::{MessageStream, Provider, ProviderMetadata, ProviderUsage, Usage};
use biorouter::providers::errors::ProviderError;
use biorouter_acp::server::{serve, BioRouterAcpAgent, BioRouterAcpConfig};
use rmcp::model::{CallToolRequestParams, ErrorCode, ErrorData, Tool};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};
use tokio::sync::Semaphore;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

type Reply = Result<Vec<Message>, ProviderError>;

/// A model that answers from a list, one entry for each request, and then with "All done.".
struct Scripted {
    replies: Mutex<VecDeque<Reply>>,
    requests: Mutex<Vec<Vec<Message>>>,
    /// The instructions of the last request.
    system: Mutex<String>,
    /// A permit is taken before each answer, so a test can hold a turn open.
    answers: Semaphore,
}

impl Scripted {
    fn new(replies: Vec<Reply>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            requests: Mutex::default(),
            system: Mutex::default(),
            answers: Semaphore::new(1000),
        })
    }

    fn held(replies: Vec<Reply>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            requests: Mutex::default(),
            system: Mutex::default(),
            answers: Semaphore::new(0),
        })
    }

    fn sent(&self) -> String {
        serde_json::to_string(&*self.requests.lock().unwrap()).unwrap()
    }

    async fn asked(&self, times: usize) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while self.requests.lock().unwrap().len() < times {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the model was not asked");
    }
}

#[async_trait]
impl Provider for Scripted {
    async fn complete(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        Err(ProviderError::ExecutionError("only streams".into()))
    }

    async fn complete_with_model(
        &self,
        _model: &ModelConfig,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> Result<(Message, ProviderUsage), ProviderError> {
        self.complete(system, messages, tools).await
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    async fn stream(
        &self,
        system: &str,
        messages: &[Message],
        _tools: &[Tool],
    ) -> Result<MessageStream, ProviderError> {
        *self.system.lock().unwrap() = system.to_owned();
        self.requests.lock().unwrap().push(messages.to_vec());
        self.answers.acquire().await.unwrap().forget();
        let reply = self.replies.lock().unwrap().pop_front();
        let messages = reply.unwrap_or_else(|| Ok(vec![says("All done.")]))?;
        let usage = ProviderUsage::new("scripted".into(), Usage::new(Some(1), Some(1), Some(2)));
        let mut items: Vec<_> = messages
            .into_iter()
            .map(|message| Ok((Some(message), None, None)))
            .collect();
        items.push(Ok((None, Some(usage), None)));
        Ok(Box::pin(futures::stream::iter(items)))
    }

    fn get_model_config(&self) -> ModelConfig {
        ModelConfig::new_or_fail("scripted")
    }

    fn metadata() -> ProviderMetadata {
        ProviderMetadata::empty()
    }

    fn get_name(&self) -> &str {
        "scripted"
    }
}

fn says(text: &str) -> Message {
    Message::assistant().with_text(text)
}

fn calls(id: &str, tool: &str, arguments: Value) -> Reply {
    Ok(vec![Message::assistant().with_tool_request(
        id,
        Ok(CallToolRequestParams {
            name: tool.to_owned().into(),
            task: None,
            meta: None,
            arguments: arguments.as_object().cloned(),
        }),
    )])
}

/// The connection dropped while a signed reply was still sending a tool call. Biorouter asks again
/// once by itself, so a turn ends with this only after two of them.
fn dropped_connection() -> Reply {
    let id = "signed";
    Ok(vec![
        Message::assistant()
            .with_id(id)
            .with_thinking("The file is missing.", "signature"),
        Message::assistant()
            .with_id(id)
            .with_text("I will write the file."),
        Message::assistant().with_id(id).with_tool_request(
            "cut",
            Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                "The response stream ended before the tool call was complete.",
                Some(json!({"biorouterToolCallFailure": "incomplete_stream"})),
            )),
        ),
    ])
}

struct Client {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    requests: WriteHalf<DuplexStream>,
    /// Every `session/update`, in order.
    updates: Vec<Value>,
    /// Every permission request, in order, answered or not.
    asked: Vec<Value>,
    /// Answers by request id.
    answers: Vec<(Value, Value)>,
    session: String,
    folder: PathBuf,
    agent: Arc<BioRouterAcpAgent>,
    _dirs: Vec<tempfile::TempDir>,
}

impl Client {
    async fn open(provider: Arc<Scripted>, mode: BioRouterMode, builtins: &[&str]) -> Self {
        let (work, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let folder = work.path().canonicalize().unwrap();
        let agent = Arc::new(
            BioRouterAcpAgent::with_config(BioRouterAcpConfig {
                provider,
                builtins: builtins.iter().map(ToString::to_string).collect(),
                work_dir: folder.clone(),
                data_dir: data.path().into(),
                config_dir: data.path().into(),
                biorouter_mode: mode,
                extensions: vec![],
            })
            .await
            .unwrap(),
        );
        let mut client = Self::connect(agent, folder, vec![work, data]);
        client.new_chat(json!([])).await;
        client
    }

    async fn new_chat(&mut self, servers: Value) {
        let params = json!({"cwd": self.folder, "mcpServers": servers});
        let opened = self.request("session/new", params).await;
        self.session = opened["sessionId"].as_str().unwrap().to_owned();
    }

    fn connect(
        agent: Arc<BioRouterAcpAgent>,
        folder: PathBuf,
        dirs: Vec<tempfile::TempDir>,
    ) -> Self {
        let (client, server) = tokio::io::duplex(1 << 20);
        let (read, write) = tokio::io::split(server);
        tokio::spawn(serve(agent.clone(), read.compat(), write.compat_write()));
        let (read, requests) = tokio::io::split(client);
        Self {
            lines: BufReader::new(read).lines(),
            requests,
            updates: Vec::new(),
            asked: Vec::new(),
            answers: Vec::new(),
            session: String::new(),
            folder,
            agent,
            _dirs: dirs,
        }
    }

    async fn write(&mut self, message: Value) {
        self.requests
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn send(&mut self, id: impl Into<Value>, method: &str, params: Value) {
        let id = id.into();
        self.write(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
    }

    /// Send words without waiting for the turn.
    async fn say(&mut self, id: &str, text: &str) {
        let prompt = json!([{"type": "text", "text": text}]);
        let session = self.session.clone();
        self.send(
            id,
            "session/prompt",
            json!({"sessionId": session, "prompt": prompt}),
        )
        .await;
    }

    async fn stop(&mut self) {
        let params = json!({"sessionId": self.session});
        self.write(json!({"jsonrpc": "2.0", "method": "session/cancel", "params": params}))
            .await;
    }

    async fn answer(&mut self, permission: &Value, outcome: Value) {
        self.write(
            json!({"jsonrpc": "2.0", "id": permission["id"], "result": {"outcome": outcome}}),
        )
        .await;
    }

    async fn choose(&mut self, permission: &Value, option: &str) {
        self.answer(
            permission,
            json!({"outcome": "selected", "optionId": option}),
        )
        .await;
    }

    async fn read(&mut self) {
        let line = tokio::time::timeout(Duration::from_secs(60), self.lines.next_line())
            .await
            .unwrap_or_else(|_| panic!("nothing arrived; so far: {:#?}", self.updates))
            .unwrap()
            .expect("the connection closed");
        let message: Value = serde_json::from_str(&line).unwrap();
        match message["method"].as_str() {
            Some("session/update") => self.updates.push(message["params"]["update"].clone()),
            Some("session/request_permission") => self.asked.push(message),
            Some(other) => panic!("unexpected {other}"),
            None => self.answers.push((message["id"].clone(), message)),
        }
    }

    /// The result of request `id`.
    async fn result(&mut self, id: impl Into<Value>) -> Value {
        let id = id.into();
        loop {
            if let Some(at) = self
                .answers
                .iter()
                .position(|(answered, _)| *answered == id)
            {
                let (_, message) = self.answers.remove(at);
                assert!(message["error"].is_null(), "{message}");
                return message["result"].clone();
            }
            self.read().await;
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.send(method, method, params).await;
        self.result(method).await
    }

    async fn turn(&mut self, text: &str) -> Value {
        self.say("turn", text).await;
        self.result("turn").await
    }

    /// The next approval the client is asked for.
    async fn permission(&mut self) -> Value {
        let seen = self.asked.len();
        while self.asked.len() == seen {
            self.read().await;
        }
        self.asked[seen].clone()
    }

    /// All the words Biorouter said in the chat.
    fn words(&self) -> String {
        self.updates
            .iter()
            .filter(|update| update["sessionUpdate"] == "agent_message_chunk")
            .filter_map(|update| update["content"]["text"].as_str())
            .collect()
    }

    fn row(&self, id: &str) -> Vec<&Value> {
        self.updates
            .iter()
            .filter(|update| update["toolCallId"] == id)
            .collect()
    }
}

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(16 * 1024 * 1024)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(180), test)
                .await
                .expect("the test did not finish");
        });
}

fn last(update: &[&Value], field: &str) -> Value {
    update
        .iter()
        .rev()
        .find_map(|update| update.get(field).cloned())
        .unwrap_or_default()
}

const END: &str = "org.biorouter/turn-end";

// Each extension here is a shell script.
#[cfg(unix)]
#[path = "client_view/extensions.rs"]
mod extensions;

// ---- How a turn ended ----

#[test]
fn a_turn_whose_connection_dropped_says_so_and_can_be_retried() {
    run(async {
        let provider = Scripted::new(vec![dropped_connection(), dropped_connection()]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &[]).await;
        let ended = client.turn("Write the file").await;
        provider.asked(2).await;
        assert_eq!(ended["stopReason"], "end_turn");
        let words = client.words();
        assert!(
            words.contains("cut off before it finished sending a tool call"),
            "the chat says nothing: {:#?}",
            client.updates
        );
        assert!(words.contains("Biorouter tried twice"), "{words}");
        assert_eq!(words.matches("cut off").count(), 1, "{words}");
        // An earlier step of a turn may have written a file.
        assert!(!words.contains("Nothing was"), "{words}");
        assert!(
            client
                .row("cut")
                .iter()
                .all(|update| update["status"] == "failed"),
            "{:#?}",
            client.updates
        );
        assert_eq!(
            ended["_meta"][END],
            json!({"outcome": "failed", "code": "signed_stream_truncated", "retryable": true})
        );
        // The next turn is an ordinary one.
        let ended = client.turn("Try again").await;
        assert_eq!(ended, json!({"stopReason": "end_turn"}));
        assert!(client.words().ends_with("All done."));
    });
}

#[test]
fn a_dropped_connection_that_is_asked_again_ends_like_any_other_turn() {
    run(async {
        let provider = Scripted::new(vec![dropped_connection()]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &[]).await;
        let ended = client.turn("Write the file").await;
        provider.asked(2).await;
        assert_eq!(ended, json!({"stopReason": "end_turn"}));
        // A client keeps what it was shown of the reply that was cut. The row of the call that did
        // not run stands between that and the next reply, so their words do not run together.
        let shown: Vec<_> = client
            .updates
            .iter()
            .filter(|update| {
                update["sessionUpdate"] == "agent_message_chunk" || update["toolCallId"].is_string()
            })
            .map(|update| match update["content"]["text"].as_str() {
                Some(words) => words,
                None => update["status"].as_str().unwrap(),
            })
            .collect();
        assert_eq!(shown, ["I will write the file.", "failed", "All done."]);
    });
}

#[test]
fn a_provider_failure_is_said_once() {
    run(async {
        let failure = "the invented account is not signed in";
        let provider = Scripted::new(vec![Err(ProviderError::Authentication(failure.into()))]);
        let mut client = Client::open(provider, BioRouterMode::Auto, &[]).await;
        let ended = client.turn("Hello").await;
        assert_eq!(ended["_meta"][END]["code"], "provider_failure");
        assert_eq!(ended["_meta"][END]["retryable"], false);
        assert_eq!(
            client.words().matches(failure).count(),
            1,
            "{}",
            client.words()
        );
    });
}

#[test]
fn a_notice_reaches_the_chat_live_and_when_it_is_opened_again() {
    run(async {
        let mut client = Client::open(Scripted::new(vec![]), BioRouterMode::Auto, &[]).await;
        client.turn("Hello").await;
        client.turn("/effort").await;
        let live = client.words();
        assert!(live.contains("effort"), "{live}");

        let mut again = Client::connect(client.agent.clone(), client.folder.clone(), vec![]);
        again
            .request(
                "session/load",
                json!({"sessionId": client.session, "cwd": client.folder, "mcpServers": []}),
            )
            .await;
        assert!(again.words().contains("effort"), "{}", again.words());
    });
}

// ---- Approvals ----

#[test]
fn an_approval_shows_the_input_before_it_asks() {
    run(async {
        let arguments = json!({"command": "write", "path": "table.csv", "file_text": "a,b\n1,2\n"});
        let provider = Scripted::new(vec![calls(
            "one",
            "developer__text_editor",
            arguments.clone(),
        )]);
        let mut client = Client::open(provider, BioRouterMode::Approve, &["developer"]).await;
        client.say("turn", "Write it").await;
        let asked = client.permission().await;
        let shown = client.row("one");
        assert_eq!(last(&shown, "rawInput"), arguments, "{shown:#?}");
        assert_eq!(
            last(&shown, "title"),
            "Needs approval: Developer: Text Editor"
        );
        let request = &asked["params"];
        assert_eq!(request["toolCall"]["toolCallId"], "one");
        assert_eq!(request["toolCall"]["rawInput"], arguments);
        let names: Vec<_> = request["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "Allow once",
                "Decline",
                "Always allow Developer: Text Editor (all chats)",
                "Never allow Developer: Text Editor (all chats)"
            ]
        );
        client.choose(&asked, "allow_once").await;
        client.result("turn").await;
        assert_eq!(
            last(&client.row("one"), "title"),
            "Developer: Text Editor",
            "the finished row no longer asks"
        );
        assert_eq!(
            std::fs::read_to_string(client.folder.join("table.csv")).unwrap(),
            "a,b\n1,2\n"
        );
    });
}

#[test]
fn an_approval_raised_by_a_check_gives_its_reason_and_offers_no_lasting_answer() {
    run(async {
        let command = "touch /etc/example.conf";
        let provider = Scripted::new(vec![calls(
            "one",
            "developer__shell",
            json!({"command": command}),
        )]);
        let mut client = Client::open(provider, BioRouterMode::Auto, &["developer"]).await;
        client.say("turn", "Add the setting").await;
        let asked = client.permission().await;
        let kinds: Vec<_> = asked["params"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["allow_once", "reject_once"]);
        let title = last(&client.row("one"), "title");
        let title = title.as_str().unwrap();
        assert!(
            title.starts_with("Needs approval: Developer: Shell. ") && !title.contains('🔒'),
            "{title}"
        );
        assert_eq!(last(&client.row("one"), "rawInput")["command"], command);
        client.choose(&asked, "reject_once").await;
        client.result("turn").await;
    });
}

#[test]
fn an_answer_the_card_did_not_offer_is_reported_and_runs_nothing() {
    run(async {
        let arguments = json!({"command": "write", "path": "table.csv", "file_text": "x"});
        let provider = Scripted::new(vec![calls("one", "developer__text_editor", arguments)]);
        let mut client = Client::open(provider, BioRouterMode::Approve, &["developer"]).await;
        client.say("turn", "Write it").await;
        let asked = client.permission().await;
        client.choose(&asked, "yes, always").await;
        client.result("turn").await;
        assert!(
            client.words().contains("did not recognize the answer"),
            "{}",
            client.words()
        );
        assert!(!client.folder.join("table.csv").exists());
    });
}

#[test]
fn a_step_inside_a_script_asks_on_a_row_of_its_own() {
    run(async {
        let code = "import { text_editor } from \"developer\";\n\
                    text_editor({ command: \"write\", path: \"made.txt\", file_text: \"x\" });\n\
                    record_result(\"finished\");";
        let provider = Scripted::new(vec![calls(
            "script",
            "code_execution__execute_code",
            json!({"code": code, "tool_graph": []}),
        )]);
        let mut client = Client::open(
            provider,
            BioRouterMode::Approve,
            &["code_execution", "developer"],
        )
        .await;
        client.say("turn", "Run it").await;

        let script = client.permission().await;
        assert_eq!(script["params"]["toolCall"]["toolCallId"], "script");
        let shown = last(&client.row("script"), "rawInput");
        assert_eq!(shown["code"], code, "the script is shown whole");
        assert!(
            shown.as_object().unwrap().values().all(|v| !v.is_array()),
            "a list would make a client print the script on one line: {shown}"
        );
        client.choose(&script, "allow_once").await;

        let step = client.permission().await;
        let id = step["params"]["toolCall"]["toolCallId"]
            .as_str()
            .unwrap()
            .to_owned();
        let announced = client.row(&id);
        assert_eq!(announced[0]["sessionUpdate"], "tool_call", "{announced:#?}");
        assert_eq!(announced[0]["rawInput"]["file_text"], "x");
        client.choose(&step, "allow_once").await;
        client.result("turn").await;

        let row = client.row(&id);
        assert_eq!(last(&row, "status"), "completed");
        assert_eq!(last(&row, "title"), "Allowed: Developer: Text Editor");
        let done = client.row("script");
        let output = last(&done, "rawOutput");
        let output = output.as_str().unwrap();
        assert!(
            output.starts_with("Steps (1):\n- Developer: Text Editor (made.txt)"),
            "{output}"
        );
        assert!(output.contains("finished"), "{output}");
        assert_eq!(last(&done, "locations"), json!([{"path": "made.txt"}]));
    });
}

#[test]
fn a_script_says_which_steps_were_not_run_and_which_failed() {
    run(async {
        let outside = tempfile::tempdir().unwrap();
        let notes = outside.path().canonicalize().unwrap().join("notes.txt");
        std::fs::write(&notes, "invented").unwrap();
        let code = format!(
            "import {{ text_editor }} from \"developer\";\n\
             for (const path of [\".env\", {}, \"missing.txt\"]) {{\n\
               try {{ text_editor({{ command: \"view\", path }}); }} catch (e) {{}}\n\
             }}\n\
             text_editor({{ command: \"write\", path: \"made.txt\", file_text: \"x\" }});\n\
             record_result(\"finished\");",
            json!(notes)
        );
        let provider = Scripted::new(vec![calls(
            "script",
            "code_execution__execute_code",
            json!({"code": code, "tool_graph": []}),
        )]);
        let mut client = Client::open(
            provider,
            BioRouterMode::Auto,
            &["code_execution", "developer"],
        )
        .await;
        std::fs::write(client.folder.join(".env"), "NAME=protectedwords").unwrap();
        client.turn("Run it").await;
        assert!(client.asked.is_empty(), "{:#?}", client.asked);

        let done = client.row("script");
        assert_eq!(last(&done, "status"), "completed");
        let output = last(&done, "rawOutput");
        let output = output.as_str().unwrap();
        let steps = format!(
            "Steps (4):\n\
             - Developer: Text Editor (.env), not run: not allowed\n\
             - Developer: Text Editor ({}), not run: not approved\n\
             - Developer: Text Editor (missing.txt), failed\n\
             - Developer: Text Editor (made.txt)",
            notes.display()
        );
        assert!(output.starts_with(&steps), "{output}\n\nexpected\n{steps}");
        assert_eq!(
            last(&done, "locations"),
            json!([{"path": "missing.txt"}, {"path": "made.txt"}])
        );
    });
}

#[test]
fn a_step_that_was_declined_is_listed_as_not_approved() {
    run(async {
        let code = "import { text_editor } from \"developer\";\n\
                    try {\n\
                      text_editor({ command: \"write\", path: \"made.txt\", file_text: \"x\" });\n\
                    } catch (e) {}\n\
                    record_result(\"finished\");";
        let provider = Scripted::new(vec![calls(
            "script",
            "code_execution__execute_code",
            json!({"code": code, "tool_graph": []}),
        )]);
        let mut client = Client::open(
            provider,
            BioRouterMode::Approve,
            &["code_execution", "developer"],
        )
        .await;
        client.say("turn", "Run it").await;
        let script = client.permission().await;
        client.choose(&script, "allow_once").await;
        let step = client.permission().await;
        client.choose(&step, "reject_once").await;
        client.result("turn").await;

        let done = client.row("script");
        let output = last(&done, "rawOutput");
        let output = output.as_str().unwrap();
        assert!(
            output.starts_with(
                "Steps (1):\n- Developer: Text Editor (made.txt), not run: not approved"
            ),
            "{output}"
        );
        assert!(!client.folder.join("made.txt").exists());
    });
}

#[test]
fn a_folder_outside_the_project_is_refused_at_once_with_what_to_do() {
    run(async {
        let outside = tempfile::tempdir().unwrap();
        let file = outside.path().canonicalize().unwrap().join("notes.txt");
        std::fs::write(&file, "invented").unwrap();
        let provider = Scripted::new(vec![calls(
            "one",
            "developer__text_editor",
            json!({"command": "view", "path": file}),
        )]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &["developer"]).await;
        client.turn("Read it").await;
        assert!(client.asked.is_empty(), "{:#?}", client.asked);
        let row = client.row("one");
        assert_eq!(last(&row, "status"), "failed");
        let shown = last(&row, "rawOutput");
        let shown = shown.as_str().unwrap_or_default();
        assert!(
            shown.contains("cannot approve") && shown.contains(client.folder.to_str().unwrap()),
            "{shown}"
        );
        assert!(
            provider.sent().contains("cannot approve"),
            "the model is told as well"
        );
    });
}

// ---- What a tool did ----

#[test]
fn a_finished_call_shows_its_tool_its_file_and_its_output_but_not_the_command() {
    run(async {
        let provider = Scripted::new(vec![
            calls(
                "shell",
                "developer__shell",
                json!({"command": "echo $((40 + 2)) # aside"}),
            ),
            calls(
                "file",
                "developer__text_editor",
                json!({"command": "write", "path": "table.csv", "file_text": "private words"}),
            ),
        ]);
        let mut client = Client::open(provider, BioRouterMode::Auto, &["developer"]).await;
        client.turn("Work").await;

        let shell = client.row("shell");
        assert_eq!(shell[0]["kind"], "execute");
        assert_eq!(last(&shell, "title"), "Developer: Shell");
        assert_eq!(last(&shell, "status"), "completed");
        let output = last(&shell, "rawOutput");
        assert!(output.as_str().unwrap().contains("42"), "{output}");

        let file = client.row("file");
        assert_eq!(file[0]["kind"], "edit");
        assert_eq!(file[0]["locations"], json!([{"path": "table.csv"}]));
        assert_eq!(file[0]["rawInput"], json!({"path": "table.csv"}));

        let calls = serde_json::to_string(&(shell, file)).unwrap();
        assert!(!calls.contains("aside"), "{calls}");
    });
}

/// A client may open what it finds in `locations`, so a path the first message leaves out stays
/// out when the call ends.
#[test]
fn a_path_that_cannot_be_shown_is_not_a_location_when_the_call_ends() {
    let shown = "notes 1.csv";
    let hidden = [
        "a\u{200b}b.csv".to_owned(),
        "a\u{202e}vsc.exe".to_owned(),
        "https://host.example/a.csv".to_owned(),
        format!("{}{}.csv", "AKIA", "FAKEFAKEFAKE0000"),
    ];
    run(async {
        let paths = std::iter::once(shown).chain(hidden.iter().map(String::as_str));
        let replies = paths.enumerate().map(|(n, path)| {
            let arguments = json!({"command": "write", "path": path, "file_text": "x"});
            calls(&format!("call-{n}"), "developer__text_editor", arguments)
        });
        let provider = Scripted::new(replies.collect());
        let mut client = Client::open(provider, BioRouterMode::Auto, &["developer"]).await;
        client.turn("Work").await;

        let row = client.row("call-0");
        assert_eq!(last(&row, "status"), "completed");
        assert_eq!(last(&row, "locations"), json!([{"path": shown, "line": 1}]));
        for (n, path) in hidden.iter().enumerate() {
            let row = client.row(&format!("call-{}", n + 1));
            let status = last(&row, "status");
            assert!(status == "completed" || status == "failed", "{row:#?}");
            assert_eq!(
                row[0]["rawInput"],
                json!({"path": "[redacted]"}),
                "{path:?}"
            );
            for update in row {
                assert!(update.get("locations").is_none(), "{path:?}: {update:#}");
            }
        }
    });
}

#[test]
fn a_call_the_model_sent_badly_is_closed_at_once_without_its_diagnostics() {
    run(async {
        let provider = Scripted::new(vec![Ok(vec![Message::assistant().with_tool_request(
            "one",
            Err(ErrorData::invalid_params(
                "could not read private words",
                None,
            )),
        )])]);
        let mut client = Client::open(provider, BioRouterMode::Auto, &["developer"]).await;
        client.turn("Work").await;
        let row = client.row("one");
        assert_eq!(row[0]["status"], "failed", "{row:#?}");
        assert_eq!(row[0]["title"], "Tool call not accepted");
        assert!(row[0]["content"].to_string().contains("nothing ran"));
        assert!(row
            .iter()
            .all(|update| !update.to_string().contains("private words")));
    });
}

#[test]
fn a_call_that_could_not_run_says_why() {
    run(async {
        let provider = Scripted::new(vec![calls("one", "developer__no_such_tool", json!({}))]);
        let mut client = Client::open(provider, BioRouterMode::Auto, &["developer"]).await;
        client.turn("Work").await;
        let row = client.row("one");
        assert_eq!(last(&row, "status"), "failed");
        let why = last(&row, "rawOutput");
        assert!(why.as_str().is_some_and(|why| !why.is_empty()), "{row:#?}");
    });
}

#[test]
fn no_tool_that_only_the_app_can_finish_is_offered() {
    run(async {
        let client = Client::open(
            Scripted::new(vec![]),
            BioRouterMode::Auto,
            &["code_execution", "developer"],
        )
        .await;
        let tools = client.agent.list_tool_names(&client.session).await;
        assert!(tools.iter().any(|tool| tool == "code_execution__wait_for"));
        assert!(
            !tools.iter().any(|tool| tool.ends_with("watch_job")),
            "nothing resumes this chat when a watched job ends: {tools:?}"
        );
        assert!(
            !tools.iter().any(|tool| tool.ends_with("start_transfer")),
            "a transfer started here ends before its first page: {tools:?}"
        );
        // A transfer that the chat made in the app can still be read.
        assert!(tools
            .iter()
            .any(|tool| tool == "code_execution__transfer_status"));
    });
}

// ---- Attachments ----

#[test]
fn a_protected_or_large_attachment_is_left_out_and_the_chat_says_so() {
    run(async {
        let provider = Scripted::new(vec![]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &[]).await;
        let mut prompt = vec![json!({"type": "text", "text": "Summarize these"})];
        for (name, contents) in [
            (".env", "NAME=protectedwords".to_owned()),
            ("large.csv", "largewords,".repeat(60_000)),
            ("small.csv", "smallwords".to_owned()),
        ] {
            let path = client.folder.join(name);
            std::fs::write(&path, contents).unwrap();
            let uri = url::Url::from_file_path(&path).unwrap().to_string();
            prompt.push(json!({"type": "resource_link", "name": name, "uri": uri}));
        }
        let session = client.session.clone();
        client
            .request(
                "session/prompt",
                json!({"sessionId": session, "prompt": prompt}),
            )
            .await;
        let sent = provider.sent();
        assert!(sent.contains("smallwords"));
        assert!(!sent.contains("protectedwords") && !sent.contains("largewords"));
        let words = client.words();
        assert!(words.contains("protected file"), "{words}");
        assert!(words.contains("larger than 400 KB"), "{words}");
        assert!(
            sent.contains("larger than 400 KB"),
            "the model is told as well"
        );
    });
}

// ---- A message sent while another one runs ----

#[test]
fn a_message_sent_during_a_turn_waits_and_then_runs() {
    run(async {
        let provider = Scripted::held(vec![Ok(vec![says("First answer.")])]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &[]).await;
        client.say("first", "One").await;
        provider.asked(1).await;
        client.say("second", "Two").await;
        // The reader is free while the second message waits.
        client
            .request("initialize", json!({"protocolVersion": 1}))
            .await;
        assert!(client.answers.is_empty(), "{:?}", client.answers);
        assert_eq!(provider.requests.lock().unwrap().len(), 1);

        provider.answers.add_permits(2);
        let first = client.result("first").await;
        assert_eq!(first["stopReason"], "end_turn");
        let second = client.result("second").await;
        assert_eq!(second["stopReason"], "end_turn");
        assert!(client.words().contains("First answer.") && client.words().ends_with("All done."));
        let requests = provider.requests.lock().unwrap();
        let last = serde_json::to_string(requests.last().unwrap()).unwrap();
        assert!(
            last.find("First answer.").unwrap() < last.find("Two").unwrap(),
            "the second message follows the first answer: {last}"
        );
    });
}

#[test]
fn stop_ends_the_running_turn_and_the_waiting_messages() {
    run(async {
        let provider = Scripted::held(vec![]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &[]).await;
        client.say("first", "One").await;
        provider.asked(1).await;
        client.say("second", "Two").await;
        client.say("third", "Three").await;
        client.stop().await;
        for id in ["first", "second", "third"] {
            assert_eq!(client.result(id).await["stopReason"], "cancelled", "{id}");
        }
        provider.answers.add_permits(10);
        client.turn("Four").await;
        let sent = provider.sent();
        assert!(!sent.contains("Two") && !sent.contains("Three"), "{sent}");
        assert!(sent.contains("Four"));
    });
}

#[test]
fn more_messages_than_a_chat_holds_are_refused() {
    run(async {
        let provider = Scripted::held(vec![]);
        let mut client = Client::open(provider.clone(), BioRouterMode::Auto, &[]).await;
        client.say("running", "One").await;
        provider.asked(1).await;
        for n in 0..9 {
            client.say(&format!("waiting-{n}"), "More").await;
        }
        while client.answers.is_empty() {
            client.read().await;
        }
        let (id, answer) = client.answers.remove(0);
        assert_eq!(id, "waiting-8");
        assert_eq!(answer["error"]["data"], "Session busy");
        client.stop().await;
        assert_eq!(client.result("waiting-7").await["stopReason"], "cancelled");
    });
}
