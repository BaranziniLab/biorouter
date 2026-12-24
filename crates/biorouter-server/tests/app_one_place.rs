//! What model answers in an application, over the daemon's real router and socket. The tests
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
}

/// The model of one agent of one application, found by a mark in the agent's own instructions.
/// Without a step it says "ok".
struct Script {
    steps: Mutex<VecDeque<(bool, Step)>>,
    asked: Semaphore,
    go: Semaphore,
}

impl Script {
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
    let sent = SENT.lock().unwrap();
    let with_text = sent.iter().filter(|(_, body)| body.contains(text));
    with_text.map(|(model, _)| model.clone()).collect()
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
    async fn connects(&self, token: &str, client_id: &str) -> Result<Window, WsError> {
        let (addr, id) = (self.daemon.addr, self.id);
        let mut request =
            format!("ws://{addr}/apps/{id}/agent?token={token}&client_id={client_id}")
                .into_client_request()
                .unwrap();
        request
            .headers_mut()
            .insert("X-Secret-Key", SECRET.parse().unwrap());
        let (socket, _) = tokio_tungstenite::connect_async(request).await?;
        let mut window = Window {
            socket,
            ready: Value::Null,
            seen: Vec::new(),
        };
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
        assert_eq!(models_sent("first-of-two"), [CLOUD]);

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
        let models = models_sent("bed five again");
        assert!(models.iter().all(|model| model == HOME), "{models:?}");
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
