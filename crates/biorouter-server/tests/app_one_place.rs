//! One conversation of an application is one place, over the daemon's real router and socket.
//!
//! The main chat, the chats of the profiles, the open pages and the shared state of one
//! conversation have one privacy level, and one turn runs in it at a time, on the model it was
//! started on. `docs/security/privacy-tiers.md` ("Applications") says it in full. The tests here
//! drive an application the way its page does and read what each model was sent.
//!
//! The models are real `ollama` providers that talk to a stand-in server in this process, so a
//! chat's row can always build its model again: `made:20b-cloud` is a public model, every other
//! name runs "on this computer" and is private. Nothing leaves the process.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use biorouter_server::state::AppState;
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as ClientMessage;

const SECRET: &str = "app-one-place-secret";
/// What the desktop sends with a click of the person. The daemon holds its digest.
const PERSON: &str = "app-one-place-person";
/// A public model: Ollama passes a cloud tag on to its own service.
const CLOUD: &str = "made:20b-cloud";
/// A private model, on this computer.
const HOME: &str = "homey";
/// The model a new chat gets when nothing names another. Private.
const HOUSE: &str = "house";
/// Long, because these tests share the computer with builds.
const PATIENCE: Duration = Duration::from_secs(120);

// ---------------------------------------------------------------------------------------------
// The stand-in for Ollama
// ---------------------------------------------------------------------------------------------

/// What an agent's model does with one request that offers it tools.
#[derive(Clone)]
enum Step {
    Say(String),
    Call(&'static str, Value),
}

/// The model of one agent of one application, found by a mark in the agent's own instructions.
/// Without a step it says "ok".
struct Script {
    steps: Mutex<VecDeque<(bool, Step)>>,
    asked: Semaphore,
    go: Semaphore,
}

impl Script {
    fn then(&self, step: Step) -> &Self {
        self.steps.lock().unwrap().push_back((false, step));
        self
    }

    /// The same, but the answer waits for [`Script::goes_on`].
    fn held(&self, step: Step) -> &Self {
        self.steps.lock().unwrap().push_back((true, step));
        self
    }

    /// Wait until a held request has arrived.
    async fn is_asked(&self) {
        in_time("the model is asked", self.asked.acquire())
            .await
            .unwrap()
            .forget();
    }

    fn goes_on(&self) {
        self.go.add_permits(1);
    }
}

fn says(text: &str) -> Step {
    Step::Say(text.to_string())
}

static SCRIPTS: LazyLock<Mutex<HashMap<String, Arc<Script>>>> = LazyLock::new(Mutex::default);
/// Every chat request: the model and the whole body.
static SENT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn script(mark: &str) -> Arc<Script> {
    let mut scripts = SCRIPTS.lock().unwrap();
    scripts
        .entry(mark.to_string())
        .or_insert_with(|| {
            Arc::new(Script {
                steps: Mutex::default(),
                asked: Semaphore::new(0),
                go: Semaphore::new(0),
            })
        })
        .clone()
}

/// The models that were sent a request with `text` in it, one entry for each request.
fn models_sent(text: &str) -> Vec<String> {
    models_of(text, |_| true)
}

/// The same, for the requests that `are` accepts.
fn models_of(text: &str, are: fn(&str) -> bool) -> Vec<String> {
    let sent = SENT.lock().unwrap();
    let with_text = sent
        .iter()
        .filter(|(_, body)| body.contains(text) && are(body));
    with_text.map(|(model, _)| model.clone()).collect()
}

/// A request of a turn. What the daemon asks on its own offers no tools.
fn of_a_turn(body: &str) -> bool {
    body.contains("\"tools\":[{")
}

/// The request that names a chat. It holds the first words of the person and leaves on its own,
/// some time after the turn has ended.
fn of_a_name(body: &str) -> bool {
    !of_a_turn(body) && body.contains("provide a concise description of this session")
}

/// The request that makes room in a long chat, which also leaves after the turn.
fn of_a_summary(body: &str) -> bool {
    !of_a_turn(body) && !of_a_name(body)
}

/// Wait until `count` requests for a name held `text`, and say which models got them. Only then
/// does it mean something that a model was not sent the text.
async fn models_that_name(text: &str, count: usize) -> Vec<String> {
    in_time(&format!("a name for {text:?}"), async {
        loop {
            let models = models_of(text, of_a_name);
            if models.len() >= count {
                return models;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
}

fn no_public_model_was_sent(text: &str) {
    let models = models_sent(text);
    assert!(
        !models.iter().any(|model| model.ends_with("cloud")),
        "a public model was sent {text:?}: {models:?}"
    );
}

async fn chat(body: String) -> axum::response::Response {
    use axum::response::IntoResponse;
    let request: Value = serde_json::from_str(&body).unwrap();
    let model = request["model"].as_str().unwrap_or_default().to_string();
    SENT.lock().unwrap().push((model.clone(), body.clone()));
    let offers_tools = request["tools"].as_array().is_some_and(|t| !t.is_empty());
    let script = offers_tools
        .then(|| {
            let scripts = SCRIPTS.lock().unwrap();
            let system = request["messages"][0]["content"]
                .as_str()
                .unwrap_or_default();
            let found = scripts.iter().find(|(mark, _)| system.contains(*mark));
            found.map(|(_, script)| script.clone())
        })
        .flatten();
    let step = script
        .as_ref()
        .and_then(|script| script.steps.lock().unwrap().pop_front());
    let message = match step {
        None => json!({"role": "assistant", "content": "ok"}),
        Some((held, step)) => {
            if held {
                let script = script.unwrap();
                script.asked.add_permits(1);
                script.go.acquire().await.unwrap().forget();
            }
            match step {
                Step::Say(text) => json!({"role": "assistant", "content": text}),
                Step::Call(name, arguments) => json!({
                    "role": "assistant", "content": "",
                    "tool_calls": [{"function": {"name": name, "arguments": arguments}}],
                }),
            }
        }
    };
    let line = |message: Value, done: bool| {
        json!({
            "model": model, "created_at": "2026-12-24T00:00:00Z", "message": message, "done": done,
            "done_reason": if done { "stop" } else { "" },
            "prompt_eval_count": body.len() / 4, "eval_count": 5,
        })
        .to_string()
    };
    let end = json!({"role": "assistant", "content": ""});
    let text = format!("{}\n{}\n", line(message, false), line(end, true));
    ([("content-type", "application/x-ndjson")], text).into_response()
}

/// Before `main`, so that no test sets the environment while another one reads it.
#[ctor::ctor]
fn a_stand_in_for_ollama_answers() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    std::env::set_var("OLLAMA_HOST", host);
    std::env::set_var("OLLAMA_NUM_CTX", "131072");
    std::env::set_var("BIOROUTER_PROVIDER", "ollama");
    std::env::set_var("BIOROUTER_MODEL", HOUSE);
    // A public and a private provider without a key, whatever the person who runs the tests has.
    std::env::remove_var("OPENROUTER_API_KEY");
    std::env::remove_var("VERSA_BEDROCK_ACCESS_KEY_ID");
    std::env::remove_var("VERSA_BEDROCK_SECRET_ACCESS_KEY");
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            use axum::routing::{get, post};
            let show = || async {
                axum::Json(json!({
                    "capabilities": ["completion", "tools"], "template": "",
                    "model_info": {"general.architecture": "made", "made.context_length": 131072},
                    "details": {"family": "made"},
                }))
            };
            let none = || async { axum::Json(json!({"models": []})) };
            let service = axum::Router::new()
                .route("/api/show", post(show))
                .route("/api/chat", post(chat))
                .route("/api/ps", get(none))
                .route("/api/tags", get(none))
                .layer(axum::extract::DefaultBodyLimit::disable());
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, service).await.unwrap();
        });
    });
}

// ---------------------------------------------------------------------------------------------
// The daemon, an application and its windows
// ---------------------------------------------------------------------------------------------

async fn in_time<T>(what: &str, wait: impl std::future::Future<Output = T>) -> T {
    match tokio::time::timeout(PATIENCE, wait).await {
        Ok(value) => value,
        Err(_) => panic!("not in time: {what}"),
    }
}

struct Daemon {
    addr: std::net::SocketAddr,
    state: Arc<AppState>,
}

/// One daemon and one runtime for the whole file, as in the shipped program: the store, the
/// agents and the page tokens are process-wide. An agent turn needs the daemon's own runtime,
/// whose worker stacks are larger than tokio's.
fn with_the_daemon<F: std::future::Future<Output = ()>>(body: impl FnOnce(&'static Daemon) -> F) {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    static DAEMON: tokio::sync::OnceCell<Daemon> = tokio::sync::OnceCell::const_new();
    let runtime =
        RUNTIME.get_or_init(|| biorouter::execution::runtime::build_agent_runtime().unwrap());
    runtime.block_on(async {
        let daemon = DAEMON
            .get_or_init(|| async {
                let digest = <sha2::Sha256 as sha2::Digest>::digest(PERSON.as_bytes());
                biorouter_server::auth::install_user_action_digest(Some(digest.into()));
                let state = AppState::new().await.unwrap();
                let routes = biorouter_server::routes::configure(state.clone(), SECRET.to_string())
                    .layer(axum::middleware::from_fn_with_state(
                        SECRET.to_string(),
                        biorouter_server::auth::check_token,
                    ));
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                tokio::spawn(async move {
                    let service =
                        routes.into_make_service_with_connect_info::<std::net::SocketAddr>();
                    let _ = axum::serve(listener, service).await;
                });
                Daemon { addr, state }
            })
            .await;
        body(daemon).await;
    });
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// An open page of an application.
struct Window {
    socket: Socket,
    ready: Value,
    /// What came before `ready` was answered and between the turns.
    seen: Vec<Value>,
}

impl Window {
    async fn next(&mut self) -> Option<Value> {
        loop {
            match self.socket.next().await {
                Some(Ok(ClientMessage::Text(text))) => {
                    return Some(serde_json::from_str(&text).unwrap())
                }
                Some(Ok(ClientMessage::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => {}
            }
        }
    }

    async fn sends(&mut self, frame: Value) {
        self.socket
            .send(ClientMessage::Text(frame.to_string().into()))
            .await
            .unwrap();
    }

    /// Every frame up to and with the first one `last` accepts.
    async fn until(&mut self, what: &str, last: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut frames = Vec::new();
        let waited = tokio::time::timeout(PATIENCE, async {
            loop {
                let Some(frame) = self.next().await else {
                    return false;
                };
                let found = last(&frame);
                frames.push(frame);
                if found {
                    return true;
                }
            }
        })
        .await;
        assert_eq!(waited, Ok(true), "{what}: {frames:?}");
        frames
    }

    /// Every frame up to the end of the turn that was started last.
    async fn turn(&mut self) -> Vec<Value> {
        self.until("the turn ends", |f| {
            f["type"] == "done" || f["type"] == "error"
        })
        .await
    }

    async fn says(&mut self, text: &str) -> Vec<Value> {
        self.sends(json!({"type": "prompt", "text": text})).await;
        self.turn().await
    }

    async fn asks(&mut self, profile: &str, text: &str) -> Vec<Value> {
        self.sends(json!({"type": "prompt", "text": text, "agent": profile}))
            .await;
        self.turn().await
    }

    /// `br.call(name, {route})`.
    async fn starts_a_call(&mut self, name: &str, route: &str) {
        self.sends(json!({
            "type": "call", "callId": name, "name": name, "args": {}, "route": route,
        }))
        .await;
    }

    fn main(&self) -> String {
        self.ready["sessionId"].as_str().unwrap().to_string()
    }

    /// Close the page, and wait until the daemon has saved its state and let it go.
    async fn closes(mut self) {
        let closed = async {
            let _ = self.socket.close(None).await;
            while let Some(Ok(_)) = self.socket.next().await {}
        };
        let closed = tokio::time::timeout(PATIENCE, closed).await;
        assert!(closed.is_ok(), "the daemon kept the page");
    }
}

/// An application of one test. `id` is also the mark of its main agent; the mark of a profile is
/// `id/profile`.
struct App {
    id: &'static str,
    daemon: &'static Daemon,
}

/// What the instructions of `agent` hold so that the stand-in finds its script.
fn mark(app: &str, agent: &str) -> String {
    format!("<<{app}/{agent}>>")
}

fn ollama(model: &str) -> Value {
    json!({"provider": "ollama", "model": model})
}

impl App {
    /// `agent` is the manifest's own block. Each `system_prompt` is written here.
    fn new(daemon: &'static Daemon, id: &'static str, mut agent: Value) -> Self {
        agent["system_prompt"] = json!(mark(id, "main"));
        let profiles = agent.pointer_mut("/orchestration/agents");
        for (name, profile) in profiles
            .and_then(Value::as_object_mut)
            .into_iter()
            .flatten()
        {
            profile["system_prompt"] = json!(mark(id, name));
        }
        let store = biorouter_mcp::agent_drafter::store::ArtifactStore::new(
            biorouter_mcp::agent_drafter::default_root(),
        );
        let page = "<!doctype html><html><head></head><body>app</body></html>";
        let mut manifest = store
            .create_with_id(
                id,
                id,
                "",
                biorouter_mcp::agent_drafter::store::ArtifactKind::Static,
                "index.html",
                &[("index.html".to_string(), page.to_string())],
            )
            .unwrap();
        manifest.agent = Some(serde_json::from_value(agent).unwrap());
        store.save_manifest(&manifest).unwrap();
        Self { id, daemon }
    }

    /// The model of the main agent or of a profile.
    fn model(&self, agent: &str) -> Arc<Script> {
        script(&mark(self.id, agent))
    }

    /// One load of the page: the token `serve_index` puts into it.
    async fn loads(&self) -> String {
        let page = client()
            .get(format!("http://{}/apps/{}/", self.daemon.addr, self.id))
            .header("X-Secret-Key", SECRET)
            .send()
            .await
            .unwrap();
        assert_eq!(page.status(), 200);
        let html = page.text().await.unwrap();
        let (_, rest) = html
            .split_once("\"wsToken\":\"")
            .expect("the page carries its socket token");
        rest.split_once('"').unwrap().0.to_string()
    }

    /// The socket of the load `token`, for the browser `client_id`.
    async fn dials(&self, token: &str, client_id: &str) -> Result<Window, WsError> {
        let (addr, id) = (self.daemon.addr, self.id);
        let mut request =
            format!("ws://{addr}/apps/{id}/agent?token={token}&client_id={client_id}")
                .into_client_request()
                .unwrap();
        request
            .headers_mut()
            .insert("X-Secret-Key", SECRET.parse().unwrap());
        let (socket, _) = tokio_tungstenite::connect_async(request).await?;
        Ok(Window {
            socket,
            ready: Value::Null,
            seen: Vec::new(),
        })
    }

    /// The same, once the page is ready.
    async fn connects(&self, token: &str, client_id: &str) -> Result<Window, WsError> {
        let mut window = self.dials(token, client_id).await?;
        window.seen = window
            .until("the page is ready", |frame| frame["type"] == "ready")
            .await;
        window.ready = window.seen.pop().unwrap();
        Ok(window)
    }

    /// The person opens the application, or loads its page again. It is always the same browser.
    async fn opens(&self) -> Window {
        let token = self.loads().await;
        self.connects(&token, "one-browser").await.unwrap()
    }

    /// The model and the level the chat's row has now.
    async fn row(&self, chat: &str) -> (String, bool) {
        let sessions = self.daemon.state.session_manager();
        let row = sessions.get_session(chat, false).await.unwrap();
        let model = row.model_config.map(|model| model.model_name);
        (
            model.unwrap_or_default(),
            row.privacy_tier == biorouter::privacy::SessionClassification::Private,
        )
    }

    /// A person makes the chat public in the desktop.
    async fn is_made_public(&self, chat: &str) {
        let addr = self.daemon.addr;
        let answer = client()
            .post(format!("http://{addr}/sessions/{chat}/declassify"))
            .header("X-Secret-Key", SECRET)
            .header("X-User-Action", PERSON)
            .json(&json!({"confirmation": null}))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 200);
        assert!(!self.row(chat).await.1);
    }

    /// A person gives the chat another model in the desktop.
    async fn is_given(&self, chat: &str, model: &str) -> anyhow::Result<()> {
        let agent = self.daemon.state.get_agent(chat.to_string()).await.unwrap();
        let model = biorouter::model::ModelConfig::new(model).unwrap();
        let model = biorouter::providers::create("ollama", model).await.unwrap();
        agent.update_provider(model, chat).await
    }
}

/// Straight to the loopback listener, whatever proxy the environment names.
fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn kinds(frames: &[Value]) -> Vec<&str> {
    let kinds = frames.iter().map(|frame| frame["type"].as_str());
    kinds.map(Option::unwrap_or_default).collect()
}

// ---------------------------------------------------------------------------------------------
// The model of a route belongs to its one turn
// ---------------------------------------------------------------------------------------------

/// `br.call(..., {route})` answers on the route's model. The chat keeps its own: the row names it
/// while the turn runs and after it, and the next turn runs on it, also when the page went away
/// in the middle.
#[test]
fn a_route_does_not_change_the_model_of_the_conversation() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-route",
            json!({
                "model": ollama(HOME),
                "orchestration": {"routes": {"fast": ollama(CLOUD)}},
            }),
        );
        let model = app.model("main");
        let mut page = app.opens().await;
        let main = page.main();

        model.held(says("quick"));
        page.starts_a_call("first-of-two", "fast").await;
        model.is_asked().await;
        assert_eq!(app.row(&main).await.0, HOME, "while the route's turn runs");
        model.goes_on();
        let frames = page.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        assert_eq!(models_of("first-of-two", of_a_turn), [CLOUD]);
        // What comes after the turn is the conversation's own again.
        assert_eq!(models_that_name("first-of-two", 1).await, [HOME]);

        // The second one is still running when its page goes away.
        model.held(says("never read"));
        page.starts_a_call("second-of-two", "fast").await;
        model.is_asked().await;
        drop(page);
        let mut page = app.opens().await;
        assert_eq!(page.main(), main);
        model.goes_on();
        page.says("bed four, after a route").await;
        assert_eq!(
            models_sent("bed four, after a route").first().unwrap(),
            HOME
        );
        models_that_name("bed four, after a route", 1).await;
        no_public_model_was_sent("bed four, after a route");
        assert_eq!(app.row(&main).await.0, HOME);
    });
}

/// `br.model.status()` names the model of the conversation, not the one a route borrowed.
#[test]
fn the_status_names_the_model_of_the_conversation() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-status",
            json!({
                "model": ollama(HOME),
                "orchestration": {"routes": {"fast": ollama(CLOUD)}},
            }),
        );
        let model = app.model("main");
        let mut page = app.opens().await;
        model.held(says("quick"));
        page.starts_a_call("status", "fast").await;
        model.is_asked().await;
        page.sends(json!({"type": "model_status"})).await;
        let frames = page
            .until("the status", |frame| frame["type"] == "model_status")
            .await;
        assert_eq!(frames.last().unwrap()["model"], HOME, "{frames:?}");
        model.goes_on();
        page.turn().await;
    });
}

/// The manifest names a public model and the conversation is private on a model of the person's
/// choice. The public one is refused, and the general default does not take its place either.
#[test]
fn a_refused_model_leaves_the_conversation_its_own() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-refused-pin",
            json!({"model": ollama(CLOUD)}),
        );
        let mut page = app.opens().await;
        let main = page.main();
        app.is_given(&main, HOME).await.unwrap();
        page.says("bed five").await;
        assert_eq!(app.row(&main).await, (HOME.to_string(), true));

        drop(page);
        let mut page = app.opens().await;
        assert_eq!(page.main(), main);
        assert_eq!(app.row(&main).await.0, HOME);
        page.says("bed five again").await;
        models_that_name("bed five again", 1).await;
        let models = models_sent("bed five again");
        assert!(models.iter().all(|model| model == HOME), "{models:?}");

        // A person made the chat public. Its page still holds private text, and the public model
        // could answer nothing there.
        app.is_made_public(&main).await;
        drop(page);
        let mut page = app.opens().await;
        assert_eq!(app.row(&main).await.0, HOME);
        let frames = page.says("bed five once more").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        assert_eq!(models_sent("bed five once more").first().unwrap(), HOME);
    });
}

/// The manifest names no model and a person chose a private one in the desktop. The next load
/// keeps it.
#[test]
fn a_private_model_of_the_persons_choice_survives_the_next_load() {
    with_the_daemon(|daemon| async move {
        let app = App::new(daemon, "one-place-chosen", json!({}));
        let page = app.opens().await;
        let main = page.main();
        assert_eq!(app.row(&main).await.0, HOUSE);
        app.is_given(&main, HOME).await.unwrap();
        drop(page);
        let page = app.opens().await;
        assert_eq!(page.main(), main);
        assert_eq!(app.row(&main).await.0, HOME);
    });
}

/// A profile that names no model runs on the main agent's own, also when the first one to ask it
/// was a turn of a route.
#[test]
fn a_profile_without_a_model_does_not_keep_the_one_of_a_route() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-profile-model",
            json!({
                "model": ollama(HOME),
                "orchestration": {
                    "routes": {"fast": ollama(CLOUD)},
                    "agents": {"critic": {}},
                },
            }),
        );
        let model = app.model("main");
        let mut page = app.opens().await;
        model.then(Step::Call(
            "appcontrol__consult",
            json!({"agent": "critic", "prompt": "is this right"}),
        ));
        page.starts_a_call("asks-the-critic", "fast").await;
        let frames = page.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        page.asks("critic", "bed six, for the critic").await;
        models_that_name("bed six, for the critic", 1).await;
        let models = models_sent("bed six, for the critic");
        assert_eq!(models.first().map(String::as_str), Some(HOME), "{models:?}");
        no_public_model_was_sent("bed six, for the critic");
    });
}

// ---------------------------------------------------------------------------------------------
// One turn at a time, on one level
// ---------------------------------------------------------------------------------------------

/// `appcontrol__ui_state` with something to keep.
fn paints(finding: &str) -> Step {
    Step::Call("appcontrol__ui_state", json!({"set": {"finding": finding}}))
}

fn reads_the_page() -> Step {
    Step::Call("appcontrol__ui_state", json!({}))
}

/// The page is told why nothing came: an `error` frame that ends the turn.
fn refusal(frames: &[Value]) -> &str {
    let error = frames.iter().find(|frame| frame["type"] == "error");
    let error = error.unwrap_or_else(|| panic!("nothing was refused: {frames:?}"));
    error["message"].as_str().unwrap()
}

impl App {
    /// A message of the desktop into `chat`. The answer comes when the turn has ended.
    async fn is_told(&self, chat: &str, text: &str) -> (reqwest::StatusCode, String) {
        let message = biorouter::conversation::message::Message::user().with_text(text);
        let answer = client()
            .post(format!("http://{}/reply", self.daemon.addr))
            .header("X-Secret-Key", SECRET)
            .header("X-User-Action", PERSON)
            .json(&json!({"session_id": chat, "user_message": message}))
            .send()
            .await
            .unwrap();
        (answer.status(), answer.text().await.unwrap())
    }

    /// "Add this message to the current turn" of the desktop.
    async fn is_steered(&self, chat: &str, text: &str) -> (reqwest::StatusCode, Value) {
        let answer = client()
            .post(format!("http://{}/interrupt", self.daemon.addr))
            .header("X-Secret-Key", SECRET)
            .header("X-User-Action", PERSON)
            .json(&json!({"session_id": chat, "text": text}))
            .send()
            .await
            .unwrap();
        (answer.status(), answer.json().await.unwrap())
    }

    /// The person deletes the chat in the desktop.
    async fn is_deleted(&self, chat: &str) {
        let answer = client()
            .delete(format!("http://{}/sessions/{chat}", self.daemon.addr))
            .header("X-Secret-Key", SECRET)
            .header("X-User-Action", PERSON)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 200);
    }

    /// A knowledge base with one page, `knowledge/note.md`.
    fn has_a_base(&self, base: &str, private: bool, note: &str) {
        let knowledge = &self.daemon.state.knowledge_service;
        knowledge.create_base(base, base, None).unwrap();
        if private {
            self.makes_private(base);
        }
        let page = knowledge.root().join(base).join("knowledge/note.md");
        std::fs::create_dir_all(page.parent().unwrap()).unwrap();
        std::fs::write(page, note).unwrap();
    }

    /// Under the lock of the folder that all bases of this process are in: another test may be
    /// creating one.
    fn makes_private(&self, base: &str) {
        let knowledge = &self.daemon.state.knowledge_service;
        let by_nobody = biorouter_mcp::knowledge::affiliation::CallerAffiliation::Unstated;
        knowledge
            .raise_tier_and_affiliation(base, true, &by_nobody)
            .unwrap();
    }
}

impl Window {
    /// `br.kb.page("knowledge/note.md")`.
    async fn reads_the_note(&mut self) -> Value {
        self.sends(json!({"type": "kb", "op": "page", "reqId": "note",
            "params": {"path": "knowledge/note.md"}}))
            .await;
        let mut frames = self
            .until("the base answers", |frame| frame["type"] == "kb_result")
            .await;
        frames.pop().unwrap()
    }
}

/// Two windows of one conversation. A public model answers in the first one while the second one
/// asks a private profile to draw. The profile starts when the first answer is done, and from
/// then on no public model answers in the conversation.
#[test]
fn a_public_answer_and_a_private_drawing_do_not_overlap() {
    with_the_daemon(|daemon| async move {
        const FINDING: &str = "the cohort has 412 people";
        let app = App::new(
            daemon,
            "one-place-two-windows",
            json!({
                "model": ollama(CLOUD),
                "orchestration": {"agents": {"renderer": {
                    "model": ollama(HOME), "capabilities": {"ui": {"worker_ui": true}},
                }}},
            }),
        );
        let mut first = app.opens().await;
        let mut second = app.opens().await;
        assert_eq!(first.main(), second.main());

        app.model("main").held(reads_the_page());
        app.model("renderer").then(paints(FINDING));
        first
            .sends(json!({"type": "prompt", "text": "what is on the page"}))
            .await;
        app.model("main").is_asked().await;
        second
            .sends(json!({"type": "prompt", "text": "draw the cohort", "agent": "renderer"}))
            .await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        let asked = models_sent("draw the cohort");
        app.model("main").goes_on();
        let answered = first.turn().await;
        let drawn = second.turn().await;
        assert!(asked.is_empty(), "the profile did not wait: {asked:?}");
        assert_eq!(kinds(&answered).last(), Some(&"done"), "{answered:?}");
        assert_eq!(kinds(&drawn).last(), Some(&"done"), "{drawn:?}");

        app.model("main").then(reads_the_page());
        let frames = second.says("and what does it show now").await;
        let why = refusal(&frames);
        assert!(why.contains("holds private text"), "{why}");
        assert_eq!(models_sent("and what does it show now").len(), 0);
        no_public_model_was_sent(FINDING);
    });
}

/// The desktop and a page of the application are two windows of one conversation as well.
#[test]
fn the_desktop_and_the_page_take_turns() {
    with_the_daemon(|daemon| async move {
        let app = App::new(daemon, "one-place-desktop", json!({"model": ollama(CLOUD)}));
        let mut page = app.opens().await;
        let main = page.main();
        let model = app.model("main");

        model.held(says("from the page"));
        page.sends(json!({"type": "prompt", "text": "from the page"}))
            .await;
        model.is_asked().await;
        let (status, body) = app.is_told(&main, "from the desktop, too early").await;
        assert_eq!(status, 409, "{body}");
        assert_eq!(models_sent("from the desktop, too early").len(), 0);
        model.goes_on();
        page.turn().await;

        model.held(says("from the desktop"));
        let app = &app;
        let (answered, ()) = tokio::join!(app.is_told(&main, "from the desktop"), async {
            model.is_asked().await;
            page.sends(json!({"type": "prompt", "text": "from the page, once more"}))
                .await;
            tokio::time::sleep(Duration::from_millis(700)).await;
            let asked = models_sent("from the page, once more");
            model.goes_on();
            page.turn().await;
            assert!(asked.is_empty(), "the page did not wait: {asked:?}");
        });
        assert_eq!(answered.0, 200, "{}", answered.1);
        assert_eq!(
            models_sent("from the page, once more").first().unwrap(),
            CLOUD
        );
    });
}

/// `consult` stays on one level, in both directions: neither the question of a private agent nor
/// the answer of a private profile reaches a public model.
#[test]
fn agents_of_different_levels_do_not_consult_each_other() {
    with_the_daemon(|daemon| async move {
        for (id, main, profile) in [
            ("one-place-consult-down", HOME, CLOUD),
            ("one-place-consult-up", CLOUD, HOME),
        ] {
            let app = App::new(
                daemon,
                id,
                json!({
                    "model": ollama(main),
                    "orchestration": {"agents": {"loader": {"model": ollama(profile)}}},
                }),
            );
            let mut page = app.opens().await;
            app.model("loader")
                .then(says(&format!("{id} has 412 rows")));
            let question = format!("{id}: how many rows");
            app.model("main").then(Step::Call(
                "appcontrol__consult",
                json!({"agent": "loader", "prompt": question}),
            ));
            let frames = page.says("count them").await;
            assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
            let asked = models_sent(&question);
            assert!(!asked.iter().any(|model| model == profile), "{asked:?}");
            assert_eq!(models_sent(&format!("{id} has 412 rows")).len(), 0);
        }
    });
}

/// Once the main agent answered on a private model, no public one gets into the conversation: not
/// a profile, not a route, not `br.model.select`.
#[test]
fn a_private_conversation_stays_on_private_models() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-stays",
            json!({
                "model": ollama(HOME),
                "orchestration": {
                    "agents": {"critic": {"model": ollama(CLOUD)}},
                    "routes": {"fast": ollama(CLOUD)},
                },
            }),
        );
        let mut page = app.opens().await;
        // Nothing private happened yet, so the public ones may answer.
        let frames = page.asks("critic", "a public question").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        assert_eq!(models_sent("a public question").first().unwrap(), CLOUD);

        page.says("bed seven").await;
        let frames = page.asks("critic", "what do you say about bed seven").await;
        let why = refusal(&frames);
        assert!(why.contains("critic"), "{why}");

        page.starts_a_call("bed-seven-again", "fast").await;
        let frames = page.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        let route = frames.iter().find(|frame| frame["type"] == "model");
        let route = route.unwrap_or_else(|| panic!("the page is not told: {frames:?}"));
        assert_eq!(route["ok"], false, "{route}");
        let models = models_sent("bed-seven-again");
        assert_eq!(models.first().map(String::as_str), Some(HOME), "{models:?}");

        page.sends(json!({"type": "modelselect", "provider": "ollama", "model": CLOUD}))
            .await;
        let frames = page
            .until("the choice", |frame| frame["type"] == "model")
            .await;
        assert_eq!(frames.last().unwrap()["ok"], false, "{frames:?}");
        models_that_name("bed-seven-again", 1).await;
        no_public_model_was_sent("bed seven");
        no_public_model_was_sent("bed-seven-again");
    });
}

fn with_a_base(base: &str) -> Value {
    json!({"data": {"sources": [
        {"name": "kb", "kind": "knowledge", "ids": [base], "read_only": true},
    ]}})
}

/// The page of a private agent reads a private base before anybody said a word. The conversation
/// is private from then on, so a public route does not get what the page read.
#[test]
fn a_private_base_on_the_page_makes_the_conversation_private() {
    with_the_daemon(|daemon| async move {
        const NOTE: &str = "patient seven came back in May";
        let app = App::new(
            daemon,
            "one-place-base",
            json!({
                "model": ollama(HOME),
                "knowledge_base": "one-place-base",
                "capabilities": with_a_base("one-place-base"),
                "orchestration": {"routes": {"fast": ollama(CLOUD)}},
            }),
        );
        app.has_a_base("one-place-base", true, NOTE);
        let mut page = app.opens().await;
        let read = page.reads_the_note().await;
        assert_eq!(read["result"]["body"], NOTE, "{read}");
        // What the page does with it: it puts it into its next call.
        page.sends(json!({
            "type": "call", "callId": "1", "name": "sum up", "args": {"note": NOTE},
            "route": "fast",
        }))
        .await;
        let frames = page.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        assert_eq!(models_sent(NOTE).first().unwrap(), HOME);
        models_that_name(NOTE, 1).await;
        no_public_model_was_sent(NOTE);
    });
}

/// While a public model answers, the page of a private agent waits with its private base: the
/// text would be on the page that the running turn can still read. A public base is not affected.
#[test]
fn a_private_base_is_not_read_while_a_public_model_answers() {
    with_the_daemon(|daemon| async move {
        const NOTE: &str = "patient eight came back in June";
        let app = App::new(
            daemon,
            "one-place-base-later",
            json!({
                "model": ollama(HOME),
                "knowledge_base": "one-place-base-later",
                "capabilities": with_a_base("one-place-base-later"),
                "orchestration": {"routes": {"fast": ollama(CLOUD)}},
            }),
        );
        app.has_a_base("one-place-base-later", true, NOTE);
        let mut first = app.opens().await;
        let mut second = app.opens().await;
        let model = app.model("main");
        model.held(says("quick"));
        first.starts_a_call("quick-one", "fast").await;
        model.is_asked().await;
        let read = second.reads_the_note().await;
        assert!(read["result"].is_null(), "{read}");
        let why = read["error"].as_str().unwrap();
        assert!(why.contains("A public model is answering"), "{why}");
        model.goes_on();
        first.turn().await;
        let read = second.reads_the_note().await;
        assert_eq!(read["result"]["body"], NOTE, "{read}");
    });
}

/// A person makes the main chat public. That frees the words of that chat, not the page: what a
/// private model wrote on it stays away from public models, whichever way they come.
#[test]
fn a_chat_made_public_does_not_free_the_page() {
    with_the_daemon(|daemon| async move {
        const FINDING: &str = "the cohort has 97 people";
        let app = App::new(
            daemon,
            "one-place-made-public",
            json!({
                "model": ollama(HOME),
                "orchestration": {"routes": {"fast": ollama(CLOUD)}},
            }),
        );
        let model = app.model("main");
        let mut page = app.opens().await;
        let main = page.main();
        model.then(paints(FINDING));
        page.says("draw the small cohort").await;
        assert!(app.row(&main).await.1);
        app.is_made_public(&main).await;

        // The call takes the shared state along.
        page.starts_a_call("with-the-page", "fast").await;
        page.turn().await;
        assert_eq!(models_sent("with-the-page").first().unwrap(), HOME);
        app.is_made_public(&main).await;

        page.sends(json!({"type": "modelselect", "provider": "ollama", "model": CLOUD}))
            .await;
        let frames = page
            .until("the choice", |frame| frame["type"] == "model")
            .await;
        assert_eq!(frames.last().unwrap()["ok"], false, "{frames:?}");

        // In the desktop the chat may go on with a public model, which is told the chat's own
        // words. The page's tools stay shut: what else is on the page is not among those words.
        const ON_THE_PAGE: &str = "bed four is free";
        page.sends(json!({"type": "state_write", "set": {"path": "/bed", "value": ON_THE_PAGE}}))
            .await;
        page.until("the write", |frame| frame["cmd"] == "state")
            .await;
        app.is_given(&main, CLOUD).await.unwrap();
        model
            .then(paints("words of a public model"))
            .then(reads_the_page());
        let (status, body) = app.is_told(&main, "what is on the page").await;
        assert_eq!(status, 200, "{body}");
        let frames = page.says("and here").await;
        assert!(
            !frames
                .iter()
                .any(|f| f.to_string().contains("words of a public model")),
            "{frames:?}"
        );
        let why = refusal(&frames);
        assert!(why.contains("holds private text"), "{why}");
        let sent = SENT.lock().unwrap().clone();
        let with = |text: &str| {
            sent.iter()
                .any(|(model, body)| model.ends_with("cloud") && body.contains(text))
        };
        assert!(with("this model is public, so the page was not used"));
        assert!(!with(ON_THE_PAGE));
        assert_eq!(models_sent("and here").len(), 0);
    });
}

/// A page that connects twice is one page, whatever browser it says it is.
#[test]
fn one_load_of_a_page_belongs_to_one_conversation() {
    with_the_daemon(|daemon| async move {
        let app = App::new(daemon, "one-place-load", json!({"model": ollama(HOME)}));
        let token = app.loads().await;
        let first = app.connects(&token, "one-browser").await.unwrap();
        let second = app.connects(&token, "another-name").await.unwrap();
        assert_eq!(first.main(), second.main());
        let other = app.loads().await;
        let other = app.connects(&other, "another-name").await.unwrap();
        assert_ne!(first.main(), other.main());
        // One the daemon never served.
        let (key, _) = token.split_once('-').unwrap();
        let made_up = format!("{key}-{}", "0".repeat(32));
        assert!(app.connects(&made_up, "one-browser").await.is_err());
    });
}

/// The page is told that it waits. A stop ends the wait and not the turn it waited for, and the
/// one that did not start left nothing behind.
#[test]
fn a_turn_that_waits_can_be_stopped() {
    with_the_daemon(|daemon| async move {
        let app = App::new(daemon, "one-place-wait", json!({"model": ollama(HOME)}));
        let mut first = app.opens().await;
        let mut second = app.opens().await;
        let model = app.model("main");
        model.held(says("the long answer"));
        first
            .sends(json!({"type": "prompt", "text": "a long one"}))
            .await;
        model.is_asked().await;
        second
            .sends(json!({"type": "prompt", "text": "never sent"}))
            .await;
        let told = second
            .until("the notice", |frame| frame["cmd"] == "notify")
            .await;
        let told = told.last().unwrap();
        assert!(
            told["message"]
                .as_str()
                .unwrap()
                .starts_with("Another answer is still being written"),
            "{told}"
        );
        // The page's own clock runs from the call. It gives the wait on top.
        assert_eq!(told["waitsMs"], 120_000, "{told}");
        second.sends(json!({"type": "cancel"})).await;
        let ended = second.turn().await;
        assert_eq!(kinds(&ended).last(), Some(&"done"), "{ended:?}");
        model.goes_on();
        let answered = first.turn().await;
        assert!(
            answered.iter().any(|f| f["delta"] == "the long answer"),
            "{answered:?}"
        );
        let frames = second.says("and now").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        assert_eq!(models_sent("never sent").len(), 0);
        assert_eq!(models_sent("and now").first().unwrap(), HOME);
    });
}

/// The form of a turn appears in the window that was opened last. The person answers it there,
/// while the turn runs in the other one.
#[test]
fn a_form_is_answered_in_the_other_window() {
    with_the_daemon(|daemon| async move {
        let app = App::new(daemon, "one-place-form", json!({"model": ollama(HOME)}));
        let mut first = app.opens().await;
        let mut second = app.opens().await;
        app.model("main").then(Step::Call(
            "appcontrol__ui_ask",
            json!({"prompt": "Which ward?", "fields": [{"name": "ward"}]}),
        ));
        first
            .sends(json!({"type": "prompt", "text": "book it"}))
            .await;
        let form = second
            .until("the form", |frame| frame["cmd"] == "ask")
            .await;
        let request = form.last().unwrap()["requestId"].clone();
        second
            .sends(
                json!({"type": "ui_reply", "requestId": request, "payload": {"ward": "ward nine"}}),
            )
            .await;
        let frames = first.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        assert_eq!(models_sent("ward nine").first().unwrap(), HOME);
    });
}

/// The page goes away while a profile answers a question of the main agent. Both turns end with
/// it, and the next window finds the conversation free.
#[test]
fn a_reload_ends_the_turn_and_the_question_in_it() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-reload",
            json!({
                "model": ollama(HOME),
                "orchestration": {"agents": {"loader": {"model": ollama(HOME)}}},
            }),
        );
        let mut page = app.opens().await;
        app.model("main").then(Step::Call(
            "appcontrol__consult",
            json!({"agent": "loader", "prompt": "how many beds"}),
        ));
        let loader = app.model("loader");
        loader.held(says("twelve beds"));
        page.sends(json!({"type": "prompt", "text": "count the beds"}))
            .await;
        loader.is_asked().await;
        drop(page);
        let mut page = app.opens().await;
        let frames = page.asks("loader", "and the chairs").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        loader.goes_on();
        assert_eq!(models_sent("twelve beds").len(), 0);
    });
}

/// `/agent/cancel` is the stop of the desktop, for a turn that runs in a page.
#[test]
fn the_stop_of_the_desktop_reaches_the_page() {
    with_the_daemon(|daemon| async move {
        let app = App::new(daemon, "one-place-stop", json!({"model": ollama(HOME)}));
        let mut page = app.opens().await;
        let model = app.model("main");
        model.held(says("too late"));
        page.sends(json!({"type": "prompt", "text": "a slow one"}))
            .await;
        model.is_asked().await;
        let answer = client()
            .post(format!("http://{}/agent/cancel", daemon.addr))
            .header("X-Secret-Key", SECRET)
            .header("X-User-Action", PERSON)
            .json(&json!({"session_id": page.main()}))
            .send()
            .await
            .unwrap();
        assert!(answer.status().is_success(), "{}", answer.status());
        let frames = page.turn().await;
        assert!(
            !frames.iter().any(|f| f["delta"] == "too late"),
            "{frames:?}"
        );
        model.goes_on();
        let frames = page.says("the next one").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
    });
}

/// The person gives the chats of a conversation a private model while a public one answers its
/// page, and then adds words to the running answer in the desktop. That answer keeps its model,
/// so it does not take them, and nothing of them is stored: they are still in the box.
#[test]
fn words_are_not_added_to_an_answer_in_the_page() {
    with_the_daemon(|daemon| async move {
        const WORDS: &str = "bed twenty-one, for the private model";
        let app = App::new(
            daemon,
            "one-place-steer",
            json!({
                "model": ollama(CLOUD),
                "orchestration": {"agents": {"loader": {"model": ollama(CLOUD)}}},
            }),
        );
        let mut page = app.opens().await;
        let main = page.main();
        app.model("main").then(Step::Call(
            "appcontrol__consult",
            json!({"agent": "loader", "prompt": "how many beds are free"}),
        ));
        let loader = app.model("loader");
        loader.held(says("twelve"));
        page.sends(json!({"type": "prompt", "text": "count the free beds"}))
            .await;
        loader.is_asked().await;
        let of_the_loader = app.profile_chat(&main, "loader").await;
        let mut answers = Vec::new();
        for chat in [&main, &of_the_loader] {
            app.is_given(chat, HOME).await.unwrap();
            answers.push(app.is_steered(chat, WORDS).await);
        }
        loader.goes_on();
        let frames = page.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        assert_eq!(models_sent(WORDS).len(), 0);
        for (status, why) in answers {
            assert_eq!(status, 409, "{why}");
            assert_eq!(why["reason"], "no_turn", "{why}");
        }

        for chat in [&main, &of_the_loader] {
            let (status, body) = app.is_told(chat, "and what now").await;
            assert_eq!(status, 200, "{body}");
        }
        models_that_name("and what now", 2).await;
        assert_eq!(models_sent(WORDS).len(), 0, "the words were stored");
        no_public_model_was_sent("and what now");
    });
}

impl App {
    /// The chat of a profile in the conversation `main`, once it has one.
    async fn profile_chat(&self, main: &str, profile: &str) -> String {
        let sessions = self.daemon.state.session_manager();
        let row = sessions.get_session(main, false).await.unwrap();
        let place = row.extension_data.get_extension_state("brsdk_place", "1");
        let chat = place.and_then(|place| place["profiles"][profile].as_str());
        chat.expect("the profile has a chat").to_string()
    }
}

/// A person makes the chats public while a private model answers in them. The answer comes after
/// that, so the chats that hold it are private again.
#[test]
fn a_chat_made_public_during_a_private_answer_is_private_after_it() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-public-meanwhile",
            json!({
                "model": ollama(HOME),
                "orchestration": {"agents": {"critic": {"model": ollama(HOME)}}},
            }),
        );
        let mut page = app.opens().await;
        let main = page.main();
        for who in ["main", "critic"] {
            let model = app.model(who);
            model.held(says("bed forty is dry"));
            let mut question = json!({"type": "prompt", "text": "tell me"});
            if who != "main" {
                question["agent"] = json!(who);
            }
            page.sends(question).await;
            model.is_asked().await;
            let mut chats = vec![main.clone()];
            if who != "main" {
                chats.push(app.profile_chat(&main, who).await);
            }
            for chat in &chats {
                app.is_made_public(chat).await;
            }
            model.goes_on();
            page.turn().await;
            for chat in &chats {
                assert!(app.row(chat).await.1, "{who}: {chat}");
            }
        }
    });
}

/// The desktop told the main agent something private. Once the page has shown it as history it
/// is on the page, and making the chat public does not take it back. A page that never asked for
/// the history holds nothing of it.
#[test]
fn the_history_a_page_was_shown_stays_private() {
    with_the_daemon(|daemon| async move {
        for (id, shows, answers) in [
            ("one-place-history", true, HOME),
            ("one-place-no-history", false, CLOUD),
        ] {
            let app = App::new(
                daemon,
                id,
                json!({
                    "model": ollama(HOME),
                    "orchestration": {"routes": {"fast": ollama(CLOUD)}},
                }),
            );
            let mut page = app.opens().await;
            let main = page.main();
            let words = format!("the bed of {id} is wet");
            assert_eq!(app.is_told(&main, &words).await.0, 200);
            assert!(app.row(&main).await.1);
            if shows {
                page.sends(json!({"type": "history"})).await;
                let shown = page
                    .until("the history", |frame| frame["type"] == "history")
                    .await;
                assert!(shown.last().unwrap().to_string().contains(&words));
            }
            app.is_made_public(&main).await;
            let call = format!("sum-up-{id}");
            page.starts_a_call(&call, "fast").await;
            page.turn().await;
            assert_eq!(models_sent(&call).first().unwrap(), answers, "{id}");
        }
    });
}

/// The desktop talks to a profile, so the page's question to it waits. Meanwhile the
/// conversation becomes private. The question is judged when it starts, not when it was asked.
#[test]
fn a_question_that_waits_for_a_profile_is_judged_when_it_starts() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-waits-for-profile",
            json!({
                "model": ollama(CLOUD),
                "orchestration": {"agents": {"critic": {}}},
            }),
        );
        let mut page = app.opens().await;
        let main = page.main();
        page.asks("critic", "hello").await;
        let chat = app.profile_chat(&main, "critic").await;
        let critic = app.model("critic");
        critic.held(says("to the desktop"));
        let app = &app;
        let (answered, page) = tokio::join!(app.is_told(&chat, "from the desktop"), async {
            critic.is_asked().await;
            let question = json!({"type": "prompt", "text": "for the critic", "agent": "critic"});
            page.sends(question).await;
            page.is_notified().await;
            app.is_given(&main, HOME).await.unwrap();
            let (status, body) = app.is_told(&main, "bed thirty, to the main agent").await;
            assert_eq!(status, 200, "{body}");
            critic.goes_on();
            let frames = page.turn().await;
            assert!(refusal(&frames).contains("critic"), "{frames:?}");
            page
        });
        assert_eq!(answered.0, 200, "{}", answered.1);
        no_public_model_was_sent("for the critic");
        // The profile follows the main agent, which has a private model now.
        let mut page = page;
        page.asks("critic", "for the critic, once more").await;
        // Its chat is private now and keeps its own public model, so no model is asked for a name.
        // One that was asked would have been by the end of another turn.
        assert_eq!(app.row(&chat).await, (CLOUD.to_string(), true));
        page.asks("critic", "and again").await;
        assert_eq!(models_of("and again", of_a_turn), [HOME]);
        no_public_model_was_sent("for the critic, once more");
        models_that_name("bed thirty, to the main agent", 1).await;
        no_public_model_was_sent("bed thirty, to the main agent");
    });
}

/// A public answer asks the person with a form. Before the person fills it in, a profile of the
/// conversation answers privately in the desktop. What the person types comes too late for the
/// public model, and the page still reads no private base while that model answers.
#[test]
fn a_form_brings_no_private_text_to_a_public_answer() {
    with_the_daemon(|daemon| async move {
        const NOTE: &str = "patient ninety came back in March";
        let app = App::new(
            daemon,
            "one-place-form-later",
            json!({
                "model": ollama(HOME),
                "knowledge_base": "one-place-form-later",
                "capabilities": with_a_base("one-place-form-later"),
                "orchestration": {
                    "routes": {"fast": ollama(CLOUD)},
                    "agents": {"critic": {"model": ollama(HOME)}},
                },
            }),
        );
        app.has_a_base("one-place-form-later", true, NOTE);
        let model = app.model("main");
        let mut first = app.opens().await;
        let main = first.main();
        // The question is refused. It gives the profile its chat.
        model.then(Step::Call(
            "appcontrol__consult",
            json!({"agent": "critic", "prompt": "is this right"}),
        ));
        first.starts_a_call("asks-the-critic-first", "fast").await;
        first.turn().await;
        let critic = app.profile_chat(&main, "critic").await;
        assert!(!app.row(&main).await.1);

        let mut second = app.opens().await;
        model.then(Step::Call(
            "appcontrol__ui_ask",
            json!({"prompt": "Who came back?", "fields": [{"name": "who"}]}),
        ));
        first.starts_a_call("asks-the-person", "fast").await;
        let form = second
            .until("the form", |frame| frame["cmd"] == "ask")
            .await;
        let request = form.last().unwrap()["requestId"].clone();
        let (status, body) = app.is_told(&critic, NOTE).await;
        assert_eq!(status, 200, "{body}");
        assert!(app.row(&critic).await.1);
        let read = second.reads_the_note().await;
        let why = read["error"].as_str().unwrap_or_else(|| panic!("{read}"));
        assert!(why.contains("A public model is answering"), "{why}");
        second
            .sends(json!({"type": "ui_reply", "requestId": request, "payload": {"who": NOTE}}))
            .await;
        first.turn().await;
        models_that_name(NOTE, 1).await;
        no_public_model_was_sent(NOTE);
        let read = second.reads_the_note().await;
        assert_eq!(read["result"]["body"], NOTE, "{read}");
    });
}

/// A profile that answers a question of the main agent draws on the page like one the page asks.
#[test]
fn a_profile_that_is_consulted_can_draw() {
    with_the_daemon(|daemon| async move {
        for (id, model) in [
            ("one-place-consult-draws", HOME),
            ("one-place-consult-draws-publicly", CLOUD),
        ] {
            let app = App::new(
                daemon,
                id,
                json!({
                    "model": ollama(model),
                    "orchestration": {"agents": {"critic": {
                        "model": ollama(model), "capabilities": {"ui": {"worker_ui": true}},
                    }}},
                }),
            );
            let mut page = app.opens().await;
            app.model("main").then(Step::Call(
                "appcontrol__consult",
                json!({"agent": "critic", "prompt": "draw it"}),
            ));
            app.model("critic").then(paints("drawn by the critic"));
            let frames = page.says("have it drawn").await;
            assert!(
                frames
                    .iter()
                    .any(|f| f["cmd"] == "state" && f.to_string().contains("drawn by the critic")),
                "{frames:?}"
            );
        }
    });
}

/// The person stops an answer while a profile works for it. The profile's chat records a stop,
/// and not that Biorouter itself went down.
#[test]
fn a_stop_reaches_the_profile_that_is_consulted() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-stop-consult",
            json!({
                "model": ollama(HOME),
                "orchestration": {"agents": {"loader": {"model": ollama(HOME)}}},
            }),
        );
        let mut page = app.opens().await;
        app.model("main").then(Step::Call(
            "appcontrol__consult",
            json!({"agent": "loader", "prompt": "how many beds"}),
        ));
        let loader = app.model("loader");
        loader.held(says("twelve beds, too late"));
        page.sends(json!({"type": "prompt", "text": "count"})).await;
        loader.is_asked().await;
        page.sends(json!({"type": "cancel"})).await;
        // Not when the time for a consult is up, which is a minute.
        let stopped = tokio::time::timeout(Duration::from_secs(30), page.turn()).await;
        assert!(stopped.is_ok(), "the profile went on");
        let frames = page.asks("loader", "and the chairs, loader").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        loader.goes_on();
        assert_eq!(models_sent("twelve beds, too late").len(), 0);
        let sent = SENT.lock().unwrap().clone();
        let mut answers = 0;
        for (_, body) in sent {
            if body.contains("and the chairs, loader") && of_a_turn(&body) {
                answers += 1;
                assert!(!body.contains("Biorouter stopped"), "{body}");
            }
        }
        assert_eq!(answers, 1);
    });
}

/// Two windows of one conversation. Each one gets the answers to its own questions, whichever
/// was opened last.
#[test]
fn a_window_gets_the_answers_to_its_own_questions() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-own-answers",
            json!({
                "model": ollama(HOME),
                "knowledge_base": "one-place-own-answers",
                "capabilities": with_a_base("one-place-own-answers"),
                "orchestration": {"routes": {"fast": ollama(CLOUD)}},
            }),
        );
        app.has_a_base("one-place-own-answers", false, "a public note");
        let mut first = app.opens().await;
        let mut second = app.opens().await;
        assert_eq!(first.main(), second.main());
        for window in [&mut first, &mut second] {
            let read = window.reads_the_note().await;
            assert_eq!(read["result"]["body"], "a public note", "{read}");
            window.sends(json!({"type": "model_status"})).await;
            window
                .until("the status", |frame| frame["type"] == "model_status")
                .await;
        }
        first.starts_a_call("quick-in-the-first", "fast").await;
        let frames = first.turn().await;
        let route = frames.iter().find(|frame| frame["type"] == "model");
        assert_eq!(route.expect("its route")["ok"], true, "{frames:?}");
    });
}

// ---------------------------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------------------------

/// The notice with `text` in it.
fn notice<'a>(frames: &'a [Value], text: &str) -> Option<&'a Value> {
    frames.iter().find(|frame| {
        frame["cmd"] == "notify"
            && frame["message"]
                .as_str()
                .is_some_and(|message| message.contains(text))
    })
}

impl Window {
    /// The notice that follows a refused turn.
    async fn is_notified(&mut self) -> Value {
        let frames = self
            .until("a notice", |frame| frame["cmd"] == "notify")
            .await;
        frames.last().unwrap().clone()
    }
}

/// A public main agent beside a private profile. The page says at its opening what will happen,
/// and afterwards what happened, once in a load for good, with the way to a new conversation.
#[test]
fn the_person_is_told_when_the_main_agent_stops() {
    with_the_daemon(|daemon| async move {
        const BEFORE: &str = "Once \"critic\" has answered on its private model";
        const AFTER: &str = "the main agent uses a public model, so it no longer answers here";
        let app = App::new(
            daemon,
            "one-place-told",
            json!({
                "model": ollama(CLOUD),
                "orchestration": {"agents": {"critic": {"model": ollama(HOME)}}},
            }),
        );
        let load = app.loads().await;
        let mut page = app.connects(&load, "told-browser").await.unwrap();
        // The page's own frames of its opening end where the first turn begins.
        let mut opening = page.says("a public question").await;
        opening.append(&mut page.seen);
        let told = notice(&opening, BEFORE).unwrap_or_else(|| panic!("{opening:?}"));
        assert_eq!(told["timeoutMs"], 0, "{told}");
        assert!(told.get("button").is_none(), "{told}");

        // The connection comes back. The notice is still on the page.
        drop(page);
        let mut page = app.connects(&load, "told-browser").await.unwrap();
        let mut again = page.asks("critic", "and what do you say").await;
        again.append(&mut page.seen);
        assert_eq!(kinds(&again).last(), Some(&"done"), "{again:?}");
        assert!(notice(&again, BEFORE).is_none(), "{again:?}");

        for (attempt, lasts) in [("the first one", true), ("the second one", false)] {
            let frames = page.says("another public question").await;
            assert!(refusal(&frames).contains(AFTER), "{attempt}: {frames:?}");
            let told = page.is_notified().await;
            assert!(told["message"].as_str().unwrap().contains(AFTER), "{told}");
            assert_eq!(told["button"], "new_conversation", "{told}");
            assert_eq!(told["timeoutMs"] == 0, lasts, "{attempt}: {told}");
        }

        // A reload says it before anybody asks. A new conversation starts from the beginning.
        let mut page = app
            .connects(&app.loads().await, "told-browser")
            .await
            .unwrap();
        let mut opening = page.asks("critic", "go on").await;
        opening.append(&mut page.seen);
        let told = notice(&opening, AFTER).unwrap_or_else(|| panic!("{opening:?}"));
        assert_eq!(
            (&told["timeoutMs"], &told["button"]),
            (&json!(0), &json!("new_conversation"))
        );
        let mut page = app
            .connects(&app.loads().await, "a-new-client-id")
            .await
            .unwrap();
        let frames = page.says("a question to the new one").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
    });
}

/// A base the application can write into admits only private models, so a profile without a model
/// or with a public one answers on the person's default when that is private. The main agent stops
/// after it, and the page says so at its opening here too.
#[test]
fn the_person_is_told_of_a_profile_that_answers_on_the_private_default() {
    with_the_daemon(|daemon| async move {
        for (id, profile) in [
            ("one-place-default-for-none", json!({})),
            (
                "one-place-default-for-public",
                json!({"model": ollama(CLOUD)}),
            ),
        ] {
            let app = App::new(
                daemon,
                id,
                json!({
                    "model": ollama(CLOUD),
                    "knowledge_base": id,
                    "capabilities": {"data": {"sources": [
                        {"name": "kb", "kind": "knowledge", "ids": [id], "read_only": false},
                    ]}},
                    "orchestration": {"agents": {"helper": profile}},
                }),
            );
            app.has_a_base(id, false, "a public note");
            let mut page = app.opens().await;
            let mut opening = page.says("a public question").await;
            opening.append(&mut page.seen);
            let told = notice(
                &opening,
                "Once \"helper\" has answered on its private model",
            );
            let told = told.unwrap_or_else(|| panic!("{id}: {opening:?}"));
            assert_eq!(told["timeoutMs"], 0, "{told}");

            let question = format!("a question of {id}");
            page.asks("helper", &question).await;
            assert_eq!(models_sent(&question).first().unwrap(), HOUSE);
            let frames = page.says("and the main agent").await;
            assert!(
                refusal(&frames).contains("uses a public model"),
                "{frames:?}"
            );
        }
    });
}

/// Another model answers than the page asked for, or none does. The person reads why.
#[test]
fn the_person_is_told_when_a_public_model_is_left_out() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-left-out",
            json!({
                "model": ollama(HOME),
                "orchestration": {
                    "agents": {"critic": {"model": ollama(CLOUD)}},
                    "routes": {"fast": ollama(CLOUD)},
                },
            }),
        );
        let mut page = app.opens().await;
        page.says("bed five").await;
        page.starts_a_call("bed-five", "fast").await;
        let frames = page.turn().await;
        let told = notice(&frames, "its own model answered, not \"fast\"");
        assert!(told.is_some(), "{frames:?}");

        let frames = page.asks("critic", "and you").await;
        assert!(
            refusal(&frames).contains("\"critic\" uses a public model"),
            "{frames:?}"
        );
        let told = page.is_notified().await;
        assert_eq!(told["button"], "new_conversation", "{told}");

        // The other way round. The public model answers, as it always did, and the notice is new.
        let app = App::new(
            daemon,
            "one-place-left-in",
            json!({
                "model": ollama(CLOUD),
                "orchestration": {"routes": {"local": ollama(HOME)}},
            }),
        );
        let mut page = app.opens().await;
        page.starts_a_call("nothing-private", "local").await;
        let frames = page.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        let told = notice(&frames, "\"local\" is a private model");
        assert!(told.is_some(), "{frames:?}");
        assert_eq!(models_sent("nothing-private").first().unwrap(), CLOUD);
    });
}

impl App {
    fn store(&self) -> biorouter_mcp::agent_drafter::store::ArtifactStore {
        biorouter_mcp::agent_drafter::store::ArtifactStore::new(
            biorouter_mcp::agent_drafter::default_root(),
        )
    }

    fn file(&self, path: &str) -> std::path::PathBuf {
        self.store().artifact_dir(self.id).unwrap().join(path)
    }
}

fn writes(path: &str, content: &str) -> Step {
    Step::Call(
        "files__files_write",
        json!({"path": path, "content": content}),
    )
}

fn reads(path: &str) -> Step {
    Step::Call("files__files_read", json!({"path": path}))
}

fn runs(command: &str) -> Step {
    Step::Call("compute__compute_run", json!({"command": command}))
}

const OWN_FILES: &str = "Private conversations have their own files";

/// Two conversations of one application. A file of the private one is not found by the public
/// one, with no tool, and what was there before is.
#[test]
fn a_private_file_stays_away_from_a_public_conversation() {
    with_the_daemon(|daemon| async move {
        const SECRET_ROW: &str = "bed nine, 38.4 degrees";
        let app = App::new(
            daemon,
            "one-place-files",
            json!({"model": ollama(CLOUD), "capabilities": {
                "files": {},
                "compute": {"sandbox": "local", "timeout_s": 60},
            }}),
        );
        let model = app.model("main");
        let (first, second) = (app.loads().await, app.loads().await);
        let mut public = app.connects(&first, "public-browser").await.unwrap();
        let mut private = app.connects(&second, "private-browser").await.unwrap();
        assert_ne!(public.main(), private.main());

        model.then(writes("older.txt", "an older public row"));
        let mut opening = public.says("write the older file").await;
        opening.append(&mut public.seen);
        assert!(notice(&opening, OWN_FILES).is_none(), "{opening:?}");

        app.is_given(&private.main(), HOME).await.unwrap();
        model.then(writes("newer.txt", SECRET_ROW));
        private.says("write the newer file").await;
        model.then(reads("newer.txt"));
        private.says("read the newer file").await;
        let models = models_sent(SECRET_ROW);
        assert!(
            !models.is_empty(),
            "the private conversation reads its own file"
        );

        model
            .then(reads("newer.txt"))
            .then(Step::Call("files__files_list", json!({})))
            .then(runs("cat *.txt"));
        public.says("read the newer file as well").await;
        no_public_model_was_sent(SECRET_ROW);
        model.then(reads("older.txt"));
        public.says("read the older file").await;
        let models = models_sent("an older public row");
        assert!(
            models.len() > 1,
            "the older file is still there: {models:?}"
        );

        // A public conversation that is opened now says that there are more files.
        let load = app.loads().await;
        let mut public = app.connects(&load, "another-browser").await.unwrap();
        let mut opening = public.says("hello").await;
        opening.append(&mut public.seen);
        let told = notice(&opening, OWN_FILES).unwrap_or_else(|| panic!("{opening:?}"));
        assert_eq!(told["timeoutMs"], 0, "{told}");

        // Not one whose page holds private text, although it has a public model again.
        let main = public.main();
        app.is_given(&main, HOME).await.unwrap();
        public.says("go on privately").await;
        app.is_made_public(&main).await;
        app.is_given(&main, CLOUD).await.unwrap();
        let load = app.loads().await;
        let mut public = app.connects(&load, "another-browser").await.unwrap();
        assert_eq!(public.main(), main);
        let mut opening = public.says("hello again").await;
        opening.append(&mut public.seen);
        assert!(notice(&opening, OWN_FILES).is_none(), "{opening:?}");
        assert!(
            notice(&opening, "holds private text").is_some(),
            "{opening:?}"
        );
    });
}

/// An application whose agents are all on private models works in `workspace` as it always did: it
/// finds a file the person puts there later, and leaves its results there.
#[test]
fn a_private_application_keeps_its_folder() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-all-private",
            json!({"model": ollama(HOME), "capabilities": {
                "files": {},
                "compute": {"sandbox": "local", "timeout_s": 60},
            }}),
        );
        let model = app.model("main");
        let mut page = app.opens().await;
        model.then(writes("out/first.txt", "a first result"));
        page.says("work").await;
        assert_eq!(
            std::fs::read_to_string(app.file("workspace/out/first.txt")).unwrap(),
            "a first result"
        );
        std::fs::write(app.file("workspace/later.csv"), "a row added by hand").unwrap();
        model.then(runs("cat later.csv; echo a second result > out/second.txt"));
        page.says("go on with the new file").await;
        assert!(!models_sent("a row added by hand").is_empty());
        let second = std::fs::read_to_string(app.file("workspace/out/second.txt")).unwrap();
        assert_eq!(second.trim(), "a second result");

        // A second conversation has the same files, so the page does not speak of others.
        let load = app.loads().await;
        let mut other = app.connects(&load, "another-browser").await.unwrap();
        model.then(reads("out/first.txt"));
        let mut opening = other.says("read the first result").await;
        opening.append(&mut other.seen);
        assert!(notice(&opening, OWN_FILES).is_none(), "{opening:?}");
        assert!(!models_sent("a first result").is_empty());
    });
}

/// An application from before public conversations had their own files. When a private one of its
/// chats holds a call that can have written there, a public one begins without files.
#[test]
fn an_older_application_with_a_private_writer_begins_without_public_files() {
    with_the_daemon(|daemon| async move {
        const SECRET_ROW: &str = "bed two, 39.1 degrees";
        for (id, private_step, visible) in [
            (
                "one-place-older-wrote",
                writes("note.txt", SECRET_ROW),
                false,
            ),
            ("one-place-older-read", reads("rows.txt"), true),
        ] {
            let app = App::new(
                daemon,
                id,
                json!({"model": ollama(CLOUD), "capabilities": {"files": {}}}),
            );
            let model = app.model("main");
            let load = app.loads().await;
            let mut private = app.connects(&load, "private-browser").await.unwrap();
            std::fs::write(app.file("workspace/rows.txt"), format!("rows of {id}")).unwrap();
            app.is_given(&private.main(), HOME).await.unwrap();
            model.then(private_step);
            private.says("use a file").await;
            // As Biorouter 1.96.0 or earlier left it: one folder, and nothing beside it.
            let beside = app.file(".workspace-public");
            if beside.is_dir() {
                std::fs::remove_dir_all(beside).unwrap();
            } else if beside.exists() {
                std::fs::remove_file(beside).unwrap();
            }

            let load = app.loads().await;
            let mut public = app.connects(&load, "public-browser").await.unwrap();
            model.then(reads("rows.txt")).then(reads("note.txt"));
            let mut opening = public.says("read both files").await;
            no_public_model_was_sent(SECRET_ROW);
            let found = models_sent(&format!("rows of {id}"));
            assert_eq!(found.iter().any(|m| m == CLOUD), visible, "{id}: {found:?}");
            // The first page that opens without them says that there are more.
            opening.append(&mut public.seen);
            let told = notice(&opening, OWN_FILES).is_some();
            assert_eq!(told, !visible, "{id}: {opening:?}");
        }
    });
}

impl App {
    /// A conversation that Biorouter 1.96.0 or earlier left and that was not opened since: no
    /// mark, the title the first answer brought, one call with its answer. `client` is what the
    /// key says after the application. Without it the chat is one of the person's own.
    async fn has_an_older_chat(
        &self,
        client: Option<&str>,
        title: &str,
        model: &str,
        call: Step,
    ) -> String {
        use biorouter::conversation::message::Message;
        use rmcp::model::{CallToolRequestParams, CallToolResult, Content};
        let sessions = self.daemon.state.session_manager();
        let manifest = self.store().load_manifest(self.id).unwrap();
        let (at, name) = (std::env::temp_dir(), format!("app:{}", self.id));
        let kind = biorouter::session::SessionType::User;
        let chat = if let Some(client) = client {
            let key = format!("app:{}:{client}", manifest.scope());
            let bound = sessions.get_or_create_by_external_key(&key, at, name, kind);
            bound.await.unwrap().0.id
        } else {
            let made = sessions.create_session(at, title.to_string(), kind);
            made.await.unwrap().id
        };
        let mut words = vec![Message::user().with_text(title)];
        match call {
            Step::Say(text) => words.push(Message::assistant().with_text(text)),
            Step::Call(tool, arguments) => {
                let call = CallToolRequestParams {
                    name: tool.into(),
                    arguments: arguments.as_object().cloned(),
                    task: None,
                    meta: None,
                };
                let done = CallToolResult::success(vec![Content::text("done")]);
                words.push(Message::assistant().with_tool_request("call", Ok(call)));
                words.push(Message::user().with_tool_response("call", Ok(done)));
                words.push(Message::assistant().with_text("It is done."));
            }
        }
        for message in &words {
            sessions.add_message(&chat, message).await.unwrap();
        }
        let mut row = sessions
            .update(&chat)
            .system_generated_name(title)
            .provider_name("ollama")
            .model_config(biorouter::model::ModelConfig::new(model).unwrap());
        if model != CLOUD {
            let private = biorouter::privacy::SessionClassification::Private;
            row = row.raise_privacy(private, "turn:ollama");
        }
        row.apply().await.unwrap();
        let row = sessions.get_session(&chat, false).await.unwrap();
        assert_eq!(row.name, title);
        assert!(row
            .extension_data
            .get_extension_state("brsdk_app", "1")
            .is_none());
        chat
    }

    /// Applications from before Biorouter 1.93 have no `app_uid`, and their keys none either.
    fn is_from_before_the_uid(&self) {
        let mut manifest = self.store().load_manifest(self.id).unwrap();
        manifest.app_uid = None;
        self.store().save_manifest(&manifest).unwrap();
    }
}

/// The rows of Biorouter 1.96.0 and earlier as they are: a chat of the application says so in its
/// key alone, and one of the person's own only names the file it writes. A new public conversation
/// finds no file that such a private chat may have written.
#[test]
fn a_file_of_an_older_private_conversation_stays_away_from_a_public_one() {
    with_the_daemon(|daemon| async move {
        let script = "import { files_write } from \"files\"; files_write({ path, content });";
        let by_script = || Step::Call("code_execution__execute_code", json!({"code": script}));
        let write = || writes("heron.txt", "a blue heron");
        let by_shell = Step::Call("developer__shell", json!({"command": "cp ~/heron.txt ."}));
        let by_name = Step::Call(
            "developer__shell",
            json!({"command": "printf heron > ~/apps/one-place-1960-named/workspace/heron.txt"}),
        );
        let its_own = Some("c-1");
        for (id, with_uid, client, call, visible) in [
            ("one-place-1960", true, its_own, write(), false),
            ("one-place-1960-script", true, its_own, by_script(), false),
            ("one-place-1960-shell", true, its_own, by_shell, false),
            ("one-place-1960-named", true, None, by_name, false),
            ("one-place-1920", false, its_own, write(), false),
            (
                "one-place-1920-script",
                false,
                Some("c:1:x"),
                by_script(),
                false,
            ),
            ("one-place-1960-read", true, its_own, reads("a.txt"), true),
        ] {
            let app = App::new(
                daemon,
                id,
                json!({"model": ollama(CLOUD), "capabilities": {"files": {}}}),
            );
            if !with_uid {
                app.is_from_before_the_uid();
            }
            app.has_an_older_chat(client, "Heron code file request", HOME, call)
                .await;
            let file = format!("heron-of-{id}.txt");
            let content = format!("bed ten of {id}, 38.9 degrees");
            let workspace = app.file("workspace");
            std::fs::create_dir_all(&workspace).unwrap();
            std::fs::write(workspace.join(&file), &content).unwrap();
            assert!(!app.file(".workspace-public").exists());

            let load = app.loads().await;
            let mut public = app.connects(&load, "c-2").await.unwrap();
            let list = Step::Call("files__files_list", json!({}));
            app.model("main").then(list);
            let mut opening = public.says("which files are there").await;
            let listed = models_sent(&file);
            assert_eq!(listed.iter().any(|m| m == CLOUD), visible, "{id}");
            app.model("main").then(reads(&file));
            public.says("read it").await;
            let read = models_sent(&content);
            assert_eq!(read.iter().any(|m| m == CLOUD), visible, "{id}: {read:?}");

            opening.append(&mut public.seen);
            let told = notice(&opening, OWN_FILES).is_some();
            assert_eq!(told, !visible, "{id}: {opening:?}");
            // Nothing is lost: the private conversations have the file where it was.
            assert!(workspace.join(&file).exists());
            assert_eq!(app.file(".workspace-public").is_dir(), !visible, "{id}");
        }
    });
}

/// A person gives the chat a private model while a public one answers. The answer that runs stays
/// on the model it began on, tools and all, and the next one has the new model.
#[test]
fn a_model_chosen_during_an_answer_is_for_the_next_one() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-chosen-meanwhile",
            json!({"model": ollama(CLOUD)}),
        );
        let model = app.model("main");
        let mut page = app.opens().await;
        let main = page.main();
        model.held(reads_the_page()).then(says("a public answer"));
        page.sends(json!({"type": "prompt", "text": "the first question"}))
            .await;
        model.is_asked().await;
        app.is_given(&main, HOME).await.unwrap();
        assert_eq!(app.row(&main).await.0, HOME);
        model.goes_on();
        let frames = page.turn().await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        let models = models_of("the first question", of_a_turn);
        assert!(models.len() >= 2, "{models:?}");
        assert!(models.iter().all(|model| model == CLOUD), "{models:?}");
        assert_eq!(models_that_name("the first question", 1).await, [HOME]);

        page.says("bed eleven").await;
        models_that_name("bed eleven", 1).await;
        no_public_model_was_sent("bed eleven");
        assert_eq!(app.row(&main).await, (HOME.to_string(), true));
    });
}

/// The daemon names a chat, and makes room in a long one, on its own after a turn. It does so
/// with the model the turn left behind, and the level is read once more with the text: when the
/// conversation has become private meanwhile, a public model is sent neither.
#[test]
fn a_name_and_a_summary_that_are_due_are_judged_when_they_are_sent() {
    use biorouter::context_mgmt::set_chat_auto_compact_threshold;
    use biorouter::conversation::message::Message;
    with_the_daemon(|daemon| async move {
        for (id, private) in [("one-place-due", false), ("one-place-due-later", true)] {
            let app = App::new(daemon, id, json!({"model": ollama(CLOUD)}));
            let model = app.model("main");
            let mut page = app.opens().await;
            let main = page.main();
            let sessions = daemon.state.session_manager();
            // A chat without a name gets one in any case, cut from its first message when no model
            // may be asked. A summary is due from a third of the window on.
            let unnamed = sessions.update(&main).system_generated_name("New chat");
            unnamed.apply().await.unwrap();
            let row = sessions.session_incarnation(&main).await.unwrap().unwrap();
            let set = set_chat_auto_compact_threshold(sessions, &main, row, Some(0.33));
            assert!(set.await.unwrap());

            model.held(says("a public answer"));
            page.sends(json!({"type": "prompt", "text": "a public question"}))
                .await;
            model.is_asked().await;
            // As everywhere: the mark first, and then the text.
            if private {
                let level = biorouter::privacy::SessionClassification::Private;
                let mark = sessions.update(&main).raise_privacy(level, "turn:ollama");
                mark.apply().await.unwrap();
            }
            let note = format!("the bed of {id} is wet");
            let long = format!("{note}. {}", "It is still wet. ".repeat(20_000));
            let mut words = vec![Message::user().with_text(long)];
            for _ in 0..5 {
                words.push(Message::assistant().with_text("I see."));
                words.push(Message::user().with_text("Go on."));
            }
            for word in &words {
                sessions.add_message(&main, word).await.unwrap();
            }
            model.goes_on();
            page.turn().await;

            let name = in_time("the chat is named", async {
                loop {
                    let row = sessions.get_session(&main, false).await.unwrap();
                    if row.name != "New chat" {
                        return row.name;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await;
            // The next turn waits for a summary that is still being written.
            app.is_given(&main, HOME).await.unwrap();
            let (status, body) = app.is_told(&main, "and now privately").await;
            assert_eq!(status, 200, "{body}");
            if private {
                no_public_model_was_sent(&note);
                assert_eq!(name, "a public question");
            } else {
                assert_eq!(models_of(&note, of_a_name).first().unwrap(), CLOUD);
                assert_eq!(models_of(&note, of_a_summary).first().unwrap(), CLOUD);
            }
        }
    });
}

/// The base an application names became private after its last visit. The conversation holds
/// nothing of it, so its public main agent still answers, and the base stays shut.
#[test]
fn a_base_that_became_private_does_not_close_the_conversation() {
    with_the_daemon(|daemon| async move {
        const NOTE: &str = "a note of the private base";
        let app = App::new(
            daemon,
            "one-place-raised-later",
            json!({
                "model": ollama(CLOUD),
                "knowledge_base": "raised-later",
                "capabilities": with_a_base("raised-later"),
            }),
        );
        app.has_a_base("raised-later", false, NOTE);
        let mut page = app.opens().await;
        page.says("before").await;
        app.makes_private("raised-later");
        drop(page);
        let mut page = app.opens().await;
        let frames = page.says("and after").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        let answer = page.reads_the_note().await;
        assert!(answer["error"].is_string(), "{answer}");
        page.says("what did it say").await;
        no_public_model_was_sent(NOTE);
        assert!(!app.row(&page.main()).await.1);
    });
}

/// The person deletes the conversation while its page is open. The page may still show private
/// text, so it does not go on in a new conversation until it is loaded again.
#[test]
fn a_page_ends_with_its_deleted_conversation() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-deleted-chat",
            json!({"model": ollama(HOME)}),
        );
        let load = app.loads().await;
        let mut page = app.connects(&load, "one-browser").await.unwrap();
        page.says("bed twelve").await;
        let first = page.main();
        drop(page);
        let sessions = daemon.state.session_manager();
        sessions.delete_session(&first).await.unwrap();
        let mut page = app.dials(&load, "one-browser").await.unwrap();
        let frames = page.turn().await;
        assert!(refusal(&frames).contains("Reload the page"), "{frames:?}");

        let mut page = app.opens().await;
        assert_ne!(page.main(), first);
        let frames = page.says("a new start").await;
        assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        let sent = SENT.lock().unwrap().clone();
        let new = sent.iter().filter(|(_, body)| body.contains("a new start"));
        assert!(new
            .into_iter()
            .all(|(_, body)| !body.contains("bed twelve")));
    });
}

/// The person deletes a chat while the page that shows it stays connected. The page says what
/// happened and asks for a reload, which helps. It does not ask for a model: none is missing.
#[test]
fn an_open_page_says_that_its_chat_was_deleted() {
    with_the_daemon(|daemon| async move {
        for (id, model) in [
            ("one-place-deleted-open", HOME),
            ("one-place-deleted-open-publicly", CLOUD),
        ] {
            let app = App::new(
                daemon,
                id,
                json!({
                    "model": ollama(model),
                    "knowledge_base": id,
                    "capabilities": with_a_base(id),
                    "orchestration": {"agents": {
                        "critic": {"model": ollama(model)},
                        "heir": {},
                        "late": {"model": ollama(model)},
                    }},
                }),
            );
            app.has_a_base(id, true, "a note");
            let mut page = app.opens().await;
            let main = page.main();
            let is_told_why = |why: &str, what: &str| {
                assert!(
                    why.contains(what)
                        && why.contains("deleted")
                        && why.contains("Reload the page"),
                    "{id}: {why}"
                );
                assert!(!why.contains("model"), "{id}: {why}");
            };

            // Only the chat of a profile: the page asks it, and then the main agent does.
            for profile in ["critic", "heir"] {
                let frames = page.asks(profile, "hello").await;
                assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
                app.is_deleted(&app.profile_chat(&main, profile).await)
                    .await;
                let frames = page.asks(profile, "deleted: go on").await;
                is_told_why(refusal(&frames), &format!("\"{profile}\""));
                page.is_notified().await;
                app.model("main").then(Step::Call(
                    "appcontrol__consult",
                    json!({"agent": profile, "prompt": "and for the main agent"}),
                ));
                let frames = page.says("have it checked").await;
                assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
                let why = notice(&frames, "Reload the page").expect("a notice");
                is_told_why(why["message"].as_str().unwrap(), &format!("\"{profile}\""));
            }
            page.closes().await;
            let mut page = app.opens().await;
            assert_eq!(page.main(), main);
            let frames = page.asks("critic", "hello again").await;
            assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");

            // The main chat, and with it the conversation.
            app.is_deleted(&main).await;
            let frames = page.says("deleted: go on").await;
            is_told_why(refusal(&frames), "This conversation");
            for profile in ["critic", "late"] {
                let frames = page.asks(profile, "deleted: go on").await;
                is_told_why(refusal(&frames), "This conversation");
            }
            let read = page.reads_the_note().await;
            is_told_why(read["error"].as_str().unwrap(), "This conversation");
            for choice in [HOME, CLOUD] {
                page.sends(json!({"type": "modelselect", "provider": "ollama", "model": choice}))
                    .await;
                let frames = page
                    .until("the choice", |frame| frame["type"] == "model")
                    .await;
                let choice = frames.last().unwrap();
                assert_eq!(choice["ok"], false, "{choice}");
                let why = choice["error"].as_str().unwrap();
                assert!(
                    why.contains("deleted") && why.contains("Reload the page"),
                    "{why}"
                );
            }
            assert_eq!(models_sent("deleted: ").len(), 0);
            page.closes().await;

            let mut page = app.opens().await;
            assert_ne!(page.main(), main);
            let frames = page.says("a new start").await;
            assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
        }
    });
}

/// The person deletes a chat while it answers the page. The answer ends, and the page says why:
/// it does not look like an answer without words.
#[test]
fn a_chat_that_is_deleted_while_it_answers_says_so() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-deleted-meanwhile",
            json!({
                "model": ollama(HOME),
                "orchestration": {"agents": {"critic": {"model": ollama(HOME)}}},
            }),
        );
        for (who, what) in [
            ("critic", "The chat of \"critic\" was deleted"),
            ("main", "This conversation was deleted"),
        ] {
            let mut page = app.opens().await;
            let main = page.main();
            let model = app.model(who);
            model.held(says("too late"));
            let mut question = json!({"type": "prompt", "text": "a slow one"});
            if who != "main" {
                question["agent"] = json!(who);
            }
            page.sends(question).await;
            model.is_asked().await;
            let chat = match who {
                "main" => main,
                profile => app.profile_chat(&main, profile).await,
            };
            app.is_deleted(&chat).await;
            let frames = page.turn().await;
            let why = refusal(&frames);
            assert!(
                why.contains(what) && why.contains("Reload the page"),
                "{who}: {frames:?}"
            );
            assert!(!why.contains("nothing was sent"), "{who}: {why}");
            let told = page.is_notified().await;
            assert_eq!(told["message"], why, "{told}");
            page.closes().await;
        }
    });
}

/// The person deletes the main chat of a conversation. In the next one the profile begins again:
/// it draws on the new page and knows nothing of what the old one was told.
#[test]
fn a_profile_begins_again_after_its_conversation_was_deleted() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-deleted-main",
            json!({
                "model": ollama(HOME),
                "orchestration": {"agents": {"critic": {
                    "model": ollama(HOME), "capabilities": {"ui": {"worker_ui": true}},
                }}},
            }),
        );
        let mut page = app.opens().await;
        let first = page.main();
        app.model("critic").then(paints("bed thirteen is dry"));
        page.asks("critic", "draw it").await;
        let old = app.profile_chat(&first, "critic").await;
        page.closes().await;
        let sessions = daemon.state.session_manager();
        sessions.delete_session(&first).await.unwrap();

        let mut page = app.opens().await;
        let main = page.main();
        app.model("critic").then(paints("bed fourteen is dry"));
        let frames = page.asks("critic", "draw the next one").await;
        assert!(
            frames
                .iter()
                .any(|f| f["cmd"] == "state" && f.to_string().contains("bed fourteen is dry")),
            "{frames:?}"
        );
        let new = app.profile_chat(&main, "critic").await;
        assert_ne!(new, old);
        let sent = SENT.lock().unwrap().clone();
        let knows =
            |body: &str| body.contains("draw the next one") && body.contains("bed thirteen");
        assert!(!sent.iter().any(|(_, body)| knows(body)));

        // It goes on there when the page is loaded again.
        page.closes().await;
        let mut page = app.opens().await;
        page.asks("critic", "and the one after").await;
        assert_eq!(page.main(), main);
        assert_eq!(app.profile_chat(&main, "critic").await, new);
    });
}

/// A chat's id can be given out again after the chat was deleted, as in a store that an older
/// Biorouter writes to as well. Neither the old page nor what it showed goes over to the chat
/// that has the id now.
#[test]
fn an_id_that_is_given_out_again_brings_nothing_along() {
    if !test_sandbox::in_a_process_of_its_own() {
        return;
    }
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-id-again",
            json!({
                "model": ollama(HOME),
                "orchestration": {"agents": {"critic": {
                    "model": ollama(HOME), "capabilities": {"ui": {"worker_ui": true}},
                }}},
            }),
        );
        let load = app.loads().await;
        let mut page = app.connects(&load, "first-browser").await.unwrap();
        app.model("main").then(paints("bed fifteen is dry"));
        page.says("draw it").await;
        app.model("critic").then(paints("bed eighteen is dry"));
        page.asks("critic", "draw another").await;
        let id = page.main();
        let of_the_critic = app.profile_chat(&id, "critic").await;
        page.closes().await;

        let sessions = daemon.state.session_manager();
        let is_free_again = async || {
            sessions.delete_session(&id).await.unwrap();
            sessions.forget_minted_session_ids_for_test().await.unwrap();
        };
        sessions.delete_session(&of_the_critic).await.unwrap();
        is_free_again().await;
        let kind = biorouter::session::SessionType::User;
        let ordinary = sessions.create_session(std::env::temp_dir(), "ordinary".into(), kind);
        assert_eq!(ordinary.await.unwrap().id, id, "the premise");
        let mut page = app.dials(&load, "first-browser").await.unwrap();
        let opened = page
            .until("an answer", |f| {
                f["type"] == "ready" || f["type"] == "error"
            })
            .await;
        assert!(refusal(&opened).contains("Reload the page"), "{opened:?}");

        is_free_again().await;
        let load = app.loads().await;
        let mut page = app.connects(&load, "second-browser").await.unwrap();
        assert_eq!(page.main(), id, "the premise");
        app.model("main")
            .then(reads_the_page())
            .then(paints("bed sixteen is dry"));
        let mut frames = page.says("draw the next one").await;
        frames.append(&mut page.seen);
        let shows = |text: &str| {
            let mut states = frames.iter().filter(|f| f["cmd"] == "state");
            states.any(|f| f.to_string().contains(text))
        };
        assert!(shows("bed sixteen is dry"), "{frames:?}");
        // The page held what was drawn last, and the main chat what its agent drew.
        let sent = SENT.lock().unwrap().clone();
        for old in ["bed fifteen", "bed eighteen"] {
            assert!(!shows(old), "{frames:?}");
            let knows = |body: &str| body.contains("draw the next one") && body.contains(old);
            assert!(!sent.iter().any(|(_, body)| knows(body)), "{old}");
        }

        app.model("critic").then(paints("bed nineteen is dry"));
        let frames = page.asks("critic", "and yours").await;
        let critic = app.profile_chat(&id, "critic").await;
        assert_eq!(critic, of_the_critic, "the premise");
        let mut states = frames.iter().filter(|f| f["cmd"] == "state");
        assert!(
            states.any(|f| f.to_string().contains("bed nineteen is dry")),
            "{frames:?}"
        );
    });
}

/// A page that comes back with the id of another browser, as after New conversation in another
/// tab, stays in its own conversation, and so does a profile that is asked there for the first
/// time.
#[test]
fn a_profile_stays_with_the_conversation_of_its_page() {
    with_the_daemon(|daemon| async move {
        const WORDS: &str = "bed thirty, told in the other conversation";
        let app = App::new(
            daemon,
            "one-place-two-clients",
            json!({
                "model": ollama(HOME),
                "orchestration": {"agents": {"critic": {"model": ollama(HOME)}}},
            }),
        );
        let load = app.loads().await;
        let mut other = app.connects(&load, "client-b").await.unwrap();
        other.asks("critic", WORDS).await;

        let load = app.loads().await;
        let page = app.connects(&load, "client-a").await.unwrap();
        let main = page.main();
        assert_ne!(main, other.main());
        drop(page);
        let mut page = app.connects(&load, "client-b").await.unwrap();
        assert_eq!(page.main(), main);
        page.asks("critic", "what do you know").await;
        let critic = app.profile_chat(&main, "critic").await;
        assert_ne!(critic, app.profile_chat(&other.main(), "critic").await);
        let sent = SENT.lock().unwrap().clone();
        let knows = |body: &str| body.contains("what do you know") && body.contains(WORDS);
        assert!(!sent.iter().any(|(_, body)| knows(body)));
    });
}

/// The desktop opens an application in a window that a public chat may read when the application
/// is public. One with private text on its page is not, also after its chat was made public.
#[test]
fn an_application_with_private_text_on_its_page_is_not_public() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-launched",
            json!({"model": ollama(CLOUD)}),
        );
        let is_private = async || {
            let answer = client()
                .post(format!("http://{}/apps/{}/launch", daemon.addr, app.id))
                .header("X-Secret-Key", SECRET)
                .send()
                .await
                .unwrap();
            let answer: Value = answer.json().await.unwrap();
            answer["private_model"].clone()
        };
        let page = app.opens().await;
        let main = page.main();
        assert_eq!(is_private().await, json!(false));

        app.is_given(&main, HOME).await.unwrap();
        app.model("main").then(paints("bed forty-one on the page"));
        let (status, body) = app.is_told(&main, "draw it").await;
        assert_eq!(status, 200, "{body}");
        app.is_made_public(&main).await;
        // Private text behind a public model is neither one.
        assert_eq!(is_private().await, Value::Null);
    });
}

/// The provider of the main agent is not set up any more. That is what the page is told, and not
/// that the model is a public one.
#[test]
fn a_page_whose_agent_has_no_model_is_told_so() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-no-model",
            json!({
                "model": ollama(HOME),
                "knowledge_base": "one-place-no-model",
                "capabilities": with_a_base("one-place-no-model"),
            }),
        );
        app.has_a_base("one-place-no-model", true, "a private note");
        let mut page = app.opens().await;
        let sessions = daemon.state.session_manager();
        let row = sessions.update(&page.main()).provider_name("removed");
        row.apply().await.unwrap();
        let read = page.reads_the_note().await;
        let why = read["error"].as_str().unwrap_or_else(|| panic!("{read}"));
        assert!(why.contains("no model that Biorouter can use"), "{why}");
    });
}

impl App {
    /// The conversation as Biorouter 1.96.0 or earlier left it, with the provider and the model
    /// its row names. Its page saved a state.
    async fn is_from_an_older_version(&self, provider: &str, model: &str) -> String {
        let mut page = self.opens().await;
        let main = page.main();
        page.sends(json!({"type": "state_write", "set": {"path": "/bed", "value": "free"}}))
            .await;
        page.until("the write", |frame| frame["cmd"] == "state")
            .await;
        page.closes().await;
        let sessions = self.daemon.state.session_manager();
        let forgets = sessions.update_extension_data(&main, |data| {
            data.extension_states.remove("brsdk_place.1").unwrap();
            assert!(data.extension_states.contains_key("brsdk_ui_state.1"));
            Ok(())
        });
        forgets.await.unwrap();
        let row = sessions.update(&main).provider_name(provider);
        let model = biorouter::model::ModelConfig::new(model).unwrap();
        row.model_config(model).apply().await.unwrap();
        main
    }

    /// What the chat's row says of its place: the private mark, and whether it was judged.
    async fn place(&self, chat: &str) -> (bool, bool) {
        let sessions = self.daemon.state.session_manager();
        let row = sessions.get_session(chat, false).await.unwrap();
        let place = row.extension_data.get_extension_state("brsdk_place", "1");
        let says = |what: &str| place.is_some_and(|place| place[what] == json!(true));
        (says("private"), says("opened"))
    }
}

/// An older conversation is judged by the model it has. One that cannot be built at that moment,
/// because its key is missing, counts by its provider: a public one does not make the
/// conversation private, and the main agent goes on in it. A private one does, and the public main
/// agent does not see what its page saved: the person's private default model goes on.
#[test]
fn an_older_conversation_is_judged_by_a_model_that_cannot_be_built() {
    with_the_daemon(|daemon| async move {
        for (id, provider, model, private, answers) in [
            ("one-place-no-key", "openrouter", "made/model", false, CLOUD),
            (
                "one-place-no-private-key",
                "versa_bedrock",
                "us.anthropic.claude-opus-4-8",
                true,
                HOUSE,
            ),
            ("one-place-older-private", "ollama", HOME, true, HOME),
        ] {
            let app = App::new(daemon, id, json!({"model": ollama(CLOUD)}));
            let main = app.is_from_an_older_version(provider, model).await;
            let config = biorouter::model::ModelConfig::new(model).unwrap();
            let built = biorouter::providers::create(provider, config).await;
            assert_eq!(built.is_ok(), provider == "ollama", "{provider}");
            let sessions = daemon.state.session_manager();
            let row = sessions.get_session(&main, false).await.unwrap();
            let by_name = biorouter::privacy::next_turn::recorded_model_is_private(&row).await;
            assert_eq!(by_name, Some(private), "{provider}");

            let mut page = app.opens().await;
            assert_eq!(page.main(), main);
            assert_eq!(app.place(&main).await, (private, true), "{provider}");
            let question = format!("bed three of {id}");
            let frames = page.says(&question).await;
            assert_eq!(kinds(&frames).last(), Some(&"done"), "{frames:?}");
            assert_eq!(models_sent(&question).first().unwrap(), answers);
        }
    });
}

/// An older conversation with a private profile holds what the profile said in the main chat too.
/// Once its page was opened, the main chat is read and answered as a private one: without the
/// person's proof nobody reads it, and a message of the desktop does not send its words to the
/// public model it had.
#[test]
fn an_older_conversation_that_is_judged_private_is_private_in_the_desktop() {
    with_the_daemon(|daemon| async move {
        const SAID: &str = "bed eleven, 40.2 degrees";
        let app = App::new(
            daemon,
            "one-place-1960-critic",
            json!({
                "model": ollama(CLOUD),
                "orchestration": {"agents": {"critic": {"model": ollama(HOME)}}},
            }),
        );
        let main = app
            .has_an_older_chat(Some("one-browser"), "Ward round", CLOUD, says(SAID))
            .await;
        let critic = Some("one-browser:critic");
        app.has_an_older_chat(critic, "Bed eleven", HOME, says(SAID))
            .await;

        let page = app.opens().await;
        assert_eq!(page.main(), main);
        assert_eq!(app.place(&main).await, (true, true));
        assert_eq!(app.row(&main).await, (CLOUD.to_string(), true));
        let read = client()
            .get(format!("http://{}/sessions/{main}", daemon.addr))
            .header("X-Secret-Key", SECRET);
        assert_eq!(read.send().await.unwrap().status(), 403);
        app.is_told(&main, "and bed twelve?").await;
        no_public_model_was_sent(SAID);
        no_public_model_was_sent("and bed twelve?");
    });
}

/// Nobody can tell what the model of an older conversation was when its provider is not set up
/// any more. The page does not open, it says what to do, and nothing is decided for good.
#[test]
fn an_older_conversation_without_its_provider_waits_for_a_model() {
    with_the_daemon(|daemon| async move {
        for (id, model, private) in [
            ("one-place-gone-public", CLOUD, false),
            ("one-place-gone-private", HOME, true),
        ] {
            let app = App::new(daemon, id, json!({"model": ollama(CLOUD)}));
            let main = app.is_from_an_older_version("removed", "made").await;
            for _ in 0..2 {
                let load = app.loads().await;
                let mut page = app.dials(&load, "one-browser").await.unwrap();
                let mut frames = Vec::new();
                while let Some(frame) = in_time("the page is told", page.next()).await {
                    assert_ne!(frame["type"], "ready", "{id}: {frame}");
                    frames.push(frame);
                }
                assert!(refusal(&frames).contains("choose a model"), "{frames:?}");
                // The model that is chosen decides, so the person has to know.
                let told = notice(&frames, "private text, choose a private model").unwrap();
                assert_eq!(told["button"], "new_conversation", "{told}");
                assert_eq!(app.place(&main).await, (false, false));
            }

            app.is_given(&main, model).await.unwrap();
            let page = app.opens().await;
            assert_eq!(page.main(), main);
            assert_eq!(app.place(&main).await, (private, true), "{model}");
        }
    });
}

/// A page cannot give a public conversation a private model. A person reads why, so the reason
/// is short and names a way that works.
#[test]
fn a_page_does_not_choose_a_private_model() {
    with_the_daemon(|daemon| async move {
        let app = App::new(
            daemon,
            "one-place-chooses-up",
            json!({"model": ollama(CLOUD)}),
        );
        let mut page = app.opens().await;
        let main = page.main();
        page.sends(json!({"type": "modelselect", "provider": "ollama", "model": HOME}))
            .await;
        let frames = page
            .until("the choice", |frame| frame["type"] == "model")
            .await;
        let choice = frames.last().unwrap();
        assert_eq!(choice["ok"], false, "{choice}");
        let why = choice["error"].as_str().unwrap();
        assert!(
            why.contains("open this conversation in Biorouter") && why.len() < 200,
            "{why}"
        );
        assert_eq!(app.row(&main).await, (CLOUD.to_string(), false));
        app.is_given(&main, HOME).await.unwrap();
        page.says("bed seventeen").await;
        models_that_name("bed seventeen", 1).await;
        no_public_model_was_sent("bed seventeen");
    });
}
